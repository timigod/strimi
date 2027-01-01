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
        atomic::{AtomicUsize, Ordering},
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
    let broken = Arc::new(AtomicUsize::new(0));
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
        let case = fail.load(Ordering::SeqCst);
        let bad = case >= 2;
        async move {
            match (uri.path(), mode.as_str()) {
                ("/api", "queue") => {
                    json!({"queue":{"noofslots":0,"total":1,"noofslots_total":1,"slots":[]}})
                        .to_string()
                }
                ("/api", "history") => {
                    let mut data: Value = serde_json::from_str(include_str!(
                        "../../strimi-acquire/tests/wire/sab-history.json"
                    ))
                    .unwrap();
                    let skip: usize = if case == 2 { 0 } else { start.parse().unwrap() };
                    if case != 2 {
                        let key = if case == 1 {
                            "noofslots_total"
                        } else {
                            "total"
                        };
                        data["history"]["noofslots"] = json!(10);
                        data["history"][key] = json!(if bad && skip > 0 { 19 } else { 20 });
                    }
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
    // Two explicit total spellings, a repeated page and a shrinking total.
    for case in 0..4 {
        let bad = case >= 2;
        broken.store(case, Ordering::SeqCst);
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
        if bad {
            for check in checks.iter().filter(|c| c["ok"] == false) {
                assert_eq!(check["reason"], "incomplete_listing", "{check}");
            }
        }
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
async fn titles_follow_server_page_caps_past_one_hundred_pages() {
    for (total, cap) in [(1537, 500), (2000, 20), (2001, 20), (50001, 500)] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let app = Router::new().fallback(move |uri: Uri| async move {
            let q: HashMap<_, _> = url::form_urlencoded::parse(uri.query().unwrap().as_bytes())
                .into_owned()
                .collect();
            assert_eq!(q["userId"], "viewer-test");
            let start: usize = q["startIndex"].parse().unwrap();
            let rows = (start..total)
                .take(cap)
                .map(|i| json!({"Id":i.to_string(),"Type":"Movie","Name":"Test"}))
                .collect::<Vec<_>>();
            json!({"StartIndex":start,"TotalRecordCount":total,"Items":rows}).to_string()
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
        assert_eq!(list.len(), total);
        assert_eq!(list[total - 1].id, (total - 1).to_string());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_uses_configured_catalog_and_only_safe_reasons() {
    use axum::http::StatusCode;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let app = Router::new().fallback(move |method: Method, uri: Uri| {
        assert_eq!(method, Method::GET);
        seen.lock().unwrap().push(uri.path().to_owned());
        async move {
            match uri.path() {
                "/ok/api/v1/search" => (
                    StatusCode::OK,
                    json!({"results":[{"mediaType":"movie","id":603,"title":"The Matrix"}]})
                        .to_string(),
                ),
                "/search/multi" => (
                    StatusCode::OK,
                    json!({"results":[{"media_type":"movie","id":603,"title":"The Matrix"}]})
                        .to_string(),
                ),
                "/bad/api/v1/search" => (StatusCode::UNAUTHORIZED, "private-marker".into()),
                _ => (StatusCode::SERVICE_UNAVAILABLE, "private-marker".into()),
            }
        }
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    for (route, both, direct, reason) in [
        ("ok", false, false, None),
        ("bad", false, false, Some("auth_failed")),
        ("offline", true, false, Some("http_503")),
        ("offline", true, true, None),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_strimi-server"));
        command
            .env_clear()
            .args(["probe", "--json"])
            .env("STRIMI_DATA_DIR", dir.path().join("missing"))
            .env("STRIMI_REQUESTS_URL", format!("{base}/{route}/"))
            .env("STRIMI_REQUESTS_API_KEY", "private-marker");
        if both {
            command
                .env("STRIMI_TMDB_URL", &base)
                .env("STRIMI_TMDB_API_KEY", "private-marker")
                .env("STRIMI_CATALOG_PREFER_TMDB", if direct { "1" } else { "0" });
        }
        let output = command.output().unwrap();
        for data in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(data);
            assert!(!text.contains("private-marker") && !text.contains(&base));
        }
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.success(), reason.is_none(), "{result}");
        assert_eq!(result["checks"][0]["reason"], json!(reason));
        assert_eq!(
            result["checks"][0]["name"],
            if direct {
                "TMDB search"
            } else {
                "Seerr search"
            }
        );
        let path = if direct {
            "/search/multi".into()
        } else {
            format!("/{route}/api/v1/search")
        };
        assert_eq!(std::mem::take(&mut *calls.lock().unwrap()), [path]);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}

#[tokio::test]
async fn pagination_rejects_duplicate_drift_and_no_progress() {
    for second in [
        json!({"TotalRecordCount":2,"Items":[{"Id":"first","Type":"Movie"}]}),
        json!({"TotalRecordCount":3,"Items":[{"Id":"second","Type":"Movie"}]}),
        json!({"TotalRecordCount":2,"Items":[]}),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let app = Router::new().fallback(move |uri: Uri| {
            let second = second.clone();
            async move {
                if uri.query().unwrap().contains("startIndex=0") {
                    json!({"TotalRecordCount":2,"Items":[{"Id":"first","Type":"Movie"}]})
                        .to_string()
                } else {
                    second.to_string()
                }
            }
        });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let up = Upstream::new(UpstreamConfig {
            base: base.parse().unwrap(),
            token: "test".into(),
            user_id: None,
        })
        .unwrap();
        let viewer = Viewer {
            user_id: None,
            device_id: "test".into(),
        };
        assert!(up.items(&viewer).await.is_err());
    }
}

#[test]
fn invalid_configuration_is_private_read_only_and_distinct_from_no_services() {
    let dir = tempfile::tempdir().unwrap();
    let marker = "private-fixture-value";
    for input in [
        Some(("STRIMI_ACQUIRE_CONFIG_JSON", format!("{{{marker}"))),
        Some((
            "STRIMI_ACQUIRE_CONFIG_JSON",
            json!({"roots":{"tv_dir":marker}}).to_string(),
        )),
        Some((
            "STRIMI_ACQUIRE_CONFIG",
            dir.path().join(marker).display().to_string(),
        )),
        Some(("STRIMI_MEDIA_UPSTREAM_URL", marker.to_owned())),
        None,
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_strimi-server"));
        command
            .env_clear()
            .current_dir(dir.path())
            .args(["probe", "--json"])
            .env("STRIMI_DATA_DIR", dir.path().join("missing"));
        let mut checks = json!([]);
        if let Some((key, value)) = input {
            command.env(key, value);
            checks = json!([{"name":"configuration","ok":false,"reason":"invalid_config"}]);
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains(marker) && !stderr.contains(dir.path().to_str().unwrap()));
        assert_eq!(
            stderr
                .lines()
                .any(|line| line == "probe failed: configuration: invalid_config"),
            checks != json!([])
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            json!({"ok":false,"checks":checks})
        );
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ratings_probe_checks_the_empty_batch_without_disclosing_the_service() {
    use axum::{
        Json,
        http::{HeaderMap, StatusCode},
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(
        |method: Method, uri: Uri, headers: HeaderMap, Json(body): Json<Value>| async move {
            assert_eq!(method, Method::POST);
            assert_eq!(headers["x-strimi-bridge-secret"], "private-marker");
            assert_eq!(body, json!({"items":[],"budgetMs":2000}));
            match uri.path() {
                "/ok/internal/ratings/batch" => (
                    StatusCode::OK,
                    r#"{"complete":true,"degraded":false,"inFlight":false,"ratings":{}}"#,
                ),
                "/minimal/internal/ratings/batch" => (StatusCode::OK, r#"{"ratings":{}}"#),
                "/legacy/internal/ratings/batch" => {
                    (StatusCode::OK, r#"{"ratings":{},"inFlight":0}"#)
                }
                "/accepted/internal/ratings/batch" => (StatusCode::ACCEPTED, r#"{"ratings":{}}"#),
                "/complete/internal/ratings/batch" => {
                    (StatusCode::OK, r#"{"ratings":{},"complete":"wrong"}"#)
                }
                "/pending/internal/ratings/batch" => {
                    (StatusCode::OK, r#"{"ratings":{},"inFlight":{}}"#)
                }
                "/negative/internal/ratings/batch" => {
                    (StatusCode::OK, r#"{"ratings":{},"inFlight":-1}"#)
                }
                "/degraded/internal/ratings/batch" => {
                    (StatusCode::OK, r#"{"ratings":{},"degraded":17}"#)
                }
                "/array/internal/ratings/batch" => (StatusCode::OK, r#"{"ratings":[]}"#),
                "/badrow/internal/ratings/batch" => {
                    (StatusCode::OK, r#"{"ratings":{"bad":"not a score"}}"#)
                }
                "/unexpected/internal/ratings/batch" => (
                    StatusCode::OK,
                    r#"{"ratings":{"movie:603":{"score":null}}}"#,
                ),
                "/null/internal/ratings/batch" => {
                    (StatusCode::OK, r#"{"ratings":{},"complete":null}"#)
                }
                "/bad/internal/ratings/batch" => (StatusCode::OK, "private-marker"),
                "/shape/internal/ratings/batch" => (StatusCode::OK, "{}"),
                "/slow/internal/ratings/batch" => {
                    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                    (StatusCode::OK, r#"{"ratings":{}}"#)
                }
                _ => (StatusCode::BAD_GATEWAY, "private-marker"),
            }
        },
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    for (route, reason) in [
        ("ok", None),
        ("minimal", None),
        ("legacy", None),
        ("accepted", Some("http_202")),
        ("complete", Some("invalid_response")),
        ("pending", Some("invalid_response")),
        ("negative", Some("invalid_response")),
        ("degraded", Some("invalid_response")),
        ("array", Some("invalid_response")),
        ("badrow", Some("invalid_response")),
        ("unexpected", Some("invalid_response")),
        ("null", Some("invalid_response")),
        ("bad", Some("invalid_response")),
        ("shape", Some("invalid_response")),
        ("failed", Some("http_502")),
        ("slow", Some("no_response")),
        ("gone", Some("no_response")),
    ] {
        if route == "gone" {
            server.abort();
        }
        let output = Command::new(env!("CARGO_BIN_EXE_strimi-server"))
            .env_clear()
            .args(["probe", "--json"])
            .env("STRIMI_RATINGS_BRIDGE_URL", format!("{base}/{route}/"))
            .env("STRIMI_BRIDGE_SECRET", "private-marker")
            .output()
            .unwrap();
        for bytes in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(bytes);
            assert!(!text.contains("private-marker") && !text.contains(&base));
        }
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            output.status.success(),
            reason.is_none(),
            "{route}: {report}"
        );
        assert_eq!(report["checks"][0]["name"], "Ratings bridge");
        assert_eq!(report["checks"][0]["reason"], json!(reason));
    }
}

#[test]
fn acquisition_help_and_diagnostics_only_expose_field_names() {
    let run = |args: &[&str], settings: Option<&str>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_strimi-server"));
        cmd.env_clear().args(args);
        if let Some(text) = settings {
            cmd.env("STRIMI_ACQUIRE_CONFIG_JSON", text);
        }
        let result = cmd.output().unwrap();
        let output = format!(
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(
            !output.contains("internal:")
                && !output.contains("password.password")
                && !output.contains("private-value")
                && !output.contains("https://")
        );
        (result.status.success(), output)
    };
    for args in [
        &["--help"][..],
        &["acquire", "--help"],
        &["acquire", "status", "--help"],
    ] {
        let (success, help) = run(args, None);
        assert!(success);
        for field in [
            "STRIMI_ACQUIRE_CONFIG",
            "STRIMI_ACQUIRE_CONFIG_JSON",
            "roots",
            "movies_dir",
            "tv_dir",
            "staging_dir",
            "complete_dir",
            "download_dir",
        ] {
            assert!(help.contains(field), "{field}");
        }
    }
    let status = ["acquire", "status"];
    let (ok, off) = run(&status, None);
    assert!(!ok && off.contains("Acquisition is off") && off.contains("STRIMI_ACQUIRE_CONFIG"));
    let roots = json!({"movies_dir":"/movies","tv_dir":"/tv","staging_dir":"/stage"});
    for (input, field) in [
        ("{".into(), "line 1"),
        (r#"{"roots":{"movies_dir":"private-value","tv_dir": } }"#.into(), "roots.tv_dir"),
        ("{}".into(), "roots"),
        (r#"{"roots":{"movies_dir":"/private"}}"#.into(), "roots.tv_dir"),
        (r#"{"roots":{"movies_dir":"/private","tv_dir":"/tv"}}"#.into(), "roots.staging_dir"),
        (json!({"roots":roots,"password":"private-value"}).to_string(), "password"),
        (json!({"roots":roots,"feeds":[{"id":"private-value","protocol":"private-value"}]}).to_string(), "feeds[0].protocol"),
        (json!({"roots":roots,"sabnzbd":{"api_key":"private-value","url":"https://private-value"}}).to_string(), "sabnzbd.complete_dir"),
        (json!({"roots":roots,"debrid":{"url":"https://private-value","api_key":123}}).to_string(), "debrid.api_key"),
        (json!({"roots":roots,"subtitles":{"languages":["private-value"]}}).to_string(), "subtitles.languages[0]"),
        (json!({"roots":{"movies_dir":"private-value","tv_dir":"/tv","staging_dir":"/stage"}}).to_string(), "roots.movies_dir"),
        (format!("{} private", json!({"roots":roots})), "invalid JSON"),
    ] {
        let (ok, output) = run(&status, Some(&input));
        assert!(!ok && output.contains(field), "{field}: {output}");
    }
}
