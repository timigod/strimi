//! Runs the whole server on a real port, in front of a real media server that
//! speaks the same protocol and leaks everything it can.

use std::{
    collections::HashMap,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path as Part, RawQuery, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use reqwest::{Client, Method, RequestBuilder};
use serde_json::{Value, json};
use strimi_server::{
    app::{App, router},
    auth::{create_sign_in_code, create_user},
    config::{Config, Services, UpstreamConfig},
    error::Error,
    gate::authorize,
    leases::{LEASE_SECONDS, LIVE_SECONDS, renew},
    library::{activity_rows, save_progress},
    signing::rotate_key,
    util::now,
    worker,
};
use tempfile::TempDir;
use tokio::{net::TcpListener, task::JoinHandle, time::sleep};

const TOKEN: &str = "upstream-token-9f2c";
const GATE_SECRET: &str = "gate-secret";
const ITEM: &str = "item-1";
const UNLISTED: &str = "item-539";

/// What one viewer has seen of one title, by both their ids.
type Places = HashMap<(String, String), Value>;
/// Method, path with query, and the cookie and range it came with.
type Seen = (String, Option<String>, Option<String>);

#[derive(Default)]
struct Media {
    origin: Mutex<String>,
    seen: Mutex<Vec<Seen>>,
    plays: AtomicU16,
    failing_stops: AtomicU16,
    stop_status: AtomicU16,
    hold_stop: Mutex<Option<Arc<tokio::sync::Notify>>>,
    hold_playlist: Mutex<Option<Arc<tokio::sync::Notify>>>,
    /// Everything posted about players and places: path with query, and body.
    told: Mutex<Vec<(String, Value)>>,
    /// The identities that came with those.
    devices: Mutex<Vec<String>>,
    places: Mutex<Places>,
    failing_places: AtomicU16,
    /// Who the token belongs to. A key belongs to nobody.
    owner: Mutex<Option<&'static str>>,
    /// The tracks of the title, and the sound marked to play, when a test has its own.
    tracks: Mutex<Option<(i32, Value)>>,
}

impl Media {
    fn requests(&self, needle: &str) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .map(|(line, ..)| line.clone())
            .filter(|line| line.contains(needle))
            .collect()
    }

    /// Another app of the same person saves a place.
    fn put(&self, user: &str, item: &str, position_ms: i64, at: &str) {
        let place = json!({ "PlaybackPositionTicks": position_ms * 10_000, "Played": false,
            "LastPlayedDate": at });
        let key = (user.to_owned(), item.to_owned());
        self.places.lock().unwrap().insert(key, place);
    }

    /// Waits until `count` things were told, and returns them all.
    async fn told(&self, count: usize) -> Vec<(String, Value)> {
        for _ in 0..200 {
            let told = self.told.lock().unwrap().clone();
            if told.len() >= count {
                return told;
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "expected {count} reports, got {:?}",
            self.told.lock().unwrap()
        );
    }
}

async fn record(State(media): State<Arc<Media>>, request: Request, next: Next) -> Response {
    let line = format!("{} {}", request.method(), request.uri());
    let headers = request.headers().clone();
    let text = |name| Some(headers.get(name)?.to_str().unwrap().to_owned());
    let entry = (line, text(header::COOKIE), text(header::RANGE));
    media.seen.lock().unwrap().push(entry);
    let expected = format!("MediaBrowser Token=\"{TOKEN}\"");
    let identity = text(header::AUTHORIZATION).unwrap_or_default();
    if identity.split(", ").next() != Some(&expected) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if request.method() == Method::POST {
        media.devices.lock().unwrap().push(identity);
    }
    let mut response = next.run(request).await;
    let cookie = "upstream=1".parse().unwrap();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    response
}

/// The one title in the list, or one that the list does not reach.
fn title(id: &str) -> Option<Value> {
    let mut item = json!({
        "Id": id, "Name": "Harbor Lights", "Type": "Movie", "RunTimeTicks": 240_000_000,
        "MediaSources": [{ "Id": "src", "Name": "Harbor Lights", "Container": "mkv",
            "Path": "/srv/films/Harbor Lights.mkv", "RunTimeTicks": 240_000_000,
            "Bitrate": 8_000_000, "Size": 24_000_000 }],
        "Trickplay": { "src": { "160": {
            "Width": 160, "Height": 90, "TileWidth": 2, "TileHeight": 2,
            "ThumbnailCount": 5, "Interval": 2000 } } }
    });
    if id == UNLISTED {
        item["Name"] = json!("Low Tide");
        item["Type"] = json!("Episode");
        item["SeriesId"] = json!("patrol");
        item["Trickplay"]["src"]["160"]["ThumbnailCount"] = json!(5000);
        item["SeriesName"] = json!("Harbour Patrol");
        item["ParentIndexNumber"] = json!(9);
        item["IndexNumber"] = json!(14);
        item["ProductionYear"] = json!(2026);
        item["ImageTags"] = json!({ "Primary": "a1" });
    }
    [ITEM, UNLISTED].contains(&id).then_some(item)
}

type FromMedia = State<Arc<Media>>;

/// The routes that answer for one person, or change something of theirs.
fn personal_routes() -> Router<Arc<Media>> {
    let tell = |State(media): FromMedia, request: Request| async move {
        let line = request.uri().to_string();
        let body = axum::body::to_bytes(request.into_body(), 10_000).await;
        let body: Value = serde_json::from_slice(&body.unwrap()).unwrap();
        media.told.lock().unwrap().push((line, body));
        StatusCode::NO_CONTENT
    };
    let save = |State(media): FromMedia, Part(item): Part<String>, request: Request| async move {
        let line = request.uri().to_string();
        let user = line.split_once("userId=").unwrap().1.to_owned();
        let body = axum::body::to_bytes(request.into_body(), 10_000).await;
        let body: Value = serde_json::from_slice(&body.unwrap()).unwrap();
        media.told.lock().unwrap().push((line, body.clone()));
        let left = media.failing_places.load(Ordering::Relaxed);
        if left > 0 {
            media.failing_places.store(left - 1, Ordering::Relaxed);
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
        let mut places = media.places.lock().unwrap();
        let place = places.entry((user, item)).or_insert_with(|| json!({}));
        for (name, value) in body.as_object().unwrap() {
            place[name] = value.clone();
        }
        StatusCode::OK
    };
    Router::new()
        .route(
            "/jf/Users/Me",
            get(|State(media): FromMedia| async move {
                let owner = *media.owner.lock().unwrap();
                let owner = owner.ok_or(StatusCode::BAD_REQUEST)?;
                Ok::<_, StatusCode>(Json(json!({ "Id": owner })))
            }),
        )
        .route(
            "/jf/Users/{user}",
            get(|Part(user): Part<String>| async move {
                let known = user.starts_with("jf-");
                known
                    .then(|| Json(json!({ "Id": user })))
                    .ok_or(StatusCode::NOT_FOUND)
            }),
        )
        .route(
            "/jf/Users/{user}/Items/{id}",
            get(
                |State(media): FromMedia, Part((user, id)): Part<(String, String)>| async move {
                    let mut item = title(&id).ok_or(StatusCode::NOT_FOUND)?;
                    let place = media.places.lock().unwrap().get(&(user, id)).cloned();
                    item["UserData"] = place.unwrap_or_else(|| json!({ "Played": false }));
                    Ok::<_, StatusCode>(Json(item))
                },
            ),
        )
        // Nobody has a TV. Signing in asks, since those count as devices too.
        .route(
            "/jf/Devices",
            get(|| async { Json(json!({ "Items": [], "TotalRecordCount": 0 })) }),
        )
        .route("/jf/Sessions/Playing", post(tell))
        .route("/jf/Sessions/Playing/{step}", post(tell))
        .route("/jf/UserItems/{id}/UserData", post(save))
        .route(
            "/jf/Items/{id}/Images/{*image}",
            get(
                |Part((id, image)): Part<(String, String)>, RawQuery(query): RawQuery| async move {
                    let width = query.unwrap().contains("maxWidth=320&");
                    let page = [(header::CONTENT_TYPE, "text/html")];
                    match (id.as_str(), image.as_str()) {
                        (UNLISTED, "Primary") if width => {
                            ([(header::CONTENT_TYPE, "image/webp")], "picture").into_response()
                        }
                        (UNLISTED, "Primary") => (page, "<script>").into_response(),
                        _ => StatusCode::NOT_FOUND.into_response(),
                    }
                },
            ),
        )
}

async fn start_media() -> (Arc<Media>, String) {
    let media = Arc::new(Media::default());
    let segment = |headers: HeaderMap| async move {
        let bytes: Vec<u8> = (0..=255).collect();
        match headers
            .get(header::RANGE)
            .and_then(|range| range.to_str().ok())
        {
            Some("bytes=10-19") => (
                StatusCode::PARTIAL_CONTENT,
                [
                    (header::CONTENT_RANGE, "bytes 10-19/256"),
                    (header::ACCEPT_RANGES, "bytes"),
                    (header::CONTENT_TYPE, "text/html"),
                ],
                bytes[10..20].to_vec(),
            )
                .into_response(),
            Some("bytes=-6") => (
                StatusCode::PARTIAL_CONTENT,
                [(header::CONTENT_RANGE, "bytes 250-255/256")],
                bytes[250..].to_vec(),
            )
                .into_response(),
            _ => ([(header::ACCEPT_RANGES, "bytes")], bytes).into_response(),
        }
    };
    let app = Router::new()
        .route(
            "/jf/Items",
            get(|| async { Json(json!({ "Items": [title(ITEM)], "TotalRecordCount": 1 })) }),
        )
        .route(
            "/jf/Shows/patrol/Episodes",
            get(|| async { Json(json!({"Items":[
                {"Type":"Episode","Id":"missing","IsMissing":true,"ParentIndexNumber":9,"IndexNumber":15},
                {"Type":"Episode","Id":"later","ParentIndexNumber":10,"IndexNumber":1},
                {"Type":"Episode","Id":"near","Name":"High tide","ParentIndexNumber":9,"IndexNumber":16}
            ]})) }),
        )
        .route(
            "/jf/Items/{id}/PlaybackInfo",
            post(|State(media): State<Arc<Media>>| async move {
                let play = media.plays.fetch_add(1, Ordering::Relaxed) + 1;
                let (sound, streams) = media.tracks.lock().unwrap().clone().unwrap_or_else(|| {
                    (1, json!([
                        { "Index": 0, "Type": "Video", "Codec": "h264" },
                        { "Index": 1, "Type": "Audio", "Codec": "aac", "Language": "eng" },
                        { "Index": 2, "Type": "Subtitle", "Codec": "subrip", "Language": "eng" },
                        { "Index": 3, "Type": "Subtitle", "Codec": "ass" },
                        { "Index": 4, "Type": "Subtitle", "Codec": "PGSSUB" }
                    ]))
                });
                Json(json!({
                    "PlaySessionId": format!("play-{play}"),
                    "MediaSources": [{
                        "Id": "src", "RunTimeTicks": 240_000_000, "DefaultAudioStreamIndex": sound,
                        "MediaStreams": streams,
                        "MediaAttachments": [
                            { "Index": 5, "FileName": "Blocks.ttf", "MimeType": "font/ttf" },
                            { "Index": 6, "FileName": "cover.jpg", "MimeType": "image/jpeg" },
                            { "Index": 7, "FileName": "Sign.ttf", "MimeType": "text/html; x=font" }
                        ]
                    }]
                }))
            }),
        )
        .route(
            "/jf/MediaSegments/{id}",
            get(|| async {
                Json(json!({ "Items": [
                    { "Type": "Intro", "StartTicks": 20_000_000, "EndTicks": 70_000_000 }
                ] }))
            }),
        )
        .route(
            "/jf/Videos/{id}/master.m3u8",
            get(|State(media): FromMedia| async move {
                let wait = media.hold_playlist.lock().unwrap().take();
                if let Some(wait) = wait { wait.notified().await; }
                format!(
                    "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nmain.m3u8?ApiKey={TOKEN}&A=b%20c\n"
                )
            }),
        )
        .route(
            "/jf/Videos/{id}/main.m3u8",
            get(|State(media): State<Arc<Media>>| async move {
                let origin = media.origin.lock().unwrap().clone();
                format!(
                    "#EXTM3U\n#EXTINF:2.0,\nhls1/main/0.ts?api_key={TOKEN}&T=0\n\
                     #EXTINF:2.0,\n{origin}/jf/Videos/{ITEM}/hls1/main/1.ts?api_key={TOKEN}\n"
                )
            }),
        )
        .route("/jf/Videos/{id}/stream", get(segment))
        .route("/jf/Videos/{id}/hls1/main/{segment}", get(segment))
        .route(
            "/jf/Videos/{id}/{source}/Subtitles/{index}/0/{file}",
            get(|| async { "WEBVTT\n" }),
        )
        .route(
            "/jf/Videos/{id}/{source}/Attachments/{index}",
            get(|| async { "font" }),
        )
        .route(
            "/jf/Videos/ActiveEncodings",
            delete(|State(media): State<Arc<Media>>| async move {
                let wait = media.hold_stop.lock().unwrap().take();
                if let Some(wait) = wait { wait.notified().await; }
                if let Ok(status) = StatusCode::from_u16(media.stop_status.load(Ordering::Relaxed)) {
                    return status;
                }
                let left = media.failing_stops.load(Ordering::Relaxed);
                if left > 0 {
                    media.failing_stops.store(left - 1, Ordering::Relaxed);
                    return StatusCode::INTERNAL_SERVER_ERROR;
                }
                StatusCode::NO_CONTENT
            }),
        )
        .merge(personal_routes())
        .layer(middleware::from_fn_with_state(Arc::clone(&media), record))
        .with_state(Arc::clone(&media));
    let (origin, _) = listen(app).await;
    media.origin.lock().unwrap().clone_from(&origin);
    (media, origin)
}

async fn listen(app: Router) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (origin, task)
}

struct Server {
    app: Arc<App>,
    media: Arc<Media>,
    media_origin: String,
    origin: String,
    http: Client,
    dir: TempDir,
}

/// One signed-in browser.
#[derive(Clone)]
struct Person {
    origin: String,
    cookie: String,
    http: Client,
}

impl Server {
    async fn start() -> Self {
        Self::with(|_| {}).await
    }

    async fn with(change: impl FnOnce(&mut Config)) -> Self {
        let (media, media_origin) = start_media().await;
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            data_dir: dir.path().join("data"),
            web_dir: None,
            upstream: Some(UpstreamConfig {
                base: format!("{media_origin}/jf/").parse().unwrap(),
                token: TOKEN.into(),
                user_id: None,
            }),
            gate_secret: Some(GATE_SECRET.into()),
            playback_secret: None,
            public_url: None,
            demo: false,
            require_viewer_binding: false,
            admin_secret: None,
            vapid: None,
            vapid_subject: None,
            push_relay: None,
            services: Services::default(),
            acquire: None,
        };
        change(&mut config);
        let app = App::new(config).unwrap();
        tokio::spawn(worker::run(Arc::clone(&app)));
        let (origin, _) = listen(router(Arc::clone(&app))).await;
        Self {
            app,
            media,
            media_origin,
            origin,
            http: Client::new(),
            dir,
        }
    }

    async fn watched_until_credits(&self, lease: &Value) {
        let id = lease["leaseId"].as_str().unwrap().to_owned();
        self.app.db.write(move|db|{
            db.execute("UPDATE watch_leases SET played_ms=position_ms, sampled_at_ms=sampled_at_ms-22000 WHERE lease_id=?",[id])?;
            Ok(())
        }).await.unwrap();
    }

    async fn sign_in(&self, name: &'static str) -> Person {
        self.sign_in_as(name, None).await
    }

    /// Signs in somebody who is `user` on the media server.
    async fn sign_in_as(&self, name: &'static str, user: Option<&'static str>) -> Person {
        let code = self
            .app
            .db
            .write(move |db| create_sign_in_code(db, name, user))
            .await
            .unwrap();
        self.enter(&code).await
    }

    /// Another program sends somebody here.
    async fn hand_over(&self, name: &str, user: &str) -> (u16, Value) {
        let request = self
            .http
            .post(format!("{}/api/internal/viewer-handoff", self.origin))
            .header("x-strimi-gate-secret", GATE_SECRET)
            .json(&json!({ "name": name, "upstreamUserId": user }));
        let answer = request.send().await.unwrap();
        (answer.status().as_u16(), answer.json().await.unwrap())
    }

    async fn handed_over(&self, name: &str, user: &str) -> Person {
        let (status, answer) = self.hand_over(name, user).await;
        assert_eq!(status, 201, "{answer}");
        self.enter(answer["code"].as_str().unwrap()).await
    }

    async fn enter(&self, code: &str) -> Person {
        let response = self
            .http
            .post(format!("{}/api/session", self.origin))
            .json(&json!({ "code": code.to_lowercase() }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 204);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.contains("HttpOnly; SameSite=Lax"));
        Person {
            origin: self.origin.clone(),
            cookie: cookie.split(';').next().unwrap().to_owned(),
            http: self.http.clone(),
        }
    }

    async fn status(&self, path: &str) -> u16 {
        let request = self.http.get(format!("{}{path}", self.origin));
        request.send().await.unwrap().status().as_u16()
    }

    async fn text(&self, path: &str) -> String {
        let request = self.http.get(format!("{}{path}", self.origin));
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 200, "{path}");
        response.text().await.unwrap()
    }

    fn gate(&self, path: &str) -> RequestBuilder {
        self.http
            .get(format!("{}/api/internal/stream-gate", self.origin))
            .header("x-strimi-gate-secret", GATE_SECRET)
            .header("x-forwarded-method", "GET")
            .header("x-forwarded-uri", path)
    }

    async fn gate_status(&self, path: &str) -> u16 {
        self.gate(path).send().await.unwrap().status().as_u16()
    }

    /// The first segment address, found the way a player finds it.
    async fn first_segment(&self, lease: &Value) -> String {
        let master = self.text(lease["masterUrl"].as_str().unwrap()).await;
        let media = self.text(master.lines().last().unwrap()).await;
        media.lines().nth(2).unwrap().to_owned()
    }

    async fn stops(&self, count: usize) -> Vec<String> {
        for _ in 0..200 {
            let stops = self.media.requests("DELETE /jf/Videos/ActiveEncodings");
            if stops.len() >= count {
                return stops;
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("expected {count} stops");
    }
}

impl Person {
    fn send(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.origin))
            .header(header::COOKIE, &self.cookie)
    }

    async fn status(&self, method: Method, path: &str, body: Value) -> u16 {
        let request = self.send(method, path).json(&body);
        request.send().await.unwrap().status().as_u16()
    }

    async fn me(&self) -> Value {
        name_and_role(&self.json("/api/session").await)
    }

    async fn json(&self, path: &str) -> Value {
        let response = self.send(Method::GET, path).send().await.unwrap();
        assert_eq!(response.status(), 200, "{path}");
        response.json().await.unwrap()
    }

    /// The player says where it is.
    async fn at(&self, lease: &Value, position_ms: i64, paused: bool) {
        let body = place(lease, position_ms, paused);
        let status = self.status(Method::POST, "/api/watch/progress", body);
        assert_eq!(status.await, 204);
    }

    async fn stop(&self, lease: &Value) {
        let status = self.status(Method::POST, "/api/watch/stop", reference(lease));
        assert_eq!(status.await, 204);
    }

    async fn stop_at(&self, lease: &Value, position_ms: i64, paused: bool) {
        let mut body = reference(lease);
        body["progress"] = json!({
            "leaseId": lease["leaseId"],
            "generation": lease["generation"],
            "title": "Harbor Lights",
            "positionMs": position_ms,
            "durationMs": 24_000,
            "paused": paused,
        });
        assert_eq!(
            self.status(Method::POST, "/api/watch/stop", body).await,
            204
        );
    }

    async fn lease(&self, extra: Value) -> Value {
        let mut body = json!({ "itemId": ITEM, "maxBitrate": 4_000_000 });
        for (name, value) in extra.as_object().unwrap() {
            body[name] = value.clone();
        }
        let request = self.send(Method::POST, "/api/watch/leases").json(&body);
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 201);
        response.json().await.unwrap()
    }
}

