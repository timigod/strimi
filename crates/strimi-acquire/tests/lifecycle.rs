use axum::{
    Router,
    body::Bytes,
    http::{HeaderMap, StatusCode, Uri},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{MetadataExt, symlink},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
};
use strimi_acquire::{
    AcquireConfig, AcquireEngine, Result, config::*, engine::*, feeds::*, importer::*, scoring::*,
    subtitles::*, transfers::*, types::*,
};
use tempfile::tempdir;

const SRT: &str = "1\n00:00:00,000 --> 00:00:03,000\nHello\n";
const ASS: &str = "[Script Info]\n[Events]\nDialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,Hi";
const HASH: &str = "0123456789abcdef0123456789abcdef01234567";
#[derive(Clone)]
struct Mock {
    base: String,
    seen: Arc<Mutex<Vec<String>>>,
    streaming: Arc<AtomicBool>,
    completed: Arc<AtomicBool>,
}
impl Mock {
    async fn new(root: &Path) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service = Self {
            base: format!("http://{}", listener.local_addr().unwrap()),
            seen: Default::default(),
            streaming: Default::default(),
            completed: Default::default(),
        };
        let state = service.clone();
        let root = root.to_owned();
        let app = Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: Bytes| {
            let state = state.clone();
            let root = root.clone();
            async move { Self::answer(state, root, uri, headers, body) }
        });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        service
    }
    fn answer(
        state: Self,
        root: std::path::PathBuf,
        uri: Uri,
        headers: HeaderMap,
        body: Bytes,
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        state.seen.lock().unwrap().push(uri.to_string());
        let url = &state.base;
        let q: BTreeMap<_, _> = url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
            .into_owned()
            .collect();
        let success = |data: Value| json!({"success":true,"data":data}).to_string();
        let mut status = StatusCode::OK;
        let mut extra = HeaderMap::new();
        if uri.path().starts_with("/torrents/") {
            assert!(headers.contains_key("authorization"))
        }
        if uri.path().starts_with("/sub/") {
            assert!(headers.contains_key("api-key"))
        }
        let response=match uri.path(){
                    "/rest"=>{status=StatusCode::TOO_MANY_REQUESTS;extra.insert("retry-after","10".parse().unwrap());String::new()}
                    "/broken"=>{status=StatusCode::SERVICE_UNAVAILABLE;String::new()}
                    "/usenet"|"/torrent"=>{
                        let tor=uri.path()=="/torrent";
                        let mut xml=String::from("<rss xmlns:x='urn:attr'><channel>");
                        let movie=q.get("t").is_some_and(|t|t=="movie");
                        let (title,ep)=if movie{("River.2020".into(),0)}else{
                            let ep=q.get("ep").and_then(|n|n.parse().ok()).unwrap_or(3);
                            (format!("River.S01E{ep:02}"),ep)
                        };
                        if ep!=2 || !tor{
                            let link=if tor{format!("magnet:?xt=urn:btih:{HASH}")}else{format!("{url}/nzb{ep}")};
                            xml+=&format!("<item><title>{title}.1080p.WEB-DL.x264</title><guid>item{ep}</guid><enclosure url='{link}' length='1073741824'/><x:attr name='seeders' value='7'/><x:attr name='tmdbid' value='10'/></item>");
                        }
                        xml+"</channel></rss>"
                    }
                    "/api"=>match q["mode"].as_str(){
                        "addurl"=>json!({"status":true,"nzo_ids":[if q["name"].ends_with('2'){"two"}else if q["name"].ends_with('3'){"three"}else{"one"}]}).to_string(),
                        "queue" if !q.contains_key("name")=>json!({"queue":{"slots":[{"nzo_id":"one","status":"Paused","labels":["ENCRYPTED"]},{"nzo_id":"two","status":"Downloading"},{"nzo_id":"stale","status":"Paused","fail_message":"Aborted, cannot be completed"}]}}).to_string(),
                        "history" if state.completed.load(Ordering::SeqCst)=>json!({"history":{"slots":[{"nzo_id":"two","status":"Completed","storage":root.join("done/job")}]}}).to_string(),
                        "history"=>json!({"history":{"slots":[]}}).to_string(),
                        _=>json!({"status":true}).to_string()
                    },
                    "/torrents/checkcached"=>success(json!({(HASH):{"name":"River"}})),
                    "/torrents/createtorrent"=>{
                        assert!(String::from_utf8_lossy(&body).contains("magnet:")||String::from_utf8_lossy(&body).contains("release.torrent"));
                        success(json!({"torrent_id":7}))
                    }
                    "/torrents/mylist"=>success(json!([{"id":7,"download_finished":true,"download_present":true,"files":[{"id":9,"name":"River.S01E01.mkv","size":5}]}])),
                    "/torrents/requestdl"=>success(json!(format!("{url}/movie"))),
                    "/torrents/controltorrent"=>{assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["operation"],"delete");success(Value::Null)}
                    "/movie"=>{assert!(!headers.contains_key("authorization"));"video".into()}
                    "/empty"=>String::new(),
                    "/sub/subtitles"=>json!({"data":[{"attributes":{"language":"en","moviehash_match":true,"files":[{"file_id":12,"file_name":"good.srt"}]}},{"attributes":{"language":"en","files":[{"file_id":11}]}}]}).to_string(),
                    "/sub/download"=>{assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["file_id"],12);json!({"link":format!("{url}/words")}).to_string()}
                    "/words"=>{assert!(!headers.contains_key("api-key"));SRT.into()}
                    "/anime"=>json!([{"anidb_eid":42,"files":[{"attachments":[{"id":15,"filename":"English.ass","info":{"lang":"eng"}}]}]}]).to_string(),
                    "/attach/0000000f/English.ass.xz"=>{
                // The ASS fixture above in a single XZ stream.
                let data=hex::decode("fd377a585a000004e6d6b4460200210116000000742fe5a3e0004a00405d002d94c8cb4789f2ebe724c9c5e6c21d2cd3ef0a7fc3d6eabd5abcfea0b3504d7d56112bf7bd5d98f6dcab0fced45ffa5720e2b5f9c92f94fc277d5980a016acdc005ade4c2459a00b8b00015c4b6b3f86d71fb6f37d010000000004595a").unwrap();
                return (status,extra,data)
            },
                    "/bad/subtitles"=>json!({"data":[{"attributes":{"language":"en","files":[{"file_id":1}]}}]}).to_string(),
                    "/bad/download"=>json!({"link":format!("{url}/html")}).to_string(),
                    "/html"=>"<!DOCTYPE html><html>error</html>".into(),
                    other=>panic!("unexpected route {other}")
                };
        (status, extra, response.into_bytes())
    }
    fn hits(&self, text: &str) -> usize {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|u| u.contains(text))
            .count()
    }
    fn config(&self, root: &Path) -> AcquireConfig {
        for name in ["stage", "done/job", "cloud"] {
            fs::create_dir_all(root.join(name)).unwrap()
        }
        let base = &self.base;
        AcquireConfig::from_json(&json!({
            "roots":{"movies_dir":root.join("movies"),"tv_dir":root.join("tv"),"staging_dir":root.join("stage")},
            "feeds":[{"id":"a","name":"A","protocol":"newznab","url":format!("{base}/usenet")},{"id":"b","name":"B","protocol":"torznab","url":format!("{base}/torrent")}],
            "sabnzbd":{"url":base,"api_key":"test","complete_dir":root.join("done"),"min_free_gib":0},
            "debrid":{"provider":"torbox","url":base,"api_key":"test","download_dir":root.join("cloud")},
            "subtitles":{"opensubtitles_api_key":"test","opensubtitles_url":format!("{base}/sub")}
        }).to_string()).unwrap()
    }
}

