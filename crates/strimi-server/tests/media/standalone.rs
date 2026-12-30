//! The catalog with nothing but a key for TMDB: no program that takes requests,
//! and none that fetches anything.

use serde_json::{Value, json};
use strimi_server::{
    catalog::ExternalIds,
    media::{MediaType, Title},
};

use crate::world::{ADA, KEY, Place, World, code, each, film, show};

async fn world() -> World {
    World::with(|config, around| around.tmdb(&mut config.services)).await
}

fn title(media_type: MediaType, tmdb_id: i64) -> Title {
    Title::new(media_type, tmdb_id).unwrap()
}

fn page(rows: Value) -> Value {
    json!({ "page": 1, "total_pages": 3, "total_results": 60, "results": rows })
}

fn movie(id: i64, name: &str) -> Value {
    json!({ "id": id, "title": name, "original_title": name, "release_date": "2024-05-01",
        "overview": "Seen from the sea.", "poster_path": "/poster.jpg",
        "backdrop_path": "/backdrop.jpg", "genre_ids": [18], "vote_average": 7.1 })
}

fn series(id: i64, name: &str, genre: i64) -> Value {
    json!({ "id": id, "name": name, "original_name": name, "first_air_date": "2025-03-01",
        "overview": "A road.", "poster_path": "/poster.jpg", "backdrop_path": null,
        "genre_ids": [genre] })
}

fn kind(mut row: Value, kind: &str) -> Value {
    row["media_type"] = json!(kind);
    row
}

#[tokio::test]
async fn everything_is_browsed_with_one_key() {
    let world = world().await;
    let stand = &world.stand;
    stand.add([film("here", "Harbour Lights", 1, 1)]);
    let genres = json!({ "genres": [{ "id": 18, "name": "Drama" }] });
    stand.answer("GET /tmdb/genre/movie/list", 200, genres.clone());
    stand.answer("GET /tmdb/genre/tv/list", 200, genres.clone());
    let trending = page(json!([
        kind(movie(2, "Slow River"), "movie"),
        kind(series(4, "Long Road", 18), "tv"),
        { "id": 9, "media_type": "person", "name": "Somebody" },
    ]));
    stand.answer("GET /tmdb/trending/all/week", 200, trending);
    let films = page(json!([movie(1, "Harbour Lights"), movie(2, "Slow River")]));
    stand.answer("GET /tmdb/discover/movie", 200, films);
    let shows = page(json!([
        series(4, "Long Road", 18),
        series(5, "The News", 10_763)
    ]));
    stand.answer("GET /tmdb/discover/tv", 200, shows);
    let [_, ada, _] = world.people().await;

    let can = ada.ok("/api/capabilities").await;
    assert_eq!(can["catalog"], json!({ "available": true }));
    assert_eq!(can["requests"]["available"], false);
    for media_type in ["movie", "tv"] {
        let path = format!("/api/catalog/genres?type={media_type}");
        assert_eq!(ada.ok(&path).await, genres);
    }

    let answer = ada.ok("/api/catalog/browse?type=trending").await;
    assert_eq!(each(&answer["items"], "tmdbId"), [2, 4]);
    assert_eq!(each(&answer["items"], "mediaType"), ["movie", "tv"]);
    assert_eq!(answer["nextPage"], 2);

    let answer = ada.ok("/api/catalog/browse?type=movie&page=2").await;
    assert_eq!(each(&answer["items"], "inLibrary"), [true, false]);
    let item = &answer["items"][0];
    assert_eq!(
        (&item["title"], &item["year"], &item["itemId"]),
        (&json!("Harbour Lights"), &json!("2024"), &json!("here"))
    );
    assert_eq!(item["posterUrl"], "/api/catalog/image/w342/poster.jpg");
    let asked = &stand.calls_to("GET /tmdb/discover/movie")[0].query;
    assert_eq!((&*asked["page"], &*asked["api_key"]), ("2", KEY));
    assert_eq!(asked["sort_by"], "popularity.desc");
    assert_eq!(asked["include_adult"], "false");
    assert_eq!(asked["without_genres"], "10763,10764,10766,10767");
    ada.ok("/api/catalog/browse?type=movie&genre=18").await;
    let asked = &stand.calls_to("GET /tmdb/discover/movie")[1].query;
    assert_eq!(asked["with_genres"], "18");
    assert_eq!(asked.get("without_genres"), None);

    let answer = ada.ok("/api/catalog/browse?type=tv").await;
    assert_eq!(each(&answer["items"], "title"), ["Long Road"], "no news");
    let asked = &stand.calls_to("GET /tmdb/discover/tv")[0].query;
    assert_eq!(asked["vote_count.gte"], "200");
    assert_eq!(asked["without_genres"], "10763,10764,10766,10767");
    assert_eq!(asked["sort_by"], "popularity.desc");
    let answer = ada.ok("/api/catalog/browse?type=tv&genre=10763").await;
    assert_eq!(
        each(&answer["items"], "tmdbId"),
        [4, 5],
        "asked for by name"
    );
    let asked = &stand.calls_to("GET /tmdb/discover/tv")[1].query;
    assert_eq!(asked["with_genres"], "10763");
    assert_eq!(asked.get("vote_count.gte"), None);

    stand.answer("GET /tmdb/discover/movie", 500, json!({}));
    assert_eq!(ada.get("/api/catalog/browse?type=movie").await.0, 502);
}

