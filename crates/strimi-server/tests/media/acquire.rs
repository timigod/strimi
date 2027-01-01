use crate::world::{ADA, BEN, Browser, World, film, show};
use axum::{
    Router,
    http::{Method, Uri},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::{MetadataExt, symlink},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use strimi_acquire::AcquireConfig;

const ASK: &str = "/api/requests";
const ACTIVITY: &str = "/api/requests/activity";
const TICK: &str = "/api/admin/acquire/tick";
const STATUS: &str = "/api/admin/acquire/status";
const PLAN: &str = "/api/admin/retention/plan";
const RUN: &str = "/api/admin/retention/run";
const REMOVE: &str = "/api/owner/media/remove";
const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

fn roots(dir: &Path) -> Value {
    json!({"movies_dir":dir.join("movies"),"tv_dir":dir.join("tv"),"staging_dir":dir.join("stage")})
}
fn title(id: i64) -> Value {
    json!({"mediaType":"movie","tmdbId":id})
}
fn catalog(world: &World) {
    for id in 1..=8 {
        world.stand.answer(&format!("GET /tmdb/movie/{id}"),200,json!({"id":id,"title":format!("Movie {id}"),"release_date":if id==8{"2999-10-10"}else{"2020-01-01"}}));
    }
    world.stand.answer("GET /tmdb/tv/10",200,json!({"id":10,"name":"River","first_air_date":"2020-01-01",
        "external_ids":{"imdb_id":"tt0000011","tvdb_id":13},
        "seasons":[{"season_number":1,"episode_count":3,"air_date":"2020-01-01"},{"season_number":2,"episode_count":1,"air_date":"2021-06-01"}]}));
    for sn in [1, 2] {
        let rows:Vec<_>=(1..=if sn==1{3}else{1}).map(|ep|json!({"id":sn*100+ep,"episode_number":ep,"name":format!("Part {ep}"),"overview":"On a boat.","air_date":format!("2020-0{sn}-0{ep}")})).collect();
        world.stand.answer(
            &format!("GET /tmdb/tv/10/season/{sn}"),
            200,
            json!({"episodes":rows}),
        );
    }
}
async fn tick(owner: &Browser) -> Value {
    let (status, r) = owner.post(TICK, json!({})).await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(r["errors"], 0, "{r}");
    r
}
async fn make_world(cfg: Value) -> World {
    let world = World::with(|config, around| {
        around.tmdb(&mut config.services);
        config.acquire = Some(AcquireConfig::from_json(&cfg.to_string()).unwrap());
        config.admin_secret = Some("private-test".into());
    })
    .await;
    catalog(&world);
    world
}
#[tokio::test]
async fn stalled_status_keeps_the_last_poll_failure_until_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let sab = Router::new().fallback(|uri: Uri| async move {
        let q: HashMap<_, _> =
            url::form_urlencoded::parse(uri.query().unwrap().as_bytes()).collect();
        match q["mode"].as_ref() {
            "queue" => json!({"queue":{"noofslots":0,"slots":[]}}),
            "history" => json!({"history":{"noofslots":20,"slots":[]}}),
            _ => json!({"status":true}),
        }
        .to_string()
    });
    tokio::spawn(async move { axum::serve(listener, sab).await.unwrap() });
    let world = make_world(json!({
        "roots":roots(dir.path()),
        "sabnzbd":{"url":base,"api_key":"test","complete_dir":dir.path().join("done"),"min_free_gib":0}
    })).await;
    let [owner, _, _] = world.people().await;
    tick(&owner).await;
    let db = Connection::open(world.app.config.data_dir.join("acquire.db")).unwrap();
    db.execute_batch(
        "INSERT INTO acquire_transfers(media_type,tmdb_id,season_number,release_guid,
        release_title,feed_id,backend,remote_id,status,created_at,updated_at,episodes)
        VALUES('tv',10,1,'job','River','feed','sabnzbd','job','stalled',1,1,'[1]');",
    )
    .unwrap();
    let (code, failed) = owner.post(TICK, json!({})).await;
    assert_eq!(code, 200);
    assert_eq!(failed["errors"], 1);
    assert_eq!(
        failed["lastErrors"],
        json!(["SABnzbd sent something unexpected: incomplete listing"])
    );
    tick(&owner).await;
    let status = owner.ok(STATUS).await;
    assert_eq!(status["stalledJobs"], 1);
    assert_eq!(status["ok"], false);
    assert_eq!(status["consecutiveFailures"], 2);
    db.execute_batch("UPDATE acquire_transfers SET status='mismatch',retry_at=9223372036854775807")
        .unwrap();
    tick(&owner).await;
    let idle = owner.ok(STATUS).await;
    assert_eq!(idle["ok"], false);
    assert_eq!(idle["lastSuccessAt"], status["lastSuccessAt"]);
    assert_eq!(idle["consecutiveFailures"], 3);
    assert_eq!(status["lastTick"]["errors"], 0);
    assert_eq!(status["lastTick"]["lastErrors"], failed["lastErrors"]);
    db.execute_batch("UPDATE acquire_transfers SET status='completed'")
        .unwrap();
    tick(&owner).await;
    assert_eq!(owner.ok(STATUS).await["lastTick"]["lastErrors"], json!([]));
}