fn target() -> Target {
    Target {
        ids: ProviderIds {
            tvdb: Some(13),
            imdb: Some("tt0000011".into()),
            ..ProviderIds::tmdb(10)
        },
        title: "River".into(),
        aliases: vec![],
        year: Some(2020),
        country: None,
        original_language: Some("en".into()),
        is_anime: false,
        profile: QualityProfile::default(),
        wanted: Wanted::Episode((1, 1)),
        episode_map: EpisodeMap::new([(1, 1), (1, 2), (1, 3), (2, 1)]),
    }
}
struct Catalogue;
impl Metadata for Catalogue {
    fn lookup(&self, _: MediaType, _: i64) -> BoxFuture<'_, Result<CatalogueTitle>> {
        Box::pin(async {
            Ok(CatalogueTitle {
                target: target(),
                details: Sidecars::default(),
                air_times: BTreeMap::from([((1, 1), 1), ((1, 2), 2), ((1, 3), 3), ((2, 1), 4)]),
                anime_ids: BTreeMap::new(),
            })
        })
    }
}
impl Library for Mock {
    fn streaming(&self) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async { Ok(self.streaming.load(Ordering::SeqCst)) })
    }
    fn refresh(&self, _: MediaType, _: i64) -> BoxFuture<'_, Result<()>> {
        Box::pin(async {
            self.seen.lock().unwrap().push("refresh".into());
            Ok(())
        })
    }
}

