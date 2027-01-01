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

const VIDEO: &[u8] = include_bytes!("data/video.mkv");
const SRT: &str = "1\n00:00:00,000 --> 00:00:03,000\nHello\n";
const ASS: &str = "[Script Info]\n[Events]\nDialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,Hi";
const HASH: &str = "0123456789abcdef0123456789abcdef01234567";
#[derive(Clone)]
struct Mock {
    base: String,
    seen: Arc<Mutex<Vec<String>>>,
    streaming: Arc<AtomicBool>,
    completed: Arc<AtomicBool>,
    delayed: Arc<AtomicBool>,
    indexed: Arc<AtomicBool>,
    label: Arc<Mutex<String>>,
    release: Arc<Mutex<String>>,
    free: Arc<AtomicI64>,
    refusal: Arc<AtomicI64>,
    cached: Arc<AtomicBool>,
    fail_cache: Arc<AtomicBool>,
    fail_delete: Arc<AtomicBool>,
    fail_language: Arc<AtomicBool>,
    frontier: Arc<AtomicBool>,
    cloud_ready: Arc<AtomicBool>,
    dubs_only: Arc<AtomicBool>,
    sab_row: Arc<Mutex<Option<Value>>>,
    present: Vec<EpisodeKey>,
}
impl Mock {
    async fn new(root: &Path) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service = Self {
            base: format!("http://{}", listener.local_addr().unwrap()),
            seen: Default::default(),
            streaming: Default::default(),
            completed: Default::default(),
            delayed: Default::default(),
            indexed: Arc::new(AtomicBool::new(true)),
            label: Default::default(),
            release: Default::default(),
            free: Arc::new(AtomicI64::new(500)),
            refusal: Default::default(),
            cached: Default::default(),
            fail_cache: Default::default(),
            fail_delete: Default::default(),
            fail_language: Default::default(),
            frontier: Default::default(),
            cloud_ready: Default::default(),
            dubs_only: Default::default(),
            sab_row: Default::default(),
            present: vec![],
        };
        let state = service.clone();
        let root = root.to_owned();
        let app = Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: Bytes| {
            let state = state.clone();
            let root = root.clone();
            async move {
                if uri.path() == "/movie" && state.delayed.load(Ordering::SeqCst) {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                }
                Self::answer(state, root, uri, headers, body)
            }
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
        if uri.query().is_some_and(|q| q.starts_with("t=caps")) {
            return (StatusCode::OK, HeaderMap::new(), b"<caps><searching><tv-search supportedParams='q,imdbid,tmdbid,tvdbid,season,ep'/><movie-search supportedParams='q,imdbid,tmdbid'/></searching></caps>".to_vec());
        }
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
                    "/witness"=>format!("<rss><channel><item><title>{}</title><guid>release</guid><enclosure url='{url}/nzb2' length='1073741824'/></item></channel></rss>",state.release.lock().unwrap()),
                    "/nzbgeek"=>format!("<rss xmlns:x='urn:attr'><channel><item><title>{}</title><guid>drama</guid><enclosure url='{url}/nzb2' length='1073741824'/><x:attr name='tvdbid' value='83104'/></item></channel></rss>",series::DRAMA),
                    "/prowlarr-9-nyaa-si"=>format!("<rss xmlns:x='urn:attr'><channel><item><title>{}</title><guid>dub</guid><enclosure url='magnet:?xt=urn:btih:{HASH}' length='536870912'/><x:attr name='seeders' value='50'/></item></channel></rss>",series::DUB),
                    "/pages"=>{
                        let offset=q["offset"].parse::<usize>().unwrap();
                        let items=if offset==0{"<item/>".repeat(100)}else{format!("<item><title>River.2020.1080p.WEB-DL</title><guid>good</guid><link>{url}/nzb2</link></item>")};
                        format!("<rss><channel><response total='101' offset='{offset}'/>{items}</channel></rss>")
                    }
                    "/empty-id" if q.contains_key("tmdbid")=>"<rss><channel/></rss>".into(),
                    "/refuse-id" if q.contains_key("tmdbid")=>"<error code='201' description='private detail'/>".into(),
                    "/auth" | "/limit" | "/server"=>{
                        let code=match uri.path(){"/auth"=>100,"/limit"=>500,_=>900};
                        format!("<error code='{code}'/>")
                    }
                    "/cinema"|"/magnets" if state.dubs_only.load(Ordering::SeqCst)=>{
                        let (audio,link)=if uri.path()=="/cinema" {
                            ("GERMAN.DL",format!("{url}/nzb3"))
                        } else {
                            ("HINDI.DUAL",format!("magnet:?xt=urn:btih:{HASH}"))
                        };
                        let mut xml = String::from("<rss xmlns:x='urn:attr'><channel>");
                        for codec in ["DD","DDP","AAC"] {
                            for layout in ["2.0","5.1","7.1"] {
                                for gap in ["","."] {
                                    let name = format!("GERMAN.FRENCH.{codec}{gap}{layout}");
                                    xml += &format!("<item><title>River.2020.2160p.{name}.WEB-DL.x264</title><guid>{name}</guid><enclosure url='{link}' length='{}'/><x:attr name='seeders' value='7'/></item>",20*GIB);
                                }
                            }
                        }
                        xml + &format!("<item><title>River.2020.2160p.{audio}.WEB-DL.x264</title><guid>{audio}</guid><enclosure url='{link}' length='{}'/><x:attr name='seeders' value='7'/></item></channel></rss>",20*GIB)
                    }
                    "/cinema"|"/magnets"|"/large"|"/unknown"|"/only-uhd"|"/only-hd"=>{
                        let mut xml=String::from("<rss xmlns:x='urn:attr'><channel>");
                        let torrent=uri.path()=="/magnets";
                        for (p, gib) in [(2160,20),(1080,8)] {
                            if p==1080 && (torrent || uri.path()=="/only-uhd") || p==2160 && uri.path()=="/only-hd" {continue}
                            let length=match (uri.path(),p) {
                                ("/large",1080)=>format!("length='{}'",8*GIB+1),
                                ("/unknown",1080)=>String::new(),
                                _=>format!("length='{}'",gib*GIB)
                            };
                            let link=if torrent {format!("magnet:?xt=urn:btih:{HASH}")}else{format!("{url}/nzb{}",if p==2160 {3}else{2})};
                            xml+=&format!("<item><title>River.2020.{p}p.WEB-DL.x264</title><guid>movie{p}</guid><enclosure url='{link}' {length}/><x:attr name='seeders' value='7'/></item>");
                        }
                        xml+"</channel></rss>"
                    }
                    "/alternatives"=>{
                        let mut text=String::from("<rss><channel>");
                        for id in ["bad","good"]{
                            text+=&format!("<item><title>River.2020.1080p.WEB-DL</title><guid>{id}</guid><link>{url}/{id}</link></item>");
                        }
                        text+"</channel></rss>"
                    }
                    "/broken"=>{status=StatusCode::SERVICE_UNAVAILABLE;String::new()}
                    "/frontier"|"/debrid"=>{
                        let mut xml=String::from("<rss xmlns:x='urn:attr'><channel>");
                        // Only the Usenet feed supplies a series ID.
                        let series_id=if uri.path()=="/debrid" {""} else {"<x:attr name='tmdbid' value='10'/>"};
                        let requested=q.get("ep").and_then(|s|s.parse::<u32>().ok());
                        let episodes=match requested {Some(n @ (3|4))=>vec![n], None=>vec![12,4],_=>vec![]};
                        for ep in episodes {
                            let links=if uri.path()=="/debrid" {
                                vec![format!("magnet:?xt=urn:btih:{}", "a".repeat(40)),format!("magnet:?xt=urn:btih:{HASH}")]
                            } else {vec![format!("{url}/nzb{ep}"),format!("{url}/repost{ep}")]};
                            for (i,link) in links.iter().enumerate() {
                                xml+=&format!("<item><title>River.S01E{ep:02}.1080p.WEB-DL.x264</title><guid>item{ep}-{i}</guid><enclosure url='{link}' length='1073741824'/><x:attr name='seeders' value='7'/>{series_id}</item>");
                            }
                        }
                        xml+"</channel></rss>"
                    }
                    "/overlap"=>format!("<rss><channel><item><title>River.S01E03E04.1080p.WEB-DL.x264</title><guid>overlap</guid><enclosure url='{url}/overlap' length='2147483648'/></item></channel></rss>"),
                    "/usenet"|"/torrent"|"/empty-id"|"/refuse-id"=>{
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
                    "/api" if state.frontier.load(Ordering::SeqCst)=>match q["mode"].as_str(){
                        "addurl"=>json!({"status":true,"nzo_ids":[q["name"].chars().last().unwrap().to_string()]}).to_string(),
                        "queue" if !q.contains_key("name")=>json!({"queue":{"noofslots":1,"slots":[{"nzo_id":"3","status":"Failed","incomplete":true,"fail_message":"Aborted, cannot be completed - https://sabnzbd.org/not-complete"}]}}).to_string(),
                        "history" if !q.contains_key("name")=>json!({"history":{"noofslots":2,"slots":[
                            {"nzo_id":"4","status":"Completed","storage":root.join("done/four")},
                            {"nzo_id":"12","status":"Completed","storage":root.join("done/twelve")}
                        ]}}).to_string(),
                        _=>json!({"status":true}).to_string()
                    },
                    "/api"=>match q["mode"].as_str(){
                        "addurl" if q["name"].ends_with("/bad")=>{status=StatusCode::GONE;String::new()}
                        "addurl"=>{*state.label.lock().unwrap()=q["nzbname"].clone();json!({"status":true,"nzo_ids":[if q["name"].ends_with('2'){"two"}else if q["name"].ends_with('3'){"three"}else if q["name"].ends_with('4'){"four"}else if q["name"].ends_with('5'){"five"}else{"one"}]}).to_string()},
                        _ if q.get("name").is_some_and(|name|name=="delete") && state.fail_delete.load(Ordering::SeqCst)=>{status=StatusCode::SERVICE_UNAVAILABLE;String::new()}
                        mode @ ("queue" | "history") if !q.contains_key("name") && state.sab_row.lock().unwrap().is_some()=>{
                            let row = state.sab_row.lock().unwrap().clone().unwrap();
                            let rows = if (mode == "history") == (row["status"] == "Completed") { vec![row] } else { vec![] };
                            json!({(mode):{"noofslots":rows.len(),"slots":rows}}).to_string()
                        }
                        "queue" if !q.contains_key("name") && state.label.lock().unwrap().contains("2160p")=>json!({"queue":{"noofslots":1,"slots":[{"nzo_id":"three","status":"Downloading"}]}}).to_string(),
                        "queue" if !q.contains_key("name")=>json!({"queue":{"noofslots":3,"slots":[{"nzo_id":"one","filename":state.label.lock().unwrap().clone(),"status":"Paused","labels":["ENCRYPTED"]},{"nzo_id":"two","status":"Downloading"},{"nzo_id":"stale","status":"Paused","incomplete":true,"fail_message":"Aborted, cannot be completed - https://sabnzbd.org/not-complete"}]}}).to_string(),
                        "history" if state.cloud_ready.load(Ordering::SeqCst)=>json!({"history":{"noofslots":1,"slots":[{"nzo_id":"three","status":"Completed","storage":root.join("done/upgrade")}]}}).to_string(),
                        "history" if state.completed.load(Ordering::SeqCst)=>json!({"history":{"noofslots":1,"slots":[{"nzo_id":"two","status":"Completed","storage":root.join("done/job")}]}}).to_string(),
                        "history"=>json!({"history":{"noofslots":0,"slots":[]}}).to_string(),
                        _=>json!({"status":true}).to_string()
                    },
                    "/torrents/checkcached" if state.fail_cache.load(Ordering::SeqCst)=>{status=StatusCode::SERVICE_UNAVAILABLE;String::new()}
                    "/torrents/checkcached" if !state.cached.load(Ordering::SeqCst)=>success(json!({})),
                    "/torrents/checkcached"=>success(json!({(HASH):{"name":"River"}})),
                    "/torrents/mylist" if state.frontier.load(Ordering::SeqCst)=>{
                        let ready=state.cloud_ready.load(Ordering::SeqCst);
                        success(json!([{"id":7,"download_finished":ready,"download_present":ready,
                            "files":[{"id":9,"name":"River.S01E03.mkv","size":VIDEO.len()}]}]))
                    },
                    "/torrents/createtorrent" if state.hits("/magnets")>0=>{
                        assert!(String::from_utf8_lossy(&body).contains("add_only_if_cached"));
                        match state.refusal.load(Ordering::SeqCst) {
                            0=>success(json!({"torrent_id":7})),
                            429=>{status=StatusCode::TOO_MANY_REQUESTS;String::new()}
                            n=>json!({"success":false,"error":if n==1 {"ACTIVE_LIMIT"}else{"NOT_CACHED"}}).to_string()
                        }
                    }
                    "/torrents/mylist" if state.hits("/magnets")>0=>success(json!([{"id":7,"download_finished":true,"download_present":true,"files":[{"id":9,"name":"River.2020.2160p.mkv","size":VIDEO.len()}]}])),
                    "/torrents/createtorrent"=>{
                        if state.frontier.load(Ordering::SeqCst) {
                            let first = "a".repeat(40);
                            let expected = if state.cached.load(Ordering::SeqCst) { HASH } else { &first };
                            assert!(String::from_utf8_lossy(&body).contains(expected),"prefer the cached hash or keep the original ranking on failure");
                        }
                        assert!(String::from_utf8_lossy(&body).contains("magnet:")||String::from_utf8_lossy(&body).contains("release.torrent"));
                        success(json!({"torrent_id":7}))
                    }
                    "/torrents/mylist"=>success(json!([{"id":7,"download_finished":true,"download_present":true,"files":[{"id":9,"name":"River.S01E01.mkv","size":VIDEO.len()}]}])),
                    "/torrents/requestdl"=>success(json!(format!("{url}/movie"))),
                    "/torrents/controltorrent"=>{assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["operation"],"delete");success(Value::Null)}
                    "/movie"=>{assert!(!headers.contains_key("authorization"));return (status,extra,VIDEO.to_vec())}
                    "/empty"=>String::new(),
                    "/sub/subtitles" if q["languages"]=="en" && state.fail_language.load(Ordering::SeqCst)=>{status=StatusCode::SERVICE_UNAVAILABLE;String::new()}
                    "/sub/subtitles"=>json!({"data":[{"attributes":{"language":q["languages"],"feature_details":{"tmdb_id":10,"parent_tmdb_id":10,"season_number":1,"episode_number":q.get("episode_number").and_then(|n|n.parse::<u32>().ok())},"moviehash_match":true,"files":[{"file_id":12,"file_name":"good.srt"}]}},{"attributes":{"language":"en","files":[{"file_id":11}]}}]}).to_string(),
                    "/sub/download"=>{assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["file_id"],12);json!({"link":format!("{url}/words")}).to_string()}
                    "/words"=>{assert!(!headers.contains_key("api-key"));SRT.into()}
                    "/pack"=>json!([{"anidb_eid":42,"files":[{"attachments":[{"id":15,"filename":"English.ass","language":"eng"}]},{"anidb_eid":43,"attachments":[{"id":16,"filename":"English.ass","language":"eng"}]}]}]).to_string(),
                    "/anime"=>json!([{"anidb_eid":42,"files":[{"attachments":[{"id":15,"filename":"English.ass","info":{"lang":"eng"}}]}]}]).to_string(),
                    "/attach/0000000f/English.ass.xz"=>{
                // The ASS fixture above in a single XZ stream.
                let data=hex::decode("fd377a585a000004e6d6b4460200210116000000742fe5a3e0004a00405d002d94c8cb4789f2ebe724c9c5e6c21d2cd3ef0a7fc3d6eabd5abcfea0b3504d7d56112bf7bd5d98f6dcab0fced45ffa5720e2b5f9c92f94fc277d5980a016acdc005ade4c2459a00b8b00015c4b6b3f86d71fb6f37d010000000004595a").unwrap();
                return (status,extra,data)
            },
                    "/bad/subtitles"=>json!({"data":[{"attributes":{"language":"en","moviehash_match":true,"files":[{"file_id":1}]}}]}).to_string(),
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
#[path = "support/avi.rs"]
mod avi;
#[path = "support/series.rs"]
mod series;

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
    fn episodes(&self, id: i64) -> BoxFuture<'_, Result<std::collections::BTreeSet<EpisodeKey>>> {
        Box::pin(async move { Ok(self.present.iter().copied().filter(|_| id == 10).collect()) })
    }
    fn disk_usage(&self, _path: &Path) -> Result<strimi_acquire::retention::DiskUsage> {
        strimi_acquire::retention::DiskUsage::new(
            1024 * GIB,
            self.free.load(Ordering::SeqCst) as u64 * GIB,
        )
    }
    fn indexed<'a>(
        &'a self,
        _: MediaType,
        _: i64,
        _: u32,
        files: &'a [ImportedFile],
    ) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move {
            Ok(self.indexed.load(Ordering::SeqCst) && files.iter().all(|file| file.path.is_file()))
        })
    }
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
    m.cached.store(true, Ordering::SeqCst);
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
    assert_eq!(
        cloud.download_file_to(&url, &dest).await.unwrap(),
        VIDEO.len() as u64
    );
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
        assert_eq!(fs::read(&dest).unwrap(), VIDEO);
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
        .with_worker_wait(IMPORT_WAIT)
    };
    let mut engine = open();
    engine.request_tv(10, &[1], "viewer").await.unwrap();
    m.streaming.store(true, Ordering::SeqCst);
    let first = engine.tick().await.unwrap();
    assert!(first.errors.is_empty(), "{first:?}");
    assert_eq!(first.submitted, 2);
    assert_eq!(m.hits("priority=1"), 2);
    assert_eq!(m.hits("value=35M"), 1);
    drop(engine);
    let mut engine = open();
    let src = d.path().join("done/job/River.S01E02.mkv");
    fs::write(&src, VIDEO).unwrap();
    let inode = src.metadata().unwrap().ino();
    m.completed.store(true, Ordering::SeqCst);
    m.streaming.store(false, Ordering::SeqCst);
    let second = engine.tick().await.unwrap();
    assert!(second.errors.is_empty(), "{second:?}");
    assert_eq!(
        (second.failed, second.imported, second.submitted),
        (1, 0, 1)
    );
    assert_eq!(m.hits("value=50M"), 1);
    assert_eq!(m.hits("name=delete&value=one&del_files=1"), 1);
    assert_eq!(m.hits("/torrents/createtorrent"), 1);
    let db = engine.connection();
    let status: String = db
        .query_row("SELECT status FROM acquire_titles", [], |r| r.get(0))
        .unwrap();
    assert_eq!(status, "pending");
    let reason: String = db
        .query_row("SELECT reason FROM acquire_blocklist", [], |r| r.get(0))
        .unwrap();
    assert_eq!(reason, "encrypted");
    let video = |e| {
        cfg.roots.tv_dir.join(format!(
            "River (2020) [tmdbid-10]/Season 01/River (2020) [tmdbid-10] - S01E{e:02}.mkv"
        ))
    };
    assert!(!video(2).exists());
    assert!(src.exists());
    assert_eq!(
        scalar::<String>(
            db,
            "SELECT status FROM acquire_transfers WHERE episode_number=2"
        ),
        "holding"
    );
    assert!(second.wake);
    assert_eq!(m.hits("/torrents/checkcached"), 2);
    drop(engine);
    let mut engine = open();
    // An import worker can span ticks. Keep every transition and total
    // observable across that boundary, including the held second episode.
    let mut third = engine.tick().await.unwrap();
    for _ in 1..10 {
        if third.imported == 2 {
            break;
        }
        assert!(scalar::<bool>(
            engine.connection(),
            "SELECT EXISTS(SELECT 1 FROM acquire_transfers WHERE status IN ('extracting','holding'))"
        ));
        let next = engine.tick().await.unwrap();
        third.errors.extend(next.errors);
        third.imported += next.imported;
        third.submitted += next.submitted;
        third.failed += next.failed;
    }
    assert_eq!(third.failed, 0);
    assert!(third.errors.is_empty(), "{third:?}");
    assert_eq!((third.imported, third.submitted), (2, 1));
    assert_eq!(inode, video(2).metadata().unwrap().ino());
    assert_eq!(
        fs::read_to_string(video(2).with_extension("en.srt")).unwrap(),
        SRT
    );
    engine.tick().await.unwrap();
    assert!(!src.exists());
    assert_eq!(fs::read(video(1)).unwrap(), VIDEO);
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
async fn restored_job_names_still_require_the_requested_movie_or_episode() {
    let d = tempdir().unwrap();
    let cfg = Mock::new(d.path()).await.config(d.path());
    let root = d.path().join("done");
    let job = root.join("job");
    let run = |t: &Target| import_completed(&cfg.roots, &root, &job, t, &Sidecars::default());
    let mut film = target();
    film.title = "Iron Man 3".into();
    film.year = Some(2013);
    film.wanted = Wanted::Movie;
    let wrong = job.join("strimi-428d0481ec2e8c2ea52982e8c1c27f5a Other.Movie.2013.mp4");
    fs::write(&wrong, include_bytes!("data/video.mp4")).unwrap();
    assert!(
        matches!(run(&film), Err(strimi_acquire::Error::NotImportable(reason))
        if reason == "unidentified or ambiguous video")
    );
    assert!(!cfg.roots.movies_dir.exists());
    let movie = job.join("strimi-428d0481ec2e8c2ea52982e8c1c27f5a Iron.Man.3.2013.UHD.BluRay.2160p.DD.5.1.HDR.x265-BHDStudio.mp4");
    fs::rename(wrong, &movie).unwrap();
    let imported = run(&film).unwrap();
    assert_eq!(
        imported.files[0].path.file_name().unwrap(),
        "Iron Man 3 (2013) [tmdbid-10].mp4"
    );
    assert!(imported.files[0].path.is_file());
    fs::remove_file(movie).unwrap();

    let episode =
        job.join("strimi-428d0481ec2e8c2ea52982e8c1c27f5a River.S01E01.1080p.WEB-DL.x264.mkv");
    fs::write(episode, VIDEO).unwrap();
    assert!(run(&film).is_err());
    assert_eq!(run(&target()).unwrap().files[0].episodes, [(1, 1)]);
}

