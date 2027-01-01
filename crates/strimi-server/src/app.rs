use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post},
};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tower_http::compression::CompressionLayer;

use crate::{
    acquire, auth,
    bridges::{self, Bridges, Rating},
    catalog::{self, Brief, Catalog, Genre},
    config::{Config, ServiceConfig, Services},
    connect,
    continue_watching::{self, Snapshot},
    db::Db,
    devices, diary,
    downloads::Downloads,
    error::{Error, Result},
    gate, home, leases, library, manage,
    media::{MediaType, Title},
    passkeys, players, preferences, push,
    rate_limit::{self, Buckets},
    remote::{self, Cache, Key, Remote},
    removal,
    requests::{self, Board, Turns},
    share,
    shelf::Shelf,
    stream,
    upstream::Upstream,
    web,
};

/// Answers of the other programs, kept so that a page full of titles does not
/// ask the same thing again and again.
pub struct Caches {
    /// The library as each person sees it.
    pub shelves: Cache<String, Arc<Shelf>>,
    pub briefs: Cache<Title, Brief>,
    pub genres: Cache<MediaType, Arc<Vec<Genre>>>,
    pub board: Cache<(), Arc<Board>>,
    pub ratings: Cache<Title, Rating>,
    /// Set while the service with the scores wants to be left alone.
    pub resting: Cache<(), ()>,
    /// What each person was shown when they were asked about clearing.
    pub snapshots: Cache<String, Arc<Snapshot>>,
}

impl Caches {
    fn new() -> Self {
        const DAY: Duration = Duration::from_secs(60 * 60 * 24);
        const MINUTE: Duration = Duration::from_secs(60);
        Self {
            shelves: Cache::new(MINUTE / 2, 200),
            briefs: Cache::new(DAY, 2_000),
            genres: Cache::new(DAY, 2),
            board: Cache::new(MINUTE / 12, 1),
            ratings: Cache::new(DAY, 5_000),
            resting: Cache::new(MINUTE, 1),
            snapshots: Cache::new(5 * MINUTE, 1_000),
        }
    }
}

pub struct App {
    pub config: Config,
    pub db: Db,
    pub upstream: Option<Upstream>,
    /// Wakes the worker when an encoding should stop now.
    pub stops: Notify,
    /// Wakes the worker when the media server should hear about a player now.
    pub reports: Notify,
    pub push: Arc<push::Sender>,
    /// Wakes the worker when a film was finished or the diary changed.
    pub finishes: Notify,
    pub catalog: Option<Catalog>,
    /// Takes requests for new titles.
    pub requests: Option<Remote>,
    /// Native acquisition worker, when configured.
    pub acquire: Option<acquire::AcquireHandle>,
    pub downloads: Downloads,
    pub bridges: Bridges,
    /// Fetches the pictures of titles that are not in the library.
    pub pictures: reqwest::Client,
    pub caches: Caches,
    pub turns: Turns,
    /// Serialize destructive library operations against new playback leases.
    pub playback: Arc<tokio::sync::RwLock<()>>,
    /// When somebody last asked to look for a title again.
    pub looked_for: Mutex<HashMap<Title, i64>>,
    pub buckets: Buckets,
    pub(crate) pairings: auth::Pairings,
}

/// A diary of many years fits in this.
const MAX_IMPORT: usize = 2 * 1024 * 1024;

const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; \
    script-src 'self'; worker-src 'self' blob:; \
    media-src 'self' blob:; img-src 'self' data:; style-src 'self'; \
    object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

