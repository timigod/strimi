//! The server on a real port, with one stand-in for all the others behind it.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use reqwest::Client;
use rusqlite::{Connection, params, types::FromSql};
use serde_json::{Value, json};
use strimi_server::{
    app::{App, router},
    auth::create_sign_in_code,
    config::{Config, Secret, ServiceConfig, Services, UpstreamConfig},
    util::{now, random_id},
    worker,
};
use tempfile::TempDir;
use tokio::net::TcpListener;

pub const SECRET: &str = "bridge-secret-for-tests";
pub const KEY: &str = "service-key-for-tests";
/// Accounts on the media server.
pub const TIMI: &str = "00000000000000000000000000000001";
pub const ADA: &str = "00000000000000000000000000000002";
pub const BEN: &str = "00000000000000000000000000000003";

pub const HOUR: i64 = 36_000_000_000;

#[derive(Clone, Debug)]
pub struct Call {
    /// Such as `GET /jf/Items`.
    pub what: String,
    pub query: HashMap<String, String>,
    pub headers: HeaderMap,
    pub body: Value,
}

/// What the media server knows about one person and one title.
#[derive(Clone, Debug, Default)]
pub struct Place {
    pub ticks: i64,
    pub played: bool,
    pub at: Option<&'static str>,
}

/// Every other program. Answers set in `answers` go before everything else.
#[derive(Default)]
pub struct Stand {
    pub items: Mutex<Vec<Value>>,
    pub places: Mutex<HashMap<(String, String), Place>>,
    pub sessions: Mutex<Vec<Value>>,
    pub devices: Mutex<Vec<Value>>,
    pub answers: Mutex<HashMap<String, (u16, Value)>>,
    pub hold_sync: Mutex<Option<Arc<tokio::sync::Notify>>>,
    pub bridge_header: std::sync::atomic::AtomicBool,
    pub calls: Mutex<Vec<Call>>,
}

impl Stand {
    pub fn answer(&self, what: &str, status: u16, body: Value) {
        let mut answers = self.answers.lock().unwrap();
        answers.insert(what.to_owned(), (status, body));
    }

    pub fn answer_as_usual(&self, what: &str) {
        self.answers.lock().unwrap().remove(what);
    }

    pub fn calls_to(&self, what: &str) -> Vec<Call> {
        let calls = self.calls.lock().unwrap();
        calls
            .iter()
            .filter(|call| call.what == what)
            .cloned()
            .collect()
    }

    pub fn add(&self, items: impl IntoIterator<Item = Value>) {
        self.items.lock().unwrap().extend(items);
    }

    pub fn place(&self, user: &str, item: &str, place: Place) {
        let mut places = self.places.lock().unwrap();
        places.insert((user.to_owned(), item.to_owned()), place);
    }

    pub fn ticks(&self, user: &str, item: &str) -> i64 {
        let places = self.places.lock().unwrap();
        places
            .get(&(user.to_owned(), item.to_owned()))
            .map_or(0, |place| place.ticks)
    }

    fn seen(&self, user: &str, item: &Value) -> Place {
        let places = self.places.lock().unwrap();
        let id = item["Id"].as_str().unwrap().to_owned();
        places
            .get(&(user.to_owned(), id))
            .cloned()
            .unwrap_or_default()
    }

    fn list(&self, user: &str, keep: impl Fn(&Value, &Place) -> bool) -> Value {
        let items = self.items.lock().unwrap().clone();
        let count = |series: &Value, played: bool| {
            let theirs = items
                .iter()
                .filter(|item| item["Type"] == "Episode" && item["SeriesId"] == series["Id"]);
            theirs
                .filter(|item| !played || !self.seen(user, item).played)
                .count()
        };
        let found: Vec<Value> = items
            .iter()
            .filter(|item| keep(item, &self.seen(user, item)))
            .cloned()
            .map(|mut item| {
                let place = self.seen(user, &item);
                item["UserData"] = json!({
                    "PlaybackPositionTicks": place.ticks,
                    "Played": place.played,
                    "LastPlayedDate": place.at,
                });
                if item["Type"] == "Series" {
                    item["RecursiveItemCount"] = json!(count(&item, false));
                    item["UserData"]["UnplayedItemCount"] = json!(count(&item, true));
                }
                item
            })
            .collect();
        json!({ "Items": found, "TotalRecordCount": found.len() })
    }