#[tokio::test]
async fn a_search_finds_films_and_shows() {
    let world = world().await;
    world.stand.add([film("here", "Harbour Lights", 1, 1)]);
    let rows = page(json!([
        kind(series(4, "Harbour Road", 18), "tv"),
        { "id": 9, "media_type": "person", "name": "Ida Harbour" },
        kind(movie(1, "Harbour Lights"), "movie"),
    ]));
    world.stand.answer("GET /tmdb/search/multi", 200, rows);
    let [_, ada, _] = world.people().await;
    let answer = ada.ok("/api/catalog/search?q=harbour%20%26%20co").await;
    assert_eq!(each(&answer["items"], "tmdbId"), [1, 4]);
    assert_eq!(each(&answer["items"], "inLibrary"), [true, false]);
    let asked = &world.stand.calls_to("GET /tmdb/search/multi")[0].query;
    assert_eq!((&*asked["query"], &*asked["page"]), ("harbour & co", "1"));
    assert_eq!(
        (&*asked["include_adult"], &*asked["api_key"]),
        ("false", KEY)
    );
}

fn film_detail() -> Value {
    let mut detail = movie(1, "Harbour Lights");
    let more = json!({
        "tagline": "Come home.", "runtime": 121, "status": "Released",
        "genres": [{ "id": 18, "name": "Drama" }], "imdb_id": "tt0000001",
        "credits": { "cast": [{ "name": "Ida Moss", "character": "Rae",
            "profile_path": "/ida.jpg" }], "crew": [] },
        "videos": { "results": [
            { "site": "YouTube", "key": "teaser_0001", "type": "Teaser" },
            { "site": "YouTube", "key": "trailer_0001", "type": "Trailer" } ] },
        "external_ids": { "imdb_id": "tt0000001", "tvdb_id": null },
    });
    detail
        .as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    detail
}

fn show_detail() -> Value {
    let mut detail = series(4, "Long Road", 18);
    let season = |number: i64, episodes: i64, day: Value| {
        json!({ "id": number, "season_number": number, "name": format!("Season {number}"),
            "episode_count": episodes, "air_date": day })
    };
    let more = json!({
        "tagline": "Keep going.", "episode_run_time": [50], "status": "Ended",
        "genres": [{ "id": 18, "name": "Drama" }],
        "credits": { "cast": [{ "name": "Ida Moss", "character": "Rae" }] },
        "videos": { "results": [] },
        "external_ids": { "imdb_id": "tt0000004", "tvdb_id": 44 },
        "seasons": [season(0, 3, json!(null)), season(1, 2, json!("2025-03-01")),
            season(2, 8, json!("2025-09-01")), season(3, 8, json!("2099-03-01"))],
        "episode_groups": { "id": 4, "results": [
            { "id": "5acf93e60e0a26346d0000ce", "name": "On disc", "type": 3,
              "group_count": 2, "episode_count": 18, "description": "", "network": null },
            { "id": "../odd", "name": "Odd", "type": 1 } ] },
    });
    detail
        .as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    detail
}

