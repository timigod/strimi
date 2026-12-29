//! The server on a real port, the media server behind it, and browsers.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU16, Ordering},
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use reqwest::{Client, Method, header, redirect::Policy};
use rusqlite::{Connection, params, types::FromSql};
use serde_json::{Value, json};
use strimi_server::{
    app::{App, router},
    auth::create_sign_in_code,
    config::{Config, Services, UpstreamConfig},
    util::{now, random_id},
};
use tempfile::TempDir;
use tokio::net::TcpListener;

use crate::authenticator::{Authenticator, ORIGIN};

pub const ADMIN_SECRET: &str = "admin-secret-for-tests";

/// The accounts and devices of the media server.
#[derive(Default)]
pub struct Media {
    pub accounts: Mutex<Vec<String>>,
    pub policies: Mutex<Vec<Value>>,
    /// Id of the device, of its user, the app and its name.
    pub devices: Mutex<Vec<[&'static str; 4]>>,
    pub failing_deletes: AtomicU16,
    pub makes_administrators: AtomicBool,
    /// It does not say who is signed in.
    pub silent: AtomicBool,
    made: AtomicU16,
}

type FromMedia = State<Arc<Media>>;

fn media_routes(media: Arc<Media>) -> Router {
    let make = |State(media): FromMedia, Json(body): Json<Value>| async move {
        assert!(body["Password"].as_str().unwrap().len() >= 64);
        let number = media.made.fetch_add(1, Ordering::Relaxed);
        let id = format!("{number:032x}");
        media.accounts.lock().unwrap().push(id.clone());
        let administrator = media.makes_administrators.load(Ordering::Relaxed);
        Json(json!({ "Id": id, "Name": body["Name"], "Configuration": {},
            "Policy": { "IsAdministrator": administrator, "EnableVideoPlaybackTranscoding": true } }))
    };
    let remove = |State(media): FromMedia, Path(id): Path<String>| async move {
        let left = media.failing_deletes.load(Ordering::Relaxed);
        if left > 0 {
            media.failing_deletes.store(left - 1, Ordering::Relaxed);
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
        media.accounts.lock().unwrap().retain(|known| *known != id);
        StatusCode::NO_CONTENT
    };
    let devices = |State(media): FromMedia| async move {
        if media.silent.load(Ordering::Relaxed) {
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
        let rows = media.devices.lock().unwrap();
        let rows: Vec<Value> = rows
            .iter()
            .map(|[id, user, app, name]| {
                json!({ "Id": id, "LastUserId": user, "AppName": app, "Name": name,
                    "DateLastActivity": "2026-12-01T10:00:00.0000000Z" })
            })
            .collect();
        Ok(Json(
            json!({ "TotalRecordCount": rows.len(), "Items": rows }),
        ))
    };
    let sign_out = |State(media): FromMedia, Query(query): Query<Vec<(String, String)>>| async move {
        let id = query.into_iter().find(|(name, _)| name == "id").unwrap().1;
        media
            .devices
            .lock()
            .unwrap()
            .retain(|device| device[0] != id);
        StatusCode::NO_CONTENT
    };
    Router::new()
        .route("/Users/New", post(make))
        .route(
            "/Users/{id}/Policy",
            post(
                |State(media): FromMedia, Json(policy): Json<Value>| async move {
                    media.policies.lock().unwrap().push(policy);
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .route(
            "/Users/{id}",
            get(|| async { r#"{"Name":"timi"}"# }).delete(remove),
        )
        .route(
            "/Users/{id}/Password",
            post(|| async { StatusCode::NO_CONTENT }),
        )
        .route(
            "/Users/{id}/Configuration",
            post(|| async { StatusCode::NO_CONTENT }),
        )
        .route("/Devices", get(devices).delete(sign_out))
        .route("/System/Info", get(|| async { "{}" }))
        .with_state(media)
}

pub async fn listen(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = app.into_make_service_with_connect_info::<std::net::SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    origin
}

pub struct World {
    pub app: Arc<App>,
    pub media: Arc<Media>,
    pub origin: String,
    /// Held so that it is only deleted at the end.
    _dir: TempDir,
}

pub fn config(dir: &TempDir) -> Config {
    Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        data_dir: dir.path().join("data"),
        web_dir: None,
        upstream: None,
        gate_secret: Some("gate-secret".into()),
        playback_secret: None,
        public_url: Some(ORIGIN.parse().unwrap()),
        demo: false,
        require_viewer_binding: false,
        admin_secret: Some(ADMIN_SECRET.into()),
        vapid: None,
        vapid_subject: None,
        push_relay: None,
        services: Services::default(),
        acquire: None,
    }
}

impl World {
    pub async fn start() -> Self {
        Self::with(|_| {}).await
    }

    pub async fn with(change: impl FnOnce(&mut Config)) -> Self {
        Self::open(tempfile::tempdir().unwrap(), change).await
    }

    /// Opens a data directory that may already hold people.
    pub async fn open(dir: TempDir, change: impl FnOnce(&mut Config)) -> Self {
        let media = Arc::new(Media::default());
        let media_origin = listen(media_routes(Arc::clone(&media))).await;
        let mut config = config(&dir);
        config.upstream = Some(UpstreamConfig {
            base: format!("{media_origin}/").parse().unwrap(),
            token: "media-token".into(),
            user_id: None,
        });
        change(&mut config);
        let app = App::new(config).unwrap();
        let origin = listen(router(Arc::clone(&app))).await;
        Self {
            app,
            media,
            origin,
            _dir: dir,
        }
    }

    pub fn browser(&self) -> Browser {
        Browser {
            origin: self.origin.clone(),
            cookie: None,
            http: Client::builder().redirect(Policy::none()).build().unwrap(),
        }
    }

    /// The database itself, to see or arrange what no route shows.
    pub fn db(&self) -> Connection {
        let db = Connection::open(self.app.db.path()).unwrap();
        db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        db
    }

    pub fn one<T: FromSql>(&self, sql: &str) -> T {
        self.db().query_row(sql, [], |row| row.get(0)).unwrap()
    }

    /// The owner, signed in with the code the program prints.
    pub async fn owner(&self) -> Browser {
        let mut browser = self.browser();
        assert_eq!(self.code_for("Timi", None, &mut browser).await.0, 204);
        browser
    }

    /// Signs a browser in with a new code, as the program prints them.
    pub async fn code_for(
        &self,
        name: &'static str,
        account: Option<&'static str>,
        browser: &mut Browser,
    ) -> (u16, Value) {
        let code = self
            .app
            .db
            .write(move |db| create_sign_in_code(db, name, account));
        let body = json!({ "code": code.await.unwrap() });
        browser.post("/api/session", body).await
    }

    /// Somebody new, who used an invite made by `host`.
    pub async fn join(&self, host: &mut Browser, name: &str) -> (Browser, Authenticator) {
        let (status, invite) = host
            .post("/api/manage/invites", json!({ "label": name }))
            .await;
        assert_eq!(status, 201, "{invite}");
        let mut browser = self.browser();
        let mut key = Authenticator::new();
        let (status, answer) = browser.register(&invite, name, &mut key).await;
        assert_eq!(status, 200, "{answer}");
        (browser, key)
    }

    /// Something they are watching on that browser. Returns the lease.
    pub fn watching(&self, session: &str) -> String {
        let lease = random_id();
        self.db()
            .execute(
                "INSERT INTO watch_leases (lease_id, user_id, session_id, user_epoch, session_epoch,
                   item_id, generation, resource_map_json, device_id, play_session_id, created_at,
                   expires_at, live_until)
                 SELECT ?1, user_id, id, user_epoch, revocation_epoch, 'item', 1, '{}', 'device',
                   ?1, ?3, ?3 + 1000, ?3 + 1000 FROM sessions WHERE id = ?2",
                params![lease, session, now()],
            )
            .unwrap();
        lease
    }

    pub fn is_playing(&self, lease: &str) -> bool {
        self.one(&format!(
            "SELECT revoked_at IS NULL FROM watch_leases WHERE lease_id = '{lease}'"
        ))
    }
}

pub struct Browser {
    origin: String,
    pub cookie: Option<String>,
    http: Client,
}

impl Browser {
    pub async fn raw(
        &mut self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> reqwest::Response {
        let mut request = self.http.request(method, format!("{}{path}", self.origin));
        if let Some(cookie) = &self.cookie {
            request = request.header(header::COOKIE, cookie);
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        if let Some(cookie) = response.headers().get(header::SET_COOKIE) {
            let cookie = cookie.to_str().unwrap();
            assert!(cookie.contains("HttpOnly; SameSite=Lax"));
            let cookie = cookie.split(';').next().unwrap();
            self.cookie = (cookie != "strimi_session=").then(|| cookie.to_owned());
        }
        response
    }

    pub async fn send(&mut self, method: Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let response = self.raw(method, path, &[], body).await;
        let status = response.status().as_u16();
        let text = response.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(json!(text)))
    }

    pub async fn get(&mut self, path: &str) -> (u16, Value) {
        self.send(Method::GET, path, None).await
    }

    pub async fn post(&mut self, path: &str, body: Value) -> (u16, Value) {
        self.send(Method::POST, path, Some(body)).await
    }

    pub async fn patch(&mut self, path: &str, body: Value) -> (u16, Value) {
        self.send(Method::PATCH, path, Some(body)).await
    }

    pub async fn delete(&mut self, path: &str) -> (u16, Value) {
        self.send(Method::DELETE, path, None).await
    }

    pub async fn me(&mut self) -> Value {
        self.get("/api/session").await.1["user"].clone()
    }

    pub async fn id(&mut self) -> String {
        self.me().await["id"].as_str().unwrap().to_owned()
    }

    /// The session of this browser, as the list of devices names it.
    pub async fn session(&mut self) -> String {
        let (_, list) = self.get("/api/devices").await;
        let devices = list["devices"].as_array().unwrap();
        let current = devices.iter().find(|device| device["current"] == true);
        current.unwrap()["id"].as_str().unwrap().to_owned()
    }

    pub async fn register(
        &mut self,
        invite: &Value,
        name: &str,
        key: &mut Authenticator,
    ) -> (u16, Value) {
        let body = json!({ "token": invite["token"], "name": name });
        let (status, start) = self.post("/api/passkeys/register/options", body).await;
        if status != 200 {
            return (status, start);
        }
        let body =
            json!({ "ceremony": start["ceremony"], "response": key.create(&start["options"]) });
        self.post("/api/passkeys/register/verify", body).await
    }

    pub async fn login(&mut self, key: &mut Authenticator) -> (u16, Value) {
        let (status, start) = self.post("/api/passkeys/login/options", json!({})).await;
        assert_eq!(status, 200);
        let body = json!({ "ceremony": start["ceremony"], "response": key.get(&start["options"]) });
        self.post("/api/passkeys/login/verify", body).await
    }
}

pub fn code(answer: &Value) -> &str {
    answer["error"]["code"].as_str().unwrap_or_default()
}