    fn media(&self, call: &Call) -> (u16, Value) {
        let query = |name: &str| call.query.get(name).map(String::as_str);
        let user = query("userId").unwrap_or_default();
        let (method, path) = call.what.split_once(" /jf/").unwrap();
        let parts: Vec<&str> = path.split('/').collect();
        match (method, &parts[..]) {
            ("GET", ["Items"]) => {
                let ids: Option<Vec<&str>> = query("ids").map(|ids| ids.split(',').collect());
                let kinds: Option<Vec<&str>> =
                    query("includeItemTypes").map(|kinds| kinds.split(',').collect());
                let text = |value: &Value| value.as_str().unwrap().to_owned();
                let mut list = self.list(user, |item, _| {
                    ids.as_ref()
                        .is_none_or(|ids| ids.contains(&&*text(&item["Id"])))
                        && kinds
                            .as_ref()
                            .is_none_or(|kinds| kinds.contains(&&*text(&item["Type"])))
                });
                if query("sortBy").is_some_and(|by| by.starts_with("Date")) {
                    let rows = list["Items"].as_array_mut().unwrap();
                    rows.sort_by_key(|item| {
                        std::cmp::Reverse(item["DateCreated"].as_str().unwrap().to_owned())
                    });
                }
                (200, list)
            }
            ("GET", ["UserItems", "Resume"]) => (200, self.list(user, |_, place| place.ticks > 0)),
            ("GET", ["Shows", "NextUp"]) => {
                let series = query("seriesId");
                let mut left = self.list(user, |item, place| {
                    item["Type"] == "Episode"
                        && !place.played
                        && series.is_none_or(|series| item["SeriesId"] == series)
                });
                // Only shows somebody has begun have a next episode.
                let begun = self.list(user, |item, place| {
                    item["Type"] == "Episode" && place.played
                });
                let begun: Vec<Value> = begun["Items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| item["SeriesId"].clone())
                    .collect();
                let mut seen = Vec::new();
                left["Items"].as_array_mut().unwrap().retain(|item| {
                    let series = item["SeriesId"].clone();
                    let first = begun.contains(&series) && !seen.contains(&series);
                    seen.push(series);
                    first
                });
                (200, left)
            }
            ("GET", ["Shows", id, "Seasons"]) => {
                let seasons = |item: &Value| item["Type"] == "Season" && item["SeriesId"] == *id;
                (200, self.list(user, |item, _| seasons(item)))
            }
            ("GET", ["Shows", id, "Episodes"]) => {
                let season = query("season").map(|season| season.parse::<i64>().unwrap());
                let fits = |item: &Value| {
                    item["Type"] == "Episode"
                        && item["SeriesId"] == *id
                        && season.is_none_or(|season| item["ParentIndexNumber"] == season)
                };
                (200, self.list(user, |item, _| fits(item)))
            }
            ("GET", ["Sessions"]) => (200, json!(*self.sessions.lock().unwrap())),
            ("GET", ["Devices"]) => {
                let devices = self.devices.lock().unwrap();
                (200, json!({ "Items": *devices }))
            }
            ("POST", ["UserItems", item, "UserData"]) => {
                let mut places = self.places.lock().unwrap();
                let place = places
                    .entry((user.to_owned(), (*item).to_owned()))
                    .or_default();
                place.ticks = call.body["PlaybackPositionTicks"].as_i64().unwrap();
                (200, json!({}))
            }
            ("DELETE", ["Items", item]) => {
                let mut items = self.items.lock().unwrap();
                let before = items.len();
                items.retain(|known| known["Id"] != *item && known["SeriesId"] != *item);
                (if items.len() < before { 204 } else { 404 }, json!(null))
            }
            ("GET", ["Users", id]) => (200, json!({ "Id": id, "Name": "ada.tv" })),
            ("POST", ["Users", _, "Password"]) => (204, json!(null)),
            ("POST", ["QuickConnect", "Authorize"]) => match query("code") {
                Some("123456") => (200, json!(true)),
                _ => (404, json!(null)),
            },
            ("GET", ["System", "Info"]) => (200, json!({})),
            ("POST", ["Library", "Refresh"] | ["Sessions", ..]) => (204, json!(null)),
            _ => (404, json!({})),
        }
    }
}

async fn stand_in(
    State(stand): State<Arc<Stand>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let call = Call {
        what: format!("{method} {}", uri.path()),
        query: url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
            .into_owned()
            .collect(),
        headers,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    };
    stand.calls.lock().unwrap().push(call.clone());
    if call.what == "POST /bridge/internal/letterboxd/sync" {
        let wait = stand.hold_sync.lock().unwrap().take();
        if let Some(wait) = wait {
            wait.notified().await;
        }
    }
    let set = {
        let answers = stand.answers.lock().unwrap();
        call.query
            .iter()
            .find_map(|(key, value)| answers.get(&format!("{}?{key}={value}", call.what)))
            .or_else(|| answers.get(&call.what))
            .cloned()
    };
    let (status, body) = match set {
        Some(answer) => answer,
        None if call.what.contains(" /jf/") => stand.media(&call),
        None => (404, json!({ "message": "nothing here" })),
    };
    let status = StatusCode::from_u16(status).unwrap();
    if status == StatusCode::NO_CONTENT {
        return status.into_response();
    }
    if let Some(text) = body.as_str()
        && (uri.path().ends_with(".m3u8") || uri.path().ends_with(".vtt"))
    {
        return (status, text.to_owned()).into_response();
    }
    let mut response = (status, axum::Json(body)).into_response();
    if stand
        .bridge_header
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        response
            .headers_mut()
            .insert("x-strimi-bridge", "1".parse().unwrap());
    }
    response
}

