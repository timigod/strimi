//! Signing up with an invite, signing in, and adding devices, with passkeys.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use crate::{
    accounts,
    app::App,
    auth::{CODE_SECONDS, Me, code_hash, new_code},
    devices::{self, Caller, MAX_LABEL, NOT_ACCEPTED, enter, record},
    error::{Error, Result},
    util::{decode, encode, hex, is_url_safe, line, now, random_bytes, random_id, sha256, unhex},
    webauthn::{
        Assertion, EDDSA, ES256, Invalid, NewCredential, RS256, Registration, RelyingParty,
        verify_assertion, verify_registration,
    },
};

const CEREMONY_SECONDS: i64 = 60 * 5;
/// How long an invite is held while an account is made on the media server. A
/// program that stopped halfway must not hold it for good.
const CLAIM_SECONDS: i64 = 60 * 2;
const MAX_NAME: usize = 50;

const INVITE_GONE: Error = Error::new(
    StatusCode::GONE,
    "invite_unavailable",
    "This invite does not work any more. Ask for a new one.",
);
const CODE_GONE: Error = Error::new(
    StatusCode::GONE,
    "code_unavailable",
    "This code does not work any more. Make a new one on your other device.",
);
const KNOWN: Error = Error::new(
    StatusCode::CONFLICT,
    "passkey_known",
    "This device already has a passkey here. Sign in with it.",
);

impl From<Invalid> for Error {
    fn from(_: Invalid) -> Self {
        NOT_ACCEPTED
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Register,
    Login,
    AddPasskey,
    Replace,
}

impl Kind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Register => "register_invite",
            Self::Login => "login",
            Self::AddPasskey => "add_passkey",
            Self::Replace => "replace_device",
        }
    }
}

/// Starts something that is finished by a second request, and returns the
/// secret that request has to bring.
pub fn begin(
    db: &Connection,
    kind: Kind,
    challenge: &str,
    payload: &Value,
    seconds: i64,
) -> Result<String> {
    let at = now();
    db.execute(
        "DELETE FROM webauthn_challenges WHERE expires_at <= ?1",
        [at],
    )?;
    let token = encode(&random_bytes::<32>());
    db.execute(
        "INSERT INTO webauthn_challenges (id, kind, challenge, payload_json, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            hex(&sha256(token.as_bytes())),
            kind.as_str(),
            challenge,
            payload.to_string(),
            at + seconds
        ],
    )?;
    Ok(token)
}

