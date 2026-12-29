use std::sync::atomic::Ordering;

use reqwest::Method;
use serde_json::{Value, json};

use crate::{
    authenticator::Authenticator,
    world::{ADMIN_SECRET, Browser, World, code},
};

async fn friend(browser: &mut Browser, id: &str) -> Value {
    let (status, list) = browser.get("/api/manage/friends").await;
    assert_eq!(status, 200);
    let friends = list["friends"].as_array().unwrap();
    let found = friends.iter().find(|friend| friend["id"] == id);
    found.cloned().unwrap_or(Value::Null)
}

async fn admin(world: &World, owner: &mut Browser, name: &str) -> (Browser, String) {
    let (mut browser, _) = world.join(owner, name).await;
    let id = browser.id().await;
    let path = format!("/api/manage/friends/{id}");
    assert_eq!(owner.patch(&path, json!({ "isAdmin": true })).await.0, 200);
    (browser, id)
}

#[tokio::test]
async fn an_admin_looks_after_the_friends_they_invited_and_nobody_else() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let owner_id = owner.id().await;
    let (mut bob, _) = world.join(&mut owner, "Bob").await;
    let bob_id = bob.id().await;
    let (mut aleph, aleph_id) = admin(&world, &mut owner, "Aleph").await;
    let (_, tade_id) = admin(&world, &mut owner, "tade").await;
    assert_eq!(aleph.me().await["isAdmin"], true);

    // Friends see none of this.
    for path in ["friends", "invites", "activity", "health"] {
        let path = format!("/api/manage/{path}");
        assert_eq!(bob.get(&path).await.0, 403, "{path}");
        assert_eq!(world.browser().get(&path).await.0, 401, "{path}");
        assert_eq!(aleph.get(&path).await.0, 200, "{path}");
    }

    let invites = "/api/manage/invites";
    for body in [json!({ "unlimited": true }), json!({ "isOwner": true })] {
        assert_eq!(aleph.post(invites, body).await.0, 403);
    }
    let (_, own) = aleph.post(invites, json!({ "label": "Sam" })).await;
    let (_, owners) = owner
        .post(invites, json!({ "label": "Secret", "unlimited": true }))
        .await;
    let (_, seen) = aleph.get(invites).await;
    assert_eq!(seen["invites"].as_array().unwrap().len(), 1);
    assert_eq!(seen["invites"][0]["label"], "Sam");
    let (_, seen) = owner.get(invites).await;
    assert_eq!(seen["invites"].as_array().unwrap().len(), 2);
    assert!(seen.to_string().contains("\"createdByName\":\"Aleph\""));
    let cancel = |invite: &Value| format!("{invites}/{}/cancel", invite["hash"].as_str().unwrap());
    assert_eq!(aleph.post(&cancel(&owners), json!({})).await.0, 403);
    assert_eq!(aleph.post(&cancel(&own), json!({})).await.0, 200);

    // Somebody of their own.
    let (mut sam, mut sam_key) = world.join(&mut aleph, "Sam").await;
    let sam_id = sam.id().await;
    let theirs = format!("/api/manage/friends/{sam_id}");
    let row = friend(&mut aleph, &sam_id).await;
    assert_eq!(
        (&row["invitedByName"], &row["canManage"]),
        (&json!("Aleph"), &json!(true))
    );
    assert_eq!(
        aleph.patch(&theirs, json!({ "name": "Sammy" })).await.0,
        200
    );
    assert_eq!(
        aleph.patch(&theirs, json!({ "deviceLimit": 3 })).await.0,
        200
    );
    assert_eq!(sam.me().await["name"], "Sammy");
    for body in [json!({ "deviceLimit": null }), json!({ "isAdmin": true })] {
        assert_eq!(aleph.patch(&theirs, body).await.0, 403);
    }
    // What the owner lifted, an admin cannot put back.
    assert_eq!(
        owner.patch(&theirs, json!({ "deviceLimit": null })).await.0,
        200
    );
    assert_eq!(
        aleph.patch(&theirs, json!({ "deviceLimit": 2 })).await.0,
        403
    );
    assert_eq!(
        owner.patch(&theirs, json!({ "deviceLimit": 2 })).await.0,
        200
    );
    assert_eq!(
        owner.patch(&theirs, json!({ "deviceLimit": 6 })).await.0,
        400
    );
    assert_eq!(
        owner.patch(&theirs, json!({ "role": "owner" })).await.0,
        422
    );

    let mut phone = world.browser();
    assert_eq!(phone.login(&mut sam_key).await.0, 200);
    let (status, answer) = aleph.patch(&theirs, json!({ "deviceLimit": 1 })).await;
    assert_eq!((status, code(&answer)), (409, "too_many_devices"));
    let (_, devices) = aleph.get(&format!("{theirs}/devices")).await;
    assert_eq!(devices["devices"].as_array().unwrap().len(), 2);
    let device = format!("{theirs}/devices/web/{}", phone.session().await);
    assert_eq!(aleph.delete(&device).await.0, 200);
    assert_eq!(phone.me().await, Value::Null);

    // Everybody else is out of reach, themselves included.
    for id in [
        &owner_id,
        &bob_id,
        &aleph_id,
        &tade_id,
        &"nobody".to_owned(),
    ] {
        let path = format!("/api/manage/friends/{id}");
        assert_eq!(aleph.patch(&path, json!({ "name": "Mine" })).await.0, 403);
        assert_eq!(aleph.get(&format!("{path}/devices")).await.0, 403);
        assert_eq!(aleph.delete(&format!("{path}/devices/web/x")).await.0, 403);
        assert_eq!(
            aleph.post(&format!("{path}/revoke"), json!({})).await.0,
            403
        );
    }
    assert_eq!(friend(&mut aleph, &bob_id).await["canManage"], false);
    assert_eq!(owner.get("/api/manage/friends/nobody/devices").await.0, 404);

    // The owner sees who came in from where.
    let (_, all) = owner.get("/api/manage/activity").await;
    let (_, bobs) = owner
        .get(&format!("/api/manage/activity?userId={bob_id}"))
        .await;
    let bobs = bobs["events"].as_array().unwrap();
    assert_eq!(bobs.len(), 1);
    assert_eq!(
        (&bobs[0]["event"], &bobs[0]["ip"]),
        (&json!("register"), &json!("127.0.0.1"))
    );
    let before = all["events"][0]["id"].as_i64().unwrap();
    let (_, older) = owner
        .get(&format!("/api/manage/activity?before={before}"))
        .await;
    assert_eq!(older["events"][0], all["events"][1]);

    let (status, answer) = aleph.post(&format!("{theirs}/revoke"), json!({})).await;
    assert_eq!((status, &answer["mediaAccount"]), (200, &json!("removed")));
    assert_eq!(sam.me().await, Value::Null);
}

