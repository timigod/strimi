use super::world::*;
use axum::http::Method;
use serde_json::{Value, json};

const NEXT: &str = "/api/library/shows/avatar/next";
const SEASON: &str = "/api/library/shows/avatar/seasons/1";

async fn lease(world: &World, person: &Browser, item: &Value) -> Value {
    let id = item["Id"].as_str().unwrap();
    world.stand.answer(
        &format!("GET /jf/Users/{ADA}/Items/{id}"),
        200,
        item.clone(),
    );
    world.stand.answer(
        &format!("POST /jf/Items/{id}/PlaybackInfo"),
        200,
        json!({"MediaSources":[{"Id":"video","RunTimeTicks":HOUR}]}),
    );
    let (status, reply) = person.post("/api/watch/leases", json!({"itemId":id})).await;
    assert_eq!(status, 201, "{reply}");
    assert!(
        ["nextEpisode", "nextEpisodeGap", "finale"]
            .iter()
            .filter(|key| !reply[**key].is_null())
            .count()
            <= 1
    );
    reply
}

fn done() -> Place {
    Place {
        played: true,
        ..Place::default()
    }
}
fn avatar(n: i64) -> Vec<Value> {
    show("avatar", "Avatar: Seven Havens", 42, 2, n)
}

#[tokio::test]
async fn avatar_blocks_episode_four_and_twelve_everywhere_until_three_is_indexed() {
    let world = World::with(|config, around| around.tmdb(&mut config.services)).await;
    let stand = &world.stand;
    let episodes = avatar(12);
    stand.add(
        episodes
            .iter()
            .filter(|e| {
                e["Type"] != "Episode" || [1, 2, 4, 12].iter().any(|&n| e["IndexNumber"] == n)
            })
            .cloned(),
    );
    stand.place(ADA, "avatar-e1", done());
    stand.place(ADA, "avatar-e2", done());
    stand.answer(
        "GET /tmdb/tv/42",
        200,
        json!({"id":42,"name":"Avatar: Seven Havens",
        "seasons":[{"season_number":1,"episode_count":13}]}),
    );
    stand.answer(
        "GET /tmdb/tv/42/season/1",
        200,
        json!({"episodes":[
        {"episode_number":3,"name":"The third","air_date":"2026-01-01"},
        {"episode_number":13,"name":"The last","air_date":"2099-01-01"}]}),
    );
    let [_, ada, ben] = world.people().await;
    let gap = json!({"seriesId":"avatar","tmdbId":42,"seasonNumber":1,"episodeNumber":3,
        "title":"The third","airDate":"2026-01-01","phase":"missing","canRetry":false});
    let watch = lease(&world, &ada, &episodes[3]).await;
    assert_eq!(watch["nextEpisodeGap"], gap);
    let next = ada.ok(NEXT).await;
    assert!(next["itemId"].is_null());
    assert_eq!(next["nextGap"], gap);
    let home = ada.ok("/api/home").await;
    let card = &home["nextUp"][0];
    assert_eq!(card["playable"], false);
    assert!(card["itemId"].is_null());
    assert_eq!(
        card["gap"],
        json!({"seasonNumber":1,"episodeNumber":3,"phase":"missing"})
    );
    let hub = ada.ok("/api/catalog/tv/42").await;
    assert!(hub["library"]["playableItemId"].is_null());
    assert_eq!(hub["library"]["nextGap"], gap);
    let season = ada.ok(SEASON).await;
    assert_eq!(each(&season["episodes"], "episodeNumber"), [1, 2, 4, 12]);
    let holes = &season["missingEpisodes"];
    assert_eq!(each(holes, "episodeNumber"), [3, 5, 6, 7, 8, 9, 10, 11, 13]);
    assert_eq!(holes[0]["name"], "The third");
    assert_eq!(
        holes[8],
        json!({"episodeNumber":13,"name":"The last","phase":"upcoming","airDate":"2099-01-01"})
    );
    assert_eq!(ben.ok(NEXT).await["itemId"], "avatar-e1");
    stand.add([episodes[4].clone()]);
    assert_eq!(ada.ok(NEXT).await["itemId"], "avatar-e3");
    assert_eq!(
        ada.ok("/api/home").await["nextUp"][0]["itemId"],
        "avatar-e3"
    );
    let ready = lease(&world, &ada, &episodes[3]).await;
    assert_eq!(
        ready["nextEpisode"],
        json!({"itemId":"avatar-e3","seriesId":"avatar","tmdbId":42,
        "title":"Part 3","seriesTitle":"Avatar: Seven Havens","seasonNumber":1,"episodeNumber":3,
        "durationMs":3600000,"stillUrl":"/api/library/image/avatar?kind=Backdrop&w=640"})
    );
}

#[tokio::test]
async fn multi_episode_premiere_and_missing_premiere() {
    let world = World::start().await;
    let mut files = avatar(3);
    files[2]["IndexNumberEnd"] = json!(2);
    files.remove(3);
    world.stand.add(files.clone());
    world.stand.place(ADA, "avatar-e1", done());
    let [_, ada, ben] = world.people().await;
    assert_eq!(
        lease(&world, &ada, &files[2]).await["nextEpisode"]["itemId"],
        "avatar-e3"
    );
    assert_eq!(ada.ok(NEXT).await["itemId"], "avatar-e3");
    assert_eq!(ada.ok(SEASON).await["missingEpisodes"], json!([]));
    world
        .stand
        .items
        .lock()
        .unwrap()
        .retain(|e| e["Id"] != "avatar-e1");
    let next = ben.ok(NEXT).await;
    assert!(next["itemId"].is_null());
    assert_eq!(next["nextGap"]["episodeNumber"], 1);
}