#[tokio::test]
async fn partial_answers_cooldowns_and_search_parameters() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let mut feeds = m.config(d.path()).feeds;
    for path in ["rest", "broken"] {
        feeds.push(FeedConfig {
            id: path.into(),
            url: format!("{}/{path}", m.base).parse().unwrap(),
            ..feeds[0].clone()
        });
    }
    let time = Arc::new(AtomicI64::new(100));
    let watch = time.clone();
    let set = FeedSet::new(&feeds, Arc::new(move || watch.load(Ordering::SeqCst))).unwrap();
    let result = set
        .search_tv(&TvQuery {
            ids: target().ids,
            season: Some(1),
            episode: Some(1),
            ..Default::default()
        })
        .await;
    assert_eq!(
        (
            result.answered,
            result.failures.len(),
            result.releases.len()
        ),
        (2, 2, 2)
    );
    assert_eq!(result.releases[1].infohash.as_deref(), Some(HASH));
    assert_eq!(result.releases[0].size_bytes, Some(GIB));
    for key in [
        "tvdbid=13",
        "imdbid=0000011",
        "tmdbid=10",
        "season=1",
        "ep=1",
    ] {
        assert_eq!(m.hits(key), 4)
    }
    set.search_raw(None, "one two").await;
    assert_eq!(m.hits("q=one+two"), 2);
    time.store(110, Ordering::SeqCst);
    set.search_movie(&MovieQuery {
        title: "River".into(),
        year: Some(2020),
        ..Default::default()
    })
    .await;
    assert_eq!(m.hits("/rest"), 2);
    assert_eq!(m.hits("/broken"), 1);
    assert_eq!(m.hits("q=River+2020"), 3);
}

#[tokio::test]
async fn clients_normalize_control_and_download_without_credentials() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let c = m.config(d.path());
    let sab = SabnzbdClient::new(c.sabnzbd.unwrap()).unwrap();
    assert!(matches!(
        sab.queue().await.unwrap()[2].status,
        TransferStatus::Failed {
            incomplete: true,
            ..
        }
    ));
    let mut cfg = c.debrid.unwrap();
    let cloud = TorBoxClient::new(cfg.clone()).unwrap();
    cfg.url = "http://cloud.example/api".parse().unwrap();
    assert!(TorBoxClient::new(cfg).is_err());
    assert!(
        cloud
            .check_cached(&[HASH.into()])
            .await
            .unwrap()
            .contains(HASH)
    );
    assert_eq!(
        cloud
            .add_magnet_or_torrent(Torrent::Bytes(b"torrent"), "film")
            .await
            .unwrap(),
        7
    );
    let url = cloud.request_download_link(7, 9).await.unwrap();
    let dest = d.path().join("cloud/file");
    assert_eq!(cloud.download_file_to(&url, &dest).await.unwrap(), 5);
    for bad in [
        "http://cloud.example/file".into(),
        format!("{}/empty", m.base),
    ] {
        assert!(
            cloud
                .download_file_to(&Link::new(bad), &dest)
                .await
                .is_err()
        );
        assert_eq!(fs::read(&dest).unwrap(), b"video");
    }
    assert_eq!(fs::read_dir(dest.parent().unwrap()).unwrap().count(), 1);
    cloud.delete_transfer(7).await.unwrap();
}