/// Whose sign-ins somebody is shown.
async fn seen_by(browser: &mut Browser, query: &str) -> Vec<String> {
    let (status, answer) = browser.get(&format!("/api/manage/activity{query}")).await;
    assert_eq!(status, 200);
    let events = answer["events"].as_array().unwrap();
    let mut ids: Vec<String> = events
        .iter()
        .map(|event| event["userId"].as_str().unwrap().to_owned())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

#[tokio::test]
async fn an_admin_sees_the_sign_ins_of_their_own_friends_only() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let owner_id = owner.id().await;
    let (mut bob, _) = world.join(&mut owner, "Bob").await;
    let bob_id = bob.id().await;
    let (mut aleph, aleph_id) = admin(&world, &mut owner, "Aleph").await;
    // The owner's own way in is not always noted, and has to be for this.
    let came_in = "INSERT INTO access_events (user_id, user_name, at, event, ip, city)
         VALUES (?1, 'Timi', 1, 'sign_in', '203.0.113.9', 'Lagos')";
    world.db().execute(came_in, [&owner_id]).unwrap();

    // Nobody invited yet, so there is only themselves.
    assert_eq!(seen_by(&mut aleph, "").await, [aleph_id.as_str()]);
    for id in [&owner_id, &bob_id] {
        let nobody: [String; 0] = [];
        let query = format!("?userId={id}");
        assert_eq!(seen_by(&mut aleph, &query).await, nobody);
    }

    let (mut sam, _) = world.join(&mut aleph, "Sam").await;
    let sam_id = sam.id().await;
    let mut theirs = [aleph_id.clone(), sam_id.clone()];
    theirs.sort();
    assert_eq!(seen_by(&mut aleph, "").await, theirs);
    assert_eq!(
        seen_by(&mut aleph, &format!("?userId={sam_id}")).await,
        [sam_id.as_str()]
    );
    let (_, answer) = aleph.get("/api/manage/activity").await;
    assert!(!answer.to_string().contains("203.0.113.9"));

    let mut all = [owner_id, bob_id, aleph_id.clone(), sam_id.clone()];
    all.sort();
    assert_eq!(seen_by(&mut owner, "").await, all);
    // Once a friend runs things too, only the owner looks after them.
    let path = format!("/api/manage/friends/{sam_id}");
    assert_eq!(owner.patch(&path, json!({ "isAdmin": true })).await.0, 200);
    assert_eq!(seen_by(&mut aleph, "").await, [aleph_id]);
}

