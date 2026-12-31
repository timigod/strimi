use serde_json::{Value, json};

use crate::world::{ADA, BEN, HOUR, Place, TIMI, World, code, each, film, show};

fn sonarr_show(id: i64, tmdb_id: i64, done: i64, out: i64) -> Value {
    json!({ "id": id, "tmdbId": tmdb_id, "title": "Long Road", "seasons": [
        { "seasonNumber": 1, "monitored": true, "statistics": {
            "episodeFileCount": done, "episodeCount": out, "totalEpisodeCount": out } } ] })
}

#[tokio::test]
async fn the_first_page_begins_with_what_somebody_asked_for() {
    let world = World::full().await;
    world.stand.add([
        film("old", "Old Film", 1, 1),
        film("new", "New Film", 2, 20),
        film("ours", "Our Film", 3, 5),
    ]);
    world.stand.add(show("road", "Long Road", 4, 10, 2));
    // Known already, and nothing of it is here yet.
    world.stand.add(show("empty", "Empty Show", 5, 28, 0));
    let shows = json!([sonarr_show(9, 4, 2, 8)]);
    world.stand.answer("GET /sonarr/api/v3/series", 200, shows);
    let ratings = json!({ "complete": true, "ratings": {
        "movie:2": { "metacritic": 80, "rottenTomatoes": 90 } } });
    let batch = "POST /bridge/internal/ratings/batch";
    world.stand.answer(batch, 200, ratings);
    let [timi, ada, ben] = world.people().await;
    world.asked("Ada", "movie", 3, 60);
    world.asked("Ben", "movie", 3, 30);
    world.asked("Ben", "tv", 4, 30);

    let home = ada.ok("/api/home").await;
    assert_eq!(
        each(&home["hero"], "itemId"),
        ["ours", "new", "road", "old"]
    );
    let first = &home["hero"][0];
    assert_eq!(
        first["backdropUrl"],
        "/api/library/image/ours?kind=Backdrop&w=1920"
    );
    assert_eq!(
        (
            &first["title"],
            &first["year"],
            &first["overview"],
            &first["mediaType"],
            &first["tmdbId"]
        ),
        (
            &json!("Our Film"),
            &json!(2024),
            &json!("About Our Film."),
            &json!("movie"),
            &json!(3)
        )
    );
    assert_eq!(first["addedByYou"], true);
    assert_eq!(home["hero"][1]["ratings"]["score"], 84);
    assert_eq!(
        each(&home["recentlyAdded"], "itemId"),
        ["ours", "new", "road", "old"]
    );
    let road = &home["recentlyAdded"][2];
    assert_eq!(
        (
            &road["readyEpisodes"],
            &road["totalEpisodes"],
            &road["partial"]
        ),
        (&json!(2), &json!(8), &json!(true)),
        "two episodes are enough to begin with"
    );

    // Who asked is for the owner alone, whatever else a friend may do here.
    assert!(!home.to_string().contains("addedBy\""));
    assert!(!home.to_string().contains("Ben"));
    world.run("UPDATE users SET is_admin = 1 WHERE name = 'Ben'");
    let theirs = ben.ok("/api/home").await;
    assert_eq!(each(&theirs["hero"], "itemId")[..2], ["road", "ours"]);
    assert!(!theirs.to_string().contains("addedBy\""));
    let owners = timi.ok("/api/home").await;
    assert_eq!(
        each(&owners["hero"], "itemId"),
        ["new", "road", "ours", "old"]
    );
    assert_eq!(owners["hero"][2]["addedBy"], "Ada, Ben");
    assert_eq!(owners["hero"][1]["addedBy"], "Ben");
    assert_eq!(owners["hero"][0].get("addedBy"), None);

    let asked = &world.stand.calls_to(batch)[0];
    assert_eq!(
        asked.headers["x-strimi-bridge-secret"],
        crate::world::SECRET
    );
    assert!(asked.body["budgetMs"].as_i64().unwrap() > 0);
}