async fn listen(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = app.into_make_service_with_connect_info::<std::net::SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    origin
}

pub struct World {
    pub app: Arc<App>,
    pub stand: Arc<Stand>,
    origin: String,
    _dir: TempDir,
}

/// Which of the other programs there are.
pub struct Around {
    origin: String,
}

impl Around {
    pub fn service(&self, name: &str) -> Option<ServiceConfig> {
        Some(ServiceConfig {
            base: format!("{}/{name}/", self.origin).parse().unwrap(),
            key: Secret(KEY.into()),
        })
    }

    pub fn everything(&self, services: &mut Services) {
        services.requests = self.service("seerr");
        services.movies = self.service("radarr");
        services.shows = self.service("sonarr");
        self.bridges(services);
    }

    pub fn bridges(&self, services: &mut Services) {
        let bridge = Some(format!("{}/bridge/", self.origin).parse().unwrap());
        services.ratings_bridge.clone_from(&bridge);
        services.reviews_bridge.clone_from(&bridge);
        services.diary_bridge = bridge;
        services.bridge_secret = Some(Secret(SECRET.into()));
    }

    pub fn tmdb(&self, services: &mut Services) {
        services.tmdb_key = Some(Secret(KEY.into()));
        services.tmdb_url = format!("{}/tmdb/", self.origin).parse().unwrap();
    }

    pub fn mdblist(&self, services: &mut Services) {
        services.mdblist_key = Some(Secret(KEY.into()));
        services.mdblist_url = format!("{}/mdblist/", self.origin).parse().unwrap();
    }
}

impl World {
    /// Only the media server.
    pub async fn start() -> Self {
        Self::with(|_, _| {}).await
    }

    /// With every program there can be, and nothing in any of them.
    pub async fn full() -> Self {
        let world = Self::with(|config, around| around.everything(&mut config.services)).await;
        let stand = &world.stand;
        let none = json!({ "results": [], "pageInfo": { "results": 0 } });
        stand.answer("GET /seerr/api/v1/request", 200, none);
        stand.answer("GET /radarr/api/v3/movie", 200, json!([]));
        stand.answer("GET /sonarr/api/v3/series", 200, json!([]));
        for name in ["radarr", "sonarr"] {
            let queue = json!({ "records": [] });
            stand.answer(&format!("GET /{name}/api/v3/queue"), 200, queue);
            stand.answer(&format!("POST /{name}/api/v3/command"), 201, json!({}));
        }
        world
    }

