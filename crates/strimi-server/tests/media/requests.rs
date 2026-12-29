use serde_json::{Value, json};
use strimi_server::{diary::write_down, requests::tell_arrivals};

use crate::world::{ADA, HOUR, Place, World, code, each, film};

fn detail(id: i64, day: &str) -> Value {
    json!({ "id": id, "title": format!("Film {id}"), "releaseDate": day })
}

/// A world that knows films 1 to 20, all of them out.
async fn world() -> World {
    let world = World::full().await;
    for id in 1..=20 {
        let path = format!("GET /seerr/api/v1/movie/{id}");
        world.stand.answer(&path, 200, detail(id, "2024-05-01"));
    }
    world
        .stand
        .answer("POST /seerr/api/v1/request", 201, json!({}));
    world
}

fn ask(id: i64) -> Value {
    json!({ "mediaType": "movie", "tmdbId": id })
}

#[tokio::test]
async fn five_unwatched_titles_are_enough_for_a_friend() {
    let world = world().await;
    let [timi, ada, _] = world.people().await;
    for id in 1..=5 {
        let (status, answer) = ada.post("/api/requests", ask(id)).await;
        assert_eq!(
            (status, &answer["phase"]),
            (201, &json!("searching")),
            "{answer}"
        );
    }
    assert_eq!(world.stand.calls_to("GET /jf/Items").len(), 5);
    world
        .stand
        .answer("GET /jf/UserItems/Resume", 503, json!({}));
    assert!(ada.post("/api/requests", ask(6)).await.0 >= 500);
    world.stand.answer_as_usual("GET /jf/UserItems/Resume");
    let sent = &world.stand.calls_to("POST /seerr/api/v1/request")[0].body;
    assert_eq!(
        *sent,
        json!({ "mediaType": "movie", "mediaId": 1, "is4k": false })
    );

    let (status, answer) = ada.post("/api/requests", ask(6)).await;
    assert_eq!((status, &answer["code"]), (409, &json!("unwatched_limit")));
    assert_eq!(answer["limit"], 5);
    let message = answer["message"].as_str().unwrap();
    assert!(
        message.contains('5') && !message.contains("tmdb"),
        "{message}"
    );
    assert_eq!(answer["error"]["message"], message);
    assert_eq!(world.stand.calls_to("POST /seerr/api/v1/request").len(), 5);
    // One of the five again takes no more room.
    assert_ne!(ada.post("/api/requests", ask(5)).await.0, 409);
    // The owner may ask for as many as they like.
    for id in 11..=17 {
        assert_eq!(timi.post("/api/requests", ask(id)).await.0, 201);
    }
    let activity = ada.ok("/api/requests/activity").await;
    assert_eq!(
        (&activity["unwatchedCount"], &activity["unwatchedLimit"]),
        (&json!(5), &json!(5))
    );
    assert_eq!(activity["items"].as_array().unwrap().len(), 12);
    assert!(!activity.to_string().contains("addedBy"));
    let owners = timi.ok("/api/requests/activity").await;
    assert!(owners["items"].to_string().contains("\"addedBy\":\"Ada\""));

    // Beginning one makes room, and clearing it afterwards does not take that back.
    world.stand.add([film("one", "Film 1", 1, 1)]);
    let begun = Place {
        ticks: HOUR,
        at: Some("2026-12-10T10:00:00Z"),
        ..Place::default()
    };
    world.stand.place(ADA, "one", begun);
    world.app.caches.shelves.clear();
    let (status, _) = ada
        .post("/api/me/continue-watching/one/remove", json!({}))
        .await;
    assert_eq!(status, 200);
    assert_eq!(world.stand.ticks(ADA, "one"), 0);
    let count = ada.ok("/api/requests/activity").await["unwatchedCount"].clone();
    assert_eq!(count, 4);
    assert_eq!(ada.post("/api/requests", ask(6)).await.0, 201);
    assert_eq!(ada.post("/api/requests", ask(7)).await.0, 409);
}

