use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tower_http::compression::CompressionLayer;

use crate::{
    auth,
    config::Config,
    db::Db,
    devices,
    error::{Error, Result},
    gate, leases, library, manage, passkeys, preferences, push, share, stream,
    upstream::Upstream,
    web,
};

pub struct App {
    pub config: Config,
    pub db: Db,
    pub upstream: Option<Upstream>,
    /// Wakes the worker when an encoding should stop now.
    pub stops: Notify,
    /// Wakes the worker when the media server should hear about a player now.
    pub reports: Notify,
    pub push: Arc<push::Sender>,
}

const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; \
    script-src 'self'; worker-src 'self' blob:; \
    media-src 'self' blob:; img-src 'self' data:; style-src 'self'; \
    object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

impl App {
    pub fn new(config: Config) -> Result<Arc<Self>> {
        let db = Db::open(&config.data_dir)?;
        let push = Arc::new(push::Sender::new(&config)?);
        let upstream = config.upstream.clone().map(Upstream::new).transpose()?;
        Ok(Arc::new(Self {
            config,
            db,
            upstream,
            stops: Notify::new(),
            reports: Notify::new(),
            push,
        }))
    }
}

pub fn router(app: Arc<App>) -> Router {
    let api = Router::new()
        .route("/capabilities", get(capabilities))
        .route(
            "/session",
            get(auth::show).post(auth::sign_in).delete(auth::sign_out),
        )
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
        .route("/internal/stream-gate", get(gate::stream_gate))
        .route("/internal/viewer-handoff", post(auth::viewer_handoff))
        .route("/internal/viewer-revoke", post(auth::viewer_revoke))
        .fallback(|| async { Error::new(StatusCode::NOT_FOUND, "not_found", "Not found.") })
        .layer(middleware::from_fn(same_site_writes))
        .layer(DefaultBodyLimit::max(64 * 1024));

    Router::new()
        .nest("/api", api)
        .route("/s/{token}", get(share::open))
        .route("/invite/{token}", get(passkeys::invite_page))
        .fallback(get(web::serve))
        .layer(CompressionLayer::new())
        // Added after compression: media must keep its exact bytes and ranges.
        .route("/healthz", get(|| async { Json(json!({ "ok": true })) }))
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
async fn capabilities(State(app): State<Arc<App>>) -> Result<Json<Value>> {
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
    let streaming = app.upstream.is_some();
    Ok(Json(json!({
        "version": 1,
        "mode": mode,
        "ratings": { "available": false, "provider": null },
        "reviews": { "available": false, "sources": [] },
        "diary": { "available": false, "providers": [] },
        "streaming": { "available": streaming, "burnIn": streaming },
        "push": { "available": true },
        "passkeys": { "available": true },
        "cast": { "available": false, "receiverId": null },
    })))
}