#[tokio::test]
async fn only_a_confirmed_finale_can_cross_into_an_adjacent_premiere() {
    let world = World::with(|config, around| around.tmdb(&mut config.services)).await;
    let stand = &world.stand;
    let files = avatar(2);
    stand.add(files.clone());
    let [_, ada, _] = world.people().await;
    let detail = |count| {
        json!({"id":42,"name":"Avatar","seasons":[
        {"season_number":1,"episode_count":count},
        {"season_number":2,"episode_count":2,"air_date":"2099-01-01"}]})
    };
    let path = "GET /tmdb/tv/42";
    stand.answer(path, 200, detail(2));
    assert_eq!(
        lease(&world, &ada, &files[3]).await["finale"],
        json!({
        "kind":"season","completedSeason":1,"tmdbId":42,"nextSeason":{"seasonNumber":2,"phase":"upcoming","airDate":"2099-01-01"}})
    );
    stand.answer(path,200,json!({"id":42,"name":"Avatar","status":"Ended","seasons":[{"season_number":1,"episode_count":2}]}));
    assert_eq!(
        lease(&world, &ada, &files[3]).await["finale"]["kind"],
        "series"
    );
    let second = |n| {
        json!({"Type":"Episode","Id":format!("s2e{n}"),"SeriesId":"avatar",
        "Name":"Next season","ParentIndexNumber":2,"IndexNumber":n,"RunTimeTicks":HOUR})
    };
    stand.answer(path, 200, detail(2));
    stand.add([second(2)]);
    let gap = lease(&world, &ada, &files[3]).await;
    assert_eq!(gap["nextEpisodeGap"]["seasonNumber"], 2);
    assert_eq!(gap["nextEpisodeGap"]["episodeNumber"], 1);
    stand.add([second(1)]);
    stand.answer(path, 503, json!({}));
    assert!(lease(&world, &ada, &files[3]).await["nextEpisode"].is_null());
    stand.answer(path, 200, detail(3));
    stand.answer(
        "GET /tmdb/tv/42/season/1",
        200,
        json!({"episodes":[{"episode_number":3,"name":"Later","air_date":"2098-12-31"}]}),
    );
    let upcoming = lease(&world, &ada, &files[3]).await;
    assert_eq!(upcoming["nextEpisodeGap"]["phase"], "upcoming");
    assert_eq!(upcoming["nextEpisodeGap"]["airDate"], "2098-12-31");
    stand.answer_as_usual("GET /tmdb/tv/42/season/1");
    stand.answer(path, 200, detail(2));
    assert_eq!(
        lease(&world, &ada, &files[3]).await["nextEpisode"]["itemId"],
        "s2e1"
    );
}

#[tokio::test]
async fn standalone_crossing_requires_a_contiguous_season_and_movies_have_no_suggestion() {
    let world = World::start().await;
    let files = avatar(2);
    let mut premiere = files[2].clone();
    premiere["Id"] = json!("s2e1");
    premiere["ParentIndexNumber"] = json!(2);
    world.stand.add(files.clone());
    world.stand.add([premiere]);
    let [_, ada, _] = world.people().await;
    assert_eq!(
        lease(&world, &ada, &files[3]).await["nextEpisode"]["itemId"],
        "s2e1"
    );
    world
        .stand
        .items
        .lock()
        .unwrap()
        .retain(|e| e["Id"] != "avatar-e1");
    let partial = lease(&world, &ada, &files[3]).await;
    let movie = lease(&world, &ada, &film("film", "Film", 43, 1)).await;
    for key in ["nextEpisode", "nextEpisodeGap", "finale"] {
        assert!(partial[key].is_null());
        assert!(movie[key].is_null());
    }
}

#[tokio::test]
async fn preferences_sync_only_the_changed_field_and_keep_local_choices_on_failure() {
    let world = World::start().await;
    let [_, ada, ben] = world.people().await;
    let path = "/api/preferences";
    let get = format!("GET /jf/Users/{ADA}");
    let post = "POST /jf/Users/Configuration";
    let stand = &world.stand;
    stand.answer(&get,200,json!({"Id":ADA,"Configuration":{"Theme":"light","Future":{"value":5},"EnableNextEpisodeAutoPlay":true}}));
    stand.answer(post, 204, Value::Null);
    assert_eq!(ada.ok(path).await["autoPlayNext"], true);
    let put = |body| ada.send(Method::PUT, path, Some(body));
    assert_eq!(put(json!({"autoPlayNext":false})).await.0, 200);
    // A second save queues behind the first sync, even for a legacy client.
    assert_eq!(put(json!({"theme":"dark"})).await.1["autoPlayNext"], false);
    let calls = stand.calls_to(post);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].query["userId"], ADA);
    assert_eq!(
        calls[0].body,
        json!({"Theme":"light","Future":{"value":5},"EnableNextEpisodeAutoPlay":false})
    );
    assert_eq!(ada.ok(path).await["autoPlayNext"], false);
    assert_eq!(ben.ok(path).await["autoPlayNext"], true);
    stand.answer(&get, 503, json!({}));
    assert_eq!(put(json!({"autoPlayNext":true})).await.0, 200);
    assert_eq!(put(json!({"autoPlayNext":true})).await.0, 200);
    assert_eq!(stand.calls_to(post).len(), 1);
    assert_eq!(ada.ok(path).await["autoPlayNext"], true);
}
