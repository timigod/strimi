//! Viewer scenarios against disposable databases and protocol stand-ins.
#![forbid(unsafe_code)]

#[path = "identity/authenticator.rs"]
mod authenticator;
#[allow(dead_code)]
#[path = "identity/world.rs"]
mod identity;
#[allow(dead_code)]
#[path = "media/world.rs"]
mod world;

use reqwest::Method;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{fs, path::Path};
use strimi_server::{
    diary,
    media::MediaType,
    progress::{Facts, State, Transfer, progress},
    util::now,
};
use world::{ADA, BEN, Browser, World, film, show};

const LEASE: &str = "/api/watch/leases";
const STATUS: &str = "/api/admin/acquire/status";
const PLAN: &str = "/api/admin/retention/plan";
const REPLACE: &str = "/api/media/replace";
const REMOVE: &str = "/api/owner/media/remove";

#[tokio::test]
async fn public_users_policy_hidden_on_create() {
    let w = identity::World::start().await;
    let mut owner = w.owner().await;
    w.join(&mut owner, "Ada").await;
    let policies = w.media.policies.lock().unwrap();
    assert_eq!(policies.len(), 1);
    assert_eq!(
        policies[0],
        json!({"IsAdministrator":false,"EnableVideoPlaybackTranscoding":true,
        "IsHidden":true,"IsHiddenRemotely":true,"EnableSharedDeviceControl":false})
    );
}

#[tokio::test]
async fn admin_mints_recovery_code_and_friend_adds_passkey() {
    let w = identity::World::start().await;
    let mut owner = w.owner().await;
    let (mut admin, _) = w.join(&mut owner, "Nora").await;
    let path = format!("/api/manage/friends/{}", admin.id().await);
    assert_eq!(owner.patch(&path, json!({"isAdmin":true})).await.0, 200);
    let (mut friend, _) = w.join(&mut admin, "Ada").await;
    let route = |id: String| format!("/api/manage/users/{id}/sign-in-code");
    let target = route(friend.id().await);
    assert_eq!(friend.post(&target, json!({})).await.0, 403);
    assert_eq!(admin.post(&route(owner.id().await), json!({})).await.0, 403);
    let (status, issued) = admin.post(&target, json!({})).await;
    assert_eq!(status, 200);
    assert!((895..=900).contains(&(issued["expiresAt"].as_i64().unwrap() - now())));
    let mut new = w.browser();
    let start = "/api/passkeys/add/start";
    assert_eq!(new.post(start, json!({})).await.0, 401);
    let code = json!({"code":issued["code"]});
    assert_eq!(new.post("/api/session", code.clone()).await.0, 204);
    assert_ne!(w.browser().post("/api/session", code).await.0, 204);
    let (_, options) = new.post(start, json!({})).await;
    let mut key = authenticator::Authenticator::new();
    let registration =
        json!({"ceremony":options["ceremony"],"response":key.create(&options["options"])});
    assert_eq!(
        new.post("/api/passkeys/add/finish", registration).await.0,
        200
    );
    let mut third = w.browser();
    assert_eq!(third.login(&mut key).await.0, 200);
    assert_eq!(third.id().await, friend.id().await);
}

fn source(id: &str, streams: Value) -> Value {
    json!({"Id":id,"RunTimeTicks":2*world::HOUR,"MediaStreams":streams})
}
fn streams() -> Value {
    json!([{"Index":0,"Type":"Video","Codec":"h264"},
        {"Index":1,"Type":"Audio","Codec":"eac3","Language":"eng","Channels":6},
        {"Index":2,"Type":"Subtitle","Language":"eng","Codec":"srt","IsDefault":true},
        {"Index":3,"Type":"Subtitle","Language":"eng","Codec":"pgssub","IsDefault":true},
        {"Index":4,"Type":"Subtitle","Language":"eng","Codec":"ass","Title":"SDH","IsHearingImpaired":true,"IsDefault":true}])
}
fn playback(w: &World, sources: Value) {
    w.stand.answer(
        "POST /jf/Items/one/PlaybackInfo",
        200,
        json!({"MediaSources":sources}),
    );
}
async fn watch(streams: Value) -> (World, Browser, Value) {
    let w = World::with(|c, _| c.gate_secret = Some("test-gate".into())).await;
    let [_, ada, _] = w.people().await;
    let mut item = film("one", "River", 1, 1);
    item["OriginalLanguage"] = json!("en");
    item["UserData"] = json!({"Played":false,"PlayCount":0,"PlaybackPositionTicks":123});
    w.stand
        .answer(&format!("GET /jf/Users/{ADA}/Items/one"), 200, item.clone());
    w.stand.add([item]);
    playback(&w, json!([source("a", streams)]));
    w.stand.answer(
        "GET /jf/Videos/one/master.m3u8",
        200,
        json!("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1024,CODECS=\"avc1,mp4a\"\nmain.m3u8\n"),
    );
    w.stand.answer(
        "GET /jf/Videos/one/main.m3u8",
        200,
        json!("#EXTM3U\n#EXTINF:4,\nvideo.ts\n"),
    );
    w.stand
        .answer("GET /jf/Videos/one/video.ts", 200, json!({}));
    let (status, lease) = ada.post(LEASE, json!({"itemId":"one"})).await;
    assert_eq!(status, 201, "{lease}");
    (w, ada, lease)
}
async fn master(ada: &Browser, lease: &Value) -> String {
    ada.ok(lease["masterUrl"].as_str().unwrap())
        .await
        .as_str()
        .unwrap()
        .to_owned()
}
#[tokio::test]
async fn airplay_locked_iphone_survives_past_90s() {
    let (w, ada, l) = watch(streams()).await;
    let master = master(&ada, &l).await;
    let playlist = master.lines().last().unwrap();
    let media = ada.ok(playlist).await;
    let segment = media.as_str().unwrap().lines().last().unwrap();
    let gate = || {
        ada.request(Method::GET, "/api/internal/stream-gate")
            .header("x-strimi-gate-secret", "test-gate")
            .header("x-forwarded-method", "GET")
            .header("x-forwarded-uri", segment)
    };
    // Age the live deadline by 40 seconds before every receiver request.
    for step in 0..6 {
        w.run("UPDATE watch_leases SET live_until=live_until-40");
        match step % 3 {
            0 => assert_eq!(gate().send().await.unwrap().status(), 200),
            1 => assert_eq!(ada.get(playlist).await.0, 200),
            _ => assert_eq!(ada.get(segment).await.0, 200),
        }
        assert!(w.one::<i64>("SELECT live_until FROM watch_leases") >= now() + 88);
    }
    w.run("UPDATE watch_leases SET live_until=unixepoch()+42,expires_at=unixepoch()+45");
    assert_eq!(ada.get(segment).await.0, 200);
    assert!(w.one::<bool>("SELECT live_until=expires_at FROM watch_leases"));
    w.run("UPDATE watch_leases SET live_until=unixepoch()");
    assert_eq!(gate().send().await.unwrap().status(), 403);
    w.run("UPDATE watch_leases SET live_until=unixepoch()+20, revoked_at=unixepoch()");
    assert_eq!(ada.get(segment).await.0, 403);
    w.run("UPDATE watch_leases SET revoked_at=NULL; UPDATE users SET revoked_at=unixepoch() WHERE name='Ada'");
    assert_eq!(ada.get(segment).await.0, 403);
}

#[tokio::test]
async fn english_movie_with_default_full_or_pgs_sub_starts_off() {
    let (_w, _, l) = watch(streams()).await;
    assert_eq!(l["subtitles"].as_array().unwrap().len(), 3);
    assert!(
        l["subtitles"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["isDefault"] == false)
    );
    assert!(l["burnInIndex"].is_null());
}
#[tokio::test]
async fn free_text_cannot_change_dialogue_or_turn_on_captions() {
    for title in ["Full Dialogue", "Full Dialogue + Signs & Songs"] {
        let (_, _, lease) = watch(json!([
            {"Index":0,"Type":"Video","Codec":"h264"},
            {"Index":1,"Type":"Audio","Language":"eng","Title":"Original English (No Commentary)"},
            {"Index":2,"Type":"Audio","Language":"fra","IsDefault":true},
            {"Index":3,"Type":"Subtitle","Language":"eng","Codec":"srt","Title":title,
                "IsHearingImpaired":true,"IsForced":false,"IsDefault":false}
        ]))
        .await;
        assert_eq!(lease["audio"][0]["index"], 1);
        assert_eq!(lease["audio"][0]["label"], "English");
        assert_eq!(lease["audio"][0]["selected"], true);
        assert_eq!(lease["subtitles"][0]["label"], "English, SDH");
        assert_eq!(lease["subtitles"][0]["isDefault"], false);
    }
}

#[tokio::test]
async fn alternate_audio_remaps_by_structured_role_across_sources() {
    for (flag, disposition, label) in [
        ("IsCommentary", "comment", "English, Commentary"),
        (
            "IsDescriptive",
            "visual_impaired",
            "English, Audio description",
        ),
    ] {
        let (w, ada, lease) = watch(json!([
            {"Index":0,"Type":"Video","Codec":"h264"},
            {"Index":1,"Type":"Audio","Language":"eng",flag:true,"IsDefault":true},
            {"Index":2,"Type":"Audio","Language":"eng"}
        ]))
        .await;
        assert_eq!(lease["audio"][0]["label"], label);
        assert_eq!(lease["audio"][1]["selected"], true);
        playback(
            &w,
            json!([source(
                "b",
                json!([
                    {"Index":0,"Type":"Video","Codec":"h264"},
                    {"Index":1,"Type":"Audio","Language":"eng"},
                    {"Index":7,"Type":"Audio","Language":"eng","Disposition":{disposition:true}}
                ])
            )]),
        );
        let (status, next) = ada
            .post(
                LEASE,
                json!({"itemId":"one","audioIndex":1,
            "replaces":{"leaseId":lease["leaseId"],"generation":1}}),
            )
            .await;
        assert_eq!(status, 201, "{next}");
        assert_eq!(next["audio"][1]["index"], 7);
        assert_eq!(next["audio"][1]["label"], label);
        assert_eq!(next["audio"][1]["selected"], true);
    }
}