/// The part of the answer about a session that says who somebody is.
fn name_and_role(answer: &Value) -> Value {
    let user = &answer["user"];
    json!({ "user": { "name": user["name"], "role": user["role"] } })
}

fn reference(lease: &Value) -> Value {
    json!({ "leaseId": lease["leaseId"], "generation": lease["generation"] })
}

fn place(lease: &Value, position_ms: i64, paused: bool) -> Value {
    let mut body = reference(lease);
    body["title"] = json!("Harbor Lights");
    body["positionMs"] = json!(position_ms);
    body["durationMs"] = json!(24_000);
    body["paused"] = json!(paused);
    body
}

/// One value from the query of a recorded request.
fn parameter(name: &str, line: &str) -> String {
    let query = line.split_once('?').unwrap().1;
    let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    pairs.find(|(key, _)| *key == name).unwrap().1.to_owned()
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn saved_data_is_private_and_opens_again() {
    let server = Server::start().await;
    let data = server.dir.path().join("data");
    assert_eq!(mode(&data), 0o700);
    for name in ["strimi.db", "strimi.db-wal", "strimi.db-shm"] {
        assert_eq!(mode(&data.join(name)), 0o600, "{name}");
    }
    strimi_server::db::Db::open(&data).unwrap();

    let shared = server.dir.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(shared.join("somebody-elses.txt"), "").unwrap();
    assert!(strimi_server::db::Db::open(&shared).is_err());
    assert_eq!(mode(&shared), 0o755);
}

#[tokio::test]
async fn a_code_signs_in_once_and_signing_out_ends_the_session() {
    let server = Server::start().await;
    let code = server
        .app
        .db
        .write(|db| create_sign_in_code(db, "Ada", None))
        .await
        .unwrap();
    let url = format!("{}/api/session", server.origin);
    let attempt = |code: String| server.http.post(&url).json(&json!({ "code": code })).send();
    assert_eq!(attempt("AAAA-BBBB".into()).await.unwrap().status(), 401);
    assert_eq!(attempt(code.clone()).await.unwrap().status(), 204);
    assert_eq!(attempt(code).await.unwrap().status(), 401);

    let phone = server.sign_in("Ada").await;
    let laptop = server.sign_in("Ada").await;
    let me = phone
        .send(Method::GET, "/api/session")
        .send()
        .await
        .unwrap();
    let me: Value = me.json().await.unwrap();
    assert_eq!(
        name_and_role(&me),
        json!({ "user": { "name": "Ada", "role": "owner" } })
    );

    let get = |person: Person| async move {
        person
            .status(Method::GET, "/api/preferences", json!(null))
            .await
    };
    assert_eq!(
        phone
            .status(Method::DELETE, "/api/session", json!(null))
            .await,
        204
    );
    assert_eq!(get(phone).await, 401);
    assert_eq!(get(laptop.clone()).await, 200);
    let tablet = server.sign_in("Ada").await;
    assert_eq!(
        laptop
            .status(Method::POST, "/api/session/everywhere", json!(null))
            .await,
        204
    );
    assert_eq!(get(tablet).await, 401);
}

#[tokio::test]
async fn nothing_from_upstream_reaches_the_browser() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let lease = ada.lease(json!({})).await;
    let master = server.text(lease["masterUrl"].as_str().unwrap()).await;
    let media = server.text(master.lines().last().unwrap()).await;
    for text in [&lease.to_string(), &master, &media] {
        assert!(!text.contains(TOKEN), "{text}");
        assert!(!text.contains(&server.media_origin), "{text}");
        assert!(!text.contains("/jf/"), "{text}");
    }
    assert_eq!(media.matches("/stream/v1/").count(), 2);

    assert_eq!(lease["subtitles"][0]["kind"], "text");
    assert_eq!(lease["subtitles"][1]["kind"], "styled");
    assert_eq!(lease["subtitles"][2]["kind"], "image");
    assert_eq!(lease["subtitles"][2]["url"], Value::Null);
    assert_eq!(lease["fonts"].as_array().unwrap().len(), 1);
    assert_eq!(lease["trickplay"]["urls"].as_array().unwrap().len(), 2);
    assert_eq!(lease["segments"][0]["startMs"], 2000);

    let segment = media.lines().nth(2).unwrap();
    let request = ada
        .send(Method::GET, segment)
        .header(header::RANGE, "bytes=10-19");
    let part = request.send().await.unwrap();
    assert_eq!(part.status(), 206);
    assert_eq!(part.headers()[header::CONTENT_RANGE], "bytes 10-19/256");
    assert_eq!(part.headers()[header::CONTENT_TYPE], "video/mp2t");
    assert_eq!(part.headers()[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(
        part.headers()[header::CONTENT_SECURITY_POLICY],
        "default-src 'none'; sandbox"
    );
    assert!(part.headers().get(header::SET_COOKIE).is_none());
    let expected: Vec<u8> = (10..20).collect();
    assert_eq!(part.bytes().await.unwrap(), expected);

    let request = ada
        .send(Method::GET, segment)
        .header(header::RANGE, "bytes=-6");
    let end = request.send().await.unwrap();
    assert_eq!(end.status(), 206);
    assert_eq!(end.headers()[header::CONTENT_RANGE], "bytes 250-255/256");
    let expected: Vec<u8> = (250..=255).collect();
    assert_eq!(end.bytes().await.unwrap(), expected);

    let seen = server.media.seen.lock().unwrap();
    assert!(seen.iter().all(|(_, cookie, _)| cookie.is_none()));
    assert!(seen.iter().all(|(line, ..)| !line.contains(TOKEN)));
    let end = seen
        .iter()
        .find(|(.., range)| range.as_deref() == Some("bytes=-6"));
    assert_eq!(end.unwrap().0, "GET /jf/Videos/item-1/hls1/main/0.ts?T=0");
    let master = seen.iter().find(|(line, ..)| line.contains("master.m3u8"));
    let master = &master.unwrap().0;
    assert!(master.contains("StartTimeTicks=0&"));
    assert!(master.contains("SubtitleStreamIndex=-1"));
}

#[tokio::test]
async fn burning_in_a_subtitle_asks_for_it_by_index() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let lease = ada.lease(json!({ "burnInIndex": 4 })).await;
    server.text(lease["masterUrl"].as_str().unwrap()).await;
    let master = server.media.requests("master.m3u8").remove(0);
    for part in [
        "SubtitleStreamIndex=4",
        "SubtitleMethod=Encode",
        "AlwaysBurnInSubtitleWhenTranscoding=true",
        "AllowVideoStreamCopy=false",
    ] {
        assert!(master.contains(part), "{part} in {master}");
    }
    for bad in [
        json!({ "itemId": ITEM, "burnInIndex": 1 }),
        json!({ "itemId": ITEM, "audioIndex": 4 }),
        json!({ "itemId": "../Users" }),
        json!({ "itemId": ITEM, "maxBitrate": 1 }),
    ] {
        assert_eq!(
            ada.status(Method::POST, "/api/watch/leases", bad).await,
            400
        );
    }
}

/// The file of a release group: its own dub first and marked, its name on
/// everything, and thirty languages in no order.
#[tokio::test]
async fn a_release_with_many_tracks_opens_in_english() {
    let server = Server::start().await;
    let streams = json!([
        { "Index": 0, "Type": "Video", "Codec": "hevc" },
        { "Index": 1, "Type": "Audio", "Codec": "eac3", "Language": "tur", "IsDefault": true,
          "Title": "Turkseed", "Channels": 8, "ChannelLayout": "5.1.2",
          "DisplayTitle": "Turkseed - Turkish - Dolby Digital Plus + Dolby Atmos - 5.1.2 - Default" },
        { "Index": 2, "Type": "Audio", "Codec": "ac3", "Language": "eng", "Title": "Turkseed Commentary", "IsCommentary": true,
          "DisplayTitle": "Turkseed Commentary - English - Stereo", "Channels": 2 },
        { "Index": 3, "Type": "Audio", "Codec": "eac3", "Language": "eng", "Title": "Turkseed",
          "DisplayTitle": "Turkseed - English - 5.1", "Channels": 6, "ChannelLayout": "5.1" },
        { "Index": 4, "Type": "Subtitle", "Codec": "subrip", "Language": "tae", "Title": "TAE",
          "LocalizedLanguage": "Tariana", "DisplayTitle": "TAE - Tariana - Default - SUBRIP", "IsDefault": true },
        { "Index": 5, "Type": "Subtitle", "Codec": "subrip", "Language": "chi", "Title": "CHS | GRP",
          "DisplayTitle": "CHS | GRP - Chinese - SUBRIP" },
        { "Index": 6, "Type": "Subtitle", "Codec": "PGSSUB", "Language": "eng",
          "DisplayTitle": "English - PGSSUB" },
        { "Index": 7, "Type": "Subtitle", "Codec": "subrip", "Language": "eng", "IsHearingImpaired": true,
          "DisplayTitle": "English - Hearing Impaired - SUBRIP" },
        { "Index": 8, "Type": "Subtitle", "Codec": "subrip", "Language": "eng",
          "DisplayTitle": "English - SUBRIP" }
    ]);
    let summary = |lease: &Value| {
        let names = |kind: &str, mark: &str| -> Vec<String> {
            let tracks = lease[kind].as_array().unwrap().iter();
            tracks
                .map(|track| {
                    let on = if track[mark] == true { "*" } else { "" };
                    format!("{}{on}", track["label"].as_str().unwrap())
                })
                .collect()
        };
        (names("audio", "selected"), names("subtitles", "isDefault"))
    };
    let tracks = |marked: i32, streams: &Value| {
        *server.media.tracks.lock().unwrap() = Some((marked, streams.clone()));
    };
    tracks(1, &streams);
    let ada = server.sign_in("Ada").await;
    let lease = ada.lease(json!({})).await;
    let (sound, subtitles) = summary(&lease);
    assert_eq!(
        sound,
        ["Turkish, 7.1", "English, Commentary", "English, 5.1*"]
    );
    let listed = [
        "English",
        "English, SDH",
        "English, Picture",
        "Chinese",
        "Tariana",
    ];
    assert_eq!(subtitles, listed);
    for name in ["Turkseed", "GRP", "SUBRIP", "Dolby"] {
        assert!(!lease.to_string().contains(name), "{name}");
    }
    server.text(lease["masterUrl"].as_str().unwrap()).await;
    let master = server.media.requests("master.m3u8").remove(0);
    assert!(master.contains("AudioStreamIndex=3&"), "{master}");

    // Somebody who asks for the dub gets it, and English words to go with it.
    let (sound, subtitles) = summary(&ada.lease(json!({ "audioIndex": 1 })).await);
    assert_eq!(sound[0], "Turkish, 7.1*");
    assert_eq!(subtitles[0], "English*");

    // English sound with a track of only the foreign lines.
    let mut forced = streams.clone();
    forced[8]["IsForced"] = json!(true);
    tracks(1, &forced);
    let (_, subtitles) = summary(&ada.lease(json!({})).await);
    assert_eq!(subtitles[0], "English, Signs*");
    assert_eq!(subtitles.join(" ").matches('*').count(), 1);

    // Nothing in English to prefer.
    tracks(
        1,
        &json!([
            { "Index": 1, "Type": "Audio", "Language": "kor", "Channels": 2, "IsDefault": true },
            { "Index": 2, "Type": "Subtitle", "Codec": "subrip", "Language": "chi", "IsDefault": true },
            { "Index": 3, "Type": "Subtitle", "Codec": "subrip", "Language": "ara", "IsForced": true }
        ]),
    );
    let (sound, subtitles) = summary(&ada.lease(json!({})).await);
    assert_eq!(sound, ["Korean, Stereo*"]);
    assert_eq!(subtitles, ["Arabic, Signs", "Chinese"]);
}

#[tokio::test]
async fn a_new_generation_ends_the_old_one_and_its_encoding() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let first = ada.lease(json!({})).await;
    let old_segment = server.first_segment(&first).await;
    assert_eq!(server.status(&old_segment).await, 200);

    let second = ada.lease(json!({ "replaces": reference(&first) })).await;
    assert_eq!(second["leaseId"], first["leaseId"]);
    assert_eq!(second["generation"], 2);
    let new_segment = server.first_segment(&second).await;
    assert_eq!(server.status(&old_segment).await, 403);
    assert_eq!(server.gate_status(&old_segment).await, 403);
    assert_eq!(server.status(&new_segment).await, 200);

    let stops = server.stops(1).await;
    let master = server.media.requests("master.m3u8").remove(0);
    let device = parameter("deviceId", &stops[0]);
    assert!(device.starts_with("strimi-"), "{stops:?}");
    assert_eq!(device, parameter("DeviceId", &master));
    assert!(stops[0].ends_with("playSessionId=play-1"), "{stops:?}");

    // The page that closed late, and the player that lost the race.
    let stale = ada
        .status(Method::POST, "/api/watch/stop", reference(&first))
        .await;
    assert_eq!(stale, 204);
    assert_eq!(server.status(&new_segment).await, 200);
    let body = json!({ "itemId": ITEM, "replaces": reference(&first) });
    let lost = ada.status(Method::POST, "/api/watch/leases", body).await;
    assert_eq!(lost, 409);

    let beacon = ada
        .send(Method::POST, "/api/watch/stop")
        .header(header::CONTENT_TYPE, "text/plain;charset=UTF-8")
        .body(reference(&second).to_string());
    assert_eq!(beacon.send().await.unwrap().status(), 204);
    assert_eq!(server.status(&new_segment).await, 403);
    assert!(server.stops(2).await[1].ends_with("playSessionId=play-2"));
}

