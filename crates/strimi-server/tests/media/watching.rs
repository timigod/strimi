use serde_json::json;

use crate::world::{ADA, HOUR, Place, World, code, each, film, show};

fn half(at: &'static str) -> Place {
    Place {
        ticks: HOUR / 2,
        played: false,
        at: Some(at),
    }
}

async fn part_way() -> World {
    let world = World::start().await;
    world
        .stand
        .add([film("one", "One", 1, 1), film("two", "Two", 2, 1)]);
    world.stand.add(show("road", "Long Road", 4, 2, 3));
    world.stand.place(ADA, "one", half("2026-12-10T10:00:00Z"));
    world
        .stand
        .place(ADA, "road-e1", half("2026-12-11T10:00:00Z"));
    world
        .stand
        .place(ADA, "road-e2", half("2026-12-12T10:00:00Z"));
    world
}

const UNDO: &str = "/api/me/continue-watching/undo";
const CLEAR: &str = "/api/me/continue-watching/clear";
const PREVIEW: &str = "/api/me/continue-watching/clear-preview";

fn remove(item: &str) -> String {
    format!("/api/me/continue-watching/{item}/remove")
}

#[tokio::test]
async fn a_show_is_taken_off_whole_and_comes_back_whole() {
    let world = part_way().await;
    let [_, ada, ben] = world.people().await;
    let (status, answer) = ada.post(&remove("road-e2"), json!({})).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        (&answer["kind"], &answer["removed"]),
        (&json!("tv"), &json!(2))
    );
    assert_eq!(world.stand.ticks(ADA, "road-e1"), 0);
    assert_eq!(world.stand.ticks(ADA, "road-e2"), 0);
    let home = ada.ok("/api/home").await;
    assert_eq!(each(&home["continueWatching"], "itemId"), ["one"]);
    let titles = "SELECT group_concat(DISTINCT media_type || tmdb_id) FROM continue_dismissals";
    assert_eq!(
        world.one::<String>(titles),
        "tv4",
        "the show, not its episode"
    );

    // A second tap says the same. Somebody else cannot undo it.
    let (_, again) = ada.post(&remove("road-e2"), json!({})).await;
    assert_eq!(again, answer);
    let undo = json!({ "operationId": answer["operationId"] });
    assert_eq!(ben.post(UNDO, undo.clone()).await.0, 404);
    let (status, answer) = ada.post(UNDO, undo.clone()).await;
    assert_eq!(status, 200);
    assert_eq!(
        answer,
        json!({ "ok": true, "restored": 2, "expired": false })
    );
    assert_eq!(world.stand.ticks(ADA, "road-e1"), HOUR / 2);
    assert_eq!(world.stand.ticks(ADA, "road-e2"), HOUR / 2);
    assert_eq!(ada.post(UNDO, undo).await.1["restored"], 2);
    let home = ada.ok("/api/home").await;
    assert_eq!(
        each(&home["continueWatching"], "itemId"),
        ["road-e2", "one"]
    );
    let (status, answer) = ada.post(&remove("two"), json!({})).await;
    assert_eq!((status, code(&answer)), (404, "not_in_continue_watching"));
}

#[tokio::test]
async fn an_undo_is_too_late_after_a_while_or_after_playing_again() {
    let world = part_way().await;
    let [_, ada, _] = world.people().await;
    let (_, answer) = ada.post(&remove("one"), json!({})).await;
    let undo = json!({ "operationId": answer["operationId"] });
    // Played again on a TV meanwhile. The newer place counts, and shows again.
    let newer = Place {
        ticks: HOUR,
        played: false,
        at: Some("2099-01-01T00:00:00Z"),
    };
    world.stand.place(ADA, "one", newer);
    let (_, answer) = ada.post(UNDO, undo).await;
    assert_eq!(
        (&answer["restored"], &answer["expired"]),
        (&json!(0), &json!(false))
    );
    assert_eq!(world.stand.ticks(ADA, "one"), HOUR);
    let home = ada.ok("/api/home").await;
    assert_eq!(home["continueWatching"][0]["itemId"], "one");

    let (_, answer) = ada.post(&remove("road-e1"), json!({})).await;
    world.run("UPDATE continue_dismissals SET dismissed_at = dismissed_at - 31000");
    let undo = json!({ "operationId": answer["operationId"] });
    let (status, answer) = ada.post(UNDO, undo).await;
    assert_eq!(status, 200);
    assert_eq!(
        answer,
        json!({ "ok": true, "restored": 0, "expired": true })
    );
    assert_eq!(world.stand.ticks(ADA, "road-e1"), 0);
}