#[tokio::test]
async fn english_movie_with_forced_signs_enables_forced() {
    let mut s = streams();
    s[2]["IsForced"] = json!(true);
    let (_w, _, l) = watch(s).await;
    let selected: Vec<_> = l["subtitles"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["isDefault"] == true)
        .map(|t| t["index"].clone())
        .collect();
    assert_eq!(selected, [2]);
    assert_eq!(l["subtitles"][0]["label"], "English, Signs");
}
#[tokio::test]
async fn und_language_english_movie_does_not_force_sdh() {
    for tag in [json!("und"), json!("mul"), Value::Null] {
        let mut s = streams();
        s[1]["Language"] = tag.clone();
        if tag == "und" {
            s[1]["LocalizedLanguage"] = json!("Undetermined");
        } else {
            s[1]["LocalizedLanguage"] = json!("English");
            s[1]["DisplayTitle"] = json!("English Dub");
        }
        let (_w, _, l) = watch(s).await;
        assert_eq!(l["audio"][0]["language"], "eng");
        assert!(
            l["subtitles"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["isDefault"] == false)
        );
    }
}
#[tokio::test]
async fn best_quality_5_1_audio_uses_clean_stereo() {
    let (w, ada, l) = watch(streams()).await;
    master(&ada, &l).await;
    let query = &w.stand.calls_to("GET /jf/Videos/one/master.m3u8")[0].query;
    assert_eq!(query["TranscodingMaxAudioChannels"], "2");
    assert_eq!(query["AudioBitrate"], "192000");
}
#[tokio::test]
async fn airplay_manifest_injects_webvtt_subtitles() {
    let (w, ada, l) = watch(streams()).await;
    let m = master(&ada, &l).await;
    assert!(m.contains("CODECS=\"avc1,mp4a\",SUBTITLES=\"subs\""));
    let renditions: Vec<_> = m
        .lines()
        .filter(|l| l.starts_with("#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\""))
        .collect();
    assert_eq!(renditions.len(), 2);
    for tag in renditions {
        let url = tag.split("URI=\"").nth(1).unwrap().trim_end_matches('"');
        assert!(url.starts_with("/stream/") && url.ends_with(".m3u8"));
        let p = ada.ok(url).await;
        let text = p.as_str().unwrap();
        assert!(text.contains("#EXTINF:7200.000,") && text.ends_with("#EXT-X-ENDLIST\n"));
        let vtt = text.lines().find(|s| s.starts_with("/stream/")).unwrap();
        assert!(
            l["subtitles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["captionsUrl"] == vtt)
        );
        w.stand.answer(
            "GET /jf/Videos/one/a/Subtitles/2/0/Stream.vtt",
            200,
            json!("WEBVTT\n"),
        );
        w.stand.answer(
            "GET /jf/Videos/one/a/Subtitles/4/0/Stream.vtt",
            200,
            json!("WEBVTT\n"),
        );
        assert_eq!(ada.ok(vtt).await, "WEBVTT\n");
    }
}

#[tokio::test]
async fn quality_change_locks_source_then_remaps_language_and_role() {
    let (w, ada, l) = watch(streams()).await;
    let mut other = streams();
    other[1]["Language"] = json!("jpn");
    other[3]["Title"] = json!("Commentary");
    other[3]["IsCommentary"] = json!(true);
    other.as_array_mut().unwrap().extend([
        json!({"Index":7,"Type":"Audio","Language":"eng"}),
        json!({"Index":8,"Type":"Subtitle","Codec":"pgssub","Language":"eng"}),
    ]);
    playback(
        &w,
        json!([source("b", other.clone()), source("a", streams())]),
    );
    let change = |generation| {
        json!({"itemId":"one","maxBitrate":500000,"audioIndex":1,"burnInIndex":3,
        "replaces":{"leaseId":l["leaseId"],"generation":generation}})
    };
    assert_eq!(ada.post(LEASE, change(1)).await.0, 201);
    assert_eq!(
        w.one::<String>("SELECT media_source_id FROM watch_leases"),
        "a"
    );
    playback(&w, json!([source("b", other)]));
    let (status, next) = ada.post(LEASE, change(2)).await;
    assert_eq!(status, 201);
    assert_eq!(next["burnInIndex"], 8);
    assert_eq!(next["audio"][1]["selected"], true);
}

async fn position(ada: &Browser, l: &Value, min: i64, paused: bool) {
    let body = json!({"leaseId":l["leaseId"],"generation":l["generation"],"title":"River",
        "durationMs":120*60_000,"positionMs":min*60_000,"paused":paused});
    assert_eq!(ada.post("/api/watch/progress", body).await.0, 204);
}
#[tokio::test]
async fn seeking_to_95_percent_does_not_auto_log_diary() {
    let (w, ada, l) = watch(streams()).await;
    position(&ada, &l, 114, true).await;
    diary::write_down(&w.app).await.unwrap();
    assert_eq!(
        w.one::<i64>("SELECT position_ms FROM watch_progress"),
        114 * 60_000
    );
    assert_eq!(w.one::<i64>("SELECT count(*) FROM diary_finishes"), 0);
    assert_eq!(w.one::<i64>("SELECT count(*) FROM diary_syncs"), 0);
    assert_eq!(
        w.one::<i64>("SELECT sum(mark_played) FROM playback_reports"),
        0
    );
    assert_eq!(ada.ok("/api/diary").await["entries"], json!([]));
    let (_, next) = ada.post(LEASE, json!({"itemId":"one"})).await;
    assert_eq!(next["resumeMs"], 114 * 60_000);
}

#[tokio::test]
async fn episode_completion_syncs_without_a_movie_diary_entry() {
    let (w, ada, l) = watch(streams()).await;
    w.run("UPDATE watch_leases SET item_kind='Episode', movie_tmdb_id=NULL");
    position(&ada, &l, 120, true).await;
    assert!(w.one::<bool>("SELECT watched FROM watch_leases"));
    assert_eq!(w.one::<i64>("SELECT count(*) FROM diary_finishes"), 0);
}

#[tokio::test]
async fn final_frame_replays_from_start_without_claiming_a_watch() {
    let (w, ada, l) = watch(streams()).await;
    let end = 120 * 60_000;
    let saved = json!({"leaseId":l["leaseId"],"generation":l["generation"],"title":"River",
        "durationMs":end,"positionMs":end-100,"paused":true});
    assert_eq!(ada.post("/api/watch/progress", saved).await.0, 204);
    assert_eq!(
        w.one::<i64>("SELECT position_ms FROM watch_progress"),
        i64::from(end - 100)
    );
    assert_eq!(w.one::<i64>("SELECT count(*) FROM diary_finishes"), 0);
    let (_, next) = ada.post(LEASE, json!({"itemId":"one"})).await;
    assert_eq!(next["resumeMs"], 0);
}

#[tokio::test]
async fn diary_not_me_on_web_watch_restores_unwatched_and_clears_progress() {
    let (w, ada, l) = watch(streams()).await;
    w.elapsed(l["leaseId"].as_str().unwrap(), 60);
    position(&ada, &l, 60, true).await;
    w.stand.answer(
        "POST /jf/Items/one/PlaybackInfo",
        200,
        json!({"PlaySessionId":"upstream-revision","MediaSources":[source("a", streams())]}),
    );
    let (status, next) = ada.post(LEASE, json!({"itemId":"one"})).await;
    assert_eq!(status, 201);
    w.elapsed(next["leaseId"].as_str().unwrap(), 54);
    position(&ada, &next, 114, false).await;
    assert_eq!(w.one::<i64>("SELECT movie_tmdb_id FROM diary_finishes"), 1);
    let local = next["leaseId"].as_str().unwrap();
    assert_ne!(local, "upstream-revision");
    assert_eq!(
        w.one::<String>("SELECT lease_id FROM watch_progress"),
        local
    );
    assert_eq!(
        w.one::<String>("SELECT play_session_id FROM diary_finishes"),
        local
    );
    assert_eq!(
        w.one::<String>("SELECT upstream_play_session_id FROM diary_finishes"),
        "upstream-revision"
    );
    w.stand.answer(
        "GET /jf/Items",
        200,
        json!({"Items":[],"TotalRecordCount":0}),
    );
    diary::write_down(&w.app).await.unwrap();
    assert_eq!(w.one::<i64>("SELECT attempts FROM diary_finishes"), 1);
    w.run("UPDATE diary_finishes SET next_attempt_at=0");
    w.stand.answer_as_usual("GET /jf/Items");
    diary::write_down(&w.app).await.unwrap();
    let id = w.one::<String>("SELECT id FROM diary_entries");
    assert_eq!(
        w.one::<String>("SELECT play_session_id FROM diary_entries"),
        local
    );
    assert_eq!(
        w.one::<String>("SELECT upstream_play_session_id FROM diary_entries"),
        "upstream-revision"
    );
    let restore = "POST /jf/Strimi/RestoreWatchState";
    w.stand.answer(restore, 204, Value::Null);
    assert_eq!(
        ada.post(&format!("/api/diary/{id}/undo"), json!({}))
            .await
            .0,
        200
    );
    diary::restore_places(&w.app).await.unwrap();
    assert_eq!(w.one::<i64>("SELECT restore_pending FROM diary_entries"), 0);
    assert_eq!(
        w.one::<String>("SELECT play_session_id FROM suppressed_sessions"),
        local
    );
    position(&ada, &next, 115, true).await;
    assert_eq!(w.one::<i64>("SELECT count(*) FROM watch_progress"), 0);
    let calls = w.stand.calls_to(restore);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].body["playSessionId"], "upstream-revision");
    assert_eq!(
        calls[0].body["preState"],
        json!({"played":false,"playCount":0,"lastPlayedDate":null,"playbackPositionTicks":123})
    );
}

#[tokio::test]
async fn missing_movie_stays_visible_after_finish_retries() {
    let (w, ada, l) = watch(streams()).await;
    w.elapsed(l["leaseId"].as_str().unwrap(), 110);
    position(&ada, &l, 110, false).await;
    w.stand.answer(
        "GET /jf/Items",
        200,
        json!({"Items":[{"Id":"one","Type":"Movie"}],"TotalRecordCount":1}),
    );
    for _ in 0..10 {
        w.run("UPDATE diary_finishes SET next_attempt_at=0");
        diary::write_down(&w.app).await.unwrap();
    }
    assert_eq!(w.one::<i64>("SELECT attempts FROM diary_finishes"), 8);
    assert_eq!(
        ada.ok("/api/diary").await["failedFinishes"][0]["itemId"],
        "one"
    );
}