#[tokio::test]
async fn what_is_not_out_yet_or_gone_takes_no_room() {
    let world = world().await;
    let [_, ada, _] = world.people().await;
    let later = "GET /seerr/api/v1/movie/9";
    world.stand.answer(later, 200, detail(9, "2099-01-01"));
    let (status, answer) = ada.post("/api/requests", ask(9)).await;
    assert_eq!((status, &answer["phase"]), (201, &json!("upcoming")));
    for id in 1..=4 {
        world.asked("Ada", "movie", id, 30);
    }
    // Was here, was told, and has been deleted since.
    world.asked("Ada", "movie", 5, 30);
    world.run(
        "INSERT INTO wishes (user_id, media_type, tmdb_id, created_at, done_at)
         SELECT id, 'movie', 5, 1, 2 FROM users WHERE name = 'Ada'",
    );
    let activity = ada.ok("/api/requests/activity").await;
    assert_eq!(activity["unwatchedCount"], 4);
    let row = |id: i64| {
        let rows = activity["items"].as_array().unwrap();
        rows.iter().find(|row| row["tmdbId"] == id).cloned()
    };
    let upcoming = row(9).unwrap();
    assert_eq!(
        (&upcoming["phase"], &upcoming["message"]),
        (&json!("upcoming"), &json!("Not out yet"))
    );
    assert_eq!(row(5), None);
    assert_eq!(ada.post("/api/requests", ask(6)).await.0, 201);
    let retry = ada.post("/api/requests/retry", ask(9)).await;
    assert_eq!(retry.0, 409, "{}", retry.1);
}

#[tokio::test]
async fn a_request_can_be_followed_to_the_end() {
    let world = world().await;
    let [_, ada, _] = world.people().await;
    world.asked("Ada", "movie", 1, 600);
    let raw = |has_file: bool| {
        json!([{ "id": 70, "tmdbId": 1, "title": "Film 1", "hasFile": has_file,
            "isAvailable": true }])
    };
    let state = async || {
        world.app.forget_board();
        world.app.caches.shelves.clear();
        let hub = ada.ok("/api/catalog/movie/1").await;
        hub["request"].clone()
    };
    // The other program has it among its orders, so it is not forgotten.
    let orders = json!({ "results": [{ "id": 5, "status": 2, "type": "movie", "is4k": false,
        "createdAt": "2026-12-01T10:00:00.000Z", "media": { "tmdbId": 1, "status": 3 },
        "requestedBy": { "id": 1 } }], "pageInfo": { "results": 1 } });
    world.stand.answer("GET /seerr/api/v1/request", 200, orders);
    world
        .stand
        .answer("GET /radarr/api/v3/movie", 200, raw(false));
    let request = state().await;
    assert_eq!(
        (&request["phase"], &request["message"]),
        (&json!("waiting"), &json!("Not found yet"))
    );
    assert_eq!(
        (&request["canRetry"], &request["canCancel"]),
        (&json!(true), &json!(true))
    );

    let queue = |state: &str, status: &str| {
        json!({ "records": [{ "id": 700, "movieId": 70, "size": 1000.0, "sizeleft": 250.0,
            "status": "downloading", "trackedDownloadState": state,
            "trackedDownloadStatus": status, "timeleft": "00:10:00" }] })
    };
    let place = "GET /radarr/api/v3/queue";
    world.stand.answer(place, 200, queue("downloading", "ok"));
    let request = state().await;
    assert_eq!(
        (&request["phase"], &request["progress"]),
        (&json!("downloading"), &json!(75))
    );
    assert!((598..=600).contains(&request["secondsLeft"].as_i64().unwrap()));
    assert_eq!(request["canRetry"], false);
    world
        .stand
        .answer(place, 200, queue("importBlocked", "warning"));
    assert_eq!(state().await["phase"], "stuck");
    world.stand.answer(place, 200, json!({ "records": [] }));

    world
        .stand
        .answer("GET /radarr/api/v3/movie", 200, raw(true));
    world.stand.add([film("one", "Film 1", 1, 1)]);
    let request = state().await;
    assert_eq!(
        (&request["phase"], &request["canCancel"]),
        (&json!("ready"), &json!(false))
    );
    let (status, answer) = ada.post("/api/requests/cancel", ask(1)).await;
    assert_eq!(status, 409, "{answer}");
    let (status, answer) = ada.post("/api/requests", ask(1)).await;
    assert_eq!((status, &answer["phase"]), (200, &json!("ready")));
}