#[tokio::test]
async fn media_hash_and_atomic_subtitles() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let mut cfg = m.config(d.path()).subtitles;
    let path = d.path().join("episode.mkv");
    let mut data = vec![0; 3 * 65536];
    data[..8].copy_from_slice(&u64::MAX.to_le_bytes());
    data[65536] = 50;
    data[2 * 65536] = 3;
    fs::write(&path, data).unwrap();
    assert_eq!(
        compute_opensubtitles_hash(&path).unwrap(),
        "0000000000030002"
    );
    let meta = SubtitleMetadata {
        ids: target().ids,
        episode: Some((1, 2)),
        anidb_episode_id: Some(42),
        ..Default::default()
    };
    let files = ensure_subtitles(&path, &meta, &cfg).await.unwrap();
    assert_eq!(fs::read_to_string(&files[0]).unwrap(), SRT);
    assert_eq!(m.hits("parent_tmdb_id=10"), 1);
    assert_eq!(m.hits("episode_number=2"), 1);
    assert_eq!(m.hits("moviehash=0000000000030002"), 1);
    assert!(
        ensure_subtitles(&path, &meta, &cfg)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(m.hits("/sub/download"), 1);
    fs::remove_file(&files[0]).unwrap();
    cfg.opensubtitles_url = format!("{}/bad", m.base).parse().unwrap();
    assert!(ensure_subtitles(&path, &meta, &cfg).await.is_err());
    assert!(!files[0].exists());
    cfg.animetosho_enabled = true;
    cfg.animetosho_feed_url = Some(format!("{}/anime", m.base).parse().unwrap());
    cfg.animetosho_storage_url = Some(m.base.parse().unwrap());
    let files = ensure_subtitles(&path, &meta, &cfg).await.unwrap();
    assert_eq!(files[0], path.with_extension("en.ass"));
    assert_eq!(fs::read_to_string(&files[0]).unwrap(), ASS);
}

