use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use strimi_server::accounts;

use crate::{
    authenticator::{Authenticator, ORIGIN, PRESENT, SITE},
    world::{Browser, World, code},
};

#[tokio::test]
async fn an_invite_lets_one_person_in_and_their_passkey_does_from_then_on() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let (status, invite) = owner
        .post("/api/manage/invites", json!({ "label": "Ada from work" }))
        .await;
    assert_eq!(status, 201);
    let token = invite["token"].as_str().unwrap();
    assert_eq!(invite["url"], format!("{ORIGIN}/invite/{token}"));

    let mut ada = world.browser();
    let (status, seen) = ada.get(&format!("/api/invites/{token}")).await;
    assert_eq!((status, &seen["label"]), (200, &json!("Ada from work")));
    let (_, start) = ada
        .post(
            "/api/passkeys/register/options",
            json!({ "token": token, "name": " Ada " }),
        )
        .await;
    let options = &start["options"];
    assert_eq!(options["rp"]["id"], SITE);
    assert_eq!(options["user"]["name"], "Ada");
    let wanted = &options["authenticatorSelection"];
    assert_eq!(wanted["residentKey"], "required");
    assert_eq!(wanted["userVerification"], "required");

    let mut key = Authenticator::new();
    let answer = key.create(options);
    let body = json!({ "ceremony": start["ceremony"], "response": answer, "label": "Ada's phone" });
    let (status, joined) = ada
        .post("/api/passkeys/register/verify", body.clone())
        .await;
    assert_eq!(status, 200, "{joined}");
    let me = json!({ "id": options["user"]["id"], "name": "Ada", "role": "friend",
        "isOwner": false, "isAdmin": false, "deviceLimit": 5, "alertMode": "mine",
        "timezone": "UTC" });
    assert_eq!(joined, json!({ "ok": true, "user": me }));
    assert_eq!(ada.me().await, me);
    assert_eq!(world.media.accounts.lock().unwrap().len(), 1);
    assert_eq!(
        world.one::<i64>("SELECT COUNT(*) FROM upstream_removals"),
        0
    );
    let kept: Vec<u8> = world.one("SELECT public_key_cose FROM passkeys");
    assert_eq!(kept, key.cose_key());

    // Neither the answer nor the invite works a second time.
    let mut other = world.browser();
    let (status, _) = other.post("/api/passkeys/register/verify", body).await;
    assert_eq!(status, 401);
    let (status, _) = other.get(&format!("/api/invites/{token}")).await;
    assert_eq!(status, 410);
    let (status, _) = other
        .register(&invite, "Eve", &mut Authenticator::new())
        .await;
    assert_eq!(status, 410);

    let mut laptop = world.browser();
    let (status, answer) = laptop.login(&mut key).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["user"]["name"], "Ada");
    let events = "SELECT group_concat(event) FROM (SELECT event FROM access_events
        WHERE user_name = 'Ada' ORDER BY id)";
    assert_eq!(world.one::<String>(events), "register,sign_in");
    let ip = "SELECT ip FROM access_events ORDER BY id DESC LIMIT 1";
    assert_eq!(world.one::<String>(ip), "127.0.0.1");
}

#[tokio::test]
async fn invites_end_when_they_are_cancelled_or_run_out() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let (_, invite) = owner
        .post("/api/manage/invites", json!({ "days": 7 }))
        .await;
    let path = format!("/api/invites/{}", invite["token"].as_str().unwrap());
    let cancel = format!(
        "/api/manage/invites/{}/cancel",
        invite["hash"].as_str().unwrap()
    );

    // Somebody is halfway through signing up when it is cancelled.
    let mut eve = world.browser();
    let body = json!({ "token": invite["token"], "name": "Eve" });
    let (_, start) = eve.post("/api/passkeys/register/options", body).await;
    assert_eq!(owner.post(&cancel, json!({})).await.0, 200);
    assert_eq!(eve.get(&path).await.0, 410);
    let answer = Authenticator::new().create(&start["options"]);
    let body = json!({ "ceremony": start["ceremony"], "response": answer });
    assert_eq!(eve.post("/api/passkeys/register/verify", body).await.0, 410);
    assert!(world.media.accounts.lock().unwrap().is_empty());
    assert_eq!(owner.post(&cancel, json!({})).await.0, 404);

    let (_, invite) = owner.post("/api/manage/invites", json!({})).await;
    world
        .db()
        .execute("UPDATE invites SET expires_at = 1", [])
        .unwrap();
    let path = format!("/api/invites/{}", invite["token"].as_str().unwrap());
    assert_eq!(eve.get(&path).await.0, 410);
    assert_eq!(eve.get("/api/invites/never-made").await.0, 410);
    let days = json!({ "days": 31 });
    assert_eq!(owner.post("/api/manage/invites", days).await.0, 400);
}