#[tokio::test]
async fn looking_again_is_for_what_is_missing_and_not_too_often() {
    let world = world().await;
    let [_, ada, _] = world.people().await;
    let orders = json!({ "results": [{ "id": 5, "status": 2, "type": "tv", "is4k": false,
        "createdAt": "2026-12-01T10:00:00.000Z", "media": { "tmdbId": 4, "status": 3 },
        "seasons": [{ "seasonNumber": 2 }, { "seasonNumber": 3 }],
        "requestedBy": { "id": 1 } }], "pageInfo": { "results": 1 } });
    world.stand.answer("GET /seerr/api/v1/request", 200, orders);
    let season = |number: i64, done: i64| {
        json!({ "seasonNumber": number, "monitored": true, "statistics": {
            "episodeFileCount": done, "episodeCount": 8, "totalEpisodeCount": 8 } })
    };
    let shows = json!([{ "id": 9, "tmdbId": 4, "title": "Long Road",
        "seasons": [season(1, 0), season(2, 0), season(3, 8)] }]);
    world.stand.answer("GET /sonarr/api/v3/series", 200, shows);
    let show = json!({ "id": 4, "name": "Long Road", "firstAirDate": "2025-03-01" });
    world.stand.answer("GET /seerr/api/v1/tv/4", 200, show);
    world.asked("Ada", "tv", 4, 600);

    let body = json!({ "mediaType": "tv", "tmdbId": 4 });
    let (status, answer) = ada.post("/api/requests/retry", body.clone()).await;
    assert_eq!(
        (status, &answer["phase"]),
        (200, &json!("searching")),
        "{answer}"
    );
    let looked = world.stand.calls_to("POST /sonarr/api/v3/command");
    let wanted = json!({ "name": "SeasonSearch", "seriesId": 9, "seasonNumber": 2 });
    assert_eq!(
        looked.len(),
        1,
        "season 1 was never asked for, and 3 is here"
    );
    assert_eq!(looked[0].body, wanted);
    let (status, _) = ada.post("/api/requests/retry", body).await;
    assert_eq!(status, 429);
    let (status, answer) = ada.post("/api/requests/retry", ask(3)).await;
    assert_eq!(status, 404, "{answer}");
}

#[tokio::test]
async fn only_what_nobody_else_wants_can_be_cancelled() {
    let world = world().await;
    let [_, ada, ben] = world.people().await;
    let info = json!({ "id": 1, "title": "Film 1", "mediaInfo": { "id": 77, "status": 3 } });
    world.stand.answer("GET /seerr/api/v1/movie/1", 200, info);
    world
        .stand
        .answer("DELETE /seerr/api/v1/media/77", 204, json!(null));
    let raw = json!([{ "id": 70, "tmdbId": 1, "title": "Film 1", "hasFile": false }]);
    world.stand.answer("GET /radarr/api/v3/movie", 200, raw);
    world
        .stand
        .answer("DELETE /radarr/api/v3/movie/70", 200, json!({}));
    world.asked("Ada", "movie", 1, 30);
    assert_eq!(ben.post("/api/requests/cancel", ask(1)).await.0, 403);
    world.asked("Ben", "movie", 1, 30);
    assert_eq!(
        ben.post("/api/requests/cancel", ask(1)).await.1["withdrawn"],
        true
    );
    assert!(
        world
            .stand
            .calls_to("DELETE /radarr/api/v3/movie/70")
            .is_empty()
    );
    let (status, answer) = ada.post("/api/requests/cancel", ask(1)).await;
    assert_eq!((status, &answer["ok"]), (200, &json!(true)), "{answer}");
    assert_eq!(
        world.stand.calls_to("DELETE /radarr/api/v3/movie/70").len(),
        1
    );
    assert_eq!(
        world.stand.calls_to("DELETE /seerr/api/v1/media/77").len(),
        1
    );
    assert_eq!(
        world.one::<i64>("SELECT COUNT(*) FROM external_requesters"),
        0
    );
    assert_eq!(ada.post("/api/requests/cancel", ask(1)).await.0, 404);
}

