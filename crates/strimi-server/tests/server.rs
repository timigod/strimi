//! Runs the whole server on a real port, in front of a real media server that
//! speaks the same protocol and leaks everything it can.

use std::{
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
    extract::{Request, State},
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
    config::{Config, UpstreamConfig},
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

/// Method, path with query, and the cookie and range it came with.
type Seen = (String, Option<String>, Option<String>);

#[derive(Default)]
struct Media {
    origin: Mutex<String>,
    seen: Mutex<Vec<Seen>>,
    plays: AtomicU16,
    failing_stops: AtomicU16,
}

impl Media {
    fn requests(&self, needle: &str) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .map(|(line, ..)| line.clone())
            .filter(|line| line.contains(needle))
            .collect()
    }
}

async fn record(State(media): State<Arc<Media>>, request: Request, next: Next) -> Response {
    let line = format!("{} {}", request.method(), request.uri());
    let headers = request.headers().clone();
    let text = |name| Some(headers.get(name)?.to_str().unwrap().to_owned());
    let entry = (line, text(header::COOKIE), text(header::RANGE));
    media.seen.lock().unwrap().push(entry);
    let expected = format!("MediaBrowser Token=\"{TOKEN}\"");
    if text(header::AUTHORIZATION) != Some(expected) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut response = next.run(request).await;
    let cookie = "upstream=1".parse().unwrap();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    response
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
            get(|| async {
                Json(json!({ "Items": [{
                    "Id": ITEM, "Name": "Harbour Lights", "Type": "Movie",
                    "RunTimeTicks": 240_000_000,
                    "Trickplay": { "src": { "160": {
                        "Width": 160, "Height": 90, "TileWidth": 2, "TileHeight": 2,
                        "ThumbnailCount": 5, "Interval": 2000 } } }
                }] }))
            }),
        )
        .route(
            "/jf/Items/{id}/PlaybackInfo",
            post(|State(media): State<Arc<Media>>| async move {
                let play = media.plays.fetch_add(1, Ordering::Relaxed) + 1;
                Json(json!({
                    "PlaySessionId": format!("play-{play}"),
                    "MediaSources": [{
                        "Id": "src", "RunTimeTicks": 240_000_000, "DefaultAudioStreamIndex": 1,
                        "MediaStreams": [
                            { "Index": 0, "Type": "Video", "Codec": "h264" },
                            { "Index": 1, "Type": "Audio", "Codec": "aac", "Language": "eng" },
                            { "Index": 2, "Type": "Subtitle", "Codec": "subrip", "Language": "eng" },
                            { "Index": 3, "Type": "Subtitle", "Codec": "ass" },
                            { "Index": 4, "Type": "Subtitle", "Codec": "PGSSUB" }
                        ],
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
            get(|| async {
                format!("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nmain.m3u8?ApiKey={TOKEN}&A=b%20c\n")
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
                let left = media.failing_stops.load(Ordering::Relaxed);
                if left > 0 {
                    media.failing_stops.store(left - 1, Ordering::Relaxed);
                    return StatusCode::INTERNAL_SERVER_ERROR;
                }
                StatusCode::NO_CONTENT
            }),
        )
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
            public_url: None,
            demo: false,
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

    async fn sign_in(&self, name: &'static str) -> Person {
        let code = self
            .app
            .db
            .write(move |db| create_sign_in_code(db, name))
            .await
            .unwrap();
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

fn reference(lease: &Value) -> Value {
    json!({ "leaseId": lease["leaseId"], "generation": lease["generation"] })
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
        .write(|db| create_sign_in_code(db, "Ada"))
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
    assert_eq!(me, json!({ "user": { "name": "Ada", "role": "owner" } }));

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
    let (line, _, range) = seen.last().unwrap();
    assert_eq!(line, "GET /jf/Videos/item-1/hls1/main/0.ts?T=0");
    assert_eq!(range.as_deref(), Some("bytes=-6"));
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
    let device = format!("deviceId=strimi-{}", first["leaseId"].as_str().unwrap());
    assert!(stops[0].contains(&device), "{stops:?}");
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
    body["title"] = json!("Harbour Lights");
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
        body["title"] = json!("Harbour Lights");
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
    let mut wanted = json!({ "theme": "light", "subtitles":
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