#[tokio::test]
async fn it_goes_on_where_somebody_stopped() {
    let world = World::start().await;
    world.stand.add([film("one", "One", 1, 1)]);
    world.stand.add(show("road", "Long Road", 4, 2, 3));
    world.stand.add(show("hill", "High Hill", 6, 3, 2));
    let half = |at| Place {
        ticks: HOUR / 2,
        played: false,
        at: Some(at),
    };
    let done = Place {
        played: true,
        ..Place::default()
    };
    world.stand.place(ADA, "one", half("2026-12-10T10:00:00Z"));
    world
        .stand
        .place(ADA, "road-e1", half("2026-12-11T10:00:00Z"));
    world
        .stand
        .place(ADA, "road-e2", half("2026-12-12T10:00:00Z"));
    world.stand.place(ADA, "hill-e1", done);
    let [_, ada, ben] = world.people().await;

    let home = ada.ok("/api/home").await;
    let resume = &home["continueWatching"];
    assert_eq!(
        each(resume, "itemId"),
        ["road-e2", "one"],
        "one card for a show"
    );
    let card = &resume[0];
    assert_eq!(
        (&card["title"], &card["label"]),
        (&json!("Long Road"), &json!("S1 E2"))
    );
    assert_eq!(
        (&card["mediaType"], &card["tmdbId"]),
        (&json!("tv"), &json!(4))
    );
    assert_eq!(
        (&card["resumeMs"], &card["durationMs"]),
        (&json!(1_800_000), &json!(3_600_000))
    );
    assert_eq!(card["progress"], 50);
    assert_eq!(
        card["imageUrl"],
        "/api/library/image/road?kind=Backdrop&w=640"
    );
    assert_eq!(
        resume[1]["imageUrl"],
        "/api/library/image/one?kind=Backdrop&w=640"
    );
    assert_eq!(resume[1]["progress"], 25);
    assert_eq!(each(&home["nextUp"], "itemId"), ["hill-e2"]);
    assert_eq!(home["nextUp"][0]["label"], "S1 E2");

    let theirs = ben.ok("/api/home").await;
    assert_eq!(theirs["continueWatching"], json!([]));
    assert_eq!(theirs["nextUp"], json!([]));
    // A page without the next episodes is still a page.
    world.stand.answer("GET /jf/Shows/NextUp", 500, json!({}));
    assert_eq!(ada.ok("/api/home").await["nextUp"], json!([]));
}

#[tokio::test]
async fn somebody_without_an_account_keeps_their_place_here() {
    let world = World::start().await;
    world
        .stand
        .add([film("one", "One", 1, 1), film("two", "Two", 2, 2)]);
    let _owner = world.person("Timi", Some(TIMI)).await;
    let kit = world.person("Kit", None).await;
    world.run(
        "INSERT INTO watch_progress (user_id, item_id, title, position_ms, duration_ms, updated_at)
           SELECT id, 'one', 'One', 600000, 7200000, 5 FROM users WHERE name = 'Kit';
         INSERT INTO watch_progress (user_id, item_id, title, position_ms, duration_ms, updated_at)
           SELECT id, 'two', 'Two', 7100000, 7200000, 6 FROM users WHERE name = 'Kit';",
    );
    let home = kit.ok("/api/home").await;
    assert_eq!(each(&home["continueWatching"], "itemId"), ["one"]);
    assert_eq!(home["continueWatching"][0]["resumeMs"], 600_000);

    let path = "/api/me/continue-watching/one/remove";
    let (status, answer) = kit.post(path, json!({})).await;
    assert_eq!((status, &answer["removed"]), (200, &json!(1)), "{answer}");
    assert_eq!(kit.ok("/api/home").await["continueWatching"], json!([]));
    let undo = json!({ "operationId": answer["operationId"] });
    let (_, answer) = kit.post("/api/me/continue-watching/undo", undo).await;
    assert_eq!(answer["restored"], 1);
    let home = kit.ok("/api/home").await;
    assert_eq!(home["continueWatching"][0]["resumeMs"], 600_000);
    // The media server never hears about somebody it does not know.
    assert!(
        world
            .stand
            .calls_to("POST /jf/UserItems/one/UserData")
            .is_empty()
    );
}

#[tokio::test]
async fn a_show_has_seasons_and_episodes() {
    let world = World::full().await;
    world.stand.add(show("road", "Long Road", 4, 2, 3));
    let shows = json!([sonarr_show(9, 4, 3, 8)]);
    world.stand.answer("GET /sonarr/api/v3/series", 200, shows);
    let watched = Place {
        played: true,
        ..Place::default()
    };
    world.stand.place(BEN, "road-e1", watched);
    let half = Place {
        ticks: HOUR / 4,
        at: Some("2026-12-10T10:00:00Z"),
        ..Place::default()
    };
    world.stand.place(BEN, "road-e2", half);
    let [_, _, ben] = world.people().await;

    let answer = ben.ok("/api/library/shows/road/seasons").await;
    let season = &answer["seasons"][0];
    assert_eq!(
        (&season["seasonNumber"], &season["name"]),
        (&json!(1), &json!("Season 1"))
    );
    assert_eq!(
        (&season["episodeCount"], &season["availableCount"]),
        (&json!(8), &json!(3))
    );
    assert_eq!(
        season["posterUrl"],
        "/api/library/image/road?kind=Primary&w=342"
    );

    let answer = ben.ok("/api/library/shows/road/seasons/1").await;
    let episodes = &answer["episodes"];
    assert_eq!(each(episodes, "itemId"), ["road-e1", "road-e2", "road-e3"]);
    assert_eq!(each(episodes, "played"), [true, false, false]);
    assert_eq!(each(episodes, "positionMs"), [0, 900_000, 0]);
    let first = &episodes[0];
    assert_eq!(
        (&first["episodeNumber"], &first["name"]),
        (&json!(1), &json!("Part 1"))
    );
    assert_eq!(
        (&first["durationMs"], &first["overview"]),
        (&json!(3_600_000), &json!("It goes on."))
    );
    assert_eq!(
        first["stillUrl"],
        "/api/library/image/road-e1?kind=Primary&w=640"
    );
    assert_eq!(first["airedAt"], "2025-03-01T00:00:00.0000000Z");
    assert_eq!(
        ben.ok("/api/library/shows/road/seasons/2").await["episodes"],
        json!([])
    );
    assert_eq!(ben.get("/api/library/shows/road/seasons/x").await.0, 400);
    assert_eq!(ben.get("/api/library/shows/..%2Fx/seasons").await.0, 400);
}