#[tokio::test]
async fn movie_xml_escaping_sample_and_ambiguity() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let cfg = m.config(d.path());
    let root = d.path().join("done");
    let job = root.join("job");
    let src = job.join("River.2020.mkv");
    fs::write(&src, VIDEO).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&src)
        .unwrap()
        .set_len(16 * MIB)
        .unwrap();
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
    fs::write(&other, VIDEO).unwrap();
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
    fs::write(&src, VIDEO).unwrap();
    let run = || import_completed(&roots, remote.path(), &src, &target(), &Sidecars::default());
    let dest = run().unwrap().files.remove(0).path;
    assert_eq!(fs::read(&dest).unwrap(), fs::read(&src).unwrap());
    assert!(run().is_ok());
    fs::write(&src, "replaced").unwrap();
    assert!(run().is_err());
    assert_eq!(fs::read(dest).unwrap(), VIDEO);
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
    let allocated = path.metadata().unwrap().blocks() * 512;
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
        allocated as i64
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
    assert_eq!(engine.tick().await.unwrap().freed_bytes, allocated);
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
        engine
            .connection()
            .execute(
                "INSERT INTO acquire_evictions(kind,title,season,path) VALUES('tv',10,?,?)",
                rusqlite::params![sn, path.to_str().unwrap()],
            )
            .unwrap();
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
        fs::write(job.join(format!("River.S01E{ep:02}.mkv")), VIDEO).unwrap()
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