#[tokio::test]
async fn restart_encrypted_failure_cloud_fallback_and_ready_while_remainder_downloads() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let cfg = m.config(d.path());
    let path = d.path().join("state.sqlite");
    let open = || {
        AcquireEngine::new(
            Connection::open(&path).unwrap(),
            cfg.clone(),
            Catalogue,
            m.clone(),
        )
        .unwrap()
    };
    let mut engine = open();
    engine.request_tv(10, &[1], "viewer").await.unwrap();
    m.streaming.store(true, Ordering::SeqCst);
    let first = engine.tick().await.unwrap();
    assert!(first.errors.is_empty(), "{first:?}");
    assert_eq!(first.submitted, 2);
    assert_eq!(m.hits("priority=1"), 2);
    assert_eq!(m.hits("value=15M"), 1);
    drop(engine);
    let mut engine = open();
    let src = d.path().join("done/job/River.S01E02.mkv");
    fs::write(&src, "second").unwrap();
    m.completed.store(true, Ordering::SeqCst);
    m.streaming.store(false, Ordering::SeqCst);
    let second = engine.tick().await.unwrap();
    assert!(second.errors.is_empty(), "{second:?}");
    assert_eq!(
        (second.failed, second.imported, second.submitted),
        (1, 1, 1)
    );
    assert_eq!(m.hits("value=35M"), 1);
    assert_eq!(m.hits("name=delete&value=one&del_files=1"), 1);
    assert_eq!(m.hits("/torrents/createtorrent"), 1);
    let db = engine.connection();
    let status: String = db
        .query_row("SELECT status FROM acquire_titles", [], |r| r.get(0))
        .unwrap();
    assert_eq!(status, "ready");
    let reason: String = db
        .query_row("SELECT reason FROM acquire_blocklist", [], |r| r.get(0))
        .unwrap();
    assert_eq!(reason, "encrypted");
    let video = |e| {
        cfg.roots.tv_dir.join(format!(
            "River (2020) [tmdbid-10]/Season 01/River (2020) [tmdbid-10] - S01E{e:02}.mkv"
        ))
    };
    assert_eq!(
        src.metadata().unwrap().ino(),
        video(2).metadata().unwrap().ino()
    );
    assert_eq!(
        fs::read_to_string(video(2).with_extension("en.srt")).unwrap(),
        SRT
    );
    let third = engine.tick().await.unwrap();
    assert!(third.errors.is_empty(), "{third:?}");
    assert_eq!((third.imported, third.submitted), (1, 1));
    assert_eq!(fs::read(video(1)).unwrap(), b"video");
    assert!(video(1).with_extension("nfo").exists());
    assert_eq!(m.hits("refresh"), 2);
    assert_eq!(m.hits("mode=addurl"), 3);
    assert_eq!(
        engine
            .connection()
            .query_row("SELECT ready_episodes FROM acquire_seasons", [], |r| r
                .get::<_, u32>(0))
            .unwrap(),
        2
    );
    engine.cancel(MediaType::Tv, 10).unwrap();
    assert_eq!(engine.tick().await.unwrap().submitted, 0);
    engine.retry(MediaType::Tv, 10).unwrap();
    engine.remove_title(MediaType::Tv, 10).unwrap();
    assert!(engine.retry(MediaType::Tv, 10).is_err());
    assert!(video(1).exists());
}

#[tokio::test]
async fn movie_request_and_invalid_season_are_independent() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let cfg = m.config(d.path());
    let mut engine = AcquireEngine::new(
        Connection::open_in_memory().unwrap(),
        cfg,
        Catalogue,
        m.clone(),
    )
    .unwrap();
    assert!(engine.request_tv(10, &[99], "viewer").await.is_err());
    engine.request_movie(10, "viewer").await.unwrap();
    assert_eq!(engine.tick().await.unwrap().submitted, 1);
    assert_eq!(m.hits("cat=movies"), 1);
    assert_eq!(m.hits("?t=movie&"), 2);
    assert_eq!(
        engine
            .connection()
            .query_row("SELECT count(*) FROM acquire_titles", [], |r| r
                .get::<_, u32>(0))
            .unwrap(),
        1
    );
    engine.cancel(MediaType::Movie, 10).unwrap();
    assert_eq!(engine.tick().await.unwrap().submitted, 0);
    assert_eq!(m.hits("name=delete"), 1);
}