#[tokio::test]
async fn native_orphans_offer_a_real_request_and_never_fake_a_retry() {
    let dir = tempfile::tempdir().unwrap();
    let world = make_world(json!({"roots":roots(dir.path())})).await;
    let [owner, ada, ben] = world.people().await;
    tick(&owner).await;
    world.asked("Ada", "tv", 10, 30);
    world.run(
        "INSERT INTO wishes (user_id, media_type, tmdb_id, created_at, done_at)
               SELECT id, 'tv', 10, 1, 2 FROM users WHERE name='Ada'",
    );
    let tv = json!({"mediaType":"tv","tmdbId":10});
    let detail = ada.ok("/api/catalog/tv/10").await;
    assert_eq!(detail["request"]["canRequest"], true, "{detail}");
    assert_eq!(detail["request"].get("phase"), Some(&Value::Null));
    assert_eq!(detail["request"]["canRetry"], false);
    let (status, reply) = ada.post("/api/requests/retry", tv.clone()).await;
    assert_eq!(status, 404);
    assert_eq!(reply["error"]["code"], "not_requested");
    assert_eq!(ada.post(ASK, tv).await.0, 201);
    assert!(ada.ok("/api/catalog/tv/10").await["request"]["phase"].is_string());

    world.asked("Ada", "movie", 1, 601);
    let detail = ada.ok("/api/catalog/movie/1").await;
    assert_eq!(detail["request"]["canRequest"], true);
    assert_eq!(detail["request"].get("phase"), Some(&Value::Null));
    assert_eq!(ben.post("/api/requests/cancel", title(1)).await.0, 403);
    let (status, reply) = ada.post("/api/requests/cancel", title(1)).await;
    assert_eq!((status, reply), (200, json!({"ok":true})));
    assert_eq!(
        world.one::<i64>("SELECT count(*) FROM external_requesters WHERE tmdb_id=1"),
        0
    );
}

#[tokio::test]
async fn shared_upcoming_request_without_an_order_allows_withdrawal_then_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let world = make_world(json!({"roots":roots(dir.path())})).await;
    let [owner, ada, ben] = world.people().await;
    tick(&owner).await;
    world.asked("Ada", "movie", 8, 3600);
    world.asked("Ben", "movie", 8, 3600);
    let detail = ada.ok("/api/catalog/movie/8").await;
    assert_eq!(detail["request"]["canWithdraw"], true);
    assert_eq!(
        ada.post("/api/requests/cancel", title(8)).await,
        (200, json!({"ok":true,"withdrawn":true}))
    );
    let remaining = "SELECT count(*) FROM external_requesters WHERE tmdb_id=8";
    assert_eq!(world.one::<i64>(remaining), 1);
    assert_eq!(
        ben.ok("/api/catalog/movie/8").await["request"]["phase"],
        "upcoming"
    );
    assert_eq!(
        ben.post("/api/requests/cancel", title(8)).await,
        (200, json!({"ok":true}))
    );
    assert_eq!(world.one::<i64>(remaining), 0);
}

#[tokio::test]
async fn recent_and_upcoming_asks_survive_reconciliation_without_an_order() {
    let dir = tempfile::tempdir().unwrap();
    let world = make_world(json!({"roots":roots(dir.path())})).await;
    let [owner, ada, _] = world.people().await;
    tick(&owner).await;
    world.asked("Ada", "movie", 8, 3600);
    assert_eq!(
        ada.ok("/api/catalog/movie/8").await["request"]["phase"],
        "upcoming"
    );
    world.asked("Ben", "movie", 2, 3600);
    world.asked("Ada", "movie", 2, 300);
    let detail = ada.ok("/api/catalog/movie/2").await;
    assert!(detail["request"]["phase"].is_string());
    assert_eq!(detail["request"]["canRetry"], false);
    let (status, reply) = ada.post("/api/requests/retry", title(2)).await;
    assert_eq!(status, 404);
    assert_eq!(reply["error"]["code"], "not_requested");
    assert_eq!(owner.post("/api/requests/cancel", title(2)).await.0, 200);
    assert_eq!(
        world.one::<i64>("SELECT count(*) FROM external_requesters WHERE tmdb_id=2"),
        0
    );
}

