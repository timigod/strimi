use reqwest::{Method, header};
use serde_json::{Value, json};
use std::time::Duration;
use strimi_server::diary::write_down;

use crate::world::{SECRET, World, code, each, film};

async fn progress(browser: &crate::world::Browser, lease: &str, minutes: i64) -> (u16, Value) {
    let place = json!({ "leaseId": lease, "generation": 1, "title": "Harbour Lights",
        "positionMs": minutes * 60_000, "durationMs": 120 * 60_000 });
    browser.post("/api/watch/progress", place).await
}

#[tokio::test]
async fn a_finished_film_is_written_down_once() {
    let world = World::start().await;
    world.stand.add([film("one", "Harbour Lights", 1, 1)]);
    world
        .stand
        .add(crate::world::show("road", "Long Road", 4, 2, 1));
    let [_, ada, ben] = world.people().await;
    let lease = world.watching("Ada", "one");
    world.elapsed(&lease, 60);
    assert_eq!(progress(&ada, &lease, 60).await.0, 204);
    write_down(&world.app).await.unwrap();
    assert_eq!(ada.ok("/api/diary").await["entries"], json!([]));

    // The media server is away for a moment. That loses nothing.
    world.stand.answer("GET /jf/Items", 500, json!({}));
    world.elapsed(&lease, 50);
    assert_eq!(progress(&ada, &lease, 110).await.0, 204);
    write_down(&world.app).await.unwrap();
    world.stand.answer_as_usual("GET /jf/Items");
    world.run("UPDATE diary_finishes SET next_attempt_at = 0");
    write_down(&world.app).await.unwrap();
    // Back a little and on to the end is still the same viewing.
    assert_eq!(progress(&ada, &lease, 90).await.0, 204);
    assert_eq!(progress(&ada, &lease, 119).await.0, 204);
    write_down(&world.app).await.unwrap();
    let diary = ada.ok("/api/diary").await;
    assert_eq!(each(&diary["entries"], "tmdbId"), [1]);
    let entry = &diary["entries"][0];
    assert_eq!(
        (&entry["title"], &entry["year"]),
        (&json!("Harbour Lights"), &json!("2024"))
    );
    assert_eq!(
        (&entry["automatic"], &entry["rewatch"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(diary["pendingPrompt"]["id"], entry["id"]);
    assert_eq!(ben.ok("/api/diary").await["entries"], json!([]));

    // Taken out, it stays out, even when the last minutes are opened again.
    let id = entry["id"].as_str().unwrap();
    assert_eq!(
        ada.post(&format!("/api/diary/{id}/undo"), json!({}))
            .await
            .0,
        200
    );
    let again = world.watching("Ada", "one");
    assert_eq!(progress(&ada, &again, 10).await.0, 204);
    assert_eq!(progress(&ada, &again, 119).await.0, 204);
    write_down(&world.app).await.unwrap();
    let diary = ada.ok("/api/diary").await;
    assert_eq!(
        diary,
        json!({ "entries": [], "pendingPrompt": null, "leftBehind": [] })
    );

    // Episodes are not films.
    let lease = world.watching("Ada", "road-e1");
    assert_eq!(progress(&ada, &lease, 119).await.0, 204);
    write_down(&world.app).await.unwrap();
    assert_eq!(world.one::<i64>("SELECT COUNT(*) FROM diary_entries"), 1);
    assert_eq!(world.one::<i64>("SELECT COUNT(*) FROM diary_finishes"), 0);
}

#[tokio::test]
async fn an_entry_is_changed_taken_out_and_brought_back() {
    let world = World::start().await;
    let [_, ada, ben] = world.people().await;
    let new = json!({ "tmdbId": 1, "title": " Harbour Lights ", "year": "2024",
        "poster": "https://image.tmdb.org/t/p/w342/abc.jpg", "watchedDate": "2026-12-01",
        "rating": 4.5, "liked": true });
    let (status, answer) = ada.post("/api/diary", new).await;
    assert_eq!(status, 201, "{answer}");
    let entry = &answer["entry"];
    assert_eq!(
        (&entry["title"], &entry["rating"]),
        (&json!("Harbour Lights"), &json!(4.5))
    );
    assert_eq!(entry["poster"], "/api/catalog/image/w342/abc.jpg");
    let path = format!("/api/diary/{}", entry["id"].as_str().unwrap());
    let undo = format!("{path}/undo");

    let change = json!({ "rating": 0.5, "reviewText": "Hm.", "publishReview": true });
    let (_, answer) = ada.patch(&path, change).await;
    assert_eq!(
        (&answer["entry"]["rating"], &answer["entry"]["liked"]),
        (&json!(0.5), &json!(true))
    );
    for bad in [
        json!({ "rating": 0.7 }),
        json!({ "rating": 6 }),
        json!({ "watchedDate": "2026-02-30" }),
        json!({ "watchedDate": "2999-01-01" }),
    ] {
        assert_eq!(ada.patch(&path, bad.clone()).await.0, 400, "{bad}");
    }
    // Somebody else's diary is not there at all.
    assert_eq!(ben.patch(&path, json!({ "liked": false })).await.0, 404);
    assert_eq!(ben.post(&undo, json!({})).await.0, 404);

    let second = json!({ "tmdbId": 1, "title": "Harbour Lights", "watchedDate": "2026-12-20" });
    let (_, answer) = ada.post("/api/diary", second).await;
    assert_eq!(answer["entry"]["rewatch"], true, "it is in there already");
    assert_eq!(ada.post(&undo, json!({})).await.0, 200);
    let of_title = ada.ok("/api/diary/title/1").await;
    assert_eq!(each(&of_title["entries"], "watchedDate"), ["2026-12-20"]);
    assert_eq!(ada.patch(&path, json!({ "liked": false })).await.0, 404);
    let reviews = "/api/catalog/movie/1/reviews";
    assert_eq!(ben.ok(reviews).await["friends"], json!([]));
    assert_eq!(ada.post(&format!("{path}/restore"), json!({})).await.0, 200);
    let diary = ada.ok("/api/diary").await;
    assert_eq!(
        each(&diary["entries"], "watchedDate"),
        ["2026-12-20", "2026-12-01"]
    );
    assert_eq!(ben.ok(reviews).await["friends"][0]["reviewText"], "Hm.");
}

#[tokio::test]
async fn a_diary_leaves_and_comes_back_as_a_table() {
    let world = World::start().await;
    world.stand.add([film("one", "Slow River", 2, 1)]);
    let [_, ada, ben] = world.people().await;
    let risky = json!({ "tmdbId": 1, "title": "=HYPERLINK(\"http://x\")", "year": "2024",
        "watchedDate": "2026-12-01", "rating": 3.5, "reviewText": "Said \"no\",\nthen +1" });
    assert_eq!(ada.post("/api/diary", risky).await.0, 201);
    let answer = ada
        .request(Method::GET, "/api/diary/export.csv")
        .send()
        .await
        .unwrap();
    assert!(
        answer.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/csv")
    );
    let table = answer.text().await.unwrap();
    let (first, rest) = table.split_once("\r\n").or(table.split_once('\n')).unwrap();
    assert_eq!(first, "Date,Name,Year,Rating,Rewatch,Review,Tags");
    assert!(
        rest.contains("\"'=HYPERLINK(\"\"http://x\"\")\",2024,3.5"),
        "{rest}"
    );
    assert!(!rest.contains(",=") && !rest.contains(",\"="));

    let import = async |browser: &crate::world::Browser, table: &str| -> (u16, Value) {
        let request = browser.request(Method::POST, "/api/diary/import.csv");
        let request = request
            .header(header::CONTENT_TYPE, "text/csv")
            .body(table.to_owned());
        let answer = request.send().await.unwrap();
        (answer.status().as_u16(), answer.json().await.unwrap())
    };
    let (status, answer) = import(&ada, &table).await;
    assert_eq!(
        (status, &answer["imported"], &answer["alreadyThere"]),
        (200, &json!(0), &json!(1)),
        "{answer}"
    );

    let theirs = "Date,Name,Year,Letterboxd URI,Rating,Rewatch,Tags,Watched Date\n\
        2026-12-05,Slow River,2024,https://boxd.it/x,4,Yes,,2026-12-04\n\
        2026-12-05,Nobody Knows It,1950,,,,,2026-12-04\n\
        ,Slow River,2024,,,,,\n";
    let (_, answer) = import(&ben, theirs).await;
    assert_eq!(
        (&answer["imported"], &answer["unreadableRows"]),
        (&json!(1), &json!([4])),
        "{answer}"
    );
    assert_eq!(answer["notFound"][0]["name"], "Nobody Knows It");
    let (_, answer) = import(&ben, theirs).await;
    assert_eq!(
        (&answer["imported"], &answer["alreadyThere"]),
        (&json!(0), &json!(1))
    );
    let diary = ben.ok("/api/diary").await;
    let entry = &diary["entries"][0];
    assert_eq!(
        (&entry["watchedDate"], &entry["rating"]),
        (&json!("2026-12-04"), &json!(4.0))
    );
    assert_eq!(
        (&entry["tmdbId"], &entry["rewatch"]),
        (&json!(2), &json!(true))
    );
    assert_eq!(import(&ben, "nothing to see").await.0, 400);
    // More than an ordinary request may bring, and less than too much.
    let long = format!(
        "Date,Name,Review\n2026-12-01,Slow River,{}\n",
        "x".repeat(200_000)
    );
    assert_eq!(import(&ben, &long).await.0, 200);
    assert_eq!(world.one::<i64>("SELECT COUNT(*) FROM diary_syncs"), 0);
}

async fn synced() -> World {
    World::with(|config, around| around.bridges(&mut config.services)).await
}

#[tokio::test]
async fn the_other_diary_is_reached_through_the_bridge() {
    let world = synced().await;
    let [_, ada, _] = world.people().await;
    let id: String = world.one("SELECT id FROM users WHERE name = 'Ada'");
    let status = json!({ "connected": true, "username": "ada", "autoLog": true });
    let bridge = |route: &str| format!("/bridge/internal/letterboxd/{route}");
    world
        .stand
        .answer(&format!("GET {}", bridge("status")), 200, status.clone());
    for path in [
        "/api/diary/sync/status",
        "/api/letterboxd/status",
        "/api/letterboxd",
    ] {
        assert_eq!(ada.ok(path).await, status);
    }
    let asked = &world.stand.calls_to(&format!("GET {}", bridge("status")))[0];
    assert_eq!(asked.query["userId"], id);
    assert_eq!(asked.headers["x-strimi-bridge-secret"], SECRET);

    let connect = format!("POST {}", bridge("connect"));
    world.stand.answer(
        &connect,
        400,
        json!({ "ok": false, "message": "Wrong password." }),
    );
    // Whose diary it is comes from who is signed in, never from the browser.
    let sign_in = json!({ "username": "ada", "password": "hunter2-hunter2", "userId": "ben" });
    let (status, answer) = ada.post("/api/letterboxd/connect", sign_in.clone()).await;
    assert_eq!(
        (status, &answer["error"]["message"]),
        (400, &json!("Wrong password."))
    );
    assert_eq!(world.stand.calls_to(&connect)[0].body["userId"], json!(id));
    world
        .stand
        .answer(&connect, 200, json!({ "ok": true, "connected": true }));
    assert_eq!(ada.post("/api/diary/sync/connect", sign_in).await.0, 200);
    let kept = std::fs::read(world.app.db.path()).unwrap();
    let log = std::fs::read(world.app.db.path().with_extension("db-wal")).unwrap_or_default();
    for file in [kept, log] {
        let there = file.windows(15).any(|bytes| bytes == b"hunter2-hunter2");
        assert!(!there, "the password is not kept");
    }
    world.stand.answer(&connect, 401, json!("<html>no</html>"));
    let (status, answer) = ada
        .post(
            "/api/letterboxd/connect",
            json!({ "username": "a", "password": "b" }),
        )
        .await;
    assert_eq!((status, code(&answer)), (502, "diary_sync_unavailable"));

    let settings = format!("PATCH {}", bridge("settings"));
    world
        .stand
        .answer(&settings, 200, json!({ "ok": true, "autoLog": false }));
    let (status, _) = ada
        .patch("/api/diary/sync/settings", json!({ "autoLog": false }))
        .await;
    assert_eq!(status, 200);
    let sent = &world.stand.calls_to(&settings)[0].body;
    assert_eq!(*sent, json!({ "userId": id, "autoLog": false }));
    world
        .stand
        .answer(&format!("POST {}", bridge("disconnect")), 204, json!(null));
    assert_eq!(
        ada.post("/api/letterboxd/disconnect", json!({})).await.0,
        200
    );
}

async fn until(world: &World, sql: &str) {
    for _ in 0..200 {
        if world.one::<bool>(sql) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("this never came true: {sql}");
}

#[tokio::test]
async fn entries_follow_to_the_other_diary() {
    let world = synced().await;
    let [_, ada, _] = world.people().await;
    let auto = json!({ "connected": true, "autoLog": true });
    world
        .stand
        .answer("GET /bridge/internal/letterboxd/status", 200, auto);
    let sync = "POST /bridge/internal/letterboxd/sync";
    let undo = "POST /bridge/internal/letterboxd/undo";
    world
        .stand
        .answer(sync, 200, json!({ "ok": true, "remoteEntryId": "far-1" }));
    world.stand.answer(undo, 200, json!({ "ok": true }));
    world.work();
    let new = json!({ "tmdbId": 1, "title": "Harbour Lights", "rating": 4, "reviewText": "Mine." });
    let (_, answer) = ada.post("/api/diary", new).await;
    let id = answer["entry"]["id"].as_str().unwrap().to_owned();
    until(&world, "SELECT remote_status = 'synced' FROM diary_entries").await;
    let sent = &world.stand.calls_to(sync)[0];
    assert_eq!(sent.headers["x-strimi-bridge-secret"], SECRET);
    assert_eq!(
        (&sent.body["entry"]["tmdbId"], &sent.body["entry"]["rating"]),
        (&json!(1), &json!(4.0))
    );
    assert!(sent.body["entry"].get("review").is_none());
    assert_eq!(sent.body["entry"]["entryId"], id);

    assert_eq!(
        ada.patch(&format!("/api/diary/{id}"), json!({ "liked": true }))
            .await
            .0,
        200
    );
    until(&world, "SELECT NOT EXISTS (SELECT 1 FROM diary_syncs)").await;
    let sent = world.stand.calls_to(sync);
    assert_eq!(sent.last().unwrap().body["entry"]["remoteEntryId"], "far-1");
    assert_eq!(
        ada.post(&format!("/api/diary/{id}/undo"), json!({}))
            .await
            .0,
        200
    );
    until(&world, "SELECT remote_entry_id IS NULL FROM diary_entries").await;
    assert_eq!(world.stand.calls_to(undo)[0].body["remoteEntryId"], "far-1");
    assert_eq!(world.stand.calls_to(undo)[0].body["entryId"], id);
}

const STATUS: &str = "GET /bridge/internal/letterboxd/status";
const UNDO: &str = "POST /bridge/internal/letterboxd/undo";
const COPIES: &str = "SELECT COALESCE(remote_entry_id, '') || '/' || remote_status || '/'
  || COALESCE(remote_error, '') FROM diary_entries";
const WAITING: &str = "SELECT COUNT(*) FROM diary_syncs";

/// Ada, with one film that is in her other diary as well.
async fn copied(world: &World) -> (crate::world::Browser, String) {
    let [_, ada, _] = world.people().await;
    let on = json!({ "connected": true, "autoLog": true });
    world.stand.answer(STATUS, 200, on);
    let new = json!({ "tmdbId": 1, "title": "Harbour Lights" });
    let (_, answer) = ada.post("/api/diary", new).await;
    assert_eq!(answer["entry"]["inOtherDiary"], false);
    world.run("UPDATE diary_entries SET remote_entry_id = 'far-1', remote_status = 'synced'");
    world.run("DELETE FROM diary_syncs");
    (ada, answer["entry"]["id"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn a_copy_that_is_gone_is_forgotten() {
    let gone = [
        (200, json!({ "ok": true })),
        (204, json!(null)),
        (404, json!({ "ok": false, "message": "Not there." })),
    ];
    for (status, body) in gone {
        for path in ["/api/diary/sync/undo", "/api/letterboxd/undo"] {
            let world = synced().await;
            let (ada, id) = copied(&world).await;
            assert_eq!(
                ada.ok("/api/diary").await["entries"][0]["inOtherDiary"],
                true
            );
            world.stand.answer(UNDO, status, body.clone());
            let (code, answer) = ada.post(path, json!({ "entryId": id })).await;
            assert_eq!((code, &answer["ok"]), (200, &json!(true)), "{answer}");
            assert_eq!(answer["status"], "removed", "{answer}");
            assert_eq!(world.stand.calls_to(UNDO)[0].body["remoteEntryId"], "far-1");
            assert_eq!(world.one::<String>(COPIES), "/local/");
            assert_eq!(world.one::<i64>(WAITING), 0);
            assert_eq!(ada.ok("/api/diary").await["leftBehind"], json!([]));
        }
    }
}

#[tokio::test]
async fn a_copy_that_may_not_go_is_kept_and_said() {
    let lost =
        json!({ "ok": false, "retryable": false, "authLost": true, "message": "Reconnect." });
    let no = json!({ "ok": false, "retryable": false, "message": "Not accepted." });
    for (status, body, message) in [
        (422, no.clone(), "Not accepted."),
        (400, no, "Not accepted."),
        (409, lost, "Reconnect."),
        (
            422,
            json!(null),
            "Letterboxd did not take this film out. Check your diary there.",
        ),
    ] {
        let world = synced().await;
        let (ada, id) = copied(&world).await;
        world.stand.answer(UNDO, status, body);
        let which = json!({ "entryId": id });
        let (code, answer) = ada.post("/api/diary/sync/undo", which.clone()).await;
        assert_eq!(code, 200);
        assert_eq!(
            (&answer["ok"], &answer["pending"], &answer["status"]),
            (&json!(false), &json!(false), &json!("failed")),
            "{answer}"
        );
        assert_eq!(answer["message"], message);
        assert_eq!(
            world.one::<String>(COPIES),
            format!("far-1/failed/{message}")
        );
        assert_eq!(world.one::<i64>(WAITING), 0, "nothing tries it again");
        // The page still knows about it, although the entry itself is out.
        let diary = ada.ok("/api/diary").await;
        assert_eq!(diary["entries"], json!([]));
        assert_eq!(diary["leftBehind"][0]["id"], json!(id));
        assert_eq!(diary["leftBehind"][0]["remoteError"], message);

        // Asked for once more, it goes.
        world.stand.answer(UNDO, 200, json!({ "ok": true }));
        let (_, answer) = ada.post("/api/diary/sync/undo", which).await;
        assert_eq!(answer["status"], "removed", "{answer}");
        assert_eq!(world.one::<String>(COPIES), "/local/");
    }
}

#[tokio::test]
async fn a_copy_nobody_may_reach_is_not_called_gone() {
    let world = synced().await;
    let (ada, id) = copied(&world).await;
    let off = json!({ "connected": false, "status": "reconnect" });
    world.stand.answer(STATUS, 200, off);
    let (_, answer) = ada
        .post("/api/letterboxd/undo", json!({ "entryId": id }))
        .await;
    assert_eq!(
        (&answer["ok"], &answer["status"]),
        (&json!(false), &json!("failed")),
        "{answer}"
    );
    assert!(world.stand.calls_to(UNDO).is_empty());
    assert!(world.one::<String>(COPIES).starts_with("far-1/failed/"));

    // Put back in, there is nothing left to complain about.
    let restore = format!("/api/diary/{id}/restore");
    let (_, answer) = ada.post(&restore, json!({})).await;
    assert_eq!(answer["entry"]["remoteError"], json!(null));
    assert_eq!(ada.ok("/api/diary").await["leftBehind"], json!([]));
}

#[tokio::test]
async fn a_copy_that_cannot_go_yet_is_tried_again() {
    for status in [429, 500, 502, 503] {
        let world = synced().await;
        let (ada, id) = copied(&world).await;
        // Whatever the body says, or when it says nothing.
        world.stand.answer(UNDO, status, json!(null));
        let (code, answer) = ada
            .post("/api/diary/sync/undo", json!({ "entryId": id }))
            .await;
        assert_eq!(code, 200);
        assert_eq!(
            (&answer["ok"], &answer["pending"], &answer["status"]),
            (&json!(false), &json!(true), &json!("pending")),
            "{status}: {answer}"
        );
        let message = answer["message"].as_str().unwrap();
        assert!(message.contains("try again"), "{message}");
        assert_eq!(
            world.one::<String>(COPIES),
            format!("far-1/pending/{message}")
        );
        assert_eq!(world.one::<i64>(WAITING), 1);
        let diary = ada.ok("/api/diary").await;
        assert_eq!(diary["leftBehind"][0]["remoteStatus"], "pending");

        world.stand.answer(UNDO, 200, json!({ "ok": true }));
        world.run("UPDATE diary_syncs SET next_attempt_at = 0");
        world.work();
        until(&world, "SELECT remote_entry_id IS NULL FROM diary_entries").await;
        assert_eq!(world.one::<String>(COPIES), "/local/");
        assert_eq!(world.one::<i64>(WAITING), 0);
    }
}

#[tokio::test]
async fn a_refusal_ends_the_tries_in_the_background_too() {
    let world = synced().await;
    let (ada, id) = copied(&world).await;
    let no = json!({ "ok": false, "retryable": false, "message": "Not accepted." });
    world.stand.answer(UNDO, 422, no);
    let undo = format!("/api/diary/{id}/undo");
    assert_eq!(ada.post(&undo, json!({})).await.0, 200);
    world.work();
    until(&world, "SELECT remote_status = 'failed' FROM diary_entries").await;
    assert_eq!(world.one::<String>(COPIES), "far-1/failed/Not accepted.");
    assert_eq!(world.one::<i64>(WAITING), 0);
    assert_eq!(world.stand.calls_to(UNDO).len(), 1);
}

#[tokio::test]
async fn films_nobody_knows_do_not_hold_up_the_rest_of_a_table() {
    let world = World::full().await;
    let [_, ada, _] = world.people().await;
    let search = "GET /seerr/api/v1/search";
    let found = json!({ "page": 1, "totalPages": 1, "results": [
        { "id": 77, "mediaType": "movie", "title": "The Last Row", "releaseDate": "2020-05-01" } ] });
    world.stand.answer(search, 200, found);
    let mut table = String::from("Date,Name,Year\n");
    for number in 0..300 {
        table += &format!("2026-11-02,Nobody Knows {number},1950\n");
    }
    table += "2026-11-03,The Last Row,2020\n";
    let import = async || -> Value {
        let request = ada.request(Method::POST, "/api/diary/import.csv");
        let request = request
            .header(header::CONTENT_TYPE, "text/csv")
            .body(table.clone());
        request.send().await.unwrap().json().await.unwrap()
    };
    let first = import().await;
    assert_eq!(
        (&first["imported"], &first["left"]),
        (&json!(0), &json!(1)),
        "one go looks up 300"
    );
    let second = import().await;
    assert_eq!(
        (&second["imported"], &second["left"]),
        (&json!(1), &json!(0)),
        "the same file goes on from there"
    );
    assert_eq!(second["notFound"].as_array().unwrap().len(), 300);
    assert_eq!(second["notFound"][0]["name"], "Nobody Knows 0");
    assert_eq!(world.stand.calls_to(search).len(), 301);
    assert_eq!(each(&ada.ok("/api/diary").await["entries"], "tmdbId"), [77]);

    // A day later the catalog may know more, and old answers are cleared out.
    world.run("UPDATE catalog_import_misses SET expires_at = 1");
    let third = import().await;
    assert_eq!(
        (&third["alreadyThere"], &third["left"]),
        (&json!(1), &json!(0))
    );
    assert_eq!(world.stand.calls_to(search).len(), 601);
    let old = "SELECT COUNT(*) FROM catalog_import_misses WHERE expires_at = 1";
    assert_eq!(world.one::<i64>(old), 0);
}

#[tokio::test]
async fn nothing_is_sent_that_nobody_wants_sent() {
    let world = synced().await;
    let [_, ada, _] = world.people().await;
    let by_hand = json!({ "connected": true, "autoLog": false });
    world
        .stand
        .answer("GET /bridge/internal/letterboxd/status", 200, by_hand);
    let sync = "POST /bridge/internal/letterboxd/sync";
    world
        .stand
        .answer(sync, 200, json!({ "ok": true, "remoteEntryId": "far-1" }));
    world.work();
    let new = json!({ "tmdbId": 1, "title": "Harbour Lights" });
    let (_, answer) = ada.post("/api/diary", new).await;
    until(&world, "SELECT NOT EXISTS (SELECT 1 FROM diary_syncs)").await;
    assert!(world.stand.calls_to(sync).is_empty());
    // Until they ask for it.
    let which = json!({ "entryId": answer["entry"]["id"] });
    let (status, answer) = ada.post("/api/diary/sync/sync", which).await;
    assert_eq!(
        (status, &answer["entry"]["remoteStatus"]),
        (200, &json!("synced")),
        "{answer}"
    );
    assert_eq!(world.stand.calls_to(sync).len(), 1);
}

#[tokio::test]
async fn without_a_bridge_the_diary_stays_here() {
    let world = World::start().await;
    let [_, _, ben] = world.people().await;
    let (status, answer) = ben.get("/api/diary/sync/status").await;
    assert_eq!((status, code(&answer)), (503, "no_diary_sync"));
    let sign_in = json!({ "username": "b", "password": "b" });
    assert_eq!(ben.post("/api/letterboxd/connect", sign_in).await.0, 503);
    let new = json!({ "tmdbId": 1, "title": "Harbour Lights" });
    let (status, answer) = ben.post("/api/diary", new).await;
    assert_eq!(
        (status, &answer["entry"]["remoteStatus"]),
        (201, &json!("local"))
    );
}

const SYNC: &str = "POST /bridge/internal/letterboxd/sync";
const CONNECT: &str = "POST /bridge/internal/letterboxd/connect";

/// Ada, and one film the other diary did not take.
async fn not_sent(world: &World, status: u16, refusal: Value) -> (crate::world::Browser, String) {
    let [_, ada, _] = world.people().await;
    let on = json!({ "connected": true, "autoLog": true });
    world.stand.answer(STATUS, 200, on);
    world.stand.answer(SYNC, status, refusal);
    world.work();
    let new = json!({ "tmdbId": 1, "title": "Harbour Lights" });
    let (_, answer) = ada.post("/api/diary", new).await;
    (ada, answer["entry"]["id"].as_str().unwrap().to_owned())
}

fn lost() -> Value {
    json!({ "ok": false, "retryable": false, "authLost": true,
        "message": "Reconnect Letterboxd to keep syncing." })
}

#[tokio::test]
async fn films_that_failed_are_sent_once_somebody_connects_again() {
    for path in ["/api/diary/sync/connect", "/api/letterboxd/connect"] {
        let world = synced().await;
        let (ada, _) = not_sent(&world, 409, lost()).await;
        until(&world, "SELECT remote_status = 'failed' FROM diary_entries").await;
        let entry = ada.ok("/api/diary").await["entries"][0].clone();
        assert_eq!(
            entry["remoteError"],
            "Reconnect Letterboxd to keep syncing."
        );
        // One they took out, one already-synced film with a failed edit, and one of somebody else.
        world.run(
            "INSERT INTO diary_entries (id, user_id, tmdb_id, title, watched_date, remote_status,
               remote_error, remote_entry_id, undone_at, created_at, updated_at)
             SELECT v.id, u.id, 2, 'Slow River', '2026-12-01', 'failed', 'No.', v.copy, v.undone, 1, 1
             FROM users u JOIN (SELECT 'undone' AS id, 'Ada' AS name, NULL AS copy, 5 AS undone
               UNION ALL SELECT 'there', 'Ada', 'far-9', NULL
               UNION ALL SELECT 'bens', 'Ben', NULL, NULL) v ON v.name = u.name",
        );

        let sign_in = json!({ "username": "ada", "password": "b" });
        let wrong = json!({ "ok": false, "message": "Wrong password." });
        world.stand.answer(CONNECT, 400, wrong);
        assert_eq!(ada.post(path, sign_in.clone()).await.0, 400);
        // Connected, but they send new films by hand: only the failed edit to an already-synced film goes.
        let sent_edit = json!({ "ok": true, "remoteEntryId": "far-9" });
        world.stand.answer(SYNC, 200, sent_edit);
        let by_hand = json!({ "ok": true, "connected": true, "autoLog": false });
        world.stand.answer(CONNECT, 200, by_hand);
        assert_eq!(ada.post(path, sign_in.clone()).await.0, 200);
        until(
            &world,
            "SELECT remote_status = 'synced' FROM diary_entries WHERE id = 'there'",
        )
        .await;
        // The brand-new failed film still waited because autoLog is false.
        assert_eq!(
            world
                .one::<i64>("SELECT remote_status = 'failed' FROM diary_entries WHERE tmdb_id = 1"),
            1
        );

        let sent = json!({ "ok": true, "remoteEntryId": "far-1" });
        world.stand.answer(SYNC, 200, sent);
        let connected = json!({ "ok": true, "connected": true });
        world.stand.answer(CONNECT, 200, connected);
        let calls = world.stand.calls_to(SYNC).len();
        assert_eq!(ada.post(path, sign_in).await.0, 200);
        until(
            &world,
            "SELECT remote_status = 'synced' FROM diary_entries WHERE tmdb_id = 1",
        )
        .await;
        let entry = ada.ok("/api/diary").await["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["tmdbId"] == 1)
            .unwrap()
            .clone();
        assert_eq!(
            (&entry["remoteStatus"], &entry["remoteError"]),
            (&json!("synced"), &json!(null))
        );
        assert_eq!(world.stand.calls_to(SYNC).len(), calls + 1);
        let others = "SELECT COUNT(*) FROM diary_entries
            WHERE id IN ('undone', 'bens') AND remote_status = 'failed' AND remote_error = 'No.'";
        assert_eq!(world.one::<i64>(others), 2);
    }
}

#[tokio::test]
async fn films_logged_or_edited_while_letterboxd_is_expired_stay_failed_and_send_on_reconnect() {
    for expired_status in ["expired", "reconnect"] {
        let world = synced().await;
        let [_, ada, _] = world.people().await;
        // First, sync one existing film so it has a remote_entry_id.
        world.stand.answer(
            STATUS,
            200,
            json!({ "connected": true, "status": "connected", "autoLog": true }),
        );
        world.stand.answer(
            SYNC,
            200,
            json!({ "ok": true, "remoteEntryId": "far-existing" }),
        );
        world.work();
        let (_, created) = ada
            .post("/api/diary", json!({ "tmdbId": 10, "title": "First Film" }))
            .await;
        let existing_id = created["entry"]["id"].as_str().unwrap().to_owned();
        until(
            &world,
            "SELECT remote_status = 'synced' FROM diary_entries WHERE tmdb_id = 10",
        )
        .await;

        // Now Letterboxd involuntarily expires the connection (status = expired | reconnect, connected = false, autoLog = true).
        world.stand.answer(
            STATUS,
            200,
            json!({ "connected": false, "status": expired_status, "autoLog": true }),
        );
        // 1. Editing the already-synced film while expired must fail cleanly (never silently drop to local).
        let (patch_status, _) = ada
            .patch(
                &format!("/api/diary/{existing_id}"),
                json!({ "rating": 4.5 }),
            )
            .await;
        assert_eq!(patch_status, 200);
        until(
            &world,
            "SELECT remote_status = 'failed' FROM diary_entries WHERE tmdb_id = 10",
        )
        .await;

        // 2. Logging a second film while expired must also fail cleanly (never silently drop to local).
        let (post_status, _) = ada
            .post(
                "/api/diary",
                json!({ "tmdbId": 11, "title": "Second Film" }),
            )
            .await;
        assert_eq!(post_status, 201);
        until(
            &world,
            "SELECT remote_status = 'failed' FROM diary_entries WHERE tmdb_id = 11",
        )
        .await;

        // Reconnect: BOTH the failed edit (tmdb_id = 10) and the failed new entry (tmdb_id = 11) must sync!
        world.stand.answer(
            STATUS,
            200,
            json!({ "connected": true, "status": "connected", "autoLog": true }),
        );
        world.stand.answer(
            SYNC,
            200,
            json!({ "ok": true, "remoteEntryId": "far-reconnected" }),
        );
        world.stand.answer(
            CONNECT,
            200,
            json!({ "ok": true, "connected": true, "status": "connected", "autoLog": true }),
        );
        let (conn_status, _) = ada
            .post(
                "/api/letterboxd/connect",
                json!({ "username": "ada", "password": "secret" }),
            )
            .await;
        assert_eq!(conn_status, 200);
        until(
            &world,
            "SELECT COUNT(*) = 2 FROM diary_entries WHERE tmdb_id IN (10, 11) AND remote_status = 'synced' AND remote_error IS NULL",
        )
        .await;
    }
}

#[tokio::test]
async fn a_film_that_waited_out_an_outage_can_be_sent_by_hand() {
    let away = json!({ "ok": false, "retryable": true, "message": "Unavailable." });
    let world = synced().await;
    let (ada, id) = not_sent(&world, 502, away).await;
    until(
        &world,
        "SELECT EXISTS (SELECT 1 FROM diary_syncs WHERE attempts = 1)",
    )
    .await;
    // The other tries, without the hours between them.
    world.run("UPDATE diary_syncs SET attempts = 7, next_attempt_at = 0");
    world.app.finishes.notify_waiters();
    until(&world, "SELECT remote_status = 'failed' FROM diary_entries").await;
    assert_eq!(world.one::<i64>(WAITING), 0);
    let entry = ada.ok("/api/diary").await["entries"][0].clone();
    assert_eq!(entry["remoteError"], "Letterboxd could not be reached.");

    let which = json!({ "entryId": id });
    let sent = json!({ "ok": true, "remoteEntryId": "far-1" });
    world.stand.answer(SYNC, 200, sent);
    let (status, answer) = ada.post("/api/diary/sync/sync", which).await;
    assert_eq!((status, &answer["ok"]), (200, &json!(true)), "{answer}");
    assert_eq!(
        (
            &answer["entry"]["remoteStatus"],
            &answer["entry"]["remoteError"]
        ),
        (&json!("synced"), &json!(null))
    );
    assert_eq!(world.one::<String>(COPIES), "far-1/synced/");
}

#[tokio::test]
async fn asking_while_signed_out_does_not_forget_the_film() {
    let world = synced().await;
    let (ada, id) = not_sent(&world, 409, lost()).await;
    until(&world, "SELECT remote_status = 'failed' FROM diary_entries").await;
    let out = json!({ "connected": false, "status": "expired", "autoLog": true });
    world.stand.answer(STATUS, 200, out);
    let (status, answer) = ada
        .post("/api/diary/sync/sync", json!({ "entryId": id }))
        .await;
    assert_eq!((status, &answer["ok"]), (200, &json!(false)));
    assert_eq!(
        (
            &answer["entry"]["remoteStatus"],
            &answer["entry"]["remoteError"]
        ),
        (
            &json!("failed"),
            &json!("Connect Letterboxd again to send this film.")
        )
    );

    let on = json!({ "connected": true, "autoLog": true });
    world.stand.answer(STATUS, 200, on.clone());
    world.stand.answer(CONNECT, 200, on);
    let sent = json!({ "ok": true, "remoteEntryId": "far-1" });
    world.stand.answer(SYNC, 200, sent);
    let sign_in = json!({ "username": "ada", "password": "b" });
    assert_eq!(ada.post("/api/letterboxd/connect", sign_in).await.0, 200);
    until(&world, "SELECT remote_status = 'synced' FROM diary_entries").await;
}

#[tokio::test]
async fn clearing_a_published_review_retries_null_until_acknowledged() {
    let world = synced().await;
    let (ada, id) = copied(&world).await;
    let path = format!("/api/diary/{id}");
    let sync = "POST /bridge/internal/letterboxd/sync";
    let send = async || {
        ada.post("/api/letterboxd/sync", json!({"entryId":id}))
            .await
            .1
    };
    let accepted = json!({"ok":true, "remoteEntryId":"far-1"});
    world.stand.answer(sync, 200, accepted.clone());
    assert_eq!(
        ada.patch(&path, json!({"reviewText":"Fine.", "publishReview":true}))
            .await
            .0,
        200
    );
    assert_eq!(send().await["ok"], true);
    assert_eq!(ada.patch(&path, json!({"reviewText":null})).await.0, 200);
    world.stand.answer(sync, 503, json!({}));
    assert_eq!(send().await["ok"], false);
    assert_eq!(world.one::<i64>(WAITING), 1);
    assert_eq!(
        world.one::<String>("SELECT review_intent FROM diary_entries"),
        "withdraw"
    );
    assert_eq!(
        ada.patch(&path, json!({"reviewText":"Private draft"}))
            .await
            .0,
        200
    );
    world.stand.answer(sync, 200, accepted);
    assert_eq!(send().await["ok"], true);
    assert_eq!(send().await["ok"], true);
    let sent = world.stand.calls_to(sync);
    assert_eq!(sent.len(), 4);
    assert!(sent.iter().all(|call| call.body["entry"]["entryId"] == id));
    assert_eq!(sent[0].body["entry"]["review"], "Fine.");
    for call in &sent[1..3] {
        assert_eq!(call.body["entry"].get("review"), Some(&Value::Null));
    }
    assert!(sent[3].body["entry"].get("review").is_none());
}

#[tokio::test]
async fn export_keeps_every_entry_in_stable_order_across_page_boundaries() {
    let world = World::start().await;
    let [_, ada, _] = world.people().await;
    world.run("WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i+1 FROM n WHERE i<20001)
        INSERT INTO diary_entries (id,user_id,tmdb_id,title,watched_date,created_at,updated_at)
        SELECT printf('%05d',i),u.id,i,'Film '||i,'2026-01-01',1,1 FROM n,users u WHERE u.name='Ada'");
    let csv = ada
        .request(Method::GET, "/api/diary/export.csv")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(csv.lines().count(), 20002);
    for (i, line) in csv.lines().skip(1).enumerate() {
        assert_eq!(line.split(',').nth(1).unwrap(), format!("Film {}", i + 1));
    }
}

#[tokio::test]
async fn a_stalled_bridge_does_not_delay_a_local_finish() {
    let world = synced().await;
    let [_, ada, _] = world.people().await;
    world.stand.add([film("one", "Harbour Lights", 1, 1)]);
    world
        .stand
        .answer(STATUS, 200, json!({"connected":true,"autoLog":true}));
    let wait = std::sync::Arc::new(tokio::sync::Notify::new());
    *world.stand.hold_sync.lock().unwrap() = Some(wait.clone());
    world.work();
    assert_eq!(
        ada.post("/api/diary", json!({"tmdbId":2,"title":"A film"}))
            .await
            .0,
        201
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while world.stand.hold_sync.lock().unwrap().is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let lease = world.watching("Ada", "one");
    world.elapsed(&lease, 119);
    assert_eq!(progress(&ada, &lease, 119).await.0, 204);
    until(
        &world,
        "SELECT EXISTS(SELECT 1 FROM diary_entries WHERE tmdb_id=1)",
    )
    .await;
    wait.notify_one();
}
