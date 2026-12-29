//! What the plugin on the media server tells and asks.

use reqwest::{Client, Method};
use serde_json::{Value, json};
use strimi_server::{diary::restore_places, util::now};

use crate::world::{ADA, BEN, Browser, KEY, TIMI, World, code, each};

const HOOK: &str = "playback-secret-for-tests";
const RESTORE: &str = "POST /jf/Strimi/RestoreWatchState";
const PENDING: &str = "SELECT restore_pending FROM diary_entries";
const SUPPRESSED: &str = "SELECT COUNT(*) FROM suppressed_sessions";

async fn world() -> World {
    World::with(|config, around| {
        config.playback_secret = Some(HOOK.into());
        around.bridges(&mut config.services);
    })
    .await
}

/// With requests as well, where somebody can have asked for a title too.
async fn world_with_requests() -> World {
    let world = World::with(|config, around| {
        config.playback_secret = Some(HOOK.into());
        around.everything(&mut config.services);
    })
    .await;
    let none = json!({ "results": [], "pageInfo": { "results": 0 } });
    world.stand.answer("GET /seerr/api/v1/request", 200, none);
    world
}

async fn plugin(
    at: &Browser,
    secret: Option<&str>,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let mut request = Client::new().request(method, format!("{}/api/internal/{path}", at.origin));
    if let Some(secret) = secret {
        request = request.header("X-Strimi-Playback-Secret", secret);
    }
    // The plugin names a type on every request, also on one without a body.
    request = match body {
        Some(body) => request.json(&body),
        None => request.header("Content-Type", "application/json"),
    };
    let answer = request.send().await.unwrap();
    let status = answer.status().as_u16();
    (status, answer.json().await.unwrap())
}

async fn tell(at: &Browser, body: Value) -> (u16, Value) {
    plugin(at, Some(HOOK), Method::POST, "playback", Some(body)).await
}

async fn ask(at: &Browser, path: &str) -> Value {
    let (status, body) = plugin(at, Some(HOOK), Method::GET, path, None).await;
    assert_eq!(status, 200, "{path}: {body}");
    body
}

/// Ada finished a film on her TV, exactly as the plugin writes it.
fn finished(play: &str) -> Value {
    json!({
        "jellyfinUserId": ADA, "jellyfinItemId": "0000000000000000000000000000f11a",
        "tmdbId": 603, "title": "Harbour Lights", "year": 2024, "deviceName": "Living Room TV",
        "playSessionId": play, "positionTicks": 9_000, "runtimeTicks": 10_000,
        "playedTicks": 6_000,
        "preState": { "played": true, "playCount": 2,
            "lastPlayedDate": "2026-11-01T20:00:00.1234567", "playbackPositionTicks": 55 },
        "finishedAt": "2026-12-10T21:30:00.1234567Z",
    })
}

fn with(mut body: Value, name: &str, value: Value) -> Value {
    body[name] = value;
    body
}

#[tokio::test]
async fn only_the_plugin_is_listened_to() {
    let routes = [
        (Method::POST, "playback", Some(finished("p"))),
        (Method::POST, "playback", Some(json!("not even a film"))),
        (Method::GET, "ratings?items=movie:603", None),
        (Method::GET, "added-by?item=movie:603", None),
        (Method::GET, "added-by?item=nothing", None),
    ];
    let closed = World::start().await;
    let open = world().await;
    let [at_closed, ..] = closed.people().await;
    let [at_open, ..] = open.people().await;
    for (method, path, body) in routes {
        // One that was never given a secret has none that fits.
        for secret in [None, Some(""), Some(HOOK)] {
            let call = plugin(&at_closed, secret, method.clone(), path, body.clone());
            let (status, answer) = call.await;
            assert_eq!((status, code(&answer)), (403, "gate_refused"), "{path}");
        }
        for secret in [None, Some(""), Some("playback-secret-for-test"), Some("x")] {
            let call = plugin(&at_open, secret, method.clone(), path, body.clone());
            let (status, answer) = call.await;
            assert_eq!((status, code(&answer)), (403, "gate_refused"), "{path}");
        }
        // Being signed in is no way in either, not even for the owner.
        let path = format!("/api/internal/{path}");
        assert_eq!(at_open.send(method, &path, body).await.0, 403);
    }
    assert_eq!(open.one::<i64>("SELECT COUNT(*) FROM diary_entries"), 0);
}

