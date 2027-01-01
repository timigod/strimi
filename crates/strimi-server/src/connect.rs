//! Getting Strimi onto a device: the guides, the six digits it shows, and a name
//! and password for apps that cannot show any.

use std::sync::Arc;

use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, Nonce, Payload},
};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    app::App,
    auth::Session,
    config::Secret,
    devices::{Caller, record},
    error::{Error, Result},
    push::meta,
    upstream::Upstream,
    util::{decode_key, encode, now, random_bytes},
};

const GUIDES: &str = include_str!("connect_guides.json");
const STORED_KEY: &str = "credential_key";

const NOT_LINKED: Error = Error::new(
    StatusCode::FORBIDDEN,
    "viewer_not_linked",
    "Your account is not linked to the library yet.",
);
const BAD_CODE: Error = Error::bad_request("bad_code", "Enter the 6 digits shown on your device.");
const NO_SUCH_CODE: Error = Error::new(
    StatusCode::NOT_FOUND,
    "code_not_found",
    "That code did not work. Check it, or get a new one on your device.",
);
const BUSY: Error = Error::new(
    StatusCode::CONFLICT,
    "connect_busy",
    "Still working on the last one. Try again in a moment.",
);

/// Where a TV finds the library, and where a browser finds Strimi.
struct Addresses {
    scheme: String,
    host: String,
    site: String,
    origin: String,
}

impl Addresses {
    fn full(&self) -> String {
        format!("{}://{}", self.scheme, self.host)
    }

    fn fill_in(&self, text: &str) -> String {
        text.replace("{address}", &self.full())
            .replace("{origin}", &self.origin)
            .replace("{scheme}", &self.scheme)
            .replace("{host}", &self.host)
            .replace("{site}", &self.site)
            .replace("{length}", &self.host.chars().count().to_string())
    }
}

impl App {
    fn addresses(&self, headers: &HeaderMap) -> Result<Addresses> {
        let origin = self.site(headers)?.origin;
        let (scheme, site) = origin.split_once("://").unwrap_or(("https", &origin));
        let (scheme, host) = match self.config.services.tv_host.as_deref() {
            Some(host) => ("https", host),
            None => (scheme, site),
        };
        Ok(Addresses {
            scheme: scheme.into(),
            host: host.into(),
            site: site.into(),
            origin,
        })
    }
}

/// Only the name. None when this server was asked in a way that has none.
pub fn tv_host(app: &App, headers: &HeaderMap) -> Option<String> {
    Some(app.addresses(headers).ok()?.host)
}

/// Every text in the guides, with this server's own addresses.
fn fill_in(value: &mut Value, addresses: &Addresses) {
    match value {
        Value::String(text) if text.contains('{') => *text = addresses.fill_in(text),
        Value::Array(all) => all.iter_mut().for_each(|value| fill_in(value, addresses)),
        Value::Object(all) => all.values_mut().for_each(|value| fill_in(value, addresses)),
        _ => {}
    }
}

