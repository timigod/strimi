use reqwest::Method;
use serde_json::{Value, json};

use crate::world::{ADA, BEN, HOUR, KEY, Place, SECRET, World, each, film, show};

fn found(kind: &str, id: i64, name: &str) -> Value {
    json!({ "id": id, "mediaType": kind, "title": name, "releaseDate": "2024-05-01",
        "overview": "Seen from the sea.", "posterPath": "/poster.jpg",
        "backdropPath": "/backdrop.jpg", "genreIds": [18] })
}

fn page(items: Value) -> Value {
    json!({ "page": 1, "totalPages": 3, "totalResults": 60, "results": items })
}

#[tokio::test]
async fn titles_are_browsed_with_where_they_stand() {
    let world = World::full().await;
    let stand = &world.stand;
    stand.add([film("here", "Harbor Lights", 1, 1)]);
    let genres = json!([{ "id": 18, "name": "Drama" }]);
    stand.answer("GET /seerr/api/v1/genres/movie", 200, genres);
    let rows = json!([
        found("movie", 1, "Harbor Lights"),
        found("movie", 2, "Slow River"),
        found("movie", 3, "Fair Weather"),
        { "id": 9, "mediaType": "person", "name": "Somebody" },
    ]);
    stand.answer("GET /seerr/api/v1/discover/movies", 200, page(rows));
    let ratings = json!({ "complete": true, "ratings": {
        "movie:1": { "metacritic": 80, "rottenTomatoes": 90 },
        "movie:2": { "metacritic": 40, "rottenTomatoes": 50 } } });
    stand.answer("POST /bridge/internal/ratings/batch", 200, ratings);
    let [timi, ada, _] = world.people().await;
    world.asked("Ada", "movie", 2, 30);

    let answer = ada.ok("/api/catalog/genres?type=movie").await;
    assert_eq!(answer, json!({ "genres": [{ "id": 18, "name": "Drama" }] }));
    let path = "/api/catalog/browse?type=movie&genre=18&page=1&minScore=";
    let answer = ada.ok(path).await;
    assert_eq!(
        (&answer["page"], &answer["totalPages"]),
        (&json!(1), &json!(3))
    );
    let items = &answer["items"];
    assert_eq!(each(items, "tmdbId"), [1, 2, 3]);
    assert_eq!(each(items, "inLibrary"), [true, false, false]);
    assert_eq!(items[0]["itemId"], "here");
    assert_eq!(items[0]["ratings"]["score"], 84);
    assert_eq!(items[1]["requestStatus"], "searching");
    assert_eq!(items[0]["posterUrl"], "/api/catalog/image/w342/poster.jpg");
    assert!(!answer.to_string().contains("addedBy"));
    let asked = &stand.calls_to("GET /seerr/api/v1/discover/movies")[0];
    assert_eq!(asked.query["genre"], "18");
    assert_eq!(asked.headers["x-api-key"], KEY);
    let answer = timi.ok(path).await;
    assert_eq!(answer["items"][1]["addedBy"], "Ada");

    let answer = ada.ok("/api/catalog/browse?type=movie&minScore=70").await;
    assert_eq!(
        each(&answer["items"], "tmdbId"),
        [1],
        "one without a score is not a good one"
    );
    for bad in [
        "type=book",
        "type=movie&page=0",
        "type=movie&minScore=101",
        "type=trending&genre=18",
    ] {
        let (status, _) = ada.get(&format!("/api/catalog/browse?{bad}")).await;
        assert_eq!(status, 400, "{bad}");
    }
}