#[tokio::test]
async fn a_film_has_a_whole_page() {
    let world = world().await;
    world.stand.add([film("here", "Harbour Lights", 1, 1)]);
    world.stand.answer("GET /tmdb/movie/1", 200, film_detail());
    let gone = json!({ "success": false, "status_code": 34 });
    world.stand.answer("GET /tmdb/movie/2", 404, gone);
    let [_, ada, _] = world.people().await;
    let hub = ada.ok("/api/catalog/movie/1").await;
    for (name, expected) in [
        ("title", json!("Harbour Lights")),
        ("released", json!("2024-05-01")),
        ("runtime", json!(121)),
        ("genres", json!(["Drama"])),
        ("tagline", json!("Come home.")),
        ("trailerKey", json!("trailer_0001")),
        (
            "backdropUrl",
            json!("/api/catalog/image/w1280/backdrop.jpg"),
        ),
        (
            "cast",
            json!([{ "name": "Ida Moss", "character": "Rae",
                "photoUrl": "/api/catalog/image/w185/ida.jpg" }]),
        ),
    ] {
        assert_eq!(hub[name], expected, "{name}");
    }
    assert_eq!(hub["library"]["available"], true);
    assert_eq!(hub["request"]["canRequest"], false, "nobody takes any");
    let asked = &world.stand.calls_to("GET /tmdb/movie/1")[0].query;
    assert_eq!(
        asked["append_to_response"],
        "credits,videos,external_ids,alternative_titles"
    );
    let (status, answer) = ada.get("/api/catalog/movie/2").await;
    assert_eq!((status, code(&answer)), (404, "title_not_found"));
}

#[tokio::test]
async fn a_show_has_a_whole_page_with_the_seasons_that_are_here() {
    let world = world().await;
    let mut road = show("road", "Long Road", 4, 2, 2);
    road.push(
        json!({ "Id": "road-s2", "Name": "Season 2", "Type": "Season", "SeriesId": "road",
        "IndexNumber": 2, "RecursiveItemCount": 3, "ChildCount": 3 }),
    );
    world.stand.add(road);
    world.stand.answer("GET /tmdb/tv/4", 200, show_detail());
    let watched = Place {
        played: true,
        ..Place::default()
    };
    world.stand.place(ADA, "road-e1", watched);
    let [_, ada, _] = world.people().await;
    let hub = ada.ok("/api/catalog/tv/4").await;
    assert_eq!(
        (&hub["title"], &hub["runtime"]),
        (&json!("Long Road"), &json!(50))
    );
    let library = &hub["library"];
    assert_eq!(library["playableItemId"], "road-e2");
    assert_eq!(library["totalEpisodes"], 10, "two seasons are out");
    let seasons = &library["seasons"];
    assert_eq!(each(seasons, "seasonNumber"), [1, 2, 3]);
    assert_eq!(each(seasons, "status"), ["available", "partial", "none"]);
    let counts = [json!(2), json!(3), json!(0)];
    assert_eq!(each(seasons, "availableCount"), counts.each_ref());
    assert_eq!(each(seasons, "released"), [true, true, false]);
    let asked = &world.stand.calls_to("GET /tmdb/tv/4")[0].query;
    let extras = "credits,videos,external_ids,episode_groups,alternative_titles";
    assert_eq!(asked["append_to_response"], extras);
    // Without the media server's count, the page is still there.
    world
        .stand
        .answer("GET /jf/Shows/road/Seasons", 500, json!({}));
    let hub = ada.ok("/api/catalog/tv/4").await;
    let seasons = &hub["library"]["seasons"];
    assert_eq!(each(seasons, "status"), ["available", "none", "none"]);
}