    pub async fn with(change: impl FnOnce(&mut Config, &Around)) -> Self {
        let stand = Arc::new(Stand::default());
        let app = Router::new()
            .fallback(stand_in)
            .with_state(Arc::clone(&stand));
        let around = Around {
            origin: listen(app).await,
        };
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            data_dir: dir.path().join("data"),
            web_dir: None,
            upstream: Some(UpstreamConfig {
                base: format!("{}/jf/", around.origin).parse().unwrap(),
                token: "media-token-for-tests".into(),
                user_id: None,
            }),
            gate_secret: None,
            playback_secret: None,
            public_url: Some("https://watch.example".parse().unwrap()),
            demo: false,
            require_viewer_binding: false,
            admin_secret: None,
            vapid: None,
            vapid_subject: None,
            push_relay: None,
            services: Services::default(),
            acquire: None,
        };
        change(&mut config, &around);
        let app = App::new(config).unwrap();
        let origin = listen(router(Arc::clone(&app))).await;
        Self {
            app,
            stand,
            origin,
            _dir: dir,
        }
    }

    /// Has the work done that outlives requests.
    pub fn work(&self) {
        tokio::spawn(worker::run(Arc::clone(&self.app)));
    }

    /// Somebody signed in. The first one is the owner.
    pub async fn person(&self, name: &'static str, account: Option<&'static str>) -> Browser {
        let code = self
            .app
            .db
            .write(move |db| create_sign_in_code(db, name, account));
        let http = Client::new();
        let body = json!({ "code": code.await.unwrap() });
        let request = http
            .post(format!("{}/api/session", self.origin))
            .json(&body);
        let answer = request.send().await.unwrap();
        assert_eq!(answer.status(), 204);
        let cookie = answer.headers()[header::SET_COOKIE].to_str().unwrap();
        Browser {
            origin: self.origin.clone(),
            cookie: cookie.split(';').next().unwrap().to_owned(),
            http,
        }
    }

    /// The owner and two friends.
    pub async fn people(&self) -> [Browser; 3] {
        [
            self.person("Timi", Some(TIMI)).await,
            self.person("Ada", Some(ADA)).await,
            self.person("Ben", Some(BEN)).await,
        ]
    }

    pub fn db(&self) -> Connection {
        let db = Connection::open(self.app.db.path()).unwrap();
        db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        db
    }

    pub fn one<T: FromSql>(&self, sql: &str) -> T {
        self.db().query_row(sql, [], |row| row.get(0)).unwrap()
    }

    pub fn run(&self, sql: &str) {
        self.db().execute_batch(sql).unwrap();
    }

    /// Somebody asked for a title some seconds ago.
    pub fn asked(&self, name: &str, media_type: &str, tmdb_id: i64, ago: i64) {
        self.db()
            .execute(
                "INSERT INTO external_requesters (user_id, media_type, tmdb_id, added_at)
                 SELECT id, ?2, ?3, ?4 FROM users WHERE name = ?1",
                params![name, media_type, tmdb_id, now() - ago],
            )
            .unwrap();
        self.app.forget_board();
    }

    /// Simulate elapsed viewing in tests that jump directly to the credits.
    pub fn elapsed(&self, lease: &str, minutes: i64) {
        self.db().execute("UPDATE watch_leases SET sampled_at_ms=coalesce(sampled_at_ms,created_at*1000)-?2 WHERE lease_id=?1",
            params![lease,minutes*60_000]).unwrap();
    }

    /// Something somebody is watching here right now. Returns the lease.
    pub fn watching(&self, name: &str, item: &str) -> String {
        let lease = random_id();
        self.db()
            .execute(
                "INSERT INTO watch_leases (lease_id, user_id, session_id, user_epoch, session_epoch,
                   item_id, generation, resource_map_json, device_id, play_session_id, created_at,
                   expires_at, live_until)
                 SELECT ?1, s.user_id, s.id, s.user_epoch, s.revocation_epoch, ?3, 1, '{}',
                   'device', ?1, ?4, ?4 + 1000, ?4 + 1000
                 FROM sessions s JOIN users u ON u.id = s.user_id WHERE u.name = ?2",
                params![lease, name, item, now()],
            )
            .unwrap();
        lease
    }
}