#[tokio::test]
async fn a_film_finished_on_a_tv_is_written_down_once() {
    let world = world().await;
    let [_, ada, ben] = world.people().await;
    let (status, answer) = tell(&ada, finished("play-1")).await;
    assert_eq!((status, &answer["accepted"]), (200, &json!(true)));
    let diary = ada.ok("/api/diary").await;
    let entry = &diary["entries"][0];
    assert_eq!(answer["id"], entry["id"]);
    for (name, expected) in [
        ("tmdbId", json!(603)),
        ("title", json!("Harbour Lights")),
        ("year", json!("2024")),
        ("deviceName", json!("Living Room TV")),
        ("watchedDate", json!("2026-12-10")),
        ("automatic", json!(true)),
        ("rewatch", json!(false)),
    ] {
        assert_eq!(entry[name], expected, "{name}");
    }
    let poster = "/api/library/image/0000000000000000000000000000f11a?kind=poster&w=320";
    assert_eq!(entry["poster"], poster);
    assert!(!diary.to_string().contains("playCount"));
    // The picture is really there under that address.
    let asked = "GET /jf/Items/0000000000000000000000000000f11a/Images/Primary";
    ada.get(poster).await;
    assert_eq!(world.stand.calls_to(asked).len(), 1);
    assert_eq!(ben.ok("/api/diary").await["entries"], json!([]));

    // The plugin sends it again when it did not hear back.
    let (status, answer) = tell(&ada, finished("play-1")).await;
    assert_eq!((status, answer), (200, json!({ "accepted": false })));
    // Another evening with the same film is another viewing.
    let (_, answer) = tell(&ada, finished("play-2")).await;
    assert_eq!(answer["accepted"], true);
    let diary = ada.ok("/api/diary").await;
    assert_eq!(diary["entries"].as_array().unwrap().len(), 2);
    let rewatched = each(&diary["entries"], "rewatch");
    assert!(rewatched.contains(&&json!(true)) && rewatched.contains(&&json!(false)));
}

#[tokio::test]
async fn what_was_not_watched_is_not_written_down() {
    let world = world().await;
    let [_, ada, _] = world.people().await;
    let film = || finished("play-1");
    for (body, why) in [
        (with(film(), "positionTicks", json!(8_999)), "under 90%"),
        (with(film(), "playedTicks", json!(5_999)), "under 60%"),
        (with(film(), "runtimeTicks", json!(0)), "no length"),
        (with(film(), "positionTicks", json!(-1)), "before it began"),
        (with(film(), "playedTicks", json!(-1)), "less than nothing"),
        (with(film(), "mediaType", json!("episode")), "not a film"),
        (
            with(film(), "jellyfinUserId", json!("nobody")),
            "a stranger",
        ),
    ] {
        let answer = tell(&ada, body).await;
        assert_eq!(answer, (200, json!({ "accepted": false })), "{why}");
    }
    let place = json!({ "played": false, "playCount": 0, "lastPlayedDate": null,
        "playbackPositionTicks": 0 });
    for (body, why) in [
        (with(film(), "tmdbId", json!(0)), "no such number"),
        (with(film(), "title", json!(" ")), "no name"),
        (with(film(), "playSessionId", json!("")), "no sitting"),
        (
            with(film(), "jellyfinItemId", json!("../x")),
            "no such item",
        ),
        (with(film(), "positionTicks", json!("9000")), "not a number"),
        (
            with(
                film(),
                "preState",
                with(place.clone(), "playCount", json!(-1)),
            ),
            "a negative count",
        ),
        (
            with(
                film(),
                "preState",
                with(place.clone(), "playbackPositionTicks", json!(-1)),
            ),
            "a negative place",
        ),
        (
            with(
                film(),
                "preState",
                with(place.clone(), "lastPlayedDate", json!("yesterday")),
            ),
            "not a date",
        ),
        (
            with(film(), "preState", json!({ "played": true })),
            "half a place",
        ),
    ] {
        let (status, answer) = tell(&ada, body).await;
        assert_eq!((status, code(&answer).is_empty()), (400, false), "{why}");
    }
    // Somebody who lost their place here is nobody to the plugin either.
    world.run("UPDATE users SET revoked_at = 1 WHERE name = 'Ada'");
    let answer = tell(&ada, film()).await;
    assert_eq!(answer, (200, json!({ "accepted": false })));
    world.run("UPDATE users SET revoked_at = NULL");
    // What plays in Strimi is written down by its own player.
    world.watching("Ada", "0000000000000000000000000000f11a");
    world.run("UPDATE watch_leases SET play_session_id = 'play-1'");
    let answer = tell(&ada, film()).await;
    assert_eq!(answer, (200, json!({ "accepted": false })));
    assert_eq!(world.one::<i64>("SELECT COUNT(*) FROM diary_entries"), 0);
    // Exactly nine tenths and six tenths are enough, and a place may be missing.
    let bare = with(
        with(film(), "preState", json!(null)),
        "playSessionId",
        json!("p"),
    );
    assert_eq!(tell(&ada, bare).await.1["accepted"], true);
}