#[tokio::test]
async fn native_quota_attribution_retry_and_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let world = make_world(json!({"roots":roots(dir.path())})).await;
    let [owner, ada, ben] = world.people().await;
    assert_eq!(
        ada.ok("/api/capabilities").await["requests"]["available"],
        true
    );
    assert_eq!(ada.post(ASK, title(8)).await.0, 409);
    for id in 1..=4 {
        assert_eq!(ada.post(ASK, title(id)).await.0, 201);
    }
    let tv = json!({"mediaType":"tv","tmdbId":10});
    assert_eq!(ada.post(ASK, tv.clone()).await.0, 201);
    assert_eq!(ada.post(ASK, title(5)).await.1["code"], "unwatched_limit");
    assert_eq!(owner.post(ASK, title(6)).await.0, 201);
    let activity = ada.ok(ACTIVITY).await;
    assert_eq!(activity["unwatchedCount"], 5);
    assert!(
        activity["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v.get("addedBy").is_none())
    );
    let list = owner.ok(ACTIVITY).await;
    let river = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["tmdbId"] == 10)
        .unwrap();
    assert_eq!(river["addedBy"], "Ada");
    assert_eq!(river["episodesTotal"], 4);
    assert_eq!(river["seasons"].as_array().unwrap().len(), 2);
    assert_eq!(owner.ok("/api/catalog/tv/10").await["addedBy"], "Ada");
    assert_eq!(ben.get(STATUS).await.0, 403);
    assert_eq!(
        ben.request(Method::GET, STATUS)
            .header("X-Strimi-Admin-Secret", "private-test")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        owner
            .request(Method::GET, STATUS)
            .header("X-Strimi-Admin-Secret", "wrong")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(ben.post("/api/requests/cancel", title(1)).await.0, 403);
    assert_eq!(ada.post("/api/requests/cancel", title(1)).await.0, 200);
    assert_eq!(ada.post(ASK, title(5)).await.0, 201);
    assert_eq!(owner.ok(STATUS).await["activeTitles"], 6);
    let path = world.app.config.data_dir.join("acquire.db");
    assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
    let db = Connection::open(path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    // Move the request past its initial search period.
    world.run("UPDATE external_requesters SET added_at=1 WHERE tmdb_id=2");
    db.execute("UPDATE acquire_titles SET created_at=1 WHERE tmdb_id=2", [])
        .unwrap();
    tick(&owner).await;
    assert_eq!(
        ada.post("/api/requests/retry", title(2)).await.1["phase"],
        "searching"
    );
    assert_eq!(ada.post("/api/requests/retry", title(2)).await.0, 429);
    tick(&owner).await;
    assert!(
        world
            .stand
            .calls
            .lock()
            .unwrap()
            .iter()
            .all(|c| c.what.contains("/jf/") || c.what.contains("/tmdb/"))
    );
}

#[tokio::test]
async fn complete_inventory_keep_and_refused_deletions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let folder = root.join("movies/Harbour (2024) [tmdbid-7]");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("Harbour.mkv");
    fs::write(&path, b"film").unwrap();
    let world =
        make_world(json!({"roots":roots(root),"retention":{"low_pct":0.0,"high_pct":0.000001}}))
            .await;
    let [owner, ada, _] = world.people().await;
    let stand = &world.stand;
    stand.answer("GET /jf/Users", 200, json!([{"Id":ADA},{"Id":BEN}]));
    let mut item = film("harbour", "Harbour", 7, 1);
    item["DateCreated"] = json!("2020-01-01T00:00:00Z");
    item["Path"] = json!(path);
    item["UserData"] = json!({"Played":false,"IsFavorite":false,"PlayCount":0,"PlaybackPositionTicks":0,"PlayedPercentage":0});
    let set = |id: &str, row: &Value, total: usize| {
        stand.answer(
            &format!("GET /jf/Users/{id}/Items"),
            200,
            json!({"Items":[row],"TotalRecordCount":total}),
        )
    };
    set(ADA, &item, 1);
    set(BEN, &item, 1);
    let plan = owner.ok(PLAN).await;
    assert_eq!(plan["evictions"][0]["tmdbId"], 7, "{plan}");
    assert_eq!(ada.post("/api/admin/acquire/keep", title(7)).await.0, 403);
    assert_eq!(owner.post("/api/admin/acquire/keep", title(7)).await.0, 200);
    assert_eq!(owner.ok(PLAN).await["evictions"], json!([]));
    assert_eq!(
        owner
            .send(Method::DELETE, "/api/admin/acquire/keep/movie/7", None)
            .await
            .0,
        200
    );
    assert_eq!(owner.post(RUN, json!({})).await.1["dryRun"], true);
    assert_eq!(owner.post(RUN, json!({"execute":true})).await.0, 403);
    assert!(path.exists());
    stand.answer("GET /jf/Users", 206, json!([{"Id":ADA}]));
    assert_eq!(owner.ok(PLAN).await["complete"], false);
    stand.answer("GET /jf/Users", 200, json!([{"Id":ADA},{"Id":BEN}]));
    stand.answer(
        &format!("GET /jf/Users/{BEN}/Items"),
        206,
        json!({"Items":[item],"TotalRecordCount":1}),
    );
    assert_eq!(owner.ok(PLAN).await["complete"], false);
    set(BEN, &item, 2);
    assert_eq!(owner.ok(PLAN).await["complete"], false);
    item["UserData"]["IsFavorite"] = json!(true);
    set(BEN, &item, 1);
    assert_eq!(owner.ok(PLAN).await["evictions"], json!([]));
    item["UserData"]["IsFavorite"] = json!(false);
    item["UserData"]["PlaybackPositionTicks"] = json!(200);
    set(BEN, &item, 1);
    assert_eq!(owner.ok(PLAN).await["evictions"], json!([]));
    set(BEN, &item, 1);
    stand.answer(&format!("GET /jf/Users/{BEN}/Items"), 500, json!({}));
    assert_eq!(owner.ok(PLAN).await["complete"], false);
    let outside = root.join("outside.mkv");
    fs::write(&outside, "safe").unwrap();
    symlink(&outside, folder.join("escape.mkv")).unwrap();
    assert_ne!(owner.post(REMOVE, title(7)).await.0, 200);
    assert!(path.exists() && outside.exists());
    assert_eq!(ada.post(REMOVE, title(7)).await.0, 403);
}

const VIDEO: &[u8] = include_bytes!("../../../strimi-acquire/tests/data/video.mkv");