#[tokio::test]
async fn a_search_says_each_title_once() {
    let world = World::full().await;
    world.stand.add([
        film("here", "Harbor Lights", 1, 1),
        film("only", "Harbor at Home", 77, 1),
    ]);
    let rows = json!([
        found("movie", 2, "Harbor"),
        found("movie", 1, "Harbor Lights")
    ]);
    world
        .stand
        .answer("GET /seerr/api/v1/search", 200, page(rows));
    let [_, ada, _] = world.people().await;
    let answer = ada.ok("/api/catalog/search?q=harbor%20%26%20co").await;
    assert_eq!(
        each(&answer["items"], "tmdbId"),
        [1, 2],
        "nothing here has that name"
    );
    let answer = ada.ok("/api/catalog/search?q=HARBOR").await;
    assert_eq!(each(&answer["items"], "tmdbId"), [1, 77, 2]);
    assert_eq!(each(&answer["items"], "inLibrary"), [true, true, false]);
    world
        .stand
        .answer("GET /seerr/api/v1/search", 503, json!({}));
    let local = ada.ok("/api/catalog/search?q=Harbor").await;
    assert_eq!(local["degraded"], true);
    assert_eq!(local["items"].as_array().unwrap().len(), 2);
    assert_eq!(each(&local["items"], "partial"), [false, false]);
    let initials = ada.ok("/api/catalog/search?q=HAH").await;
    assert_eq!(initials["degraded"], true);
    assert_eq!(each(&initials["items"], "tmdbId"), [77]);
    let asked = world.stand.calls_to("GET /seerr/api/v1/search");
    assert_eq!(asked[0].query["query"], "harbor & co");
    assert_eq!(
        ada.ok("/api/catalog/search?q=%20").await["items"],
        json!([])
    );
    let long = "x".repeat(101);
    assert_eq!(
        ada.get(&format!("/api/catalog/search?q={long}")).await.0,
        400
    );
}

#[tokio::test]
async fn the_library_is_searched_without_a_catalog() {
    let world = World::start().await;
    world.stand.add([film("here", "Harbor Lights", 1, 1)]);
    let [_, ada, _] = world.people().await;
    let answer = ada.ok("/api/catalog/search?q=lights").await;
    assert_eq!(each(&answer["items"], "itemId"), ["here"]);
    let (status, _) = ada.get("/api/catalog/browse?type=movie").await;
    assert_eq!(status, 503);
}