#[tokio::test]
async fn an_id_is_the_same_in_every_spelling() {
    let world = world().await;
    let cora = world
        .person("Cora", Some("abcdefabcdefabcdefabcdefabcdefab"))
        .await;
    let body = with(
        finished("play-1"),
        "jellyfinUserId",
        json!("ABCDEFAB-CDEF-ABCD-EFAB-CDEFABCDEFAB"),
    );
    let body = with(body, "deviceName", json!("Jellyfin on Sonarr"));
    assert_eq!(tell(&cora, body.clone()).await.1["accepted"], true);
    // The film has one id as well, so this is no second viewing.
    let again = with(
        body,
        "jellyfinItemId",
        json!("00000000-0000-0000-0000-00000000F11A"),
    );
    assert_eq!(tell(&cora, again).await.1["accepted"], false);
    let diary = cora.ok("/api/diary").await;
    assert_eq!(each(&diary["entries"], "deviceName"), ["Strimi on Strimi"]);
}

#[tokio::test]
async fn a_late_film_belongs_to_the_evening_before() {
    let world = world().await;
    let [_, ada, _] = world.people().await;
    world.run("UPDATE users SET timezone = 'America/New_York' WHERE name = 'Ada'");
    for (at, day) in [
        // 03:59 and 04:00 in New York.
        ("2026-12-10T08:59:59.9999999Z", "2026-12-09"),
        ("2026-12-10T09:00:00Z", "2026-12-10"),
    ] {
        world.run("DELETE FROM diary_entries");
        let body = with(finished("play"), "finishedAt", json!(at));
        assert_eq!(tell(&ada, body).await.1["accepted"], true);
        let diary = ada.ok("/api/diary").await;
        assert_eq!(each(&diary["entries"], "watchedDate"), [day]);
    }
    // A clock that runs ahead, or none at all, means now.
    for at in [json!("2999-01-01T00:00:00Z"), json!("soon"), json!(null)] {
        world.run("DELETE FROM diary_entries");
        let body = with(finished("play"), "finishedAt", at.clone());
        assert_eq!(tell(&ada, body).await.1["accepted"], true);
        let written: i64 = world.one("SELECT created_at FROM diary_entries");
        assert!((now() - 60..=now()).contains(&written), "{at}");
    }
}

async fn until(world: &World, sql: &str) {
    for _ in 0..200 {
        if world.one::<bool>(sql) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("this never came true: {sql}");
}

#[tokio::test]
async fn a_film_from_a_tv_follows_to_the_other_diary() {
    let world = world().await;
    let [_, ada, _] = world.people().await;
    let status = "GET /bridge/internal/letterboxd/status";
    let sync = "POST /bridge/internal/letterboxd/sync";
    let sent = json!({ "ok": true, "remoteEntryId": "far-1" });
    world.stand.answer(sync, 200, sent);
    let auto = |on: bool| json!({ "connected": true, "autoLog": on });
    world.stand.answer(status, 200, auto(false));
    world.work();
    assert_eq!(tell(&ada, finished("play-1")).await.1["accepted"], true);
    until(&world, "SELECT NOT EXISTS (SELECT 1 FROM diary_syncs)").await;
    assert!(world.stand.calls_to(sync).is_empty(), "they turned it off");

    world.stand.answer(status, 200, auto(true));
    assert_eq!(tell(&ada, finished("play-2")).await.1["accepted"], true);
    let synced = "SELECT EXISTS (SELECT 1 FROM diary_entries WHERE remote_entry_id = 'far-1')";
    until(&world, synced).await;
    let calls = world.stand.calls_to(sync);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].body["entry"]["tmdbId"], 603);
    assert_eq!(calls[0].body["entry"]["watchedDate"], "2026-12-10");
}