#[tokio::test]
async fn whoever_fetches_a_show_can_ask_for_its_episodes() {
    let world = world().await;
    let stand = &world.stand;
    stand.answer("GET /tmdb/movie/1", 200, film_detail());
    stand.answer("GET /tmdb/tv/4", 200, show_detail());
    let season = json!({ "season_number": 1, "episodes": [
        { "episode_number": 2, "name": "", "overview": "", "air_date": null },
        { "episode_number": 1, "name": "Out", "overview": "They go.", "air_date": "2025-03-01" },
        { "episode_number": "odd" } ] });
    stand.answer("GET /tmdb/tv/4/season/1", 200, season);
    let catalog = world.app.catalog.as_ref().unwrap();
    let episodes = catalog.season_episodes(4, 1).await.unwrap();
    assert_eq!(episodes.len(), 2);
    assert_eq!((episodes[0].number, &*episodes[0].title), (1, "Out"));
    assert_eq!(episodes[0].overview.as_deref(), Some("They go."));
    assert_eq!(episodes[0].air_date.as_deref(), Some("2025-03-01"));
    assert_eq!((episodes[1].number, &*episodes[1].title), (2, "Episode 2"));
    assert_eq!(
        (&episodes[1].overview, &episodes[1].air_date),
        (&None, &None)
    );
    assert_eq!(
        stand.calls_to("GET /tmdb/tv/4/season/1")[0].query["api_key"],
        KEY
    );
    for (show, season) in [(4, 9), (4, -1), (0, 1)] {
        assert!(catalog.season_episodes(show, season).await.is_err());
    }

    let groups = catalog.episode_groups(4).await.unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(
        (&*groups[0].id, groups[0].kind),
        ("5acf93e60e0a26346d0000ce", 3)
    );
    assert_eq!(
        (&*groups[0].name, groups[0].groups, groups[0].episodes),
        ("On disc", 2, 18)
    );

    let ids = catalog.external_ids(title(MediaType::Tv, 4)).await.unwrap();
    let expected = ExternalIds {
        imdb: Some("tt0000004".into()),
        tvdb: Some(44),
    };
    assert_eq!(ids, expected);
    let film = title(MediaType::Movie, 1);
    let detail = catalog.detail_metadata(film).await.unwrap();
    assert_eq!(detail.ids.imdb.as_deref(), Some("tt0000001"));
    assert_eq!(
        (detail.brief.name.as_str(), detail.runtime),
        ("Harbour Lights", Some(121))
    );
}

#[tokio::test]
async fn with_both_the_owner_says_which_goes_first() {
    let rows = |id: i64| json!({ "results": [kind(movie(id, "One"), "movie")] });
    for (prefer, has_key, expected) in [(false, true, 1), (true, true, 2), (true, false, 1)] {
        let world = World::with(|config, around| {
            config.services.requests = around.service("seerr");
            if has_key {
                around.tmdb(&mut config.services);
            }
            config.services.prefer_tmdb = prefer;
        })
        .await;
        let stand = &world.stand;
        stand.answer("GET /seerr/api/v1/request", 200, json!({ "results": [] }));
        stand.answer("GET /seerr/api/v1/discover/trending", 200, rows(1));
        stand.answer("GET /tmdb/trending/all/week", 200, rows(2));
        let [_, ada, _] = world.people().await;
        let answer = ada.ok("/api/catalog/browse?type=trending").await;
        assert_eq!(
            each(&answer["items"], "tmdbId"),
            [expected],
            "{prefer} {has_key}"
        );
        let can = ada.ok("/api/capabilities").await;
        assert_eq!(can["catalog"]["available"], true);
        assert_eq!(can["requests"]["available"], true);
    }
}