#[tokio::test]
async fn what_is_playing_stays() {
    let world = part_way().await;
    let [_, ada, _] = world.people().await;
    let tv = json!({ "UserId": ADA, "NowPlayingItem": { "Id": "road-e2", "SeriesId": "road" } });
    world.stand.sessions.lock().unwrap().push(tv);
    let (status, answer) = ada.post(&remove("road-e1"), json!({})).await;
    assert_eq!((status, code(&answer)), (409, "playing_now"));
    let lease = world.watching("Ada", "one");
    assert_eq!(ada.post(&remove("one"), json!({})).await.0, 409);
    let preview = ada.ok(PREVIEW).await;
    assert_eq!(
        (
            &preview["total"],
            &preview["removable"],
            &preview["activePlaying"]
        ),
        (&json!(2), &json!(0), &json!(2))
    );
    world.run(&format!(
        "DELETE FROM watch_leases WHERE lease_id = '{lease}'"
    ));

    let preview = ada.ok(PREVIEW).await;
    assert_eq!(preview["removable"], 1);
    let (status, answer) = ada
        .post(CLEAR, json!({ "snapshot": preview["snapshot"] }))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        (&answer["cleared"], &answer["skippedActive"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(world.stand.ticks(ADA, "one"), 0);
    assert_eq!(world.stand.ticks(ADA, "road-e2"), HOUR / 2);

    // When nobody can say what is playing, nothing is taken off.
    world.stand.answer("GET /jf/Sessions", 500, json!([]));
    assert!(ada.post(&remove("road-e1"), json!({})).await.0 >= 500);
    assert_eq!(world.stand.ticks(ADA, "road-e1"), HOUR / 2);
}

#[tokio::test]
async fn clearing_takes_what_was_shown_or_nothing() {
    let world = part_way().await;
    let [_, ada, _] = world.people().await;
    let clear = |snapshot: &serde_json::Value| json!({ "snapshot": snapshot });
    let (status, answer) = ada.post(CLEAR, clear(&json!("made-up"))).await;
    assert_eq!((status, code(&answer)), (409, "continue_changed"));
    let preview = ada.ok(PREVIEW).await;
    world.stand.place(ADA, "two", half("2026-12-13T10:00:00Z"));
    let (status, answer) = ada.post(CLEAR, clear(&preview["snapshot"])).await;
    assert_eq!((status, code(&answer)), (409, "continue_changed"));
    assert_eq!(world.stand.ticks(ADA, "one"), HOUR / 2);

    // One that cannot be cleared puts the others back.
    let preview = ada.ok(PREVIEW).await;
    let fails = "POST /jf/UserItems/one/UserData";
    world.stand.answer(fails, 500, json!({}));
    assert!(ada.post(CLEAR, clear(&preview["snapshot"])).await.0 >= 500);
    for item in ["one", "two", "road-e1", "road-e2"] {
        assert_eq!(world.stand.ticks(ADA, item), HOUR / 2, "{item}");
    }
    let rows = "SELECT COUNT(*) FROM continue_dismissals";
    assert_eq!(world.one::<i64>(rows), 0);
    world.stand.answer_as_usual(fails);

    let preview = ada.ok(PREVIEW).await;
    assert_eq!(
        (&preview["total"], &preview["removable"]),
        (&json!(3), &json!(3))
    );
    let (_, answer) = ada.post(CLEAR, clear(&preview["snapshot"])).await;
    assert_eq!(
        (&answer["ok"], &answer["cleared"]),
        (&json!(true), &json!(3))
    );
    assert_eq!(ada.ok("/api/home").await["continueWatching"], json!([]));
    assert_eq!(
        ada.post(CLEAR, clear(&preview["snapshot"])).await.0,
        409,
        "used up"
    );
    let undo = json!({ "operationId": answer["operationId"] });
    assert_eq!(ada.post(UNDO, undo).await.1["restored"], 4);
    assert_eq!(world.stand.ticks(ADA, "two"), HOUR / 2);
}