#[tokio::test]
async fn an_encoding_that_does_not_stop_is_tried_again() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let lease = ada.lease(json!({})).await;
    server.media.failing_stops.store(1, Ordering::Relaxed);
    ada.status(Method::DELETE, "/api/watch/stop", reference(&lease))
        .await;
    let stops = server.stops(2).await;
    assert_eq!(stops[0], stops[1]);
}

#[tokio::test]
async fn every_way_to_revoke_refuses_the_very_next_request() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let other = server.sign_in("Grace").await;

    let lease = ada.lease(json!({})).await;
    let segment = server.first_segment(&lease).await;
    let revoke = format!(
        "/api/watch/leases/{}/revoke",
        lease["leaseId"].as_str().unwrap()
    );
    assert_eq!(other.status(Method::POST, &revoke, json!(null)).await, 404);
    assert_eq!(server.status(&segment).await, 200);
    assert_eq!(server.gate_status(&segment).await, 200);
    assert_eq!(ada.status(Method::POST, &revoke, json!(null)).await, 204);
    // Only the stream that was ended is told so. One that was overtaken may be asked for afresh.
    for (generation, code) in [(1, "lease_ended"), (9, "lease_replaced")] {
        let old = json!({ "leaseId": lease["leaseId"], "generation": generation });
        let answer = ada
            .send(Method::POST, "/api/watch/leases")
            .json(&json!({ "itemId": ITEM, "replaces": old }))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 409);
        assert_eq!(answer.json::<Value>().await.unwrap()["error"]["code"], code);
    }
    assert_eq!(server.status(&segment).await, 403);
    assert_eq!(server.gate_status(&segment).await, 403);
    let master = lease["masterUrl"].as_str().unwrap();
    assert_eq!(server.status(master).await, 403);

    for (method, path) in [
        (Method::DELETE, "/api/session"),
        (Method::POST, "/api/session/everywhere"),
    ] {
        let person = server.sign_in("Ada").await;
        let segment = server.first_segment(&person.lease(json!({})).await).await;
        assert_eq!(server.status(&segment).await, 200);
        assert_eq!(person.status(method, path, json!(null)).await, 204);
        assert_eq!(server.status(&segment).await, 403, "{path}");
        assert_eq!(server.gate_status(&segment).await, 403, "{path}");
    }
}

#[tokio::test]
async fn the_gate_answers_the_proxy_and_nobody_else() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let lease = ada.lease(json!({})).await;
    let segment = server.first_segment(&lease).await;

    let allowed = server.gate(&segment).send().await.unwrap();
    assert_eq!(allowed.status(), 200);
    assert_eq!(
        allowed.headers()["x-gate-path"],
        "/jf/Videos/item-1/hls1/main/0.ts?T=0"
    );
    let auth = &allowed.headers()["x-gate-upstream-auth"];
    assert_eq!(auth, &format!("MediaBrowser Token=\"{TOKEN}\""));
    assert_eq!(allowed.headers()["x-gate-content-type"], "video/mp2t");
    let font = lease["fonts"][0]["url"].as_str().unwrap();
    let font = server.gate(font).send().await.unwrap();
    assert_eq!(font.headers()["x-gate-content-type"], "font/ttf");

    let master = lease["masterUrl"].as_str().unwrap();
    assert_eq!(server.gate_status(master).await, 403);
    assert_eq!(server.gate_status(&format!("{segment}?x=1")).await, 401);
    let forged = segment.replace("segment.ts", "segment.jpg");
    assert_eq!(server.gate_status(&forged).await, 401);

    let url = format!("{}/api/internal/stream-gate", server.origin);
    let bare = || {
        server
            .http
            .get(&url)
            .header("x-forwarded-method", "GET")
            .header("x-forwarded-uri", &segment)
    };
    let wrong = bare().header("x-strimi-gate-secret", "wrong");
    let post = server
        .http
        .get(&url)
        .header("x-strimi-gate-secret", GATE_SECRET)
        .header("x-forwarded-method", "POST")
        .header("x-forwarded-uri", &segment);
    for request in [bare(), wrong, post] {
        let refused = request.send().await.unwrap();
        assert_eq!(refused.status(), 403);
        assert!(refused.headers().get("x-gate-path").is_none());
        assert!(refused.headers().get("x-gate-upstream-auth").is_none());
    }

    let open = Server::with(|config| config.gate_secret = None).await;
    let empty = open.gate(&segment).header("x-strimi-gate-secret", "");
    assert_eq!(empty.send().await.unwrap().status(), 403);
}

#[tokio::test]
async fn a_new_signing_key_keeps_old_streams_unless_told_to_drop_them() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let old = ada.lease(json!({})).await;
    let segment = server.first_segment(&old).await;
    let rotate = |drop| server.app.db.write(move |db| rotate_key(db, drop));
    rotate(false).await.unwrap();
    let new = ada.lease(json!({})).await;
    let kid = |lease: &Value| {
        let url = lease["masterUrl"].as_str().unwrap().to_owned();
        url.split('/').nth(3).unwrap().to_owned()
    };
    assert_ne!(kid(&old), kid(&new));
    assert_eq!(server.status(&segment).await, 200);
    rotate(true).await.unwrap();
    assert_eq!(server.status(&segment).await, 401);
    assert_eq!(server.gate_status(&segment).await, 401);
}

#[tokio::test]
async fn progress_belongs_to_the_open_lease() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let grace = server.sign_in("Grace").await;
    let lease = ada.lease(json!({})).await;
    let mut body = reference(&lease);
    body["title"] = json!("Harbor Lights");
    body["positionMs"] = json!(9000);
    body["durationMs"] = json!(24_000);
    let path = "/api/watch/progress";
    assert_eq!(grace.status(Method::POST, path, body.clone()).await, 409);
    assert_eq!(ada.status(Method::POST, path, body.clone()).await, 204);
    let rows = |person: Person| async move {
        let request = person.send(Method::GET, "/api/activity");
        let page: Value = request.send().await.unwrap().json().await.unwrap();
        page["rows"].clone()
    };
    let saved = rows(ada.clone()).await;
    assert_eq!(saved[0]["key"], ITEM);
    assert_eq!(saved[0]["positionMs"], 9000);
    assert_eq!(saved[0]["playing"], true);
    assert_eq!(rows(grace).await, json!([]));

    ada.status(Method::POST, "/api/watch/stop", reference(&lease))
        .await;
    assert_eq!(rows(ada.clone()).await[0]["playing"], false);
    assert_eq!(ada.status(Method::POST, path, body).await, 409);
}

