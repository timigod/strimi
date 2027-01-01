//! Real scheduler, SQLite journals and filesystem with a fake clock and a
//! loopback downloader. The short container fixtures need no external tools.
use axum::{Router, http::Uri};
use rusqlite::{Connection, params};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering::SeqCst},
    },
};
use strimi_acquire::{
    AcquireConfig, AcquireEngine, Error, Result,
    config::{MediaRoots, RetentionConfig},
    engine::{CatalogueTitle, Library, Metadata},
    importer::{ImportedFile, Sidecars, import_completed},
    retention::{DiskUsage, RetentionItem, plan_retention},
    scoring::{EpisodeMap, Target, Wanted},
    types::{BoxFuture, DAY, GIB, MediaType, ProviderIds},
};
use tempfile::{TempDir, tempdir};

const VIDEO: &[u8] = include_bytes!("data/video.mkv");
const MP4: &[u8] = include_bytes!("data/video.mp4");
const NOW: i64 = 100 * DAY;

fn target(wanted: Wanted) -> Target {
    Target {
        ids: ProviderIds::tmdb(10),
        title: "River".into(),
        aliases: vec![],
        year: Some(2020),
        country: None,
        original_language: Some("en".into()),
        is_anime: false,
        profile: Default::default(),
        wanted,
        episode_map: EpisodeMap::new([(1, 1), (1, 2), (1, 3), (2, 1)]),
    }
}

struct Catalog;
impl Metadata for Catalog {
    fn lookup(&self, _: MediaType, _: i64) -> BoxFuture<'_, Result<CatalogueTitle>> {
        Box::pin(async {
            Ok(CatalogueTitle {
                target: target(Wanted::Movie),
                details: Sidecars::default(),
                air_times: [((1, 1), 1), ((1, 2), 2), ((1, 3), 3), ((2, 1), 4)].into(),
                anime_ids: Default::default(),
            })
        })
    }
}

#[derive(Default)]
struct State {
    indexed: AtomicBool,
    complete: AtomicBool,
    history_size: AtomicUsize,
    split_total: AtomicBool,
    shrink_total: AtomicBool,
    available_gib: AtomicUsize,
    id_size_gib: AtomicUsize,
    caps: AtomicUsize,
    id_queries: AtomicUsize,
    text_queries: AtomicUsize,
    id_result: AtomicUsize,
    cancelled: AtomicUsize,
    history_pages: AtomicUsize,
    percent: AtomicUsize,
    scans: AtomicUsize,
    deletes: AtomicUsize,
    unavailable: AtomicBool,
    refuse_cleanup: AtomicBool,
    first_downloads: AtomicUsize,
    retry_file: AtomicBool,
    queued: std::sync::Mutex<std::collections::BTreeSet<String>>,
}
struct Shelf(Arc<State>);
impl Library for Shelf {
    fn disk_usage(&self, path: &Path) -> Result<DiskUsage> {
        match self.0.available_gib.load(SeqCst) {
            0 => strimi_acquire::retention::disk_usage(path),
            n => DiskUsage::new(100 * GIB, n as u64 * GIB),
        }
    }
    fn streaming(&self) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async move {
            if self.0.unavailable.load(SeqCst) {
                return Err(Error::Internal("offline".into()));
            }
            Ok(false)
        })
    }
    fn refresh(&self, _: MediaType, _: i64) -> BoxFuture<'_, Result<()>> {
        self.0.scans.fetch_add(1, SeqCst);
        Box::pin(async { Ok(()) })
    }
    fn indexed<'a>(
        &'a self,
        _: MediaType,
        _: i64,
        _: u32,
        files: &'a [ImportedFile],
    ) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move {
            Ok(self.0.indexed.load(SeqCst) && files.iter().all(|f| f.path.is_file()))
        })
    }
}

struct Rig {
    dir: TempDir,
    state: Arc<State>,
    now: Arc<AtomicI64>,
    cfg: AcquireConfig,
}
type Engine = AcquireEngine<Catalog, Shelf>;

