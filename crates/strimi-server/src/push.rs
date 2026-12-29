//! Alerts on people's phones and computers, through their browser's own push
//! service. The service carries each one without being able to read it.
//!
//! RFC 8291 says how an alert is sealed, and RFC 8292 how its sender signs.

use std::{sync::Arc, time::Duration};

use aes_gcm::{
    Aes128Gcm, KeyInit,
    aead::{Aead, Nonce},
};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
};
use hkdf::Hkdf;
use p256::{
    PublicKey, SecretKey,
    ecdsa::{Signature, SigningKey, signature::Signer},
};
use reqwest::{Client, redirect::Policy};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;
use url::Url;

use crate::{
    app::App,
    config::{Config, VapidConfig},
    error::{Error, Result},
    util::{decode, encode, now, random_bytes},
};

pub const PUBLIC_KEY: &str = "vapid_public_key";
pub const PRIVATE_KEY: &str = "vapid_private_key";
/// A push service gives up on a phone that stays off for this long.
const KEEP_SECONDS: u32 = 60 * 60 * 24;
const TOKEN_SECONDS: i64 = 60 * 60 * 12;
const RECORD_SIZE: u32 = 4096;
/// What fits in one record next to its padding mark and seal.
const MAX_PAYLOAD: usize = RECORD_SIZE as usize - 17 - 86;
const MAX_BROWSERS: i64 = 10;
/// Where the browsers' makers run their push services. Strimi posts to these
/// and to nothing else, whatever address a browser is made to send.
const SERVICES: &[&str] = &[
    "fcm.googleapis.com",
    "jmt17.google.com",
    "push.apple.com",
    "push.services.mozilla.com",
    "notify.windows.com",
];

const BAD_SUBSCRIPTION: Error = Error::bad_request(
    "bad_subscription",
    "This browser's alerts cannot be used here.",
);

/// The keys every alert is signed with. Browsers tie their subscription to the
/// public one, so a pair is made once and then kept.
pub struct Vapid {
    pub public_key: String,
    key: SecretKey,
}

impl Vapid {
    pub fn parse(keys: &VapidConfig) -> Result<Self> {
        let bad = || Error::Internal("the keys for alerts do not fit together".into());
        let bytes = decode(&keys.private_key).ok_or_else(bad)?;
        let key = SecretKey::from_slice(&bytes).map_err(|_| bad())?;
        let public_key = encode(&key.public_key().to_sec1_bytes_open());
        if public_key != keys.public_key.trim_end_matches('=') {
            return Err(bad());
        }
        Ok(Self { public_key, key })
    }

    fn generate() -> (Self, VapidConfig) {
        let key = random_key();
        let public_key = encode(&key.public_key().to_sec1_bytes_open());
        let keys = VapidConfig {
            public_key: public_key.clone(),
            private_key: encode(&key.to_bytes()),
        };
        (Self { public_key, key }, keys)
    }

    /// The `Authorization` header for one push service.
    fn authorization(&self, audience: &str, subject: &str, at: i64) -> String {
        let head = encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = json!({ "aud": audience, "exp": at + TOKEN_SECONDS, "sub": subject });
        let signed = format!("{head}.{}", encode(claims.to_string().as_bytes()));
        let signature: Signature = SigningKey::from(&self.key).sign(signed.as_bytes());
        let token = format!("{signed}.{}", encode(&signature.to_bytes()));
        format!("vapid t={token}, k={}", self.public_key)
    }
}

trait OpenPoint {
    /// Both coordinates after a 4, which is the only form browsers use.
    fn to_sec1_bytes_open(&self) -> Vec<u8>;
}

impl OpenPoint for PublicKey {
    fn to_sec1_bytes_open(&self) -> Vec<u8> {
        use p256::elliptic_curve::sec1::ToSec1Point;
        self.to_sec1_point(false).as_bytes().to_vec()
    }
}

fn random_key() -> SecretKey {
    loop {
        // Nearly every 32 bytes are a key. The few that are not are skipped.
        if let Ok(key) = SecretKey::from_slice(&random_bytes::<32>()) {
            return key;
        }
    }
}