#[tokio::test]
async fn a_show_goes_on_with_the_episode_that_was_begun() {
    let world = World::start().await;
    world.stand.add(show("road", "Long Road", 4, 2, 4));
    world.stand.add(show("other", "Other Road", 5, 1, 2));
    let [_, ada, ben] = world.people().await;
    let next = "/api/library/shows/road/next";
    assert_eq!(ada.ok(next).await["itemId"], "road-e1");

    let begun = |at| Place {
        ticks: HOUR / 4,
        at: Some(at),
        ..Place::default()
    };
    world
        .stand
        .place(ADA, "road-e2", begun("2026-12-09T10:00:00Z"));
    world
        .stand
        .place(ADA, "road-e3", begun("2026-12-10T10:00:00Z"));
    world
        .stand
        .place(ADA, "other-e2", begun("2026-12-11T10:00:00Z"));
    assert_eq!(ada.ok(next).await["itemId"], "road-e3", "the last begun");
    assert_eq!(ben.ok(next).await["itemId"], "road-e1", "not anybody's");

    // One that was seen before and opened again is not where they are.
    let again = Place {
        played: true,
        ..begun("2026-12-12T10:00:00Z")
    };
    world.stand.place(ADA, "road-e3", again);
    assert_eq!(ada.ok(next).await["itemId"], "road-e2");
    assert_eq!(ada.get("/api/library/shows/..%2Fx/next").await.0, 400);
}

#[tokio::test]
async fn only_the_owner_removes_a_title_everywhere() {
    let world = World::full().await;
    let stand = &world.stand;
    stand.add([
        film("gone", "Gone Film", 7, 1),
        film("stays", "Stays", 8, 2),
    ]);
    let raw = json!([{ "id": 70, "tmdbId": 7, "title": "Gone Film", "hasFile": true }]);
    stand.answer("GET /radarr/api/v3/movie", 200, raw);
    stand.answer("DELETE /radarr/api/v3/movie/70", 200, json!({}));
    let info = json!({ "id": 7, "mediaInfo": { "id": 77, "status": 5 } });
    stand.answer("GET /seerr/api/v1/movie/7", 200, info);
    stand.answer("DELETE /seerr/api/v1/media/77", 204, json!(null));
    let [timi, ada, _] = world.people().await;
    world.asked("Ada", "movie", 7, 60);
    let path = "/api/owner/media/remove";

    let body = json!({ "mediaType": "movie", "tmdbId": 7 });
    world.run("UPDATE users SET is_admin = 1 WHERE name = 'Ada'");
    let (status, answer) = ada.post(path, body.clone()).await;
    assert_eq!((status, code(&answer)), (403, "owner_only"));
    assert!(stand.calls_to("DELETE /radarr/api/v3/movie/70").is_empty());
    let mistaken = json!({ "mediaType": "movie", "tmdbId": 7, "itemId": "stays" });
    assert_eq!(timi.post(path, mistaken).await.0, 400);
    let wrong = json!({ "mediaType": "tv", "itemId": "stays" });
    assert_eq!(timi.post(path, wrong).await.0, 400);

    let (status, answer) = timi.post(path, body.clone()).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer,
        json!({ "ok": true, "removed": { "library": true, "downloads": true, "requests": true } })
    );
    let deleted = &stand.calls_to("DELETE /radarr/api/v3/movie/70")[0];
    assert_eq!(deleted.query["deleteFiles"], "true");
    assert_eq!(stand.items.lock().unwrap().len(), 1);
    assert_eq!(
        world.one::<i64>("SELECT COUNT(*) FROM external_requesters"),
        0
    );

    // Whatever is gone already is no reason to fail.
    stand.answer("GET /radarr/api/v3/movie", 200, json!([]));
    stand.answer("GET /seerr/api/v1/movie/7", 200, json!({ "id": 7 }));
    let (status, answer) = timi.post(path, body).await;
    assert_eq!((status, code(&answer)), (404, "title_not_found"));
    let (status, answer) = timi
        .post(path, json!({ "mediaType": "movie", "itemId": "stays" }))
        .await;
    assert_eq!(
        (status, &answer["removed"]["library"]),
        (200, &json!(true)),
        "{answer}"
    );
}