/// The code of a refusal, or nothing when it was allowed.
fn code<T>(result: Result<T, Error>) -> Option<&'static str> {
    match result {
        Ok(_) => None,
        Err(Error::Refused { code, .. }) => Some(code),
        Err(error) => panic!("{error}"),
    }
}

/// Everything here is told the time, so a minute and a half passes at once.
#[tokio::test]
async fn a_stream_lives_only_while_its_player_is_heard_from() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let lease = ada.lease(json!({})).await;
    let segment = server.first_segment(&lease).await;
    let id = lease["leaseId"].as_str().unwrap().to_owned();
    let expires_at = lease["expiresAt"].as_i64().unwrap();
    let start = expires_at - LEASE_SECONDS;
    let place = move |ms: i64| {
        let mut body = reference(&lease);
        body["title"] = json!("Harbor Lights");
        body["positionMs"] = json!(ms);
        body["durationMs"] = json!(24_000);
        serde_json::from_value(body).unwrap()
    };
    server
        .app
        .db
        .write(move |db| {
            let user: String =
                db.query_row("SELECT id FROM users WHERE name = 'Ada'", [], |row| {
                    row.get(0)
                })?;
            let playing = |at| activity_rows(db, &user, at).unwrap()[0].playing;
            let saved = |at| activity_rows(db, &user, at).unwrap()[0].position_ms;

            // Saying where the film is moves the deadline.
            let at = start + LIVE_SECONDS - 1;
            assert_eq!(code(save_progress(db, &user, &place(9_000), at)), None);
            let at = at + LIVE_SECONDS - 1;
            assert_eq!(code(authorize(db, &segment, at)), None);
            assert!(playing(at));

            // So does a heartbeat. The film is paused then, and not called playing.
            assert_eq!(code(renew(db, &user, &id, 1, at)), None);
            let at = at + LIVE_SECONDS - 1;
            assert_eq!(code(authorize(db, &segment, at)), None);
            assert!(!playing(at));

            // After the deadline nothing is served or saved, and it stays that way.
            for late in [at + 1, at + 2, at + LIVE_SECONDS] {
                assert_eq!(code(authorize(db, &segment, late)), Some("stream_ended"));
                assert_eq!(code(renew(db, &user, &id, 1, late)), Some("stream_lapsed"));
                let late_place = save_progress(db, &user, &place(20_000), late);
                assert_eq!(code(late_place), Some("stream_lapsed"));
                assert_eq!(code(authorize(db, &segment, late)), Some("stream_ended"));
                assert_eq!(saved(late), 9_000);
            }

            // However often it is heard from, a stream never outlives its lease.
            db.execute("UPDATE watch_leases SET live_until = expires_at", [])?;
            assert_eq!(code(renew(db, &user, &id, 1, expires_at - 1)), None);
            assert_eq!(
                code(save_progress(db, &user, &place(20_000), expires_at)),
                Some("stream_lapsed")
            );
            assert_eq!(saved(expires_at), 9_000);
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_late_heartbeat_brings_nothing_back() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let grace = server.sign_in("Grace").await;
    let beat = |person: &Person, lease: &Value| {
        let request = person
            .send(Method::POST, "/api/watch/heartbeat")
            .json(&reference(lease));
        async move {
            let answer = request.send().await.unwrap();
            let status = answer.status().as_u16();
            let body: Value = answer.json().await.unwrap_or_default();
            let code = body["error"]["code"].as_str().unwrap_or_default();
            (status, code.to_owned())
        }
    };
    let ended = (409, "stream_ended".to_owned());
    let lapsed = (409, "stream_lapsed".to_owned());

    let first = ada.lease(json!({})).await;
    assert_eq!(beat(&ada, &first).await.0, 204);
    assert_eq!(beat(&grace, &first).await.0, 409);

    // Replaced: only the newer generation can be kept open.
    let old = server.first_segment(&first).await;
    let second = ada.lease(json!({ "replaces": reference(&first) })).await;
    assert_eq!(beat(&ada, &first).await, ended);
    assert_eq!(server.status(&old).await, 403);
    assert_eq!(beat(&ada, &second).await.0, 204);

    // Ended from another device.
    let segment = server.first_segment(&second).await;
    let id = second["leaseId"].as_str().unwrap();
    let path = format!("/api/watch/leases/{id}/revoke");
    assert_eq!(ada.status(Method::POST, &path, json!(null)).await, 204);
    assert_eq!(beat(&ada, &second).await, ended);
    assert_eq!(server.status(&segment).await, 403);

    // Left alone. Its encoding is stopped without anybody asking, and the
    // player may have a new stream, because nobody ended the old one.
    let third = ada.lease(json!({})).await;
    let segment = server.first_segment(&third).await;
    let stops = server.stops(2).await.len();
    server
        .app
        .db
        .write(|db| {
            db.execute(
                "UPDATE watch_leases SET live_until = ?1 WHERE revoked_at IS NULL",
                [now()],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(server.status(&segment).await, 403);
    assert_eq!(server.gate_status(&segment).await, 403);
    assert_eq!(beat(&ada, &third).await, lapsed);
    server.stops(stops + 1).await;
    assert_eq!(beat(&ada, &third).await, lapsed);
    assert_eq!(server.status(&segment).await, 403);
    let again = json!({ "itemId": ITEM, "replaces": reference(&third) });
    let answer = ada.send(Method::POST, "/api/watch/leases").json(&again);
    let answer: Value = answer.send().await.unwrap().json().await.unwrap();
    assert_eq!(answer["error"]["code"], "lease_replaced");
}

#[tokio::test]
async fn preferences_are_checked_and_kept() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let path = "/api/preferences";
    let mut wanted = json!({ "theme": "light", "autoPlayNext": true, "subtitles":
        { "size": "XL", "weight": "bold", "backdrop": "pill", "lift": 12 } });
    assert_eq!(ada.status(Method::PUT, path, wanted.clone()).await, 200);
    let saved = ada.send(Method::GET, path).send().await.unwrap();
    assert_eq!(saved.json::<Value>().await.unwrap(), wanted);
    wanted["subtitles"]["lift"] = json!(31);
    assert_eq!(ada.status(Method::PUT, path, wanted.clone()).await, 400);
    wanted["subtitles"] = json!({ "size": "HUGE" });
    assert_eq!(ada.status(Method::PUT, path, wanted).await, 422);
}

#[tokio::test]
async fn another_site_cannot_write() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let attempt = |name: &'static str, value: String| {
        ada.send(Method::POST, "/api/session/everywhere")
            .header(name, value)
            .send()
    };
    for (name, value) in [
        ("origin", "https://elsewhere.example"),
        ("origin", "null"),
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-site", "same-site"),
    ] {
        let refused = attempt(name, value.into()).await.unwrap();
        assert_eq!(refused.status(), 403, "{name}: {value}");
    }
    let own = attempt("origin", server.origin.clone()).await.unwrap();
    assert_eq!(own.status(), 204);
}

#[tokio::test]
async fn guests_only_get_in_when_it_is_a_demo() {
    let server = Server::start().await;
    let post = |server: &Server| {
        let url = format!("{}/api/session/demo", server.origin);
        server.http.post(url).send()
    };
    assert_eq!(post(&server).await.unwrap().status(), 404);
    let demo = Server::with(|config| config.demo = true).await;
    assert_eq!(post(&demo).await.unwrap().status(), 204);
    let capabilities: Value = serde_json::from_str(&demo.text("/api/capabilities").await).unwrap();
    assert_eq!(capabilities["mode"], "demo");
    assert_eq!(capabilities["streaming"]["available"], true);
    assert_eq!(capabilities["cast"]["available"], false);
}

#[tokio::test]
async fn the_web_app_can_come_from_a_directory() {
    let web = tempfile::tempdir().unwrap();
    std::fs::create_dir(web.path().join("assets")).unwrap();
    std::fs::write(web.path().join("index.html"), "<p>home</p>").unwrap();
    std::fs::write(web.path().join("assets/index.js"), "code").unwrap();
    let web_dir = web.path().to_owned();
    let server = Server::with(|config| config.web_dir = Some(web_dir)).await;
    for page in ["/", "/app", "/app/watch/item-1"] {
        assert_eq!(server.text(page).await, "<p>home</p>", "{page}");
    }
    for missing in [
        "/nope",
        "/../Cargo.toml",
        "/%2e%2e/x",
        "/.hidden",
        "/assets/",
    ] {
        assert_eq!(server.status(missing).await, 404, "{missing}");
    }
    assert_eq!(server.text("/assets/index.js").await, "code");
    assert_eq!(server.text("/healthz").await, "{\"ok\":true}");
}

#[tokio::test]
async fn the_healthcheck_needs_no_certificates() {
    let server = Server::start().await;
    let ask = |address: String| {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_strimi-server"))
            .args(["healthcheck", "--bind", &address])
            .env_clear()
            .env("SSL_CERT_FILE", "/nonexistent")
            .env("SSL_CERT_DIR", "/nonexistent")
            .output()
    };
    let address = server.origin.replace("http://", "");
    let well = ask(address.clone()).await.unwrap();
    assert!(well.status.success(), "{well:?}");
    let port = address.split_once(':').unwrap().1;
    let everywhere = ask(format!("0.0.0.0:{port}")).await.unwrap();
    assert!(everywhere.status.success(), "{everywhere:?}");
    let media = ask(server.media_origin.replace("http://", ""))
        .await
        .unwrap();
    assert!(!media.status.success());
}

#[tokio::test]
async fn guests_and_people_do_not_share_names() {
    let server = Server::start().await;
    let guest = server
        .app
        .db
        .write(|db| create_user(db, "Ada", "guest"))
        .await
        .unwrap();
    let ada = server.sign_in("Ada").await;
    let me = ada.send(Method::GET, "/api/session").send().await.unwrap();
    let me: Value = me.json().await.unwrap();
    assert_eq!(me["user"]["role"], "owner", "not the guest {guest}");
}

const ALICE: Option<&str> = Some("jf-alice");
const BOB: Option<&str> = Some("jf-bob");

#[tokio::test]
async fn everybody_is_asked_for_as_themselves() {
    // Even with a shared user set, somebody linked never becomes them.
    let shared = |config: &mut Config| {
        config.upstream.as_mut().unwrap().user_id = Some("jf-shared".into());
    };
    let server = Server::with(shared).await;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let bob = server.sign_in_as("Bob", BOB).await;
    let sam = server.sign_in("Sam").await;
    server
        .media
        .put("jf-alice", ITEM, 9_000, "2026-12-01T10:00:00.1234567Z");
    server
        .media
        .put("jf-shared", ITEM, 5_000, "2026-12-01T10:00:00Z");

    for (person, user, resume_ms) in [
        (&alice, "jf-alice", 9_000),
        (&bob, "jf-bob", 0),
        // Not linked, so the shared library is shown, but nobody's place in it.
        (&sam, "jf-shared", 0),
    ] {
        server.media.seen.lock().unwrap().clear();
        person.json("/api/titles").await;
        let title = person.json(&format!("/api/titles/{ITEM}")).await;
        assert_eq!(title["resumeMs"], resume_ms, "{user}");
        let image = format!("/api/library/image/{UNLISTED}?kind=primary&maxWidth=320");
        assert_eq!(person.status(Method::GET, &image, json!(null)).await, 200);
        let lease = person.lease(json!({})).await;
        assert_eq!(lease["resumeMs"], resume_ms, "{user}");
        let asked = server.media.requests("/jf/");
        let calls: Vec<_> = asked
            .iter()
            .filter(|line| !line.contains("/Sessions/") && !line.contains("/Users/Me"))
            .collect();
        for route in ["/Items?", "/Images/", "/PlaybackInfo", "/MediaSegments/"] {
            assert!(calls.iter().any(|line| line.contains(route)), "{route}");
        }
        for line in calls {
            assert!(line.ends_with(&format!("userId={user}")), "{user}: {line}");
        }
        person.at(&lease, 7_000, false).await;
        person.stop(&lease).await;
        server.media.told(3).await;
        let stop = server.stops(1).await.remove(0);
        let linked = user != "jf-shared";
        assert_eq!(stop.ends_with(&format!("userId={user}")), linked, "{stop}");
        sleep(Duration::from_millis(100)).await;
        for (line, _) in server.media.told.lock().unwrap().drain(..) {
            assert_eq!(line.ends_with(&format!("?userId={user}")), linked, "{line}");
            assert!(linked || !line.contains("UserData"), "{line}");
        }
    }
    let places = server.media.places.lock().unwrap();
    let ticks =
        |user: &str| places[&(user.to_owned(), ITEM.to_owned())]["PlaybackPositionTicks"].clone();
    assert_eq!(ticks("jf-alice"), 70_000_000);
    assert_eq!(ticks("jf-bob"), 70_000_000);
    assert_eq!(
        ticks("jf-shared"),
        50_000_000,
        "the shared user watched nothing"
    );
}

#[tokio::test]
async fn nobody_becomes_the_shared_user_when_links_are_required() {
    let server = Server::with(|config| {
        config.require_viewer_binding = true;
        config.upstream.as_mut().unwrap().user_id = Some("jf-shared".into());
    })
    .await;
    let sam = server.sign_in("Sam").await;
    for (method, path) in [
        (Method::GET, "/api/titles".to_owned()),
        (Method::GET, format!("/api/titles/{ITEM}")),
        (
            Method::GET,
            format!("/api/library/image/{ITEM}?kind=primary&maxWidth=320"),
        ),
        (Method::POST, "/api/watch/leases".to_owned()),
    ] {
        let request = sam.send(method, &path).json(&json!({ "itemId": ITEM }));
        let answer = request.send().await.unwrap();
        assert_eq!(answer.status(), 403, "{path}");
        let answer: Value = answer.json().await.unwrap();
        assert_eq!(answer["error"]["code"], "viewer_not_linked");
    }
    assert_eq!(server.media.requests("/jf/"), Vec::<String>::new());

    // Linked later, the same session works at once.
    server.sign_in_as("Sam", ALICE).await;
    server.media.seen.lock().unwrap().clear();
    sam.lease(json!({})).await;
    assert!(server.media.requests("jf-shared").is_empty());
}

#[tokio::test]
async fn a_title_past_the_end_of_the_list_opens_by_its_id() {
    let server = Server::start().await;
    let alice = server.sign_in_as("Alice", ALICE).await;
    server
        .media
        .put("jf-alice", UNLISTED, 9_123, "2026-12-01T10:00:00Z");
    let list = alice.json("/api/titles").await;
    let list = list["titles"].as_array().unwrap();
    assert!(list.iter().all(|title| title["id"] != UNLISTED));
    let title = alice.json(&format!("/api/titles/{UNLISTED}")).await;
    assert_eq!(
        title,
        json!({
            "id": UNLISTED, "title": "Harbour Patrol, S9\u{a0}E14", "kind": "episode",
            "seriesName": "Harbour Patrol", "seasonNumber": 9, "episodeNumber": 14,
            "year": 2026, "overview": null, "runtimeMs": 24_000, "resumeMs": 9_123,
            "played": false, "hasPrimaryArt": true, "hasBackdropArt": false,
            "mediaSources": [{ "id": "src", "name": "Harbor Lights", "container": "mkv",
                "runtimeMs": 24_000, "bitrate": 8_000_000, "size": 24_000_000 }],
        })
    );
    let lease = alice.lease(json!({ "itemId": UNLISTED })).await;
    assert_eq!(lease["title"], title["title"]);
    assert_eq!(lease["resumeMs"], 9_123);
    assert!(lease["nextEpisode"].is_null());
    assert!(lease["finale"].is_null());
    assert_eq!(lease["nextEpisodeGap"]["seasonNumber"], 9);
    assert_eq!(lease["nextEpisodeGap"]["episodeNumber"], 15);
    assert_eq!(lease["trickplay"]["count"], 4000);
    assert_eq!(lease["trickplay"]["urls"].as_array().unwrap().len(), 1000);
    for (path, status) in [
        ("/api/titles/item-540", 404),
        ("/api/titles/..%2fUsers", 400),
    ] {
        assert_eq!(alice.status(Method::GET, path, json!(null)).await, status);
        assert_eq!(server.status(path).await, 401);
    }
}

#[tokio::test]
async fn artwork_is_a_picture_and_nothing_else() {
    let server = Server::start().await;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let path = |rest: &str| format!("/api/library/image/{UNLISTED}?{rest}");
    let good = path("kind=primary&maxWidth=320");
    assert_eq!(server.status(&good).await, 401);
    assert!(server.media.requests("/Images/").is_empty());

    let answer = alice.send(Method::GET, &good).send().await.unwrap();
    assert_eq!(answer.status(), 200);
    let headers = answer.headers().clone();
    assert_eq!(headers[header::CONTENT_TYPE], "image/webp");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(headers[header::CACHE_CONTROL], "private, max-age=3600");
    assert_eq!(
        headers[header::CONTENT_SECURITY_POLICY],
        "default-src 'none'; sandbox"
    );
    assert!(headers.get(header::SET_COOKIE).is_none());
    assert_eq!(answer.text().await.unwrap(), "picture");
    assert_eq!(
        server.media.requests("/Images/"),
        ["GET /jf/Items/item-539/Images/Primary?maxWidth=320&quality=90&userId=jf-alice"]
    );

    for (rest, status) in [
        // The media server answers this one with a page.
        ("kind=primary&maxWidth=640", 502),
        ("kind=backdrop&maxWidth=1280", 404),
        ("kind=primary&maxWidth=321", 400),
        ("kind=logo&maxWidth=320", 400),
        ("kind=primary", 400),
        ("", 400),
    ] {
        let answer = alice.send(Method::GET, &path(rest)).send().await.unwrap();
        assert_eq!(answer.status(), status, "{rest}");
        assert_eq!(answer.headers()[header::CACHE_CONTROL], "no-store");
    }
}

#[tokio::test]
async fn the_media_server_hears_what_a_player_does() {
    let server = Server::start().await;
    let media = &server.media;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let user = "?userId=jf-alice";
    let session = |step: &str| format!("/jf/Sessions/Playing{step}{user}");
    let saves = format!("/jf/UserItems/{ITEM}/UserData{user}");
    let playing = |play: &str, ticks: i64, paused: bool| {
        json!({ "ItemId": ITEM, "MediaSourceId": "src", "PlaySessionId": play,
            "PositionTicks": ticks, "IsPaused": paused, "CanSeek": true,
            "PlayMethod": "Transcode" })
    };
    let progress = |play: &str, ticks: i64, paused: bool, event: &str| {
        let mut body = playing(play, ticks, paused);
        body["EventName"] = json!(event);
        (session("/Progress"), body)
    };

    let first = alice.lease(json!({})).await;
    let told = media.told(1).await;
    assert_eq!(told, [(session(""), playing("play-1", 0, false))]);
    let started = now();
    let mut seen = 1;
    for (ms, paused, event) in [
        (6_000, false, "timeupdate"),
        (8_000, true, "pause"),
        (8_200, true, "timeupdate"),
        (8_500, false, "unpause"),
    ] {
        alice.at(&first, ms, paused).await;
        let told = media.told(seen + 2).await;
        assert_eq!(told[seen], progress("play-1", ms * 10_000, paused, event));
        let (line, body) = &told[seen + 1];
        assert_eq!(line, &saves);
        assert_eq!(body["PlaybackPositionTicks"], ms * 10_000);
        assert_eq!(body.get("Played"), None);
        let day = body["LastPlayedDate"].as_str().unwrap();
        assert!(day.ends_with('Z') && day.len() == 20 && now() - started < 30);
        seen += 2;
    }

    // Another quality: the same sitting goes on under the new play session.
    let second = alice.lease(json!({ "replaces": reference(&first) })).await;
    assert_eq!(second["resumeMs"], 8_500);
    let switched = media.told(seen + 2).await;
    assert_eq!(switched[seen].0, session("/Stopped"));
    assert_eq!(switched[seen].1["PlaySessionId"], "play-1");
    assert_eq!(
        switched[seen + 1],
        (session(""), playing("play-2", 85_000_000, false))
    );
    seen += 2;
    server.watched_until_credits(&second).await;
    alice.at(&second, 22_000, false).await;
    let told = media.told(seen + 2).await;
    let expected = progress("play-2", 220_000_000, false, "timeupdate");
    assert_eq!(told[seen], expected);
    assert_eq!(told[seen + 1].1["Played"], true);
    assert_eq!(told[seen + 1].1["PlaybackPositionTicks"], 0);
    seen += 2;

    // The credits run on, through one more change. It was watched once.
    let third = alice.lease(json!({ "replaces": reference(&second) })).await;
    assert_eq!(third["resumeMs"], 0);
    let switched = media.told(seen + 2).await;
    assert_eq!(switched[seen].0, session("/Stopped"));
    assert_eq!(switched[seen].1["PlaySessionId"], "play-2");
    assert_eq!(
        switched[seen + 1],
        (session(""), playing("play-3", 220_000_000, false))
    );
    seen += 2;
    for ms in [23_000, 24_000] {
        alice.at(&third, ms, false).await;
        let told = media.told(seen + 1).await;
        let expected = progress("play-3", ms * 10_000, false, "timeupdate");
        assert_eq!(told[seen], expected);
        seen += 1;
    }
    alice.stop(&third).await;
    alice.stop(&third).await;
    let told = media.told(seen + 1).await;
    let stopped = json!({ "ItemId": ITEM, "MediaSourceId": "src", "PlaySessionId": "play-3",
        "PositionTicks": 240_000_000 });
    assert_eq!(told[seen], (session("/Stopped"), stopped));
    server.stops(3).await;
    sleep(Duration::from_millis(200)).await;
    let told = media.told(seen + 1).await;
    assert_eq!(told.len(), seen + 1, "{told:?}");
    let watched = told.iter().filter(|(_, body)| body["Played"] == true);
    assert_eq!(watched.count(), 1);

    // All of it from one browser, the one whose encodings are stopped.
    let device = parameter("deviceId", &server.stops(3).await[0]);
    let identity = format!(
        "MediaBrowser Token=\"{TOKEN}\", Client=\"Strimi\", Device=\"Strimi Web\", \
         DeviceId=\"{}\", Version=\"0.1.0\"",
        device
    );
    let devices = media.devices.lock().unwrap();
    assert!(devices.iter().all(|one| *one == identity), "{devices:?}");
}

#[tokio::test]
async fn a_closing_page_leaves_its_place_behind() {
    let server = Server::start().await;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let lease = alice.lease(json!({})).await;
    let mut body = reference(&lease);
    body["progress"] = place(&lease, 7_777, false);
    let beacon = alice
        .send(Method::POST, "/api/watch/stop")
        .header(header::CONTENT_TYPE, "text/plain;charset=UTF-8")
        .body(body.to_string());
    assert_eq!(beacon.send().await.unwrap().status(), 204);
    let told = server.media.told(4).await;
    let save = told.iter().find(|(line, _)| line.contains("UserData"));
    assert_eq!(save.unwrap().1["PlaybackPositionTicks"], 77_770_000);
    let (line, last) = told.last().unwrap();
    assert!(line.contains("/Stopped?"));
    assert_eq!(last["PositionTicks"], 77_770_000);
    assert_eq!(alice.lease(json!({})).await["resumeMs"], 7_777);
}

#[tokio::test]
async fn the_later_of_two_places_counts() {
    let server = Server::start().await;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let lease = alice.lease(json!({})).await;
    alice.at(&lease, 9_000, true).await;
    server.media.told(3).await;
    let resume = || async { alice.lease(json!({})).await["resumeMs"].clone() };
    assert_eq!(resume().await, 9_000);
    let put = |ms, at| server.media.put("jf-alice", ITEM, ms, at);
    put(4_000, "2020-01-01T00:00:00Z");
    assert_eq!(resume().await, 9_000, "ours is later");
    put(12_345, "2099-01-01T00:00:00.5Z");
    assert_eq!(resume().await, 12_345, "theirs is later");
    // Another app took it off the list, and left our date on it (both Z and Jellyfin .0000000Z).
    let told = server.media.told(3).await;
    let ours = told
        .iter()
        .find_map(|(_, body)| body["LastPlayedDate"].as_str())
        .unwrap();
    put(0, ours);
    assert_eq!(resume().await, 0, "on a tie theirs counts");
    let jellyfin_whole = format!("{}.0000000Z", ours.trim_end_matches('Z'));
    put(0, &jellyfin_whole);
    assert_eq!(
        resume().await,
        0,
        "on a Jellyfin .0000000Z tie theirs counts too"
    );
}

#[tokio::test]
async fn a_place_that_did_not_arrive_is_sent_again() {
    let server = Server::start().await;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let lease = alice.lease(json!({})).await;
    server.media.failing_places.store(1, Ordering::Relaxed);
    alice.at(&lease, 9_000, true).await;
    alice.stop(&lease).await;
    server.media.told(3).await;
    // Meanwhile it is remembered here, and what came after waits its turn.
    assert_eq!(alice.lease(json!({})).await["resumeMs"], 9_000);
    let told = server.media.told(7).await;
    let saved = told.iter().filter(|(line, _)| line.contains("UserData"));
    let ticks: Vec<_> = saved
        .map(|(_, body)| body["PlaybackPositionTicks"].clone())
        .collect();
    assert_eq!(ticks, [90_000_000, 90_000_000]);
    assert!(told.last().unwrap().0.contains("/Stopped?"), "{told:?}");
}

#[tokio::test]
async fn watching_again_keeps_the_newer_place_and_that_it_was_watched() {
    let server = Server::start().await;
    let media = &server.media;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let first = alice.lease(json!({})).await;
    media.failing_places.store(1, Ordering::Relaxed);
    server.watched_until_credits(&first).await;
    alice.at(&first, 22_000, false).await;
    let told = media.told(3).await;
    let (_, lost) = told
        .iter()
        .find(|(line, _)| line.contains("UserData"))
        .unwrap();
    assert_eq!(lost["Played"], true);
    let earlier = lost["LastPlayedDate"].as_str().unwrap().to_owned();
    // Dates are whole seconds, and the second try is four seconds away.
    sleep(Duration::from_millis(1_100)).await;

    let second = alice.lease(json!({})).await;
    assert_ne!(second["leaseId"], first["leaseId"]);
    alice.at(&second, 8_500, false).await;
    // Two starts, one place each, and the first place told once more.
    media.told(7).await;
    sleep(Duration::from_millis(200)).await;

    let key = ("jf-alice".to_owned(), ITEM.to_owned());
    let kept = media.places.lock().unwrap()[&key].clone();
    assert_eq!(kept["PlaybackPositionTicks"], 85_000_000);
    assert_eq!(kept["Played"], true);
    assert!(kept["LastPlayedDate"].as_str().unwrap() > earlier.as_str());
    let told = media.told(7).await;
    let saves = told.iter().filter(|(line, _)| line.contains("UserData"));
    assert_eq!(saves.count(), 2, "the older place is not tried again");
    assert_eq!(alice.lease(json!({})).await["resumeMs"], 8_500);
}

#[tokio::test]
async fn going_back_from_the_credits_still_says_it_was_watched() {
    let server = Server::start().await;
    let media = &server.media;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let lease = alice.lease(json!({})).await;
    media.failing_places.store(1, Ordering::Relaxed);
    server.watched_until_credits(&lease).await;
    alice.at(&lease, 22_000, false).await;
    media.told(3).await;
    alice.at(&lease, 8_500, false).await;
    let told = media.told(5).await;
    let (line, body) = &told[4];
    assert!(line.contains("UserData"), "{told:?}");
    assert_eq!(body["PlaybackPositionTicks"], 85_000_000);
    assert_eq!(body["Played"], true);
}

#[tokio::test]
async fn one_persons_token_never_speaks_for_another() {
    let server = Server::start().await;
    *server.media.owner.lock().unwrap() = Some("jf-alice");
    let alice = server.sign_in_as("Alice", ALICE).await;
    let bob = server.sign_in_as("Bob", BOB).await;
    let lease = bob.lease(json!({})).await;
    bob.at(&lease, 9_000, false).await;
    bob.stop(&lease).await;
    let told = server.media.told(1).await;
    assert!(told[0].0.ends_with("/UserData?userId=jf-bob"), "{told:?}");
    alice.lease(json!({})).await;
    let told = server.media.told(2).await;
    assert_eq!(told[1].0, "/jf/Sessions/Playing?userId=jf-alice");
}

#[tokio::test]
async fn another_program_can_hand_somebody_over() {
    let server = Server::start().await;
    let hand = |secret: &'static str, name: &str, user: &str| {
        let request = server
            .http
            .post(format!("{}/api/internal/viewer-handoff", server.origin))
            .header("x-strimi-gate-secret", secret)
            .json(&json!({ "name": name, "upstreamUserId": user }));
        async move {
            let answer = request.send().await.unwrap();
            let status = answer.status().as_u16();
            (status, answer.json::<Value>().await.unwrap())
        }
    };
    for secret in ["", "wrong"] {
        assert_eq!(hand(secret, "Alice", "jf-alice").await.0, 403);
    }
    let (status, answer) = hand(GATE_SECRET, "Alice", "jf-alice").await;
    assert_eq!(status, 201);
    let left = answer["expiresAt"].as_i64().unwrap() - now();
    assert!((100..=120).contains(&left), "{left}");
    let code = answer["code"].as_str().unwrap();
    let alice = server.enter(code).await;
    let me = json!({ "user": { "name": "Alice", "role": "friend" } });
    assert_eq!(alice.me().await, me);
    let again = server
        .http
        .post(format!("{}/api/session", server.origin))
        .json(&json!({ "code": code }));
    assert_eq!(again.send().await.unwrap().status(), 401);

    // Known by who they are there, and called what they are called now.
    let (_, renamed) = hand(GATE_SECRET, "Alice B", "jf-alice").await;
    let same = server.enter(renamed["code"].as_str().unwrap()).await;
    let me = json!({ "user": { "name": "Alice B", "role": "friend" } });
    for person in [&same, &alice] {
        assert_eq!(person.me().await, me);
    }
    alice.lease(json!({})).await;
    assert!(!server.media.requests("/Users/jf-alice/Items/").is_empty());

    for (name, user, status, code) in [
        ("Carol", "nobody", 404, "viewer_not_found"),
        ("Carol", "a/../b", 400, "bad_viewer"),
        (" ", "jf-carol", 400, "bad_viewer"),
    ] {
        let (answered, body) = hand(GATE_SECRET, name, user).await;
        assert_eq!((answered, &body["error"]["code"]), (status, &json!(code)));
    }
    let closed = Server::with(|config| config.gate_secret = None).await;
    let request = closed
        .http
        .post(format!("{}/api/internal/viewer-handoff", closed.origin))
        .header("x-strimi-gate-secret", "")
        .json(&json!({ "name": "Alice", "upstreamUserId": "jf-alice" }));
    assert_eq!(request.send().await.unwrap().status(), 403);
}

