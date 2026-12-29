use std::sync::{Arc, Mutex};

use aes_gcm::{
    Aes128Gcm, KeyInit,
    aead::{Aead, Nonce},
};
use axum::{
    Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use hkdf::Hkdf;
use p256::{
    PublicKey, SecretKey,
    ecdsa::{Signature, VerifyingKey, signature::Verifier},
};
use reqwest::Method;
use serde_json::{Value, json};
use sha2::Sha256;
use strimi_server::util::{decode, encode, now, random_bytes};

use crate::world::{Browser, World, listen};

type Received = Arc<Mutex<Vec<(String, HeaderMap, Vec<u8>)>>>;

/// A push service that keeps what it is sent. Addresses named "gone" are.
async fn push_service() -> (Received, String) {
    let received = Received::default();
    let take = |State(received): State<Received>,
                Path(name): Path<String>,
                headers: HeaderMap,
                body: Bytes| async move {
        let status = match name.as_str() {
            "gone" => StatusCode::GONE,
            "lost" => StatusCode::NOT_FOUND,
            "broken" => StatusCode::INTERNAL_SERVER_ERROR,
            "retry" if !received.lock().unwrap().iter().any(|(n, ..)| n == "retry") => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            _ => StatusCode::CREATED,
        };
        received
            .lock()
            .unwrap()
            .push((name, headers, body.to_vec()));
        status
    };
    let app = Router::new()
        .route("/fcm/send/{name}", post(take))
        .with_state(Arc::clone(&received));
    (received, listen(app).await)
}

/// A browser's side of a subscription.
struct Receiver {
    key: SecretKey,
    auth: [u8; 16],
}

fn point(key: &PublicKey) -> Vec<u8> {
    use p256::elliptic_curve::sec1::ToSec1Point;
    key.to_sec1_point(false).as_bytes().to_vec()
}

fn derive(salt: &[u8], secret: &[u8], info: &[u8], length: usize) -> Vec<u8> {
    let mut out = vec![0; length];
    let key = Hkdf::<Sha256>::new(Some(salt), secret);
    key.expand(info, &mut out).unwrap();
    out
}

impl Receiver {
    fn new() -> Self {
        Self {
            key: SecretKey::from_slice(&[7; 32]).unwrap(),
            auth: random_bytes(),
        }
    }

    fn subscription(&self, name: &str) -> Value {
        json!({
            "endpoint": endpoint(name), "expirationTime": null,
            "keys": { "p256dh": encode(&point(&self.key.public_key())), "auth": encode(&self.auth) },
        })
    }

    /// Opens a sealed alert the way RFC 8291 tells a browser to.
    fn open(&self, body: &[u8]) -> Value {
        let (salt, rest) = body.split_at(16);
        assert_eq!(rest[..5], [0, 0, 16, 0, 65]);
        let (theirs, sealed) = rest[5..].split_at(65);
        let shared = self
            .key
            .diffie_hellman(&PublicKey::from_sec1_bytes(theirs).unwrap());
        let ours = point(&self.key.public_key());
        let info = [b"WebPush: info\0".as_slice(), &ours, theirs].concat();
        let secret = derive(&self.auth, shared.raw_secret_bytes(), &info, 32);
        let key = derive(salt, &secret, b"Content-Encoding: aes128gcm\0", 16);
        let nonce = derive(salt, &secret, b"Content-Encoding: nonce\0", 12);
        let key: [u8; 16] = key.try_into().unwrap();
        let nonce: [u8; 12] = nonce.try_into().unwrap();
        let mut text = Aes128Gcm::new(&key.into())
            .decrypt(&Nonce::<Aes128Gcm>::from(nonce), sealed)
            .unwrap();
        assert_eq!(text.pop(), Some(2));
        serde_json::from_slice(&text).unwrap()
    }
}

fn endpoint(name: &str) -> String {
    format!("https://fcm.googleapis.com/fcm/send/{name}")
}

async fn subscribe(browser: &mut Browser, name: &str) -> Receiver {
    let receiver = Receiver::new();
    let body = receiver.subscription(name);
    let (status, answer) = browser.post("/api/push/subscriptions", body).await;
    assert_eq!(status, 201, "{answer}");
    receiver
}

async fn test(browser: &mut Browser) -> Value {
    let (status, answer) = browser.post("/api/push/test", json!({})).await;
    assert_eq!(status, 200, "{answer}");
    answer
}

#[tokio::test]
async fn an_alert_arrives_sealed_and_signed_and_dead_browsers_are_forgotten() {
    let (received, relay) = push_service().await;
    let world = World::with(|config| config.push_relay = Some(relay.parse().unwrap())).await;
    let mut owner = world.owner().await;
    let (_, can) = owner.get("/api/capabilities").await;
    assert_eq!(can["push"]["available"], true);
    assert_eq!(can["passkeys"]["available"], true);
    assert_eq!(world.browser().get("/api/push/public-key").await.0, 401);
    let (_, answer) = owner.get("/api/push/public-key").await;
    let public_key = answer["publicKey"].as_str().unwrap().to_owned();
    assert_eq!(decode(&public_key).unwrap().len(), 65);
    assert_eq!(
        owner.get("/api/push/public-key").await.1,
        answer,
        "made once"
    );
    assert_eq!(test(&mut owner).await, json!({ "sent": 0, "removed": 0 }));

    let phone = subscribe(&mut owner, "phone").await;
    for name in ["gone", "lost", "broken"] {
        subscribe(&mut owner, name).await;
    }
    assert_eq!(test(&mut owner).await, json!({ "sent": 1, "removed": 2 }));

    let all = received.lock().unwrap().clone();
    let (_, headers, body) = all.iter().find(|(name, ..)| name == "phone").unwrap();
    let message = phone.open(body);
    assert_eq!(
        (&message["title"], &message["url"]),
        (&json!("Alerts are on"), &json!("/app"))
    );
    let text = |name: &str| headers[name].to_str().unwrap();
    assert_eq!(text("content-encoding"), "aes128gcm");
    assert_eq!(text("ttl"), "86400");
    assert_eq!(text("urgency"), "high");

    let authorization = text("authorization").strip_prefix("vapid t=").unwrap();
    let (token, key) = authorization.split_once(", k=").unwrap();
    assert_eq!(key, public_key);
    let (signed, signature) = token.rsplit_once('.').unwrap();
    let key = VerifyingKey::from_sec1_bytes(&decode(key).unwrap()).unwrap();
    let signature = Signature::from_slice(&decode(signature).unwrap()).unwrap();
    key.verify(signed.as_bytes(), &signature).unwrap();
    let (head, claims) = signed.split_once('.').unwrap();
    let read = |part: &str| serde_json::from_slice::<Value>(&decode(part).unwrap()).unwrap();
    assert_eq!(read(head), json!({ "typ": "JWT", "alg": "ES256" }));
    let claims = read(claims);
    assert_eq!(claims["aud"], "https://fcm.googleapis.com");
    assert_eq!(claims["sub"], "https://watch.example");
    let left = claims["exp"].as_i64().unwrap() - now();
    assert!((60..=60 * 60 * 24).contains(&left), "{left}");

    // The two that were dead are not tried again.
    received.lock().unwrap().clear();
    assert_eq!(test(&mut owner).await, json!({ "sent": 1, "removed": 0 }));
    assert_eq!(received.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn alerts_belong_to_one_browser_of_one_person() {
    let (_, relay) = push_service().await;
    let world = World::with(|config| config.push_relay = Some(relay.parse().unwrap())).await;
    let mut owner = world.owner().await;
    let (mut ada, _) = world.join(&mut owner, "Ada").await;
    subscribe(&mut ada, "ada").await;
    let subscriptions = "/api/push/subscriptions";
    let body = || Some(json!({ "endpoint": endpoint("ada") }));

    owner.send(Method::DELETE, subscriptions, body()).await;
    assert_eq!(test(&mut ada).await["sent"], 1);
    ada.send(Method::DELETE, subscriptions, body()).await;
    assert_eq!(test(&mut ada).await["sent"], 0);

    // Signing a browser out ends its alerts.
    subscribe(&mut ada, "ada").await;
    assert_eq!(ada.delete("/api/session").await.0, 204);
    assert_eq!(
        world.one::<i64>("SELECT COUNT(*) FROM push_subscriptions"),
        0
    );

    for bad in [
        "https://127.0.0.1/a",
        "http://fcm.googleapis.com/a",
        "https://evil.example/a",
    ] {
        let mut subscription = Receiver::new().subscription("x");
        subscription["endpoint"] = json!(bad);
        let (status, _) = owner.post(subscriptions, subscription).await;
        assert_eq!(status, 400, "{bad}");
    }
    let mut subscription = Receiver::new().subscription("x");
    subscription["keys"]["p256dh"] = json!(encode(&[4; 65]));
    assert_eq!(owner.post(subscriptions, subscription).await.0, 400);
}

#[tokio::test]
async fn everybody_picks_what_they_hear_about() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let path = "/api/me/alerts";
    assert_eq!(owner.get(path).await.1, json!({ "mode": "mine" }));
    for mode in ["all", "off"] {
        assert_eq!(owner.patch(path, json!({ "mode": mode })).await.0, 200);
        assert_eq!(owner.me().await["alertMode"], mode);
    }
    assert_eq!(owner.patch(path, json!({ "mode": "loud" })).await.0, 422);
    assert_eq!(world.browser().get(path).await.0, 401);
}

#[tokio::test]
async fn an_arrival_retries_only_the_browser_that_failed() {
    use strimi_server::requests::tell_arrivals;
    let (received, relay) = push_service().await;
    let world = World::with(|config| config.push_relay = Some(relay.parse().unwrap())).await;
    let mut owner = world.owner().await;
    for name in ["phone", "retry"] {
        subscribe(&mut owner, name).await;
    }
    world
        .db()
        .execute_batch(
            "
        UPDATE users SET alert_mode='all';
        INSERT INTO wishes (user_id,media_type,tmdb_id,created_at,done_at)
        SELECT id,'movie',1,1,2 FROM users;
        INSERT INTO arrival_alerts (user_id,media_type,tmdb_id,title,endpoint,next_attempt_at)
        SELECT user_id,'movie',1,'Film',endpoint,0 FROM push_subscriptions;
    ",
        )
        .unwrap();
    tell_arrivals(&world.app).await.unwrap();
    let remaining = || {
        world
            .db()
            .query_row("SELECT COUNT(*) FROM arrival_alerts", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
    };
    assert_eq!(remaining(), 1);
    world
        .db()
        .execute("UPDATE arrival_alerts SET next_attempt_at=0", [])
        .unwrap();
    tell_arrivals(&world.app).await.unwrap();
    assert_eq!(remaining(), 0);
    let sent = received.lock().unwrap();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent.iter().filter(|(name, ..)| name == "phone").count(), 1);
}