/// Ada, with one film that somebody else watched on her TV.
async fn not_hers(world: &World) -> (Browser, String) {
    let [_, ada, _] = world.people().await;
    let (_, answer) = tell(&ada, finished("play-1")).await;
    let id = answer["id"].as_str().unwrap().to_owned();
    (ada, id)
}

#[tokio::test]
async fn not_me_puts_the_place_back() {
    for by_letterboxd in [false, true] {
        let world = world().await;
        let (ada, id) = not_hers(&world).await;
        world.stand.answer(RESTORE, 204, json!(null));
        let answer = if by_letterboxd {
            let which = json!({ "entryId": id });
            ada.post("/api/letterboxd/undo", which).await
        } else {
            ada.post(&format!("/api/diary/{id}/undo"), json!({})).await
        };
        assert_eq!(answer.0, 200);
        let kept = "SELECT upstream_item_id || '/' || play_session_id FROM suppressed_sessions";
        let kept: String = world.one(kept);
        assert_eq!(kept, "0000000000000000000000000000f11a/play-1");
        assert_eq!(world.one::<i64>(PENDING), 1);

        restore_places(&world.app).await.unwrap();
        let calls = world.stand.calls_to(RESTORE);
        let expected = json!({
            "jellyfinUserId": ADA, "jellyfinItemId": "0000000000000000000000000000f11a",
            "preState": { "played": true, "playCount": 2,
                "lastPlayedDate": "2026-11-01T20:00:00.1234567", "playbackPositionTicks": 55 },
            "playSessionId": "play-1",
        });
        assert_eq!((calls.len(), &calls[0].body), (1, &expected));
        let token = "MediaBrowser Token=\"media-token-for-tests\"";
        assert_eq!(calls[0].headers["authorization"], token);
        assert_eq!(world.one::<i64>(PENDING), 0);
        restore_places(&world.app).await.unwrap();
        assert_eq!(world.stand.calls_to(RESTORE).len(), 1, "once is enough");

        // The same sitting never comes back, even without the entry.
        assert_eq!(tell(&ada, finished("play-1")).await.1["accepted"], false);
        world.run("DELETE FROM diary_entries");
        assert_eq!(tell(&ada, finished("play-1")).await.1["accepted"], false);
        assert_eq!(tell(&ada, finished("play-2")).await.1["accepted"], true);
    }
}

#[tokio::test]
async fn an_empty_place_is_sent_whole() {
    let world = world().await;
    let [_, ada, _] = world.people().await;
    let never = json!({ "played": false, "playCount": 0, "lastPlayedDate": null,
        "playbackPositionTicks": 0 });
    let body = with(finished("play-1"), "preState", never.clone());
    let id = tell(&ada, body).await.1["id"].clone();
    let undo = format!("/api/diary/{}/undo", id.as_str().unwrap());
    assert_eq!(ada.post(&undo, json!({})).await.0, 200);
    world.stand.answer(RESTORE, 204, json!(null));
    world.work();
    until(&world, "SELECT restore_pending = 0 FROM diary_entries").await;
    // The plugin refuses one with a part missing, so an empty date is sent too.
    assert_eq!(world.stand.calls_to(RESTORE)[0].body["preState"], never);
}

#[tokio::test]
async fn a_place_is_put_back_later_when_it_does_not_work_now() {
    let world = world().await;
    let (ada, id) = not_hers(&world).await;
    ada.post(&format!("/api/diary/{id}/undo"), json!({})).await;
    for (attempt, status) in [500, 409, 503, 500, 500].into_iter().enumerate() {
        world.stand.answer(RESTORE, status, json!({}));
        let before = now();
        restore_places(&world.app).await.unwrap();
        assert_eq!(world.stand.calls_to(RESTORE).len(), attempt + 1);
        assert_eq!(
            world.one::<i64>("SELECT restore_attempts FROM diary_entries"),
            attempt as i64 + 1
        );
        if attempt == 4 {
            break;
        }
        assert_eq!(world.one::<i64>(PENDING), 1);
        let after: i64 = world.one("SELECT restore_after FROM diary_entries");
        let wait = 30 << attempt;
        assert!((before + wait..=now() + wait).contains(&after), "{attempt}");
        // Not before its time.
        restore_places(&world.app).await.unwrap();
        assert_eq!(world.stand.calls_to(RESTORE).len(), attempt + 1);
        world.run("UPDATE diary_entries SET restore_after = 0");
    }
    assert_eq!(world.one::<i64>(PENDING), 0, "it was tried often enough");
    let diary = ada.ok("/api/diary").await;
    assert_eq!(diary["leftBehind"][0]["id"], id);
    assert!(diary["leftBehind"][0]["remoteError"].is_string());
}