#[tokio::test]
async fn people_hear_when_what_they_wished_for_is_ready() {
    let world = world().await;
    let [_, ada, ben] = world.people().await;
    let notify = |enabled: bool| json!({ "mediaType": "movie", "tmdbId": 1, "enabled": enabled });
    assert_eq!(ben.post("/api/requests/notify", notify(true)).await.0, 200);
    assert_eq!(ada.post("/api/requests/notify", notify(true)).await.0, 200);
    let wished = ada.ok("/api/catalog/movie/1").await["request"]["wished"].clone();
    assert_eq!(wished, true);
    assert_eq!(ben.post("/api/requests/notify", notify(false)).await.0, 200);
    assert_eq!(tell_arrivals(&world.app).await.unwrap(), 0);
    world.stand.add([film("one", "Film 1", 1, 1)]);
    world.app.caches.shelves.clear();
    assert_eq!(tell_arrivals(&world.app).await.unwrap(), 1);
    assert_eq!(
        tell_arrivals(&world.app).await.unwrap(),
        0,
        "once is enough"
    );
    let wished = ada.ok("/api/catalog/movie/1").await["request"]["wished"].clone();
    assert_eq!(wished, false);
}

#[tokio::test]
async fn without_another_program_a_request_is_a_wish() {
    let world = World::start().await;
    let [_, ada, _] = world.people().await;
    let (status, answer) = ada.post("/api/requests", ask(1)).await;
    assert_eq!(
        (status, &answer["phase"]),
        (201, &json!("waiting")),
        "{answer}"
    );
    assert_eq!(world.one::<i64>("SELECT COUNT(*) FROM wishes"), 1);
    let activity = ada.ok("/api/requests/activity").await;
    assert_eq!(each(&activity["items"], "tmdbId"), [1]);
    let seasons = json!({ "mediaType": "movie", "tmdbId": 1, "seasons": [1] });
    assert_eq!(ada.post("/api/requests", seasons).await.0, 400);
    let (status, answer) = ada.post("/api/requests/cancel", ask(1)).await;
    assert_eq!((status, code(&answer)), (200, ""));
}

#[tokio::test]
async fn saying_a_film_was_seen_does_not_make_room() {
    let world = world().await;
    let [_, ada, _] = world.people().await;
    for id in 1..=5 {
        assert_eq!(ada.post("/api/requests", ask(id)).await.0, 201);
    }
    let seen = json!({ "tmdbId": 1, "title": "Film 1" });
    assert_eq!(ada.post("/api/diary", seen).await.0, 201);
    let count = async || ada.ok("/api/requests/activity").await["unwatchedCount"].clone();
    assert_eq!(count().await, 5);
    let (status, answer) = ada.post("/api/requests", ask(6)).await;
    assert_eq!((status, &answer["code"]), (409, &json!("unwatched_limit")));

    // Playing it to the end here does, also once the place in it is forgotten.
    world.stand.add([film("one", "Film 1", 1, 1)]);
    world.app.caches.shelves.clear();
    let lease = world.watching("Ada", "one");
    world.elapsed(&lease, 119);
    let end = json!({ "leaseId": lease, "generation": 1, "title": "Film 1",
        "positionMs": 119 * 60_000, "durationMs": 120 * 60_000 });
    assert_eq!(ada.post("/api/watch/progress", end).await.0, 204);
    write_down(&world.app).await.unwrap();
    world.run("DELETE FROM watch_progress");
    assert_eq!(count().await, 4);
    assert_eq!(ada.post("/api/requests", ask(6)).await.0, 201);
}