#[tokio::test]
async fn a_sign_up_that_fails_leaves_no_account_behind() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let (_, invite) = owner.post("/api/manage/invites", json!({})).await;

    // An account that came out with too much power is thrown away.
    world
        .media
        .makes_administrators
        .store(true, Ordering::Relaxed);
    let mut key = Authenticator::new();
    let (status, _) = world.browser().register(&invite, "Ada", &mut key).await;
    assert_eq!(status, 502);
    assert!(world.media.accounts.lock().unwrap().is_empty());
    world
        .media
        .makes_administrators
        .store(false, Ordering::Relaxed);

    // The last step fails, and so does the first try at cleaning up.
    let trip = "CREATE TRIGGER trip BEFORE INSERT ON passkeys BEGIN SELECT RAISE(ABORT, 'no'); END";
    world.db().execute_batch(trip).unwrap();
    world.media.failing_deletes.store(1, Ordering::Relaxed);
    let (status, _) = world.browser().register(&invite, "Ada", &mut key).await;
    assert_eq!(status, 500);
    assert_eq!(world.one::<i64>("SELECT COUNT(*) FROM users"), 1);
    assert_eq!(world.media.accounts.lock().unwrap().len(), 1);
    let left: String = world.one("SELECT upstream_user_id FROM upstream_removals");
    assert!(accounts::remove(&world.app, left).await);
    assert!(world.media.accounts.lock().unwrap().is_empty());

    // The invite was let go again, so the same person can go on.
    world.db().execute_batch("DROP TRIGGER trip").unwrap();
    let (status, answer) = world.browser().register(&invite, "Ada", &mut key).await;
    assert_eq!(status, 200, "{answer}");
}

#[tokio::test]
async fn a_sign_in_has_to_be_right_in_every_part() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let (_, mut key) = world.join(&mut owner, "Ada").await;

    type Change = fn(&mut Authenticator);
    let changes: [(&str, Change); 5] = [
        ("another site", |key| key.site = "evil.example".into()),
        ("another origin", |key| {
            key.origin = "https://evil.example".into()
        }),
        ("no fingerprint", |key| key.flags = PRESENT),
        ("another person", |key| {
            key.user_handle = Some("c29tZWJvZHk".into())
        }),
        ("an unknown key", |key| key.id = "AAAA".into()),
    ];
    for (what, change) in changes {
        let (site, origin, flags) = (key.site.clone(), key.origin.clone(), key.flags);
        let (handle, id) = (key.user_handle.clone(), key.id.clone());
        change(&mut key);
        let mut browser = world.browser();
        let (status, answer) = browser.login(&mut key).await;
        assert_eq!(
            (status, code(&answer)),
            (401, "passkey_not_accepted"),
            "{what}"
        );
        assert!(browser.cookie.is_none());
        (key.site, key.origin, key.flags) = (site, origin, flags);
        (key.user_handle, key.id) = (handle, id);
    }

    // A signature by somebody else's key, under Ada's name.
    let mut forged = Authenticator::new();
    forged.id = key.id.clone();
    assert_eq!(world.browser().login(&mut forged).await.0, 401);

    // One answer signs in once.
    let mut browser = world.browser();
    let (_, start) = browser.post("/api/passkeys/login/options", json!({})).await;
    let body = json!({ "ceremony": start["ceremony"], "response": key.get(&start["options"]) });
    assert_eq!(
        browser
            .post("/api/passkeys/login/verify", body.clone())
            .await
            .0,
        200
    );
    assert_eq!(
        browser.post("/api/passkeys/login/verify", body).await.0,
        401
    );

    // An answer to one challenge does not fit another.
    let (_, first) = browser.post("/api/passkeys/login/options", json!({})).await;
    let (_, second) = browser.post("/api/passkeys/login/options", json!({})).await;
    let body = json!({ "ceremony": second["ceremony"], "response": key.get(&first["options"]) });
    assert_eq!(
        browser.post("/api/passkeys/login/verify", body).await.0,
        401
    );

    // Two copies of a key that counts show up as a count that went back.
    key.count = 10;
    assert_eq!(world.browser().login(&mut key).await.0, 200);
    key.count = 5;
    assert_eq!(world.browser().login(&mut key).await.0, 401);
    key.count = 11;
    assert_eq!(world.browser().login(&mut key).await.0, 200);

    // Somebody whose place ended, however that came about.
    world
        .db()
        .execute("UPDATE users SET revoked_at = 1 WHERE name = 'Ada'", [])
        .unwrap();
    assert_eq!(world.browser().login(&mut key).await.0, 401);
    assert_eq!(browser.me().await, Value::Null);
}