#[tokio::test]
async fn losing_the_admin_role_takes_open_invites_along() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let (mut aleph, aleph_id) = admin(&world, &mut owner, "Aleph").await;
    let (mut sam, _) = world.join(&mut aleph, "Sam").await;
    let sam_id = sam.id().await;
    let path = format!("/api/manage/friends/{aleph_id}");

    let (_, invite) = aleph.post("/api/manage/invites", json!({})).await;
    let invite = format!("/api/invites/{}", invite["token"].as_str().unwrap());
    assert_eq!(owner.patch(&path, json!({ "isAdmin": false })).await.0, 200);
    assert_eq!(sam.get(&invite).await.0, 410);
    assert_eq!(aleph.get("/api/manage/friends").await.0, 403);

    owner.patch(&path, json!({ "isAdmin": true })).await;
    let (_, invite) = aleph.post("/api/manage/invites", json!({})).await;
    let invite = format!("/api/invites/{}", invite["token"].as_str().unwrap());
    assert_eq!(
        owner.post(&format!("{path}/revoke"), json!({})).await.0,
        200
    );
    assert_eq!(sam.get(&invite).await.0, 410);
    // The friends they brought stay, and are the owner's.
    assert_eq!(sam.me().await["name"], "Sam");
    assert_eq!(friend(&mut owner, &sam_id).await["invitedBy"], Value::Null);
}

#[tokio::test]
async fn revoking_somebody_ends_everything_at_once() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let (mut ada, mut key) = world.join(&mut owner, "Ada").await;
    let ada_id = ada.id().await;
    let lease = world.watching(&ada.session().await);
    let (_, link) = ada.post("/api/devices/add-link", json!({})).await;
    let epoch = format!("SELECT revocation_epoch FROM users WHERE id = '{ada_id}'");
    assert_eq!(world.one::<i64>(&epoch), 0);

    // The media server is away, so the account has to wait its turn.
    world.media.failing_deletes.store(1, Ordering::Relaxed);
    let path = format!("/api/manage/friends/{ada_id}/revoke");
    let (status, answer) = owner.post(&path, json!({})).await;
    assert_eq!((status, &answer["mediaAccount"]), (200, &json!("pending")));
    assert_eq!(world.one::<i64>(&epoch), 1);
    assert!(!world.is_playing(&lease));
    assert_eq!(ada.me().await, Value::Null);
    assert_eq!(world.browser().login(&mut key).await.0, 401);
    let code = json!({ "code": link["code"] });
    let options = "/api/passkeys/add-device/options";
    assert_eq!(world.browser().post(options, code).await.0, 410);
    assert_eq!(
        world.one::<i64>("SELECT COUNT(*) FROM upstream_removals"),
        1
    );
    assert_eq!(owner.post(&path, json!({})).await.0, 404);
    // Until the account is gone, another program cannot bring them back with it.
    let account: String = world.one("SELECT upstream_user_id FROM upstream_removals");
    let handoff = json!({ "name": "Ada", "upstreamUserId": account });
    let secret = [("x-strimi-gate-secret", "gate-secret")];
    let hand_over = "/api/internal/viewer-handoff";
    let mut program = world.browser();
    let answer = program
        .raw(Method::POST, hand_over, &secret, Some(handoff))
        .await;
    assert_eq!(answer.status(), 403);

    let own = format!("/api/manage/friends/{}/revoke", owner.id().await);
    assert_eq!(owner.post(&own, json!({})).await.0, 403);
}