#[tokio::test]
async fn two_people_with_one_name_stay_two_people() {
    let server = Server::start().await;
    let first = server.handed_over("Sam", "jf-sam").await;
    let second = server.handed_over("Sam", "jf-other-sam").await;
    let me = json!({ "user": { "name": "Sam", "role": "friend" } });
    for sam in [&first, &second] {
        assert_eq!(sam.me().await, me);
    }
    let users: i64 = server
        .app
        .db
        .read(|db| {
            Ok(db.query_row(
                "SELECT COUNT(DISTINCT id) FROM users WHERE name = 'Sam'
                   AND upstream_user_id IN ('jf-sam', 'jf-other-sam')",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(users, 2);

    // Each has a place of their own.
    let lease = first.lease(json!({})).await;
    first.at(&lease, 9_000, true).await;
    let mine = first.json("/api/activity").await;
    assert_eq!(mine["rows"].as_array().unwrap().len(), 1);
    assert_eq!(second.json("/api/activity").await["rows"], json!([]));
    let theirs = second.lease(json!({})).await;
    assert_eq!(theirs["resumeMs"], 0);
    assert_eq!(first.lease(json!({})).await["resumeMs"], 9_000);
    for user in ["jf-sam", "jf-other-sam"] {
        let asked = server.media.requests(&format!("/Users/{user}/Items/"));
        assert!(!asked.is_empty(), "{user}");
    }

    // And streams of their own, that the other one cannot reach.
    let segment = server.first_segment(&theirs).await;
    let revoke = format!(
        "/api/watch/leases/{}/revoke",
        theirs["leaseId"].as_str().unwrap()
    );
    assert_eq!(first.status(Method::POST, &revoke, json!(null)).await, 404);
    let everywhere = first.status(Method::POST, "/api/session/everywhere", json!(null));
    assert_eq!(everywhere.await, 204);
    assert_eq!(server.status(&segment).await, 200);
    assert_eq!(second.me().await, me);

    // From the command line that name alone does not say who is meant.
    for (user, expected) in [(None, "name_shared"), (Some("jf-third-sam"), "name_taken")] {
        let made = server
            .app
            .db
            .write(move |db| create_sign_in_code(db, "Sam", user))
            .await;
        assert_eq!(code(made), Some(expected));
    }
}

#[tokio::test]
async fn another_program_can_end_everything_of_one_viewer() {
    let server = Server::start().await;
    let revoke = |secret: Option<&'static str>, body: Value| {
        let mut request = server
            .http
            .post(format!("{}/api/internal/viewer-revoke", server.origin))
            .json(&body);
        if let Some(secret) = secret {
            request = request.header("x-strimi-gate-secret", secret);
        }
        async move { request.send().await.unwrap().status().as_u16() }
    };
    let alice = server.handed_over("Alice", "jf-alice").await;
    let phone = server.handed_over("Alice", "jf-alice").await;
    let bob = server.handed_over("Bob", "jf-bob").await;
    let lease = alice.lease(json!({})).await;
    let segment = server.first_segment(&lease).await;
    let bobs = bob.lease(json!({})).await;
    let bobs_segment = server.first_segment(&bobs).await;
    let (_, waiting) = server.hand_over("Alice", "jf-alice").await;

    let body = json!({ "upstreamUserId": "jf-alice" });
    for secret in [None, Some(""), Some("wrong")] {
        assert_eq!(revoke(secret, body.clone()).await, 403);
    }
    for (body, status) in [
        (json!({ "upstreamUserId": "a/../b" }), 400),
        (
            json!({ "upstreamUserId": "jf-alice", "name": "Alice" }),
            422,
        ),
        (json!({}), 422),
        (json!({ "upstreamUserId": "jf-never-here" }), 204),
    ] {
        assert_eq!(revoke(Some(GATE_SECRET), body).await, status);
    }
    assert_eq!(server.status(&segment).await, 200, "nothing has ended yet");

    // The same answer again when there is nothing left to end.
    for _ in 0..2 {
        assert_eq!(revoke(Some(GATE_SECRET), body.clone()).await, 204);
    }
    let nobody = json!({ "user": null });
    for person in [&alice, &phone] {
        assert_eq!(person.json("/api/session").await, nobody);
        let beat = person.status(Method::POST, "/api/watch/heartbeat", reference(&lease));
        assert_eq!(beat.await, 401);
    }
    assert_eq!(server.status(&segment).await, 403);
    assert_eq!(server.gate_status(&segment).await, 403);
    let stops = server.stops(1).await;
    assert_eq!(parameter("playSessionId", &stops[0]), "play-1");
    let late = server
        .http
        .post(format!("{}/api/session", server.origin))
        .json(&json!({ "code": waiting["code"] }));
    assert_eq!(
        late.send().await.unwrap().status(),
        401,
        "a code from before"
    );

    // Bob watches on.
    let me = json!({ "user": { "name": "Bob", "role": "friend" } });
    assert_eq!(bob.me().await, me);
    let beat = bob.status(Method::POST, "/api/watch/heartbeat", reference(&bobs));
    assert_eq!(beat.await, 204);
    assert_eq!(server.status(&bobs_segment).await, 200);
    assert_eq!(server.stops(1).await.len(), 1);

    // Handed over again, Alice is back, and what was open stays closed.
    let back = server.handed_over("Alice", "jf-alice").await;
    assert_ne!(back.json("/api/session").await, nobody);
    assert_eq!(server.status(&segment).await, 403);

    let closed = Server::with(|config| config.gate_secret = None).await;
    let request = closed
        .http
        .post(format!("{}/api/internal/viewer-revoke", closed.origin))
        .header("x-strimi-gate-secret", "")
        .json(&body);
    assert_eq!(request.send().await.unwrap().status(), 403);
}

#[tokio::test]
async fn a_code_from_the_command_line_can_name_the_viewer() {
    let server = Server::start().await;
    let run = |args: &[&str]| {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_strimi-server"))
            .arg("sign-in-code")
            .args(args)
            .arg("--data-dir")
            .arg(server.dir.path().join("data"))
            .env(
                "STRIMI_MEDIA_UPSTREAM_URL",
                format!("{}/jf", server.media_origin),
            )
            .env("STRIMI_MEDIA_UPSTREAM_TOKEN", TOKEN)
            .output()
    };
    let made = run(&["Alice", "--upstream-user", "jf-alice"])
        .await
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let code = String::from_utf8(made.stdout).unwrap();
    let alice = server.enter(code.trim()).await;
    let me = json!({ "user": { "name": "Alice", "role": "owner" } });
    assert_eq!(alice.me().await, me);
    alice.json(&format!("/api/titles/{ITEM}")).await;
    assert!(!server.media.requests("/Users/jf-alice/Items/").is_empty());
    for (args, reason) in [
        (["Bob", "--upstream-user=nobody"].as_slice(), "no such user"),
        (&["Bob", "--upstream-user=a/b"], "not a user id"),
        (
            &["Alice", "--upstream-user=jf-bob"],
            "belongs to somebody else",
        ),
    ] {
        let failed = run(args).await.unwrap();
        let said = String::from_utf8(failed.stderr).unwrap();
        assert!(!failed.status.success() && said.contains(reason), "{said}");
    }
}

#[tokio::test]
async fn replacing_the_largest_generation_answers_conflict_without_overflow() {
    let server = Server::start().await;
    let viewer = server.sign_in("Overflow").await;
    let response = viewer
        .send(Method::POST, "/api/watch/leases")
        .json(&json!({
            "itemId": ITEM,
            "replaces": { "leaseId": "aaaaaaaaaaaaaaaa", "generation": i64::MAX }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 409);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["error"]["code"], "lease_replaced");
}

#[tokio::test]
async fn failed_watched_retry_keeps_a_newer_place_from_another_app() {
    let server = Server::start().await;
    let media = &server.media;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let lease = alice.lease(json!({})).await;
    media.failing_places.store(1, Ordering::Relaxed);
    server.watched_until_credits(&lease).await;
    alice.at(&lease, 22_000, false).await;
    let told = media.told(3).await;
    let (_, lost) = told
        .iter()
        .find(|(line, _)| line.contains("UserData"))
        .unwrap();
    assert_eq!(lost["Played"], true);
    let earlier = lost["LastPlayedDate"].as_str().unwrap().to_owned();
    let newer = format!("{}Z", {
        let secs: u64 = earlier[17..19].parse().unwrap();
        if secs < 59 {
            format!("{}{:02}", &earlier[..17], secs + 1)
        } else {
            "2099-01-01T00:00:00".to_owned()
        }
    });
    media.put("jf-alice", ITEM, 8_500, &newer);

    // Wait for the failed watched write to retry (~4s backoff) and mark Played=true only.
    let told = media.told(4).await;
    let saves: Vec<_> = told
        .iter()
        .filter(|(line, _)| line.contains("UserData"))
        .collect();
    assert_eq!(saves.len(), 2, "{told:?}");
    assert_eq!(saves[1].1, json!({ "Played": true }));
    let key = ("jf-alice".to_owned(), ITEM.to_owned());
    let kept = media.places.lock().unwrap()[&key].clone();
    assert_eq!(kept["Played"], true);
    assert_eq!(kept["PlaybackPositionTicks"], 85_000_000);
    assert_eq!(kept["LastPlayedDate"], newer);
    assert_eq!(alice.lease(json!({})).await["resumeMs"], 8_500);
}

#[tokio::test]
async fn failed_unwatched_retry_skips_writing_over_a_newer_place_from_another_app() {
    let server = Server::start().await;
    let media = &server.media;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let lease = alice.lease(json!({})).await;
    media.failing_places.store(1, Ordering::Relaxed);
    alice.at(&lease, 9_000, false).await;
    media.told(3).await;
    media.put("jf-alice", ITEM, 15_000, "2099-01-01T00:00:00Z");

    // Stop the lease so we know when the queued progress retry has drained before Stop arrives.
    alice.stop(&lease).await;
    let told = media.told(4).await;
    let saves: Vec<_> = told
        .iter()
        .filter(|(line, _)| line.contains("UserData"))
        .collect();
    assert_eq!(
        saves.len(),
        1,
        "superseded unwatched retry must not POST UserData: {told:?}"
    );
    assert!(told.last().unwrap().0.contains("/Stopped?"), "{told:?}");
    let key = ("jf-alice".to_owned(), ITEM.to_owned());
    let kept = media.places.lock().unwrap()[&key].clone();
    assert_eq!(kept["Played"], false);
    assert_eq!(kept["PlaybackPositionTicks"], 150_000_000);
    assert_eq!(kept["LastPlayedDate"], "2099-01-01T00:00:00Z");
}

#[tokio::test]
async fn paused_close_normal_keeps_a_newer_place_from_another_app() {
    let server = Server::start().await;
    let media = &server.media;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let lease = alice.lease(json!({})).await;
    alice.at(&lease, 9_000, true).await;
    let told = media.told(3).await;
    let earlier = told
        .iter()
        .find(|(line, _)| line.contains("UserData"))
        .unwrap()
        .1["LastPlayedDate"]
        .as_str()
        .unwrap()
        .to_owned();
    let newer = "2099-01-01T00:00:01Z";
    media.put("jf-alice", ITEM, 15_000, newer);
    sleep(Duration::from_millis(1_100)).await;

    // Closing an unchanged paused tab via /api/watch/progress or /api/watch/stop must not re-date it.
    alice.at(&lease, 9_000, true).await;
    alice.stop_at(&lease, 9_000, true).await;
    let told = media.told(4).await;
    assert!(told.last().unwrap().0.contains("/Stopped?"), "{told:?}");
    let saves = told.iter().filter(|(line, _)| line.contains("UserData"));
    assert_eq!(saves.count(), 1, "earlier={earlier} told={told:?}");
    let key = ("jf-alice".to_owned(), ITEM.to_owned());
    let kept = media.places.lock().unwrap()[&key].clone();
    assert_eq!(kept["PlaybackPositionTicks"], 150_000_000);
    assert_eq!(kept["LastPlayedDate"], newer);
    assert_eq!(alice.lease(json!({})).await["resumeMs"], 15_000);
}

#[tokio::test]
async fn paused_close_during_unwatched_retry_keeps_a_newer_place_from_another_app() {
    let server = Server::start().await;
    let media = &server.media;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let lease = alice.lease(json!({})).await;
    media.failing_places.store(1, Ordering::Relaxed);
    alice.at(&lease, 9_000, true).await;
    media.told(3).await;
    let newer = "2099-01-01T00:00:01Z";
    media.put("jf-alice", ITEM, 15_000, newer);
    sleep(Duration::from_millis(1_100)).await;

    alice.stop_at(&lease, 9_000, true).await;
    let told = media.told(4).await;
    assert!(told.last().unwrap().0.contains("/Stopped?"), "{told:?}");
    let saves = told.iter().filter(|(line, _)| line.contains("UserData"));
    assert_eq!(saves.count(), 1, "{told:?}");
    let key = ("jf-alice".to_owned(), ITEM.to_owned());
    let kept = media.places.lock().unwrap()[&key].clone();
    assert_eq!(kept["PlaybackPositionTicks"], 150_000_000);
    assert_eq!(kept["Played"], false);
    assert_eq!(kept["LastPlayedDate"], newer);
    assert_eq!(alice.lease(json!({})).await["resumeMs"], 15_000);
}

#[tokio::test]
async fn paused_close_during_watched_retry_keeps_newer_place_and_marks_played() {
    let server = Server::start().await;
    let media = &server.media;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let lease = alice.lease(json!({})).await;
    media.failing_places.store(1, Ordering::Relaxed);
    server.watched_until_credits(&lease).await;
    alice.at(&lease, 22_000, true).await;
    media.told(3).await;
    let newer = "2099-01-01T00:00:01Z";
    media.put("jf-alice", ITEM, 15_000, newer);
    sleep(Duration::from_millis(1_100)).await;

    alice.stop_at(&lease, 22_000, true).await;
    let told = media.told(5).await;
    assert!(told.last().unwrap().0.contains("/Stopped?"), "{told:?}");
    let saves: Vec<_> = told
        .iter()
        .filter(|(line, _)| line.contains("UserData"))
        .collect();
    assert_eq!(saves.len(), 2, "{told:?}");
    assert_eq!(saves[1].1, json!({ "Played": true }));
    let key = ("jf-alice".to_owned(), ITEM.to_owned());
    let kept = media.places.lock().unwrap()[&key].clone();
    assert_eq!(kept["PlaybackPositionTicks"], 150_000_000);
    assert_eq!(kept["Played"], true);
    assert_eq!(kept["LastPlayedDate"], newer);
    assert_eq!(alice.lease(json!({})).await["resumeMs"], 15_000);
}

#[tokio::test]
async fn failed_seek_after_pause_in_one_second_keeps_the_newer_seek() {
    let server = Server::start().await;
    let media = &server.media;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let lease = alice.lease(json!({})).await;
    // Wait until right after a whole-second boundary so pause and seek share the same second.
    let start = now();
    while now() == start {
        sleep(Duration::from_millis(15)).await;
    }
    alice.at(&lease, 9_000, true).await;
    media.told(3).await;
    media.failing_places.store(1, Ordering::Relaxed);
    alice.stop_at(&lease, 19_000, true).await;
    media.told(5).await;

    // Even before the failed retry lands, reopening must show the newer 19 s seek.
    assert_eq!(alice.lease(json!({})).await["resumeMs"], 19_000);

    let told = media.told(9).await;
    let key = ("jf-alice".to_owned(), ITEM.to_owned());
    let kept = media.places.lock().unwrap()[&key].clone();
    assert_eq!(kept["PlaybackPositionTicks"], 190_000_000);
    assert_eq!(alice.lease(json!({})).await["resumeMs"], 19_000);
    assert!(
        told.iter().any(|(line, _)| line.contains("/Stopped?")),
        "{told:?}"
    );
}

#[tokio::test]
async fn unmoved_resumed_tab_close_keeps_a_newer_place_from_another_app() {
    for (variant, via_progress, paused) in [
        ("stop-paused", false, true),
        ("stop-playing", false, false),
        ("progress-paused", true, true),
        ("progress-playing", true, false),
    ] {
        let server = Server::start().await;
        let media = &server.media;
        media.put("jf-alice", ITEM, 8_000, "2026-12-28T10:00:00Z");
        let alice = server.sign_in_as("Alice", ALICE).await;
        let lease = alice.lease(json!({})).await;
        assert_eq!(lease["resumeMs"], 8_000, "{variant}");
        media.told(1).await;

        let newer = "2099-01-01T00:00:05Z";
        media.put("jf-alice", ITEM, 15_000, newer);

        if via_progress {
            alice.at(&lease, 8_000, paused).await;
            alice.stop(&lease).await;
        } else {
            alice.stop_at(&lease, 8_000, paused).await;
        }
        let told = media.told(2).await;
        assert!(
            told.last().unwrap().0.contains("/Stopped?"),
            "{variant}: {told:?}"
        );
        let saves = told
            .iter()
            .filter(|(line, _)| line.contains("UserData"))
            .count();
        assert_eq!(
            saves, 0,
            "{variant}: unmoved tab must not write UserData: {told:?}"
        );
        let key = ("jf-alice".to_owned(), ITEM.to_owned());
        let kept = media.places.lock().unwrap()[&key].clone();
        assert_eq!(kept["PlaybackPositionTicks"], 150_000_000, "{variant}");
        assert_eq!(kept["LastPlayedDate"], newer, "{variant}");
        assert_eq!(
            alice.lease(json!({})).await["resumeMs"],
            15_000,
            "{variant}"
        );
    }
}

#[tokio::test]
async fn fractional_earlier_other_app_record_does_not_cancel_a_later_local_retry() {
    let server = Server::start().await;
    let media = &server.media;
    let alice = server.sign_in_as("Alice", ALICE).await;
    let lease = alice.lease(json!({})).await;
    let start = now();
    while now() == start {
        sleep(Duration::from_millis(10)).await;
    }
    let earlier_sec = now();
    let earlier_iso = format!(
        "{}.001Z",
        server
            .app
            .db
            .read(move |db| {
                Ok(db.query_row(
                    "SELECT strftime('%Y-%m-%dT%H:%M:%S', ?1, 'unixepoch')",
                    [earlier_sec],
                    |row| row.get::<_, String>(0),
                )?)
            })
            .await
            .unwrap()
    );
    media.put("jf-alice", ITEM, 8_000, &earlier_iso);
    sleep(Duration::from_millis(80)).await;
    media.failing_places.store(1, Ordering::Relaxed);
    alice.stop_at(&lease, 18_000, true).await;

    let told = media.told(6).await;
    assert!(told.last().unwrap().0.contains("/Stopped?"), "{told:?}");
    let key = ("jf-alice".to_owned(), ITEM.to_owned());
    let kept = media.places.lock().unwrap()[&key].clone();
    assert_eq!(kept["PlaybackPositionTicks"], 180_000_000);
    assert_eq!(alice.lease(json!({})).await["resumeMs"], 18_000);
}

#[tokio::test]
async fn a_playlist_that_returns_after_replacement_cannot_reinsert_old_handles() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let lease = ada.lease(json!({})).await;
    let wait = Arc::new(tokio::sync::Notify::new());
    *server.media.hold_playlist.lock().unwrap() = Some(wait.clone());
    let request = server.http.get(format!(
        "{}{}",
        server.origin,
        lease["masterUrl"].as_str().unwrap()
    ));
    let response = tokio::spawn(request.send());
    tokio::time::timeout(Duration::from_secs(5), async {
        while server.media.hold_playlist.lock().unwrap().is_some() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    ada.lease(json!({"replaces":reference(&lease)})).await;
    wait.notify_one();
    assert_eq!(response.await.unwrap().unwrap().status(), 409);
    let old = server
        .app
        .db
        .read(|db| {
            Ok(db.query_row(
                "SELECT COUNT(*) FROM lease_resources WHERE generation=1",
                [],
                |r| r.get::<_, i64>(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(old, 0);
}

#[tokio::test]
async fn redirects_never_confirm_that_an_encoder_stopped() {
    let server = Server::start().await;
    let viewer = strimi_server::upstream::Viewer {
        user_id: None,
        device_id: "test".into(),
    };
    let upstream = server.app.upstream.as_ref().unwrap();
    for status in [301, 307, 404, 204] {
        server.media.stop_status.store(status, Ordering::Relaxed);
        assert_eq!(
            upstream.stop_encoding(&viewer, "play").await.is_ok(),
            matches!(status, 204 | 404)
        );
    }
    server.media.stop_status.store(307, Ordering::Relaxed);
    server
        .app
        .db
        .write(|db| {
            db.execute(
                "INSERT INTO encoding_stops(device_id,play_session_id,attempts,next_attempt_at)
            VALUES ('test','last',7,0)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    server.app.stops.notify_one();
    tokio::time::timeout(Duration::from_secs(7), async {
        loop {
            let exhausted = server
                .app
                .db
                .read(|db| {
                    Ok(db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM encoding_stops WHERE attempts=8)",
                        [],
                        |r| r.get::<_, bool>(0),
                    )?)
                })
                .await
                .unwrap();
            if exhausted {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_stalled_encoder_stop_does_not_delay_a_local_lapse() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let first = ada.lease(json!({})).await;
    let wait = Arc::new(tokio::sync::Notify::new());
    *server.media.hold_stop.lock().unwrap() = Some(wait.clone());
    ada.status(Method::DELETE, "/api/watch/stop", reference(&first))
        .await;
    server.stops(1).await;
    ada.lease(json!({})).await;
    server
        .app
        .db
        .write(|db| {
            db.execute(
                "UPDATE watch_leases SET live_until=unixepoch() WHERE revoked_at IS NULL",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let live = server
                .app
                .db
                .read(|db| {
                    Ok(db.query_row(
                        "SELECT COUNT(*) FROM watch_leases WHERE revoked_at IS NULL",
                        [],
                        |r| r.get::<_, i64>(0),
                    )?)
                })
                .await
                .unwrap();
            if live == 0 {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    wait.notify_one();
}

#[tokio::test]
async fn original_ranges_share_the_proxy_and_server_lease_fences() {
    let server = Server::start().await;
    let person = server.sign_in("Ada").await;
    assert!(person.lease(json!({})).await.get("directUrl").is_none());
    for expire in [false, true] {
        let lease = person
            .lease(json!({"directPlay":true, "maxBitrate":null}))
            .await;
        let url = lease["directUrl"].as_str().unwrap();
        assert!(url.starts_with("/stream/v1/") && url.ends_with("/original.bin"));
        let gate = server.gate(url).send().await.unwrap();
        assert_eq!(gate.status(), 200);
        assert_eq!(
            gate.headers()["x-gate-path"],
            "/jf/Videos/item-1/stream?static=true&MediaSourceId=src"
        );
        assert_eq!(
            gate.headers()["x-gate-content-type"],
            "application/octet-stream"
        );
        let bytes = server
            .http
            .get(format!("{}{url}", server.origin))
            .header(header::RANGE, "bytes=10-19")
            .send()
            .await
            .unwrap();
        assert_eq!(bytes.status(), 206);
        assert_eq!(bytes.headers()[header::CONTENT_RANGE], "bytes 10-19/256");
        assert_eq!(
            bytes.bytes().await.unwrap().as_ref(),
            &(10..20u8).collect::<Vec<_>>()
        );
        let id = lease["leaseId"].as_str().unwrap().to_owned();
        if expire {
            let path = url.to_owned();
            let expiry = lease["expiresAt"].as_i64().unwrap();
            server
                .app
                .db
                .write(move |db| {
                    assert!(matches!(
                        authorize(db, &path, expiry),
                        Err(Error::Refused {
                            status: StatusCode::UNAUTHORIZED,
                            ..
                        })
                    ));
                    db.execute(
                        "UPDATE watch_leases SET live_until=? WHERE lease_id=?",
                        rusqlite::params![now(), id],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
        } else {
            assert_eq!(
                person
                    .status(
                        Method::POST,
                        &format!("/api/watch/leases/{id}/revoke"),
                        json!({})
                    )
                    .await,
                204
            );
        }
        assert_eq!(server.status(url).await, 403);
        assert_eq!(server.gate_status(url).await, 403);
    }
}

async fn pairing(server: &Server) -> (Value, Value) {
    let result = server
        .http
        .post(format!("{}/api/auth/device/start", server.origin))
        .json(&json!({"deviceName":"Living room Mac"}))
        .send()
        .await
        .unwrap();
    assert_eq!(result.status(), 201);
    assert_eq!(result.headers()[header::CACHE_CONTROL], "no-store");
    let body: Value = result.json().await.unwrap();
    let code = body["code"].as_str().unwrap();
    assert!(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()));
    assert!(body["pollToken"].as_str().unwrap().len() >= 40);
    (json!({"code":code}), json!({"pollToken":body["pollToken"]}))
}

fn desktop_session(server: &Server, response: &reqwest::Response) -> Person {
    Person {
        origin: server.origin.clone(),
        http: server.http.clone(),
        cookie: response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned(),
    }
}

async fn poll_desktop(server: &Server, token: &Value) -> reqwest::Response {
    server
        .http
        .post(format!("{}/api/auth/device/poll", server.origin))
        .json(token)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn quick_connect_approves_a_desktop_once_without_a_library_account() {
    let server = Server::with(|config| config.upstream = None).await;
    let ada = server.sign_in("Ada").await;
    let ben = server.sign_in("Ben").await;
    let (code, token) = pairing(&server).await;
    let (first, last) = code["code"].as_str().unwrap().split_at(3);
    let path = "/api/connect/quick-connect";
    let approved = ada
        .send(Method::POST, path)
        .json(&json!({"code":format!("{first} {last}")}))
        .send()
        .await
        .unwrap();
    assert_eq!(approved.status(), 200);
    assert_eq!(approved.json::<Value>().await.unwrap(), json!({"ok":true}));

    // A second approval falls through to TV sign-in and cannot replace Ada.
    let replay = ben
        .send(Method::POST, path)
        .json(&code)
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 403);
    assert_eq!(
        replay.json::<Value>().await.unwrap()["error"]["code"],
        "viewer_not_linked"
    );
    let poll = poll_desktop(&server, &token).await;
    assert_eq!(poll.status(), 200);
    assert_eq!(desktop_session(&server, &poll).me().await, ada.me().await);
    assert_eq!(poll_desktop(&server, &token).await.status(), 401);
    let activity = ada.json("/api/manage/activity").await;
    let events = activity["events"].as_array().unwrap();
    assert_eq!(events.len(), 3); // Two browsers and one desktop.
    assert_eq!(events[0]["name"], "Ada");
    assert_eq!(events[0]["event"], "sign_in");
}

#[tokio::test]
async fn quick_connect_leaves_the_desktop_pending_until_there_is_room() {
    let server = Server::start().await;
    let ada = server.sign_in_as("Ada", Some("jf-ada")).await;
    let other = server.sign_in_as("Ada", Some("jf-ada")).await;
    server
        .app
        .db
        .write(|db| {
            db.execute("UPDATE users SET device_limit=2", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let (code, token) = pairing(&server).await;
    let path = "/api/connect/quick-connect";
    let full = ada
        .send(Method::POST, path)
        .json(&code)
        .send()
        .await
        .unwrap();
    assert_eq!(full.status(), 409);
    let body: Value = full.json().await.unwrap();
    assert_eq!(body["error"]["code"], "device_limit_reached");
    assert_eq!(body["limit"], 2);
    assert_eq!(body["devices"].as_array().unwrap().len(), 2);
    assert_eq!(poll_desktop(&server, &token).await.status(), 202);

    assert_eq!(
        other
            .status(Method::DELETE, "/api/session", json!({}))
            .await,
        204
    );
    assert_eq!(ada.status(Method::POST, path, code).await, 200);
    assert_eq!(poll_desktop(&server, &token).await.status(), 200);
    assert!(server.media.requests("QuickConnect/Authorize").is_empty());
}

#[tokio::test]
async fn desktop_approval_opens_one_named_revocable_session() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    let (code, token) = pairing(&server).await;
    let post = |endpoint: &str, body: &Value| {
        server
            .http
            .post(format!("{}/api/auth/device/{endpoint}", server.origin))
            .json(body)
            .send()
    };
    assert_eq!(post("poll", &token).await.unwrap().status(), 202);
    assert_eq!(
        post("poll", &json!({"pollToken":code["code"]}))
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(post("approve", &code).await.unwrap().status(), 401);
    let approve = "/api/auth/device/approve";
    assert_eq!(
        ada.status(Method::POST, approve, json!({"code":"bad"}))
            .await,
        401
    );
    assert_eq!(ada.status(Method::POST, approve, code.clone()).await, 204);
    assert_eq!(ada.status(Method::POST, approve, code).await, 401);
    let (one, two) = tokio::join!(post("poll", &token), post("poll", &token));
    let mut responses = [one.unwrap(), two.unwrap()];
    responses.sort_by_key(|r| r.status());
    assert_eq!(responses[0].status(), 200);
    assert_eq!(responses[1].status(), 401);
    let desktop = desktop_session(&server, &responses[0]);
    assert_eq!(desktop.me().await, ada.me().await);
    let listing = ada.json("/api/devices").await;
    let mac = listing["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "Living room Mac")
        .unwrap();
    assert_eq!(mac["current"], false);
    let lease = desktop
        .lease(json!({"directPlay":true,"maxBitrate":null}))
        .await;
    let url = lease["directUrl"].as_str().unwrap();
    assert_eq!(server.gate_status(url).await, 200);
    let remove = format!("/api/devices/web/{}", mac["id"].as_str().unwrap());
    assert_eq!(ada.status(Method::DELETE, &remove, json!({})).await, 200);
    assert_eq!(server.gate_status(url).await, 403);
    assert!(desktop.me().await["user"]["name"].is_null());
    assert_eq!(ada.me().await["user"]["name"], "Ada");
}

#[tokio::test]
async fn desktop_checks_device_limit_and_approver_at_collection() {
    let server = Server::start().await;
    let ada = server.sign_in("Ada").await;
    server
        .app
        .db
        .write(|db| {
            db.execute("UPDATE users SET device_limit=1", [])?;
            Ok(())
        })
        .await
        .unwrap();
    for revoke in [false, true] {
        let (code, token) = pairing(&server).await;
        assert_eq!(
            ada.status(Method::POST, "/api/auth/device/approve", code)
                .await,
            204
        );
        if revoke {
            assert_eq!(
                ada.status(Method::DELETE, "/api/session", json!({})).await,
                204
            );
        }
        assert_eq!(
            poll_desktop(&server, &token).await.status(),
            if revoke { 401 } else { 409 }
        );
        assert_eq!(poll_desktop(&server, &token).await.status(), 401);
    }
}

#[tokio::test]
async fn desktop_browser_approval_requires_a_same_site_signed_in_post() {
    let server = Server::start().await;
    let path = "/api/auth/device/approve/browser";
    assert_eq!(server.status(path).await, 401);
    let person = server.sign_in("Ada").await;
    let form_page = person.send(Method::GET, path).send().await.unwrap();
    assert_eq!(form_page.status(), 200);
    assert!(form_page.text().await.unwrap().contains("pair.css"));
    assert_eq!(
        server.status("/api/auth/device/approve/pair.css").await,
        200
    );
    let (code, token) = pairing(&server).await;
    let form = |origin: &str| {
        person
            .send(Method::POST, path)
            .header(header::ORIGIN, origin)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(format!("code={}", code["code"].as_str().unwrap()))
            .send()
    };
    assert_eq!(form("https://elsewhere.test").await.unwrap().status(), 403);
    assert_eq!(form(&server.origin).await.unwrap().status(), 200);
    let response = server
        .http
        .post(format!("{}/api/auth/device/poll", server.origin))
        .json(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(response.headers().contains_key(header::SET_COOKIE));
}

#[tokio::test]
async fn only_the_signed_out_pair_page_offers_sign_in_without_the_code() {
    let server = Server::start().await;
    let url = format!("{}/pair?code=482913", server.origin);
    let page = server.http.get(&url).send().await.unwrap();
    assert_eq!(page.status(), 401);
    assert_eq!(page.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        page.headers()[header::CONTENT_TYPE],
        "text/html; charset=utf-8"
    );
    let html = page.text().await.unwrap();
    assert!(html.contains("pair.css"));
    assert!(html.contains("Sign in to Strimi first"));
    assert!(html.contains(r#"<a class="button" href="/app">Sign in to Strimi</a>"#));
    assert!(!html.contains("482913"));
    assert!(!html.contains("<form"));

    for request in [
        server
            .http
            .post(&url)
            .header(header::ORIGIN, &server.origin)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body("code=482913"),
        server.http.get(format!(
            "{}/api/auth/device/approve/browser?code=482913",
            server.origin
        )),
    ] {
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 401);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["error"]["code"], "sign_in_required");
    }
}

#[tokio::test]
async fn pair_prefills_only_six_digits_and_waits_for_explicit_approval() {
    let server = Server::start().await;
    assert_eq!(server.status("/pair?code=482913").await, 401);
    assert_eq!(server.status("/pair.css").await, 200);
    let person = server.sign_in("Ada").await;
    for (query, expected) in [
        ("", ""),
        ("?code=482913", "482913"),
        ("?code=000123", "000123"),
        ("?code=12345", ""),
        ("?code=1234567", ""),
        ("?code=48a913", ""),
        ("?code=482913%22%3E%3Cscript%3E", ""),
        ("?code=482913&code=000123", ""),
    ] {
        let page = person
            .send(Method::GET, &format!("/pair{query}"))
            .send()
            .await
            .unwrap();
        assert_eq!(page.status(), 200);
        assert_eq!(page.headers()[header::CACHE_CONTROL], "no-store");
        let html = page.text().await.unwrap();
        assert!(html.contains(&format!(r#"name="code" value="{expected}""#)));
        assert!(html.contains("your own computer"));
        assert!(html.contains("Approve sign-in"));
        assert!(!html.contains("<script"));
    }

    let (body, token) = pairing(&server).await;
    let code = body["code"].as_str().unwrap();
    let page = person
        .send(Method::GET, &format!("/pair?code={code}"))
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), 200);
    let poll = || {
        server
            .http
            .post(format!("{}/api/auth/device/poll", server.origin))
            .json(&token)
            .send()
    };
    let submit = |origin: &str| {
        person
            .send(Method::POST, "/pair")
            .header(header::ORIGIN, origin)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(format!("code={code}"))
            .send()
    };
    assert_eq!(submit("https://other.test").await.unwrap().status(), 403);
    assert_eq!(poll().await.unwrap().status(), 202);
    assert_eq!(submit(&server.origin).await.unwrap().status(), 200);
    assert_eq!(poll().await.unwrap().status(), 200);
    assert_eq!(poll().await.unwrap().status(), 401);
}