impl App {
    pub fn new(config: Config) -> Result<Arc<Self>> {
        let db = Db::open(&config.data_dir)?;
        let push = Arc::new(push::Sender::new(&config)?);
        let upstream = config.upstream.clone().map(Upstream::new).transpose()?;
        let client = remote::client()?;
        let services = &config.services;
        let keyed = |name, service: &Option<ServiceConfig>| {
            let ServiceConfig { base, key } = service.clone()?;
            let key = Key::Header("X-Api-Key", key);
            Some(Remote::new(name, &client, base, key))
        };
        let requests = keyed("the requests service", &services.requests);
        let downloads = Downloads {
            movies: keyed("the movies service", &services.movies),
            shows: keyed("the shows service", &services.shows),
        };
        let catalog = find_catalog(services, &client, config.acquire.is_some());
        let playback = Arc::new(tokio::sync::RwLock::new(()));
        let worker = config
            .acquire
            .as_ref()
            .map(|cfg| {
                acquire::Worker::open(
                    &config.data_dir,
                    db.clone(),
                    playback.clone(),
                    cfg,
                    catalog.clone(),
                    upstream.clone(),
                )
            })
            .transpose()?;
        let acquire = worker.as_ref().map(|(_, handle)| handle.clone());
        let app = Arc::new(Self {
            catalog,
            requests,
            acquire,
            downloads,
            bridges: Bridges::new(services, &client),
            pictures: client,
            caches: Caches::new(),
            turns: Turns::default(),
            playback,
            looked_for: Mutex::default(),
            buckets: Buckets::default(),
            pairings: auth::Pairings::default(),
            finishes: Notify::new(),
            config,
            db,
            upstream,
            stops: Notify::new(),
            reports: Notify::new(),
            push,
        });
        if let Some((worker, _)) = worker {
            worker.start(Arc::downgrade(&app))?;
        }
        Ok(app)
    }
}

/// Where titles that are not in the library are looked up. The requests service
/// knows them too, so nobody needs a key of their own when they have one. With
/// both, the owner can say that TMDB goes first.
pub(crate) fn find_catalog(
    services: &Services,
    client: &reqwest::Client,
    native: bool,
) -> Option<Catalog> {
    let remote = |base, key| Remote::new("the catalog", client, base, key);
    let direct = || {
        let key = Key::Query("api_key", services.tmdb_key.clone()?);
        Some(Catalog::new(remote(services.tmdb_url.clone(), key), false))
    };
    let through_requests = || {
        let ServiceConfig { base, key } = services.requests.clone()?;
        let key = Key::Header("X-Api-Key", key);
        Some(Catalog::new(remote(base.join("api/v1/").ok()?, key), true))
    };
    if native {
        direct()
    } else if services.prefer_tmdb {
        direct().or_else(through_requests)
    } else {
        through_requests().or_else(direct)
    }
}

/// The library beyond playing it: what is new, what to ask for, and the diary.
fn media_routes() -> Router<Arc<App>> {
    let import = post(diary::import).layer(DefaultBodyLimit::max(MAX_IMPORT));
    let sync = |base: &str| {
        Router::new()
            .route(&format!("{base}/status"), get(bridges::sync_status))
            .route(&format!("{base}/connect"), post(bridges::sync_connect))
            .route(
                &format!("{base}/disconnect"),
                post(bridges::sync_disconnect),
            )
            .route(&format!("{base}/settings"), patch(bridges::sync_settings))
            .route(&format!("{base}/sync"), post(diary::sync_now))
            .route(&format!("{base}/undo"), post(diary::sync_undo))
    };
    Router::new()
        .route("/home", get(home::home))
        .route("/library/items", get(home::library))
        .route("/library/shows/{series_id}/seasons", get(home::seasons))
        .route("/library/shows/{series_id}/next", get(home::next_episode))
        .route(
            "/library/shows/{series_id}/seasons/{season_number}",
            get(home::episodes),
        )
        .route("/media/report", post(removal::report))
        .route("/media/replace", post(removal::replace))
        .route("/owner/media/remove", post(removal::remove))
        .route(
            "/me/continue-watching/clear-preview",
            get(continue_watching::preview),
        )
        .route(
            "/me/continue-watching/clear",
            post(continue_watching::clear),
        )
        .route("/me/continue-watching/undo", post(continue_watching::undo))
        .route(
            "/me/continue-watching/{item_id}/remove",
            post(continue_watching::remove),
        )
        .route("/me/timezone", patch(auth::change_timezone))
        .route("/catalog/genres", get(catalog::genres))
        .route("/catalog/browse", get(catalog::browse))
        .route("/catalog/search", get(catalog::search))
        .route("/catalog/image/{size}/{file}", get(catalog::image))
        .route("/catalog/{media_type}/{tmdb_id}", get(catalog::title))
        .route(
            "/catalog/{media_type}/{tmdb_id}/reviews",
            get(bridges::reviews),
        )
        .route("/requests", post(requests::create))
        .route("/requests/activity", get(requests::activity))
        .route("/requests/retry", post(requests::retry))
        .route("/requests/cancel", post(requests::cancel))
        .route("/requests/notify", post(requests::notify))
        .route("/diary", get(diary::list).post(diary::create))
        .route("/diary/title/{tmdb_id}", get(diary::of_title))
        .route("/diary/export.csv", get(diary::export))
        .route("/diary/import.csv", import)
        .route("/diary/{id}", patch(diary::change))
        .route("/diary/{id}/undo", post(diary::undo))
        .route("/diary/{id}/restore", post(diary::restore))
        .merge(sync("/diary/sync"))
        .merge(sync("/letterboxd"))
        .route("/letterboxd", get(bridges::sync_status))
        .route("/connect/guides", get(connect::guides))
        .route("/connect/quick-connect", post(connect::quick_connect))
        .route(
            "/connect/app-login",
            get(connect::show_login).post(connect::make_login),
        )
}