pub struct Browser {
    pub origin: String,
    cookie: String,
    http: Client,
}

impl Browser {
    pub fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let url = format!("{}{path}", self.origin);
        self.http
            .request(method, url)
            .header(header::COOKIE, &self.cookie)
    }

    pub async fn send(&self, method: Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut request = self.request(method, path);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let answer = request.send().await.unwrap();
        let status = answer.status().as_u16();
        let text = answer.text().await.unwrap();
        for secret in [SECRET, KEY, "media-token-for-tests"] {
            assert!(!text.contains(secret), "{path} gives a secret away");
        }
        (status, serde_json::from_str(&text).unwrap_or(json!(text)))
    }

    pub async fn get(&self, path: &str) -> (u16, Value) {
        self.send(Method::GET, path, None).await
    }

    /// The answer to something that has to work.
    pub async fn ok(&self, path: &str) -> Value {
        let (status, body) = self.get(path).await;
        assert_eq!(status, 200, "{path}: {body}");
        body
    }

    pub async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        self.send(Method::POST, path, Some(body)).await
    }

    pub async fn patch(&self, path: &str, body: Value) -> (u16, Value) {
        self.send(Method::PATCH, path, Some(body)).await
    }
}

pub fn code(answer: &Value) -> &str {
    answer["error"]["code"].as_str().unwrap_or_default()
}

/// One field of every row.
pub fn each<'a>(rows: &'a Value, field: &str) -> Vec<&'a Value> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|row| &row[field])
        .collect()
}

pub fn film(id: &str, name: &str, tmdb_id: i64, day: u32) -> Value {
    json!({
        "Id": id, "Name": name, "Type": "Movie", "ProductionYear": 2024,
        "RunTimeTicks": 2 * HOUR, "Overview": format!("About {name}."),
        "ProviderIds": { "Tmdb": tmdb_id.to_string() },
        "DateCreated": format!("2026-12-{day:02}T10:00:00.0000000Z"),
        "ImageTags": { "Primary": "p" }, "BackdropImageTags": ["b"],
    })
}

/// A show with one season and so many episodes.
pub fn show(id: &str, name: &str, tmdb_id: i64, day: u32, episodes: i64) -> Vec<Value> {
    let mut all = vec![
        json!({
            "Id": id, "Name": name, "Type": "Series", "ProductionYear": 2025,
            "Overview": format!("About {name}."),
            "ProviderIds": { "Tmdb": tmdb_id.to_string() },
            "DateCreated": format!("2026-12-{day:02}T10:00:00.0000000Z"),
            "ImageTags": { "Primary": "p" }, "BackdropImageTags": ["b"],
        }),
        json!({
            "Id": format!("{id}-s1"), "Name": "Season 1", "Type": "Season", "SeriesId": id,
            "IndexNumber": 1, "RecursiveItemCount": episodes, "ChildCount": episodes,
        }),
    ];
    all.extend((1..=episodes).map(|number| {
        json!({
            "Id": format!("{id}-e{number}"), "Name": format!("Part {number}"), "Type": "Episode",
            "SeriesId": id, "SeriesName": name, "ParentIndexNumber": 1, "IndexNumber": number,
            "RunTimeTicks": HOUR, "Overview": "It goes on.",
            "ProviderIds": { "Tmdb": (tmdb_id * 1000 + number).to_string() },
            "PremiereDate": "2025-03-01T00:00:00.0000000Z",
            "ImageTags": if number == 1 { json!({ "Primary": "p" }) } else { json!({}) },
            "ParentBackdropItemId": id,
        })
    }));
    all
}