#[tokio::test]
async fn csv_round_trip_keeps_two_same_day_watches() {
    let w = World::start().await;
    w.stand.add([film("one", "River", 1, 1)]);
    let [_, ada, ben] = w.people().await;
    for rating in [3, 4] {
        assert_eq!(ada.post("/api/diary",json!({"tmdbId":1,"title":"River","year":"2024","watchedDate":"2026-12-01","rating":rating})).await.0,201);
    }
    let csv = ada
        .request(Method::GET, "/api/diary/export.csv")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    for expected in [2, 0] {
        let result: Value = ben
            .request(Method::POST, "/api/diary/import.csv")
            .header("content-type", "text/csv")
            .body(csv.clone())
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(result["imported"], expected, "{result}");
        assert_eq!(
            ben.ok("/api/diary").await["entries"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
}

#[tokio::test]
async fn infuse_icloud_five_devices_never_lock_out_web_signin() {
    let w = World::start().await;
    let [_, ada, ben] = w.people().await;
    w.run("UPDATE users SET device_limit=1 WHERE name='Ben'");
    assert_eq!(ben.post("/api/connect/app-login", json!({})).await.0, 409);
    assert_eq!(ada.post("/api/connect/app-login", json!({})).await.0, 200);
    *w.stand.devices.lock().unwrap()=(0..5).map(|i|json!({"Id":format!("apple-{i}"),"LastUserId":ADA,"Name":"TV","AppName":"Infuse-Library"})).collect();
    let second = w.person("Ada", Some(ADA)).await;
    assert_eq!(second.ok("/api/session").await["user"]["name"], "Ada");
    let id = w.one::<String>("SELECT id FROM users WHERE name='Ada'");
    assert_eq!(w.app.device_slots(&id).await.unwrap(), 3);
}

#[test]
fn season_episode_progress_key_distinguishes_s1e1_and_s2e1() {
    let half = |s| Transfer {
        episode: Some(1),
        season: Some(s),
        size: 100.,
        left: 50.,
        ends_at: None,
        state: State::Downloading,
    };
    let facts = Facts {
        refilling: false,
        media_type: MediaType::Tv,
        failed: false,
        available: false,
        watchable: false,
        done: 0,
        total: 2,
        released: true,
        requested_at: 1,
        transfers: vec![half(1), half(1), half(2)],
    };
    assert_eq!(progress(&facts, 200).percent, Some(50));
}
fn movie(id: i64) -> Value {
    json!({"mediaType":"movie","tmdbId":id})
}
#[tokio::test]
async fn shared_unfindable_request_personal_withdraw_frees_quota() {
    let w = World::full().await;
    let [owner, ada, ben] = w.people().await;
    for id in 1..=6 {
        w.stand.answer(
            &format!("GET /seerr/api/v1/movie/{id}"),
            200,
            json!({"id":id,"title":"River","releaseDate":"2020-01-01"}),
        );
    }
    w.stand.answer("POST /seerr/api/v1/request", 201, json!({}));
    for id in 1..=5 {
        assert_eq!(ada.post("/api/requests", movie(id)).await.0, 201);
    }
    let join = |id| json!({"mediaType":"movie","tmdbId":id,"join":true});
    assert_eq!(
        ada.ok("/api/catalog/movie/1").await["request"]["canJoin"],
        false
    );
    let page = ben.ok("/api/catalog/movie/1").await;
    assert_eq!(page["request"]["canJoin"], true);
    assert!(page["addedBy"].is_null());
    assert_eq!(ben.post("/api/requests", join(1)).await.0, 201);
    assert_eq!(w.stand.calls_to("POST /seerr/api/v1/request").len(), 5);
    let shared = ben.ok("/api/catalog/movie/1").await;
    assert_eq!(shared["request"]["canWithdraw"], true);
    assert!(shared["addedBy"].is_null());
    w.run("UPDATE users SET is_admin=1 WHERE name='Ben'");
    assert!(ben.ok("/api/catalog/movie/1").await["addedBy"].is_null());
    let page = owner.ok("/api/catalog/movie/1").await;
    let mut names: Vec<_> = page["addedBy"].as_str().unwrap().split(", ").collect();
    names.sort_unstable();
    assert_eq!(names, ["Ada", "Ben"]);
    assert_eq!(ben.post("/api/requests", movie(6)).await.0, 201);
    assert_eq!(
        ada.post("/api/requests", join(6)).await.1["code"],
        "unwatched_limit"
    );
    assert_eq!(ada.post("/api/requests", movie(6)).await.0, 409);
    let request = &ada.ok("/api/catalog/movie/1").await["request"];
    assert_eq!(request["canWithdraw"], true);
    assert_eq!(request["canCancel"], false);
    assert_eq!(
        ada.post("/api/requests/cancel", movie(1)).await.1["withdrawn"],
        true
    );
    assert_eq!(ada.ok("/api/requests/activity").await["unwatchedCount"], 4);
    assert_eq!(ben.ok("/api/requests/activity").await["unwatchedCount"], 2);
    let page = ben.ok("/api/catalog/movie/1").await;
    assert_eq!(page["request"]["canCancel"], true);
    assert_eq!(page["request"]["wished"], true);
    assert_eq!(page["request"]["canJoin"], false);
    assert!(page["addedBy"].is_null());
    assert_eq!(ada.post("/api/requests", movie(6)).await.0, 201);
    assert_eq!(
        w.one::<String>(
            "SELECT name FROM users JOIN wishes ON users.id=wishes.user_id WHERE tmdb_id=1"
        ),
        "Ben"
    );
    assert!(
        !w.stand
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.what.starts_with("DELETE "))
    );
}

#[tokio::test]
async fn owner_removal_blocks_active_viewer() {
    let w = World::start().await;
    let [owner, ada, _] = w.people().await;
    w.stand.add([film("one", "River", 1, 1)]);
    let mut force = movie(1);
    force["force"] = json!(true);
    w.watching("Ada", "one");
    for upstream in [false, true] {
        if upstream {
            w.run("UPDATE watch_leases SET revoked_at=unixepoch()");
            w.stand
                .sessions
                .lock()
                .unwrap()
                .push(json!({"NowPlayingItem":{"Id":"one","Type":"Movie"}}));
        }
        for request in [movie(1), force.clone()] {
            let (status, body) = owner.post(REMOVE, request).await;
            assert_eq!(status, 409);
            assert_eq!(body["error"]["code"], "currently_playing");
        }
        assert_eq!(ada.post(REMOVE, force.clone()).await.0, 403);
        assert!(w.stand.calls_to("DELETE /jf/Items/one").is_empty());
    }
    w.stand.sessions.lock().unwrap().clear();
    let (status, reply) = owner.post(REMOVE, force).await;
    assert_eq!(status, 409);
    assert_eq!(reply["error"]["code"], "unverified_files");
    assert!(w.stand.calls_to("DELETE /jf/Items/one").is_empty());
}

#[tokio::test]
async fn unmanaged_movie_and_multi_season_series_never_authorize_deletion() {
    let w = World::start().await;
    assert!(w.app.config.acquire.is_none());
    let [owner, _, _] = w.people().await;
    let dir = tempfile::tempdir().unwrap();
    let paths =
        ["Film.mkv", "Season 01/One.mkv", "Season 02/Two.mkv"].map(|name| dir.path().join(name));
    w.stand
        .add([disk_item(film("film", "Film", 7, 1), &paths[0])]);
    let mut rows = show("river", "River", 10, 1, 2);
    rows[1]["ChildCount"] = json!(1);
    rows[1]["RecursiveItemCount"] = json!(1);
    rows.push(json!({"Id":"river-s2","Name":"Season 2","Type":"Season","SeriesId":"river","IndexNumber":2,"RecursiveItemCount":1,"ChildCount":1}));
    rows[2] = disk_item(rows[2].clone(), &paths[1]);
    rows[3] = disk_item(rows[3].clone(), &paths[2]);
    rows[3]["ParentIndexNumber"] = json!(2);
    rows[3]["IndexNumber"] = json!(1);
    w.stand.add(rows);
    for (kind, id, item) in [("movie", 7, "film"), ("tv", 10, "river")] {
        for request in [
            json!({"mediaType":kind,"tmdbId":id}),
            json!({"mediaType":kind,"itemId":item,"force":true}),
        ] {
            let (status, reply) = owner.post(REMOVE, request).await;
            assert_eq!(status, 409, "{reply}");
            assert_eq!(reply["error"]["code"], "unverified_files");
            assert!(
                reply["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("manages all")
            );
        }
    }
    for path in paths {
        assert_eq!(fs::read(path).unwrap(), b"film");
    }
    assert!(
        w.stand
            .calls
            .lock()
            .unwrap()
            .iter()
            .all(|c| !c.what.starts_with("DELETE "))
    );
}

async fn native(root: &Path) -> World {
    native_with_retention(root, false).await
}
async fn native_with_retention(root: &Path, execute: bool) -> World {
    World::with(|c,around|{
        around.tmdb(&mut c.services);
        c.acquire=Some(strimi_acquire::AcquireConfig::from_json(&json!({"roots":{
            "movies_dir":root.join("movies"),"tv_dir":root.join("tv"),"staging_dir":root.join("stage")},
            "retention":{"low_pct":0.0,"high_pct":0.000001,"execute":execute}}).to_string()).unwrap());
    }).await
}
fn inventory(w: &World, viewers: &[&str], rows: &[Value]) {
    w.stand.answer(
        "GET /jf/Users",
        200,
        json!(
            viewers
                .iter()
                .map(|id| json!({"Id":id}))
                .collect::<Vec<_>>()
        ),
    );
    for viewer in viewers {
        w.stand.answer(
            &format!("GET /jf/Users/{viewer}/Items"),
            200,
            json!({"Items":rows,"TotalRecordCount":rows.len()}),
        );
    }
}
fn disk_item(mut row: Value, path: &Path) -> Value {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, b"film").unwrap();
    row["DateCreated"] = json!("2020-01-01T00:00:00Z");
    row["Path"] = json!(path);
    row["UserData"] =
        json!({"IsFavorite":false,"Played":false,"PlayCount":0,"PlaybackPositionTicks":0});
    row
}
#[tokio::test]
async fn local_web_lease_protects_movie_until_stopped_even_without_upstream_playback() {
    let d = tempfile::tempdir().unwrap();
    let w = native_with_retention(d.path(), true).await;
    let [owner, ada, _] = w.people().await;
    // Finish the startup tick before making the movie reclaimable.
    owner.ok(STATUS).await;
    let path = d.path().join("movies/River [tmdbid-1]/film.mkv");
    let item = disk_item(film("one", "River", 1, 1), &path);
    inventory(&w, &[ADA], &[item]);
    assert_eq!(owner.ok(PLAN).await["evictions"][0]["tmdbId"], 1);
    let local = w.watching("Ada", "one");
    assert!(w.stand.sessions.lock().unwrap().is_empty());
    let run = || owner.post("/api/admin/retention/run", json!({"execute":true}));
    let preview = owner.ok(PLAN).await;
    assert_eq!(preview["complete"], true, "{preview}");
    assert_eq!(preview["evictions"], json!([]));
    let (status, result) = run().await;
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["complete"], true);
    assert_eq!(result["evictions"], json!([]));
    assert_eq!(fs::read(&path).unwrap(), b"film");
    assert_eq!(
        ada.post("/api/watch/stop", json!({"leaseId":local,"generation":1}))
            .await
            .0,
        204
    );
    assert_eq!(owner.ok(PLAN).await["evictions"][0]["tmdbId"], 1);
    // A playback start racing the final check must be able to veto unlink.
    let starting = w.app.playback.read().await;
    assert_eq!(run().await.1["freedBytes"], 0);
    assert!(path.exists());
    drop(starting);
    assert_eq!(run().await.1["freedBytes"], 4);
    assert!(!path.exists());
}

fn unavailable_season(w: &World, id: i64) {
    w.stand.answer(
        &format!("GET /tmdb/tv/{id}"),
        200,
        json!({
            "id":id,"name":"River","first_air_date":"2020-01-01",
            "seasons":[{"season_number":1,"episode_count":1,"air_date":"2020-01-01"},
                       {"season_number":2,"episode_count":1,"air_date":"2021-01-01"}]
        }),
    );
    w.stand
        .answer(&format!("GET /tmdb/tv/{id}/season/1"), 503, json!({}));
}

fn no_request_left(w: &World, id: i64) {
    for table in [
        "pending_requests",
        "external_requesters",
        "wishes",
        "request_withdrawals",
    ] {
        assert_eq!(
            w.one::<i64>(&format!("SELECT count(*) FROM {table} WHERE tmdb_id={id}")),
            0,
            "{table}"
        );
    }
}

#[tokio::test]
async fn pending_only_cancellation_does_not_need_worker_acceptance() {
    let d = tempfile::tempdir().unwrap();
    let w = native(d.path()).await;
    let [_, ada, _] = w.people().await;
    unavailable_season(&w, 74);
    assert!(
        ada.post(
            "/api/requests",
            json!({"mediaType":"tv","tmdbId":74,"seasons":[1]})
        )
        .await
        .0 >= 500
    );
    assert_eq!(w.one::<i64>("SELECT count(*) FROM pending_requests"), 1);
    assert_eq!(
        ada.post(
            "/api/requests/cancel",
            json!({"mediaType":"tv","tmdbId":74})
        )
        .await,
        (200, json!({"ok":true}))
    );
    no_request_left(&w, 74);
}

#[tokio::test]
async fn pending_only_cancellation_needs_no_external_delete() {
    let w = World::full().await;
    let [_, ada, ben] = w.people().await;
    let detail = "GET /seerr/api/v1/movie/74";
    w.stand.answer(
        detail,
        200,
        json!({"id":74,"title":"River","releaseDate":"2020-01-01"}),
    );
    w.stand.answer("POST /seerr/api/v1/request", 503, json!({}));
    assert!(ada.post("/api/requests", movie(74)).await.0 >= 500);
    assert_eq!(w.one::<i64>("SELECT count(*) FROM pending_requests"), 1);
    w.stand.answer(detail, 503, json!({}));
    let cancel = "/api/requests/cancel";
    assert_eq!(ben.post(cancel, movie(74)).await.0, 403);
    assert_eq!(ada.post(cancel, movie(74)).await, (200, json!({"ok":true})));
    no_request_left(&w, 74);
}

#[tokio::test]
async fn withdrawal_merges_overlapping_retries_at_the_earliest_deadline() {
    let d = tempfile::tempdir().unwrap();
    let w = native(d.path()).await;
    let [_, ada, _] = w.people().await;
    w.asked("Ada", "tv", 72, 300);
    w.asked("Ben", "tv", 72, 200);
    w.asked("Timi", "tv", 72, 100);
    w.run("INSERT INTO pending_requests SELECT id,'tv',72,'[1]','[1,2]',10,2 FROM users WHERE name='Ada';
           INSERT INTO pending_requests SELECT id,'tv',72,'[1]','[1,2]',20,3 FROM users WHERE name='Ben';
           INSERT INTO pending_requests SELECT id,'tv',72,'[2]','[1,2]',30,4 FROM users WHERE name='Ada';");
    assert_eq!(
        ada.post(
            "/api/requests/cancel",
            json!({"mediaType":"tv","tmdbId":72})
        )
        .await
        .1["withdrawn"],
        true
    );
    let retries = w.one::<String>(
        "SELECT json_group_array(json_array(name,seasons,expected,next_attempt_at,attempts) ORDER BY seasons)
         FROM pending_requests JOIN users ON id=user_id");
    assert_eq!(
        retries,
        json!([
            ["Ben", "[1]", "[1,2]", 10, 3],
            ["Ben", "[2]", "[1,2]", 30, 4]
        ])
        .to_string()
    );
}

#[tokio::test]
async fn shared_pending_season_survives_withdrawal_and_retries_once() {
    use tokio::time::{Duration, sleep, timeout};
    let d = tempfile::tempdir().unwrap();
    let w = native(d.path()).await;
    let [_, ada, ben] = w.people().await;
    let db = Connection::open(w.app.config.data_dir.join("acquire.db")).unwrap();
    // Count attempts to insert too, since a repeated order would update the same key.
    db.execute_batch(
        "CREATE TABLE orders(id INTEGER, season INTEGER);
        CREATE TRIGGER record_order BEFORE INSERT ON acquire_seasons BEGIN
          INSERT INTO orders VALUES(new.tmdb_id,new.season_number);
        END;",
    )
    .unwrap();
    for id in [72, 73] {
        unavailable_season(&w, id);
        assert!(
            ada.post(
                "/api/requests",
                json!({"mediaType":"tv","tmdbId":id,"seasons":[1]})
            )
            .await
            .0 >= 500
        );
        assert_eq!(
            ben.post(
                "/api/requests",
                json!({"mediaType":"tv","tmdbId":id,"join":true})
            )
            .await
            .0,
            201
        );
    }
    let cancel = "/api/requests/cancel";
    let title = json!({"mediaType":"tv","tmdbId":72});
    let retry = || {
        w.one::<String>("SELECT json_array(seasons,expected,next_attempt_at,attempts) FROM pending_requests WHERE tmdb_id=72")
    };
    let saved = retry();
    assert_eq!(
        ada.post(cancel, title.clone()).await,
        (200, json!({"ok":true,"withdrawn":true}))
    );
    assert_eq!(retry(), saved);
    for table in ["pending_requests", "external_requesters", "wishes"] {
        let subscribers = w.one::<String>(&format!(
            "SELECT group_concat(name) FROM users JOIN {table} ON users.id=user_id WHERE tmdb_id=72"
        ));
        assert_eq!(subscribers, "Ben", "{table}");
    }
    for id in [72, 73] {
        for sn in [1, 2] {
            w.stand.answer(
                &format!("GET /tmdb/tv/{id}/season/{sn}"),
                200,
                json!({"episodes":[{"id":100*id+sn,"episode_number":1,"air_date":"2021-01-01"}]}),
            );
        }
    }
    w.run("UPDATE pending_requests SET next_attempt_at=0");
    let task = tokio::spawn(strimi_server::requests::run(w.app.clone()));
    timeout(Duration::from_secs(10), async {
        while w.one::<i64>("SELECT count(*) FROM pending_requests") != 0 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    task.abort();
    let orders: String = db
        .query_row(
            "SELECT json_group_array(json_array(id,season) ORDER BY id) FROM orders",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(orders, "[[72,1],[73,1]]");
    assert_eq!(ben.post(cancel, title).await, (200, json!({"ok":true})));
    no_request_left(&w, 72);
    assert_eq!(
        w.one::<i64>("SELECT count(*) FROM wishes WHERE tmdb_id=73"),
        2
    );
}

#[tokio::test]
async fn pending_retry_skips_revoked_co_requester_and_survives_holder_revocation() {
    use tokio::time::{Duration, sleep, timeout};
    let d = tempfile::tempdir().unwrap();
    let w = native(d.path()).await;
    let [owner, ada, ben] = w.people().await;
    let cara = w.person("Cara", None).await;
    let ada_id = w.one::<String>("SELECT id FROM users WHERE name='Ada'");
    let cara_id = w.one::<String>("SELECT id FROM users WHERE name='Cara'");
    let db = Connection::open(w.app.config.data_dir.join("acquire.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE orders(id INTEGER, season INTEGER);
        CREATE TRIGGER record_order BEFORE INSERT ON acquire_seasons BEGIN
          INSERT INTO orders VALUES(new.tmdb_id,new.season_number);
        END;",
    )
    .unwrap();
    // Case A: Withdrawal skips an earlier revoked co-requester and hands off to active Ben.
    w.asked("Cara", "tv", 71, 300);
    w.asked("Ada", "tv", 71, 200);
    w.asked("Ben", "tv", 71, 100);
    w.run(
        "INSERT INTO pending_requests SELECT id,'tv',71,'[1]','[1]',10,1 FROM users WHERE name='Ada'",
    );
    assert_eq!(
        owner
            .post(&format!("/api/manage/friends/{cara_id}/revoke"), json!({}))
            .await
            .0,
        200
    );
    assert_eq!(
        ada.post(
            "/api/requests/cancel",
            json!({"mediaType":"tv","tmdbId":71})
        )
        .await,
        (200, json!({"ok":true,"withdrawn":true}))
    );
    assert_eq!(
        w.one::<String>(
            "SELECT group_concat(name) FROM users JOIN pending_requests ON id=user_id WHERE tmdb_id=71"
        ),
        "Ben"
    );
    // Clear TV 71 before Case B.
    assert_eq!(
        ben.post(
            "/api/requests/cancel",
            json!({"mediaType":"tv","tmdbId":71})
        )
        .await
        .0,
        200
    );
    // Case B: Revoking holder Ada transfers shared TV 72 to active Ben and clears solo TV 75.
    for id in [72, 75] {
        unavailable_season(&w, id);
        assert!(
            ada.post(
                "/api/requests",
                json!({"mediaType":"tv","tmdbId":id,"seasons":[1]})
            )
            .await
            .0 >= 500
        );
    }
    assert_eq!(
        ben.post(
            "/api/requests",
            json!({"mediaType":"tv","tmdbId":72,"join":true})
        )
        .await
        .0,
        201
    );
    assert_eq!(
        owner
            .post(&format!("/api/manage/friends/{ada_id}/revoke"), json!({}))
            .await
            .0,
        200
    );
    assert_eq!(
        w.one::<String>(
            "SELECT group_concat(name) FROM users JOIN pending_requests ON id=user_id WHERE tmdb_id=72"
        ),
        "Ben"
    );
    assert_eq!(
        w.one::<i64>("SELECT count(*) FROM pending_requests WHERE tmdb_id=75"),
        0
    );
    let shared_page = ben.ok("/api/catalog/tv/72").await;
    assert_eq!(shared_page["request"]["canCancel"], true, "{shared_page}");
    assert_eq!(
        shared_page["request"]["canWithdraw"], false,
        "{shared_page}"
    );
    let solo_page = ben.ok("/api/catalog/tv/75").await;
    assert!(solo_page["request"]["phase"].is_null(), "{solo_page}");
    // Even if a pre-upgrade DB holds a revoked user's pending_requests row, desk ignores it.
    w.run(
        "INSERT INTO external_requesters SELECT id,'tv',75,0 FROM users WHERE name='Ada';
         INSERT INTO pending_requests SELECT id,'tv',75,'[1]','[1]',0,1 FROM users WHERE name='Ada';",
    );
    w.app.forget_board();
    let legacy_solo = ben.ok("/api/catalog/tv/75").await;
    assert!(legacy_solo["request"]["phase"].is_null(), "{legacy_solo}");
    w.run("DELETE FROM external_requesters WHERE tmdb_id=75");
    for sn in [1, 2] {
        w.stand.answer(
            &format!("GET /tmdb/tv/72/season/{sn}"),
            200,
            json!({"episodes":[{"id":7200+sn,"episode_number":1,"air_date":"2021-01-01"}]}),
        );
    }
    w.run("UPDATE pending_requests SET next_attempt_at=0");
    let task = tokio::spawn(strimi_server::requests::run(w.app.clone()));
    timeout(Duration::from_secs(10), async {
        while w.one::<i64>("SELECT count(*) FROM pending_requests") != 0 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    task.abort();
    let orders: String = db
        .query_row(
            "SELECT json_group_array(json_array(id,season) ORDER BY id) FROM orders",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(orders, "[[72,1]]");
    drop(cara);
}

#[tokio::test]
async fn pending_only_partial_season_refill_can_cancel_and_withdraw_without_downloading() {
    use tokio::time::{Duration, sleep, timeout};
    let d = tempfile::tempdir().unwrap();
    let w = native(d.path()).await;
    let [owner, ada, ben] = w.people().await;
    let db = Connection::open(w.app.config.data_dir.join("acquire.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE orders(id INTEGER, season INTEGER);
        CREATE TRIGGER record_order BEFORE INSERT ON acquire_seasons BEGIN
          INSERT INTO orders VALUES(new.tmdb_id,new.season_number);
        END;",
    )
    .unwrap();
    // Show 9101 has 3 of 8 episodes indexed on disk, with no worker season yet.
    let mut rows = show("ferry", "Night Ferry", 9101, 1, 3);
    let paths: Vec<_> = (1..=3)
        .map(|ep| {
            d.path()
                .join(format!("tv/Night Ferry [tmdbid-9101]/Season 01/ep{ep}.mkv"))
        })
        .collect();
    for (row, path) in rows[2..].iter_mut().zip(&paths) {
        *row = disk_item(row.clone(), path);
    }
    w.stand.add(rows);
    w.stand.answer(
        "GET /tmdb/tv/9101",
        200,
        json!({
            "id": 9101,
            "name": "Night Ferry",
            "first_air_date": "2020-01-01",
            "seasons": [{"season_number": 1, "episode_count": 8, "air_date": "2020-01-01"}]
        }),
    );
    w.stand.answer("GET /tmdb/tv/9101/season/1", 503, json!({}));
    let ask = "/api/requests";
    let cancel = "/api/requests/cancel";
    let hub = "/api/catalog/tv/9101";
    let title = json!({"mediaType":"tv","tmdbId":9101});
    // Ada requests remaining episodes during a temporary TMDB 503 outage.
    assert!(
        ada.post(ask, json!({"mediaType":"tv","tmdbId":9101,"seasons":[1]}))
            .await
            .0
            >= 500
    );
    assert_eq!(
        w.one::<i64>("SELECT count(*) FROM pending_requests WHERE tmdb_id=9101"),
        1
    );
    let after = ada.ok(hub).await;
    assert_eq!(after["request"]["phase"], "searching", "{after}");
    assert_eq!(after["request"]["canCancel"], true, "{after}");
    assert_eq!(after["request"]["canRequest"], false, "{after}");
    assert_eq!(
        after["library"]["seasons"][0]["availableCount"], 3,
        "{after}"
    );
    assert_eq!(
        after["library"]["seasons"][0]["status"], "partial",
        "{after}"
    );
    assert_eq!(after["library"]["seasons"][0]["refilling"], true, "{after}");
    // Ben sees Join and cannot cancel Ada's request; Ada cancels cleanly (HTTP 200).
    assert_eq!(ben.ok(hub).await["request"]["canJoin"], true);
    assert_eq!(ben.post(cancel, title.clone()).await.0, 403);
    assert_eq!(
        ada.post(cancel, title.clone()).await,
        (200, json!({"ok":true}))
    );
    no_request_left(&w, 9101);
    for path in &paths {
        assert_eq!(fs::read(path).unwrap(), b"film");
    }
    // Now verify shared withdrawal on the same pending-only partial refill:
    // Ada requests during 503, Ben joins, Ada leaves, retry transfers to Ben and runs once on recovery.
    assert!(
        ada.post(ask, json!({"mediaType":"tv","tmdbId":9101,"seasons":[1]}))
            .await
            .0
            >= 500
    );
    assert_eq!(
        ben.post(ask, json!({"mediaType":"tv","tmdbId":9101,"join":true}))
            .await
            .0,
        201
    );
    assert_eq!(ada.ok(hub).await["request"]["canWithdraw"], true);
    assert_eq!(
        ada.post(cancel, title.clone()).await,
        (200, json!({"ok":true,"withdrawn":true}))
    );
    assert_eq!(
        w.one::<String>(
            "SELECT group_concat(name) FROM users JOIN pending_requests ON id=user_id WHERE tmdb_id=9101"
        ),
        "Ben"
    );
    assert_eq!(ben.ok(hub).await["request"]["canCancel"], true);
    // Recover TMDB metadata and let reconciler deliver Ben's single retry.
    let episodes: Vec<_> = (1..=8)
        .map(|ep| json!({"id":91010+ep,"episode_number":ep,"air_date":"2020-01-01"}))
        .collect();
    w.stand.answer(
        "GET /tmdb/tv/9101/season/1",
        200,
        json!({"episodes": episodes}),
    );
    w.run("UPDATE pending_requests SET next_attempt_at=0");
    let task = tokio::spawn(strimi_server::requests::run(w.app.clone()));
    timeout(Duration::from_secs(10), async {
        while w.one::<i64>("SELECT count(*) FROM pending_requests") != 0 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    task.abort();
    assert_eq!(
        db.query_row(
            "SELECT json_group_array(json_array(id,season)) FROM orders",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "[[9101,1]]"
    );
    // Also verify cancelling a pending-only Season 2 retry when Season 1 is already ready in worker
    // clears pending_requests without removing Season 1's existing files or queueing Season 2.
    db.execute_batch(
        "UPDATE acquire_titles SET status='ready' WHERE tmdb_id=9101;
         UPDATE acquire_seasons SET status='ready', ready_episodes=8 WHERE tmdb_id=9101 AND season_number=1;",
    )
    .unwrap();
    w.stand.answer(
        "GET /tmdb/tv/9101",
        200,
        json!({
            "id": 9101,
            "name": "Night Ferry",
            "first_air_date": "2020-01-01",
            "seasons": [
                {"season_number": 1, "episode_count": 8, "air_date": "2020-01-01"},
                {"season_number": 2, "episode_count": 6, "air_date": "2021-01-01"}
            ]
        }),
    );
    w.stand.answer("GET /tmdb/tv/9101/season/2", 503, json!({}));
    assert!(
        ben.post(ask, json!({"mediaType":"tv","tmdbId":9101,"seasons":[2]}))
            .await
            .0
            >= 500
    );
    let s2_pending = ben.ok(hub).await;
    assert_eq!(s2_pending["request"]["phase"], "searching", "{s2_pending}");
    assert_eq!(s2_pending["request"]["canCancel"], true, "{s2_pending}");
    assert_eq!(
        s2_pending["library"]["seasons"][1]["status"], "requested",
        "{s2_pending}"
    );
    assert_eq!(ben.post(cancel, title).await, (200, json!({"ok":true})));
    assert_eq!(
        w.one::<i64>("SELECT count(*) FROM pending_requests WHERE tmdb_id=9101"),
        0
    );
    for path in &paths {
        assert_eq!(fs::read(path).unwrap(), b"film");
    }
    assert_eq!(
        owner.post("/api/admin/acquire/tick", json!({})).await.0,
        200
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM orders", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn pending_only_arrivals_retry_multiuser_and_external_cancel_hold() {
    // Part 1: Native mode - tell_arrivals stays silent while pending-only partial refill waits,
    // manual retry ("Check again") after 90s submits the saved pending scope without HTTP 500,
    // multi-user Season 2 after Ada's Season 1 lets Ben cancel cleanly without leaking quota or
    // transferring to Ada, and active Season 1 refill + pending Season 2 cancels both cleanly.
    let d = tempfile::tempdir().unwrap();
    let w = native(d.path()).await;
    let [owner, ada, ben] = w.people().await;
    let db = Connection::open(w.app.config.data_dir.join("acquire.db")).unwrap();
    let mut rows = show("ferry", "Night Ferry", 9102, 1, 3);
    let paths: Vec<_> = (1..=3)
        .map(|ep| {
            d.path()
                .join(format!("tv/Night Ferry [tmdbid-9102]/Season 01/ep{ep}.mkv"))
        })
        .collect();
    for (row, path) in rows[2..].iter_mut().zip(&paths) {
        *row = disk_item(row.clone(), path);
    }
    w.stand.add(rows);
    w.stand.answer(
        "GET /tmdb/tv/9102",
        200,
        json!({
            "id": 9102,
            "name": "Night Ferry",
            "first_air_date": "2020-01-01",
            "seasons": [
                {"season_number": 1, "episode_count": 8, "air_date": "2020-01-01"},
                {"season_number": 2, "episode_count": 6, "air_date": "2021-01-01"}
            ]
        }),
    );
    w.stand.answer("GET /tmdb/tv/9102/season/1", 503, json!({}));
    assert!(
        ada.post(
            "/api/requests",
            json!({"mediaType":"tv","tmdbId":9102,"seasons":[1]})
        )
        .await
        .0 >= 500
    );
    // 1. tell_arrivals must NOT mark Ada's wish done while pending_requests waits.
    assert_eq!(
        strimi_server::requests::tell_arrivals(&w.app)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        w.one::<i64>("SELECT count(*) FROM wishes WHERE tmdb_id=9102 AND done_at IS NULL"),
        1
    );
    // 2. After SEARCH_SECONDS, "Check again" retries pending_requests cleanly without HTTP 500.
    w.run("UPDATE external_requesters SET added_at=added_at-300 WHERE tmdb_id=9102");
    let eps: Vec<_> = (1..=8)
        .map(|ep| json!({"id":91020+ep,"episode_number":ep,"air_date":"2020-01-01"}))
        .collect();
    w.stand
        .answer("GET /tmdb/tv/9102/season/1", 200, json!({"episodes": eps}));
    let s2_eps: Vec<_> = (1..=6)
        .map(|ep| json!({"id":910200+ep,"episode_number":ep,"air_date":"2021-01-01"}))
        .collect();
    w.stand.answer(
        "GET /tmdb/tv/9102/season/2",
        200,
        json!({"episodes": s2_eps}),
    );
    assert_eq!(
        ada.post(
            "/api/requests/retry",
            json!({"mediaType":"tv","tmdbId":9102})
        )
        .await
        .0,
        200
    );
    assert_eq!(
        w.one::<i64>("SELECT count(*) FROM pending_requests WHERE tmdb_id=9102"),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM acquire_seasons WHERE tmdb_id=9102 AND season_number=1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    // 3. Ada's Season 1 finishes on disk (all 8 episodes ready, done_at set). Ben requests Season 2 during 503.
    let mut full_rows = show("ferry", "Night Ferry", 9102, 1, 8);
    for ep in 1..=8 {
        let p = d
            .path()
            .join(format!("tv/Night Ferry [tmdbid-9102]/Season 01/ep{ep}.mkv"));
        full_rows[ep + 1] = disk_item(full_rows[ep + 1].clone(), &p);
    }
    w.stand.items.lock().unwrap().clear();
    w.stand.add(full_rows);
    assert_eq!(
        owner.post("/api/admin/acquire/tick", json!({})).await.0,
        200
    );
    assert_eq!(
        strimi_server::requests::tell_arrivals(&w.app)
            .await
            .unwrap(),
        1
    );
    // 3b. On a show where Ada's Season 1 is already ready (done_at set), Ben requests Season 2 during 503.
    let mut s1_ready = show("ridge", "Blue Ridge", 9105, 1, 8);
    let ridge_paths: Vec<_> = (1..=8)
        .map(|ep| {
            d.path()
                .join(format!("tv/Blue Ridge [tmdbid-9105]/Season 01/ep{ep}.mkv"))
        })
        .collect();
    for (row, path) in s1_ready[2..].iter_mut().zip(&ridge_paths) {
        *row = disk_item(row.clone(), path);
    }
    w.stand.add(s1_ready);
    db.execute_batch(
        "INSERT INTO acquire_titles(media_type,tmdb_id,title,quality_profile,status,requested_by,created_at,updated_at)
         VALUES('tv',9105,'Blue Ridge','default','ready','Ada',1,1);
         INSERT INTO acquire_seasons(tmdb_id,season_number,status,total_episodes,aired_episodes,ready_episodes,updated_at)
         VALUES(9105,1,'ready',8,8,8,1);",
    )
    .unwrap();
    w.asked("Ada", "tv", 9105, 500);
    w.run("INSERT INTO wishes SELECT id,'tv',9105,100,200 FROM users WHERE name='Ada'");
    assert_eq!(
        owner.post("/api/admin/acquire/tick", json!({})).await.0,
        200
    );
    w.stand.answer(
        "GET /tmdb/tv/9105",
        200,
        json!({
            "id": 9105,
            "name": "Blue Ridge",
            "first_air_date": "2020-01-01",
            "seasons": [
                {"season_number": 1, "episode_count": 8, "air_date": "2020-01-01"},
                {"season_number": 2, "episode_count": 6, "air_date": "2021-01-01"}
            ]
        }),
    );
    w.stand
        .answer("GET /tmdb/tv/9105/season/1", 200, json!({"episodes": eps}));
    w.stand.answer("GET /tmdb/tv/9105/season/2", 503, json!({}));
    assert!(
        ben.post(
            "/api/requests",
            json!({"mediaType":"tv","tmdbId":9105,"seasons":[2]})
        )
        .await
        .0 >= 500
    );
    // tell_arrivals must NOT prematurely resolve Ben's Season 2 wish.
    assert_eq!(
        strimi_server::requests::tell_arrivals(&w.app)
            .await
            .unwrap(),
        0
    );
    let ben_hub = ben.ok("/api/catalog/tv/9105").await;
    assert_eq!(ben_hub["request"]["canCancel"], true, "{ben_hub}");
    assert_eq!(ben_hub["request"]["canWithdraw"], false, "{ben_hub}");
    assert_eq!(
        ben.post(
            "/api/requests/cancel",
            json!({"mediaType":"tv","tmdbId":9105})
        )
        .await,
        (200, json!({"ok":true}))
    );
    assert_eq!(
        w.one::<i64>("SELECT count(*) FROM pending_requests WHERE tmdb_id=9105"),
        0
    );
    // Ben's attribution, wish, and unwatched quota are all cleared; Ada's attribution remains.
    assert_eq!(
        w.one::<String>(
            "SELECT group_concat(name) FROM users JOIN external_requesters ON id=user_id WHERE tmdb_id=9105"
        ),
        "Ada"
    );
    assert_eq!(ben.ok("/api/requests/activity").await["unwatchedCount"], 0);
    // 4. Active Season 1 refill (acquire_titles='ready', season 1='active' 3/8) + pending Season 2:
    // cancelling stops BOTH the active worker refill and the unsent Season 2 retry.
    let mut active_rows = show("harbor", "Glass Harbor", 9104, 1, 3);
    let harbor_paths: Vec<_> = (1..=3)
        .map(|ep| {
            d.path().join(format!(
                "tv/Glass Harbor [tmdbid-9104]/Season 01/ep{ep}.mkv"
            ))
        })
        .collect();
    for (row, path) in active_rows[2..].iter_mut().zip(&harbor_paths) {
        *row = disk_item(row.clone(), path);
    }
    w.stand.add(active_rows);
    db.execute_batch(
        "INSERT INTO acquire_titles(media_type,tmdb_id,title,quality_profile,status,requested_by,created_at,updated_at)
         VALUES('tv',9104,'Glass Harbor','default','ready','Ada',1,1);
         INSERT INTO acquire_seasons(tmdb_id,season_number,status,total_episodes,aired_episodes,ready_episodes,updated_at)
         VALUES(9104,1,'active',8,8,3,1);",
    )
    .unwrap();
    w.asked("Ada", "tv", 9104, 10);
    w.stand.answer(
        "GET /tmdb/tv/9104",
        200,
        json!({
            "id": 9104,
            "name": "Glass Harbor",
            "first_air_date": "2020-01-01",
            "seasons": [
                {"season_number": 1, "episode_count": 8, "air_date": "2020-01-01"},
                {"season_number": 2, "episode_count": 6, "air_date": "2021-01-01"}
            ]
        }),
    );
    w.stand
        .answer("GET /tmdb/tv/9104/season/1", 200, json!({"episodes": eps}));
    w.stand.answer("GET /tmdb/tv/9104/season/2", 503, json!({}));
    assert_eq!(
        owner.post("/api/admin/acquire/tick", json!({})).await.0,
        200
    );
    assert!(
        ada.post(
            "/api/requests",
            json!({"mediaType":"tv","tmdbId":9104,"seasons":[2]})
        )
        .await
        .0 >= 500
    );
    assert_eq!(
        ada.post(
            "/api/requests/cancel",
            json!({"mediaType":"tv","tmdbId":9104})
        )
        .await,
        (200, json!({"ok":true}))
    );
    assert_eq!(
        w.one::<i64>("SELECT count(*) FROM pending_requests WHERE tmdb_id=9104"),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT status FROM acquire_seasons WHERE tmdb_id=9104 AND season_number=1",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "partial"
    );
    for path in &harbor_paths {
        assert_eq!(fs::read(path).unwrap(), b"film");
    }

    // Part 2: External Seerr/Sonarr mode with partial show already on disk (status=PARTIAL)
    // and unsent Season 2 pending retry: cancel returns 200 and never DELETEs Seerr media.
    let ext = World::full().await;
    let [_, ext_ada, _] = ext.people().await;
    ext.stand.add(show("ext", "Ext Show", 9103, 1, 2));
    ext.stand.answer(
        "GET /seerr/api/v1/tv/9103",
        200,
        json!({
            "id": 9103,
            "name": "Ext Show",
            "firstAirDate": "2020-01-01",
            "seasons": [
                {"seasonNumber": 1, "episodeCount": 8, "airDate": "2020-01-01"},
                {"seasonNumber": 2, "episodeCount": 6, "airDate": "2021-01-01"}
            ],
            "mediaInfo": {"id": 55, "status": 4, "seasons": [{"seasonNumber": 1, "status": 4}]}
        }),
    );
    ext.stand.answer(
        "GET /seerr/api/v1/request",
        200,
        json!({
            "pageInfo": {"pages": 1, "results": 1},
            "results": [{
                "id": 99,
                "type": "tv",
                "status": 2,
                "requestedBy": {"id": 1, "jellyfinUserId": ADA},
                "media": {"tmdbId": 9103, "mediaType": "tv", "status": 4},
                "seasons": [{"seasonNumber": 1, "status": 4}]
            }]
        }),
    );
    ext.stand
        .answer("GET /sonarr/api/v3/queue", 200, json!({"records": []}));
    ext.stand.answer(
        "GET /sonarr/api/v3/series",
        200,
        json!([{
            "id": 7,
            "tmdbId": 9103,
            "title": "Ext Show",
            "seasons": [{"seasonNumber": 1, "monitored": true, "statistics": {"episodeFileCount": 2, "episodeCount": 8, "totalEpisodeCount": 8}}]
        }]),
    );
    ext.stand
        .answer("POST /seerr/api/v1/request", 503, json!({}));
    assert!(
        ext_ada
            .post(
                "/api/requests",
                json!({"mediaType":"tv","tmdbId":9103,"seasons":[2]})
            )
            .await
            .0
            >= 500
    );
    assert_eq!(
        ext_ada
            .post(
                "/api/requests/cancel",
                json!({"mediaType":"tv","tmdbId":9103})
            )
            .await,
        (200, json!({"ok":true}))
    );
    assert_eq!(
        ext.one::<i64>("SELECT count(*) FROM pending_requests WHERE tmdb_id=9103"),
        0
    );
    assert!(
        ext.stand
            .calls_to("DELETE /seerr/api/v1/media/55")
            .is_empty()
    );
}

#[tokio::test]
async fn native_refill_preserves_playable_episodes_through_withdrawal_and_cancel() {
    for indexed in [false, true] {
        for downloading in [false, true] {
            refill(indexed, downloading).await;
        }
    }
}

async fn refill(indexed: bool, downloading: bool) {
    use std::sync::{Arc, Mutex};
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let url = base.clone();
    let searches = Arc::new(Mutex::new(vec![]));
    let log = searches.clone();
    let deletes = Arc::new(Mutex::new(std::collections::BTreeSet::new()));
    let stopped = deletes.clone();
    let feed = axum::Router::new().fallback(move |uri: axum::http::Uri| {
        let (log, stopped, url) = (log.clone(), stopped.clone(), url.clone());
        async move {
            let q: std::collections::HashMap<_, _> =
                url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
                    .into_owned()
                    .collect();
            if uri.path() == "/feed" {
                let Some(ep) = q.get("ep") else {
                    return "<rss><channel/></rss>".to_owned();
                };
                log.lock().unwrap().push(ep.clone());
                if !downloading {
                    return "<rss><channel/></rss>".to_owned();
                }
                return format!(
                    "<rss><channel><item><title>River.S01E{ep:0>2}.1080p.WEB-DL.x264</title>\
                    <guid>item{ep}</guid><enclosure url='{url}/{ep}' length='1073741824'/>\
                    </item></channel></rss>"
                );
            }
            if q.get("name").is_some_and(|v| v == "delete") {
                stopped.lock().unwrap().insert(q["value"].clone());
                return json!({"status":true}).to_string();
            }
            match q["mode"].as_str() {
                "addurl" => {
                    json!({"status":true,"nzo_ids":[q["name"].split('/').next_back().unwrap()]})
                }
                "queue" => json!({"queue":{"noofslots":2,"slots":[
                    {"nzo_id":"4","status":"Downloading"},
                    {"nzo_id":"5","status":"Downloading"}
                ]}}),
                "history" => json!({"history":{"noofslots":0,"slots":[]}}),
                _ => json!({"status":true}),
            }
            .to_string()
        }
    });
    tokio::spawn(async move { axum::serve(listener, feed).await.unwrap() });
    fs::create_dir_all(root.join("done")).unwrap();
    let config = json!({
        "roots": {
            "movies_dir":root.join("movies"),
            "tv_dir":root.join("tv"),
            "staging_dir":root.join("stage")
        },
        "feeds":[{"id":"a","name":"A","protocol":"newznab","url":format!("{base}/feed")}],
        "sabnzbd":{"url":base,"api_key":"test","complete_dir":root.join("done"),"min_free_gib":0}
    });
    let w = World::with(|c, around| {
        around.tmdb(&mut c.services);
        c.acquire = Some(strimi_acquire::AcquireConfig::from_json(&config.to_string()).unwrap());
    })
    .await;
    let [owner, ada, ben] = w.people().await;
    let mut rows = show("river", "River", 10, 1, 3);
    let paths: Vec<_> = (1..=3)
        .map(|ep| {
            d.path()
                .join(format!("tv/River [tmdbid-10]/Season 01/part{ep}.mkv"))
        })
        .collect();
    for (row, path) in rows[2..].iter_mut().zip(&paths) {
        *row = disk_item(row.clone(), path);
    }
    let db = Connection::open(w.app.config.data_dir.join("acquire.db")).unwrap();
    if indexed {
        for (i, path) in paths.iter().enumerate() {
            db.execute(
                "INSERT INTO acquire_files VALUES('tv',10,1,?,?,4)",
                params![i as i64 + 1, path.to_str()],
            )
            .unwrap();
        }
    }
    w.stand.answer(
        &format!("GET /jf/Users/{ADA}/Items/river-e1"),
        200,
        rows[2].clone(),
    );
    w.stand.answer(
        "POST /jf/Items/river-e1/PlaybackInfo",
        200,
        json!({"MediaSources":[{"Id":"video","RunTimeTicks":world::HOUR}]}),
    );
    w.stand.answer(
        "GET /jf/Videos/river-e1/master.m3u8",
        200,
        json!("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1024,CODECS=\"avc1,mp4a\"\nmain.m3u8\n"),
    );
    w.stand.add(rows);
    w.stand.answer(
        "GET /tmdb/tv/10",
        200,
        json!({"id":10,"name":"River","first_air_date":"2020-01-01",
        "seasons":[{"season_number":1,"episode_count":8,"air_date":"2020-01-01"},
                   {"season_number":2,"episode_count":5,"air_date":"2021-01-01"}]}),
    );
    for (sn, count) in [(1, 8), (2, 5)] {
        let episodes: Vec<_> = (1..=count)
            .map(|ep| json!({"id":sn*100+ep,"episode_number":ep,"air_date":"2021-01-01"}))
            .collect();
        w.stand.answer(
            &format!("GET /tmdb/tv/10/season/{sn}"),
            200,
            json!({"episodes":episodes}),
        );
    }
    let hub = "/api/catalog/tv/10";
    let ask = "/api/requests";
    let cancel = "/api/requests/cancel";
    let title = json!({"mediaType":"tv","tmdbId":10});
    let season = |sn| json!({"mediaType":"tv","tmdbId":10,"seasons":[sn]});
    let (status, lease) = ada.post(LEASE, json!({"itemId":"river-e1"})).await;
    assert_eq!(status, 201, "{lease}");
    assert!(master(&ada, &lease).await.starts_with("#EXTM3U"));
    let (status, answer) = ada.post(ask, season(1)).await;
    assert_eq!(status, 201, "{answer}");
    assert_eq!(
        owner.post("/api/admin/acquire/tick", json!({})).await.0,
        200
    );
    let page = ada.ok(hub).await;
    let first = &page["library"]["seasons"][0];
    assert_eq!(first["status"], "partial", "{page}");
    assert_eq!(first["availableCount"], 3);
    assert_eq!(first["readyEpisodes"], 3);
    assert_eq!(first["refilling"], true);
    assert_eq!(
        page["request"]["phase"],
        if downloading {
            "downloading"
        } else {
            "searching"
        },
        "{page}"
    );
    assert_eq!(page["request"]["done"], 3);
    let jobs = || {
        db.query_row(
            "SELECT count(*) FROM acquire_transfers WHERE status IN ('queued','downloading')",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    let expected = if downloading { 2 } else { 0 };
    assert_eq!(jobs(), expected);
    assert_eq!(
        db.query_row("SELECT count(*) FROM acquire_files", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        if indexed { 3 } else { 0 }
    );
    let searched = searches.lock().unwrap().clone();
    if downloading {
        assert_eq!(searched, ["4", "5"]);
    } else {
        // The forced tick can retry the first hole after an empty answer.
        assert!(!searched.is_empty() && searched.iter().all(|n| n == "4"));
    }
    assert_eq!(ben.ok(hub).await["request"]["canJoin"], true);
    assert_eq!(page["request"]["canCancel"], true);
    assert_eq!(ben.post(ask, season(1)).await.0, 201);
    let shared = ada.ok(hub).await;
    assert_eq!(shared["request"]["canWithdraw"], true);
    assert_eq!(shared["request"]["canCancel"], false);
    let (code, reply) = ada.post(cancel, title.clone()).await;
    assert_eq!(code, 200, "{reply}");
    assert_eq!(reply["withdrawn"], true);
    assert_eq!(ada.ok("/api/requests/activity").await["unwatchedCount"], 0);
    assert_eq!(jobs(), expected);
    assert!(master(&ada, &lease).await.starts_with("#EXTM3U"));
    assert!(deletes.lock().unwrap().is_empty());
    assert_eq!(ben.ok(hub).await["request"]["canCancel"], true);
    assert_eq!(ben.post(cancel, title.clone()).await.0, 200);
    assert_eq!(
        owner.post("/api/admin/acquire/tick", json!({})).await.0,
        200
    );
    assert_eq!(jobs(), 0);
    assert_eq!(deletes.lock().unwrap().len(), expected as usize);
    assert!(master(&ada, &lease).await.starts_with("#EXTM3U"));
    let after = ben.ok(hub).await;
    assert!(after["request"]["phase"].is_null(), "{after}");
    assert_eq!(after["library"]["seasons"][0]["availableCount"], 3);
    assert_eq!(
        db.query_row("SELECT status FROM acquire_titles", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "cancelled"
    );
    assert_eq!(
        db.query_row("SELECT status FROM acquire_seasons", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "partial"
    );
    for path in paths {
        assert_eq!(fs::read(path).unwrap(), b"film");
    }
    assert_eq!(ada.post(ask, season(2)).await.0, 201);
    let activity = ada.ok("/api/requests/activity").await;
    let row = &activity["items"][0];
    assert_eq!(row["itemId"], "river");
    assert_eq!(row["done"], 0);
    assert_eq!(row["total"], 5, "{row}");
    assert_eq!(row["phase"], "searching");
}

#[tokio::test]
async fn single_unmatched_movie_pins_itself_without_halting_retention() {
    let d = tempfile::tempdir().unwrap();
    let w = native(d.path()).await;
    let [owner, _, _] = w.people().await;
    let disk = |id| {
        disk_item(
            film(&format!("id{id}"), "Film", id, 1),
            &d.path().join(format!("movies/Film [tmdbid-{id}]/film.mkv")),
        )
    };
    let _unmatched = disk(2);
    inventory(&w, &[ADA], &[disk(1)]);
    let plan = owner.ok(PLAN).await;
    assert_eq!(plan["complete"], true, "{plan}");
    assert_eq!(plan["evictions"].as_array().unwrap().len(), 1);
    assert_eq!(plan["evictions"][0]["tmdbId"], 1);
    assert_eq!(owner.ok(STATUS).await["unmatchedFiles"], 1);
}
#[tokio::test]
async fn viewer_removed_requires_individual_404() {
    let d = tempfile::tempdir().unwrap();
    let w = native(d.path()).await;
    let [owner, _, _] = w.people().await;
    inventory(&w, &[ADA, BEN], &[]);
    assert_eq!(owner.ok(PLAN).await["complete"], true);
    inventory(&w, &[ADA], &[]);
    let path = format!("GET /jf/Users/{BEN}");
    for (status, allowed) in [(200, false), (500, false), (404, true)] {
        w.stand.answer(&path, status, json!({}));
        assert_eq!(owner.ok(PLAN).await["complete"], allowed);
    }
    assert_eq!(w.stand.calls_to(&path).len(), 3);
}
#[tokio::test]
async fn active_tv_session_by_series_id_protects_show() {
    let d = tempfile::tempdir().unwrap();
    let w = native(d.path()).await;
    let [owner, _, _] = w.people().await;
    let mut rows = show("river", "River", 10, 1, 1);
    rows[0]["UserData"] = json!({"IsFavorite":false});
    rows[1]["UserData"] = json!({"IsFavorite":false});
    rows[2] = disk_item(
        rows[2].clone(),
        &d.path().join("tv/River [tmdbid-10]/Season 01/part.mkv"),
    );
    rows[2]["IndexNumberEnd"] = json!(2);
    inventory(&w, &[ADA], &rows);
    w.stand.answer(
        "GET /tmdb/tv/10",
        200,
        json!({"id":10,"name":"River","seasons":[{"season_number":1,"episode_count":2}]}),
    );
    w.stand.answer("GET /tmdb/tv/10/season/1",200,json!({"episodes":[{"episode_number":1,"air_date":"2020-01-01"},{"episode_number":2,"air_date":"2020-01-02"}]}));
    assert_eq!(owner.ok(PLAN).await["evictions"][0]["tmdbId"], 10);
    w.watching("Ada", rows[2]["Id"].as_str().unwrap());
    let playing = owner.ok(PLAN).await;
    assert_eq!(playing["complete"], true);
    assert_eq!(playing["evictions"], json!([]));
    w.run("UPDATE watch_leases SET item_id='unknown'");
    let unknown = owner.ok(PLAN).await;
    assert_eq!(unknown["complete"], false);
    assert_eq!(unknown["evictions"], json!([]));
    w.run("UPDATE watch_leases SET live_until=unixepoch()");
    assert_eq!(owner.ok(PLAN).await["evictions"][0]["tmdbId"], 10);
    for series in ["river", "unknown"] {
        *w.stand.sessions.lock().unwrap() =
            vec![json!({"NowPlayingItem":{"Id":"old","SeriesId":series,"Type":"Episode"}})];
        assert_eq!(owner.ok(PLAN).await["evictions"], json!([]));
    }
}

#[tokio::test]
async fn replace_bad_episode_blocklists_and_refuses_while_playing() {
    let d = tempfile::tempdir().unwrap();
    let w = native(d.path()).await;
    let [owner, ada, ben] = w.people().await;
    w.stand.add(show("river", "River", 10, 1, 2));
    let target = json!({"mediaType":"tv","tmdbId":10,"seasonNumber":1,"episodeNumber":2});
    let mut report = target.clone();
    report["reason"] = json!("Out of sync");
    report["positionMs"] = json!(95000);
    assert_eq!(ada.post("/api/media/report", report).await.0, 200);
    assert_eq!(
        w.one::<i64>("SELECT position_ms FROM media_reports WHERE resolved_at IS NULL"),
        95000
    );
    assert_eq!(ada.post(REPLACE, target.clone()).await.0, 403);
    let db = Connection::open(w.app.config.data_dir.join("acquire.db")).unwrap();
    db.execute_batch("INSERT INTO acquire_titles(media_type,tmdb_id,title,quality_profile,status,requested_by,created_at,updated_at)
        VALUES('tv',10,'River','default','ready','Ada',1,1);
        INSERT INTO acquire_seasons(tmdb_id,season_number,status,total_episodes,aired_episodes,ready_episodes,updated_at)
        VALUES(10,1,'ready',2,2,2,1);
        INSERT INTO acquire_transfers(media_type,tmdb_id,season_number,episode_number,release_guid,release_title,feed_id,backend,
            remote_id,status,created_at,updated_at,episodes) VALUES('tv',10,1,2,'bad','River','feed','sabnzbd','id','completed',1,1,'[2]');").unwrap();
    let folder = d.path().join("tv/River [tmdbid-10]/Season 01");
    fs::create_dir_all(&folder).unwrap();
    let path = |n| folder.join(format!("River [tmdbid-10] - S01E{n:02}.mkv"));
    for n in [1, 2] {
        fs::write(path(n), b"film").unwrap();
        db.execute("INSERT INTO acquire_files(media_type,tmdb_id,season_number,episode_number,path,size_bytes) VALUES('tv',10,1,?1,?2,4)",
            params![n,path(n).to_str()]).unwrap();
    }
    w.watching("Ada", "river-e2");
    assert_eq!(
        owner.post(REPLACE, target.clone()).await.1["error"]["code"],
        "currently_playing"
    );
    w.run("UPDATE watch_leases SET revoked_at=unixepoch()");
    w.stand
        .sessions
        .lock()
        .unwrap()
        .push(json!({"NowPlayingItem":{"Type":"Episode","Id":"old","SeriesId":"river"}}));
    assert_eq!(owner.post(REPLACE, target.clone()).await.0, 409);
    assert!(path(2).exists());
    w.stand.sessions.lock().unwrap().clear();
    w.stand.add(show("other", "Elsewhere", 111, 2, 1));
    w.watching("Ada", "other-e1");
    *w.stand.sessions.lock().unwrap() =
        vec![json!({"NowPlayingItem":{"Type":"Episode","Id":"old","SeriesId":"other"}})];
    w.run("UPDATE users SET is_admin=1 WHERE name='Ben'");
    let (status, answer) = ben.post(REPLACE, target).await;
    assert_eq!(status, 200, "{answer}");
    assert!(!path(2).exists() && path(1).exists());
    assert_eq!(
        db.query_row("SELECT release_guid FROM acquire_blocklist", [], |r| r
            .get::<_, String>(
            0
        ))
        .unwrap(),
        "bad"
    );
    assert_eq!(
        db.query_row("SELECT episode_number FROM acquire_files", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row("SELECT ready_episodes FROM acquire_seasons", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        w.one::<i64>("SELECT count(*) FROM media_reports WHERE resolved_at IS NOT NULL"),
        1
    );
}

#[tokio::test]
async fn preboot_status_preserves_legacy_season_until_worker_migration() {
    use strimi_server::{acquire::cli, util::sha256};
    let w = World::start().await;
    inventory(&w, &[ADA], &[]);
    let mut cfg = w.app.config.clone();
    let root = &cfg.data_dir;
    let path = root.join("acquire.db");
    fs::create_dir_all(root.join("stage")).unwrap();
    cfg.acquire = Some(strimi_acquire::AcquireConfig::from_json(&json!({"roots":{
        "movies_dir":root.join("movies"),"tv_dir":root.join("tv"),"staging_dir":root.join("stage")
    }}).to_string()).unwrap());
    let db = Connection::open(&path).unwrap();
    strimi_acquire::db::init_schema(&db).unwrap();
    db.execute_batch("ALTER TABLE acquire_seasons DROP COLUMN refill;
        INSERT INTO acquire_titles(media_type,tmdb_id,title,quality_profile,status,requested_by,created_at,updated_at)
        VALUES('tv',72,'River','default','pending','Ada',1,1);
        INSERT INTO acquire_seasons(tmdb_id,season_number,status,total_episodes,aired_episodes,ready_episodes,updated_at,next_check_at,next_search)
        VALUES(72,2,'pending',8,6,3,1,1900000000,1899999999);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let digest = sha256(&before);
    let status = cli(cfg.clone(), None).await.unwrap();
    assert_eq!(status["activeTitles"], 1);
    assert_eq!(
        status["seasons"],
        json!([{"tmdbId":72,"seasonNumber":2,"status":"pending","readyEpisodes":3,"airedEpisodes":6}])
    );
    let after = fs::read(&path).unwrap();
    assert_eq!(sha256(&after), digest);
    assert!(after == before);
    // Each retention dry run opens and drops a fresh worker without starting its tick loop.
    for _ in 0..2 {
        cli(cfg.clone(), Some(false)).await.unwrap();
        let db = Connection::open(&path).unwrap();
        let row: String = db.query_row("SELECT json_array(tmdb_id,season_number,ready_episodes,next_check_at,next_search,refill) FROM acquire_seasons", [], |r| r.get(0)).unwrap();
        assert_eq!(row, "[72,2,3,1900000000,1899999999,1]");
    }
    assert_eq!(cli(cfg, None).await.unwrap()["seasons"], status["seasons"]);
}

#[tokio::test]
async fn worker_status_counts_all_in_flight_jobs_and_partial_seasons() {
    let d = tempfile::tempdir().unwrap();
    let w = native(d.path()).await;
    let [owner, _, _] = w.people().await;
    inventory(&w, &[ADA], &[]);
    let db = Connection::open(w.app.config.data_dir.join("acquire.db")).unwrap();
    db.execute_batch("INSERT INTO acquire_titles(media_type,tmdb_id,title,quality_profile,status,requested_by,created_at,updated_at)
        VALUES('tv',10,'River','default','ready','Ada',1,1);
        INSERT INTO acquire_seasons(tmdb_id,season_number,status,total_episodes,aired_episodes,ready_episodes,updated_at)
        VALUES(10,1,'partial',12,9,3,1);").unwrap();
    let states = [
        "verifying",
        "submitting",
        "reconciling",
        "holding",
        "stalled",
        "mismatch",
    ];
    for (n, state) in states.iter().enumerate() {
        db.execute("INSERT INTO acquire_transfers(media_type,tmdb_id,season_number,episode_number,release_guid,release_title,feed_id,
           backend,remote_id,status,created_at,updated_at,episodes) VALUES('tv',10,1,?1,?2,'River','feed','sabnzbd',?2,?2,1,unixepoch(),json_array(?1))",
           params![n as i64 + 4, state]).unwrap();
    }
    owner.ok(PLAN).await;
    let status = owner.ok(STATUS).await;
    assert_eq!(status["activeTransfers"], states.len());
    assert_eq!(status["stalledJobs"], 2);
    assert!(status["lastSuccessAt"].is_i64(), "{status}");
    assert_eq!(status["consecutiveFailures"], 0);
    assert_eq!(
        status["seasons"],
        json!([{"tmdbId":10,"seasonNumber":1,"readyEpisodes":3,"airedEpisodes":9,"status":"partial"}])
    );
}

#[tokio::test]
async fn external_replacement_requires_a_single_file_and_matching_grab() {
    let w = World::full().await;
    let [owner, _, _] = w.people().await;
    w.stand.add(show("river", "River", 10, 1, 2));
    w.stand.add([film("one", "one", 1, 1)]);
    for (service, kind, file, key, parent, target, command) in [
        (
            "sonarr",
            "series",
            "episodefile",
            "seriesId",
            json!({"id":7,"tmdbId":10,"seasons":[]}),
            json!({"mediaType":"tv","tmdbId":10,"seasonNumber":1,"episodeNumber":2}),
            json!({"name":"EpisodeSearch","episodeIds":[9]}),
        ),
        (
            "radarr",
            "movie",
            "moviefile",
            "movieId",
            json!({"id":7,"tmdbId":1,"hasFile":true,"movieFile":{"id":11}}),
            movie(1),
            json!({"name":"MoviesSearch","movieIds":[7]}),
        ),
    ] {
        let answer = |method: &str, path: &str, body: Value| {
            w.stand
                .answer(&format!("{method} /{service}/api/v3/{path}"), 200, body)
        };
        answer("GET", kind, json!([parent]));
        answer("GET", &format!("{kind}/7"), parent);
        let file_path = format!("{file}/11");
        answer(
            "GET",
            &file_path,
            json!({"id":11,key:7,"path":"current.mkv"}),
        );
        answer("DELETE", &file_path, json!({}));
        answer("POST", "history/failed/13", json!({}));
        let history = format!("history/{kind}");
        let events = |path: &str| {
            json!([
                {"id":13,key:7,"eventType":"grabbed","downloadId":"download"},
                {"id":14,key:7,"eventType":"downloadFolderImported","downloadId":"download","data":{"importedPath":path}}
            ])
        };
        if service == "sonarr" {
            let episodes = |first| {
                json!([
                    {"seriesId":7,"id":8,"seasonNumber":1,"episodeNumber":1,"episodeFileId":first},
                    {"seriesId":7,"id":9,"seasonNumber":1,"episodeNumber":2,"episodeFileId":11}
                ])
            };
            answer("GET", "episode", episodes(11));
            assert_eq!(owner.post(REPLACE, target.clone()).await.0, 409);
            answer("GET", "episode", episodes(10));
        }
        answer("GET", &history, events("other.mkv"));
        assert_eq!(owner.post(REPLACE, target.clone()).await.0, 409);
        let calls = |method: &str, path: &str| {
            w.stand
                .calls_to(&format!("{method} /{service}/api/v3/{path}"))
        };
        assert!(calls("POST", "history/failed/13").is_empty());
        assert!(calls("DELETE", &file_path).is_empty());
        answer("GET", &history, events("current.mkv"));
        let (status, result) = owner.post(REPLACE, target).await;
        assert_eq!(status, 200, "{result}");
        assert_eq!(calls("POST", "history/failed/13").len(), 1);
        assert_eq!(calls("DELETE", &file_path).len(), 1);
        assert_eq!(calls("POST", "command")[0].body, command);
    }
}

#[tokio::test]
async fn public_invite_redirect_preserves_safe_next_and_drops_external_targets() {
    let w = identity::World::start().await;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let keep = client
        .get(format!(
            "{}/invite/validtoken123?next=%2Fapp%2Ftitle%2Fmovie%2F9001%3Ffrom%3Dshare",
            w.origin
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(keep.status(), 307);
    assert_eq!(
        keep.headers().get("location").and_then(|v| v.to_str().ok()),
        Some("/app/invite/validtoken123?next=%2Fapp%2Ftitle%2Fmovie%2F9001%3Ffrom%3Dshare")
    );
    let drop_evil = client
        .get(format!(
            "{}/invite/validtoken123?next=%2F%2Fevil.example%2Fphish",
            w.origin
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(drop_evil.status(), 307);
    assert_eq!(
        drop_evil
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok()),
        Some("/app/invite/validtoken123")
    );
}

#[tokio::test]
async fn refill_unions_library_ranges_tagged_files_and_native_rows() {
    let dir = tempfile::tempdir().unwrap();
    let w = native(dir.path()).await;
    let [owner, ada, ben] = w.people().await;
    let mut rows = show("river", "River", 10, 1, 1);
    rows[2]["IndexNumberEnd"] = json!(2);
    w.stand.add(rows);
    let folder = dir.path().join("tv/River [tmdbid-10]/Season 01");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("River [tmdbid-10] - S01E03E04.mkv");
    fs::write(&path, b"pair").unwrap();
    let db = Connection::open(w.app.config.data_dir.join("acquire.db")).unwrap();
    db.execute_batch(
        "INSERT INTO acquire_files VALUES('tv',10,1,4,'pair',4),('tv',10,1,6,'legacy',4)",
    )
    .unwrap();
    w.stand.answer(
        "GET /tmdb/tv/10",
        200,
        json!({
            "id":10,"name":"River","first_air_date":"2020-01-01",
            "seasons":[{"season_number":1,"episode_count":8,"air_date":"2020-01-01"}]
        }),
    );
    let episodes: Vec<_> = (1..=8)
        .map(|ep| json!({"id":100+ep,"episode_number":ep,"air_date":"2020-01-01"}))
        .collect();
    w.stand.answer(
        "GET /tmdb/tv/10/season/1",
        200,
        json!({"episodes":episodes}),
    );
    let request = json!({"mediaType":"tv","tmdbId":10,"seasons":[1]});
    assert_eq!(ada.post("/api/requests", request).await.0, 201);
    assert_eq!(
        owner.post("/api/admin/acquire/tick", json!({})).await.0,
        200
    );
    let page = ben.ok("/api/catalog/tv/10").await;
    assert_eq!(page["request"]["done"], 5, "{page}");
    assert_eq!(page["request"]["canJoin"], true);
    assert_eq!(page["request"]["canCancel"], false);
    assert_eq!(
        db.query_row("SELECT count(*) FROM acquire_files", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(fs::read(path).unwrap(), b"pair");
}

#[tokio::test]
async fn grouped_folders_preserve_viewer_progress_and_block_removal_for_both_parents() {
    let dir = tempfile::tempdir().unwrap();
    let w = native(dir.path()).await;
    let [owner, _, _] = w.people().await;
    let mut fixture: Value = serde_json::from_str(include_str!(
        "../../strimi-acquire/tests/wire/jellyfin-grouped.json"
    ))
    .unwrap();
    let mut parents = fixture["series"].clone();
    for parent in parents["Items"].as_array_mut().unwrap() {
        parent["Path"] = json!(dir.path().join(parent["Path"].as_str().unwrap()));
    }
    let rows = fixture["viewer"]["Items"].as_array_mut().unwrap();
    for row in rows.iter_mut().skip(1) {
        let file = dir.path().join(row["Path"].as_str().unwrap());
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"film").unwrap();
        row["Path"] = json!(file);
    }
    inventory(&w, &[ADA], rows);
    let series = "GET /jf/Items?includeItemTypes=Series";
    w.stand.answer(series, 200, parents.clone());
    w.stand.add(rows.clone());
    let episodes = "GET /jf/Shows/legacy-parent/Episodes";
    // The owner has not watched Ada's episodes. A different show's episode
    // must stay out even if it appears in the grouped episode response.
    let mut files = rows[1..].to_vec();
    for file in &mut files {
        file["UserData"] = json!({"Played":false});
    }
    files.push(
        json!({"Id":"unrelated","Type":"Episode","SeriesId":"another-show",
        "ParentIndexNumber":1,"IndexNumber":3}),
    );
    w.stand.answer(
        episodes,
        200,
        json!({"Items":files,"TotalRecordCount":files.len()}),
    );
    let plan = owner.ok(PLAN).await;
    assert_eq!(plan["complete"], true, "{plan}");
    assert_eq!(owner.ok(STATUS).await["unmatchedFiles"], 0);
    // Only watched, fully matched seasons qualify for the finished tier.
    let mut finished: Vec<_> = plan["evictions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["tier"] == 1 && e["tmdbId"] == 1429)
        .map(|e| e["seasonNumber"].as_u64().unwrap())
        .collect();
    finished.sort();
    assert_eq!(finished, [1, 2, 3], "{plan}");
    assert!(w.stand.calls_to("GET /jf/Items").iter().any(|call| {
        call.query
            .get("includeItemTypes")
            .is_some_and(|v| v == "Series")
            && !call.query.contains_key("userId")
    }));
    let cards = owner.ok("/api/library/items").await;
    assert_eq!(cards["items"].as_array().unwrap().len(), 1);
    assert_eq!(cards["items"][0]["readyEpisodes"], 4);
    let parts = owner.ok("/api/library/shows/legacy-parent/seasons/1").await;
    assert_eq!(parts["episodes"].as_array().unwrap().len(), 2);
    assert_eq!(
        owner.ok("/api/library/shows/legacy-parent/next").await["itemId"],
        "s1e1"
    );
    for id in ["s1e2", "s2e1"] {
        w.stand.place(
            world::TIMI,
            id,
            world::Place {
                ticks: 300_000_000,
                ..Default::default()
            },
        );
    }
    let preview = "/api/me/continue-watching/clear-preview";
    assert_eq!(owner.ok(preview).await["total"], 1);
    assert_eq!(
        owner.ok("/api/library/shows/legacy-parent/next").await["itemId"],
        "s1e2"
    );
    let title = json!({"mediaType":"tv","tmdbId":1429});
    for parent in ["legacy-parent", "native-parent"] {
        *w.stand.sessions.lock().unwrap() = vec![
            json!({"UserId":world::TIMI,"NowPlayingItem":{"Id":"external-player-episode","SeriesId":parent,"Type":"Episode"}}),
        ];
        assert_eq!(owner.ok(PLAN).await["evictions"], json!([]));
        assert_eq!(owner.ok(preview).await["activePlaying"], 1);
        let target = json!({"mediaType":"tv","tmdbId":1429,"seasonNumber":1,"episodeNumber":1});
        assert_eq!(
            owner.post(REPLACE, target).await.1["error"]["code"],
            "currently_playing"
        );
        let (http, reply) = owner.post(REMOVE, title.clone()).await;
        assert_eq!(http, 409, "{reply}");
        assert_eq!(reply["error"]["code"], "currently_playing");
        w.stand.sessions.lock().unwrap().clear();
        w.watching("Ada", "other-episode");
        w.db()
            .execute(
                "UPDATE watch_leases SET series_id=?1, item_kind='Episode'",
                [parent],
            )
            .unwrap();
        let (http, reply) = owner.post(REMOVE, title.clone()).await;
        assert_eq!(http, 409, "{reply}");
        assert_eq!(reply["error"]["code"], "currently_playing");
        w.run("UPDATE watch_leases SET live_until=0");
    }
    let replace = json!({"mediaType":"tv","tmdbId":1429,"seasonNumber":1,"episodeNumber":1});
    let (code, reply) = owner.post(REMOVE, title.clone()).await;
    assert_eq!(code, 409, "{reply}");
    assert_eq!(reply["error"]["code"], "unverified_files");
    assert!(reply.get("removed").is_none());
    for row in &rows[1..] {
        assert_eq!(fs::read(row["Path"].as_str().unwrap()).unwrap(), b"film");
    }
    // The owner sees only the legacy episodes. A friend's playback on the
    // hidden parent must still block both operations, including missing IDs.
    w.stand.answer(
        episodes,
        200,
        json!({"Items":&rows[3..],"TotalRecordCount":2}),
    );
    let intact = || {
        for row in &rows[1..] {
            assert_eq!(fs::read(row["Path"].as_str().unwrap()).unwrap(), b"film");
        }
    };
    for incomplete in [false, true] {
        let mut mapping = parents.clone();
        if incomplete {
            mapping["Items"][1]["ProviderIds"]
                .as_object_mut()
                .unwrap()
                .remove("Tmdb");
        }
        w.stand.answer(series, 200, mapping);
        for (route, body) in [(REMOVE, &title), (REPLACE, &replace)] {
            for playing in [
                json!({"Type":"Episode","Id":"not-listed","SeriesId":"native-parent"}),
                json!({"Type":"Episode","Id":"s1e1","SeriesId":"unknown"}),
                json!({"Type":"Episode","Id":"not-listed","SeriesId":"unknown"}),
                json!({"Type":"Episode","Id":"other","SeriesId":"unknown","Path":rows[1]["Path"]}),
            ] {
                *w.stand.sessions.lock().unwrap() =
                    vec![json!({"UserId":ADA,"NowPlayingItem":playing})];
                let (code, reply) = owner.post(route, body.clone()).await;
                assert_eq!(code, 409, "{reply}");
                assert_eq!(reply["error"]["code"], "currently_playing");
                intact();
            }
            w.stand.sessions.lock().unwrap().clear();
            w.watching("Ada", "not-listed");
            w.run("UPDATE watch_leases SET series_id='native-parent', item_kind='Episode'");
            let (code, reply) = owner.post(route, body.clone()).await;
            assert_eq!(code, 409, "{reply}");
            assert_eq!(reply["error"]["code"], "currently_playing");
            w.run("UPDATE watch_leases SET live_until=0");
            intact();
        }
        let (code, reply) = owner.post(REMOVE, title.clone()).await;
        assert_eq!(code, 409, "{reply}");
        assert_eq!(reply["error"]["code"], "unverified_files");
        assert!(reply.get("removed").is_none());
        intact();
    }
    let mut conflict = parents.clone();
    conflict["Items"][0]["ProviderIds"]["Tmdb"] = json!("999");
    w.stand.answer(series, 200, conflict);
    assert_eq!(owner.ok(PLAN).await["complete"], false);
    assert_eq!(owner.post(REMOVE, title.clone()).await.0, 409);
    w.stand
        .answer(series, 200, json!({"Items":[],"TotalRecordCount":2}));
    assert_eq!(owner.ok(PLAN).await["complete"], false);
    assert_eq!(owner.post(REMOVE, title).await.0, 409);
    assert!(Path::new(rows[1]["Path"].as_str().unwrap()).is_file());
}

#[tokio::test]
async fn two_visible_parents_have_one_card_and_one_episode_list() {
    let w = World::start().await;
    let [_, ada, ben] = w.people().await;
    let mut a = show("a", "River", 10, 1, 1);
    a[2]["IndexNumberEnd"] = json!(2);
    let mut b = show("b", "River", 10, 2, 1);
    b[2]["IndexNumber"] = json!(3);
    w.stand.add(a);
    w.stand.add(b);
    w.stand.place(
        ADA,
        "a-e1",
        world::Place {
            played: true,
            ..Default::default()
        },
    );
    let cards = ada.ok("/api/library/items").await;
    assert_eq!(cards["items"].as_array().unwrap().len(), 1);
    assert_eq!(cards["items"][0]["readyEpisodes"], 3);
    for id in ["a", "b"] {
        let path = format!("/api/library/shows/{id}/seasons");
        let seasons = ada.ok(&path).await;
        assert_eq!(seasons["seasons"].as_array().unwrap().len(), 1);
        assert_eq!(seasons["seasons"][0]["availableCount"], 3);
        assert_eq!(seasons["seasons"][0]["watchedCount"], 2);
        assert_eq!(ben.ok(&path).await["seasons"][0]["watchedCount"], 0);
        let list = ada.ok(&format!("{path}/1")).await;
        assert_eq!(list["episodes"].as_array().unwrap().len(), 2);
        assert_eq!(list["episodes"][0]["episodeNumberEnd"], 2);
        assert_eq!(list["episodes"][1]["itemId"], "b-e1");
        assert_eq!(
            ada.ok(&format!("/api/library/shows/{id}/next")).await["itemId"],
            "b-e1"
        );
    }
}

#[tokio::test]
async fn next_after_played_overlap_keeps_the_longest_covered_span() {
    let w = World::start().await;
    let [_, ada, _] = w.people().await;
    let mut rows = show("r", "River", 10, 1, 3);
    rows[2]["IndexNumberEnd"] = json!(3);
    rows[4]["IndexNumber"] = json!(4);
    w.stand.add(rows);
    for id in ["r-e1", "r-e2"] {
        w.stand.place(
            ADA,
            id,
            world::Place {
                played: true,
                ..Default::default()
            },
        );
    }
    assert_eq!(ada.ok("/api/library/shows/r/next").await["itemId"], "r-e3");
}

fn table_rows(db: &Connection, table: &str) -> Vec<Vec<rusqlite::types::Value>> {
    let mut stmt = db
        .prepare(&format!("SELECT * FROM {table} ORDER BY 1,2,3"))
        .unwrap();
    let n = stmt.column_count();
    stmt.query_map([], |row| (0..n).map(|i| row.get(i)).collect())
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

async fn refuses_mixed_files(w: &World, owner: &Browser, kind: &str, paths: &[&Path]) {
    let db = Connection::open(w.app.config.data_dir.join("acquire.db")).unwrap();
    let snapshot = || {
        let mut rows = vec![];
        for table in [
            "acquire_titles",
            "acquire_seasons",
            "acquire_transfers",
            "acquire_files",
            "acquire_keep",
            "acquire_reservations",
        ] {
            rows.push(table_rows(&db, table));
        }
        for table in [
            "external_requesters",
            "wishes",
            "pending_requests",
            "request_withdrawals",
        ] {
            rows.push(table_rows(&w.db(), table));
        }
        rows
    };
    let bytes = || {
        paths
            .iter()
            .map(|path| fs::read(path).unwrap())
            .collect::<Vec<_>>()
    };
    let originals = bytes();
    let before = snapshot();
    for force in [false, true] {
        let (code, reply) = owner
            .post(REMOVE, json!({"mediaType":kind,"tmdbId":10,"force":force}))
            .await;
        assert_eq!(code, 409, "{reply}");
        assert_eq!(reply["error"]["code"], "unverified_files");
        assert_eq!(snapshot(), before);
        assert_eq!(bytes(), originals);
    }
}

#[tokio::test]
async fn an_unplayable_file_in_another_season_still_needs_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let w = native(dir.path()).await;
    let [owner, _, _] = w.people().await;
    let owned = dir
        .path()
        .join("tv/River [tmdbid-10]/Season 01/River [tmdbid-10] - S01E01.mkv");
    let other = dir.path().join("other/Season 02/River.S02E01.mkv");
    let mut rows = show("river", "River", 10, 1, 2);
    rows[2] = disk_item(rows[2].clone(), &owned);
    rows[3] = disk_item(rows[3].clone(), &other);
    rows[3]["ParentIndexNumber"] = json!(2);
    rows[3]["IndexNumber"] = json!(1);
    rows[3]["RunTimeTicks"] = json!(0);
    w.stand.add(rows);
    refuses_mixed_files(&w, &owner, "tv", &[&owned, &other]).await;
    assert!(
        w.stand
            .calls
            .lock()
            .unwrap()
            .iter()
            .all(|call| !call.what.starts_with("DELETE /jf/Items/"))
    );
}

#[tokio::test]
async fn disk_inventory_without_seeded_rows() {
    let dir = tempfile::tempdir().unwrap();
    let w = native(dir.path()).await;
    let [owner, ada, _] = w.people().await;
    let folder = dir.path().join("tv/River [tmdbid-10]/Season 01");
    let owned = folder.join("River [tmdbid-10] - S01E01.mkv");
    let legacy = folder.join("River.S01E02.mkv");
    let mut rows = show("river", "River", 10, 1, 1);
    rows[2] = disk_item(rows[2].clone(), &owned);
    w.stand.add(rows);
    let video = include_bytes!("../../strimi-acquire/tests/data/video.mkv");
    fs::write(&owned, video).unwrap();
    fs::write(&legacy, video).unwrap();
    w.stand.answer("GET /tmdb/tv/10",200,json!({"id":10,"name":"River","first_air_date":"2020-01-01","seasons":[{"season_number":1,"episode_count":3,"air_date":"2020-01-01"}]}));
    let episodes: Vec<_> = (1..=3)
        .map(|ep| json!({"id":100+ep,"episode_number":ep,"air_date":"2020-01-01"}))
        .collect();
    w.stand.answer(
        "GET /tmdb/tv/10/season/1",
        200,
        json!({"episodes":episodes}),
    );
    assert_eq!(
        ada.post(
            "/api/requests",
            json!({"mediaType":"tv","tmdbId":10,"seasons":[1]})
        )
        .await
        .0,
        201
    );
    assert_eq!(
        owner.post("/api/admin/acquire/tick", json!({})).await.0,
        200
    );
    let db = Connection::open(w.app.config.data_dir.join("acquire.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT ready_episodes FROM acquire_seasons", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert!(table_rows(&db, "acquire_files").is_empty());
    refuses_mixed_files(&w, &owner, "tv", &[&owned, &legacy]).await;
    let unnumbered = folder.join("Unknown.mkv");
    fs::rename(legacy, &unnumbered).unwrap();
    refuses_mixed_files(&w, &owner, "tv", &[&owned, &unnumbered]).await;
}

#[tokio::test]
async fn playable_on_disk_before_rescan() {
    let dir = tempfile::tempdir().unwrap();
    let w = native(dir.path()).await;
    let [owner, _, _] = w.people().await;
    let folder = dir.path().join("tv/River [tmdbid-10]/Season 01");
    let owned = folder.join("River [tmdbid-10] - S01E01.mkv");
    let legacy = dir.path().join("tv/Old River/Season 01/River.S01E02.mkv");
    let mut rows = show("river", "River", 10, 1, 1);
    rows[2] = disk_item(rows[2].clone(), &owned);
    w.stand.add(rows);
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, b"film").unwrap();
    w.asked("Ada", "tv", 10, 10);
    let db = Connection::open(w.app.config.data_dir.join("acquire.db")).unwrap();
    db.execute_batch("INSERT INTO acquire_titles(media_type,tmdb_id,title,quality_profile,status,requested_by,created_at,updated_at)
        VALUES('tv',10,'River','default','ready','Ada',1,1);
        INSERT INTO acquire_seasons(tmdb_id,season_number,status,total_episodes,aired_episodes,ready_episodes,updated_at) VALUES(10,1,'active',3,3,2,1);
        INSERT INTO acquire_transfers(media_type,tmdb_id,season_number,release_guid,release_title,feed_id,backend,remote_id,status,created_at,updated_at,episodes)
        VALUES('tv',10,1,'job','River','a','sabnzbd','remote','queued',unixepoch(),unixepoch(),'[3]')").unwrap();
    db.execute(
        "INSERT INTO acquire_files VALUES('tv',10,1,1,?1,4),('tv',10,1,2,?2,4)",
        params![owned.to_str(), legacy.to_str()],
    )
    .unwrap();
    refuses_mixed_files(&w, &owner, "tv", &[&owned, &legacy]).await;
}

#[tokio::test]
async fn movie_alternates_before_rescan_require_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let w = native(dir.path()).await;
    let [owner, ada, _] = w.people().await;
    let folder = dir.path().join("movies/River [tmdbid-10]");
    let owned = folder.join("River [tmdbid-10].mkv");
    w.stand
        .add([disk_item(film("river", "River", 10, 1), &owned)]);
    let mkv = include_bytes!("../../strimi-acquire/tests/data/video.mkv").as_slice();
    let webm = include_bytes!("../../strimi-acquire/tests/data/video.webm").as_slice();
    fs::write(&owned, mkv).unwrap();
    w.asked("Ada", "movie", 10, 10);
    let db = Connection::open(w.app.config.data_dir.join("acquire.db")).unwrap();
    db.execute_batch("INSERT INTO acquire_titles(media_type,tmdb_id,title,quality_profile,status,requested_by,created_at,updated_at)
        VALUES('movie',10,'River','default','ready','Ada',1,1)").unwrap();
    db.execute(
        "INSERT INTO acquire_files VALUES('movie',10,0,0,?1,?2)",
        params![owned.to_str(), mkv.len() as i64],
    )
    .unwrap();
    let poster = folder.join("poster.JPG");
    fs::write(&poster, b"poster").unwrap();
    fs::create_dir(folder.join("Extras")).unwrap();
    for (name, video) in [
        ("Alternate.mkv", mkv),
        ("Alternate.webm", webm),
        ("Extras/Unknown", webm),
    ] {
        let alternate = folder.join(name);
        fs::write(&alternate, video).unwrap();
        assert_eq!(ada.post(REMOVE, movie(10)).await.0, 403);
        refuses_mixed_files(&w, &owner, "movie", &[&owned, &alternate, &poster]).await;
        fs::remove_file(alternate).unwrap();
    }
    let (status, body) = owner.post(REMOVE, movie(10)).await;
    assert_eq!(status, 200, "{body}");
    assert!(!owned.exists());
    assert_eq!(fs::read(poster).unwrap(), b"poster");
}

#[tokio::test]
async fn mixed_movie_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let w = native(dir.path()).await;
    let [owner, _, _] = w.people().await;
    let owned = dir
        .path()
        .join("movies/River [tmdbid-10]/River [tmdbid-10].mkv");
    let legacy = dir.path().join("movies/Legacy/River.mkv");
    w.stand.add([
        disk_item(film("river", "River", 10, 1), &owned),
        disk_item(film("old", "River", 10, 2), &legacy),
    ]);
    w.asked("Ada", "movie", 10, 10);
    refuses_mixed_files(&w, &owner, "movie", &[&owned, &legacy]).await;
    w.stand
        .items
        .lock()
        .unwrap()
        .retain(|row| row["Id"] != "old");
    let versions = |sources: Value| {
        let mut items = w.stand.items.lock().unwrap();
        let film = items.iter_mut().find(|row| row["Id"] == "river").unwrap();
        film["MediaSources"] = sources;
    };
    versions(json!([{"Path":owned},{"Path":legacy}]));
    refuses_mixed_files(&w, &owner, "movie", &[&owned, &legacy]).await;
    versions(json!([{"Path":owned}]));
    let second = owned.with_file_name("River.mkv");
    fs::rename(&legacy, &second).unwrap();
    refuses_mixed_files(&w, &owner, "movie", &[&owned, &second]).await;
    fs::remove_file(second).unwrap();
    let (status, body) = owner.post(REMOVE, movie(10)).await;
    assert_eq!(status, 200, "{body}");
    assert!(!owned.exists());
}