fn scalar<T: rusqlite::types::FromSql>(db: &Connection, sql: &str) -> T {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[tokio::test]
async fn interrupted_ack_is_correlated_and_failure_survives_failed_cleanup() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let mut cfg = m.config(d.path());
    cfg.feeds.truncate(1);
    let open = || {
        AcquireEngine::new(
            Connection::open(d.path().join("state")).unwrap(),
            cfg.clone(),
            Catalogue,
            m.clone(),
        )
        .unwrap()
    };
    let mut engine = open();
    engine.request_movie(10, "viewer").await.unwrap();
    // Model a crash between a successful HTTP response and the SQLite ack.
    engine.connection().execute_batch("CREATE TRIGGER crash BEFORE UPDATE OF remote_id ON acquire_transfers BEGIN SELECT RAISE(ABORT,'interrupted'); END;").unwrap();
    assert!(!engine.tick().await.unwrap().errors.is_empty());
    assert_eq!(
        scalar::<String>(engine.connection(), "SELECT status FROM acquire_transfers"),
        "submitting"
    );
    let key: String = scalar(
        engine.connection(),
        "SELECT correlation FROM acquire_transfers",
    );
    assert!(m.label.lock().unwrap().starts_with(&key));
    engine
        .connection()
        .execute_batch("DROP TRIGGER crash; DELETE FROM acquire_reservations")
        .unwrap();
    drop(engine);
    let mut engine = open();
    assert_eq!(
        scalar::<i64>(
            engine.connection(),
            "SELECT sum(bytes) FROM acquire_reservations"
        ),
        2 * GIB as i64
    );
    m.fail_delete.store(true, Ordering::SeqCst);
    let r = engine.tick().await.unwrap();
    assert_eq!(r.failed, 1);
    assert_eq!(
        scalar::<String>(engine.connection(), "SELECT reason FROM acquire_blocklist"),
        "encrypted"
    );
    assert_eq!(
        scalar::<i64>(engine.connection(), "SELECT cleanup FROM acquire_transfers"),
        1
    );
    drop(engine);
    m.fail_delete.store(false, Ordering::SeqCst);
    let mut engine = open();
    engine.tick().await.unwrap();
    assert_eq!(m.hits("mode=addurl"), 1);
    assert_eq!(m.hits("name=delete"), 2);
    assert_eq!(
        scalar::<i64>(engine.connection(), "SELECT cleanup FROM acquire_transfers"),
        0
    );
}

#[tokio::test]
async fn three_absences_release_capacity_and_allow_a_replacement_on_both_backends() {
    for protocol in [FeedProtocol::Newznab, FeedProtocol::Torznab] {
        let d = tempdir().unwrap();
        let m = Mock::new(d.path()).await;
        let mut cfg = m.config(d.path());
        cfg.feeds.retain(|f| f.protocol == protocol);
        let open = || {
            AcquireEngine::new(
                Connection::open(d.path().join("state")).unwrap(),
                cfg.clone(),
                Catalogue,
                m.clone(),
            )
            .unwrap()
        };
        let mut engine = open();
        engine.request_movie(10, "viewer").await.unwrap();
        assert_eq!(engine.tick().await.unwrap().submitted, 1);
        engine
            .connection()
            .execute(
                "UPDATE acquire_transfers SET remote_id='987',updated_at=1",
                [],
            )
            .unwrap();
        for n in 1..=2 {
            drop(engine);
            engine = open();
            assert_eq!(engine.tick().await.unwrap().submitted, 0);
            assert_eq!(
                scalar::<i64>(
                    engine.connection(),
                    "SELECT absences FROM acquire_transfers WHERE status='reconciling'"
                ),
                n
            );
        }
        assert_eq!(engine.tick().await.unwrap().submitted, 1);
        assert_eq!(
            scalar::<i64>(
                engine.connection(),
                "SELECT count(*) FROM acquire_transfers WHERE status='lost'"
            ),
            1
        );
        assert_eq!(
            scalar::<i64>(
                engine.connection(),
                "SELECT count(*) FROM acquire_reservations"
            ),
            1
        );
    }
}

#[tokio::test]
async fn movie_dispatch_uses_text_only_when_needed_and_available() {
    for path in ["empty-id", "refuse-id", "usenet", "auth", "limit", "server"] {
        let d = tempdir().unwrap();
        let m = Mock::new(d.path()).await;
        let mut cfg = m.config(d.path());
        cfg.feeds.truncate(1);
        cfg.feeds[0].url = format!("{}/{path}", m.base).parse().unwrap();
        let mut engine = AcquireEngine::with_clock(
            Connection::open_in_memory().unwrap(),
            cfg,
            Catalogue,
            m.clone(),
            Arc::new(|| 100),
        )
        .unwrap();
        engine.request_movie(10, "viewer").await.unwrap();
        let report = engine.tick().await.unwrap();
        let resting = matches!(path, "auth" | "limit" | "server");
        let text = matches!(path, "empty-id" | "refuse-id");
        assert_eq!(m.hits("tmdbid=10"), 1, "{path}");
        assert_eq!(m.hits("q=River+2020"), usize::from(text), "{path}");
        assert_eq!(engine.feed_health()[0]["resting"], resting, "{path}");
        assert_eq!(report.feeds.answered, usize::from(!resting), "{path}");
        assert_eq!(
            report.feeds.failed,
            usize::from(resting || path == "refuse-id"),
            "{path}"
        );
        assert_eq!(report.submitted, usize::from(!resting), "{path}");
        assert_eq!(m.hits("mode=addurl"), usize::from(!resting), "{path}");
        if path == "refuse-id" {
            assert_eq!(report.errors.len(), 1);
            assert_eq!(report.errors[0].to_string(), "a feed refused: code 201");
        }
    }
}

#[tokio::test]
async fn outage_pagination_and_runner_up_have_distinct_outcomes() {
    for path in ["broken", "pages", "alternatives"] {
        let d = tempdir().unwrap();
        let m = Mock::new(d.path()).await;
        let mut cfg = m.config(d.path());
        cfg.feeds.truncate(1);
        cfg.feeds[0].url = format!("{}/{path}", m.base).parse().unwrap();
        let mut engine = AcquireEngine::with_clock(
            Connection::open_in_memory().unwrap(),
            cfg,
            Catalogue,
            m.clone(),
            Arc::new(|| 100),
        )
        .unwrap();
        engine.request_movie(10, "viewer").await.unwrap();
        let report = engine.tick().await.unwrap();
        match path {
            "broken" => {
                assert_eq!(
                    (
                        report.submitted,
                        report.feeds.failed,
                        report.feeds.cooling_down
                    ),
                    (0, 1, 0)
                );
                // An HTTP error starts cooldown. It is not an empty result
                // and must not trigger another search in the same tick.
                assert_eq!(m.hits("/broken"), 1);
                assert_eq!(engine.feed_health()[0]["resting"], true);
                assert!(!report.errors.is_empty());
                assert_eq!(
                    scalar::<i64>(
                        engine.connection(),
                        "SELECT next_check_at FROM acquire_titles"
                    ),
                    160
                );
            }
            "pages" => {
                assert_eq!(
                    (
                        report.submitted,
                        report.feeds.answered,
                        report.feeds.malformed
                    ),
                    (1, 1, 100)
                );
                assert_eq!(m.hits("offset=100"), 1);
                assert_eq!(
                    scalar::<i64>(engine.connection(), "SELECT budget FROM acquire_transfers"),
                    45 * GIB as i64
                );
            }
            _ => {
                assert_eq!((report.failed, report.submitted), (1, 1), "{report:?}");
                assert_eq!(m.hits("mode=addurl"), 2);
                assert_eq!(
                    scalar::<i64>(
                        engine.connection(),
                        "SELECT count(*) FROM acquire_blocklist"
                    ),
                    1
                );
            }
        }
    }
}

#[tokio::test]
async fn slow_cloud_download_does_not_stop_sab_throttling_or_cancellation() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let mut cfg = m.config(d.path());
    cfg.feeds.remove(0);
    let mut engine = AcquireEngine::new(
        Connection::open_in_memory().unwrap(),
        cfg,
        Catalogue,
        m.clone(),
    )
    .unwrap();
    m.delayed.store(true, Ordering::SeqCst);
    engine.request_tv(10, &[1], "viewer").await.unwrap();
    assert_eq!(engine.tick().await.unwrap().submitted, 1);
    assert_eq!(engine.tick().await.unwrap().imported, 0);
    m.streaming.store(true, Ordering::SeqCst);
    engine.cancel(MediaType::Tv, 10).unwrap();
    engine.tick().await.unwrap();
    assert_eq!(m.hits("value=35M"), 1);
    assert_eq!(m.hits("/movie"), 0);
    assert_eq!(m.hits("controltorrent"), 1);
    assert_eq!(fs::read_dir(d.path().join("cloud")).unwrap().count(), 0);
}

#[tokio::test]
async fn scan_then_owned_source_retirement_then_language_retry_without_video() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let mut cfg = m.config(d.path());
    cfg.feeds.truncate(1);
    cfg.subtitles.languages = vec!["en".into(), "fr".into()];
    let clock = Arc::new(AtomicI64::new(100));
    let open = || {
        let t = clock.clone();
        AcquireEngine::with_clock(
            Connection::open(d.path().join("state")).unwrap(),
            cfg.clone(),
            Catalogue,
            m.clone(),
            Arc::new(move || t.load(Ordering::SeqCst)),
        )
        .unwrap()
        .with_worker_wait(IMPORT_WAIT)
    };
    let mut engine = open();
    engine.request_tv(10, &[1], "viewer").await.unwrap();
    engine
        .connection()
        .execute("INSERT INTO acquire_files VALUES('tv',10,1,1,'one',1)", [])
        .unwrap();
    engine.tick().await.unwrap();
    let label: String = scalar(
        engine.connection(),
        "SELECT correlation || ' ' || release_title FROM acquire_transfers WHERE remote_id='two'",
    );
    let source = d.path().join("done/job").join(format!("{label}.mkv"));
    fs::write(&source, VIDEO).unwrap();
    m.completed.store(true, Ordering::SeqCst);
    m.indexed.store(false, Ordering::SeqCst);
    assert_eq!(engine.tick().await.unwrap().imported, 0);
    assert_eq!(source.metadata().unwrap().nlink(), 2);
    assert_eq!(
        scalar::<i64>(
            engine.connection(),
            "SELECT count(*) FROM acquire_files WHERE episode_number=2"
        ),
        0
    );
    drop(engine);
    let mut engine = open();
    m.indexed.store(true, Ordering::SeqCst);
    m.fail_language.store(true, Ordering::SeqCst);
    assert_eq!(engine.tick().await.unwrap().imported, 1);
    assert!(!source.exists());
    let video = std::path::PathBuf::from(scalar::<String>(
        engine.connection(),
        "SELECT path FROM acquire_files WHERE episode_number=2",
    ));
    assert_eq!(video.metadata().unwrap().nlink(), 1);
    assert!(video.metadata().unwrap().blocks() > 0);
    assert!(video.with_extension("fr.srt").exists());
    assert!(!video.with_extension("en.srt").exists());
    assert_eq!(
        scalar::<String>(
            engine.connection(),
            "SELECT status FROM acquire_subtitles WHERE lang='en'"
        ),
        "retry"
    );
    clock.store(160, Ordering::SeqCst);
    m.fail_language.store(false, Ordering::SeqCst);
    assert_eq!(engine.tick().await.unwrap().imported, 0);
    assert!(video.with_extension("en.srt").exists());
    assert_eq!(m.hits("languages=fr"), 1);
    assert_eq!(m.hits("languages=en"), 2);
    assert_eq!(
        scalar::<i64>(
            engine.connection(),
            "SELECT count(*) FROM acquire_subtitles WHERE status='ready'"
        ),
        2
    );
}