/// The challenge and payload behind a secret, without using it up.
pub fn peek(db: &Connection, kind: Kind, token: &str) -> Result<(String, Value)> {
    let found: Option<(String, String)> = db
        .query_row(
            "SELECT challenge, payload_json FROM webauthn_challenges
             WHERE id = ?1 AND kind = ?2 AND expires_at > ?3",
            params![hex(&sha256(token.as_bytes())), kind.as_str(), now()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (challenge, payload) = found.ok_or(NOT_ACCEPTED)?;
    let payload = serde_json::from_str(&payload).map_err(|_| NOT_ACCEPTED)?;
    Ok((challenge, payload))
}

/// The same, and nobody can use it again.
pub fn take(db: &Connection, kind: Kind, token: &str) -> Result<(String, Value)> {
    let found = peek(db, kind, token)?;
    db.execute(
        "DELETE FROM webauthn_challenges WHERE id = ?1",
        [hex(&sha256(token.as_bytes()))],
    )?;
    Ok(found)
}

impl App {
    /// The address people use: the one that was set, or on a developer's own
    /// machine the one the browser asked for.
    pub fn site(&self, headers: &HeaderMap) -> Result<RelyingParty> {
        let url = match &self.config.public_url {
            Some(url) => url.clone(),
            None => {
                let text = |name| headers.get(name).and_then(|value| value.to_str().ok());
                let host = text(header::HOST).unwrap_or_default();
                let origin = text(header::ORIGIN).filter(|origin| {
                    let authority = origin.split_once("://").map(|(_, rest)| rest);
                    authority.is_some_and(|authority| authority.eq_ignore_ascii_case(host))
                });
                let fallback = format!("http://{host}");
                Url::parse(origin.unwrap_or(&fallback)).map_err(|_| {
                    Error::bad_request("bad_host", "This address cannot be used to sign in.")
                })?
            }
        };
        let id = url.host_str().unwrap_or_default().to_owned();
        Ok(RelyingParty {
            id,
            origin: url.origin().ascii_serialization(),
        })
    }

    /// Runs to its end even when the browser goes away halfway, so that nothing
    /// is left half made.
    pub async fn to_the_end<T: Send + 'static>(
        work: impl Future<Output = Result<T>> + Send + 'static,
    ) -> Result<T> {
        tokio::spawn(work)
            .await
            .map_err(|error| Error::Internal(error.to_string()))?
    }
}

fn new_challenge() -> String {
    encode(&random_bytes::<32>())
}

/// A browser hands this back when somebody signs in. Ids that Strimi makes are
/// base64url already and stand for themselves.
fn user_handle(user_id: &str) -> String {
    match decode(user_id) {
        Some(bytes) if encode(&bytes) == user_id && bytes.len() <= 64 => user_id.to_owned(),
        _ => encode(&sha256(user_id.as_bytes())),
    }
}

fn creation_options(
    site: &RelyingParty,
    challenge: &str,
    user_id: &str,
    name: &str,
    known: &[String],
) -> Value {
    let kinds = [ES256, EDDSA, RS256].map(|alg| json!({ "type": "public-key", "alg": alg }));
    let known: Vec<Value> = known
        .iter()
        .map(|id| json!({ "type": "public-key", "id": id }))
        .collect();
    json!({
        "challenge": challenge,
        "rp": { "id": site.id, "name": "Strimi" },
        "user": { "id": user_handle(user_id), "name": name, "displayName": name },
        "pubKeyCredParams": kinds,
        "excludeCredentials": known,
        "authenticatorSelection": {
            "residentKey": "required",
            "requireResidentKey": true,
            "userVerification": "required",
        },
        "attestation": "none",
        "timeout": CEREMONY_SECONDS * 1000,
    })
}

#[derive(Deserialize)]
pub struct Finish<T> {
    ceremony: String,
    response: T,
    label: Option<String>,
}

fn passkey_label(label: Option<&str>, caller: &Caller) -> String {
    label
        .and_then(|label| line(label, MAX_LABEL))
        .unwrap_or_else(|| caller.label.clone())
}

fn save_passkey(
    db: &Connection,
    user_id: &str,
    credential: &NewCredential,
    label: &str,
) -> Result<()> {
    let saved = db.execute(
        "INSERT INTO passkeys (id, user_id, credential_id, public_key_cose, sign_count, label,
           created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (credential_id) DO NOTHING",
        params![
            random_id(),
            user_id,
            credential.id,
            credential.public_key_cose,
            credential.sign_count,
            label,
            now()
        ],
    )?;
    if saved == 0 {
        return Err(KNOWN);
    }
    Ok(())
}

/// The credential ids somebody already has.
fn credentials_of(db: &Connection, user_id: &str) -> Result<Vec<String>> {
    Ok(db
        .prepare_cached("SELECT credential_id FROM passkeys WHERE user_id = ?1")?
        .query_map([user_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

struct Invite {
    hash: Vec<u8>,
    label: Option<String>,
    expires_at: i64,
}

fn find_invite(db: &Connection, token: &str) -> Result<Invite> {
    let hash = sha256(token.as_bytes());
    db.query_row(
        "SELECT hash, label, expires_at FROM invites
         WHERE hash = ?1 AND expires_at > ?2 AND redeemed_at IS NULL AND cancelled_at IS NULL",
        params![hash, now()],
        |row| {
            Ok(Invite {
                hash: row.get(0)?,
                label: row.get(1)?,
                expires_at: row.get(2)?,
            })
        },
    )
    .optional()?
    .ok_or(INVITE_GONE)
}

pub async fn invite(State(app): State<Arc<App>>, Path(token): Path<String>) -> Result<Json<Value>> {
    let invite = app.db.read(move |db| find_invite(db, &token)).await?;
    Ok(Json(json!({
        "valid": true,
        "label": invite.label,
        "expiresAt": invite.expires_at,
    })))
}

#[derive(Deserialize)]
pub struct Joining {
    token: String,
    name: String,
}

pub async fn register_options(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Joining>,
) -> Result<Json<Value>> {
    let site = app.site(&headers)?;
    let name = line(&body.name, MAX_NAME).ok_or(Error::bad_request(
        "bad_name",
        "Give a name of at most 50 letters.",
    ))?;
    app.db
        .write(move |db| {
            let invite = find_invite(db, &body.token)?;
            let (challenge, user_id) = (new_challenge(), random_id());
            let options = creation_options(&site, &challenge, &user_id, &name, &[]);
            let payload = json!({ "invite": hex(&invite.hash), "name": name, "userId": user_id });
            let ceremony = begin(db, Kind::Register, &challenge, &payload, CEREMONY_SECONDS)?;
            Ok(Json(json!({ "ceremony": ceremony, "options": options })))
        })
        .await
}

struct Newcomer {
    invite: Vec<u8>,
    user_id: String,
    name: String,
    credential: NewCredential,
    label: String,
    caller: Caller,
}

pub async fn register_verify(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    caller: Caller,
    Json(body): Json<Finish<Registration>>,
) -> Result<Response> {
    let site = app.site(&headers)?;
    let ceremony = body.ceremony;
    let (challenge, payload) = app
        .db
        .write(move |db| take(db, Kind::Register, &ceremony))
        .await?;
    let credential = verify_registration(&site, &challenge, &body.response)?;
    let text = |name: &str| {
        payload[name]
            .as_str()
            .map(str::to_owned)
            .ok_or(NOT_ACCEPTED)
    };
    let newcomer = Newcomer {
        invite: unhex(&text("invite")?).ok_or(NOT_ACCEPTED)?,
        user_id: text("userId")?,
        name: text("name")?,
        credential,
        label: passkey_label(body.label.as_deref(), &caller),
        caller: caller.named(body.label.as_deref()),
    };
    App::to_the_end(async move {
        let entry = join(&app, newcomer).await?;
        Ok(app.entered(entry))
    })
    .await
}

/// Holds the invite, makes the account on the media server, and only then
/// lets the person in. If anything fails, all of it is undone.
async fn join(app: &App, newcomer: Newcomer) -> Result<devices::Entry> {
    let (hash, user_id) = (newcomer.invite.clone(), newcomer.user_id.clone());
    let credential_id = newcomer.credential.id.clone();
    app.db
        .write(move |db| {
            let known: bool = db.query_row(
                "SELECT EXISTS (SELECT 1 FROM passkeys WHERE credential_id = ?1)",
                [credential_id],
                |row| row.get(0),
            )?;
            if known {
                return Err(KNOWN);
            }
            let held = db.execute(
                "UPDATE invites SET claimed_by = ?2, claimed_at = ?3
                 WHERE hash = ?1 AND expires_at > ?3 AND redeemed_at IS NULL
                   AND cancelled_at IS NULL
                   AND (claimed_by IS NULL OR claimed_at <= ?3 - ?4)",
                params![hash, user_id, now(), CLAIM_SECONDS],
            )?;
            (held == 1).then_some(()).ok_or(INVITE_GONE)
        })
        .await?;

    let (hash, user_id) = (newcomer.invite.clone(), newcomer.user_id.clone());
    let account = match &app.upstream {
        Some(upstream) => accounts::create(app, upstream, &newcomer.name)
            .await
            .map(Some),
        None => Ok(None),
    };
    let result = match account {
        Ok(account) => {
            let made = account.clone();
            let entered = app
                .db
                .write(move |db| let_in(db, &newcomer, made.as_deref()))
                .await;
            if let (Err(_), Some(account)) = (&entered, account) {
                accounts::remove(app, account).await;
            }
            entered
        }
        Err(error) => Err(error),
    };
    if result.is_err() {
        app.db
            .write(move |db| {
                db.execute(
                    "UPDATE invites SET claimed_by = NULL, claimed_at = NULL
                     WHERE hash = ?1 AND claimed_by = ?2 AND redeemed_at IS NULL",
                    params![hash, user_id],
                )?;
                Ok(())
            })
            .await?;
    }
    result
}

fn let_in(db: &Connection, newcomer: &Newcomer, account: Option<&str>) -> Result<devices::Entry> {
    let Newcomer {
        invite,
        user_id,
        name,
        credential,
        label,
        caller,
    } = newcomer;
    let redeemed = db.execute(
        "UPDATE invites SET redeemed_at = ?3
         WHERE hash = ?1 AND claimed_by = ?2 AND redeemed_at IS NULL AND cancelled_at IS NULL",
        params![invite, user_id, now()],
    )?;
    if redeemed == 0 {
        return Err(INVITE_GONE);
    }
    // Only the invite says what somebody may do, never what the browser sent.
    db.execute(
        "INSERT INTO users (id, name, role, created_at, device_limit, invited_by,
           upstream_user_id, upstream_managed)
         SELECT ?2, ?3, CASE is_owner WHEN 1 THEN 'owner' ELSE 'friend' END, ?4,
           CASE WHEN unlimited = 1 OR is_owner = 1 THEN NULL ELSE 5 END, created_by, ?5,
           ?5 IS NOT NULL
         FROM invites WHERE hash = ?1",
        params![invite, user_id, name, now(), account],
    )?;
    if let Some(account) = account {
        accounts::keep(db, account)?;
    }
    save_passkey(db, user_id, credential, label)?;
    enter(db, user_id, caller, &[], "register")
}

pub async fn login_options(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let site = app.site(&headers)?;
    let challenge = new_challenge();
    let options = json!({
        "challenge": challenge,
        "rpId": site.id,
        "userVerification": "required",
        "timeout": CEREMONY_SECONDS * 1000,
        // Left empty, the browser offers whatever passkeys it has.
        "allowCredentials": [],
    });
    let ceremony = app
        .db
        .write(move |db| begin(db, Kind::Login, &challenge, &json!({}), CEREMONY_SECONDS))
        .await?;
    Ok(Json(json!({ "ceremony": ceremony, "options": options })))
}

pub async fn login_verify(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    caller: Caller,
    Json(body): Json<Finish<Assertion>>,
) -> Result<Response> {
    let site = app.site(&headers)?;
    let caller = caller.named(body.label.as_deref());
    let ceremony = body.ceremony;
    // Used up in a step of its own, so that a wrong answer uses it up too.
    let (challenge, _) = app
        .db
        .write(move |db| take(db, Kind::Login, &ceremony))
        .await?;
    let user_id = app
        .db
        .write(move |db| recognise(db, &site, &challenge, &body.response))
        .await?;
    let tvs = app.counted_tvs(&user_id).await?;
    let entry = app
        .db
        .write(move |db| enter(db, &user_id, &caller, &tvs, "sign_in"))
        .await?;
    Ok(app.entered(entry))
}

/// Who a passkey belongs to, once its answer has been checked.
fn recognise(
    db: &Connection,
    site: &RelyingParty,
    challenge: &str,
    answer: &Assertion,
) -> Result<String> {
    let found: Option<(String, String, Vec<u8>, u32)> = db
        .query_row(
            "SELECT p.id, p.user_id, p.public_key_cose, p.sign_count
             FROM passkeys p JOIN users u ON u.id = p.user_id
             WHERE p.credential_id = ?1 AND u.revoked_at IS NULL",
            [&answer.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let (passkey, user_id, public_key, sign_count) = found.ok_or(NOT_ACCEPTED)?;
    let handle = answer.response.user_handle.as_deref();
    if handle.is_some_and(|handle| !handle.is_empty() && handle != user_handle(&user_id)) {
        return Err(NOT_ACCEPTED);
    }
    let sign_count = verify_assertion(site, challenge, answer, &public_key, sign_count)?;
    db.execute(
        "UPDATE passkeys SET sign_count = ?2, last_used_at = ?3 WHERE id = ?1",
        params![passkey, sign_count, now()],
    )?;
    Ok(user_id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Replacement {
    pending: String,
    remove_device_id: String,
    label: Option<String>,
}

pub async fn login_replace(
    State(app): State<Arc<App>>,
    caller: Caller,
    Json(body): Json<Replacement>,
) -> Result<Response> {
    let caller = caller.named(body.label.as_deref());
    devices::replace(&app, body.pending, body.remove_device_id, caller).await
}

pub async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let passkeys: Vec<Value> = app
        .db
        .read(move |db| {
            Ok(db
                .prepare_cached(
                    "SELECT id, label, created_at, last_used_at FROM passkeys
                     WHERE user_id = ?1 ORDER BY created_at, id",
                )?
                .query_map([session.user_id], |row| {
                    Ok(json!({
                        "id": row.get::<_, String>(0)?,
                        "label": row.get::<_, String>(1)?,
                        "createdAt": row.get::<_, i64>(2)?,
                        "lastUsedAt": row.get::<_, Option<i64>>(3)?,
                    }))
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    Ok(Json(json!({ "passkeys": passkeys })))
}

fn begin_adding(
    db: &Connection,
    site: &RelyingParty,
    user_id: &str,
    proof: (&str, &str),
) -> Result<Json<Value>> {
    let me = Me::find(db, user_id)?.ok_or(NOT_ACCEPTED)?;
    let challenge = new_challenge();
    let known = credentials_of(db, user_id)?;
    let options = creation_options(site, &challenge, user_id, &me.name, &known);
    let payload = json!({ "userId": user_id, proof.0: proof.1 });
    let ceremony = begin(db, Kind::AddPasskey, &challenge, &payload, CEREMONY_SECONDS)?;
    Ok(Json(json!({ "ceremony": ceremony, "options": options })))
}

pub async fn add_options(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let site = app.site(&headers)?;
    app.db
        .write(move |db| begin_adding(db, &site, &session.user_id, ("session", &session.id)))
        .await
}

pub async fn add_verify(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    caller: Caller,
    Json(body): Json<Finish<Registration>>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let site = app.site(&headers)?;
    let ceremony = body.ceremony;
    let (challenge, payload) = app
        .db
        .write(move |db| take(db, Kind::AddPasskey, &ceremony))
        .await?;
    // Only the very session that asked may finish this.
    if payload["session"].as_str() != Some(&session.id) {
        return Err(NOT_ACCEPTED);
    }
    let credential = verify_registration(&site, &challenge, &body.response)?;
    let label = passkey_label(body.label.as_deref(), &caller);
    app.db
        .write(move |db| {
            save_passkey(db, &session.user_id, &credential, &label)?;
            record(db, &session.user_id, "passkey_added", Some(&caller))
        })
        .await?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn remove(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    app.db
        .write(move |db| {
            let (theirs, all): (bool, i64) = db.query_row(
                "SELECT COALESCE(MAX(id = ?2), 0), COUNT(*) FROM passkeys WHERE user_id = ?1",
                params![session.user_id, id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if !theirs {
                return Err(Error::new(
                    StatusCode::NOT_FOUND,
                    "no_such_passkey",
                    "That passkey is not here any more.",
                ));
            }
            if all == 1 {
                return Err(Error::bad_request(
                    "last_passkey",
                    "This is your only passkey. Add another one first.",
                ));
            }
            db.execute("DELETE FROM passkeys WHERE id = ?1", [id])?;
            Ok(())
        })
        .await?;
    Ok(Json(json!({ "ok": true })))
}

/// A code, and an address that carries it, for signing in on another device.
pub async fn add_link(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>)> {
    let session = app.require_session(&headers).await?;
    let site = app.site(&headers)?;
    let expires_at = now() + CODE_SECONDS;
    let code = app
        .db
        .write(move |db| {
            // A newer code replaces the one before, which may be on some screen.
            db.execute(
                "DELETE FROM device_add_codes WHERE user_id = ?1 OR expires_at <= ?2",
                params![session.user_id, now()],
            )?;
            let (code, hash) = new_code();
            db.execute(
                "INSERT INTO device_add_codes (code_hash, user_id, created_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![hash, session.user_id, now(), expires_at],
            )?;
            Ok(code)
        })
        .await?;
    // After the # it stays in the browser, and out of every log on the way.
    let url = format!("{}/app/add-device#{code}", site.origin);
    let answer = json!({ "code": code, "url": url, "expiresAt": expires_at });
    Ok((StatusCode::CREATED, Json(answer)))
}

#[derive(Deserialize)]
pub struct AddCode {
    code: String,
}

pub async fn add_device_options(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<AddCode>,
) -> Result<Json<Value>> {
    let site = app.site(&headers)?;
    app.db
        .write(move |db| {
            let hash = code_hash(&body.code);
            let user_id: Option<String> = db
                .query_row(
                    "SELECT user_id FROM device_add_codes
                     WHERE code_hash = ?1 AND used_at IS NULL AND expires_at > ?2",
                    params![hash, now()],
                    |row| row.get(0),
                )
                .optional()?;
            let user_id = user_id.ok_or(CODE_GONE)?;
            begin_adding(db, &site, &user_id, ("code", &hex(&hash)))
        })
        .await
}

pub async fn add_device_verify(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    caller: Caller,
    Json(body): Json<Finish<Registration>>,
) -> Result<Response> {
    let site = app.site(&headers)?;
    let ceremony = body.ceremony;
    let (challenge, payload) = app
        .db
        .write(move |db| take(db, Kind::AddPasskey, &ceremony))
        .await?;
    let text = |name: &str| {
        payload[name]
            .as_str()
            .map(str::to_owned)
            .ok_or(NOT_ACCEPTED)
    };
    let code = unhex(&text("code")?).ok_or(NOT_ACCEPTED)?;
    let user_id = text("userId")?;
    let credential = verify_registration(&site, &challenge, &body.response)?;
    let label = passkey_label(body.label.as_deref(), &caller);
    let caller = caller.named(body.label.as_deref());
    let tvs = app.counted_tvs(&user_id).await?;
    let entry = app
        .db
        .write(move |db| {
            let used = db.execute(
                "UPDATE device_add_codes SET used_at = ?2
                 WHERE code_hash = ?1 AND used_at IS NULL AND expires_at > ?2",
                params![code, now()],
            )?;
            if used == 0 {
                return Err(CODE_GONE);
            }
            save_passkey(db, &user_id, &credential, &label)?;
            record(db, &user_id, "passkey_added", Some(&caller))?;
            enter(db, &user_id, &caller, &tvs, "sign_in")
        })
        .await?;
    Ok(app.entered(entry))
}

#[derive(Deserialize, Default)]
pub struct InviteQuery {
    next: Option<String>,
}

fn safe_next(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > 512
        || !(trimmed == "/app" || trimmed.starts_with("/app/") || trimmed.starts_with("/app?"))
        || trimmed.starts_with("//")
        || trimmed.contains('\\')
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    Some(trimmed)
}

/// Invites are sent as `/invite/<token>`, which older ones already were.
pub async fn invite_page(Path(token): Path<String>, Query(query): Query<InviteQuery>) -> Response {
    use axum::response::{IntoResponse, Redirect};
    if !is_url_safe(&token, 64) {
        return Redirect::temporary("/app").into_response();
    }
    let mut target = format!("/app/invite/{token}");
    if let Some(next) = query.next.as_deref().and_then(safe_next)
        && let Ok(mut parsed) = Url::parse("https://strimi.local")
    {
        parsed.set_path(&target);
        parsed.query_pairs_mut().append_pair("next", next);
        if let Some(encoded) = parsed.query() {
            target = format!("/app/invite/{token}?{encoded}");
        }
    }
    Redirect::temporary(&target).into_response()
}