#[tokio::test]
async fn a_request_still_goes_where_requests_are_taken() {
    let world = World::with(|config, around| {
        config.services.requests = around.service("seerr");
        around.tmdb(&mut config.services);
        config.services.prefer_tmdb = true;
    })
    .await;
    let stand = &world.stand;
    stand.answer("GET /tmdb/tv/4", 200, show_detail());
    stand.answer("GET /seerr/api/v1/request", 200, json!({ "results": [] }));
    stand.answer("POST /seerr/api/v1/request", 201, json!({}));
    stand.add(show("road", "Long Road", 4, 2, 2));
    let [_, ada, _] = world.people().await;
    let ask = |season: i64| json!({ "mediaType": "tv", "tmdbId": 4, "seasons": [season] });
    // The first season is all here, and nobody has to be asked for it.
    let (status, answer) = ada.post("/api/requests", ask(1)).await;
    assert_eq!(
        (status, &answer["phase"]),
        (200, &json!("ready")),
        "{answer}"
    );
    assert!(stand.calls_to("POST /seerr/api/v1/request").is_empty());
    let (status, answer) = ada.post("/api/requests", ask(2)).await;
    assert_eq!(status, 201, "{answer}");
    let sent = &stand.calls_to("POST /seerr/api/v1/request")[0].body;
    assert_eq!(
        (&sent["mediaId"], &sent["seasons"]),
        (&json!(4), &json!([2]))
    );
}

#[tokio::test]
async fn legacy_library_uses_distinct_episode_ranges_and_verified_aliases() {
    let world = world().await;
    let stand = &world.stand;
    let series: Value = serde_json::from_str(include_str!(
        "../../../strimi-acquire/tests/wire/jellyfin-series.json"
    ))
    .unwrap();
    stand.add([series,json!({"Id":"legacy-s3","Name":"Season 3","Type":"Season","SeriesId":"legacy","IndexNumber":3,"RecursiveItemCount":3})]);
    for page in [
        include_str!("../../../strimi-acquire/tests/wire/jellyfin-0.json"),
        include_str!("../../../strimi-acquire/tests/wire/jellyfin-2.json"),
    ] {
        let rows: Value = serde_json::from_str(page).unwrap();
        stand.add(rows["Items"].as_array().unwrap().clone());
    }
    stand.add([film("ocean", "Ocean's Eleven", 11, 1)]);
    stand.answer("GET /tmdb/tv/1429",200,json!({"id":1429,"name":"Attack on Titan","original_name":"進撃の巨人","alternative_titles":{"results":[{"title":"Shingeki no Kyojin"},{"title":"AOT"}]},"seasons":[{"season_number":3,"episode_count":7,"air_date":"2020-01-01"}]}));
    stand.answer("GET /tmdb/movie/11",200,json!({"id":11,"title":"Ocean's Eleven","alternative_titles":{"titles":[{"title":"Ocean Eleven"}]}}));
    stand.answer("GET /tmdb/search/multi", 503, json!({}));
    let [_, ada, _] = world.people().await;
    let cards = ada.ok("/api/library/items").await;
    assert_eq!(cards["items"][0]["readyEpisodes"], 5);
    assert_eq!(
        cards["items"][0]["aliases"],
        json!(["進撃の巨人", "Shingeki no Kyojin", "AOT"])
    );
    assert_eq!(cards["items"][1]["aliases"], json!(["Ocean Eleven"]));
    let found = ada.ok("/api/catalog/search?q=shingeki").await;
    assert_eq!(found["items"][0]["tmdbId"], 1429);
    assert_eq!(found["degraded"], true);
    let hub = ada.ok("/api/catalog/tv/1429").await;
    assert_eq!(hub["library"]["readyEpisodes"], 5);
    assert_eq!(hub["library"]["seasons"][0]["availableCount"], 5);
    let seasons = ada.ok("/api/library/shows/legacy/seasons").await;
    assert_eq!(seasons["seasons"][0]["availableCount"], 5);
}