#[tokio::test]
async fn pruning_work_by_deadline_and_settling_complete_or_unaired_seasons() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let mut engine = AcquireEngine::with_clock(
        Connection::open_in_memory().unwrap(),
        m.config(d.path()),
        Catalogue,
        m.clone(),
        Arc::new(|| 3),
    )
    .unwrap();
    let db = engine.connection();
    db.execute_batch("WITH RECURSIVE n(x) AS (VALUES(100) UNION ALL SELECT x+1 FROM n WHERE x<599)
        INSERT INTO acquire_titles(media_type,tmdb_id,title,status,requested_by,created_at,updated_at,quality_profile)
        SELECT 'tv',x,'deferred','ready','viewer',1,1,'tv' FROM n;
        INSERT INTO acquire_seasons(tmdb_id,season_number,total_episodes,aired_episodes,updated_at,status,next_check_at)
        SELECT tmdb_id,1,1,1,1,'ready',1000 FROM acquire_titles;
        INSERT INTO acquire_files VALUES('tv',10,1,1,'one',1),('tv',10,1,2,'two',1),('tv',10,1,3,'three',1);").unwrap();
    for _ in 0..2 {
        engine.request_tv(10, &[1, 2], "viewer").await.unwrap();
        let r = engine.tick().await.unwrap();
        // Catalogue returns ID 10 only. Any lookup of a deferred show fails.
        assert!(r.errors.is_empty() && r.submitted == 0, "{r:?}");
        assert_eq!(
            scalar::<String>(
                engine.connection(),
                "SELECT status FROM acquire_seasons WHERE tmdb_id=10 AND season_number=1"
            ),
            "ready"
        );
        assert_eq!(
            scalar::<String>(
                engine.connection(),
                "SELECT status FROM acquire_seasons WHERE tmdb_id=10 AND season_number=2"
            ),
            "scheduled"
        );
        assert_eq!(
            scalar::<i64>(
                engine.connection(),
                "SELECT next_check_at FROM acquire_titles WHERE tmdb_id=10"
            ),
            4
        );
    }
}

#[tokio::test]
async fn pack_collision_and_bad_media_publish_nothing_and_range_nfo_is_one_document() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let cfg = m.config(d.path());
    let root = d.path().join("done");
    let job = root.join("job");
    let mut tv = target();
    tv.wanted = Wanted::Season {
        season: 1,
        episodes: vec![2, 3],
    };
    let run = || import_completed(&cfg.roots, &root, &job, &tv, &Sidecars::default());
    let second = job.join("River.S01E02.mkv");
    let third = job.join("River.S01E03.mkv");
    fs::write(&second, b"oops").unwrap();
    assert!(run().is_err());
    fs::rename(&second, job.join("River.S01E02.Trailer.mkv")).unwrap();
    assert!(run().is_err());
    fs::write(&second, VIDEO).unwrap();
    fs::write(&third, VIDEO).unwrap();
    let dir = cfg.roots.tv_dir.join("River (2020) [tmdbid-10]/Season 01");
    fs::create_dir_all(&dir).unwrap();
    for ext in ["mkv", "nfo"] {
        let clash = dir.join(format!("River (2020) [tmdbid-10] - S01E03.{ext}"));
        fs::write(&clash, b"existing").unwrap();
        assert!(run().is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(fs::read(&clash).unwrap(), b"existing");
        fs::remove_file(clash).unwrap();
    }
    fs::remove_file(third).unwrap();
    fs::rename(second, job.join("River.S01E02-E03.mkv")).unwrap();
    let result = run().unwrap();
    assert_eq!(result.files[0].episodes, [(1, 2), (1, 3)]);
    let xml = fs::read_to_string(result.files[0].path.with_extension("nfo")).unwrap();
    let doc = roxmltree::Document::parse(&xml).unwrap();
    assert!(doc.root_element().has_tag_name("episodedetails"));
    for (tag, value) in [("season", "1"), ("episode", "2"), ("episodenumberend", "3")] {
        assert_eq!(
            doc.root_element()
                .children()
                .find(|n| n.has_tag_name(tag))
                .unwrap()
                .text(),
            Some(value)
        );
    }
}

#[tokio::test]
async fn anime_pack_needs_positive_file_identity_and_multi_episode_span() {
    let d = tempdir().unwrap();
    let m = Mock::new(d.path()).await;
    let client = |path: &str| {
        AnimeToshoClient::new(
            format!("{}/{path}", m.base).parse().unwrap(),
            m.base.parse().unwrap(),
        )
        .unwrap()
    };
    let meta = SubtitleMetadata {
        anidb_episode_id: Some(42),
        episode: Some((1, 1)),
        ..Default::default()
    };
    assert!(client("pack").search(&meta, "en").await.unwrap().is_empty());
    assert_eq!(client("anime").search(&meta, "en").await.unwrap().len(), 1);
    let meta = SubtitleMetadata {
        episodes: vec![(1, 1), (1, 2)],
        ..meta
    };
    assert!(
        client("anime")
            .search(&meta, "en")
            .await
            .unwrap()
            .is_empty()
    );
}

#[derive(Clone)]
struct ReservedShelves {
    view: Inventory,
    veto: Arc<AtomicBool>,
}
impl Library for ReservedShelves {
    fn reserve_eviction<'a>(
        &'a self,
        path: &'a Path,
    ) -> BoxFuture<'a, Result<Option<Box<dyn Send>>>> {
        Box::pin(async move {
            if self.veto.load(Ordering::SeqCst) && path.ends_with("two.mkv") {
                Ok(None)
            } else {
                Ok(Some(Box::new(()) as Box<dyn Send>))
            }
        })
    }
    fn streaming(&self) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async { Ok(false) })
    }
    fn refresh(&self, _: MediaType, _: i64) -> BoxFuture<'_, Result<()>> {
        Box::pin(async { Ok(()) })
    }
    fn inventory(&self) -> BoxFuture<'_, Result<Option<Inventory>>> {
        let mut inv = self.view.clone();
        inv.items[0].files.retain(|f| f.path.exists());
        Box::pin(async move { Ok(Some(inv)) })
    }
}

#[tokio::test]
async fn interrupted_season_is_partial_until_last_reserved_path_is_removed() {
    use strimi_acquire::retention::*;
    let dir = tempdir().unwrap();
    let m = Mock::new(dir.path()).await;
    let mut cfg = m.config(dir.path());
    cfg.retention.execute = true;
    cfg.retention.high_pct = 0.000001;
    cfg.retention.low_pct = 0.0;
    let root = cfg.roots.tv_dir.clone();
    fs::create_dir(&root).unwrap();
    let paths = [root.join("one.mkv"), root.join("two.mkv")];
    for path in &paths {
        fs::write(path, VIDEO).unwrap()
    }
    let shelf = ReservedShelves {
        veto: Arc::new(AtomicBool::new(true)),
        view: Inventory {
            viewers: ["a".into()].into(),
            items: vec![RetentionItem {
                media_type: MediaType::Tv,
                tmdb_id: 10,
                season_number: 2,
                media_root: root,
                files: paths
                    .iter()
                    .map(|p| MediaFile::inspect(p).unwrap())
                    .collect(),
                size_bytes: 2 * VIDEO.len() as u64,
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
            }],
            ..Default::default()
        },
    };
    let open = || {
        AcquireEngine::new(
            Connection::open(dir.path().join("state")).unwrap(),
            cfg.clone(),
            Catalogue,
            shelf.clone(),
        )
        .unwrap()
    };
    let mut engine = open();
    engine.connection().execute_batch("INSERT INTO acquire_seasons(tmdb_id,season_number,status,total_episodes,aired_episodes,updated_at) VALUES(10,2,'ready',2,2,1)").unwrap();
    for _ in 0..3 {
        engine.retention(false).await.unwrap();
    }
    assert_eq!(
        scalar::<i64>(
            engine.connection(),
            "SELECT count(*) FROM acquire_retention_log"
        ),
        1
    );
    engine.retention(true).await.unwrap();
    assert!(!paths[0].exists() && paths[1].exists());
    assert_eq!(
        scalar::<String>(engine.connection(), "SELECT status FROM acquire_seasons"),
        "partial"
    );
    assert_eq!(
        scalar::<i64>(
            engine.connection(),
            "SELECT count(*) FROM acquire_meta WHERE key='evicted:10:2'"
        ),
        0
    );
    assert_eq!(
        scalar::<i64>(
            engine.connection(),
            "SELECT sum(removed) FROM acquire_evictions"
        ),
        1
    );
    drop(engine);
    shelf.veto.store(false, Ordering::SeqCst);
    let mut engine = open();
    engine.retention(true).await.unwrap();
    assert!(!paths[1].exists());
    assert_eq!(
        scalar::<String>(engine.connection(), "SELECT status FROM acquire_seasons"),
        "evicted"
    );
    assert_eq!(
        scalar::<i64>(
            engine.connection(),
            "SELECT count(*) FROM acquire_meta WHERE key='evicted:10:2'"
        ),
        1
    );
}

#[tokio::test]
async fn capacity_refusal_precedes_remote_submission() {
    let dir = tempdir().unwrap();
    let m = Mock::new(dir.path()).await;
    let mut cfg = m.config(dir.path());
    cfg.sabnzbd.as_mut().unwrap().min_free_gib = u64::MAX;
    let mut engine = AcquireEngine::new(
        Connection::open_in_memory().unwrap(),
        cfg,
        Catalogue,
        m.clone(),
    )
    .unwrap();
    engine.request_movie(10, "viewer").await.unwrap();
    let report = engine.tick().await.unwrap();
    assert_eq!(report.submitted, 0);
    assert_eq!(m.hits("mode=addurl"), 0);
    assert_eq!(
        scalar::<i64>(
            engine.connection(),
            "SELECT count(*) FROM acquire_transfers"
        ),
        0
    );
    assert_eq!(
        scalar::<i64>(
            engine.connection(),
            "SELECT count(*) FROM acquire_reservations"
        ),
        0
    );
}