pub fn meta(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT value FROM server_meta WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn stored_keys(db: &Connection) -> Result<Option<VapidConfig>> {
    let public_key = meta(db, PUBLIC_KEY)?;
    let private_key = meta(db, PRIVATE_KEY)?;
    Ok(public_key
        .zip(private_key)
        .map(|(public_key, private_key)| VapidConfig {
            public_key,
            private_key,
        }))
}

pub fn store_keys(db: &Connection, keys: &VapidConfig) -> Result<()> {
    for (key, value) in [
        (PUBLIC_KEY, &keys.public_key),
        (PRIVATE_KEY, &keys.private_key),
    ] {
        db.execute(
            "INSERT INTO server_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
    }
    Ok(())
}

/// The keys of one browser that asked for alerts.
#[derive(Clone)]
pub struct Receiver {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
}

/// Seals a message so that only this browser can read it.
fn seal(receiver: &Receiver, message: &[u8], key: &SecretKey, salt: &[u8; 16]) -> Result<Vec<u8>> {
    let point = decode(receiver.p256dh.trim_end_matches('=')).ok_or(BAD_SUBSCRIPTION)?;
    let theirs = PublicKey::from_sec1_bytes(&point).map_err(|_| BAD_SUBSCRIPTION)?;
    let auth = decode(receiver.auth.trim_end_matches('=')).ok_or(BAD_SUBSCRIPTION)?;
    if point.len() != 65 || auth.len() != 16 {
        return Err(BAD_SUBSCRIPTION);
    }
    if message.len() > MAX_PAYLOAD {
        return Err(Error::Internal("an alert is too long to send".into()));
    }
    let ours = key.public_key().to_sec1_bytes_open();
    let shared = key.diffie_hellman(&theirs);

    let info = [b"WebPush: info\0".as_slice(), &point, &ours].concat();
    let secret: [u8; 32] = derive(&auth, shared.raw_secret_bytes(), &info);
    let content_key: [u8; 16] = derive(salt, &secret, b"Content-Encoding: aes128gcm\0");
    let nonce: [u8; 12] = derive(salt, &secret, b"Content-Encoding: nonce\0");

    // The 2 marks the last record. There is only ever one.
    let padded = [message, &[2]].concat();
    let cipher = Aes128Gcm::new(&content_key.into());
    let sealed = cipher
        .encrypt(&Nonce::<Aes128Gcm>::from(nonce), padded.as_slice())
        .map_err(|_| Error::Internal("an alert could not be sealed".into()))?;

    let mut body = salt.to_vec();
    body.extend(RECORD_SIZE.to_be_bytes());
    body.push(65);
    body.extend(ours);
    body.extend(sealed);
    Ok(body)
}

fn derive<const N: usize>(salt: &[u8], secret: &[u8], info: &[u8]) -> [u8; N] {
    let mut out = [0; N];
    Hkdf::<Sha256>::new(Some(salt), secret)
        .expand(info, &mut out)
        .expect("a few bytes are never too many");
    out
}

/// Where an endpoint is, if it belongs to a push service people really have.
fn service(endpoint: &str) -> Option<Url> {
    let url = Url::parse(endpoint).ok()?;
    let host = url.host_str()?;
    let known = SERVICES.iter().any(|service| {
        host.strip_suffix(service)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    });
    let plain = url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    (known && plain && endpoint.len() <= 1024).then_some(url)
}

#[derive(Debug, PartialEq, Eq)]
enum Delivery {
    Sent,
    /// The browser threw this subscription away, so it will never work again.
    Gone,
    Failed,
}

pub struct Sender {
    client: Client,
    relay: Option<Url>,
    subject: String,
}

impl Sender {
    pub fn new(config: &Config) -> Result<Self> {
        // Push services want a way to reach whoever runs the server.
        let public = config.public_url.as_ref();
        let subject = config.vapid_subject.clone().unwrap_or_else(|| {
            public
                .filter(|url| url.scheme() == "https")
                .map_or(env!("CARGO_PKG_REPOSITORY").to_owned(), |url| {
                    url.origin().ascii_serialization()
                })
        });
        Ok(Self {
            client: Client::builder()
                .redirect(Policy::none())
                .timeout(Duration::from_secs(10))
                .build()?,
            relay: config.push_relay.clone(),
            subject,
        })
    }

    async fn deliver(&self, vapid: &Vapid, receiver: &Receiver, message: &[u8]) -> Delivery {
        let Some(url) = service(&receiver.endpoint) else {
            return Delivery::Failed;
        };
        let Ok(body) = seal(receiver, message, &random_key(), &random_bytes()) else {
            return Delivery::Failed;
        };
        let audience = url.origin().ascii_serialization();
        let mut authorization = vapid.authorization(&audience, &self.subject, now());
        let to = match &self.relay {
            Some(relay) => relay.join(url.path()).unwrap_or(url),
            None => url,
        };
        let request = self
            .client
            .post(to)
            .header(header::AUTHORIZATION, std::mem::take(&mut authorization))
            .header(header::CONTENT_ENCODING, "aes128gcm")
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header("ttl", KEEP_SECONDS)
            .header("urgency", "high")
            .body(body);
        match request.send().await.map(|response| response.status()) {
            Ok(status) if status.is_success() => Delivery::Sent,
            Ok(StatusCode::NOT_FOUND | StatusCode::GONE) => Delivery::Gone,
            Ok(status) => {
                eprintln!("a push service answered {status}");
                Delivery::Failed
            }
            Err(error) => {
                // The address of a subscription is a secret of that browser.
                eprintln!("a push service did not answer: {}", error.without_url());
                Delivery::Failed
            }
        }
    }
}

/// What an alert says. The service worker of the app draws it.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Message {
    pub title: String,
    pub body: String,
    pub url: String,
    /// A newer alert with the same tag takes the place of the older one.
    pub tag: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub sent: usize,
    pub removed: usize,
    pub failed: usize,
}

impl App {
    pub async fn vapid(&self) -> Result<Vapid> {
        if let Some(keys) = &self.config.vapid {
            return Vapid::parse(keys);
        }
        if let Some(keys) = self.db.read(stored_keys).await? {
            return Vapid::parse(&keys);
        }
        self.db
            .write(|db| {
                // Somebody else may have been first.
                if let Some(keys) = stored_keys(db)? {
                    return Vapid::parse(&keys);
                }
                let (vapid, keys) = Vapid::generate();
                store_keys(db, &keys)?;
                Ok(vapid)
            })
            .await
    }

    /// Sends one alert to every browser of one person, and forgets the
    /// browsers that no longer take any.
    pub async fn alert(&self, user_id: &str, message: &Message) -> Result<Tally> {
        let user_id = user_id.to_owned();
        let receivers: Vec<Receiver> = self
            .db
            .read(move |db| {
                Ok(db
                    .prepare_cached(
                        "SELECT p.endpoint, p.p256dh, p.auth
                         FROM push_subscriptions p JOIN users u ON u.id = p.user_id
                         WHERE p.user_id = ?1 AND u.revoked_at IS NULL",
                    )?
                    .query_map([user_id], |row| {
                        Ok(Receiver {
                            endpoint: row.get(0)?,
                            p256dh: row.get(1)?,
                            auth: row.get(2)?,
                        })
                    })?
                    .collect::<rusqlite::Result<_>>()?)
            })
            .await?;
        let mut tally = Tally::default();
        if receivers.is_empty() {
            return Ok(tally);
        }
        let vapid = Arc::new(self.vapid().await?);
        let text =
            serde_json::to_vec(message).map_err(|error| Error::Internal(error.to_string()))?;
        // Side by side, so one slow service does not hold up the others.
        let mut under_way = tokio::task::JoinSet::new();
        for receiver in receivers {
            let (push, vapid, text) = (Arc::clone(&self.push), Arc::clone(&vapid), text.clone());
            under_way.spawn(async move {
                let delivery = push.deliver(&vapid, &receiver, &text).await;
                (delivery, receiver.endpoint)
            });
        }
        let mut gone = Vec::new();
        while let Some(done) = under_way.join_next().await {
            match done.map_err(|error| Error::Internal(error.to_string()))? {
                (Delivery::Sent, _) => tally.sent += 1,
                (Delivery::Gone, endpoint) => gone.push(endpoint),
                (Delivery::Failed, _) => tally.failed += 1,
            }
        }
        tally.removed = gone.len();
        if !gone.is_empty() {
            self.db
                .write(move |db| {
                    for endpoint in gone {
                        db.execute(
                            "DELETE FROM push_subscriptions WHERE endpoint = ?1",
                            [endpoint],
                        )?;
                    }
                    Ok(())
                })
                .await?;
        }
        Ok(tally)
    }
}

/// Resolve the receiver at send time. An opt-out or account change while
/// earlier deliveries were in flight must not send an old alert to a new user.
fn arrival(db: &Connection, id: i64) -> Result<Option<(Receiver, Message)>> {
    Ok(db
        .prepare_cached(
            "SELECT a.media_type, a.tmdb_id, a.title, p.endpoint, p.p256dh, p.auth
         FROM arrival_alerts a JOIN users u ON u.id = a.user_id
         JOIN push_subscriptions p ON p.endpoint = a.endpoint AND p.user_id = a.user_id
         WHERE a.delivery_id = ?1 AND u.revoked_at IS NULL AND u.alert_mode <> 'off'",
        )?
        .query_row([id], |row| {
            let kind: String = row.get(0)?;
            let title_id: i64 = row.get(1)?;
            let name: String = row.get(2)?;
            let receiver = Receiver {
                endpoint: row.get(3)?,
                p256dh: row.get(4)?,
                auth: row.get(5)?,
            };
            let message = Message {
                title: format!("{name} is ready"),
                body: "You can watch it now.".into(),
                url: format!("/app/title/{kind}/{title_id}"),
                tag: format!("{kind}:{title_id}"),
            };
            Ok((receiver, message))
        })
        .optional()?)
}

fn settle_arrival(db: &Connection, id: i64, outcome: Delivery) -> Result<()> {
    let sql = match outcome {
        Delivery::Sent => "DELETE FROM arrival_alerts WHERE delivery_id = ?1",
        Delivery::Gone => {
            "DELETE FROM push_subscriptions WHERE (user_id, endpoint) =
            (SELECT user_id, endpoint FROM arrival_alerts WHERE delivery_id = ?1)"
        }
        Delivery::Failed => {
            "UPDATE arrival_alerts SET attempts = attempts + 1,
            next_attempt_at = unixepoch() + (60 << attempts) WHERE delivery_id = ?1"
        }
    };
    db.execute(sql, [id])?;
    Ok(())
}

pub(crate) async fn deliver_arrivals(app: &Arc<App>) -> Result<()> {
    let due = app
        .db
        .read(|db| {
            Ok(db
                .prepare_cached(
                    "SELECT delivery_id FROM arrival_alerts
             WHERE attempts < 8 AND next_attempt_at <= ?1 ORDER BY next_attempt_at LIMIT 100",
                )?
                .query_map([now()], |row| row.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await?;
    if due.is_empty() {
        return Ok(());
    }
    let vapid = Arc::new(app.vapid().await?);
    crate::worker::deliver(app, due, |app, id| {
        let vapid = vapid.clone();
        async move {
            let current = app.db.read(move |db| arrival(db, id)).await?;
            let outcome = if let Some((receiver, message)) = current {
                let text =
                    serde_json::to_vec(&message).map_err(|e| Error::Internal(e.to_string()))?;
                app.push.deliver(&vapid, &receiver, &text).await
            } else {
                // Already removed, or no longer eligible for delivery.
                Delivery::Sent
            };
            app.db
                .write(move |db| settle_arrival(db, id, outcome))
                .await
        }
    })
    .await
}

pub async fn public_key(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    app.require_session(&headers).await?;
    let vapid = app.vapid().await?;
    Ok(Json(json!({ "publicKey": vapid.public_key })))
}

/// The part of a browser's `PushSubscription` that is needed here.
#[derive(Deserialize)]
pub struct Subscription {
    endpoint: String,
    keys: Keys,
}

#[derive(Deserialize)]
struct Keys {
    p256dh: String,
    auth: String,
}

pub async fn subscribe(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Subscription>,
) -> Result<(StatusCode, Json<Value>)> {
    let session = app.require_session(&headers).await?;
    let receiver = Receiver {
        endpoint: body.endpoint,
        p256dh: body.keys.p256dh,
        auth: body.keys.auth,
    };
    service(&receiver.endpoint).ok_or(BAD_SUBSCRIPTION)?;
    // A key that nothing can be sealed for is refused now, not on every alert.
    seal(&receiver, b"", &random_key(), &random_bytes())?;
    app.db
        .write(move |db| {
            db.execute(
                "DELETE FROM arrival_alerts WHERE endpoint = ?1 AND user_id <> ?2",
                params![receiver.endpoint, session.user_id],
            )?;
            db.execute(
                "INSERT INTO push_subscriptions (endpoint, user_id, session_id, p256dh, auth,
                   created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (endpoint) DO UPDATE SET user_id = excluded.user_id,
                   session_id = excluded.session_id, p256dh = excluded.p256dh,
                   auth = excluded.auth, created_at = excluded.created_at",
                params![
                    receiver.endpoint,
                    session.user_id,
                    session.id,
                    receiver.p256dh,
                    receiver.auth,
                    now()
                ],
            )?;
            db.execute(
                "DELETE FROM push_subscriptions WHERE user_id = ?1 AND endpoint NOT IN (
                   SELECT endpoint FROM push_subscriptions WHERE user_id = ?1
                   ORDER BY created_at DESC, rowid DESC LIMIT ?2)",
                params![session.user_id, MAX_BROWSERS],
            )?;
            Ok(())
        })
        .await?;
    Ok((StatusCode::CREATED, Json(json!({ "ok": true }))))
}

#[derive(Deserialize)]
pub struct Endpoint {
    endpoint: String,
}

pub async fn unsubscribe(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Endpoint>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    app.db
        .write(move |db| {
            db.execute(
                "DELETE FROM push_subscriptions WHERE endpoint = ?1 AND user_id = ?2",
                [body.endpoint, session.user_id],
            )?;
            Ok(())
        })
        .await?;
    Ok(Json(json!({ "ok": true })))
}

/// Sends an alert to every browser of whoever asks, so they can see it work.
pub async fn test(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let message = Message {
        title: "Alerts are on".into(),
        body: "You will hear when something is ready to watch.".into(),
        url: "/app".into(),
        tag: "test".into(),
    };
    let tally = app.alert(&session.user_id, &message).await?;
    Ok(Json(
        json!({ "sent": tally.sent, "removed": tally.removed }),
    ))
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Everything that is new.
    All,
    /// Only what they asked for themselves.
    Mine,
    Off,
}

#[derive(Deserialize)]
pub struct Alerts {
    mode: Mode,
}

pub async fn alerts(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    Ok(Json(json!({ "mode": session.me.alert_mode })))
}

pub async fn change_alerts(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Alerts>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let mode = match body.mode {
        Mode::All => "all",
        Mode::Mine => "mine",
        Mode::Off => "off",
    };
    app.db
        .write(move |db| {
            db.execute(
                "UPDATE users SET alert_mode = ?2 WHERE id = ?1",
                [&session.user_id, mode],
            )?;
            if mode == "off" {
                db.execute(
                    "DELETE FROM arrival_alerts WHERE user_id = ?1",
                    [&session.user_id],
                )?;
            }
            Ok(())
        })
        .await?;
    Ok(Json(json!({ "mode": mode })))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The worked example in RFC 8291, appendix A.
    #[test]
    fn the_example_of_the_standard_comes_out_the_same() {
        let receiver = Receiver {
            endpoint: String::new(),
            p256dh: "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6S\
                     RpkNtoIAiw4"
                .into(),
            auth: "BTBZMqHH6r4Tts7J_aSIgg".into(),
        };
        let key = decode("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw").unwrap();
        let salt = decode("DGv6ra1nlYgDCS1FRnbzlw").unwrap();
        let sealed = seal(
            &receiver,
            b"When I grow up, I want to be a watermelon",
            &SecretKey::from_slice(&key).unwrap(),
            &salt.try_into().unwrap(),
        )
        .unwrap();
        assert_eq!(
            encode(&sealed),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLoc\
             InmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLV\
             WGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    #[test]
    fn alerts_only_go_to_push_services() {
        for endpoint in [
            "https://fcm.googleapis.com/fcm/send/a",
            "https://web.push.apple.com/a",
            "https://updates.push.services.mozilla.com/wpush/v2/a",
            "https://db5p.notify.windows.com/w/?token=a",
        ] {
            assert!(service(endpoint).is_some(), "{endpoint}");
        }
        for endpoint in [
            "http://fcm.googleapis.com/a",
            "https://fcm.googleapis.com:8443/a",
            "https://a@fcm.googleapis.com/a",
            "https://evilpush.apple.com.example/a",
            "https://evilpush.apple.com/a",
            "https://127.0.0.1/a",
            "https://media:8096/a",
        ] {
            assert!(service(endpoint).is_none(), "{endpoint}");
        }
    }
}