#[tokio::test]
async fn without_a_public_address_the_one_in_the_browser_counts() {
    let world = World::with(|config| config.public_url = None).await;
    let mut owner = world.owner().await;
    let (_, invite) = owner.post("/api/manage/invites", json!({})).await;
    let mut key = Authenticator::new();
    key.site = "127.0.0.1".into();
    key.origin = world.origin.clone();
    let (status, answer) = world.browser().register(&invite, "Ada", &mut key).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(world.browser().login(&mut key).await.0, 200);
}

async fn passkeys(browser: &mut Browser) -> Vec<Value> {
    let (_, list) = browser.get("/api/devices/passkeys").await;
    list["passkeys"].as_array().unwrap().clone()
}

#[tokio::test]
async fn one_person_can_have_many_passkeys_but_never_none() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let (mut ada, mut first) = world.join(&mut owner, "Ada").await;
    let (mut bob, _) = world.join(&mut owner, "Bob").await;

    let only = passkeys(&mut ada).await.remove(0);
    let remove =
        |passkey: &Value| format!("/api/devices/passkeys/{}", passkey["id"].as_str().unwrap());
    let (status, answer) = ada.delete(&remove(&only)).await;
    assert_eq!((status, code(&answer)), (400, "last_passkey"));
    assert_eq!(bob.delete(&remove(&only)).await.0, 404);

    let options = "/api/devices/passkeys/options";
    let verify = "/api/devices/passkeys/verify";
    let (_, start) = ada.post(options, json!({})).await;
    assert_eq!(start["options"]["excludeCredentials"][0]["id"], first.id);
    let mut second = Authenticator::new();
    let answer = second.create(&start["options"]);
    let body =
        json!({ "ceremony": start["ceremony"], "response": answer, "label": "Security key" });

    // Bob got hold of what Ada was sent. It is of no use to him.
    assert_eq!(bob.post(verify, body.clone()).await.0, 401);
    let (_, start) = ada.post(options, json!({})).await;
    let answer = second.create(&start["options"]);
    let body =
        json!({ "ceremony": start["ceremony"], "response": answer, "label": "Security key" });
    assert_eq!(ada.post(verify, body).await.0, 200);
    let labels: Vec<_> = passkeys(&mut ada)
        .await
        .iter()
        .map(|key| key["label"].clone())
        .collect();
    assert_eq!(labels.len(), 2);
    assert!(labels.contains(&json!("Security key")));

    // The same key twice would leave one of them without an owner.
    let (_, start) = ada.post(options, json!({})).await;
    let answer = second.create(&start["options"]);
    let body = json!({ "ceremony": start["ceremony"], "response": answer });
    assert_eq!(ada.post(verify, body).await.0, 409);

    assert_eq!(world.browser().login(&mut second).await.0, 200);
    assert_eq!(ada.delete(&remove(&only)).await.0, 200);
    assert_eq!(world.browser().login(&mut first).await.0, 401);
    let last = passkeys(&mut ada).await.remove(0);
    assert!(last["lastUsedAt"].is_i64());
    assert_eq!(ada.delete(&remove(&last)).await.0, 400);
}