async fn transfers(root: &Path) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let url = base.clone();
    let calls = Arc::new(Mutex::new(vec![]));
    let log = calls.clone();
    let storage = root.join("done/job");
    fs::create_dir_all(&storage).unwrap();
    fs::write(storage.join("River.S01E02.mkv"), VIDEO).unwrap();
    let app=Router::new().fallback(move |uri:Uri|{
        let base=url.clone();
        let storage=storage.clone();
        log.lock().unwrap().push(uri.to_string());
        async move{
            let q:HashMap<_,_>=url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()).into_owned().collect();
            let ok=|data:Value|json!({"success":true,"data":data}).to_string();
            match uri.path(){
                "/feed"|"/cloud-feed"=>{
                    let tor=uri.path()=="/cloud-feed";
                    let ep=q.get("ep").and_then(|e|e.parse::<u32>().ok()).unwrap_or(3);
                    let link=if tor{format!("magnet:?xt=urn:btih:{HASH}")}else{format!("{base}/file{ep}")};
                    let mut xml=String::from("<rss xmlns:x='urn:attr'><channel>");
                    if ep==1 || !tor{
                        xml+=&format!("<item><title>River.S01E{ep:02}.1080p.WEB-DL.x264</title><guid>item{ep}</guid><enclosure url='{link}' length='1073741824'/><x:attr name='seeders' value='7'/><x:attr name='tmdbid' value='10'/></item>");
                    }
                    (xml+"</channel></rss>").into_bytes()
                }
                "/api"=>match q["mode"].as_str(){
                    "addurl"=>json!({"status":true,"nzo_ids":[q["name"].chars().last().unwrap().to_string()]}).to_string().into_bytes(),
                    "queue" if !q.contains_key("name")=>json!({"queue":{"noofslots":2,"slots":[{"nzo_id":"1","status":"Paused","labels":["ENCRYPTED"]},{"nzo_id":"3","status":"Downloading","percentage":"50","timeleft":"00:04:00"}]}}).to_string().into_bytes(),
                    "history"=>json!({"history":{"noofslots":1,"slots":[{"nzo_id":"2","status":"Completed","storage":storage}]}}).to_string().into_bytes(),
                    _=>json!({"status":true}).to_string().into_bytes()
                },
                "/torrents/checkcached"=>ok(json!({})).into_bytes(),
                "/torrents/createtorrent"=>ok(json!({"torrent_id":7})).into_bytes(),
                "/torrents/controltorrent"=>ok(json!(null)).into_bytes(),
                "/torrents/mylist"=>ok(json!([{"id":7,"download_finished":true,"download_present":true,"files":[{"id":9,"name":"River.S01E01.mkv","size":VIDEO.len()}]}])).into_bytes(),
                "/torrents/requestdl"=>ok(json!(format!("{base}/video"))).into_bytes(),
                "/video"=>VIDEO.to_vec(),
                "/sub/subtitles"=>json!({"data":[{"attributes":{"language":"en","feature_details":{"parent_tmdb_id":10,"season_number":1,"episode_number":q.get("episode_number").and_then(|n|n.parse::<u32>().ok())},"moviehash_match":true,"files":[{"file_id":12,"file_name":"good.srt"}]}}]}).to_string().into_bytes(),
                "/sub/download"=>json!({"link":format!("{base}/words")}).to_string().into_bytes(),
                "/words"=>b"1\n00:00:00,000 --> 00:00:03,000\nHello\n".to_vec(),
                _=>Vec::new()
            }
        }
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, calls)
}
#[tokio::test]
async fn encrypted_transfer_falls_back_imports_and_alerts_early() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (base, calls) = transfers(root).await;
    let world=make_world(json!({"roots":roots(root),
        "feeds":[{"id":"a","name":"A","protocol":"newznab","url":format!("{base}/feed")},{"id":"b","name":"B","protocol":"torznab","url":format!("{base}/cloud-feed")}],
        "sabnzbd":{"url":base,"api_key":"test","complete_dir":root.join("done"),"min_free_gib":0},
        "debrid":{"provider":"torbox","url":base,"api_key":"test","download_dir":root.join("cloud")},
        "subtitles":{"opensubtitles_api_key":"test","opensubtitles_url":format!("{base}/sub")}
    })).await;
    let [owner, ada, _] = world.people().await;
    let tv = json!({"mediaType":"tv","tmdbId":10});
    world
        .stand
        .sessions
        .lock()
        .unwrap()
        .push(json!({"NowPlayingItem":{"Id":"other"}}));
    let video = |ep| {
        root.join(format!(
            "tv/River (2020) [tmdbid-10]/Season 01/River (2020) [tmdbid-10] - S01E{ep:02}.mkv"
        ))
    };
    let index_river = |eps: &[u32]| {
        let mut rows = show("river", "River", 10, 1, 2);
        rows.retain(|row| {
            row["Type"] != "Episode"
                || row["IndexNumber"]
                    .as_u64()
                    .is_some_and(|ep| eps.contains(&(ep as u32)))
        });
        for row in &mut rows {
            if row["Type"] == "Episode"
                && let Some(ep) = row["IndexNumber"].as_u64()
            {
                row["Path"] = json!(video(ep as u32));
            }
        }
        world
            .stand
            .items
            .lock()
            .unwrap()
            .retain(|row| row["Id"] != "river" && row["SeriesId"] != "river");
        world.stand.add(rows);
    };
    assert_eq!(ada.post(ASK, tv.clone()).await.0, 201);
    let r = tick(&owner).await;
    assert_eq!(r["failed"], 1, "{r}");
    // The fast second episode stays private throughout the fallback.
    assert_eq!(r["imported"], 0, "{r}");
    assert!(!video(2).exists());
    let source = root.join("done/job/River.S01E02.mkv");
    let inode = source.metadata().unwrap().ino();
    let db = Connection::open(world.app.config.data_dir.join("acquire.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT reason FROM acquire_blocklist", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "encrypted"
    );
    world.stand.sessions.lock().unwrap().clear();
    // The worker wakes immediately and publishes E01 for indexing.
    assert_eq!(tick(&owner).await["imported"], 0);
    assert!(video(1).exists() && !video(2).exists());
    assert_eq!(ada.post("/api/requests/cancel", tv.clone()).await.0, 409);
    index_river(&[1]);
    assert_eq!(tick(&owner).await["imported"], 1);
    assert_eq!(video(2).metadata().unwrap().ino(), inode);
    assert!(source.exists());
    index_river(&[1, 2]);
    assert_eq!(tick(&owner).await["imported"], 1);
    assert!(!source.exists());
    tick(&owner).await;
    assert_eq!(fs::read(video(1)).unwrap(), VIDEO);
    assert!(
        fs::read_to_string(video(1).with_extension("en.srt"))
            .unwrap()
            .contains("Hello")
    );
    let nfo = fs::read_to_string(video(1).with_extension("nfo")).unwrap();
    assert!(nfo.contains("Part 1") && nfo.contains("On a boat.") && nfo.contains("2020-01-01"));
    let activity = ada.ok(ACTIVITY).await;
    let row = &activity["items"][0];
    assert_eq!(row["phase"], "ready", "{row}");
    assert_eq!(row["done"], 2);
    assert_eq!(row["total"], 4);
    assert_eq!(row["percent"], 62);
    assert!(row["etaSeconds"].as_i64().unwrap() > 0);
    let hub = ada.ok("/api/catalog/tv/10").await;
    assert_eq!(hub["request"]["phase"], "ready");
    assert_eq!(hub["request"]["episodesReady"], 2);
    assert_eq!(hub["request"]["seasons"][1]["episodesTotal"], 1);
    let season = ada.ok("/api/library/shows/river/seasons/1").await;
    assert_eq!(
        season["missingEpisodes"],
        json!([{
            "episodeNumber":3,"name":"Part 3","phase":"acquiring","airDate":"2020-01-03"
        }])
    );
    for (path, key) in [
        ("/api/home", "recentlyAdded"),
        ("/api/library/items", "items"),
    ] {
        let page = ada.ok(path).await;
        let card = &page[key][0];
        assert_eq!(card["requestStatus"], "ready", "{card}");
        assert_eq!(card["episodesReady"], 2);
        assert_eq!(card["episodesTotal"], 4);
        assert!(card.get("addedBy").is_none());
        assert_eq!(owner.ok(path).await[key][0]["addedBy"], "Ada");
    }
    let status = owner.ok(STATUS).await;
    assert!(status["disk"]["totalBytes"].as_u64().unwrap() > 0);
    assert_eq!(status["feedHealth"].as_array().unwrap().len(), 2);
    assert_eq!(status["activeTransfers"], 1);
    assert!(!status.to_string().contains(&base));
    for part in [
        "value=35M",
        "value=50M",
        "/torrents/checkcached",
        "/torrents/createtorrent",
        "name=delete",
    ] {
        assert!(
            calls.lock().unwrap().iter().any(|u| u.contains(part)),
            "{part}"
        );
    }
    tokio::time::timeout(Duration::from_secs(6), async {
        while world.stand.calls_to("POST /jf/Library/Refresh").is_empty()
            || world.one::<i64>("SELECT count(*) FROM wishes WHERE done_at IS NOT NULL") == 0
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(ada.post(REMOVE, tv.clone()).await.0, 403);
    let extra = video(1).with_file_name("extra.mkv");
    fs::write(&extra, "private").unwrap();
    world.stand.add(show("other", "Elsewhere", 111, 2, 1));
    world.watching("Ada", "other-e1");
    *world.stand.sessions.lock().unwrap() =
        vec![json!({"NowPlayingItem":{"Type":"Episode","Id":"old","SeriesId":"other"}})];
    let (status, reply) = owner.post(REMOVE, tv.clone()).await;
    assert_eq!(status, 409);
    assert_eq!(reply["error"]["code"], "unverified_files");
    assert!(video(1).exists() && video(2).exists());
    assert_eq!(fs::read(&extra).unwrap(), b"private");
    let note = extra.with_extension("txt");
    fs::rename(extra, &note).unwrap();
    assert_eq!(owner.post(REMOVE, tv).await.0, 200);
    world.stand.sessions.lock().unwrap().clear();
    world.run("UPDATE watch_leases SET live_until=0");
    assert_eq!(fs::read(&note).unwrap(), b"private");
    assert!(!video(1).with_extension("en.srt").exists());
    assert!(!video(1).with_extension("nfo").exists());
    tick(&owner).await;
    assert!(!video(1).exists() && !video(2).exists());
    assert!(!root.join("done/job/River.S01E02.mkv").exists());
    assert_eq!(
        db.query_row("SELECT count(*) FROM acquire_seasons", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(world.stand.calls_to("DELETE /jf/Items/river").is_empty());
}

#[tokio::test]
async fn prefetch_uses_one_viewers_progress_and_only_runs_on_a_tick() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("tv/River (2020) [tmdbid-10]/Season 01");
    fs::create_dir_all(&folder).unwrap();
    let (base, _) = transfers(dir.path()).await;
    let world=make_world(json!({"roots":roots(dir.path()),
        "sabnzbd":{"url": base, "api_key":"test","complete_dir":dir.path().join("done"),"min_free_gib":0},
        "retention":{"prefetch_max_used_pct":1.0}
    })).await;
    let [owner, _, _] = world.people().await;
    let stand = &world.stand;
    stand.answer(
        "GET /jf/Users",
        200,
        json!({"Items":[{"Id":ADA},{"Id":BEN}],"TotalRecordCount":2}),
    );
    let set = |user: &str, watched: &[usize]| {
        let mut rows = show("river", "River", 10, 1, 3);
        for (i, row) in rows.iter_mut().enumerate() {
            let played = i > 1 && watched.contains(&(i - 1));
            row["UserData"] = json!({"IsFavorite":false,"PlaybackPositionTicks":0,"PlayCount":u8::from(played),"Played":played,
                "LastPlayedDate":played.then_some("2025-01-02T00:00:00Z")});
            if i > 1 {
                let path = folder.join(format!("part{i}.mkv"));
                fs::write(&path, "part").unwrap();
                row["Path"] = json!(path);
                row["DateCreated"] = json!("2024-01-01T00:00:00Z");
            }
        }
        stand.answer(
            &format!("GET /jf/Users/{user}/Items"),
            200,
            json!({"Items":rows,"TotalRecordCount":5}),
        );
    };
    set(ADA, &[1]);
    set(BEN, &[2]);
    assert_eq!(owner.ok(PLAN).await["prefetch"], json!([]));
    set(ADA, &[1, 2]);
    let plan = owner.ok(PLAN).await;
    assert_eq!(plan["prefetch"], json!([[10, 2]]), "{plan}");
    assert_eq!(owner.ok(STATUS).await["activeTitles"], 0);
    let r = tick(&owner).await;
    assert_eq!(r["prefetched"], json!([[10, 2]]));
    assert_eq!(owner.ok(PLAN).await["prefetch"], json!([]));
}

#[tokio::test]
async fn maintenance_cli_requires_two_consents_and_complete_playback_data() {
    use tokio::process::Command;
    let world = World::start().await;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let folder = root.join("movies/Harbour (2024) [tmdbid-7]");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("Harbour.mkv");
    fs::write(&path, b"film").unwrap();
    let cfg =
        json!({"roots":roots(root),"retention":{"high_pct":0.000001,"low_pct":0.0,"execute":true}});
    let settings = root.join("settings.json");
    fs::write(&settings, cfg.to_string()).unwrap();
    let stand = &world.stand;
    stand.answer("GET /jf/Users", 200, json!([{"Id":ADA}]));
    let mut movie = film("harbour", "Harbour", 7, 1);
    movie["DateCreated"] = json!("2020-01-01T00:00:00Z");
    movie["Path"] = json!(path);
    movie["UserData"] =
        json!({"Played":false,"IsFavorite":false,"PlayCount":0,"PlaybackPositionTicks":0});
    let rows = format!("GET /jf/Users/{ADA}/Items");
    let cli = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_strimi-server"));
        command
            .env_clear()
            .env("STRIMI_DATA_DIR", root.join("data"))
            .env(
                "STRIMI_MEDIA_UPSTREAM_URL",
                world.app.config.upstream.as_ref().unwrap().base.as_str(),
            )
            .env("STRIMI_MEDIA_UPSTREAM_TOKEN", "test")
            .env("STRIMI_ACQUIRE_CONFIG", &settings)
            .args(args);
        command
    };
    let run = async |args: &[&str]| {
        let output = cli(args).output().await.unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let fresh = run(&["acquire", "status"]).await;
    assert_eq!(fresh["activeTitles"], 0);
    assert_eq!(fresh["activeTransfers"], 0);
    assert_eq!(fresh["seasons"], json!([]));
    let invalid = cli(&["retention"])
        .env_remove("STRIMI_ACQUIRE_CONFIG")
        .env("STRIMI_ACQUIRE_CONFIG_JSON", "private-invalid-value")
        .output()
        .await
        .unwrap();
    assert!(
        !invalid.status.success()
            && !String::from_utf8_lossy(&invalid.stderr).contains("private-invalid-value")
    );
    let mut guarded = cfg.clone();
    guarded["retention"]["execute"] = json!(false);
    let refused = cli(&["retention", "--execute"])
        .env_remove("STRIMI_ACQUIRE_CONFIG")
        .env("STRIMI_ACQUIRE_CONFIG_JSON", guarded.to_string())
        .output()
        .await
        .unwrap();
    assert!(!refused.status.success());
    assert_eq!(run(&["retention", "--execute"]).await["complete"], false);
    stand.answer(&rows, 200, json!({"Items":[movie],"TotalRecordCount":1}));
    stand
        .sessions
        .lock()
        .unwrap()
        .push(json!({"NowPlayingItem":{"Id":"harbour"}}));
    assert_eq!(
        run(&["retention", "--execute"]).await["evictions"],
        json!([])
    );
    stand.sessions.lock().unwrap().clear();
    assert_eq!(run(&["retention"]).await["plannedBytes"], 4);
    assert_eq!(run(&["retention", "--dry-run"]).await["dryRun"], true);
    assert!(path.exists());
    assert_eq!(run(&["acquire", "status"]).await["activeTitles"], 0);
    assert_eq!(run(&["retention", "--execute"]).await["freedBytes"], 4);
    assert!(!path.exists());
    assert_eq!(world.stand.calls_to("POST /jf/Library/Refresh").len(), 1);
}

#[tokio::test]
async fn legacy_folders_join_retention_while_refusing_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let legacy_movie_dir = root.join("movies/Angel Dust (1994)");
    let legacy_tv_dir = root.join("tv/River/Season 01");
    fs::create_dir_all(&legacy_movie_dir).unwrap();
    fs::create_dir_all(&legacy_tv_dir).unwrap();
    let movie_path = legacy_movie_dir.join("Angel Dust.mkv");
    let ep_path = legacy_tv_dir.join("River - S01E01.mkv");
    fs::write(&movie_path, b"film").unwrap();
    fs::write(&ep_path, b"episode").unwrap();
    let world =
        make_world(json!({"roots":roots(root),"retention":{"low_pct":0.0,"high_pct":0.000001}}))
            .await;
    let [owner, _, _] = world.people().await;
    let stand = &world.stand;
    stand.answer("GET /jf/Users", 200, json!([{"Id":ADA},{"Id":BEN}]));
    let mut movie = film("angel", "Angel Dust", 7, 1);
    movie["DateCreated"] = json!("2020-01-01T00:00:00Z");
    movie["Path"] = json!(movie_path);
    movie["UserData"] = json!({"Played":false,"IsFavorite":false,"PlayCount":0,"PlaybackPositionTicks":0,"PlayedPercentage":0});
    let mut tv = show("river", "River", 10, 1, 1);
    for row in &mut tv {
        row["DateCreated"] = json!("2021-01-01T00:00:00Z");
        row["UserData"] = json!({"Played":false,"IsFavorite":false,"PlayCount":0,"PlaybackPositionTicks":0,"PlayedPercentage":0});
        if row["Type"] == "Episode" {
            row["Path"] = json!(ep_path);
        }
    }
    let mut items = vec![movie];
    items.extend(tv);
    let total = items.len();
    for user in [ADA, BEN] {
        stand.answer(
            &format!("GET /jf/Users/{user}/Items"),
            200,
            json!({"Items":items,"TotalRecordCount":total}),
        );
    }
    let plan = owner.ok(PLAN).await;
    assert_eq!(plan["complete"], true, "{plan}");
    let ids: Vec<i64> = plan["evictions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["tmdbId"].as_i64())
        .collect();
    assert!(ids.contains(&7) && ids.contains(&10), "{plan}");

    let outside = root.join("outside.mkv");
    fs::write(&outside, b"outside").unwrap();
    fs::remove_file(&movie_path).unwrap();
    symlink(&outside, &movie_path).unwrap();
    assert_eq!(owner.ok(PLAN).await["complete"], false);
}

#[tokio::test]
async fn silent_upgrade_waits_for_both_playback_authorities() {
    movie_upgrade(false).await
}

#[tokio::test]
async fn owner_can_remove_a_movie_while_an_upgrade_is_held() {
    movie_upgrade(true).await
}

async fn movie_upgrade(remove: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let url = base.clone();
    let storage = root.join("done");
    for (id, quality, bytes) in [
        ("first", "1080p", VIDEO),
        (
            "upgrade",
            "2160p",
            include_bytes!("../../../strimi-acquire/tests/data/3840x2160.mkv").as_slice(),
        ),
    ] {
        fs::create_dir_all(storage.join(id)).unwrap();
        fs::write(
            storage.join(id).join(format!("Harbour.2020.{quality}.mkv")),
            bytes,
        )
        .unwrap();
    }
    let service=Router::new().fallback(move |uri:Uri|{
        let base=url.clone();
        let storage=storage.clone();
        async move {
            let q:HashMap<_,_>=url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()).into_owned().collect();
            if uri.path()=="/feed" {
                return format!("<rss><channel>
                    <item><title>Harbour.2020.1080p.WEB-DL.x264</title><guid>first</guid><enclosure url='{base}/first' length='1073741824'/></item>
                    <item><title>Harbour.2020.2160p.WEB-DL.x264</title><guid>upgrade</guid><enclosure url='{base}/upgrade' length='4294967296'/></item>
                    </channel></rss>");
            }
            match q["mode"].as_str() {
                "addurl"=>json!({"status":true,"nzo_ids":[q["name"].rsplit('/').next().unwrap()]}),
                "queue" if !q.contains_key("name")=>json!({"queue":{"noofslots":0,"slots":[]}}),
                "history" if !q.contains_key("name")=>json!({"history":{"noofslots":2,"slots":[
                    {"nzo_id":"first","status":"Completed","storage":storage.join("first")},
                    {"nzo_id":"upgrade","status":"Completed","storage":storage.join("upgrade")}
                ]}}),
                _=>json!({"status":true}),
            }.to_string()
        }
    });
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let world = make_world(json!({"roots":roots(root),
        "feeds":[{"id":"a","name":"A","protocol":"newznab","url":format!("{base}/feed")}],
        "sabnzbd":{"url":base,"api_key":"test","complete_dir":root.join("done"),"min_free_gib":0},
        "retention":{"high_pct":1.0}
    }))
    .await;
    world.stand.answer(
        "GET /tmdb/movie/7",
        200,
        json!({"id":7,"title":"Harbour","release_date":"2020-01-01"}),
    );
    let [owner, ada, _] = world.people().await;
    let db = Connection::open(world.app.config.data_dir.join("acquire.db")).unwrap();
    assert_eq!(ada.post(ASK, title(7)).await.0, 201);
    let path = root.join("movies/Harbour (2020) [tmdbid-7]/Harbour (2020) [tmdbid-7].mkv");
    let mut item = film("harbour", "Harbour", 7, 1);
    item["Path"] = json!(path);
    world.stand.add([item]);
    let mut arrived = tick(&owner).await;
    for _ in 1..10 {
        if arrived["imported"] != 0 {
            break;
        }
        arrived = tick(&owner).await;
    }
    assert_eq!(arrived["imported"], 1, "{arrived}");
    assert_eq!(fs::read(&path).unwrap(), VIDEO);
    let stamps = || {
        db.query_row(
            "SELECT created_at,requested_by FROM acquire_titles",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .unwrap()
    };
    let initial = stamps();
    let arrivals =
        || world.one::<i64>("SELECT count(*) FROM wishes WHERE tmdb_id=7 AND done_at IS NOT NULL");
    tokio::time::timeout(Duration::from_secs(6), async {
        while arrivals() == 0 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(arrivals(), 1);
    db.execute("UPDATE acquire_titles SET next_check_at=0", [])
        .unwrap();
    assert_eq!(tick(&owner).await["submitted"], 1);
    assert_eq!(owner.ok(STATUS).await["activeTransfers"], 1);
    let quota = ada.ok(ACTIVITY).await["unwatchedCount"].clone();
    world.watching("Ada", "harbour");
    for source in ["lease", "session"] {
        if source == "session" {
            world.run("UPDATE watch_leases SET live_until=0");
            world.stand.sessions.lock().unwrap().push(json!({"NowPlayingItem":{"Id":"another-id","Type":"Movie","ProviderIds":{"Tmdb":"7"}}}));
            db.execute(
                "UPDATE acquire_transfers SET hold_started_at=1 WHERE upgrade=1",
                [],
            )
            .unwrap();
        }
        // Preparation may outlast a tick. Neither playback authority may
        // allow publication while the worker finishes or the job is held.
        for attempt in 1..=10 {
            let held = tick(&owner).await;
            assert_eq!(held["imported"], 0);
            assert_eq!(held["upgraded"], 0);
            assert_eq!(fs::read(&path).unwrap(), VIDEO);
            let status: String = db
                .query_row(
                    "SELECT status FROM acquire_transfers WHERE upgrade=1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            if source == "lease" && status == "extracting" && attempt < 10 {
                continue;
            }
            assert_eq!(status, "holding", "{source}");
            break;
        }
        assert_eq!(
            ada.ok("/api/catalog/movie/7").await["request"]["phase"],
            "ready"
        );
        assert_eq!(ada.ok(ACTIVITY).await["items"][0]["phase"], "ready");
        assert_eq!(
            ada.ok("/api/home").await["recentlyAdded"][0]["requestStatus"],
            "ready"
        );
    }
    world.stand.sessions.lock().unwrap().clear();
    if remove {
        let (code, reply) = owner.post(REMOVE, title(7)).await;
        assert_eq!(code, 200, "{reply}");
        tick(&owner).await;
        assert!(!path.exists());
        assert_eq!(fs::read_dir(root.join("movies")).unwrap().count(), 0);
        assert_eq!(
            db.query_row(
                "SELECT status FROM acquire_transfers WHERE upgrade=1",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "cancelled"
        );
        assert_eq!(owner.ok(STATUS).await["activeTransfers"], 0);
        return;
    }
    let done = tick(&owner).await;
    assert_eq!(done["upgraded"], 1, "{done}");
    assert_eq!(done["imported"], 0);
    assert_eq!(
        fs::read(&path).unwrap(),
        include_bytes!("../../../strimi-acquire/tests/data/3840x2160.mkv")
    );
    assert_eq!(stamps(), initial);
    assert_eq!(arrivals(), 1);
    assert_eq!(ada.ok(ACTIVITY).await["unwatchedCount"], quota);
    assert_eq!(
        ada.ok("/api/catalog/movie/7").await["request"]["phase"],
        "ready"
    );
    assert!(world.stand.calls_to("POST /jf/Library/Refresh").len() >= 2);
    tick(&owner).await;
    assert_eq!(owner.ok(STATUS).await["activeTransfers"], 0);
}

async fn cli_status(data: &Path, config: &Value) -> Value {
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_strimi-server"))
        .env_clear()
        .env("STRIMI_DATA_DIR", data)
        .env("STRIMI_ACQUIRE_CONFIG_JSON", config.to_string())
        .args(["acquire", "status"])
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[tokio::test]
async fn cli_status_never_creates_databases_or_checkpoint_sidecars() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .prefix("data ?#% ")
        .tempdir()
        .unwrap();
    let data = dir.path();
    let cfg = json!({"roots":roots(data),"feeds":[
        {"id":"main","name":"Main","protocol":"newznab","url":"http://127.0.0.1:1/feed"},
        {"id":"off","name":"Off","protocol":"torznab","url":"http://127.0.0.1:1/off","enabled":false}
    ]});
    let empty = cli_status(data, &cfg).await;
    assert_eq!(fs::read_dir(data).unwrap().count(), 0);
    assert_eq!(empty["ok"], false);
    assert_eq!(empty["activeTitles"], 0);
    assert_eq!(empty["activeTransfers"], 0);
    assert_eq!(empty.get("lastSuccessAt"), Some(&Value::Null));
    assert_eq!(
        empty["feedHealth"],
        json!([{"id":"main","failures":0,"resting":false,"retryAt":0}])
    );
    assert!(empty["disk"]["totalBytes"].as_u64().unwrap() > 0);

    let path = data.join("acquire.db");
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    strimi_acquire::db::init_schema(&db).unwrap();
    db.execute_batch("INSERT INTO acquire_meta VALUES('last_success_at','123',123),('consecutive_errors','2',456);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    assert_eq!(fs::read_dir(data).unwrap().count(), 1);
    for mode in [0o755, 0o555] {
        fs::set_permissions(data, fs::Permissions::from_mode(mode)).unwrap();
        let status = cli_status(data, &cfg).await;
        assert_eq!(status["ok"], false);
        assert_eq!(status["lastSuccessAt"], 123);
        assert_eq!(status["consecutiveFailures"], 2);
        assert_eq!(status["feedHealth"], empty["feedHealth"]);
        assert_eq!(fs::read_dir(data).unwrap().count(), 1);
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    fs::set_permissions(data, fs::Permissions::from_mode(0o700)).unwrap();
}

#[tokio::test]
async fn cli_status_matches_live_worker_on_success_and_feed_outage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let service = Router::new().fallback(|uri: Uri| async move {
        use axum::http::StatusCode;
        if uri.path() == "/feed" {
            return (StatusCode::SERVICE_UNAVAILABLE, "private outage response");
        }
        (StatusCode::OK, r#"{"status":true,"queue":{"slots":[],"noofslots":0},"history":{"slots":[],"noofslots":0}}"#)
    });
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let cfg = json!({"roots":roots(root),
        "feeds":[{"id":"main","name":"Main","protocol":"newznab","url":format!("{base}/feed")}],
        "sabnzbd":{"url":base,"api_key":"test","complete_dir":root.join("done"),"min_free_gib":0}
    });
    let world = make_world(cfg.clone()).await;
    let [owner, ada, _] = world.people().await;
    let data = &world.app.config.data_dir;
    let compare = async |status: &Value| {
        let saved = cli_status(data, &cfg).await;
        for key in [
            "ok",
            "lastSuccessAt",
            "consecutiveFailures",
            "lastTick",
            "feedHealth",
            "retentionPlan",
            "unmatchedFiles",
            "activeTitles",
            "activeTransfers",
        ] {
            assert_eq!(saved.get(key), Some(&status[key]), "{key}: {saved}");
        }
        assert!(!saved.to_string().contains("private outage response"));
        assert!(!saved.to_string().contains(&base));
    };
    tick(&owner).await;
    let healthy = owner.ok(STATUS).await;
    assert_eq!(healthy["ok"], true);
    assert!(healthy["lastSuccessAt"].is_i64());
    assert_eq!(healthy["consecutiveFailures"], 0);
    assert_eq!(healthy["feedHealth"][0]["failures"], 0);
    assert_eq!(healthy["lastTick"]["errors"], 0);
    compare(&healthy).await;

    assert_eq!(ada.post(ASK, title(1)).await.0, 201);
    let outage = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = owner.ok(STATUS).await;
            if status["feedHealth"][0]["failures"].as_u64().unwrap() > 0 {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(outage["ok"], false);
    assert_eq!(outage["lastSuccessAt"], healthy["lastSuccessAt"]);
    assert_eq!(outage["consecutiveFailures"], 1);
    assert_eq!(outage["feedHealth"][0]["id"], "main");
    assert_eq!(outage["feedHealth"][0]["resting"], true);
    assert!(outage["lastTick"]["lastErrors"].to_string().contains("503"));
    compare(&outage).await;
}