impl Rig {
    async fn new() -> Self {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let job = root.join("done/job");
        fs::create_dir_all(&job).unwrap();
        let state = Arc::new(State::default());
        let service = state.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let url = base.clone();
        let app = Router::new().route("/file", axum::routing::get(|| async { VIDEO })).fallback(move |uri: Uri| {
            let state = service.clone();
            let job = job.clone();
            let url = url.clone();
            async move {
                let q = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
                    .into_owned().collect::<std::collections::BTreeMap<_,_>>();
                if uri.path() == "/torrents/mylist" {
                    return json!({"success":true,"data":[{"id":7,"download_finished":true,"files":[
                        {"id":1,"name":"River.S01E01.mkv","size":VIDEO.len()},
                        {"id":2,"name":"River.S01E02.mkv","size":VIDEO.len()}
                    ]}]}).to_string();
                }
                if uri.path() == "/torrents/requestdl" {
                    if q["file_id"] == "1" {
                        state.first_downloads.fetch_add(1,SeqCst);
                    } else if state.retry_file.load(SeqCst) {
                        return json!({"success":false,"error":"busy"}).to_string();
                    }
                    return json!({"success":true,"data":format!("{url}/file")}).to_string();
                }
                if uri.path() == "/torrents/controltorrent" {
                    return json!({"success":true,"data":null}).to_string();
                }
                if uri.path() == "/feed" {
                    let mode = state.id_result.load(SeqCst);
                    if mode != 0 {
                        if q["t"] == "caps" {
                            state.caps.fetch_add(1,SeqCst);
                            return r#"<caps><searching><movie-search available="yes" supportedParams="q,tmdbid"/><tv-search available="yes" supportedParams="q,tmdbid,season,ep"/></searching></caps>"#.into();
                        }
                        if let Some(ep) = q.get("ep") {
                            let spec = if q.contains_key("tmdbid") {
                                state.id_queries.fetch_add(1,SeqCst);
                                if ep == "1" { "E01" } else { "E01E02" }
                            } else {
                                assert_eq!((q["q"].as_str(),ep.as_str()),("River","2"));
                                state.text_queries.fetch_add(1,SeqCst);
                                "E02"
                            };
                            return format!("<rss><channel><item><title>River.S01{spec}.1080p.WEB-DL.x264</title><guid>{spec}</guid><enclosure url='{url}/{spec}' length='1073741824'/></item></channel></rss>");
                        }
                        let (guid,quality) = if q.contains_key("tmdbid") {
                            state.id_queries.fetch_add(1,SeqCst);
                            ("original", if mode == 1 {"CAM"} else {"1080p.WEB-DL.x264"})
                        } else {
                            assert_eq!(q["q"],"River 2020");
                            state.text_queries.fetch_add(1,SeqCst);
                            ("replacement","1080p.WEB-DL.x264")
                        };
                        let size = if guid == "original" { state.id_size_gib.load(SeqCst).max(1) as u64 * GIB } else { GIB };
                        return format!("<rss><channel><item><title>River.2020.{quality}</title><guid>{guid}</guid><enclosure url='{url}/{guid}' length='{size}'/></item></channel></rss>");
                    }
                    let ep = q.get("ep");
                    let title = ep.map_or_else(|| "River.2020".to_owned(), |e| format!("River.S01E{e:0>2}"));
                    return format!("<rss><channel><item><title>{title}.1080p.WEB-DL.x264</title><guid>{title}</guid><enclosure url='{url}/nzb' length='1073741824'/></item></channel></rss>");
                }
                if q.get("name").is_some_and(|s| s == "delete") {
                    if q["mode"] == "queue" && q["del_files"] == "1" {
                        state.cancelled.fetch_add(1,SeqCst);
                    }
                    state.queued.lock().unwrap().remove(&q["value"]);
                    if q["mode"] == "history" && q["value"] == "pack" && q["del_files"] == "1" {
                        if state.refuse_cleanup.load(SeqCst) {
                            return json!({"status":false,"error":"busy"}).to_string();
                        }
                        fs::remove_dir_all(&job).unwrap();
                        state.deletes.fetch_add(1, SeqCst);
                    }
                    return json!({"status":true}).to_string();
                }
                let done = state.complete.load(SeqCst);
                let total = state.history_size.load(SeqCst);
                if done && total > 0 {
                    if q["mode"] == "queue" {
                        return json!({"queue":{"slots":[],"noofslots":0}}).to_string();
                    }
                    if q["mode"] == "history" {
                        state.history_pages.fetch_add(1, SeqCst);
                        let start = q.get("start").map_or(0, |v| v.parse::<usize>().unwrap());
                        let limit = match q["limit"].parse::<usize>().unwrap() {
                            0 => 10,
                            n => n,
                        };
                        let split = state.split_total.load(SeqCst);
                        let limit = if split { 10 } else { limit };
                        let slots: Vec<_> = (start..total).take(limit).map(|index| {
                            if index + 1 == total {
                                json!({"nzo_id":"pack","status":"Completed","storage":job})
                            } else {
                                json!({"nzo_id":index.to_string(),"status":"Failed"})
                            }
                        }).collect();
                        if split {
                            let count = if start > 0 && state.shrink_total.load(SeqCst) { total - 1 } else { total };
                            return json!({"history":{"slots":slots,"noofslots":slots.len(),"total":count}}).to_string();
                        }
                        return json!({"history":{"slots":slots,"noofslots":total}}).to_string();
                    }
                }
                match q["mode"].as_str() {
                    "queue" => {
                        let mut slots = vec![json!({"nzo_id":"pack","status":"Downloading","percentage":state.percent.load(SeqCst)})];
                        slots.extend(state.queued.lock().unwrap().iter().map(|id| json!({"nzo_id":id,"status":"Downloading"})));
                        json!({"queue":{"noofslots":slots.len(),"slots":slots}})
                    },
                    "history" if done => json!({"history":{"noofslots":1,"slots":[{"nzo_id":"pack","status":"Completed","storage":job}]}}),
                    "history" => json!({"history":{"noofslots":0,"slots":[]}}),
                    "addurl" => {
                        let id = format!("job-{}", q["nzbname"].split_whitespace().next().unwrap());
                        state.queued.lock().unwrap().insert(id.clone());
                        json!({"status":true,"nzo_ids":[id]})
                    },
                    _ => json!({"status":true}),
                }.to_string()
            }
        });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let cfg = AcquireConfig::from_json(&json!({
            "roots":{"movies_dir":root.join("movies"),"tv_dir":root.join("tv"),"staging_dir":root.join("stage")},
            "feeds":[{"id":"a","name":"A","protocol":"newznab","url":format!("{base}/feed")}],
            "sabnzbd":{"url":base,"api_key":"test","complete_dir":root.join("done"),"min_free_gib":0},
            "debrid":{"provider":"torbox","url":base,"api_key":"test","download_dir":root.join("cloud")}
        }).to_string()).unwrap();
        Self {
            dir,
            state,
            now: Arc::new(AtomicI64::new(NOW)),
            cfg,
        }
    }
    fn open(&self) -> Engine {
        let clock = self.now.clone();
        AcquireEngine::with_clock(
            Connection::open(self.dir.path().join("db")).unwrap(),
            self.cfg.clone(),
            Catalog,
            Shelf(self.state.clone()),
            Arc::new(move || clock.load(SeqCst)),
        )
        .unwrap()
        .with_worker_wait(std::time::Duration::from_secs(10))
    }
    fn job(&self) -> PathBuf {
        self.dir.path().join("done/job")
    }
    // Observe the first outcome, advancing only to the next eligible poll.
    async fn import_outcome(&self, engine: &mut Engine) -> strimi_acquire::engine::TickReport {
        for _ in 0..10 {
            let report = engine.tick().await.unwrap();
            if report.imported != 0 || report.failed != 0 || !report.errors.is_empty() {
                return report;
            }
            let due = scalar::<i64>(engine, "SELECT retry_at FROM acquire_transfers WHERE id=1");
            self.now.fetch_max(due, SeqCst);
        }
        panic!("the import did not finish");
    }
    async fn pack(&self) -> Engine {
        let mut engine = self.open();
        engine.request_tv(10, &[1], "viewer").await.unwrap();
        engine.connection().execute("INSERT INTO acquire_transfers(media_type,tmdb_id,season_number,release_guid,release_title,feed_id,backend,remote_id,status,created_at,updated_at,episodes,budget)
            VALUES('tv',10,1,'pack-guid','River.S01.1080p.WEB-DL','a','sabnzbd','pack','queued',?1,?1,'[1,2,3]',1048576)",[NOW]).unwrap();
        drop(engine);
        self.open()
    }
}
fn scalar<T: rusqlite::types::FromSql>(engine: &Engine, sql: &str) -> T {
    engine
        .connection()
        .query_row(sql, [], |r| r.get(0))
        .unwrap()
}
fn status(engine: &Engine) -> String {
    scalar(
        engine,
        "SELECT status FROM acquire_transfers WHERE remote_id='pack'",
    )
}

#[tokio::test]
async fn completed_pack_imports_from_the_last_history_page_without_a_queue_entry() {
    let r = Rig::new().await;
    let mut engine = r.pack().await;
    for file in ["River.S01E01.mkv", "River.S01E02.mkv"] {
        fs::write(r.job().join(file), VIDEO).unwrap();
    }
    r.state.complete.store(true, SeqCst);
    r.state.indexed.store(true, SeqCst);
    r.state.history_size.store(525, SeqCst);
    let report = engine.tick().await.unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(r.state.history_pages.load(SeqCst), 2);
    assert_eq!(report.imported, 1);
    assert_eq!(status(&engine), "completed");
    assert_eq!(
        scalar::<i64>(
            &engine,
            "SELECT count(*) FROM acquire_files WHERE tmdb_id=10 AND season_number=1 AND episode_number IN (1,2)"
        ),
        2
    );
}

#[tokio::test]
async fn retry_polls_a_stalled_transfer_without_waiting_for_backoff() {
    let r = Rig::new().await;
    let mut engine = r.pack().await;
    r.now.store(NOW + 901, SeqCst);
    engine.tick().await.unwrap();
    assert_eq!(status(&engine), "stalled");
    r.state.percent.store(50, SeqCst);
    engine.tick().await.unwrap();
    assert_eq!(status(&engine), "stalled");
    engine.retry(MediaType::Tv, 10).unwrap();
    assert_eq!(
        scalar::<i64>(
            &engine,
            "SELECT retry_at + retry_delay FROM acquire_transfers WHERE remote_id='pack'"
        ),
        0
    );
    engine.tick().await.unwrap();
    assert_eq!(status(&engine), "downloading");
}

#[tokio::test]
async fn retry_rechecks_a_mismatched_import_only_for_the_requested_title() {
    let r = Rig::new().await;
    let mut engine = r.pack().await;
    fs::write(r.job().join("River.S01E01.mkv"), VIDEO).unwrap();
    r.state.complete.store(true, SeqCst);
    engine.tick().await.unwrap();
    r.now.store(NOW + 901, SeqCst);
    engine.tick().await.unwrap();
    assert_eq!(status(&engine), "mismatch");
    r.state.indexed.store(true, SeqCst);
    engine.request_movie(10, "viewer").await.unwrap();
    engine.retry(MediaType::Movie, 10).unwrap();
    assert_eq!(engine.tick().await.unwrap().imported, 0);
    engine.retry(MediaType::Tv, 10).unwrap();
    assert_eq!(engine.tick().await.unwrap().imported, 1);
    assert_eq!(status(&engine), "completed");
}

#[tokio::test]
async fn v03_one_broken_pack_does_not_starve_healthy_movie() {
    let r = Rig::new().await;
    let mut engine = r.pack().await;
    r.state.percent.store(46, SeqCst);
    engine.tick().await.unwrap();
    engine.request_movie(10, "friend").await.unwrap();
    for elapsed in [300, 600, 840, 899] {
        r.now.store(NOW + elapsed, SeqCst);
        assert_eq!(engine.tick().await.unwrap().submitted, 0);
        assert_eq!(status(&engine), "downloading");
    }
    assert_eq!(
        scalar::<i64>(&engine, "SELECT last_progress_at FROM acquire_transfers"),
        NOW
    );
    drop(engine);
    let mut engine = r.open();
    r.now.store(NOW + 901, SeqCst);
    assert_eq!(engine.tick().await.unwrap().submitted, 1);
    assert_eq!(status(&engine), "stalled");
    assert_eq!(
        scalar::<i64>(
            &engine,
            "SELECT count(*) FROM acquire_reservations WHERE job=1 AND bytes>0"
        ),
        1
    );
    r.state.percent.store(50, SeqCst);
    engine.tick().await.unwrap();
    assert_eq!(status(&engine), "stalled");
    r.now.fetch_add(31, SeqCst);
    engine.tick().await.unwrap();
    assert_eq!(status(&engine), "downloading");
    assert_eq!(
        scalar::<f64>(
            &engine,
            "SELECT last_fraction FROM acquire_transfers WHERE id=1"
        ),
        0.5
    );
}

#[tokio::test]
async fn v04_verifying_index_mismatch_parks_and_keeps_queue_moving() {
    let r = Rig::new().await;
    let mut engine = r.pack().await;
    let src = r.job().join("River.S01E01.mkv");
    fs::write(&src, VIDEO).unwrap();
    r.state.complete.store(true, SeqCst);
    engine.tick().await.unwrap();
    assert_eq!(status(&engine), "verifying");
    for elapsed in [1, 10, 30, 31, 45, 90] {
        r.now.store(NOW + elapsed, SeqCst);
        engine.tick().await.unwrap();
    }
    assert_eq!(r.state.scans.load(SeqCst), 3);
    engine.request_movie(10, "friend").await.unwrap();
    r.now.store(NOW + 901, SeqCst);
    assert_eq!(engine.tick().await.unwrap().submitted, 1);
    assert_eq!(status(&engine), "mismatch");
    assert!(src.exists());
    assert_eq!(
        scalar::<i64>(
            &engine,
            "SELECT count(*) FROM acquire_imports JOIN acquire_reservations USING(job)"
        ),
        1
    );
    drop(engine);
    let mut engine = r.open();
    r.state.indexed.store(true, SeqCst);
    assert_eq!(engine.tick().await.unwrap().imported, 0);
    r.now.fetch_add(301, SeqCst);
    assert_eq!(engine.tick().await.unwrap().imported, 1);
    assert!(!src.exists());
    assert_eq!(status(&engine), "completed");
    assert_eq!(r.state.deletes.load(SeqCst), 0);
}

fn roots(root: &Path) -> MediaRoots {
    MediaRoots {
        movies_dir: root.join("movies"),
        tv_dir: root.join("tv"),
        staging_dir: root.join("stage"),
    }
}
fn movie(bytes: &[u8], ext: &str, target: Target) -> Result<()> {
    let d = tempdir().unwrap();
    let path = d.path().join(format!("River.2020.{ext}"));
    fs::write(&path, bytes).unwrap();
    import_completed(
        &roots(d.path()),
        d.path(),
        &path,
        &target,
        &Sidecars::default(),
    )
    .map(|_| ())
}
fn replace_tag(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut data = bytes.to_vec();
    let pos = data.windows(from.len()).position(|s| s == from).unwrap();
    data[pos..pos + from.len()].copy_from_slice(to);
    data
}

#[test]
fn every_container_obeys_the_same_audio_gate() {
    let ts = include_bytes!("data/ger.ts");
    let m2ts: Vec<_> = ts
        .as_chunks::<188>()
        .0
        .iter()
        .flat_map(|p| [0; 4].into_iter().chain(p.iter().copied()))
        .collect();
    let mov = include_bytes!("data/3840x1600-ger-engsub.mov");
    let mut avi = include_bytes!("data/video.avi").to_vec();
    let at = avi.windows(4).position(|part| part == b"auds").unwrap();
    avi[at + 14..at + 16].copy_from_slice(&0x0407u16.to_le_bytes());
    let mut webm = include_bytes!("data/video.webm").to_vec();
    let at = webm
        .windows(7)
        .rposition(|part| part == b"\x22\xb5\x9c\x83und")
        .unwrap();
    webm[at + 4..at + 7].copy_from_slice(b"ger");
    let mkv = include_bytes!("data/3840x1600-ger-engsub.mkv");
    for (data, ext) in [
        (mov.as_slice(), "mov"),
        (mov, "mp4"),
        (mov, "m4v"),
        (ts, "ts"),
        (&m2ts, "m2ts"),
        (&avi, "avi"),
        (&webm, "webm"),
        (mkv, "mkv"),
    ] {
        let mut film = target(Wanted::Movie);
        assert!(
            matches!(movie(data, ext, film.clone()), Err(Error::NotImportable(s)) if s == "missing target language"),
            "{ext}"
        );
        film.original_language = Some("de".into());
        movie(data, ext, film).unwrap_or_else(|e| panic!("{ext}: {e}"));
    }
}

#[test]
fn v05_silent_video_only_and_truncated_media_rejected() {
    let silent = include_bytes!("data/silent.mkv");
    let film = target(Wanted::Movie);
    assert!(
        matches!(movie(silent,"mkv",film.clone()),Err(Error::NotImportable(s)) if s=="missing audio")
    );
    movie(silent, "mkv", film.clone().with_silent(true)).unwrap();
    for (data, ext) in [(VIDEO, "mkv"), (MP4, "mp4")] {
        movie(data, ext, film.clone()).unwrap();
        assert!(movie(&data[..data.len() / 2], ext, film.clone()).is_err());
        assert!(
            matches!(movie(data,ext,film.clone().with_runtime_seconds(3120)),Err(Error::NotImportable(s)) if s=="unexpected runtime")
        );
    }
    let unknown_size = replace_tag(
        VIDEO,
        &VIDEO[40..52],
        b"\x18\x53\x80\x67\x01\xff\xff\xff\xff\xff\xff\xff",
    );
    assert!(movie(&unknown_size[..1500], "mkv", film.clone()).is_err());
    let no_duration = replace_tag(VIDEO, b"\x44\x89\x88", b"\x44\x88\x88");
    movie(&no_duration, "mkv", film.clone()).unwrap();
    assert!(movie(&no_duration, "mkv", film.with_runtime_seconds(600)).is_err());
}

#[test]
fn v06_unlabelled_foreign_only_audio_rejected_while_dual_audio_and_english_pass() {
    let film = target(Wanted::Movie);
    let pol = replace_tag(VIDEO, b"eng", b"pol");
    let rus = replace_tag(VIDEO, b"eng", b"rus");
    let ietf = replace_tag(&pol, b"\x22\xb5\x9c\x83pol", b"\x22\xb5\x9d\x83pol");
    let packed = |s: &[u8; 3]| {
        s.iter()
            .fold(0u16, |n, c| (n << 5) + u16::from(c - 96))
            .to_be_bytes()
    };
    let mp4 = replace_tag(MP4, &packed(b"eng"), &packed(b"pol"));
    for (data, ext) in [(&pol, "mkv"), (&rus, "mkv"), (&ietf, "mkv"), (&mp4, "mp4")] {
        assert!(
            matches!(movie(data,ext,film.clone()),Err(Error::NotImportable(s)) if s=="missing target language")
        );
    }
    let und = replace_tag(VIDEO, b"eng", b"und");
    for data in [VIDEO, &und, include_bytes!("data/dual.mkv")] {
        movie(data, "mkv", film.clone()).unwrap();
    }
    let subtitled = include_bytes!("data/subtitled.mkv");
    let mixed = replace_tag(include_bytes!("data/dual.mkv"), b"eng", b"und");
    for original in [None, Some("und"), Some("en"), Some("ja")] {
        let mut target = film.clone();
        target.original_language = original.map(String::from);
        for data in [subtitled.as_slice(), &mixed] {
            assert!(
                matches!(movie(data, "mkv", target.clone()), Err(Error::NotImportable(s)) if s == "missing target language")
            );
        }
        movie(&und, "mkv", target.clone()).unwrap();
        if original == Some("ja") {
            assert!(matches!(movie(VIDEO, "mkv", target),
                Err(Error::NotImportable(reason)) if reason == "missing target language"));
        } else {
            movie(VIDEO, "mkv", target).unwrap();
        }
    }
    for (original, tag) in [
        ("ja", b"jpn"),
        ("fr", b"fre"),
        ("es", b"spa"),
        ("de", b"ger"),
    ] {
        let mut target = film.clone();
        target.original_language = Some(original.into());
        movie(&replace_tag(subtitled, b"rus", tag), "mkv", target).unwrap();
    }
    let mut foreign = film;
    foreign.original_language = Some("pl".into());
    movie(&pol, "mkv", foreign).unwrap();
}

#[tokio::test]
async fn v07_changed_series_synopsis_never_blocks_subsequent_episodes() {
    let r = Rig::new().await;
    let mut engine = r.pack().await;
    let root = r.dir.path().join("done");
    let first = root.join("River.S01E01.mkv");
    fs::write(&first, VIDEO).unwrap();
    let mut meta = Sidecars::default();
    meta.title.overview = "Original".into();
    let series = import_completed(
        &r.cfg.roots,
        &root,
        &first,
        &target(Wanted::Episode((1, 1))),
        &meta,
    )
    .unwrap();
    let nfo = series.sidecars.last().unwrap();
    let original = fs::read(nfo).unwrap();
    meta.title.overview = "New synopsis".into();
    let second = root.join("River.S01E02.mkv");
    fs::write(&second, VIDEO).unwrap();
    import_completed(
        &r.cfg.roots,
        &root,
        &second,
        &target(Wanted::Episode((1, 2))),
        &meta,
    )
    .unwrap();
    assert_eq!(fs::read(nfo).unwrap(), original);
    let local = "<tvshow><tmdbid>10</tmdbid><plot>Local text</plot></tvshow>";
    fs::write(nfo, local).unwrap();
    fs::write(r.job().join("River.S01E03.mkv"), VIDEO).unwrap();
    fs::write(nfo, local.replace(">10<", ">11<")).unwrap();
    r.state.complete.store(true, SeqCst);
    r.state.indexed.store(true, SeqCst);
    let report = engine.tick().await.unwrap();
    assert!(
        matches!(
            report.errors.as_slice(),
            [Error::Refused {
                service: "library",
                ..
            }]
        ),
        "{report:?}"
    );
    assert_eq!(
        scalar::<i64>(&engine, "SELECT count(*) FROM acquire_blocklist"),
        0
    );
    assert_eq!(r.state.deletes.load(SeqCst), 0);
    fs::write(nfo, local).unwrap();
    assert_eq!(engine.tick().await.unwrap().imported, 1);
    assert_eq!(fs::read_to_string(nfo).unwrap(), local);

    let src = root.join("River.2020.mkv");
    fs::write(&src, VIDEO).unwrap();
    let run = |meta| import_completed(&r.cfg.roots, &root, &src, &target(Wanted::Movie), meta);
    let result = run(&meta).unwrap();
    let file = &result.sidecars[0];
    let before = fs::read(file).unwrap();
    run(&Sidecars::default()).unwrap();
    assert_eq!(fs::read(file).unwrap(), before);
}

#[tokio::test]
async fn v10_replace_one_bad_episode_blocklists_guid_and_preserves_other_episodes() {
    let r = Rig::new().await;
    let mut engine = r.pack().await;
    for n in 1..=3 {
        fs::write(r.job().join(format!("River.S01E{n:02}.mkv")), VIDEO).unwrap();
    }
    r.state.complete.store(true, SeqCst);
    r.state.indexed.store(true, SeqCst);
    let report = r.import_outcome(&mut engine).await;
    assert!(report.errors.is_empty(), "{report:?}");
    assert_eq!(report.imported, 1);
    let path: String = scalar(
        &engine,
        "SELECT path FROM acquire_files WHERE episode_number=2",
    );
    let paths = engine
        .replace_media(MediaType::Tv, 10, Some(1), Some(2), "bad sync")
        .unwrap();
    assert_eq!(paths, [PathBuf::from(path)]);
    assert!(paths[0].exists());
    assert_eq!(
        scalar::<String>(
            &engine,
            "SELECT reason FROM acquire_blocklist WHERE release_guid='pack-guid'"
        ),
        "bad sync"
    );
    assert_eq!(
        scalar::<i64>(
            &engine,
            "SELECT count(*) FROM acquire_files WHERE episode_number IN (1,3)"
        ),
        2
    );
    assert_eq!(
        scalar::<i64>(
            &engine,
            "SELECT next_search FROM acquire_seasons WHERE status='pending' AND ready_episodes=2"
        ),
        NOW
    );
    assert_eq!(
        scalar::<i64>(
            &engine,
            "SELECT next_search FROM acquire_titles WHERE status='pending'"
        ),
        NOW
    );
    assert_eq!(engine.tick().await.unwrap().submitted, 1);
    assert_eq!(
        scalar::<i64>(
            &engine,
            "SELECT episode_number FROM acquire_transfers WHERE status='queued' AND release_guid!='pack-guid'"
        ),
        2
    );
}

#[tokio::test]
async fn replacement_scopes_movie_season_and_combined_files() {
    let r = Rig::new().await;
    let mut engine = r.open();
    engine.request_movie(10, "friend").await.unwrap();
    engine.request_tv(10, &[1, 2], "viewer").await.unwrap();
    engine.connection().execute_batch("INSERT INTO acquire_files VALUES
        ('movie',10,0,0,'film',1),('tv',10,1,1,'double',1),('tv',10,1,2,'double',1),('tv',10,2,1,'later',1);
        INSERT INTO acquire_transfers(media_type,tmdb_id,season_number,release_guid,release_title,feed_id,backend,remote_id,status,created_at,updated_at,episodes) VALUES
        ('movie',10,0,'film-guid','Film','a','sabnzbd','film','completed',1,1,'[]'),
        ('tv',10,1,'both','Both','a','sabnzbd','both','completed',1,1,'[1,2]'),
        ('tv',10,2,'other','Later','a','sabnzbd','other','completed',1,1,'[1]')").unwrap();
    assert!(
        engine
            .replace_media(MediaType::Tv, 10, None, Some(1), "bad")
            .is_err()
    );
    assert!(
        engine
            .replace_media(MediaType::Tv, 10, Some(1), Some(1), "bad")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        engine
            .replace_media(MediaType::Movie, 10, None, None, "bad")
            .unwrap(),
        [PathBuf::from("film")]
    );
    assert_eq!(
        engine
            .replace_media(MediaType::Tv, 10, Some(1), None, "bad")
            .unwrap(),
        [PathBuf::from("double")]
    );
    assert_eq!(
        scalar::<String>(&engine, "SELECT path FROM acquire_files"),
        "later"
    );
    assert_eq!(
        scalar::<i64>(
            &engine,
            "SELECT count(*) FROM acquire_blocklist WHERE release_guid IN ('both','film-guid')"
        ),
        2
    );
    assert_eq!(
        scalar::<i64>(
            &engine,
            "SELECT count(*) FROM acquire_blocklist WHERE release_guid='other'"
        ),
        0
    );
}

#[tokio::test]
async fn v13_partial_eviction_can_be_rerequested_without_auto_refill_loop() {
    let r = Rig::new().await;
    let mut engine = r.open();
    engine.request_tv(10, &[1], "viewer").await.unwrap();
    engine.connection().execute_batch("INSERT INTO acquire_files VALUES('tv',10,1,1,'one',1),('tv',10,1,2,'two',1),('tv',10,1,3,'three',1);
        UPDATE acquire_titles SET status='ready';
        UPDATE acquire_seasons SET status='ready',ready_episodes=3;
        INSERT INTO acquire_evictions VALUES('tv',10,1,'two',0)").unwrap();
    engine
        .connection()
        .execute(
            "INSERT INTO acquire_meta VALUES ('retention_pending',?,1)",
            params![json!(["tv", 10, 1, "two"]).to_string()],
        )
        .unwrap();
    assert_eq!(engine.tick().await.unwrap().submitted, 0);
    drop(engine);
    let mut engine = r.open();
    r.now.fetch_add(DAY, SeqCst);
    assert_eq!(engine.tick().await.unwrap().submitted, 0);
    assert_eq!(
        scalar::<String>(&engine, "SELECT status FROM acquire_seasons"),
        "partial"
    );
    engine.request_missing_season(10, 1).unwrap();
    assert_eq!(engine.tick().await.unwrap().submitted, 1);
    assert_eq!(
        scalar::<String>(&engine, "SELECT episodes FROM acquire_transfers"),
        "[2]"
    );
    assert_eq!(
        scalar::<i64>(&engine, "SELECT count(*) FROM acquire_evictions"),
        0
    );
}

#[tokio::test]
async fn v19_poisoned_bundle_with_exe_lnk_ps1_or_rar_quarantined_and_cleaned() {
    for ext in [
        "EXE", "lnk", "ps1", "rar", "scr", "bat", "cmd", "com", "msi", "vbs", "js", "hta", "jar",
        "apk", "r00", "zip", "7z", "iso",
    ] {
        let r = Rig::new().await;
        let mut engine = r.pack().await;
        fs::write(r.job().join("River.S01E01.mkv"), VIDEO).unwrap();
        let nested = r.job().join("Sample/extras");
        fs::create_dir_all(&nested).unwrap();
        for name in [
            "poster.jpg",
            "cover.png",
            "info.nfo",
            "sub.srt",
            "words.ass",
            "film.vtt",
            "readme.txt",
        ] {
            fs::write(nested.join(name), b"").unwrap();
        }
        fs::write(nested.join(format!("install.{ext}")), b"").unwrap();
        r.state.complete.store(true, SeqCst);
        let report = r.import_outcome(&mut engine).await;
        assert_eq!(report.failed, 1, "{ext}: {report:?}");
        assert_eq!(
            scalar::<String>(
                &engine,
                "SELECT reason FROM acquire_blocklist WHERE release_guid='pack-guid'"
            ),
            "suspect companion file"
        );
        assert_eq!(r.state.deletes.load(SeqCst), 1);
        assert!(!r.job().exists() && !r.cfg.roots.tv_dir.exists());
        assert_eq!(
            scalar::<i64>(
                &engine,
                "SELECT count(*) FROM acquire_reservations WHERE job=1"
            ),
            0
        );
        // Both the replacement and its lookahead now have distinct queue IDs.
        assert_eq!(report.errors.len(), 1, "{ext}: {report:?}");
        assert_eq!(
            report.errors[0].to_string(),
            "import refused: suspect companion file"
        );
        assert_eq!(report.submitted, 2);
        assert_eq!(
            scalar::<i64>(
                &engine,
                "SELECT count(DISTINCT remote_id) FROM acquire_transfers
             WHERE status='queued' AND episode_number IN (1,2)"
            ),
            2
        );
    }
}

#[test]
fn v26_retention_avoids_decapitating_season_one_while_later_seasons_remain() {
    let item = |id, sn| RetentionItem {
        media_type: MediaType::Tv,
        tmdb_id: id,
        season_number: sn,
        media_root: "/tv".into(),
        files: vec![],
        size_bytes: 100,
        added_at: 1,
        last_played_at: i64::from(sn) * DAY,
        started: true,
        finished: true,
        first_season: Some(sn == 1),
        series_started: true,
        active_seasons: vec![],
        favorite: false,
        keep_pinned: false,
        playing: false,
        active_intent: false,
    };
    let mut items = [item(10, 1), item(10, 2), item(10, 3), item(11, 1)];
    let plan = |items: &[RetentionItem]| {
        plan_retention(
            items,
            DiskUsage::new(2000, 10).unwrap(),
            NOW,
            &RetentionConfig::default(),
        )
        .unwrap()
        .evictions()
        .iter()
        .map(|(_, i)| (i.tmdb_id, i.season_number))
        .collect::<Vec<_>>()
    };
    assert_eq!(plan(&items)[..2], [(10, 3), (10, 2)]);
    items[2].playing = true;
    assert_eq!(plan(&items), [(11, 1)]);
}

#[tokio::test]
async fn tick_health_tracks_reported_and_fatal_errors_and_recovers() {
    let r = Rig::new().await;
    let mut engine = r.open();
    engine.tick().await.unwrap();
    r.now.fetch_add(1, SeqCst);
    r.state.unavailable.store(true, SeqCst);
    assert_eq!(engine.tick().await.unwrap().errors.len(), 1);
    engine
        .connection()
        .execute(
            "INSERT INTO acquire_meta VALUES ('retention_pending','bad',1)",
            [],
        )
        .unwrap();
    assert!(engine.tick().await.is_err());
    let count = "SELECT cast(value AS INTEGER) FROM acquire_meta WHERE key='consecutive_errors'";
    let success = "SELECT cast(value AS INTEGER) FROM acquire_meta WHERE key='last_success_at'";
    assert_eq!(scalar::<i64>(&engine, count), 2);
    assert_eq!(scalar::<i64>(&engine, success), NOW);
    r.state.unavailable.store(false, SeqCst);
    engine
        .connection()
        .execute("DELETE FROM acquire_meta WHERE key='retention_pending'", [])
        .unwrap();
    engine.tick().await.unwrap();
    assert_eq!(scalar::<i64>(&engine, count), 0);
    assert_eq!(scalar::<i64>(&engine, success), NOW + 1);
}

#[tokio::test]
async fn rejected_sab_cleanup_retries_after_restart_without_following_links() {
    let r = Rig::new().await;
    let mut engine = r.pack().await;
    let outside = r.dir.path().join("outside");
    fs::write(&outside, b"untouched").unwrap();
    std::os::unix::fs::symlink(&outside, r.job().join("link")).unwrap();
    r.state.complete.store(true, SeqCst);
    r.state.refuse_cleanup.store(true, SeqCst);
    let report = engine.tick().await.unwrap();
    assert_eq!(report.failed, 1);
    assert_eq!(report.errors[0].to_string(), "import refused: unsafe path");
    assert_eq!(
        scalar::<i64>(
            &engine,
            "SELECT count(*) FROM acquire_transfers JOIN acquire_reservations ON id=job WHERE id=1 AND cleanup=1"
        ),
        1
    );
    drop(engine);
    let mut engine = r.open();
    r.state.refuse_cleanup.store(false, SeqCst);
    engine.tick().await.unwrap();
    assert_eq!(r.state.deletes.load(SeqCst), 1);
    assert_eq!(fs::read(outside).unwrap(), b"untouched");
    assert_eq!(
        scalar::<i64>(
            &engine,
            "SELECT count(*) FROM acquire_reservations WHERE job=1"
        ),
        0
    );
}

#[tokio::test]
async fn repeated_temporary_import_errors_park_without_losing_the_source() {
    let r = Rig::new().await;
    let mut engine = r.pack().await;
    r.state.complete.store(true, SeqCst);
    let src = r.job().join("River.S01E01.mkv");
    fs::write(&src, VIDEO).unwrap();
    for name in [
        "art.jpg",
        "poster.png",
        "file.nfo",
        "word.srt",
        "word.ass",
        "word.vtt",
        "notes.txt",
    ] {
        fs::write(r.job().join(name), b"ok").unwrap();
    }
    // A temporarily unavailable completion volume is not a bad release.
    let offline = r.dir.path().join("offline");
    fs::rename(r.job(), &offline).unwrap();
    for elapsed in [0, 450, 901] {
        r.now.store(NOW + elapsed, SeqCst);
        assert!(matches!(
            engine.tick().await.unwrap().errors.as_slice(),
            [Error::Io(_)]
        ));
    }
    assert_eq!(status(&engine), "stalled");
    assert_eq!(
        scalar::<i64>(&engine, "SELECT count(*) FROM acquire_blocklist"),
        0
    );
    fs::rename(&offline, r.job()).unwrap();
    r.state.indexed.store(true, SeqCst);
    r.now.fetch_add(31, SeqCst);
    assert_eq!(engine.tick().await.unwrap().imported, 1);
    assert_eq!(status(&engine), "completed");
    assert!(!src.exists());
}

#[tokio::test]
async fn stalled_cloud_pack_resumes_from_verified_receipts_after_restart() {
    let r = Rig::new().await;
    let engine = r.pack().await;
    engine
        .connection()
        .execute(
            "UPDATE acquire_transfers SET backend='torbox', remote_id='7'",
            [],
        )
        .unwrap();
    let key: String = scalar(&engine, "SELECT correlation FROM acquire_transfers");
    let folder = r.dir.path().join("cloud").join(key);
    drop(engine);
    let mut engine = r.open();
    r.state.retry_file.store(true, SeqCst);
    let first = r.import_outcome(&mut engine).await;
    assert!(!first.errors.is_empty(), "{first:?}");
    assert!(folder.join("1/.sha256").exists());
    r.now.fetch_add(901, SeqCst);
    engine.request_movie(10, "friend").await.unwrap();
    assert_eq!(engine.tick().await.unwrap().submitted, 1);
    assert_eq!(
        scalar::<String>(&engine, "SELECT status FROM acquire_transfers WHERE id=1"),
        "stalled"
    );
    drop(engine);
    let mut engine = r.open();
    r.state.retry_file.store(false, SeqCst);
    r.state.indexed.store(true, SeqCst);
    r.now.fetch_add(31, SeqCst);
    let report = r.import_outcome(&mut engine).await;
    assert!(report.errors.is_empty(), "{report:?}");
    assert_eq!(report.imported, 1, "{report:?}");
    assert_eq!(r.state.first_downloads.load(SeqCst), 1);
    assert_eq!(
        scalar::<i64>(&engine, "SELECT count(*) FROM acquire_files"),
        2
    );
    assert!(!folder.exists());
}

#[tokio::test]
async fn unusable_id_hit_falls_back_and_usable_hit_skips_text() {
    for (mode, expected) in [(1, 1), (2, 0)] {
        let r = Rig::new().await;
        r.state.id_result.store(mode, SeqCst);
        let mut engine = r.open();
        engine.request_movie(10, "friend").await.unwrap();
        let report = engine.tick().await.unwrap();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.submitted, 1);
        assert_eq!(engine.tick().await.unwrap().submitted, 0);
        assert_eq!(r.state.id_queries.load(SeqCst), 1);
        assert_eq!(r.state.text_queries.load(SeqCst), expected);
        assert_eq!(r.state.caps.load(SeqCst), 1);
        assert_eq!(r.state.queued.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn stalled_retry_replaces_frozen_job_and_falls_back_from_blocked_id_hit() {
    let r = Rig::new().await;
    r.state.id_result.store(2, SeqCst);
    let mut engine = r.open();
    engine.request_movie(10, "friend").await.unwrap();
    assert_eq!(engine.tick().await.unwrap().submitted, 1);
    let old = scalar::<String>(&engine, "SELECT release_guid FROM acquire_transfers");
    r.now.store(NOW + 901, SeqCst);
    engine.tick().await.unwrap();
    assert_eq!(
        scalar::<String>(&engine, "SELECT status FROM acquire_transfers"),
        "stalled"
    );
    engine.retry(MediaType::Movie, 10).unwrap();
    let report = engine.tick().await.unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.submitted, 1);
    assert_eq!(r.state.cancelled.load(SeqCst), 1);
    assert_eq!(r.state.queued.lock().unwrap().len(), 1);
    assert_eq!(
        scalar::<String>(
            &engine,
            "SELECT release_guid FROM acquire_blocklist WHERE reason='stalled'"
        ),
        old
    );
    assert_ne!(
        scalar::<String>(
            &engine,
            "SELECT release_guid FROM acquire_transfers WHERE status='queued'"
        ),
        old
    );
    assert_eq!(engine.tick().await.unwrap().submitted, 0);
    assert_eq!(r.state.caps.load(SeqCst), 1);
    assert_eq!(r.state.id_queries.load(SeqCst), 2);
    assert_eq!(r.state.text_queries.load(SeqCst), 1);
}

#[tokio::test]
async fn stalled_retry_imports_completed_history_before_cancelling() {
    let r = Rig::new().await;
    let mut engine = r.pack().await;
    r.now.store(NOW + 901, SeqCst);
    engine.tick().await.unwrap();
    assert_eq!(status(&engine), "stalled");
    for n in 1..=3 {
        fs::write(r.job().join(format!("River.S01E{n:02}.mkv")), VIDEO).unwrap();
    }
    r.state.complete.store(true, SeqCst);
    r.state.indexed.store(true, SeqCst);
    engine.retry(MediaType::Tv, 10).unwrap();
    assert_eq!(r.import_outcome(&mut engine).await.imported, 1);
    assert_eq!(status(&engine), "completed");
    assert_eq!(r.state.cancelled.load(SeqCst), 0);
    assert_eq!(
        scalar::<i64>(&engine, "SELECT count(*) FROM acquire_blocklist"),
        0
    );
}

#[tokio::test]
async fn disk_gate_falls_back_before_suppressing_text() {
    // The second ID hit fits the pause cap but not download plus extraction.
    for (size, available, paused, text) in [
        (20, 20, true, 1),
        (6, 20, true, 1),
        (20, 35, true, 1),
        (3, 20, true, 0),
        (6, 20, false, 1),
    ] {
        let mut r = Rig::new().await;
        r.cfg.sabnzbd.as_mut().unwrap().min_free_gib = 10;
        r.state.available_gib.store(available, SeqCst);
        r.state.id_result.store(2, SeqCst);
        r.state.id_size_gib.store(size, SeqCst);
        let mut engine = r.open();
        engine.request_movie(10, "friend").await.unwrap();
        if paused {
            engine
                .connection()
                .execute(
                    "INSERT OR REPLACE INTO acquire_meta VALUES('paused','1',0)",
                    [],
                )
                .unwrap();
        }
        let report = engine.tick().await.unwrap();
        assert_eq!(report.submitted, 1, "{size}: {:?}", report.errors);
        assert_eq!(
            scalar::<bool>(
                &engine,
                "SELECT CAST(value AS INTEGER) FROM acquire_meta WHERE key='paused'"
            ),
            paused
        );
        assert_eq!(r.state.id_queries.load(SeqCst), 1);
        assert_eq!(r.state.text_queries.load(SeqCst), text);
        assert_eq!(
            scalar::<i64>(&engine, "SELECT budget FROM acquire_transfers") as u64,
            if text == 1 { GIB } else { size as u64 * GIB }
        );
    }
}

#[tokio::test]
async fn immediate_neighbor_uses_only_episodes_still_missing_after_reservation() {
    let r = Rig::new().await;
    r.state.id_result.store(2, SeqCst);
    let mut engine = r.open();
    engine.request_tv(10, &[1], "friend").await.unwrap();
    let report = engine.tick().await.unwrap();
    assert_eq!(report.submitted, 2, "{:?}", report.errors);
    assert_eq!(r.state.id_queries.load(SeqCst), 2);
    assert_eq!(r.state.text_queries.load(SeqCst), 1);
    assert_eq!(
        scalar::<String>(
            &engine,
            "SELECT group_concat(episodes,',' ORDER BY id) FROM acquire_transfers"
        ),
        "[1],[2]"
    );
}

#[tokio::test]
async fn history_page_count_never_proves_absence_or_duplicates_a_completed_pack() {
    let r = Rig::new().await;
    let mut engine = r.pack().await;
    for ep in 1..=3 {
        fs::write(r.job().join(format!("River.S01E{ep:02}.mkv")), VIDEO).unwrap();
    }
    r.state.complete.store(true, SeqCst);
    r.state.indexed.store(true, SeqCst);
    r.state.history_size.store(20, SeqCst);
    r.state.split_total.store(true, SeqCst);
    r.state.shrink_total.store(true, SeqCst);
    for i in 1..=3 {
        let report = engine.tick().await.unwrap();
        assert!(!report.errors.is_empty());
        assert_eq!(r.state.history_pages.load(SeqCst), 2 * i);
        assert_eq!((report.imported, report.submitted), (0, 0));
        assert_eq!(
            scalar::<i64>(&engine, "SELECT absences FROM acquire_transfers"),
            0
        );
        r.now.fetch_add(60, SeqCst);
    }
    r.state.shrink_total.store(false, SeqCst);
    let report = engine.tick().await.unwrap();
    assert_eq!(r.state.history_pages.load(SeqCst), 8);
    assert_eq!(
        (report.imported, report.submitted),
        (1, 0),
        "{:?}",
        report.errors
    );
    assert_eq!(status(&engine), "completed");
    assert_eq!(
        scalar::<i64>(&engine, "SELECT count(*) FROM acquire_files"),
        3
    );
    for _ in 0..3 {
        r.now.fetch_add(60, SeqCst);
        let report = engine.tick().await.unwrap();
        assert_eq!((report.imported, report.submitted), (0, 0));
    }
    assert_eq!(
        scalar::<i64>(&engine, "SELECT count(*) FROM acquire_transfers"),
        1
    );
    assert!(r.state.queued.lock().unwrap().is_empty());
}