#[tokio::test]
async fn refill_searches_and_submits_only_missing_identities() {
    for (library, native, expected) in [
        (vec![1, 2, 3], vec![], vec![4, 5]),
        (vec![1, 3], vec![], vec![2]),
        (vec![1, 3], vec![2, 3], vec![4, 5]),
    ] {
        let dir = tempdir().unwrap();
        let mut m = Mock::new(dir.path()).await;
        m.present = library
            .into_iter()
            .map(|ep| (1, ep))
            .chain([(2, 4)])
            .collect();
        let mut cfg = m.config(dir.path());
        cfg.feeds.truncate(1);
        let mut engine =
            AcquireEngine::new(Connection::open_in_memory().unwrap(), cfg, River, m.clone())
                .unwrap()
                .with_worker_wait(IMPORT_WAIT);
        for ep in native {
            engine
                .connection()
                .execute(
                    "INSERT INTO acquire_files VALUES('tv',10,1,?,'existing',4)",
                    [ep],
                )
                .unwrap();
        }
        engine.request_tv(10, &[1], "viewer").await.unwrap();
        let report = engine.tick().await.unwrap();
        assert_eq!(report.submitted, expected.len(), "{report:?}");
        if expected == [2] {
            // After filling the hole, the next two targets must skip E03.
            fs::write(dir.path().join("done/job/River.S01E02.mkv"), VIDEO).unwrap();
            m.completed.store(true, Ordering::SeqCst);
            let report = engine.tick().await.unwrap();
            assert_eq!(report.imported, 1, "{report:?}");
            assert_eq!(report.submitted, 2, "{report:?}");
        }
        let searches: Vec<u32> = m
            .seen
            .lock()
            .unwrap()
            .iter()
            .filter(|url| url.starts_with("/usenet?"))
            .map(|url| {
                url::form_urlencoded::parse(url.split_once('?').unwrap().1.as_bytes())
                    .find(|(k, _)| k == "ep")
                    .unwrap()
                    .1
                    .parse()
                    .unwrap()
            })
            .collect();
        assert_eq!(
            searches,
            if expected == [2] {
                vec![2, 4, 5]
            } else {
                expected
            }
        );
        let submitted = engine
            .connection()
            .prepare("SELECT episode_number FROM acquire_transfers ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get::<_, u32>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(submitted, searches);
        assert_eq!(
            scalar::<i64>(
                engine.connection(),
                "SELECT ready_episodes FROM acquire_seasons"
            ),
            3
        );
    }
}

#[tokio::test]
async fn refill_rejects_a_double_episode_that_overlaps_the_library() {
    let dir = tempdir().unwrap();
    let mut m = Mock::new(dir.path()).await;
    m.present = vec![(1, 1), (1, 2), (1, 3)];
    let mut cfg = m.config(dir.path());
    cfg.feeds.truncate(1);
    cfg.feeds[0].url = format!("{}/overlap", m.base).parse().unwrap();
    let mut engine =
        AcquireEngine::new(Connection::open_in_memory().unwrap(), cfg, River, m.clone()).unwrap();
    engine.request_tv(10, &[1], "viewer").await.unwrap();
    assert_eq!(engine.tick().await.unwrap().submitted, 0);
    // Both the ID response and its text fallback overlap the library.
    let seen = m.seen.lock().unwrap();
    let searches: Vec<_> = seen
        .iter()
        .filter(|url| url.starts_with("/overlap?"))
        .collect();
    assert_eq!(searches.len(), 2);
    assert!(searches.iter().all(|url| url.contains("ep=4")));
    assert!(searches[0].contains("tmdbid=10") && !searches[0].contains("q="));
    assert!(searches[1].contains("q=River") && !searches[1].contains("tmdbid="));
    drop(seen);
    assert_eq!(m.hits("mode=addurl"), 0);
}

struct River;
impl Metadata for River {
    fn lookup(&self, _: MediaType, _: i64) -> BoxFuture<'_, Result<CatalogueTitle>> {
        Box::pin(async {
            let mut t = target();
            t.is_anime = true;
            t.episode_map = EpisodeMap::new((1..=12).map(|ep| (1, ep)));
            Ok(CatalogueTitle {
                target: t,
                details: Sidecars::default(),
                air_times: (1..=12).map(|ep| ((1, ep), 1)).collect(),
                anime_ids: BTreeMap::new(),
            })
        })
    }
}

fn frontier_engine(root: &Path, m: &Mock, clock: &Arc<AtomicI64>) -> AcquireEngine<River, Mock> {
    m.frontier.store(true, Ordering::SeqCst);
    let mut cfg = m.config(root);
    cfg.feeds[0].url = format!("{}/frontier", m.base).parse().unwrap();
    cfg.feeds[1].url = format!("{}/debrid", m.base).parse().unwrap();
    cfg.retention.prefetch_max_used_pct = 1.0;
    let time = clock.clone();
    AcquireEngine::with_clock(
        Connection::open(root.join("jobs")).unwrap(),
        cfg,
        River,
        m.clone(),
        Arc::new(move || time.load(Ordering::SeqCst)),
    )
    .unwrap()
    .with_worker_wait(IMPORT_WAIT)
}

#[tokio::test]
async fn season_results_cannot_skip_the_first_hole_even_for_anime() {
    let dir = tempdir().unwrap();
    let m = Mock::new(dir.path()).await;
    let mut engine = frontier_engine(dir.path(), &m, &Arc::new(AtomicI64::new(1000)));
    engine.request_tv(10, &[1], "viewer").await.unwrap();
    // Exercise the bulk path with broad results for 12 and 4 only.
    engine
        .connection()
        .execute_batch(
            "UPDATE acquire_seasons SET automatic=1;
        WITH RECURSIVE ep(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ep WHERE n<12)
        INSERT INTO acquire_files SELECT 'tv',10,1,n,'present',1 FROM ep WHERE n NOT IN (3,4,12)",
        )
        .unwrap();
    let report = engine.tick().await.unwrap();
    assert_eq!(report.submitted, 1, "{report:?}");
    assert_eq!(
        scalar::<i64>(
            engine.connection(),
            "SELECT episode_number FROM acquire_transfers"
        ),
        3
    );
    assert!(m.hits("ep=3") > 0);
    assert_eq!(m.hits("ep=4") + m.hits("ep=12"), 0);
}

