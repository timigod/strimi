use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{Html, IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    app::App,
    devices::{self, Caller, Entry},
    error::{Error, Result},
    leases,
    upstream::Viewer,
    util::{decode, encode, now, random_bytes, random_id, sha256, time_zone, upstream_id},
};

const COOKIE: &str = "strimi_session";
const SESSION_SECONDS: i64 = 60 * 60 * 24 * 30;
pub const CODE_SECONDS: i64 = 60 * 15;
/// A program passes this one on at once, so nobody has to type it in time.
const HANDOFF_SECONDS: i64 = 60 * 2;
/// No 0, 1, I, L, O or U, so a code survives being read aloud.
const CODE_ALPHABET: &[u8; 30] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LENGTH: usize = 16;
/// How old "last seen" may get before it is written down again.
const SEEN_SECONDS: i64 = 60 * 5;

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub epoch: i64,
    pub user_id: String,
    pub user_epoch: i64,
    pub name: String,
    pub role: String,
    /// Who this person is on the media server, when they are somebody there.
    pub upstream_user_id: Option<String>,
    pub device_id: String,
    pub me: Me,
}

/// What somebody is told about themselves.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    pub id: String,
    pub name: String,
    pub role: String,
    pub is_owner: bool,
    /// Helps the owner run things, without being one.
    pub is_admin: bool,
    /// None means as many as they like.
    pub device_limit: Option<i64>,
    pub alert_mode: String,
    pub timezone: String,
}

impl Me {
    /// Somebody who still has their place here.
    pub fn find(db: &Connection, user_id: &str) -> Result<Option<Self>> {
        Ok(db
            .prepare_cached(
                "SELECT id, name, role, is_admin, device_limit, alert_mode, timezone
                 FROM users WHERE id = ?1 AND revoked_at IS NULL",
            )?
            .query_row([user_id], Self::from_row)
            .optional()?)
    }

    /// Whoever here is this user of the media server, in any spelling of its id.
    pub fn of_account(db: &Connection, account: &str) -> Result<Option<Self>> {
        Ok(db
            .prepare_cached(
                "SELECT id, name, role, is_admin, device_limit, alert_mode, timezone
                 FROM users WHERE lower(replace(upstream_user_id, '-', ''))
                   = lower(replace(?1, '-', '')) AND revoked_at IS NULL",
            )?
            .query_row([account], Self::from_row)
            .optional()?)
    }

    /// Reads the seven columns above, in that order, from the start of a row.
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        let role: String = row.get(2)?;
        Ok(Self {
            id: row.get(0)?,
            name: row.get(1)?,
            is_owner: role == "owner",
            role,
            is_admin: row.get(3)?,
            device_limit: row.get(4)?,
            alert_mode: row.get(5)?,
            timezone: row.get(6)?,
        })
    }
}

const NOT_LINKED: Error = Error::new(
    StatusCode::FORBIDDEN,
    "viewer_not_linked",
    "Your account is not linked to the library yet.",
);

impl App {
    /// Who the media server is asked as. Somebody linked is always themselves.
    /// The shared user only ever stands in for people who are nobody there.
    pub fn viewer(&self, session: &Session) -> Result<Viewer> {
        let shared = self.config.upstream.as_ref();
        let user_id = match &session.upstream_user_id {
            Some(own) => Some(own.clone()),
            None if self.config.require_viewer_binding => return Err(NOT_LINKED),
            None => shared.and_then(|upstream| upstream.user_id.clone()),
        };
        Ok(Viewer {
            user_id,
            device_id: session.device_id.clone(),
        })
    }