#[tokio::test]
async fn partial_reads_cannot_authorize_a_cancellation() {
    let world = world().await;
    let [_, ada, _] = world.people().await;
    world.asked("Ada", "movie", 1, 30);
    for (path, answer) in [
        ("GET /jf/Items", json!({"Items":[],"TotalRecordCount":1})),
        (
            "GET /seerr/api/v1/request",
            json!({"results":[],"pageInfo":{"results":1}}),
        ),
        (
            "GET /radarr/api/v3/queue",
            json!({"records":[],"totalRecords":1}),
        ),
    ] {
        world.stand.answer(path, 200, answer);
        let (status, body) = ada.post("/api/requests/cancel", ask(1)).await;
        assert!(status >= 500, "{path} {status} {body}");
        assert_eq!(
            world.one::<i64>("SELECT COUNT(*) FROM external_requesters"),
            1
        );
        world.stand.answer_as_usual(path);
        if path.contains("seerr") {
            world
                .stand
                .answer(path, 200, json!({"results":[],"pageInfo":{"results":0}}));
        }
    }
}

#[tokio::test]
async fn an_accepted_request_without_a_reply_keeps_its_requester() {
    let world = world().await;
    let [owner, ada, _] = world.people().await;
    let post = "POST /seerr/api/v1/request";
    world.stand.answer(post, 503, json!({}));
    assert!(ada.post("/api/requests", ask(1)).await.0 >= 500);
    for table in ["pending_requests", "external_requesters", "wishes"] {
        assert_eq!(
            world.one::<i64>(&format!("SELECT COUNT(*) FROM {table}")),
            1
        );
    }
    let order = json!({"id":9,"status":2,"type":"movie","media":{"tmdbId":1,"status":3},"requestedBy":{"id":1}});
    world.stand.answer(
        "GET /seerr/api/v1/request",
        200,
        json!({"results":[order],"pageInfo":{"results":1}}),
    );
    assert_eq!(ada.post("/api/requests", ask(1)).await.0, 201);
    assert_eq!(world.stand.calls_to(post).len(), 1);
    assert_eq!(world.one::<i64>("SELECT COUNT(*) FROM pending_requests"), 0);
    let activity = owner.ok("/api/requests/activity").await;
    assert!(
        activity["items"][0]["addedBy"]
            .as_str()
            .unwrap()
            .contains("Ada")
    );
}

#[tokio::test]
async fn an_unavailable_shelf_does_not_block_another_viewers_arrival() {
    let world = world().await;
    let [_, ada, ben] = world.people().await;
    for viewer in [&ada, &ben] {
        let wish = json!({"mediaType":"movie","tmdbId":1,"enabled":true});
        assert_eq!(viewer.post("/api/requests/notify", wish).await.0, 200);
    }
    world.stand.add([film("one", "Film 1", 1, 1)]);
    let broken = format!("GET /jf/Items?userId={ADA}");
    world.stand.answer(&broken, 503, json!({}));
    assert_eq!(tell_arrivals(&world.app).await.unwrap(), 1);
    assert_eq!(
        world.one::<String>(
            "SELECT name FROM users JOIN wishes ON users.id=wishes.user_id WHERE done_at IS NULL"
        ),
        "Ada"
    );
    world.stand.answer_as_usual(&broken);
    assert_eq!(tell_arrivals(&world.app).await.unwrap(), 1);
}

#[tokio::test]
async fn an_import_on_queue_page_two_prevents_cancellation() {
    let world = world().await;
    let [_, ada, _] = world.people().await;
    world.asked("Ada", "movie", 1, 10);
    world.stand.answer(
        "GET /radarr/api/v3/movie",
        200,
        json!([{"id":70,"tmdbId":1,"hasFile":false}]),
    );
    let queue = "GET /radarr/api/v3/queue";
    for (page, movie) in [(1, 71), (2, 70)] {
        world.stand.answer(&format!("{queue}?page={page}"),200,json!({
            "page":page,"totalRecords":2,"records":[{"id":page,"movieId":movie,"trackedDownloadState":"importing"}]
        }));
    }
    assert_eq!(ada.post("/api/requests/cancel", ask(1)).await.0, 409);
    assert!(
        world
            .stand
            .calls_to("DELETE /radarr/api/v3/movie/70")
            .is_empty()
    );
    assert_eq!(
        world.one::<i64>("SELECT COUNT(*) FROM external_requesters"),
        1
    );
}