#[tokio::test]
async fn an_account_strimi_did_not_make_is_left_alone() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let account = "4c9505fcd3a342b4b9eb64e957985eb8";
    world.media.accounts.lock().unwrap().push(account.into());
    let mut program = world.browser();
    let handoff = json!({ "name": "Grace", "upstreamUserId": account });
    let secret = [("x-strimi-gate-secret", "gate-secret")];
    let hand_over = "/api/internal/viewer-handoff";
    let answer = program
        .raw(Method::POST, hand_over, &secret, Some(handoff.clone()))
        .await;
    assert_eq!(answer.status(), 201);
    let id: String = world.one("SELECT id FROM users WHERE name = 'Grace'");
    let path = format!("/api/manage/friends/{id}/revoke");
    assert_eq!(owner.post(&path, json!({})).await.1["mediaAccount"], "kept");
    assert_eq!(*world.media.accounts.lock().unwrap(), [account]);
    // And the other program cannot bring them back either.
    let answer = program
        .raw(Method::POST, hand_over, &secret, Some(handoff))
        .await;
    assert_eq!(answer.status(), 403);
}

#[tokio::test]
async fn the_admin_door_opens_for_its_secret_and_for_the_owner() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let (mut aleph, _) = admin(&world, &mut owner, "Aleph").await;
    let door = "/api/admin/friends";
    assert_eq!(owner.get(door).await.0, 200);
    assert_eq!(aleph.get(door).await.0, 403);
    let mut page = world.browser();
    assert_eq!(page.get(door).await.0, 401);
    let right = [("x-strimi-admin-secret", ADMIN_SECRET)];
    let wrong = [("x-strimi-admin-secret", "guess")];
    assert_eq!(
        page.raw(Method::GET, door, &right, None).await.status(),
        200
    );
    assert_eq!(
        page.raw(Method::GET, door, &wrong, None).await.status(),
        403
    );
    assert_eq!(
        owner.raw(Method::GET, door, &wrong, None).await.status(),
        403
    );
    // The secret is for this door only.
    let manage = "/api/manage/friends";
    assert_eq!(
        page.raw(Method::GET, manage, &right, None).await.status(),
        401
    );

    let body = json!({ "label": "Second owner", "isOwner": true });
    let invite = page
        .raw(Method::POST, "/api/admin/invites", &right, Some(body))
        .await;
    let invite: Value = invite.json().await.unwrap();
    let mut second = world.browser();
    let (_, joined) = second
        .register(&invite, "Second", &mut Authenticator::new())
        .await;
    assert_eq!(joined["user"]["isOwner"], true);
    assert_eq!(joined["user"]["deviceLimit"], Value::Null);

    // One owner can go. The last one cannot, not even from this door.
    let ids = [owner.id().await, second.id().await];
    let revoke = |id: &str| format!("/api/admin/friends/{id}/revoke");
    assert_eq!(second.post(&revoke(&ids[0]), json!({})).await.0, 200);
    let last = page
        .raw(Method::POST, &revoke(&ids[1]), &right, Some(json!({})))
        .await;
    assert_eq!(last.status(), 409);

    let (_, health) = second.get("/api/manage/health").await;
    let expected = json!({ "ok": true, "upstream": true, "activeFriends": 2, "pendingInvites": 0 });
    assert_eq!(health, expected);
}

#[tokio::test]
async fn without_a_secret_the_admin_door_stays_shut() {
    let world = World::with(|config| config.admin_secret = None).await;
    let mut owner = world.owner().await;
    let mut page = world.browser();
    for given in ["", "x"] {
        let secret = [("x-strimi-admin-secret", given)];
        let answer = page
            .raw(Method::GET, "/api/admin/friends", &secret, None)
            .await;
        assert_eq!(answer.status(), 403);
    }
    assert_eq!(owner.get("/api/admin/friends").await.0, 200);
}

#[tokio::test]
async fn an_owner_is_never_held_to_a_number_of_devices() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let own = format!("/api/manage/friends/{}", owner.id().await);
    for limit in [json!(1), json!(5), json!(null)] {
        let (status, answer) = owner.patch(&own, json!({ "deviceLimit": limit })).await;
        assert_eq!((status, code(&answer)), (400, "owner_has_no_limit"));
    }
    assert_eq!(owner.me().await["deviceLimit"], Value::Null);
    let named = json!({ "name": "Timi A" });
    assert_eq!(owner.patch(&own, named).await.0, 200);
}