pub async fn guides(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    app.require_session(&headers).await?;
    let addresses = app.addresses(&headers)?;
    let mut guides: Value =
        serde_json::from_str(GUIDES).map_err(|error| Error::Internal(error.to_string()))?;
    fill_in(&mut guides, &addresses);
    guides["host"] = json!(addresses.host);
    guides["address"] = json!(addresses.full());
    Ok(Json(guides))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Code {
    code: String,
}

pub async fn quick_connect(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    caller: Caller,
    Json(body): Json<Code>,
) -> Result<Response> {
    let session = app.require_session(&headers).await?;
    // TVs show the digits in two groups, and people type the space.
    let code: String = body.code.chars().filter(|c| !c.is_whitespace()).collect();
    if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(BAD_CODE);
    }
    App::to_the_end(async move {
        // Check the limit before approving either kind of code.
        let turn = app.turns.try_take(format!("connect:{}", session.user_id));
        let _turn = turn.ok_or(BUSY)?;
        if let Some(limit) = session.me.device_limit {
            let devices = app.device_slots(&session.user_id).await?;
            if i64::try_from(devices).unwrap_or(i64::MAX) >= limit {
                let open = app.devices_of(&session.user_id, Some(session.id)).await?;
                let code = "device_limit_reached";
                let message = "Remove a device to connect this one.";
                let refusal = json!({
                    "code": code,
                    "error": { "code": code, "message": message },
                    "limit": limit,
                    "devices": open["devices"],
                });
                return Ok((StatusCode::CONFLICT, Json(refusal)).into_response());
            }
        }
        if app.approve_desktop_code(&code, &session) {
            // device_poll records sign_in when the desktop collects its session.
            return Ok(Json(json!({ "ok": true })).into_response());
        }
        let account = session.upstream_user_id.as_deref().ok_or(NOT_LINKED)?;
        if !app
            .require_upstream()?
            .authorize_code(&code, account)
            .await?
        {
            return Err(NO_SUCH_CODE);
        }
        let user_id = session.user_id;
        app.db
            .write(move |db| record(db, &user_id, "tv_connected", Some(&caller)))
            .await?;
        Ok(Json(json!({ "ok": true })).into_response())
    })
    .await
}

/// Seals passwords before they are written down.
struct Vault(Aes256Gcm);

impl Vault {
    fn new(key: &[u8; 32]) -> Self {
        Self(Aes256Gcm::new(&(*key).into()))
    }

    /// The key from the settings, or else one this server made for itself.
    fn open(db: &Connection, own: Option<&Secret<[u8; 32]>>) -> Result<Self> {
        if let Some(Secret(key)) = own {
            return Ok(Self::new(key));
        }
        if meta(db, STORED_KEY)?.is_none() {
            db.execute(
                "INSERT INTO server_meta (key, value) VALUES (?1, ?2)",
                [STORED_KEY, &encode(&random_bytes::<32>())],
            )?;
        }
        let key = meta(db, STORED_KEY)?.and_then(|key| decode_key(&key));
        let key = key.ok_or_else(|| Error::Internal("the stored key is damaged".into()))?;
        Ok(Self::new(&key))
    }

    /// What a sealed password belongs to, so that it cannot be moved to somebody
    /// else, or an old one put back.
    fn owner(user_id: &str, generation: i64) -> String {
        json!(["app-login", user_id, generation]).to_string()
    }

    fn seal(&self, user_id: &str, generation: i64, password: &str) -> Result<([u8; 12], Vec<u8>)> {
        let nonce = random_bytes::<12>();
        let sealed = self.0.encrypt(
            &Nonce::<Aes256Gcm>::from(nonce),
            Payload {
                msg: password.as_bytes(),
                aad: Self::owner(user_id, generation).as_bytes(),
            },
        );
        let sealed = sealed.map_err(|_| Error::Internal("a password was not sealed".into()))?;
        Ok((nonce, sealed))
    }

    fn unseal(
        &self,
        user_id: &str,
        generation: i64,
        nonce: &[u8],
        sealed: &[u8],
    ) -> Option<String> {
        let nonce: [u8; 12] = nonce.try_into().ok()?;
        let owner = Self::owner(user_id, generation);
        let payload = Payload {
            msg: sealed,
            aad: owner.as_bytes(),
        };
        let password = self
            .0
            .decrypt(&Nonce::<Aes256Gcm>::from(nonce), payload)
            .ok()?;
        String::from_utf8(password).ok()
    }
}