    pub async fn session(&self, headers: &HeaderMap) -> Result<Option<Session>> {
        let Some(token) = session_token(headers) else {
            return Ok(None);
        };
        let found = self
            .db
            .read(move |db| {
                Ok(db
                    .prepare_cached(
                        "SELECT u.id, u.name, u.role, u.is_admin, u.device_limit, u.alert_mode,
                           u.timezone, s.id, s.revocation_epoch, u.revocation_epoch,
                           u.upstream_user_id, s.upstream_device_id, s.last_seen_at
                         FROM sessions s JOIN users u ON u.id = s.user_id
                         WHERE s.token_hash = ?1 AND s.revoked_at IS NULL
                           AND s.expires_at > ?2 AND s.user_epoch = u.revocation_epoch
                           AND u.revoked_at IS NULL",
                    )?
                    .query_row(params![sha256(&token), now()], |row| {
                        let me = Me::from_row(row)?;
                        let session = Session {
                            id: row.get(7)?,
                            epoch: row.get(8)?,
                            user_id: me.id.clone(),
                            user_epoch: row.get(9)?,
                            name: me.name.clone(),
                            role: me.role.clone(),
                            upstream_user_id: row.get(10)?,
                            device_id: row.get(11)?,
                            me,
                        };
                        Ok((session, row.get::<_, i64>(12)?))
                    })
                    .optional()?)
            })
            .await?;
        let Some((session, last_seen_at)) = found else {
            return Ok(None);
        };
        if last_seen_at <= now() - SEEN_SECONDS {
            let id = session.id.clone();
            let seen = self.db.write(move |db| {
                db.execute(
                    "UPDATE sessions SET last_seen_at = ?2 WHERE id = ?1",
                    params![id, now()],
                )?;
                Ok(())
            });
            // Only a note for the list of devices, so it never stops anybody.
            if let Err(error) = seen.await {
                eprintln!("error: noting a device: {error}");
            }
        }
        Ok(Some(session))
    }

    pub async fn require_session(&self, headers: &HeaderMap) -> Result<Session> {
        self.session(headers)
            .await?
            .ok_or_else(Error::sign_in_required)
    }

    pub fn session_cookie(&self, token: &str) -> HeaderValue {
        self.cookie(token, SESSION_SECONDS)
    }

    /// Has the worker act on the streams that were just ended.
    pub fn streams_ended(&self) {
        self.stops.notify_one();
        self.reports.notify_one();
    }

    pub fn cookie(&self, value: &str, max_age: i64) -> HeaderValue {
        let secure = self
            .config
            .public_url
            .as_ref()
            .is_some_and(|url| url.scheme() == "https");
        let secure = if secure { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{COOKIE}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"
        ))
        .expect("a cookie made of URL safe characters is a valid header")
    }
}

pub fn session_token(headers: &HeaderMap) -> Option<Vec<u8>> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .find_map(|pair| pair.trim().strip_prefix(COOKIE)?.strip_prefix('='))
        .and_then(decode)
}

pub fn create_user(db: &Connection, name: &str, role: &str) -> Result<String> {
    let id = random_id();
    db.execute(
        "INSERT INTO users (id, name, role, created_at, device_limit)
         VALUES (?1, ?2, ?3, ?4, CASE ?3 WHEN 'owner' THEN NULL ELSE 5 END)",
        params![id, name, role, now()],
    )?;
    Ok(id)
}

const NAME_TAKEN: Error = Error::new(
    StatusCode::CONFLICT,
    "name_taken",
    "That name belongs to somebody else on the media server.",
);

const NAME_SHARED: Error = Error::new(
    StatusCode::CONFLICT,
    "name_shared",
    "More than one person has that name. Say which user of the media server it is.",
);

/// A single-use code that signs its person in within fifteen minutes.
/// The first code ever made belongs to the owner.
pub fn create_sign_in_code(
    db: &Connection,
    name: &str,
    upstream_user_id: Option<&str>,
) -> Result<String> {
    let has_owner: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM users WHERE role = 'owner')",
        [],
        |row| row.get(0),
    )?;
    let role = if has_owner { "friend" } else { "owner" };
    let user_id = find_or_create_user(db, name, upstream_user_id, role)?;
    issue_code(db, &user_id, now() + CODE_SECONDS)
}