fn video(root: &Path, ep: u32) -> std::path::PathBuf {
    root.join(format!(
        "tv/River (2020) [tmdbid-10]/Season 01/River (2020) [tmdbid-10] - S01E{ep:02}.mkv"
    ))
}
fn visible(root: &Path) -> Vec<u32> {
    (1..=12).filter(|ep| video(root, *ep).is_file()).collect()
}
async fn out_of_order(root: &Path, m: &Mock, clock: &Arc<AtomicI64>) -> AcquireEngine<River, Mock> {
    let mut engine = frontier_engine(root, m, clock);
    engine.request_tv(10, &[1], "viewer").await.unwrap();
    fs::create_dir_all(video(root, 1).parent().unwrap()).unwrap();
    for n in 1..=2 {
        fs::write(video(root, n), VIDEO).unwrap();
        engine
            .connection()
            .execute(
                "INSERT INTO acquire_files VALUES('tv',10,1,?1,?2,1)",
                rusqlite::params![n, video(root, n).to_str()],
            )
            .unwrap();
    }
    let first = engine.tick().await.unwrap();
    assert_eq!(first.submitted, 2, "{first:?}");
    {
        let log = m.seen.lock().unwrap();
        let at = |s: &str| log.iter().position(|line| line.contains(s)).unwrap();
        assert!(at("ep=3") < at("mode=addurl") && at("mode=addurl") < at("ep=4"));
        assert!(!log.iter().any(|line| line.contains("ep=12")));
    }
    for (name, ep) in [("four", 4), ("twelve", 12)] {
        let folder = root.join("done").join(name);
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join(format!("River.S01E{ep:02}.mkv")), VIDEO).unwrap();
    }
    // A legacy transfer already queued before frontier-first dispatch.
    engine.connection().execute_batch("INSERT INTO acquire_transfers(media_type,tmdb_id,season_number,
        episode_number,release_guid,release_title,feed_id,backend,remote_id,status,created_at,updated_at,episodes,budget)
        VALUES('tv',10,1,12,'legacy','River.S01E12.1080p.WEB-DL','a','sabnzbd','12','queued',1,1,'[12]',1073741824)").unwrap();
    drop(engine);
    m.cached.store(true, Ordering::SeqCst);
    let mut engine = frontier_engine(root, m, clock);
    let second = engine.tick().await.unwrap();
    assert!(second.wake && second.errors.is_empty(), "{second:?}");
    assert_eq!(
        (second.failed, second.submitted, second.imported),
        (1, 1, 0)
    );
    assert_eq!(m.hits("checkcached"), 3);
    assert_eq!(m.hits("/torrents/createtorrent"), 1);
    assert_eq!(m.hits("mode=addurl"), 2);
    let db = engine.connection();
    assert_eq!(
        scalar::<String>(
            db,
            "SELECT value FROM acquire_meta WHERE key='usenet_failed:10:1:3'"
        ),
        "1000"
    );
    assert_eq!(scalar::<i64>(db,"SELECT count(*) FROM acquire_transfers t JOIN acquire_imports i ON t.id=i.job
        WHERE status='holding' AND hold_started_at=1000 AND EXISTS(SELECT 1 FROM acquire_reservations WHERE job=t.id AND bytes>0)"),2);
    assert_eq!(visible(root), [1, 2]);
    assert!(fs::read_dir(root.join("stage")).unwrap().count() >= 4);
    assert_eq!(
        fs::read_dir(video(root, 1).parent().unwrap())
            .unwrap()
            .count(),
        2
    );
    engine
}

#[tokio::test]
async fn the_alternate_preference_expires_after_six_hours_and_is_episode_specific() {
    for (age, preferred) in [(21_599, "torbox"), (21_600, "sabnzbd")] {
        let d = tempdir().unwrap();
        let m = Mock::new(d.path()).await;
        let clock = Arc::new(AtomicI64::new(1000 + age));
        let mut engine = frontier_engine(d.path(), &m, &clock);
        engine.request_tv(10, &[1], "viewer").await.unwrap();
        engine
            .connection()
            .execute_batch(
                "
            INSERT INTO acquire_files VALUES ('tv',10,1,1,'first',1),('tv',10,1,2,'second',1);
            INSERT INTO acquire_meta VALUES ('usenet_failed:10:1:3','1000',1000);
        ",
            )
            .unwrap();
        let report = engine.tick().await.unwrap();
        assert_eq!(report.submitted, 2, "{report:?}");
        let backend = |ep| {
            engine
                .connection()
                .query_row(
                    "SELECT backend FROM acquire_transfers WHERE episode_number=?",
                    [ep],
                    |r| r.get::<_, String>(0),
                )
                .unwrap()
        };
        assert_eq!(backend(3), preferred);
        assert_eq!(backend(4), "sabnzbd");
        assert_eq!(m.hits("checkcached"), 2);
    }
}

#[tokio::test]
async fn incomplete_pivots_to_cached_torrent_without_ids_and_holds_until_indexed_in_order() {
    let d = tempdir().unwrap();
    let root = d.path();
    let m = Mock::new(root).await;
    let clock = Arc::new(AtomicI64::new(1000));
    drop(out_of_order(root, &m, &clock).await);
    let mut engine = frontier_engine(root, &m, &clock);
    m.cloud_ready.store(true, Ordering::SeqCst);
    m.indexed.store(false, Ordering::SeqCst);
    let r = engine.tick().await.unwrap();
    assert_eq!(r.imported, 0, "{r:?}");
    assert_eq!(visible(root), [1, 2, 3]);
    assert_eq!(
        scalar::<i64>(engine.connection(), "SELECT count(*) FROM acquire_files"),
        2
    );
    m.indexed.store(true, Ordering::SeqCst);
    let r = engine.tick().await.unwrap();
    assert_eq!(r.imported, 2, "{r:?}");
    assert_eq!(visible(root), [1, 2, 3, 4]);
    assert_eq!(
        scalar::<i64>(engine.connection(), "SELECT count(*) FROM acquire_files"),
        4
    );
    assert_eq!(
        scalar::<i64>(
            engine.connection(),
            "SELECT episode_number FROM acquire_transfers WHERE status='holding'"
        ),
        12
    );
}

#[tokio::test]
async fn a_changed_held_file_reports_the_refused_step_without_a_filename() {
    let d = tempdir().unwrap();
    let root = d.path();
    let m = Mock::new(root).await;
    let clock = Arc::new(AtomicI64::new(1000));
    let mut engine = out_of_order(root, &m, &clock).await;
    let part = fs::read_dir(root.join("stage"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("part");
    fs::remove_file(&part).unwrap();
    clock.store(1900, Ordering::SeqCst);
    let r = engine.tick().await.unwrap();
    assert_eq!((r.failed, r.imported), (1, 1), "{r:?}");
    assert_eq!(
        r.errors[0].to_string(),
        "held import refused: unverified files"
    );
}

#[tokio::test]
async fn holds_end_at_fifteen_minutes_or_on_exhaustion_and_cancel_cleans_private_files() {
    for case in ["deadline", "exhausted", "cancel"] {
        let d = tempdir().unwrap();
        let root = d.path();
        let m = Mock::new(root).await;
        let clock = Arc::new(AtomicI64::new(1000));
        let mut engine = out_of_order(root, &m, &clock).await;
        match case {
            "deadline" => {
                clock.store(1899, Ordering::SeqCst);
                assert_eq!(engine.tick().await.unwrap().imported, 0);
                assert_eq!(visible(root), [1, 2]);
                clock.store(1900, Ordering::SeqCst);
            }
            "exhausted" => {
                engine.connection().execute_batch("UPDATE acquire_transfers SET status='failed',cleanup=1 WHERE backend='torbox';
                    UPDATE acquire_seasons SET next_search=1600").unwrap();
            }
            _ => engine.cancel(MediaType::Tv, 10).unwrap(),
        }
        let r = engine.tick().await.unwrap();
        if case == "cancel" {
            assert_eq!(visible(root), [1, 2]);
            assert_eq!(
                scalar::<i64>(
                    engine.connection(),
                    "SELECT count(*) FROM acquire_reservations"
                ),
                0
            );
            assert_eq!(fs::read_dir(root.join("stage")).unwrap().count(), 0);
        } else {
            assert_eq!(r.imported, 2, "{case}: {r:?}");
            assert_eq!(visible(root), [1, 2, 4, 12]);
        }
    }
}

#[tokio::test]
async fn cache_check_failure_is_reported_even_when_an_alternative_can_be_submitted() {
    let dir = tempdir().unwrap();
    let m = Mock::new(dir.path()).await;
    m.fail_cache.store(true, Ordering::SeqCst);
    let mut engine = frontier_engine(dir.path(), &m, &Arc::new(AtomicI64::new(1001)));
    engine.request_tv(10, &[1], "viewer").await.unwrap();
    engine
        .connection()
        .execute_batch(
            "
        INSERT INTO acquire_files VALUES ('tv',10,1,1,'first',1),('tv',10,1,2,'second',1);
        INSERT INTO acquire_meta VALUES ('usenet_failed:10:1:3','1000',1000);
    ",
        )
        .unwrap();
    let report = engine.tick().await.unwrap();
    assert_eq!(m.hits("checkcached"), 2);
    assert_eq!(report.submitted, 2);
    assert!(matches!(
        report.errors.as_slice(),
        [
            strimi_acquire::Error::Status {
                service: "TorBox",
                status: 503
            },
            strimi_acquire::Error::Status {
                service: "TorBox",
                status: 503
            }
        ]
    ));
}

fn cinema(root: &Path, m: &Mock) -> AcquireConfig {
    let mut cfg = m.config(root);
    cfg.feeds[0].url = format!("{}/cinema", m.base).parse().unwrap();
    cfg.feeds[1].url = format!("{}/magnets", m.base).parse().unwrap();
    cfg.subtitles = Default::default();
    cfg
}

#[tokio::test]
async fn cached_movie_goes_straight_to_uhd_or_falls_through_on_refusal() {
    for refusal in [0, 1, 2, 429] {
        let dir = tempdir().unwrap();
        let m = Mock::new(dir.path()).await;
        m.cached.store(true, Ordering::SeqCst);
        m.refusal.store(refusal, Ordering::SeqCst);
        let cfg = cinema(dir.path(), &m);
        let mut engine = AcquireEngine::new(
            Connection::open_in_memory().unwrap(),
            cfg,
            Catalogue,
            m.clone(),
        )
        .unwrap()
        .with_worker_wait(IMPORT_WAIT);
        engine.request_movie(10, "viewer").await.unwrap();
        let tick = engine.tick().await.unwrap();
        assert_eq!(tick.submitted, 1, "{tick:?}");
        assert_eq!(m.hits("checkcached"), 1);
        assert_eq!(m.hits("createtorrent"), 1);
        assert_eq!(m.hits("mode=addurl"), usize::from(refusal != 0));
        let db = engine.connection();
        assert_eq!(
            scalar::<i64>(
                db,
                "SELECT count(*) FROM acquire_transfers WHERE status='queued' AND release_title LIKE '%2160p%'"
            ),
            1
        );
        assert!(!scalar::<bool>(
            db,
            "SELECT upgrade_pending FROM acquire_titles"
        ));
        if refusal == 0 {
            assert!(tick.errors.is_empty());
            let done = engine.tick().await.unwrap();
            assert_eq!(done.imported, 1, "{done:?}");
            assert_eq!(
                scalar::<String>(engine.connection(), "SELECT status FROM acquire_titles"),
                "ready"
            );
        } else {
            assert_eq!(tick.errors.len(), 1);
            assert_eq!(
                scalar::<String>(
                    db,
                    "SELECT backend FROM acquire_transfers WHERE status='queued'"
                ),
                "sabnzbd"
            );
            assert_eq!(
                scalar::<i64>(db, "SELECT count(*) FROM acquire_reservations"),
                1
            );
        }
    }
}

fn movie_engine(root: &Path, m: &Mock, clock: &Arc<AtomicI64>) -> AcquireEngine<Catalogue, Mock> {
    let mut cfg = cinema(root, m);
    cfg.sabnzbd.as_mut().unwrap().min_free_gib = 150;
    let t = clock.clone();
    AcquireEngine::with_clock(
        Connection::open(root.join("movies.db")).unwrap(),
        cfg,
        Catalogue,
        m.clone(),
        Arc::new(move || t.load(Ordering::SeqCst)),
    )
    .unwrap()
    .with_worker_wait(IMPORT_WAIT)
}

async fn fast_movie(
    root: &Path,
    m: &Mock,
    clock: &Arc<AtomicI64>,
) -> AcquireEngine<Catalogue, Mock> {
    let mut engine = movie_engine(root, m, clock);
    import_fast_movie(root, m, clock, &mut engine, HD).await;
    engine
}

// File preparation runs on a worker and can span several scheduler ticks.
async fn movie_arrival(engine: &mut AcquireEngine<impl Metadata, Mock>) -> TickReport {
    for _ in 0..10 {
        let tick = engine.tick().await.unwrap();
        assert!(tick.errors.is_empty(), "{tick:?}");
        assert_eq!(tick.submitted, 0, "{tick:?}");
        if !scalar::<bool>(
            engine.connection(),
            "SELECT EXISTS(SELECT 1 FROM acquire_transfers WHERE status='extracting')",
        ) {
            return tick;
        }
        assert_eq!((tick.imported, tick.upgraded), (0, 0), "{tick:?}");
    }
    panic!("movie preparation did not finish");
}

// Single-step fixtures observe the completed worker even on a busy host.
// The cancellation test uses the normal scheduler deadline.
const IMPORT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
const HD: &[u8] = include_bytes!("data/1920x1080.mp4");
const UHD: &[u8] = include_bytes!("data/3840x1600.mkv");

async fn import_fast_movie(
    root: &Path,
    m: &Mock,
    clock: &AtomicI64,
    engine: &mut AcquireEngine<impl Metadata, Mock>,
    hd: &[u8],
) {
    engine.request_movie(10, "viewer").await.unwrap();
    let first = engine.tick().await.unwrap();
    assert_eq!(first.submitted, 1, "{first:?}");
    assert_eq!(m.hits("createtorrent"), 0);
    let db = engine.connection();
    assert!(scalar::<bool>(
        db,
        "SELECT upgrade_pending FROM acquire_titles"
    ));
    assert_eq!(
        scalar::<String>(
            db,
            "SELECT value FROM acquire_meta WHERE key='upgrade_until:10'"
        ),
        "87400"
    );
    assert!(scalar::<bool>(
        db,
        "SELECT upgrade=0 AND size_bytes=8589934592 AND release_title LIKE '%1080p%' FROM acquire_transfers"
    ));
    fs::write(root.join("done/job/River.2020.1080p.mp4"), hd).unwrap();
    m.completed.store(true, Ordering::SeqCst);
    let arrival = movie_arrival(engine).await;
    assert_eq!((arrival.imported, arrival.submitted), (1, 0), "{arrival:?}");
    assert!(scalar::<bool>(
        engine.connection(),
        "SELECT status='ready' AND upgrade_pending FROM acquire_titles"
    ));
    clock.store(1001, Ordering::SeqCst);
}

fn ready_movie_path(engine: &AcquireEngine<impl Metadata, Mock>) -> std::path::PathBuf {
    scalar::<String>(engine.connection(), "SELECT path FROM acquire_files").into()
}

#[tokio::test]
async fn movie_upgrade_refuses_foreign_first_dubs_after_clean_uhd_disappears() {
    let dir = tempdir().unwrap();
    let m = Mock::new(dir.path()).await;
    let clock = Arc::new(AtomicI64::new(1000));
    let mut engine = fast_movie(dir.path(), &m, &clock).await;
    let old = ready_movie_path(&engine);
    m.dubs_only.store(true, Ordering::SeqCst);
    m.cached.store(true, Ordering::SeqCst);
    for now in [1001, 1301] {
        clock.store(now, Ordering::SeqCst);
        let tick = engine.tick().await.unwrap();
        assert!(tick.errors.is_empty(), "{tick:?}");
        assert_eq!(tick.feeds.answered, 2, "{tick:?}");
        assert_eq!((tick.submitted, tick.upgraded), (0, 0), "{tick:?}");
    }
    assert_eq!(m.hits("mode=addurl"), 1);
    assert_eq!(m.hits("createtorrent"), 0);
    assert!(scalar::<bool>(
        engine.connection(),
        "SELECT status='ready' AND NOT upgrade_pending FROM acquire_titles"
    ));
    assert_eq!(ready_movie_path(&engine), old);
    assert_eq!(fs::read(old).unwrap(), HD);
}

#[tokio::test]
async fn sab_prose_cannot_change_cleanup_replacement_or_import() {
    for status in ["Downloading", "Completed", "Failed"] {
        for message in [
            "",
            "Abgebrochen",
            "Aborted, cannot be completed was the old warning. Retry succeeded",
            "Aborted, cannot be completed",
            "Not encrypted",
        ] {
            let dir = tempdir().unwrap();
            let root = dir.path();
            let m = Mock::new(root).await;
            let clock = Arc::new(AtomicI64::new(1000));
            let mut engine = movie_engine(root, &m, &clock);
            engine.request_movie(10, "viewer").await.unwrap();
            assert_eq!(engine.tick().await.unwrap().submitted, 1);
            fs::write(root.join("done/job/River.2020.1080p.mp4"), HD).unwrap();
            *m.sab_row.lock().unwrap() = Some(json!({
                "nzo_id":"two", "status":status, "incomplete":false,
                "storage":root.join("done/job"), "fail_message":message
            }));
            let tick = if status == "Completed" {
                movie_arrival(&mut engine).await
            } else {
                engine.tick().await.unwrap()
            };
            let failed = usize::from(status == "Failed");
            assert!(tick.errors.is_empty(), "{tick:?}");
            assert_eq!(
                (tick.failed, tick.submitted),
                (failed, failed),
                "{status} {message}: {tick:?}"
            );
            assert_eq!(tick.imported, usize::from(status == "Completed"));
            assert_eq!(m.hits("del_files=1"), failed);
            assert_eq!(m.hits("mode=addurl"), 1 + failed);
            assert_eq!(m.hits("createtorrent"), 0);
            let db = engine.connection();
            assert_eq!(
                scalar::<i64>(db, "SELECT count(*) FROM acquire_blocklist"),
                failed as i64
            );
            let expected = match status {
                "Failed" => {
                    assert_eq!(
                        scalar::<String>(db, "SELECT reason FROM acquire_blocklist"),
                        "failed"
                    );
                    "failed"
                }
                "Completed" => {
                    assert_eq!(fs::read(ready_movie_path(&engine)).unwrap(), HD);
                    "completed"
                }
                _ => "downloading",
            };
            assert_eq!(
                scalar::<String>(
                    db,
                    "SELECT status FROM acquire_transfers WHERE remote_id='two'"
                ),
                expected
            );
        }
    }
}

#[tokio::test]
async fn english_subtitles_cannot_authorize_foreign_audio_on_import_or_upgrade() {
    for (ext, dub) in [
        (
            "mkv",
            include_bytes!("data/3840x1600-ger-engsub.mkv").as_slice(),
        ),
        (
            "mov",
            include_bytes!("data/3840x1600-ger-engsub.mov").as_slice(),
        ),
    ] {
        for upgrade in [false, true] {
            check_movie_language(ext, dub, upgrade, "en", false).await;
        }
    }
}

#[tokio::test]
async fn avi_metadata_on_either_side_of_movie_data_controls_publication() {
    for key in [b"IAS1", b"ILNG"] {
        for late in [false, true] {
            let dub = avi::movie(key, b"ger\0", late);
            let untagged = avi::movie(key, b"und\0", late);
            for upgrade in [false, true] {
                check_movie_language("avi", &dub, upgrade, "en", false).await;
                check_movie_language("avi", &dub, upgrade, "de", true).await;
                check_movie_language("avi", &untagged, upgrade, "en", true).await;
            }
        }
    }
}

#[tokio::test]
async fn retired_track_language_matches_the_original_on_import_and_upgrade() {
    let mut dub = include_bytes!("data/3840x1600-ger-engsub.mkv").to_vec();
    let at = dub
        .windows(7)
        .position(|s| s == b"\x22\xb5\x9c\x83ger")
        .unwrap()
        + 4;
    dub[at..at + 3].copy_from_slice(b"adp");
    for upgrade in [false, true] {
        check_movie_language("mkv", &dub, upgrade, "dz", true).await;
        check_movie_language("mkv", &dub, upgrade, "en", false).await;
    }
}

struct OriginalLanguage(&'static str);
impl Metadata for OriginalLanguage {
    fn lookup(&self, kind: MediaType, id: i64) -> BoxFuture<'_, Result<CatalogueTitle>> {
        Box::pin(async move {
            let mut entry = Catalogue.lookup(kind, id).await?;
            entry.target.original_language = Some(self.0.into());
            Ok(entry)
        })
    }
}

async fn check_movie_language(
    ext: &str,
    dub: &[u8],
    upgrade: bool,
    original: &'static str,
    accept: bool,
) {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let m = Mock::new(root).await;
    let clock = Arc::new(AtomicI64::new(1000));
    // Keep fallback feeds out of this test and inventory the actual HD
    // source before requesting the upgrade. An edited file cannot be replaced.
    let mut cfg = cinema(root, &m);
    cfg.feeds.truncate(1);
    if !upgrade {
        cfg.feeds[0].url = format!("{}/only-uhd", m.base).parse().unwrap();
    }
    let t = clock.clone();
    let mut engine = AcquireEngine::with_clock(
        Connection::open_in_memory().unwrap(),
        cfg,
        OriginalLanguage(original),
        m.clone(),
        Arc::new(move || t.load(Ordering::SeqCst)),
    )
    .unwrap()
    .with_worker_wait(IMPORT_WAIT);
    if upgrade {
        let mut hd = HD.to_vec();
        let at = hd.windows(4).rposition(|w| w == b"mdhd").unwrap() + 24;
        let code = isolang::Language::from_639_1(original).unwrap().to_639_3();
        let packed = code.bytes().fold(0u16, |n, b| (n << 5) | u16::from(b - 96));
        hd[at..at + 2].copy_from_slice(&packed.to_be_bytes());
        import_fast_movie(root, &m, &clock, &mut engine, &hd).await;
    } else {
        engine.request_movie(10, "viewer").await.unwrap();
    }
    let snapshot = |path: &Path| (fs::metadata(path).unwrap().ino(), fs::read(path).unwrap());
    let preserved = upgrade.then(|| {
        let old = ready_movie_path(&engine);
        let subtitle = old.with_extension("en.srt");
        fs::write(&subtitle, SRT).unwrap();
        let paths = [old.clone(), old.with_file_name("movie.nfo"), subtitle];
        paths.map(|path| {
            let before = snapshot(&path);
            (path, before)
        })
    });
    assert_eq!(engine.tick().await.unwrap().submitted, 1);
    fs::create_dir(root.join("done/upgrade")).unwrap();
    fs::write(
        root.join(format!("done/upgrade/River.2020.2160p.{ext}")),
        dub,
    )
    .unwrap();
    m.cloud_ready.store(true, Ordering::SeqCst);
    let mut tick = engine.tick().await.unwrap();
    for _ in 1..10 {
        if tick.failed + tick.imported + tick.upgraded != 0 {
            break;
        }
        assert!(tick.errors.is_empty(), "{tick:?}");
        tick = engine.tick().await.unwrap();
    }
    if accept {
        assert_eq!(
            (tick.failed, tick.imported, tick.upgraded),
            (0, usize::from(!upgrade), usize::from(upgrade)),
            "{tick:?}"
        );
        assert_eq!(fs::read(ready_movie_path(&engine)).unwrap(), dub);
        return;
    }
    assert_eq!(
        (tick.failed, tick.imported, tick.upgraded),
        (1, 0, 0),
        "{tick:?}"
    );
    let db = engine.connection();
    assert_eq!(
        scalar::<String>(
            db,
            "SELECT error FROM acquire_transfers WHERE remote_id='three'"
        ),
        "missing target language"
    );
    assert_eq!(
        scalar::<i64>(db, "SELECT count(*) FROM acquire_files"),
        i64::from(upgrade)
    );
    if let Some(files) = preserved {
        assert_eq!(ready_movie_path(&engine), files[0].0);
        assert!(scalar::<bool>(
            db,
            "SELECT status='ready' FROM acquire_titles"
        ));
        for (path, before) in files {
            assert_eq!(snapshot(&path), before);
        }
    }
}

#[tokio::test]
async fn mislabeled_upgrades_preserve_the_working_movie_and_sidecars() {
    for ext in ["mkv", "mp4"] {
        for size in ["1280x720", "1920x1080", "3840x1600", "3840x2160"] {
            let dir = tempdir().unwrap();
            let root = dir.path();
            let m = Mock::new(root).await;
            let clock = Arc::new(AtomicI64::new(1000));
            let mut engine = fast_movie(root, &m, &clock).await;
            let old = ready_movie_path(&engine);
            let nfo = old.with_file_name("movie.nfo");
            let subtitle = old.with_extension("en.srt");
            fs::write(&subtitle, SRT).unwrap();
            let snapshot = || {
                [&old, &nfo, &subtitle]
                    .map(|file| (fs::metadata(file).unwrap().ino(), fs::read(file).unwrap()))
            };
            let before = snapshot();
            assert_eq!(before[0].1, HD);
            assert_eq!(engine.tick().await.unwrap().submitted, 1);
            fs::create_dir(root.join("done/upgrade")).unwrap();
            let bytes = fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/data/{size}.{ext}")),
            )
            .unwrap();
            fs::write(
                root.join(format!("done/upgrade/River.2020.2160p.{ext}")),
                &bytes,
            )
            .unwrap();
            m.cloud_ready.store(true, Ordering::SeqCst);
            let mut tick = engine.tick().await.unwrap();
            for _ in 1..10 {
                if tick.failed + tick.upgraded != 0 {
                    break;
                }
                tick = engine.tick().await.unwrap();
            }
            if size.starts_with("3840") {
                assert_eq!(tick.upgraded, 1, "{size}.{ext}: {tick:?}");
                assert_eq!(fs::read(ready_movie_path(&engine)).unwrap(), bytes);
            } else {
                assert_eq!(
                    (tick.failed, tick.upgraded),
                    (1, 0),
                    "{size}.{ext}: {tick:?}"
                );
                assert_eq!(
                    scalar::<String>(
                        engine.connection(),
                        "SELECT error FROM acquire_transfers WHERE upgrade=1"
                    ),
                    "not uhd resolution"
                );
                assert_eq!(ready_movie_path(&engine), old);
                assert_eq!(snapshot(), before);
                assert!(scalar::<bool>(
                    engine.connection(),
                    "SELECT status='ready' AND upgrade_pending FROM acquire_titles"
                ));
            }
        }
    }
}

#[tokio::test]
async fn movie_upgrade_retires_old_subtitles_before_fetching_for_the_new_cut() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let m = Mock::new(root).await;
    let clock = Arc::new(AtomicI64::new(1000));
    let mut cfg = cinema(root, &m);
    cfg.subtitles = m.config(root).subtitles;
    cfg.subtitles.languages = vec!["en".into(), "de".into(), "fr".into()];
    let t = clock.clone();
    let mut engine = AcquireEngine::with_clock(
        Connection::open_in_memory().unwrap(),
        cfg,
        Catalogue,
        m.clone(),
        Arc::new(move || t.load(Ordering::SeqCst)),
    )
    .unwrap()
    .with_worker_wait(IMPORT_WAIT);
    import_fast_movie(root, &m, &clock, &mut engine, HD).await;
    let old = ready_movie_path(&engine);
    let stale = old.with_extension("en.srt");
    let legacy = old.with_extension("de.srt");
    assert!(legacy.exists());
    engine.connection().execute(
        "UPDATE acquire_subtitles SET metadata=json_remove(metadata,'$.installed') WHERE lang='de'",
        [],
    ).unwrap();
    let edited = old.with_extension("fr.srt");
    fs::write(&edited, SRT.replace("Hello", "Bonjour")).unwrap();
    let personal = old.with_extension("es.srt");
    fs::write(&personal, SRT).unwrap();
    assert_eq!(fs::read_to_string(&stale).unwrap(), SRT);
    assert_eq!(m.hits("languages=en"), 1);
    assert_eq!(engine.tick().await.unwrap().submitted, 1);
    fs::create_dir(root.join("done/upgrade")).unwrap();
    fs::write(root.join("done/upgrade/River.2020.2160p.mkv"), UHD).unwrap();
    m.cloud_ready.store(true, Ordering::SeqCst);
    m.indexed.store(false, Ordering::SeqCst);
    let swap = movie_arrival(&mut engine).await;
    assert_eq!(swap.upgraded, 0);
    assert_eq!(ready_movie_path(&engine), old.with_extension("mkv"));
    assert!(!stale.exists());
    assert!(!legacy.exists());
    assert!(fs::read_to_string(&edited).unwrap().contains("Bonjour"));
    assert_eq!(
        scalar::<i64>(
            engine.connection(),
            "SELECT count(*) FROM acquire_subtitles"
        ),
        0
    );
    assert_eq!(fs::read_to_string(personal).unwrap(), SRT);
    m.indexed.store(true, Ordering::SeqCst);
    clock.store(87400, Ordering::SeqCst);
    assert_eq!(engine.tick().await.unwrap().upgraded, 1);
    assert_eq!(m.hits("languages=en"), 2);
    assert_eq!(m.hits("languages=de"), 2);
    assert_eq!(m.hits("languages=fr"), 1);
    assert_eq!(fs::read_to_string(stale).unwrap(), SRT);
    assert!(scalar::<bool>(
        engine.connection(),
        "SELECT count(*)=3 FROM acquire_subtitles WHERE status='ready'
         AND path=(SELECT path FROM acquire_files) AND json_extract(metadata,'$.release') LIKE '%2160p%'"
    ));
}

#[tokio::test]
async fn movie_upgrade_expires_while_stalled_even_during_backoff() {
    let dir = tempdir().unwrap();
    let m = Mock::new(dir.path()).await;
    let clock = Arc::new(AtomicI64::new(1000));
    let mut engine = fast_movie(dir.path(), &m, &clock).await;
    let old = ready_movie_path(&engine);
    assert_eq!(engine.tick().await.unwrap().submitted, 1);
    clock.store(87399, Ordering::SeqCst);
    engine.tick().await.unwrap();
    assert!(scalar::<bool>(
        engine.connection(),
        "SELECT status='stalled' AND retry_at>87400 FROM acquire_transfers WHERE upgrade=1"
    ));
    clock.store(87400, Ordering::SeqCst);
    let expired = engine.tick().await.unwrap();
    assert!(expired.errors.is_empty(), "{expired:?}");
    assert_eq!((expired.submitted, expired.upgraded), (0, 0));
    assert_eq!(m.hits("name=delete&value=three&del_files=1"), 1);
    let db = engine.connection();
    assert!(scalar::<bool>(
        db,
        "SELECT status='ready' AND NOT upgrade_pending FROM acquire_titles"
    ));
    assert!(scalar::<bool>(
        db,
        "SELECT status='cancelled' AND NOT cleanup FROM acquire_transfers WHERE upgrade=1"
    ));
    assert_eq!(
        scalar::<i64>(db, "SELECT count(*) FROM acquire_reservations"),
        0
    );
    assert_eq!(
        scalar::<i64>(
            db,
            "SELECT count(*) FROM acquire_meta WHERE key LIKE 'upgrade_%'"
        ),
        0
    );
    assert_eq!(ready_movie_path(&engine), old);
    assert_eq!(fs::read(old).unwrap(), HD);
}

#[tokio::test]
async fn fast_movie_stays_ready_across_a_restart_and_a_long_playback_hold() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let m = Mock::new(root).await;
    let clock = Arc::new(AtomicI64::new(1000));
    let mut engine = fast_movie(root, &m, &clock).await;
    let old = ready_movie_path(&engine);
    m.free.store(140, Ordering::SeqCst);
    assert_eq!(engine.tick().await.unwrap().submitted, 0);
    assert_eq!(
        scalar::<String>(
            engine.connection(),
            "SELECT value FROM acquire_meta WHERE key='paused'"
        ),
        "1"
    );
    // The drive has resumed but two copies of the release would cross 80%.
    m.free.store(215, Ordering::SeqCst);
    for at in [1002, 1302] {
        clock.store(at, Ordering::SeqCst);
        let deferred = engine.tick().await.unwrap();
        assert_eq!(deferred.submitted, 0);
        assert!(deferred.errors.is_empty(), "{deferred:?}");
        assert!(scalar::<bool>(
            engine.connection(),
            "SELECT upgrade_pending FROM acquire_titles"
        ));
    }
    m.free.store(500, Ordering::SeqCst);
    clock.store(1602, Ordering::SeqCst);
    let start = engine.tick().await.unwrap();
    assert_eq!((start.submitted, start.imported), (1, 0), "{start:?}");
    assert!(scalar::<bool>(
        engine.connection(),
        "SELECT backend='sabnzbd' AND release_title LIKE '%2160p%' FROM acquire_transfers WHERE upgrade=1"
    ));
    fs::create_dir(root.join("done/upgrade")).unwrap();
    let source = root.join("done/upgrade/River.2020.2160p.mkv");
    fs::write(&source, UHD).unwrap();
    m.cloud_ready.store(true, Ordering::SeqCst);
    m.streaming.store(true, Ordering::SeqCst);
    for now in [1603, 2604, 87400] {
        clock.store(now, Ordering::SeqCst);
        let hold = movie_arrival(&mut engine).await;
        assert_eq!(
            (hold.imported, hold.upgraded, hold.submitted),
            (0, 0, 0),
            "{hold:?}"
        );
        assert_eq!(
            scalar::<String>(
                engine.connection(),
                "SELECT status FROM acquire_transfers WHERE upgrade=1"
            ),
            "holding"
        );
        assert_eq!(fs::read(&old).unwrap(), HD);
        assert!(!old.with_extension("mkv").exists());
        drop(engine);
        engine = movie_engine(root, &m, &clock);
    }
    m.streaming.store(false, Ordering::SeqCst);
    let swap = engine.tick().await.unwrap();
    assert_eq!(
        (swap.imported, swap.upgraded, swap.submitted),
        (0, 1, 0),
        "{swap:?}"
    );
    assert_eq!(m.hits("refresh"), 2);
    assert!(!old.exists());
    let new = old.with_extension("mkv");
    assert_eq!(fs::read(&new).unwrap(), UHD);
    assert!(scalar::<bool>(
        engine.connection(),
        "SELECT status='ready' AND NOT upgrade_pending AND created_at=1000 AND requested_by='viewer' FROM acquire_titles"
    ));
    assert_eq!(
        scalar::<String>(engine.connection(), "SELECT path FROM acquire_files"),
        new.to_str().unwrap()
    );
    assert_eq!(
        scalar::<i64>(engine.connection(), "SELECT size_bytes FROM acquire_files"),
        UHD.len() as i64
    );
    assert_eq!(engine.tick().await.unwrap().imported, 0);
    assert!(!source.exists());
    assert_eq!(fs::read_dir(new.parent().unwrap()).unwrap().count(), 2);
    assert_eq!(
        scalar::<i64>(
            engine.connection(),
            "SELECT count(*) FROM acquire_reservations"
        ),
        0
    );
}

#[tokio::test]
async fn movie_upgrade_stops_on_removal_cancel_eviction_deadline_or_exhaustion() {
    for case in ["remove", "cancel", "evict", "expire", "exhaust"] {
        let dir = tempdir().unwrap();
        let m = Mock::new(dir.path()).await;
        let clock = Arc::new(AtomicI64::new(1000));
        let mut engine = fast_movie(dir.path(), &m, &clock).await;
        if case == "expire" {
            clock.store(87400, Ordering::SeqCst);
        } else if case == "exhaust" {
            let feeds = FeedSet::new(&cinema(dir.path(), &m).feeds, Arc::new(|| 1001)).unwrap();
            let answer = feeds
                .search_movie(&MovieQuery {
                    title: "River".into(),
                    year: Some(2020),
                    ..Default::default()
                })
                .await;
            for r in answer.releases.iter().filter(|r| r.title.contains("2160p")) {
                engine
                    .connection()
                    .execute(
                        "INSERT INTO acquire_blocklist VALUES(?,'movie',10,'failed',1001)",
                        [r.key()],
                    )
                    .unwrap();
            }
            assert_eq!(engine.tick().await.unwrap().submitted, 0);
            clock.store(1301, Ordering::SeqCst);
        } else {
            assert_eq!(engine.tick().await.unwrap().submitted, 1);
            match case {
                "cancel" => engine.cancel(MediaType::Movie, 10).unwrap(),
                "remove" => engine.remove_title(MediaType::Movie, 10).unwrap(),
                _ => engine
                    .connection()
                    .execute_batch("UPDATE acquire_titles SET status='evicted'")
                    .unwrap(),
            }
            assert_eq!(
                scalar::<String>(
                    engine.connection(),
                    "SELECT status FROM acquire_transfers WHERE upgrade=1"
                ),
                "stopping"
            );
        }
        assert_eq!(engine.tick().await.unwrap().submitted, 0);
        let db = engine.connection();
        assert!(
            !scalar::<bool>(db, "SELECT upgrade_pending FROM acquire_titles"),
            "{case}"
        );
        assert_eq!(
            scalar::<i64>(
                db,
                "SELECT count(*) FROM acquire_meta WHERE key LIKE 'upgrade_%'"
            ),
            0
        );
        assert_eq!(
            scalar::<i64>(db, "SELECT count(*) FROM acquire_reservations"),
            0
        );
        if matches!(case, "expire" | "exhaust") {
            assert_eq!(
                scalar::<String>(db, "SELECT status FROM acquire_titles"),
                "ready"
            );
            assert_eq!(m.hits("mode=addurl"), 1);
        } else {
            assert_eq!(
                scalar::<String>(db, "SELECT status FROM acquire_transfers WHERE upgrade=1"),
                "cancelled"
            );
        }
    }
}

#[tokio::test]
async fn cache_outage_keeps_the_usable_movie_and_reports_the_error() {
    let dir = tempdir().unwrap();
    let m = Mock::new(dir.path()).await;
    m.fail_cache.store(true, Ordering::SeqCst);
    let mut engine = movie_engine(dir.path(), &m, &Arc::new(AtomicI64::new(1000)));
    engine.request_movie(10, "viewer").await.unwrap();
    let r = engine.tick().await.unwrap();
    assert!(matches!(
        r.errors.as_slice(),
        [strimi_acquire::Error::Status {
            service: "TorBox",
            status: 503
        }]
    ));
    assert_eq!(r.submitted, 1);
    assert_eq!(m.hits("mode=addurl"), 1);
    assert_eq!(m.hits("createtorrent"), 0);
    assert!(scalar::<bool>(
        engine.connection(),
        "SELECT upgrade_pending FROM acquire_titles"
    ));
}

#[tokio::test]
async fn only_a_known_small_copy_with_a_uhd_alternative_is_a_fast_start() {
    for (path, quality) in [
        ("large", "2160p"),
        ("unknown", "2160p"),
        ("only-uhd", "2160p"),
        ("only-hd", "1080p"),
    ] {
        let dir = tempdir().unwrap();
        let m = Mock::new(dir.path()).await;
        let mut cfg = cinema(dir.path(), &m);
        cfg.feeds.truncate(1);
        cfg.feeds[0].url = format!("{}/{path}", m.base).parse().unwrap();
        let mut engine = AcquireEngine::new(
            Connection::open_in_memory().unwrap(),
            cfg,
            Catalogue,
            m.clone(),
        )
        .unwrap();
        engine.request_movie(10, "viewer").await.unwrap();
        let report = engine.tick().await.unwrap();
        assert_eq!(report.submitted, 1, "{path}: {report:?}");
        assert!(!scalar::<bool>(
            engine.connection(),
            "SELECT upgrade_pending FROM acquire_titles"
        ));
        assert!(
            scalar::<String>(
                engine.connection(),
                "SELECT release_title FROM acquire_transfers"
            )
            .contains(quality)
        );
    }
}

#[tokio::test]
async fn an_unrelated_copy_cannot_be_replaced_after_a_hold() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let m = Mock::new(root).await;
    let clock = Arc::new(AtomicI64::new(1000));
    let mut engine = fast_movie(root, &m, &clock).await;
    let old = ready_movie_path(&engine);
    assert_eq!(engine.tick().await.unwrap().submitted, 1);
    fs::create_dir(root.join("done/upgrade")).unwrap();
    fs::write(root.join("done/upgrade/River.2020.2160p.mkv"), UHD).unwrap();
    m.cloud_ready.store(true, Ordering::SeqCst);
    m.streaming.store(true, Ordering::SeqCst);
    engine.tick().await.unwrap();
    assert_eq!(
        scalar::<String>(
            engine.connection(),
            "SELECT status FROM acquire_transfers WHERE upgrade=1"
        ),
        "holding"
    );
    fs::write(&old, "replacement from outside").unwrap();
    m.streaming.store(false, Ordering::SeqCst);
    let rejected = engine.tick().await.unwrap();
    assert_eq!(rejected.failed, 1, "{rejected:?}");
    assert_eq!(fs::read(&old).unwrap(), b"replacement from outside");
    assert!(!old.with_extension("mkv").exists());
    assert_eq!(
        scalar::<String>(engine.connection(), "SELECT status FROM acquire_titles"),
        "ready"
    );
}