#[tokio::test]
async fn movie_xml_escaping_sample_and_ambiguity() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let cfg = m.config(d.path());
    let root = d.path().join("done");
    let job = root.join("job");
    let src = job.join("River.2020.mkv");
    fs::File::create(&src).unwrap().set_len(16 * MIB).unwrap();
    fs::write(job.join("clip.mp4"), "tiny").unwrap();
    fs::create_dir(job.join("sub")).unwrap();
    fs::File::create(job.join("sub/River.2020.[Sample].mkv"))
        .unwrap()
        .set_len(20 * MIB)
        .unwrap();
    let mut film = target();
    film.wanted = Wanted::Movie;
    film.aliases.push("River".into());
    film.title = "River & <Sea>: \"One\"".into();
    let mut meta = Sidecars::default();
    meta.title.overview = "</plot><other> & ".into();
    meta.title.air_date = "2020-01-01".into();
    let run = |t: &Target| import_completed(&cfg.roots, &root, &job, t, &meta);
    let wrong = job.join("Wrong.2020.mp4");
    fs::File::create(&wrong).unwrap().set_len(16 * MIB).unwrap();
    assert!(run(&film).is_err());
    assert!(!cfg.roots.movies_dir.exists());
    fs::remove_file(&wrong).unwrap();
    let mut bad = film.clone();
    bad.title = "../unrelated".into();
    assert!(run(&bad).is_err());
    let file = run(&film).unwrap();
    assert_eq!(file.files.len(), 1);
    assert_eq!(file.files[0].size_bytes, 16 * MIB);
    assert_eq!(
        src.metadata().unwrap().ino(),
        file.files[0].path.metadata().unwrap().ino()
    );
    let xml = fs::read_to_string(&file.sidecars[0]).unwrap();
    let doc = roxmltree::Document::parse(&xml).unwrap();
    assert_eq!(doc.root_element().tag_name().name(), "movie");
    assert_eq!(
        doc.descendants()
            .find(|n| n.has_tag_name("plot"))
            .unwrap()
            .text(),
        Some(meta.title.overview.as_str())
    );
    assert_eq!(
        doc.descendants()
            .filter(|n| n.has_tag_name("uniqueid"))
            .count(),
        2
    );
    assert!(xml.contains("&amp;") && xml.contains("2020-01-01"));
    assert!(run(&film).is_ok());
}
#[tokio::test]
async fn wrong_show_duplicate_episodes_and_symlinks_fall_closed() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let cfg = m.config(d.path());
    let root = d.path().join("done");
    let job = root.join("job");
    let run = || import_completed(&cfg.roots, &root, &job, &target(), &Sidecars::default());
    let other = job.join("Other.S01E01.mkv");
    fs::write(&other, "video").unwrap();
    assert!(run().is_err());
    fs::rename(&other, job.join("River.S01E01.mkv")).unwrap();
    let dup = job.join("River.S01E01.mp4");
    fs::write(&dup, "other").unwrap();
    assert!(run().is_err());
    fs::remove_file(&dup).unwrap();
    symlink(d.path(), job.join("loop")).unwrap();
    assert!(run().is_err());
    fs::remove_file(job.join("loop")).unwrap();
    symlink(d.path(), &cfg.roots.tv_dir).unwrap();
    assert!(run().is_err());
    assert!(!d.path().join("River (2020) [tmdbid-10]").exists());
}

/// This test exercises a real EXDEV on Linux when the temporary directory and
/// shared memory are different mounts.
#[test]
fn cross_device_import_preserves_source_and_never_replaces_an_existing_video() {
    let Ok(remote) = tempfile::tempdir_in("/dev/shm") else {
        return;
    };
    let local = tempdir().unwrap();
    if local.path().metadata().unwrap().dev() == remote.path().metadata().unwrap().dev() {
        return;
    }
    let roots = MediaRoots {
        movies_dir: local.path().join("movies"),
        tv_dir: local.path().join("tv"),
        staging_dir: local.path().join("stage"),
    };
    let src = remote.path().join("River.S01E01.mkv");
    fs::write(&src, "original").unwrap();
    let run = || import_completed(&roots, remote.path(), &src, &target(), &Sidecars::default());
    let dest = run().unwrap().files.remove(0).path;
    assert_eq!(fs::read(&dest).unwrap(), fs::read(&src).unwrap());
    fs::write(&src, "replaced").unwrap();
    assert!(run().is_err());
    assert_eq!(fs::read(dest).unwrap(), b"original");
}

#[tokio::test]
async fn concurrent_queries_share_the_same_cooldown() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let mut feed = m.config(d.path()).feeds.remove(0);
    feed.url = format!("{}/rest", m.base).parse().unwrap();
    let feeds = FeedSet::new(&[feed], Arc::new(|| 100)).unwrap();
    let (first, second) = tokio::join!(feeds.search_raw(None, "a"), feeds.search_raw(None, "b"));
    assert_eq!(first.failures.len() + second.failures.len(), 1);
    assert_eq!(m.hits("/rest"), 1);
}