#[tokio::test]
async fn a_place_that_is_gone_is_let_go_of() {
    for (status, header, reason, pending) in [
        (404, false, "", 1),
        (404, false, "item_not_found", 1),
        (404, true, "route_missing", 1),
        (410, false, "user_not_found", 1),
        (404, true, "item_not_found", 0),
        (410, true, "user_not_found", 0),
    ] {
        let world = world().await;
        let (ada, id) = not_hers(&world).await;
        world
            .stand
            .bridge_header
            .store(header, std::sync::atomic::Ordering::Relaxed);
        world
            .stand
            .answer(RESTORE, status, json!({"reason":reason}));
        ada.post(&format!("/api/diary/{id}/undo"), json!({})).await;
        restore_places(&world.app).await.unwrap();
        assert_eq!(world.stand.calls_to(RESTORE).len(), 1);
        assert_eq!(world.one::<i64>(PENDING), pending, "{status}");
    }
}

#[tokio::test]
async fn it_was_them_after_all() {
    let world = world().await;
    let (ada, id) = not_hers(&world).await;
    ada.post(&format!("/api/diary/{id}/undo"), json!({})).await;
    assert_eq!(world.one::<i64>(SUPPRESSED), 1);
    let path = format!("/api/diary/{id}/restore");
    assert_eq!(ada.post(&path, json!({})).await.0, 200);
    assert_eq!(world.one::<i64>(PENDING), 0);
    assert_eq!(world.one::<i64>(SUPPRESSED), 0);
    restore_places(&world.app).await.unwrap();
    assert!(world.stand.calls_to(RESTORE).is_empty());
    // It is in there again, so it is still not written down twice.
    assert_eq!(tell(&ada, finished("play-1")).await.1["accepted"], false);
    assert_eq!(ada.ok("/api/diary").await["entries"][0]["id"], json!(id));
}

#[tokio::test]
async fn an_entry_somebody_wrote_has_no_place_to_put_back() {
    let world = world().await;
    let [_, ada, _] = world.people().await;
    let new = json!({ "tmdbId": 1, "title": "Slow River" });
    let (_, answer) = ada.post("/api/diary", new).await;
    let id = answer["entry"]["id"].as_str().unwrap();
    ada.post(&format!("/api/diary/{id}/undo"), json!({})).await;
    assert_eq!(world.one::<i64>(PENDING), 0);
    assert_eq!(world.one::<i64>(SUPPRESSED), 0);
}

const SCORES: &str = "POST /bridge/internal/ratings/batch";

#[tokio::test]
async fn scores_are_told_and_who_asked_only_to_the_owner() {
    let world = world_with_requests().await;
    let [timi, _, _] = world.people().await;
    world.run("UPDATE users SET is_admin = 1 WHERE name = 'Ben'");
    let scores = json!({ "complete": true, "ratings": {
        "movie:603": { "metacritic": 73, "rottenTomatoes": 83 },
        "tv:1399": { "metacritic": 50, "rottenTomatoes": 60 },
        "movie:5": { "metacritic": 20, "rottenTomatoes": 30 } } });
    world.stand.answer(SCORES, 200, scores);
    world.asked("Ada", "movie", 603, 30);
    world.asked("Ben", "tv", 77, 20);
    let items = "ratings?items=movie:603,tv:1399,movie:5,tv:77,movie:603,book:1,movie:0,,movie:8";
    let plain = json!({
        "movie:603": { "metacritic": 73, "rottenTomatoes": 83, "composite": 77, "tier": "good",
            "passes": true },
        "tv:1399": { "metacritic": 50, "rottenTomatoes": 60, "composite": 54, "tier": "mixed",
            "passes": false },
        "movie:5": { "metacritic": 20, "rottenTomatoes": 30, "composite": 24, "tier": "bad",
            "passes": false },
    });
    assert_eq!(ask(&timi, items).await, plain, "nobody in particular");
    let asked = &world.stand.calls_to(SCORES)[0].body["items"];
    assert_eq!(each(asked, "id"), [603, 1399, 5, 77, 8]);
    // A friend, an admin, a stranger, and something that is no id.
    for user in [ADA, BEN, "00000000000000000000000000000009", "", "%27"] {
        let answer = ask(&timi, &format!("{items}&user={user}")).await;
        assert_eq!(answer, plain, "{user}");
    }
    let mut owners = plain.clone();
    owners["movie:603"]["addedBy"] = json!("Ada");
    owners["tv:77"] = json!({ "metacritic": null, "rottenTomatoes": null, "composite": null,
        "tier": null, "passes": false, "addedBy": "Ben" });
    assert_eq!(ask(&timi, &format!("{items}&user={TIMI}")).await, owners);
    world.run("UPDATE users SET revoked_at = 1 WHERE name = 'Timi'");
    assert_eq!(ask(&timi, &format!("{items}&user={TIMI}")).await, plain);

    assert_eq!(ask(&timi, "ratings").await, json!({}));
    world.app.caches.ratings.clear();
    let many: Vec<String> = (1..=60).map(|id| format!("movie:{id}")).collect();
    ask(&timi, &format!("ratings?items={}", many.join(","))).await;
    let calls = world.stand.calls_to(SCORES);
    let asked = calls.last().unwrap().body["items"].as_array().unwrap();
    assert_eq!(asked.len(), 50);
}