pub fn router(app: Arc<App>) -> Router {
    let approval = get(auth::pair_page).post(auth::pair_form);
    let stylesheet = get(|| async {
        (
            [(header::CONTENT_TYPE, "text/css")],
            include_str!("pair.css"),
        )
    });
    let protected = |routes: Router<Arc<App>>| {
        routes
            .layer(middleware::from_fn_with_state(
                Arc::clone(&app),
                rate_limit::check,
            ))
            .layer(middleware::from_fn(same_site_writes))
            .layer(DefaultBodyLimit::max(64 * 1024))
    };
    let api = Router::new()
        .route("/capabilities", get(capabilities))
        .route(
            "/session",
            get(auth::show).post(auth::sign_in).delete(auth::sign_out),
        )
        .route("/auth/device/start", post(auth::device_start))
        .route("/auth/device/approve", post(auth::device_approve))
        .route("/auth/device/approve/browser", approval.clone())
        .route("/auth/device/approve/pair.css", stylesheet.clone())
        .route("/auth/device/poll", post(auth::device_poll))
        .route("/session/demo", post(auth::start_demo))
        .route("/session/everywhere", post(auth::sign_out_everywhere))
        .route(
            "/preferences",
            get(preferences::show).put(preferences::save),
        )
        .route("/titles", get(library::titles))
        .route("/titles/{item_id}", get(library::title_by_id))
        .route("/library/image/{item_id}", get(library::image))
        .route("/activity", get(library::activity))
        .route("/watch/leases", post(leases::create))
        .route("/watch/leases/{lease_id}/revoke", post(leases::revoke))
        .route("/watch/progress", post(library::progress))
        .route("/watch/heartbeat", post(leases::heartbeat))
        .route("/watch/stop", post(leases::stop).delete(leases::stop))
        .route("/invites/{token}", get(passkeys::invite))
        .route(
            "/passkeys/register/options",
            post(passkeys::register_options),
        )
        .route("/passkeys/register/verify", post(passkeys::register_verify))
        .route("/passkeys/login/options", post(passkeys::login_options))
        .route("/passkeys/login/verify", post(passkeys::login_verify))
        .route("/passkeys/login/replace", post(passkeys::login_replace))
        .route(
            "/passkeys/add-device/options",
            post(passkeys::add_device_options),
        )
        .route(
            "/passkeys/add-device/verify",
            post(passkeys::add_device_verify),
        )
        .route("/devices", get(devices::list))
        .route("/passkeys/add/start", post(passkeys::add_options))
        .route("/passkeys/add/finish", post(passkeys::add_verify))
        .route("/devices/passkeys", get(passkeys::list))
        .route("/devices/passkeys/options", post(passkeys::add_options))
        .route("/devices/passkeys/verify", post(passkeys::add_verify))
        .route("/devices/passkeys/{id}", delete(passkeys::remove))
        .route("/devices/add-link", post(passkeys::add_link))
        .route("/devices/{kind}/{device_id}", delete(devices::remove))
        .route("/share", post(share::create))
        .route("/push/public-key", get(push::public_key))
        .route(
            "/push/subscriptions",
            post(push::subscribe).delete(push::unsubscribe),
        )
        .route("/push/test", post(push::test))
        .route("/me/alerts", get(push::alerts).patch(push::change_alerts))
        .merge(manage::routes(&app))
        .merge(media_routes())
        .route("/internal/stream-gate", get(gate::stream_gate))
        .route("/internal/playback", post(players::playback))
        .route("/internal/ratings", get(players::ratings))
        .route("/internal/added-by", get(players::added_by))
        .route("/internal/viewer-handoff", post(auth::viewer_handoff))
        .route("/internal/viewer-revoke", post(auth::viewer_revoke))
        .fallback(|| async { Error::new(StatusCode::NOT_FOUND, "not_found", "Not found.") });

    Router::new()
        .nest("/api", protected(api))
        .merge(protected(Router::new().route("/pair", approval)))
        .route("/pair.css", stylesheet)
        .route("/s/{token}", get(share::open))
        .route("/invite/{token}", get(passkeys::invite_page))
        .fallback(get(web::serve))
        .layer(CompressionLayer::new())
        // Added after compression: media must keep its exact bytes and ranges.
        .route(
            "/healthz",
            get(|State(app): State<Arc<App>>| async move {
                let ok = app
                    .acquire
                    .as_ref()
                    .is_none_or(acquire::AcquireHandle::alive);
                (
                    if ok {
                        StatusCode::OK
                    } else {
                        StatusCode::SERVICE_UNAVAILABLE
                    },
                    Json(json!({"ok":ok})),
                )
            }),
        )
        .route("/stream/{*path}", get(stream::serve))
        .layer(middleware::from_fn(security_headers))
        .with_state(app)
}