/// Keeps the sign-in of somebody whose id changes. It is sealed for the old id,
/// so it is opened and sealed again. One that does not open is as good as none.
pub fn rename_login(
    db: &Connection,
    own: Option<&Secret<[u8; 32]>>,
    from: &str,
    to: &str,
) -> Result<()> {
    let row: Option<(Vec<u8>, Vec<u8>, i64)> = db
        .query_row(
            "SELECT password_nonce, password_ciphertext, generation FROM app_logins
             WHERE user_id = ?1",
            [from],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((nonce, sealed, generation)) = row else {
        return Ok(());
    };
    let vault = Vault::open(db, own)?;
    let Some(password) = vault.unseal(from, generation, &nonce, &sealed) else {
        eprintln!("an app sign-in was left out: STRIMI_CREDENTIAL_KEY is not the key it needs");
        db.execute("DELETE FROM app_logins WHERE user_id = ?1", [from])?;
        return Ok(());
    };
    let (nonce, sealed) = vault.seal(to, generation, &password)?;
    db.execute(
        "UPDATE app_logins SET user_id = ?2, password_nonce = ?3, password_ciphertext = ?4
         WHERE user_id = ?1",
        params![from, to, &nonce[..], sealed],
    )?;
    Ok(())
}

struct Login {
    username: String,
    password: String,
}

impl App {
    /// The sign-in kept for somebody. One that cannot be read any more, because
    /// the key is another one now, is as good as none.
    async fn app_login(&self, user_id: &str) -> Result<Option<Login>> {
        let user_id = user_id.to_owned();
        let own = self.config.services.credential_key.clone();
        self.db
            .write(move |db| {
                type Row = (String, Vec<u8>, Vec<u8>, i64);
                let row: Option<Row> = db
                    .query_row(
                        "SELECT username, password_nonce, password_ciphertext, generation
                         FROM app_logins WHERE user_id = ?1",
                        [&user_id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                    )
                    .optional()?;
                let Some((username, nonce, sealed, generation)) = row else {
                    return Ok(None);
                };
                let vault = Vault::open(db, own.as_ref())?;
                let password = vault.unseal(&user_id, generation, &nonce, &sealed);
                Ok(password.map(|password| Login { username, password }))
            })
            .await
    }

    fn login_answer(&self, headers: &HeaderMap, login: Option<Login>) -> Result<Json<Value>> {
        let addresses = self.addresses(headers)?;
        let mut answer = json!({
            "configured": login.is_some(),
            "host": addresses.host,
            "address": addresses.full(),
        });
        if let Some(login) = login {
            answer["username"] = json!(login.username);
            answer["password"] = json!(login.password);
        }
        Ok(Json(answer))
    }
}

/// Letters and digits that no TV font makes look alike, in groups that are easy
/// to copy by hand.
fn new_password() -> String {
    const LETTERS: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut password = String::new();
    while password.len() < 24 {
        // What falls outside is drawn again, so every letter is as likely.
        let at = usize::from(random_bytes::<1>()[0] % 32);
        let Some(letter) = LETTERS.get(at) else {
            continue;
        };
        if password.len() % 5 == 4 {
            password.push('-');
        }
        password.push(char::from(*letter));
    }
    password
}

pub async fn show_login(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let login = app.app_login(&session.user_id).await?;
    app.login_answer(&headers, login)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewLogin {
    #[serde(default)]
    reset: bool,
}

pub async fn make_login(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<NewLogin>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let account = session.upstream_user_id.clone().ok_or(NOT_LINKED)?;
    let login = {
        let app = Arc::clone(&app);
        App::to_the_end(async move {
            let turn = app.turns.try_take(format!("connect:{}", session.user_id));
            let _turn = turn.ok_or(BUSY)?;
            let existing = app.app_login(&session.user_id).await?;
            if !body.reset
                && let Some(login) = existing
            {
                return Ok(login);
            }
            if let Some(limit) = session.me.device_limit
                && i64::try_from(app.device_slots(&session.user_id).await?).unwrap_or(i64::MAX)
                    >= limit
                && (existing.is_none()
                    || !app.tvs(&session.user_id).await?.iter().any(|tv| tv.infuse))
            {
                return Err(Error::new(
                    StatusCode::CONFLICT,
                    "device_limit_reached",
                    "Remove a device to connect this one.",
                ));
            }
            change_password(&app, app.require_upstream()?, &session, &account).await
        })
        .await?
    };
    app.login_answer(&headers, Some(login))
}

/// The new password is written down before the media server hears of it, so that
/// it is never one nobody knows. When the media server says no, the note goes.
async fn change_password(
    app: &App,
    upstream: &Upstream,
    session: &Session,
    account: &str,
) -> Result<Login> {
    let username = upstream.user_name(account).await?;
    let password = new_password();
    let own = app.config.services.credential_key.clone();
    let (user_id, name, secret) = (session.user_id.clone(), username.clone(), password.clone());
    app.db
        .write(move |db| {
            let last: Option<i64> = db
                .query_row(
                    "SELECT generation FROM app_logins WHERE user_id = ?1",
                    [&user_id],
                    |row| row.get(0),
                )
                .optional()?;
            let generation = last.unwrap_or(0) + 1;
            let vault = Vault::open(db, own.as_ref())?;
            let (nonce, sealed) = vault.seal(&user_id, generation, &secret)?;
            db.execute(
                "INSERT INTO app_logins (user_id, username, password_ciphertext, password_nonce,
                   generation, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
                 ON CONFLICT (user_id) DO UPDATE SET username = excluded.username,
                   password_ciphertext = excluded.password_ciphertext,
                   password_nonce = excluded.password_nonce,
                   generation = excluded.generation, updated_at = excluded.updated_at",
                params![user_id, name, sealed, &nonce[..], generation, now()],
            )?;
            Ok(())
        })
        .await?;
    if let Err(error) = upstream.set_password(account, &password).await {
        let user_id = session.user_id.clone();
        app.db
            .write(move |db| {
                db.execute("DELETE FROM app_logins WHERE user_id = ?1", [user_id])?;
                Ok(())
            })
            .await?;
        return Err(error);
    }
    Ok(Login { username, password })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_password_opens_only_for_its_person_and_time() {
        let vault = Vault::new(&[7; 32]);
        let (nonce, sealed) = vault.seal("ada", 1, "secret").unwrap();
        assert_eq!(
            vault.unseal("ada", 1, &nonce, &sealed).as_deref(),
            Some("secret")
        );
        assert_eq!(vault.unseal("ben", 1, &nonce, &sealed), None);
        assert_eq!(vault.unseal("ada", 2, &nonce, &sealed), None);
        assert_eq!(Vault::new(&[8; 32]).unseal("ada", 1, &nonce, &sealed), None);
        assert_eq!(vault.unseal("ada", 1, &nonce[..4], &sealed), None);
    }

    #[test]
    fn a_password_has_five_groups_of_four() {
        let password = new_password();
        let groups: Vec<&str> = password.split('-').collect();
        assert_eq!(groups.len(), 5);
        assert!(groups.iter().all(|group| group.len() == 4));
        assert_ne!(password, new_password());
    }

    #[test]
    fn the_guides_name_this_server() {
        let addresses = Addresses {
            scheme: "https".into(),
            host: "tv.example".into(),
            site: "watch.example".into(),
            origin: "http://watch.example".into(),
        };
        let mut guides: Value = serde_json::from_str(GUIDES).unwrap();
        fill_in(&mut guides, &addresses);
        let text = guides.to_string();
        assert!(!text.contains("{host}") && !text.contains("{site}"));
        assert!(!text.contains("{address}") && !text.contains("{length}"));
        assert!(text.contains("https://tv.example"));
        assert!(text.contains("http://watch.example"));
        assert!(text.contains("type the 10 characters"));
        assert!(text.contains("Open **watch.example** in Safari"));
        let ids: Vec<&str> = guides["guides"]
            .as_array()
            .unwrap()
            .iter()
            .map(|guide| guide["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            [
                "apple-tv",
                "lg",
                "samsung",
                "google-tv",
                "fire-tv",
                "roku",
                "xbox",
                "iphone",
                "android",
                "computer"
            ]
        );
        // Every answer of the finder leads somewhere that exists.
        for check in guides["finder"]["checks"].as_array().unwrap() {
            for answer in check["answers"].as_array().unwrap() {
                let guide = answer["guide"].as_str();
                let next = answer["check"].as_str();
                let mut checks = guides["finder"]["checks"].as_array().unwrap().iter();
                assert!(
                    guide.is_some_and(|guide| ids.contains(&guide))
                        || next.is_some_and(|next| checks.any(|check| check["id"] == next))
                );
            }
        }
    }
}