#[tokio::test]
async fn scores_can_come_from_mdblist() {
    let world = World::with(|config, around| {
        config.playback_secret = Some(HOOK.into());
        around.mdblist(&mut config.services);
    })
    .await;
    let [timi, ..] = world.people().await;
    let scores = json!([{ "ids": { "tmdb": 603 }, "ratings": [
        { "source": "metacritic", "value": 73 }, { "source": "tomatoes", "value": 83 } ] }]);
    world.stand.answer("POST /mdblist/tmdb/movie/", 200, scores);
    let answer = ask(&timi, "ratings?items=movie:603").await;
    assert_eq!(answer["movie:603"]["composite"], 77);
    let asked = &world.stand.calls_to("POST /mdblist/tmdb/movie/")[0];
    assert_eq!(asked.query["apikey"], KEY);
}

#[tokio::test]
async fn who_asked_is_told_to_nobody_but_the_owner() {
    let world = world_with_requests().await;
    let [timi, _, _] = world.people().await;
    world.run("UPDATE users SET is_admin = 1 WHERE name = 'Ben'");
    world.asked("Ada", "movie", 603, 30);
    world.asked("Ben", "movie", 603, 20);
    let nobody = json!({ "addedBy": null });
    let who = async |user: &str| ask(&timi, &format!("added-by?item=movie:603{user}")).await;
    assert_eq!(
        who(&format!("&user={TIMI}")).await,
        json!({ "addedBy": "Ada, Ben" })
    );
    let dashed = "&user=00000000-0000-0000-0000-000000000001";
    assert_eq!(who(dashed).await["addedBy"], "Ada, Ben");
    for user in [ADA, BEN, "00000000000000000000000000000009", ""] {
        assert_eq!(who(&format!("&user={user}")).await, nobody, "{user}");
    }
    assert_eq!(who("").await, nobody);
    let other = format!("added-by?item=tv:603&user={TIMI}");
    assert_eq!(
        ask(&timi, &other).await,
        nobody,
        "the show has another number"
    );
    world.run("UPDATE users SET revoked_at = 1 WHERE name = 'Timi'");
    assert_eq!(who(&format!("&user={TIMI}")).await, nobody);
    for item in ["", "movie", "movie:x", "book:1"] {
        let path = format!("added-by?item={item}&user={TIMI}");
        let (status, _) = plugin(&timi, Some(HOOK), Method::GET, &path, None).await;
        assert_eq!(status, 400, "{item}");
    }
}

#[tokio::test]
async fn a_slow_requests_service_keeps_no_tv_waiting() {
    // It takes the connection and never says a word.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/", silent.local_addr().unwrap());
    let world = World::with(|config, around| {
        config.playback_secret = Some(HOOK.into());
        let mut requests = around.service("seerr").unwrap();
        requests.base = address.parse().unwrap();
        config.services.requests = Some(requests);
    })
    .await;
    let [timi, ..] = world.people().await;
    world.asked("Ada", "movie", 603, 30);
    let begun = std::time::Instant::now();
    let answer = ask(&timi, &format!("added-by?item=movie:603&user={TIMI}")).await;
    assert_eq!(
        answer["addedBy"], "Ada",
        "what was written down here is known"
    );
    assert!(begun.elapsed().as_millis() < 3_000);
}