#[tokio::test]
async fn a_code_brings_a_second_device_in_once() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let (mut ada, _) = world.join(&mut owner, "Ada").await;
    let (options, verify) = (
        "/api/passkeys/add-device/options",
        "/api/passkeys/add-device/verify",
    );

    let (status, old) = ada.post("/api/devices/add-link", json!({})).await;
    assert_eq!(status, 201);
    let (_, link) = ada.post("/api/devices/add-link", json!({})).await;
    let link_code = link["code"].as_str().unwrap();
    assert_eq!(link["url"], format!("{ORIGIN}/app/add-device#{link_code}"));
    let mut laptop = world.browser();
    let (status, _) = laptop.post(options, json!({ "code": old["code"] })).await;
    assert_eq!(status, 410, "a newer code replaces the older one");

    let typed = json!({ "code": link_code.to_lowercase().replace('-', " ") });
    let (status, start) = laptop.post(options, typed.clone()).await;
    assert_eq!(status, 200);
    let (_, spare) = laptop.post(options, typed.clone()).await;
    let mut key = Authenticator::new();
    let answer = key.create(&start["options"]);
    let body = json!({ "ceremony": start["ceremony"], "response": answer });

    // Without the code's own ceremony it cannot come in by the other door.
    let answer = Authenticator::new().create(&spare["options"]);
    let other = json!({ "ceremony": spare["ceremony"], "response": answer });
    let (status, joined) = laptop.post(verify, body).await;
    assert_eq!(status, 200, "{joined}");
    assert_eq!(joined["user"]["id"], json!(ada.id().await));
    assert_eq!(world.browser().login(&mut key).await.0, 200);
    let (status, _) = world.browser().post(verify, other).await;
    assert_eq!(status, 410, "the code was used up");
    assert_eq!(laptop.post(options, typed).await.0, 410);
}

#[tokio::test]
async fn the_sixth_device_has_to_replace_another() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let (mut ada, mut key) = world.join(&mut owner, "Ada").await;
    let account = world.media.accounts.lock().unwrap()[0].clone();
    let account: &'static str = Box::leak(account.into_boxed_str());
    *world.media.devices.lock().unwrap() = vec![
        ["tv-1", account, "Jellyfin for WebOS", "Living room"],
        ["shared", account, "Infuse-Direct", "Den"],
        [
            "shared",
            "ffffffffffffffffffffffffffffffff",
            "Infuse-Direct",
            "Den",
        ],
        ["strimi-old", account, "Strimi", "Strimi Web"],
        ["elsewhere", "ffffffffffffffffffffffffffffffff", "App", "TV"],
    ];
    let mut second = world.browser();
    assert_eq!(second.login(&mut key).await.0, 200);
    // Signing in again on the same browser takes no more room.
    assert_eq!(second.login(&mut key).await.0, 200);
    let mut third = world.browser();
    assert_eq!(third.login(&mut key).await.0, 200);

    let (_, list) = ada.get("/api/devices").await;
    assert_eq!(list["limit"], 5);
    let devices = list["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 5, "{list}");
    let named = |name: &str| {
        devices
            .iter()
            .find(|device| device["name"] == name)
            .unwrap()
    };
    let tv = named("LG TV · Living room");
    let shared = named("Infuse · Den");
    assert_eq!((&tv["kind"], &tv["shared"]), (&json!("tv"), &json!(false)));
    assert_eq!(shared["shared"], true);
    assert!(!list.to_string().to_lowercase().contains("jellyfin"));

    let mut sixth = world.browser();
    let (status, full) = sixth.login(&mut key).await;
    assert_eq!(
        (status, &full["code"]),
        (409, &json!("device_limit_reached"))
    );
    assert_eq!(full["limit"], 5);
    assert_eq!(full["devices"].as_array().unwrap().len(), 5);
    assert!(sixth.cookie.is_none());

    // The wrong pick leaves the offer open.
    let replace = "/api/passkeys/login/replace";
    let pick = |id: &Value| json!({ "pending": full["pending"], "removeDeviceId": id });
    assert_eq!(sixth.post(replace, pick(&json!("nothing"))).await.0, 404);
    assert_eq!(sixth.post(replace, pick(&shared["id"])).await.0, 409);
    let old = second.session().await;
    let lease = world.watching(&old);
    assert!(world.is_playing(&lease));
    let (status, answer) = sixth.post(replace, pick(&json!(old))).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(second.me().await, Value::Null);
    assert!(!world.is_playing(&lease));
    assert_eq!(sixth.me().await["name"], "Ada");
    assert_eq!(world.browser().post(replace, pick(&tv["id"])).await.0, 401);

    // A TV can make room too.
    let mut seventh = world.browser();
    let (_, full) = seventh.login(&mut key).await;
    let body = json!({ "pending": full["pending"], "removeDeviceId": tv["id"] });
    assert_eq!(seventh.post(replace, body).await.0, 200);
    let left = world.media.devices.lock().unwrap().clone();
    assert!(left.iter().all(|device| device[0] != "tv-1"));

    // The owner has no limit.
    for _ in 0..7 {
        world.owner().await;
    }
    assert_eq!(owner.me().await["deviceLimit"], Value::Null);
}