#[derive(Clone)]
struct Shelves {
    snapshot: Arc<Mutex<Inventory>>,
    change: Arc<AtomicBool>,
}
impl Library for Shelves {
    fn streaming(&self) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async { Ok(false) })
    }
    fn refresh(&self, _: MediaType, _: i64) -> BoxFuture<'_, Result<()>> {
        Box::pin(async { Ok(()) })
    }
    fn inventory(&self) -> BoxFuture<'_, Result<Option<Inventory>>> {
        Box::pin(async {
            let mut inv = self.snapshot.lock().unwrap();
            let current = inv.clone();
            if self.change.swap(false, Ordering::SeqCst) {
                inv.items[0].playing = true
            }
            Ok(Some(current))
        })
    }
}
#[tokio::test]
async fn waterline_rechecks_active_playback_and_writes_tombstones_only_after_deletion() {
    use strimi_acquire::retention::*;
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let mut cfg = m.config(d.path());
    cfg.sabnzbd = None;
    cfg.retention.high_pct = 0.000001;
    cfg.retention.low_pct = 0.0;
    let root = cfg.roots.tv_dir.clone();
    fs::create_dir(&root).unwrap();
    let path = root.join("video.mkv");
    fs::write(&path, "video").unwrap();
    let i = RetentionItem {
        tmdb_id: 10,
        season_number: 2,
        media_type: MediaType::Tv,
        media_root: root,
        files: vec![MediaFile::inspect(&path).unwrap()],
        size_bytes: 5,
        added_at: 1,
        last_played_at: 0,
        started: false,
        finished: false,
        first_season: None,
        series_started: false,
        active_seasons: vec![],
        favorite: false,
        keep_pinned: false,
        playing: false,
        active_intent: false,
    };
    let shelves = Shelves {
        snapshot: Arc::new(Mutex::new(Inventory {
            viewers: ["a".into()].into(),
            items: vec![i],
            ..Default::default()
        })),
        change: Default::default(),
    };
    let mut engine = AcquireEngine::new(
        Connection::open_in_memory().unwrap(),
        cfg.clone(),
        Catalogue,
        shelves.clone(),
    )
    .unwrap();
    assert_eq!(engine.tick().await.unwrap().freed_bytes, 0);
    assert_eq!(
        engine
            .connection()
            .query_row(
                "SELECT planned_bytes FROM acquire_retention_log WHERE dry_run=1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        5
    );
    cfg.retention.execute = true;
    let mut engine =
        AcquireEngine::new(engine.into_connection(), cfg, Catalogue, shelves.clone()).unwrap();
    engine
        .connection()
        .execute("INSERT INTO acquire_keep VALUES ('tv',10,'viewer',1)", [])
        .unwrap();
    assert_eq!(engine.tick().await.unwrap().freed_bytes, 0);
    engine
        .connection()
        .execute("DELETE FROM acquire_keep", [])
        .unwrap();
    shelves.change.store(true, Ordering::SeqCst);
    assert_eq!(engine.tick().await.unwrap().freed_bytes, 0);
    assert!(path.exists());
    shelves.snapshot.lock().unwrap().items[0].playing = false;
    assert_eq!(engine.tick().await.unwrap().freed_bytes, 5);
    assert!(!path.exists());
    assert_eq!(
        engine
            .connection()
            .query_row(
                "SELECT value FROM acquire_meta WHERE key='evicted:10:2'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "1"
    );
}
#[tokio::test]
async fn prefetch_creates_exactly_one_durable_request() {
    use strimi_acquire::retention::*;
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let mut cfg = m.config(d.path());
    cfg.retention.prefetch_max_used_pct = 1.0;
    cfg.feeds.clear();
    let current = Season {
        total: 3,
        occupied: true,
        episodes: (1..=3).map(|e| (e, (1, true))).collect(),
    };
    let next = Season {
        total: 1,
        occupied: false,
        episodes: BTreeMap::from([(1, (1, false))]),
    };
    let show = Show {
        tmdb_id: 10,
        seasons: BTreeMap::from([(1, current), (2, next)]),
    };
    let inv = Inventory {
        viewers: ["viewer".into()].into(),
        shows: vec![show],
        progress: BTreeMap::from([((10, 1), vec![[1, 2].into()])]),
        ..Default::default()
    };
    let shelves = Shelves {
        snapshot: Arc::new(Mutex::new(inv)),
        change: Default::default(),
    };
    let mut engine = AcquireEngine::new(
        Connection::open_in_memory().unwrap(),
        cfg,
        Catalogue,
        shelves,
    )
    .unwrap();
    assert_eq!(engine.tick().await.unwrap().prefetched, [(10, 2)]);
    assert!(engine.tick().await.unwrap().prefetched.is_empty());
    assert_eq!(
        engine
            .connection()
            .query_row(
                "SELECT season_number FROM acquire_seasons WHERE automatic=1",
                [],
                |r| r.get::<_, u32>(0)
            )
            .unwrap(),
        2
    );
    engine.request_tv(10, &[2], "viewer").await.unwrap();
    assert_eq!(
        engine
            .connection()
            .query_row("SELECT automatic FROM acquire_seasons", [], |r| r
                .get::<_, u32>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn restart_reconciles_an_interrupted_deletion_without_unlinking_a_replacement() {
    let d = tempdir().unwrap();
    let mock = Mock::new(d.path()).await;
    let cfg = mock.config(d.path());
    let path = cfg.roots.tv_dir.join("video.mkv");
    fs::create_dir(&cfg.roots.tv_dir).unwrap();
    let mut engine =
        AcquireEngine::new(Connection::open_in_memory().unwrap(), cfg, Catalogue, mock).unwrap();
    for sn in [1, 2] {
        if sn == 2 {
            fs::write(&path, "replacement").unwrap()
        }
        let value = json!(["tv", 10, sn, path]).to_string();
        engine
            .connection()
            .execute(
                "INSERT INTO acquire_meta VALUES('retention_pending',?,1)",
                [value],
            )
            .unwrap();
        engine.tick().await.unwrap();
    }
    let db = engine.connection();
    assert_eq!(
        db.query_row(
            "SELECT key FROM acquire_meta WHERE key LIKE 'evicted:%'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "evicted:10:1"
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM acquire_meta WHERE key IN ('evicted:10:2','retention_pending')",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(fs::read(&path).unwrap(), b"replacement");
}

#[tokio::test]
async fn an_episode_pack_skips_already_ready_episodes_and_writes_episode_metadata() {
    let d = tempdir().unwrap();
    let mock = Mock::new(d.path()).await;
    let cfg = mock.config(d.path());
    let root = d.path().join("done");
    let job = root.join("job");
    for ep in 1..=3 {
        fs::write(job.join(format!("River.S01E{ep:02}.mkv")), "episode").unwrap()
    }
    let mut wanted = target();
    wanted.wanted = Wanted::Season {
        season: 1,
        episodes: vec![3],
    };
    let mut meta = Sidecars::default();
    meta.episodes.insert(
        (1, 3),
        Details {
            title: "Rain & Snow".into(),
            overview: "<rain>".into(),
            air_date: "2020-01-03".into(),
            ids: ProviderIds::tmdb(123),
        },
    );
    let result = import_completed(&cfg.roots, &root, &job, &wanted, &meta).unwrap();
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].episodes, [(1, 3)]);
    let xml = fs::read_to_string(result.files[0].path.with_extension("nfo")).unwrap();
    let doc = roxmltree::Document::parse(&xml).unwrap();
    for (tag, expected) in [
        ("title", "Rain & Snow"),
        ("episode", "3"),
        ("aired", "2020-01-03"),
        ("uniqueid", "123"),
        ("plot", "<rain>"),
    ] {
        assert_eq!(
            doc.descendants()
                .find(|node| node.has_tag_name(tag))
                .unwrap()
                .text(),
            Some(expected)
        );
    }
    assert!(result.sidecars.iter().any(|p| p.ends_with("tvshow.nfo")));
}