/// Somebody linked is found by who they are on the media server, whatever they
/// are called today. A name only finds people it cannot mix up: a name that is
/// linked to one user there never becomes another.
fn find_or_create_user(
    db: &Connection,
    name: &str,
    upstream_user_id: Option<&str>,
    role: &str,
) -> Result<String> {
    let linked: Option<String> = db
        .query_row(
            "SELECT id FROM users WHERE upstream_user_id = ?1",
            [upstream_user_id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = linked {
        // Whoever runs the program itself can let somebody back in.
        db.execute("UPDATE users SET revoked_at = NULL WHERE id = ?1", [&id])?;
        return Ok(id);
    }
    let mut known: Vec<(String, Option<String>)> = db
        .prepare(
            "SELECT id, upstream_user_id FROM users
             WHERE name = ?1 AND role <> 'guest' AND revoked_at IS NULL",
        )?
        .query_map([name], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if upstream_user_id.is_some() && known.iter().any(|(_, linked)| linked.is_some()) {
        return Err(NAME_TAKEN);
    }
    // People who were handed over can share a name, and then it says nothing.
    if known.len() > 1 {
        return Err(NAME_SHARED);
    }
    let id = match known.pop() {
        Some((id, _)) => id,
        None => create_user(db, name, role)?,
    };
    if upstream_user_id.is_some() {
        db.execute(
            "UPDATE users SET upstream_user_id = ?2 WHERE id = ?1",
            params![id, upstream_user_id],
        )?;
    }
    Ok(id)
}

const ACCESS_ENDED: Error = Error::new(
    StatusCode::FORBIDDEN,
    "access_ended",
    "This person no longer has a place here.",
);

/// Another program says who somebody is by their id on the media server, and
/// nothing else counts. Their name is only what they are called today, so two
/// people may share one, and nobody is ever found by it.
fn find_or_create_viewer(db: &Connection, name: &str, upstream_user_id: &str) -> Result<String> {
    // An account that is about to be deleted belongs to somebody who had to go.
    let going: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM upstream_removals WHERE upstream_user_id = ?1)",
        [upstream_user_id],
        |row| row.get(0),
    )?;
    if going {
        return Err(ACCESS_ENDED);
    }
    let known: Option<(String, bool)> = db
        .query_row(
            "UPDATE users SET name = ?2 WHERE upstream_user_id = ?1
             RETURNING id, revoked_at IS NOT NULL",
            [upstream_user_id, name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match known {
        Some((_, true)) => return Err(ACCESS_ENDED),
        Some((id, false)) => return Ok(id),
        None => {}
    }
    let id = create_user(db, name, "friend")?;
    db.execute(
        "UPDATE users SET upstream_user_id = ?2 WHERE id = ?1",
        [&id, upstream_user_id],
    )?;
    Ok(id)
}

pub(crate) fn issue_code(db: &Connection, user_id: &str, expires_at: i64) -> Result<String> {
    let (code, hash) = new_code();
    db.execute(
        "INSERT INTO sign_in_codes (code_hash, user_id, expires_at) VALUES (?1, ?2, ?3)",
        params![hash, user_id, expires_at],
    )?;
    Ok(code)
}

/// A code as people read it, and the hash it is kept as.
pub fn new_code() -> (String, Vec<u8>) {
    let code = random_code();
    let groups: Vec<&str> = (0..CODE_LENGTH)
        .step_by(4)
        .map(|start| &code[start..start + 4])
        .collect();
    (groups.join("-"), sha256(code.as_bytes()))
}

/// The hash of a code somebody typed, however they spaced and capitalised it.
pub fn code_hash(typed: &str) -> Vec<u8> {
    let code: String = typed
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .take(CODE_LENGTH + 1)
        .collect();
    sha256(code.as_bytes())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Handoff {
    name: String,
    upstream_user_id: String,
}

/// Lets another program of the same owner send somebody it already knows here,
/// signed in as the same person on the media server.
pub async fn viewer_handoff(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Handoff>,
) -> Result<Response> {
    app.require_gate_secret(&headers)?;
    let name = body.name.trim().to_owned();
    let upstream_user_id = upstream_id(&body.upstream_user_id)
        .filter(|_| !name.is_empty() && name.len() <= 100)
        .ok_or(Error::bad_request(
            "bad_viewer",
            "Give a name and a user of the media server.",
        ))?;
    if let Some(upstream) = &app.upstream {
        upstream.require_user(&upstream_user_id).await?;
    }
    let expires_at = now() + HANDOFF_SECONDS;
    let code = app
        .db
        .write(move |db| {
            let user_id = find_or_create_viewer(db, &name, &upstream_user_id)?;
            issue_code(db, &user_id, expires_at)
        })
        .await?;
    let answer = json!({ "code": code, "expiresAt": expires_at });
    Ok((StatusCode::CREATED, Json(answer)).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Revocation {
    upstream_user_id: String,
}

/// Lets that program end everything somebody has open here, for when they lose
/// their place there. Somebody never seen here has nothing to end.
pub async fn viewer_revoke(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Revocation>,
) -> Result<StatusCode> {
    app.require_gate_secret(&headers)?;
    let upstream_user_id = upstream_id(&body.upstream_user_id).ok_or(Error::bad_request(
        "bad_viewer",
        "Give a user of the media server.",
    ))?;
    app.db
        .write(move |db| {
            let user_id: Option<String> = db
                .query_row(
                    "SELECT id FROM users WHERE upstream_user_id = ?1",
                    [upstream_user_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(user_id) = user_id else {
                return Ok(());
            };
            // A code that is still on its way would sign them straight back in,
            // and so would a passkey, or a sign-in that only waits for room.
            for codes in ["sign_in_codes", "device_add_codes"] {
                db.execute(
                    &format!(
                        "UPDATE {codes} SET used_at = ?2 WHERE user_id = ?1 AND used_at IS NULL"
                    ),
                    params![user_id, now()],
                )?;
            }
            db.execute("DELETE FROM passkeys WHERE user_id = ?1", [&user_id])?;
            db.execute(
                "DELETE FROM webauthn_challenges
                 WHERE kind = 'replace_device' AND payload_json ->> '$.userId' = ?1",
                [&user_id],
            )?;
            end_everywhere(db, &user_id)
        })
        .await?;
    app.streams_ended();
    Ok(StatusCode::NO_CONTENT)
}

/// Ends every session of one person, and everything they are playing.
pub fn end_everywhere(db: &Connection, user_id: &str) -> Result<()> {
    db.execute(
        "UPDATE users SET revocation_epoch = revocation_epoch + 1 WHERE id = ?1",
        [user_id],
    )?;
    db.execute(
        "DELETE FROM push_subscriptions WHERE user_id = ?1",
        [user_id],
    )?;
    leases::revoke_where(db, "user_id", user_id)
}

/// Ends one session, the alerts of its browser and everything it is playing.
pub fn end_session(db: &Connection, session_id: &str) -> Result<()> {
    db.execute(
        "UPDATE sessions SET revoked_at = ?2, revocation_epoch = revocation_epoch + 1
         WHERE id = ?1",
        params![session_id, now()],
    )?;
    db.execute(
        "DELETE FROM push_subscriptions WHERE session_id = ?1",
        [session_id],
    )?;
    leases::revoke_where(db, "session_id", session_id)
}

fn random_code() -> String {
    let mut code = String::with_capacity(CODE_LENGTH);
    while code.len() < CODE_LENGTH {
        // 240 is the largest multiple of 30 in a byte. Skipping the rest keeps
        // every character equally likely.
        let [byte] = random_bytes::<1>();
        if byte < 240 {
            code.push(char::from(CODE_ALPHABET[usize::from(byte) % 30]));
        }
    }
    code
}

/// Opens a session for somebody who still has their place, and returns the
/// secret its cookie carries.
pub fn open_session(db: &Connection, user_id: &str, label: &str) -> Result<Option<String>> {
    let token = random_bytes::<32>();
    let created = now();
    let opened = db.execute(
        "INSERT INTO sessions (id, token_hash, user_id, user_epoch, created_at, expires_at,
           upstream_device_id, label, last_seen_at)
         SELECT ?1, ?2, id, revocation_epoch, ?4, ?5, 'strimi-' || ?1, ?6, ?4
         FROM users WHERE id = ?3 AND revoked_at IS NULL",
        params![
            random_id(),
            sha256(&token),
            user_id,
            created,
            created + SESSION_SECONDS,
            label
        ],
    )?;
    Ok((opened == 1).then(|| encode(&token)))
}

pub async fn show(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response> {
    let session = app.session(&headers).await?;
    let user = session.map(|session| session.me);
    Ok(Json(json!({ "user": user })).into_response())
}

#[derive(Deserialize)]
pub struct SignIn {
    code: String,
}

const CODE_REFUSED: Error = Error::new(
    StatusCode::UNAUTHORIZED,
    "code_not_accepted",
    "That code did not work. Ask for a new one.",
);

pub async fn sign_in(
    State(app): State<Arc<App>>,
    caller: Caller,
    Json(body): Json<SignIn>,
) -> Result<Response> {
    let hash = code_hash(&body.code);
    let typed = hash.clone();
    // Only looked at for now. The code still works if the devices cannot be counted.
    let user_id: String = app
        .db
        .read(move |db| {
            let found = db
                .query_row(
                    "SELECT c.user_id FROM sign_in_codes c JOIN users u ON u.id = c.user_id
                     WHERE c.code_hash = ?1 AND c.used_at IS NULL AND c.expires_at > ?2
                       AND u.revoked_at IS NULL",
                    params![typed, now()],
                    |row| row.get(0),
                )
                .optional()?;
            found.ok_or(CODE_REFUSED)
        })
        .await?;
    let tvs = app.counted_tvs(&user_id).await?;
    let entry = app
        .db
        .write(move |db| {
            let user_id: Option<String> = db
                .query_row(
                    "UPDATE sign_in_codes SET used_at = ?2
                     WHERE code_hash = ?1 AND used_at IS NULL AND expires_at > ?2
                     RETURNING user_id",
                    params![hash, now()],
                    |row| row.get(0),
                )
                .optional()?;
            let user_id = user_id.ok_or(CODE_REFUSED)?;
            devices::enter(db, &user_id, &caller, &tvs, "sign_in")
        })
        .await?;
    match entry {
        Entry::Open { token, .. } => {
            app.streams_ended();
            signed_in(&app, &token)
        }
        full @ Entry::Full(_) => Ok(app.entered(full)),
    }
}

#[derive(Deserialize)]
pub struct Zone {
    timezone: String,
}

/// Where somebody lives, which decides the day a film goes into their diary.
pub async fn change_timezone(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Zone>,
) -> Result<Json<serde_json::Value>> {
    let session = app.require_session(&headers).await?;
    let zone = time_zone(&body.timezone).ok_or(Error::bad_request(
        "bad_timezone",
        "Choose a time zone such as Europe/London.",
    ))?;
    let answer = json!({ "timezone": zone });
    app.db
        .write(move |db| {
            db.execute(
                "UPDATE users SET timezone = ?2 WHERE id = ?1",
                [&session.user_id, &zone],
            )?;
            Ok(())
        })
        .await?;
    Ok(Json(answer))
}

pub async fn start_demo(State(app): State<Arc<App>>) -> Result<Response> {
    if !app.config.demo {
        return Err(Error::new(
            StatusCode::NOT_FOUND,
            "not_a_demo",
            "This server is not a demo.",
        ));
    }
    let token = app
        .db
        .write(|db| {
            let user_id = create_user(db, "Guest", "guest")?;
            open_session(db, &user_id, "Browser")?.ok_or(CODE_REFUSED)
        })
        .await?;
    signed_in(&app, &token)
}

fn signed_in(app: &App, token: &str) -> Result<Response> {
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, app.session_cookie(token));
    Ok(response)
}

/// Signs this browser out and ends everything it is playing.
pub async fn sign_out(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response> {
    if let Some(session) = app.session(&headers).await? {
        app.db.write(move |db| end_session(db, &session.id)).await?;
        app.streams_ended();
    }
    signed_out(&app)
}

/// Signs this person out on every device.
pub async fn sign_out_everywhere(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Response> {
    let session = app.require_session(&headers).await?;
    app.db
        .write(move |db| end_everywhere(db, &session.user_id))
        .await?;
    app.streams_ended();
    signed_out(&app)
}

fn signed_out(app: &App) -> Result<Response> {
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, app.cookie("", 0));
    Ok(response)
}

// Pending codes live for two minutes in this process. A restart cancels them.
// Only the desktop has the independent secret needed to collect a session.
#[derive(Default)]
pub(crate) struct Pairings(std::sync::Mutex<Vec<Pairing>>);

struct Pairing {
    code: Vec<u8>,
    poll: Vec<u8>,
    label: String,
    expires: i64,
    approval: Option<Session>,
}

const PAIR_REFUSED: Error = Error::new(
    StatusCode::UNAUTHORIZED,
    "pairing_invalid",
    "Start again on your desktop.",
);

impl Pairings {
    fn live(&self, at: i64) -> std::sync::MutexGuard<'_, Vec<Pairing>> {
        let mut entries = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries.retain(|entry| entry.expires > at);
        entries
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Desktop {
    device_name: String,
}

pub async fn device_start(
    State(app): State<Arc<App>>,
    Json(body): Json<Desktop>,
) -> Result<Response> {
    use subtle::ConstantTimeEq;
    let label = crate::util::line(&body.device_name, devices::MAX_LABEL)
        .ok_or_else(|| Error::bad_request("bad_device", "Name this desktop."))?;
    let at = now();
    let mut entries = app.pairings.live(at);
    if entries.len() >= 256 {
        return Err(Error::new(
            StatusCode::TOO_MANY_REQUESTS,
            "pairing_busy",
            "Try again in a minute.",
        ));
    }
    let (code, hash) = loop {
        let n = u32::from_le_bytes(random_bytes());
        if n >= 4_294_000_000 {
            continue;
        }
        let code = format!("{:06}", n % 1_000_000);
        let hash = sha256(code.as_bytes());
        if !entries.iter().any(|e| bool::from(e.code.ct_eq(&hash))) {
            break (code, hash);
        }
    };
    let token = encode(&random_bytes::<32>());
    let expires = at + HANDOFF_SECONDS;
    entries.push(Pairing {
        code: hash,
        poll: sha256(token.as_bytes()),
        label,
        expires,
        approval: None,
    });
    Ok((
        StatusCode::CREATED,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"code":code,"pollToken":token,"expiresAt":expires})),
    )
        .into_response())
}

pub async fn pair_page(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response> {
    if let Err(error) = app.require_session(&headers).await {
        if uri.path() != "/pair" || error.status() != StatusCode::UNAUTHORIZED {
            return Err(error);
        }
        return Ok((
            StatusCode::UNAUTHORIZED,
            Html(
                r#"<!doctype html><html lang="en"><meta charset="utf-8">
                <meta name="viewport" content="width=device-width, initial-scale=1">
                <link rel="stylesheet" href="pair.css"><title>Sign in to Strimi first</title>
                <main>
                  <h1>Sign in to Strimi first</h1>
                  <p>After signing in on your phone, open <strong>Connect</strong>, then <strong>Computer</strong> and <strong>Strimi Desktop</strong>. Enter the 6-digit code shown on your computer.</p>
                  <p>Or choose <strong>Use a browser on this computer</strong> in Strimi Desktop.</p>
                  <a class="button" href="/app">Sign in to Strimi</a>
                </main></html>"#,
            ),
        ).into_response());
    }
    let mut codes = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .filter_map(|(name, value)| (name == "code").then_some(value));
    let code = codes.next().filter(|value| {
        value.len() == 6 && value.bytes().all(|b| b.is_ascii_digit()) && codes.next().is_none()
    });
    Ok(
        Html(include_str!("pair.html").replace("{code}", code.as_deref().unwrap_or_default()))
            .into_response(),
    )
}

pub async fn pair_form(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Html<&'static str>> {
    if headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        != Some("application/x-www-form-urlencoded")
        || !headers.contains_key(header::ORIGIN)
    {
        return Err(PAIR_REFUSED);
    }
    let code = url::form_urlencoded::parse(&body)
        .find_map(|(name, value)| (name == "code").then(|| value.into_owned()))
        .ok_or(PAIR_REFUSED)?;
    device_approve(State(app), headers, Json(SignIn { code })).await?;
    Ok(Html(
        r#"<!doctype html><html lang="en"><meta name="viewport" content="width=device-width, initial-scale=1">
        <link rel="stylesheet" href="pair.css"><title>Strimi</title>
        <main><h1>Approved</h1><p>Return to your desktop.</p></main></html>"#,
    ))
}

impl App {
    pub(crate) fn approve_desktop_code(&self, code: &str, session: &Session) -> bool {
        use subtle::ConstantTimeEq;
        let hash = sha256(code.as_bytes());
        let mut entries = self.pairings.live(now());
        let Some(entry) = entries
            .iter_mut()
            .find(|e| bool::from(e.code.ct_eq(&hash)) && e.approval.is_none())
        else {
            return false;
        };
        entry.approval = Some(session.clone());
        true
    }
}

pub async fn device_approve(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<SignIn>,
) -> Result<StatusCode> {
    let session = app.require_session(&headers).await?;
    if !app.approve_desktop_code(&body.code, &session) {
        return Err(PAIR_REFUSED);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Poll {
    poll_token: String,
}

pub async fn device_poll(
    State(app): State<Arc<App>>,
    caller: Caller,
    Json(body): Json<Poll>,
) -> Result<Response> {
    use subtle::ConstantTimeEq;
    let hash = sha256(body.poll_token.as_bytes());
    // Claim once before any upstream I/O. Never hold this lock across await.
    let (pair, session) = {
        let mut entries = app.pairings.live(now());
        let index = entries
            .iter()
            .position(|e| bool::from(e.poll.ct_eq(&hash)))
            .ok_or(PAIR_REFUSED)?;
        let Some(session) = entries[index].approval.take() else {
            return Ok(StatusCode::ACCEPTED.into_response());
        };
        (entries.swap_remove(index), session)
    };
    let tvs = app.counted_tvs(&session.user_id).await?;
    let entry = app.db.write(move |db| {
        let at = now();
        let live: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions s JOIN users u ON u.id=s.user_id
             WHERE s.id=?1 AND s.user_id=?2 AND s.revoked_at IS NULL AND s.expires_at>?3
               AND s.revocation_epoch=?4 AND s.user_epoch=?5 AND u.revocation_epoch=?5 AND u.revoked_at IS NULL)",
            params![session.id, session.user_id, at, session.epoch, session.user_epoch], |r| r.get(0))?;
        if !live || pair.expires <= at {
            return Err(PAIR_REFUSED);
        }
        let desktop = caller.desktop(pair.label);
        match devices::enter(db, &session.user_id, &desktop, &tvs, "sign_in")? {
            opened @ Entry::Open { .. } => Ok(opened),
            Entry::Full(_) => Err(Error::new(
                StatusCode::CONFLICT,
                "device_limit_reached",
                "Remove a device and start again.",
            )),
        }
    }).await?;
    Ok(app.entered(entry))
}

#[test]
fn pairing_expires_at_the_deadline() {
    let pairs = Pairings::default();
    pairs.live(0).push(Pairing {
        code: vec![],
        poll: vec![],
        label: String::new(),
        expires: 120,
        approval: None,
    });
    assert_eq!(pairs.live(119).len(), 1);
    assert!(pairs.live(120).is_empty());
}