#[tokio::test]
async fn people_remove_their_own_devices_and_nobody_elses() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let (mut ada, mut key) = world.join(&mut owner, "Ada").await;
    let (mut bob, _) = world.join(&mut owner, "Bob").await;
    let mut phone = world.browser();
    assert_eq!(phone.login(&mut key).await.0, 200);
    let session = phone.session().await;
    let lease = world.watching(&session);
    let path = format!("/api/devices/web/{session}");

    assert_eq!(bob.delete(&path).await.0, 404);
    assert!(world.is_playing(&lease));
    assert_eq!(ada.delete(&path).await.1["signedOut"], false);
    assert!(!world.is_playing(&lease));
    assert_eq!(phone.me().await, Value::Null);
    assert_eq!(ada.delete(&path).await.0, 404);

    let own = format!("/api/devices/web/{}", ada.session().await);
    assert_eq!(ada.delete(&own).await.1["signedOut"], true);
    assert!(ada.cookie.is_none());
    assert_eq!(ada.get("/api/devices").await.0, 401);
}

#[tokio::test]
async fn a_code_counts_devices_as_a_passkey_does() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    // Signing in again on the same browser takes the place of what was there.
    let before = owner.session().await;
    let lease = world.watching(&before);
    assert_eq!(world.code_for("Timi", None, &mut owner).await.0, 204);
    assert_ne!(owner.session().await, before);
    assert!(!world.is_playing(&lease));
    let open = "SELECT COUNT(*) FROM sessions WHERE revoked_at IS NULL";
    assert_eq!(world.one::<i64>(open), 1);

    let mut first = world.browser();
    assert_eq!(world.code_for("Ada", None, &mut first).await.0, 204);
    for _ in 0..4 {
        let mut more = world.browser();
        assert_eq!(world.code_for("Ada", None, &mut more).await.0, 204);
    }
    assert_eq!(world.code_for("Ada", None, &mut first).await.0, 204);
    let (_, list) = first.get("/api/devices").await;
    assert_eq!(list["devices"].as_array().unwrap().len(), 5);

    let mut sixth = world.browser();
    let (status, full) = world.code_for("Ada", None, &mut sixth).await;
    assert_eq!(
        (status, code(&full), &full["limit"]),
        (409, "device_limit_reached", &json!(5))
    );
    assert!(sixth.cookie.is_none());
    assert_eq!(full["devices"].as_array().unwrap().len(), 5);
    let body = json!({ "pending": full["pending"], "removeDeviceId": first.session().await });
    let (status, answer) = sixth.post("/api/passkeys/login/replace", body).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(sixth.me().await["name"], "Ada");
    assert_eq!(first.me().await, Value::Null);

    // The owner has no limit.
    for _ in 0..7 {
        world.owner().await;
    }
}

#[tokio::test]
async fn a_code_is_not_used_up_when_the_devices_cannot_be_counted() {
    let world = World::start().await;
    world.owner().await;
    let code = world.app.db.write(|db| {
        strimi_server::auth::create_sign_in_code(
            db,
            "Ada",
            Some("0000000000000000000000000000ada0"),
        )
    });
    let body = json!({ "code": code.await.unwrap() });
    world.media.silent.store(true, Ordering::Relaxed);
    let mut ada = world.browser();
    assert!(ada.post("/api/session", body.clone()).await.0 >= 500);
    world.media.silent.store(false, Ordering::Relaxed);
    assert_eq!(ada.post("/api/session", body.clone()).await.0, 204);
    assert_eq!(world.browser().post("/api/session", body).await.0, 401);
}
