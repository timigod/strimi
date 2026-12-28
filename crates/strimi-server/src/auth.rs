use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    app::App,
    error::{Error, Result},
    leases,
    upstream::Viewer,
    util::{decode, encode, now, random_bytes, random_id, sha256, upstream_id},
};

const COOKIE: &str = "strimi_session";
const SESSION_SECONDS: i64 = 60 * 60 * 24 * 30;
const CODE_SECONDS: i64 = 60 * 15;
/// A program passes this one on at once, so nobody has to type it in time.
const HANDOFF_SECONDS: i64 = 60 * 2;
/// No 0, 1, I, L, O or U, so a code survives being read aloud.
const CODE_ALPHABET: &[u8; 30] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LENGTH: usize = 16;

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
}

#[derive(Serialize)]
struct Me<'a> {
    name: &'a str,
    role: &'a str,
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
        self.db
            .read(move |db| {
                Ok(db
                    .prepare_cached(
                        "SELECT s.id, s.revocation_epoch, u.id, u.revocation_epoch, u.name, u.role,
                           u.upstream_user_id, s.upstream_device_id
                         FROM sessions s JOIN users u ON u.id = s.user_id
                         WHERE s.token_hash = ?1 AND s.revoked_at IS NULL
                           AND s.expires_at > ?2 AND s.user_epoch = u.revocation_epoch",
                    )?
                    .query_row(params![sha256(&token), now()], |row| {
                        Ok(Session {
                            id: row.get(0)?,
                            epoch: row.get(1)?,
                            user_id: row.get(2)?,
                            user_epoch: row.get(3)?,
                            name: row.get(4)?,
                            role: row.get(5)?,
                            upstream_user_id: row.get(6)?,
                            device_id: row.get(7)?,
                        })
                    })
                    .optional()?)
            })
            .await
    }

    pub async fn require_session(&self, headers: &HeaderMap) -> Result<Session> {
        self.session(headers)
            .await?
            .ok_or_else(Error::sign_in_required)
    }

    fn cookie(&self, value: &str, max_age: i64) -> HeaderValue {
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

fn session_token(headers: &HeaderMap) -> Option<Vec<u8>> {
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
        "INSERT INTO users (id, name, role, created_at) VALUES (?1, ?2, ?3, ?4)",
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
        return Ok(id);
    }
    let mut known: Vec<(String, Option<String>)> = db
        .prepare("SELECT id, upstream_user_id FROM users WHERE name = ?1 AND role <> 'guest'")?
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

/// Another program says who somebody is by their id on the media server, and
/// nothing else counts. Their name is only what they are called today, so two
/// people may share one, and nobody is ever found by it.
fn find_or_create_viewer(db: &Connection, name: &str, upstream_user_id: &str) -> Result<String> {
    let known: Option<String> = db
        .query_row(
            "UPDATE users SET name = ?2 WHERE upstream_user_id = ?1 RETURNING id",
            [upstream_user_id, name],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = known {
        return Ok(id);
    }
    let id = create_user(db, name, "friend")?;
    db.execute(
        "UPDATE users SET upstream_user_id = ?2 WHERE id = ?1",
        [&id, upstream_user_id],
    )?;
    Ok(id)
}

fn issue_code(db: &Connection, user_id: &str, expires_at: i64) -> Result<String> {
    let code = random_code();
    db.execute(
        "INSERT INTO sign_in_codes (code_hash, user_id, expires_at) VALUES (?1, ?2, ?3)",
        params![sha256(code.as_bytes()), user_id, expires_at],
    )?;
    let groups: Vec<&str> = (0..CODE_LENGTH)
        .step_by(4)
        .map(|start| &code[start..start + 4])
        .collect();
    Ok(groups.join("-"))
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
            // A code that is still on its way would sign them straight back in.
            db.execute(
                "UPDATE sign_in_codes SET used_at = ?2 WHERE user_id = ?1 AND used_at IS NULL",
                params![user_id, now()],
            )?;
            end_everywhere(db, &user_id)
        })
        .await?;
    app.stops.notify_one();
    app.reports.notify_one();
    Ok(StatusCode::NO_CONTENT)
}

/// Ends every session of one person, and everything they are playing.
fn end_everywhere(db: &Connection, user_id: &str) -> Result<()> {
    db.execute(
        "UPDATE users SET revocation_epoch = revocation_epoch + 1 WHERE id = ?1",
        [user_id],
    )?;
    leases::revoke_where(db, "user_id", user_id)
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

fn open_session(db: &Connection, user_id: &str) -> Result<String> {
    let token = random_bytes::<32>();
    let created = now();
    db.execute(
        "INSERT INTO sessions (id, token_hash, user_id, user_epoch, created_at, expires_at,
           upstream_device_id)
         SELECT ?1, ?2, id, revocation_epoch, ?4, ?5, 'strimi-' || ?1 FROM users WHERE id = ?3",
        params![
            random_id(),
            sha256(&token),
            user_id,
            created,
            created + SESSION_SECONDS
        ],
    )?;
    Ok(encode(&token))
}

pub async fn show(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response> {
    let session = app.session(&headers).await?;
    let user = session.as_ref().map(|session| Me {
        name: &session.name,
        role: &session.role,
    });
    Ok(Json(json!({ "user": user })).into_response())
}

#[derive(Deserialize)]
pub struct SignIn {
    code: String,
}

pub async fn sign_in(State(app): State<Arc<App>>, Json(body): Json<SignIn>) -> Result<Response> {
    let code: String = body
        .code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .take(CODE_LENGTH + 1)
        .collect();
    let token = app
        .db
        .write(move |db| {
            let user_id: Option<String> = db
                .query_row(
                    "UPDATE sign_in_codes SET used_at = ?2
                     WHERE code_hash = ?1 AND used_at IS NULL AND expires_at > ?2
                     RETURNING user_id",
                    params![sha256(code.as_bytes()), now()],
                    |row| row.get(0),
                )
                .optional()?;
            let user_id = user_id.ok_or(Error::new(
                StatusCode::UNAUTHORIZED,
                "code_not_accepted",
                "That code did not work. Ask for a new one.",
            ))?;
            open_session(db, &user_id)
        })
        .await?;
    signed_in(&app, &token)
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
            open_session(db, &user_id)
        })
        .await?;
    signed_in(&app, &token)
}

fn signed_in(app: &App, token: &str) -> Result<Response> {
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, app.cookie(token, SESSION_SECONDS));
    Ok(response)
}

/// Signs this browser out and ends everything it is playing.
pub async fn sign_out(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response> {
    if let Some(session) = app.session(&headers).await? {
        app.db
            .write(move |db| {
                db.execute(
                    "UPDATE sessions SET revoked_at = ?2, revocation_epoch = revocation_epoch + 1
                     WHERE id = ?1",
                    params![session.id, now()],
                )?;
                leases::revoke_where(db, "session_id", &session.id)
            })
            .await?;
        app.stops.notify_one();
        app.reports.notify_one();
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
    app.stops.notify_one();
    app.reports.notify_one();
    signed_out(&app)
}

fn signed_out(app: &App) -> Result<Response> {
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, app.cookie("", 0));
    Ok(response)
}
