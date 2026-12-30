use axum::{
    Router,
    http::{Method, Uri},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use strimi_server::{
    config::UpstreamConfig,
    upstream::{Upstream, Viewer},
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_exercises_get_contracts_without_opening_data_or_printing_inputs() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(vec![]));
    let seen = requests.clone();
    let broken = Arc::new(AtomicBool::new(false));
    let fail = broken.clone();
    let app = Router::new().fallback(move |method: Method, uri: Uri| {
        let q: HashMap<_, _> =
            url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
                .into_owned()
                .collect();
        let mode = q.get("mode").or(q.get("t")).cloned().unwrap_or_default();
        let read = method == Method::GET && !q.contains_key("name");
        let start = q
            .get("startIndex")
            .or(q.get("start"))
            .cloned()
            .unwrap_or_default();
        seen.lock()
            .unwrap()
            .push((read, uri.path().to_owned(), mode.clone(), start.clone()));
        let bad = fail.load(Ordering::SeqCst);
        async move {
            match (uri.path(), mode.as_str()) {
                ("/api", "queue") => json!({"queue":{"noofslots":0,"slots":[]}}).to_string(),
                ("/api", "history") => {
                    let mut data: Value = serde_json::from_str(include_str!(
                        "../../strimi-acquire/tests/wire/sab-history.json"
                    ))
                    .unwrap();
                    let skip = if bad { 0 } else { start.parse().unwrap() };
                    data["history"]["slots"] =
                        json!(&data["history"]["slots"].as_array().unwrap()[skip..skip + 10]);
                    data.to_string()
                }
                ("/torrents/mylist", "") => {
                    include_str!("../../strimi-acquire/tests/wire/torbox-mylist.json").into()
                }
                ("/feed", "caps") => {
                    include_str!("../../strimi-acquire/tests/wire/nzbgeek-caps.xml").into()
                }
                ("/Users", "") => json!([{"Id":"viewer-test"}]).to_string(),
                ("/Items", "") if start == "0" || bad => {
                    include_str!("../../strimi-acquire/tests/wire/jellyfin-0.json").into()
                }
                ("/Items", "") if start == "2" => {
                    include_str!("../../strimi-acquire/tests/wire/jellyfin-2.json").into()
                }
                ("/search/multi", "") => {
                    json!({"results":[{"media_type":"movie","id":603,"title":"The Matrix"}]})
                        .to_string()
                }
                _ => String::new(),
            }
        }
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let marker = "private-fixture-value";
    let cfg = json!({
        "roots":{"movies_dir":root.join("movies"),"tv_dir":root.join("tv"),"staging_dir":root.join("stage")},
        "sabnzbd":{"url":base,"api_key":marker,"complete_dir":root.join("done")},
        "debrid":{"provider":"torbox","url":base,"api_key":marker,"download_dir":root.join("cloud")},
        "feeds":[{"id":marker,"name":marker,"protocol":"newznab","url":format!("{base}/feed"),"api_key":marker}]
    });
    let mut unsafe_cfg = cfg.clone();
    unsafe_cfg["sabnzbd"]["url"] = json!(format!("{base}/api?mode=history&name=delete&value=all"));
    let output = Command::new(env!("CARGO_BIN_EXE_strimi-server"))
        .env_clear()
        .arg("probe")
        .env("STRIMI_DATA_DIR", root.join("missing"))
        .env("STRIMI_ACQUIRE_CONFIG_JSON", unsafe_cfg.to_string())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["ok"],
        false
    );
    assert!(requests.lock().unwrap().is_empty());
    for bad in [false, true] {
        broken.store(bad, Ordering::SeqCst);
        let output = Command::new(env!("CARGO_BIN_EXE_strimi-server"))
            .env_clear()
            .args(["probe", "--json"])
            .env("STRIMI_DATA_DIR", root.join("missing"))
            .env("STRIMI_ACQUIRE_CONFIG_JSON", cfg.to_string())
            .env("STRIMI_MEDIA_UPSTREAM_URL", &base)
            .env("STRIMI_MEDIA_UPSTREAM_TOKEN", marker)
            .env("STRIMI_TMDB_URL", &base)
            .env("STRIMI_TMDB_API_KEY", marker)
            .output()
            .unwrap();
        for data in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(data);
            assert!(!text.contains(marker) && !text.contains(&base) && !text.contains("Archive"));
        }
        assert_eq!(root.read_dir().unwrap().count(), 0);
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["ok"], !bad, "{result}");
        assert_eq!(output.status.success(), !bad);
        let checks = result["checks"].as_array().unwrap();
        assert_eq!(checks.len(), 7);
        assert_eq!(
            checks.iter().filter(|c| c["ok"] == false).count(),
            if bad { 2 } else { 0 }
        );
        let log = std::mem::take(&mut *requests.lock().unwrap());
        assert!(log.iter().all(|(read, _, _, _)| *read));
        assert_eq!(log.len(), 9);
        assert!(
            log.iter()
                .any(|(_, _, mode, start)| mode == "history" && start == "10")
        );
        assert!(
            log.iter()
                .any(|(_, path, _, start)| path == "/Items" && start == "2")
        );
    }
}

#[tokio::test]
async fn titles_pass_the_first_five_hundred_without_losing_the_viewer() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let app = Router::new().fallback(|uri: Uri| async move {
        let q: HashMap<_, _> = url::form_urlencoded::parse(uri.query().unwrap().as_bytes())
            .into_owned()
            .collect();
        assert_eq!(q["userId"], "viewer-test");
        let start: usize = q["startIndex"].parse().unwrap();
        let rows = (start..1537)
            .take(500)
            .map(|i| json!({"Id":i.to_string(),"Type":"Movie","Name":"Test"}))
            .collect::<Vec<_>>();
        json!({"StartIndex":start,"TotalRecordCount":1537,"Items":rows}).to_string()
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let up = Upstream::new(UpstreamConfig {
        base: base.parse().unwrap(),
        token: "test".into(),
        user_id: None,
    })
    .unwrap();
    let list = up
        .items(&Viewer {
            user_id: Some("viewer-test".into()),
            device_id: "test".into(),
        })
        .await
        .unwrap();
    assert_eq!(list.len(), 1537);
    assert_eq!(list[1536].id, "1536");
}