/// Refuses writes another site starts. Browsers always say where a write came
/// from, so one that says nothing did not come from a browser with a cookie.
async fn same_site_writes(request: Request, next: Next) -> Response {
    let safe = matches!(*request.method(), Method::GET | Method::HEAD);
    if safe || from_this_site(request.headers()) {
        return next.run(request).await;
    }
    Error::new(
        StatusCode::FORBIDDEN,
        "other_site",
        "This came from another site.",
    )
    .into_response()
}

fn from_this_site(headers: &HeaderMap) -> bool {
    let text = |name: &str| headers.get(name).map(|value| value.to_str().unwrap_or("?"));
    if let Some(site) = text("sec-fetch-site") {
        return matches!(site, "same-origin" | "none");
    }
    match (text("origin"), text("host")) {
        (None, _) => true,
        (Some(origin), Some(host)) => origin
            .split_once("://")
            .is_some_and(|(_, authority)| authority.eq_ignore_ascii_case(host)),
        (Some(_), None) => false,
    }
}

async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    let fixed = [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ];
    for (name, value) in fixed {
        headers.insert(name, HeaderValue::from_static(value));
    }
    // Media brings a stricter policy of its own.
    let unless_set = [
        (header::CONTENT_SECURITY_POLICY, CONTENT_SECURITY_POLICY),
        (header::CACHE_CONTROL, "no-store"),
    ];
    for (name, value) in unless_set {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
    response
}

/// What this server can do. The web app shows a control only when it is here,
/// so one build fits every kind of server.
async fn capabilities(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let people: i64 = app
        .db
        .read(|db| {
            Ok(db.query_row(
                "SELECT COUNT(*) FROM users WHERE role <> 'guest' AND revoked_at IS NULL",
                [],
                |row| row.get(0),
            )?)
        })
        .await?;
    let mode = match (app.config.demo, people) {
        (true, _) => "demo",
        (false, 0 | 1) => "solo",
        _ => "friends",
    };
    let tv_host = app
        .session(&headers)
        .await?
        .and_then(|_| connect::tv_host(&app, &headers));
    let streaming = app.upstream.is_some();
    let services = &app.config.services;
    let provider = app.bridges.ratings_provider();
    let requests = app.acquire.is_some() || app.requests.is_some();
    let mut diaries = vec!["csv"];
    if app.bridges.diary.is_some() {
        diaries.insert(0, "letterboxd");
    }
    Ok(Json(json!({
        "version": 1,
        "mode": mode,
        "ratings": { "available": provider.is_some(), "provider": provider },
        "reviews": { "available": true, "sources": app.bridges.review_sources() },
        "diary": { "available": true, "providers": diaries },
        "catalog": { "available": app.catalog.is_some() },
        "requests": { "available": requests, "unwatchedLimit": services.unwatched_limit },
        "connect": { "available": streaming, "tvHost": tv_host },
        "streaming": { "available": streaming, "burnIn": streaming },
        "push": { "available": true },
        "passkeys": { "available": true },
        "cast": { "available": false, "receiverId": null },
    })))
}