#[tokio::test]
async fn nothing_made_before_another_program_revokes_lets_anybody_back_in() {
    let world = World::start().await;
    let account = "4c9505fcd3a342b4b9eb64e957985eb8";
    world.media.accounts.lock().unwrap().push(account.into());
    let secret = [("x-strimi-gate-secret", "gate-secret")];
    let mut program = world.browser();
    let mut hand_over = async |world: &World| -> Browser {
        let handoff = json!({ "name": "Grace", "upstreamUserId": account });
        let path = "/api/internal/viewer-handoff";
        let answer = program
            .raw(Method::POST, path, &secret, Some(handoff))
            .await;
        assert_eq!(answer.status(), 201);
        let code: Value = answer.json().await.unwrap();
        let mut browser = world.browser();
        let body = json!({ "code": code["code"] });
        assert_eq!(browser.post("/api/session", body).await.0, 204);
        browser
    };
    let add_passkey = async |browser: &mut Browser| -> Authenticator {
        let (_, start) = browser
            .post("/api/devices/passkeys/options", json!({}))
            .await;
        let mut key = Authenticator::new();
        let body =
            json!({ "ceremony": start["ceremony"], "response": key.create(&start["options"]) });
        let verify = "/api/devices/passkeys/verify";
        assert_eq!(browser.post(verify, body).await.0, 200);
        key
    };

    let mut grace = hand_over(&world).await;
    let mut key = add_passkey(&mut grace).await;
    assert_eq!(world.browser().login(&mut key).await.0, 200);
    let mut owner = world.owner().await;
    let (_, mut bobs) = world.join(&mut owner, "Bob").await;
    let (_, link) = grace.post("/api/devices/add-link", json!({})).await;
    let code = json!({ "code": link["code"] });
    let options = "/api/passkeys/add-device/options";
    let (status, begun) = world.browser().post(options, code.clone()).await;
    assert_eq!(status, 200);
    // One browser is in the middle of making room for itself.
    *world.media.devices.lock().unwrap() =
        vec![["tv-1", account, "Jellyfin for WebOS", "Living room"]];
    world
        .db()
        .execute("UPDATE users SET device_limit = 1 WHERE name = 'Grace'", [])
        .unwrap();
    let (status, full) = world.browser().login(&mut key).await;
    assert_eq!(status, 409, "{full}");
    let devices = full["devices"].as_array().unwrap();
    let tv = devices.iter().find(|device| device["kind"] == "tv");
    let pick = json!({ "pending": full["pending"], "removeDeviceId": tv.unwrap()["id"] });

    let body = json!({ "upstreamUserId": account });
    let answer = world
        .browser()
        .raw(
            Method::POST,
            "/api/internal/viewer-revoke",
            &secret,
            Some(body),
        )
        .await;
    assert_eq!(answer.status(), 204);
    assert_eq!(grace.me().await, Value::Null);
    assert_eq!(world.browser().login(&mut key).await.0, 401);
    assert_eq!(world.browser().post(options, code).await.0, 410);
    let answer = Authenticator::new().create(&begun["options"]);
    let late = json!({ "ceremony": begun["ceremony"], "response": answer });
    let verify = "/api/passkeys/add-device/verify";
    assert_eq!(world.browser().post(verify, late).await.0, 410);
    let replace = "/api/passkeys/login/replace";
    assert_eq!(world.browser().post(replace, pick).await.0, 401);
    assert_eq!(world.browser().login(&mut bobs).await.0, 200, "only Grace");

    // The other program may let them back in. What they had stays gone.
    world.media.devices.lock().unwrap().clear();
    let mut back = hand_over(&world).await;
    assert_eq!(back.me().await["name"], "Grace");
    assert_eq!(world.browser().login(&mut key).await.0, 401);
    let mut new = add_passkey(&mut back).await;
    world
        .db()
        .execute("UPDATE users SET device_limit = 5 WHERE name = 'Grace'", [])
        .unwrap();
    assert_eq!(world.browser().login(&mut new).await.0, 200);
}