#[tokio::test]
async fn pictures_come_in_the_width_that_is_asked_for() {
    let world = World::start().await;
    let [_, ada, _] = world.people().await;
    for (asked, kind, width) in [
        ("kind=Primary&w=342", "Primary", "342"),
        ("w=342", "Primary", "342"),
        ("kind=Backdrop&w=9999", "Backdrop/0", "1920"),
        ("kind=Thumb&w=1", "Thumb", "120"),
        ("kind=Thumb", "Thumb", "640"),
    ] {
        ada.get(&format!("/api/library/image/one?{asked}")).await;
        let calls = world
            .stand
            .calls_to(&format!("GET /jf/Items/one/Images/{kind}"));
        assert_eq!(calls.last().unwrap().query["maxWidth"], width, "{asked}");
    }
    for bad in [
        "kind=Logo&w=342",
        "kind=Primary&w=wide",
        "kind=..%2F..%2FUsers&w=342",
    ] {
        let (status, answer) = ada.get(&format!("/api/library/image/one?{bad}")).await;
        assert_eq!((status, code(&answer)), (400, "bad_image"), "{bad}");
    }
}

#[tokio::test]
async fn the_whole_library_is_listed_with_who_asked_only_for_the_owner() {
    let world = World::full().await;
    world.stand.add([film("one", "One Film", 1, 1)]);
    world.stand.add(show("road", "Long Road", 4, 10, 2));
    world.stand.add(show("empty", "Empty Show", 5, 28, 0));
    let shows = json!([sonarr_show(9, 4, 2, 8)]);
    world.stand.answer("GET /sonarr/api/v3/series", 200, shows);
    let [timi, ada, _] = world.people().await;
    world.asked("Ada", "movie", 1, 60);

    let library = ada.ok("/api/library/items").await;
    assert_eq!(each(&library["items"], "itemId"), ["one", "road"]);
    let road = &library["items"][1];
    assert_eq!(
        (&road["mediaType"], &road["tmdbId"]),
        (&json!("tv"), &json!(4))
    );
    assert_eq!(
        (&road["readyEpisodes"], &road["totalEpisodes"]),
        (&json!(2), &json!(8))
    );
    assert!(!library.to_string().contains("addedBy\""));
    let owners = timi.ok("/api/library/items").await;
    assert_eq!(owners["items"][0]["addedBy"], "Ada");
}

#[tokio::test]
async fn two_movie_copies_share_one_card_and_one_protected_removal() {
    let world = World::start().await;
    world.stand.add([
        film("first", "River", 7, 1),
        film("second", "River", 7, 2),
        film("other", "River", 8, 3),
    ]);
    world.stand.add(show("show", "River", 7, 1, 1));
    let [owner, ada, _] = world.people().await;
    let cards = owner.ok("/api/library/items").await;
    assert_eq!(each(&cards["items"], "itemId"), ["first", "other", "show"]);
    let path = "/api/owner/media/remove";
    let request = json!({"mediaType":"movie","tmdbId":7,"itemId":"first"});
    assert_eq!(ada.post(path, request.clone()).await.0, 403);
    world.watching("Ada", "second");
    let (status, reply) = owner.post(path, request.clone()).await;
    assert_eq!((status, code(&reply)), (409, "currently_playing"));
    world.run("UPDATE watch_leases SET revoked_at=unixepoch()");
    world
        .stand
        .sessions
        .lock()
        .unwrap()
        .push(json!({"NowPlayingItem":{"Type":"Movie","Id":"second"}}));
    let (status, reply) = owner.post(path, request.clone()).await;
    assert_eq!((status, code(&reply)), (409, "currently_playing"));
    for id in ["first", "second"] {
        assert!(
            world
                .stand
                .calls_to(&format!("DELETE /jf/Items/{id}"))
                .is_empty()
        );
    }
    world.stand.sessions.lock().unwrap().clear();
    let (status, reply) = owner.post(path, request).await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(
        each(&owner.ok("/api/library/items").await["items"], "itemId"),
        ["other", "show"]
    );
    for id in ["first", "second"] {
        assert_eq!(
            world
                .stand
                .calls_to(&format!("DELETE /jf/Items/{id}"))
                .len(),
            1
        );
    }
}