#[tokio::test]
async fn a_title_has_a_page_with_everything_about_it() {
    let world = World::full().await;
    let stand = &world.stand;
    stand.add(show("road", "Long Road", 4, 2, 2));
    let detail = json!({
        "id": 4, "name": "Long Road", "firstAirDate": "2025-03-01", "tagline": "Keep going.",
        "overview": "A road.", "episodeRunTime": [50], "genres": [{ "id": 18, "name": "Drama" }],
        "posterPath": "/poster.jpg", "backdropPath": "/backdrop.jpg", "status": "Ended",
        "credits": { "cast": [
            { "name": "Ida Moss", "character": "Rae", "profilePath": "/ida.jpg" } ] },
        "relatedVideos": [{ "site": "YouTube", "key": "abc_123-XYZ", "type": "Trailer" }],
        "seasons": [
            { "seasonNumber": 1, "name": "Season 1", "episodeCount": 8, "airDate": "2025-03-01" },
            { "seasonNumber": 2, "name": "Season 2", "episodeCount": 8, "airDate": "2099-03-01" } ],
        "mediaInfo": { "id": 1, "status": 4, "seasons": [{ "seasonNumber": 1, "status": 4 }] },
    });
    stand.answer("GET /seerr/api/v1/tv/4", 200, detail);
    let shows = json!([{ "id": 9, "tmdbId": 4, "title": "Long Road", "seasons": [
        { "seasonNumber": 1, "monitored": true, "statistics": {
            "episodeFileCount": 2, "episodeCount": 8, "totalEpisodeCount": 8 } } ] }]);
    stand.answer("GET /sonarr/api/v3/series", 200, shows);
    let watched = Place {
        played: true,
        ..Place::default()
    };
    stand.place(ADA, "road-e1", watched);
    let [timi, ada, ben] = world.people().await;
    world.asked("Ada", "tv", 4, 30);
    world.asked("Ben", "tv", 4, 20);

    stand.answer("GET /seerr/api/v1/search", 503, json!({}));
    let local = ada.ok("/api/catalog/search?q=Road").await;
    assert_eq!(local["items"][0]["partial"], true);
    stand.answer(
        "GET /seerr/api/v1/search",
        200,
        page(json!([found("tv", 4, "Long Road")])),
    );
    assert_eq!(
        ada.ok("/api/catalog/search?q=Road").await["items"][0]["partial"],
        true
    );
    let hub = ada.ok("/api/catalog/tv/4").await;
    assert_eq!(
        (&hub["title"], &hub["year"]),
        (&json!("Long Road"), &json!("2025"))
    );
    assert_eq!(
        (&hub["runtime"], &hub["genres"]),
        (&json!(50), &json!(["Drama"]))
    );
    assert_eq!(
        (&hub["trailerKey"], &hub["tagline"]),
        (&json!("abc_123-XYZ"), &json!("Keep going."))
    );
    assert_eq!(hub["cast"][0]["name"], "Ida Moss");
    let library = &hub["library"];
    assert_eq!(
        (
            &library["available"],
            &library["partial"],
            &library["itemId"]
        ),
        (&json!(true), &json!(true), &json!("road"))
    );
    assert_eq!(
        (&library["readyEpisodes"], &library["totalEpisodes"]),
        (&json!(2), &json!(8))
    );
    assert_eq!(
        library["playableItemId"], "road-e2",
        "the first one is over"
    );
    // Ben jumped into the second one, and finished none.
    let begun = Place {
        ticks: HOUR / 4,
        at: Some("2026-12-10T10:00:00Z"),
        ..Place::default()
    };
    stand.place(BEN, "road-e2", begun);
    let hub = ben.ok("/api/catalog/tv/4").await;
    assert_eq!(hub["library"]["playableItemId"], "road-e2");
    assert_eq!(each(&library["seasons"], "status"), ["partial", "none"]);
    assert_eq!(each(&library["seasons"], "released"), [true, false]);
    let request = &hub["request"];
    assert_eq!(
        (&request["phase"], &request["done"]),
        (&json!("ready"), &json!(2))
    );
    assert_eq!(
        (&request["canCancel"], &request["canRequest"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(hub.get("addedBy"), None);
    assert_eq!(hub["diarySummary"], Value::Null);
    assert_eq!(timi.ok("/api/catalog/tv/4").await["addedBy"], "Ada, Ben");

    assert_eq!(ada.get("/api/catalog/tv/404").await.0, 404);
    assert_eq!(ada.get("/api/catalog/book/4").await.0, 400);
    assert_eq!(ada.get("/api/catalog/tv/04").await.0, 400);
}

#[tokio::test]
async fn everybody_who_wrote_about_a_title_is_heard() {
    let world = World::with(|config, around| {
        around.tmdb(&mut config.services);
        around.bridges(&mut config.services);
    })
    .await;
    let stand = &world.stand;
    let detail = json!({ "id": 1, "title": "Harbor Lights", "release_date": "2024-05-01" });
    stand.answer("GET /tmdb/movie/1", 200, detail);
    let theirs = json!({ "results": [{ "id": "a1", "author": "seafan", "content": "Lovely.",
        "created_at": "2024-06-01T10:00:00Z", "author_details": { "rating": 8 } }] });
    stand.answer("GET /tmdb/movie/1/reviews", 200, theirs);
    let critics = json!({ "metacritic": { "score": 80, "reviews": [{ "text": "Fine." }] },
        "rottenTomatoes": { "score": 90, "reviews": [] }, "internal": "not for browsers" });
    stand.answer("GET /bridge/internal/reviews/movie/1", 200, critics);
    let [_, ada, ben] = world.people().await;
    let shown = json!({ "tmdbId": 1, "title": "Harbor Lights", "rating": 4.5,
        "reviewText": "I cried.", "publishReview": true });
    assert_eq!(ada.post("/api/diary", shown).await.0, 201);
    let kept = json!({ "tmdbId": 1, "title": "Harbor Lights", "reviewText": "Only for me." });
    assert_eq!(ada.post("/api/diary", kept).await.0, 201);

    let answer = ben.ok("/api/catalog/movie/1/reviews?retry=1").await;
    assert_eq!(answer["friends"].as_array().unwrap().len(), 1);
    let friend = &answer["friends"][0];
    assert_eq!(
        (&friend["reviewer"], &friend["reviewText"]),
        (&json!("Ada"), &json!("I cried."))
    );
    assert_eq!(friend["rating"], 4.5);
    assert!(!answer.to_string().contains("Only for me."));
    assert_eq!(
        (&answer["tmdb"][0]["author"], &answer["tmdb"][0]["rating"]),
        (&json!("seafan"), &json!(4.0))
    );
    assert_eq!(answer["critics"]["available"], true);
    assert_eq!(answer["critics"]["metacritic"]["score"], 80);
    assert_eq!(answer["critics"].get("internal"), None);
    let asked = &stand.calls_to("GET /bridge/internal/reviews/movie/1")[0];
    assert_eq!(asked.headers["x-strimi-bridge-secret"], SECRET);
    assert_eq!(
        (&*asked.query["title"], &*asked.query["retry"]),
        ("Harbor Lights", "1")
    );
    assert_eq!(stand.calls_to("GET /tmdb/movie/1")[0].query["api_key"], KEY);

    // One source that is down takes nothing from the others.
    stand.answer("GET /bridge/internal/reviews/movie/1", 500, json!("<html>"));
    stand.answer("GET /tmdb/movie/1/reviews", 500, json!({}));
    let answer = ben.ok("/api/catalog/movie/1/reviews").await;
    assert_eq!(answer["critics"], json!({ "available": false }));
    assert_eq!(answer["tmdb"], json!([]));
    assert_eq!(answer["friends"].as_array().unwrap().len(), 1);
    assert_eq!(
        ben.get("/api/catalog/movie/1/reviews?season=2").await.0,
        400
    );
}

#[tokio::test]
async fn reviews_of_friends_need_nothing_else() {
    let world = World::start().await;
    let [_, ada, _] = world.people().await;
    let answer = ada.ok("/api/catalog/movie/1/reviews").await;
    let nobody = json!({ "friends": [], "tmdb": [], "critics": { "available": false } });
    assert_eq!(answer, nobody);
}

#[tokio::test]
async fn pictures_and_scores_come_through_this_server() {
    let world = World::with(|config, around| {
        around.tmdb(&mut config.services);
        around.mdblist(&mut config.services);
        config.services.pictures_url = config.services.tmdb_url.join("pictures/").unwrap();
    })
    .await;
    let stand = &world.stand;
    let rows = json!({ "results": [{ "id": 2, "media_type": "tv", "name": "Long Road",
        "first_air_date": "2025-03-01" }], "total_pages": 1 });
    stand.answer("GET /tmdb/trending/all/week", 200, rows);
    let scores = json!([{ "ids": { "tmdb": 2 }, "ratings": [
        { "source": "metacritic", "value": 80 }, { "source": "tomatoes", "value": 90 } ] }]);
    stand.answer("POST /mdblist/tmdb/show/", 200, scores);
    let [_, ada, _] = world.people().await;
    let answer = ada.ok("/api/catalog/browse?type=trending").await;
    assert_eq!(answer["items"][0]["ratings"]["score"], 84);
    let asked = &stand.calls_to("POST /mdblist/tmdb/show/")[0];
    assert_eq!(
        (&*asked.query["apikey"], &asked.body),
        (KEY, &json!({ "ids": [2] }))
    );

    // Not a picture, so it is not passed on.
    stand.answer("GET /tmdb/pictures/w342/poster.jpg", 200, json!({}));
    assert_ne!(ada.get("/api/catalog/image/w342/poster.jpg").await.0, 200);
    for bad in ["w1/poster.jpg", "w342/poster.svg", "w342/..%2Fx.jpg"] {
        let path = format!("/api/catalog/image/{bad}");
        assert_eq!(ada.send(Method::GET, &path, None).await.0, 400, "{bad}");
    }
}

#[tokio::test]
async fn a_rating_timeout_keeps_the_unresolved_page_available() {
    let world = World::full().await;
    let [_, ada, _] = world.people().await;
    let path = "/api/catalog/browse?type=movie&minScore=70";
    let bridge = "POST /bridge/internal/ratings/batch";
    world.stand.answer(
        "GET /seerr/api/v1/discover/movies",
        200,
        json!({
            "totalPages":1,"results":[found("movie",1,"Film")]
        }),
    );
    world.stand.answer(
        bridge,
        200,
        json!({"complete":false,"inFlight":1,"ratings":{}}),
    );
    let pending = ada.ok(path).await;
    assert_eq!(pending["degraded"], true);
    assert_eq!(pending["nextPage"], 1);
    world.stand.answer(
        bridge,
        200,
        json!({"complete":true,"ratings":{
            "movie:1":{"metacritic":90,"rottenTomatoes":90}
        }}),
    );
    let recovered = ada.ok(path).await;
    assert_eq!(recovered["degraded"], false);
    assert_eq!(each(&recovered["items"], "tmdbId"), [1]);
    assert_eq!(recovered["nextPage"], Value::Null);
}

#[tokio::test]
async fn an_older_namesake_can_be_on_a_later_page() {
    let world = World::full().await;
    let search = "GET /seerr/api/v1/search";
    world
        .stand
        .answer(search, 200, page(json!([found("movie", 1, "Film")])));
    let mut older = found("movie", 2, "Film");
    older["releaseDate"] = json!("1972-01-01");
    world
        .stand
        .answer(&format!("{search}?page=2"), 200, page(json!([older])));
    let matched = world
        .app
        .film_named("Film", Some("1972"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(matched.title.tmdb_id, 2);
}

#[tokio::test]
async fn unreadable_catalog_distinguishes_title_failures_from_empty_results() {
    let world = World::full().await;
    world.stand.add([film("here", "Harbour Lights", 1, 1)]);
    let [_, ada, _] = world.people().await;
    let bad = json!({"media_type":"movie","id":"invalid","title":"Harbour"});
    let person = json!({"mediaType":"person","id":3,"name":"Person"});
    for (results, broken, count) in [
        (json!([bad]), true, 0),
        (json!([null]), true, 0),
        (json!([{"id":2,"title":"Harbour"}]), true, 0),
        (json!([{"mediaType":"person","id":3}]), true, 0),
        (json!([person, null]), true, 0),
        (json!([person,{"mediaType":"tv","id":2}]), true, 0),
        (json!([]), false, 0),
        (json!([person]), false, 0),
        (
            json!([null, person, bad, found("movie", 2, "Harbour")]),
            false,
            1,
        ),
    ] {
        for path in ["discover/trending", "search"] {
            world.stand.answer(
                &format!("GET /seerr/api/v1/{path}"),
                200,
                json!({"results":results}),
            );
        }
        let (status, landing) = ada.get("/api/catalog/browse?type=trending").await;
        assert_eq!(status, if broken { 502 } else { 200 }, "{landing}");
        if !broken {
            assert_eq!(landing["items"].as_array().unwrap().len(), count);
        }
        for (query, local) in [("Harbour", 1), ("Absent", 0)] {
            let search = ada.ok(&format!("/api/catalog/search?q={query}")).await;
            assert_eq!(search["degraded"], broken, "{search}");
            assert_eq!(
                search["items"].as_array().unwrap().len(),
                count + local,
                "{search}"
            );
            if local > 0 {
                assert_eq!(search["items"][0]["itemId"], "here");
            }
        }
    }
}

#[tokio::test]
async fn requests_catalog_lists_the_three_episodes_already_here() {
    let world = World::with(|config, around| {
        config.services.requests = around.service("seerr");
    })
    .await;
    world.stand.add(show("road", "Long Road", 4, 2, 3));
    world.stand.answer(
        "GET /seerr/api/v1/request",
        200,
        json!({"results":[],"pageInfo":{"results":0}}),
    );
    world.stand.answer(
        "GET /seerr/api/v1/tv/4",
        200,
        json!({
            "id":4,"name":"Long Road","firstAirDate":"2025-03-01",
            "seasons":[{"seasonNumber":1,"name":"Season 1","episodeCount":3,"airDate":"2025-03-01"}]
        }),
    );
    let [_, ada, _] = world.people().await;
    let hub = ada.ok("/api/catalog/tv/4").await;
    let season = &hub["library"]["seasons"][0];
    assert_eq!(season["availableCount"], 3, "{hub}");
    assert_eq!(season["status"], "available");
    let list = ada.ok("/api/library/shows/road/seasons/1").await;
    assert_eq!(
        each(&list["episodes"], "itemId"),
        ["road-e1", "road-e2", "road-e3"]
    );
}

#[tokio::test]
async fn missing_scores_are_retryable_across_the_catalog_home_and_library() {
    use axum::{
        Router,
        http::{StatusCode, header},
        response::IntoResponse,
        routing::post,
    };
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    let mode = Arc::new(AtomicUsize::new(0));
    let state = mode.clone();
    let bridge = Router::new().route(
        "/internal/ratings/batch",
        post(move || {
            let mode = state.load(Ordering::SeqCst);
            async move {
                let reply = match mode {
                    0 => return "garbage".into_response(),
                    1 => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
                    2 => {
                        tokio::time::sleep(Duration::from_secs(4)).await;
                        json!({"complete":true, "ratings":{}})
                    }
                    3 => json!({"complete":true,"degraded":true,"ratings":{}}),
                    4 => json!({"complete":true,"inFlight":true,"ratings":{}}),
                    5 => json!({"complete":false,"ratings":{}}),
                    6 => json!({"complete":true,"ratings":{"movie:1":"broken"}}),
                    7 => json!({"complete":false,"ratings":{"movie:1":{"metacritic":80}}}),
                    8 => json!({"complete":true,"ratings":{"movie:1":null}}),
                    10 => json!({"ratings":{"movie:1":{"metacritic":null,"rottenTomatoes":null}}}),
                    11 => json!({"ratings":{"movie:1":{"metacritic":null,"rottenTomatoes":90}}}),
                    12 => json!({"complete":true,"ratings":{}}),
                    13 => json!({"ratings":{}}),
                    _ => {
                        let mut reply = match mode {
                            14 => json!({"complete":true,"degraded":true}),
                            15 => json!({"complete":false}),
                            16 => json!({"inFlight":true}),
                            17 => json!({"inFlight":1}),
                            _ => json!({"complete":true,"inFlight":0}),
                        };
                        reply["ratings"] = json!({"movie:1":{"metacritic":80,"rottenTomatoes":90}});
                        reply
                    }
                };
                // Closing each socket makes the stopped listener a real connection failure.
                ([(header::CONNECTION, "close")], axum::Json(reply)).into_response()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let serving = tokio::spawn(async move { axum::serve(listener, bridge).await.unwrap() });
    for configured in [false, true] {
        let world = World::with(|cfg, around| {
            around.tmdb(&mut cfg.services);
            if configured {
                around.bridges(&mut cfg.services);
                cfg.services.ratings_bridge = Some(url.parse().unwrap());
            }
        })
        .await;
        let film_row =
            json!({"id":1,"media_type":"movie","title":"Harbor","release_date":"2024-05-01"});
        let rows = json!({"total_pages":1,"results":[film_row]});
        world.stand.add([film("here", "Harbor", 1, 1)]);
        world.stand.answer("GET /tmdb/movie/1", 200, film_row);
        world
            .stand
            .answer("GET /tmdb/discover/movie", 200, rows.clone());
        world.stand.answer("GET /tmdb/search/multi", 200, rows);
        let [_, ada, _] = world.people().await;
        for case in 0..=18 {
            if !configured && case != 0 {
                break;
            }
            mode.store(case, Ordering::SeqCst);
            if case == 18 {
                serving.abort();
                while !serving.is_finished() {
                    tokio::task::yield_now().await;
                }
            }
            world.app.caches.ratings.clear();
            let (title, browse, search, home, library) = tokio::join!(
                ada.ok("/api/catalog/movie/1"),
                ada.ok("/api/catalog/browse?type=movie"),
                ada.ok("/api/catalog/search?q=Harbor"),
                ada.ok("/api/home"),
                ada.ok("/api/library/items")
            );
            for (page, card) in [
                (&title, &title),
                (&browse, &browse["items"][0]),
                (&search, &search["items"][0]),
                (&home, &home["recentlyAdded"][0]),
                (&library, &library["items"][0]),
            ] {
                assert_eq!(card["tmdbId"], 1, "{case}: {page}");
                assert_eq!(
                    page["ratingsUnavailable"],
                    configured && !matches!(case, 8..=11),
                    "{case}: {page}"
                );
                assert_eq!(
                    card["ratings"]["score"],
                    if matches!(case, 9 | 14..=17) {
                        json!(84)
                    } else {
                        Value::Null
                    },
                    "{case}: {page}"
                );
            }
            if (10..=17).contains(&case) {
                let filtered = ada.ok("/api/catalog/browse?type=movie&minScore=70").await;
                assert_eq!(filtered["ratingsUnavailable"], case >= 12);
                assert_eq!(
                    filtered["items"].as_array().unwrap().len(),
                    usize::from(case >= 14)
                );
                mode.store(9, Ordering::SeqCst);
                let reopened = ada.ok("/api/catalog/movie/1").await;
                assert_eq!(reopened["ratingsUnavailable"], false);
                assert_eq!(
                    reopened["ratings"]["score"],
                    if case >= 12 { json!(84) } else { Value::Null }
                );
            }
            assert_eq!(browse["degraded"], false);
            assert_eq!(search["degraded"], false);
        }
    }
}
