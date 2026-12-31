use axum::{Router, http::Uri};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
    },
};
use strimi_acquire::{
    feeds::{FeedSet, MovieQuery, TvQuery},
    transfers::{Priority, SabnzbdClient, TorBoxClient, TransferStatus},
    types::ProviderIds,
};

type Query = HashMap<String, String>;
async fn serve(answer: impl Fn(&str, Query) -> String + Send + Sync + 'static) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let answer = Arc::new(answer);
    let app = Router::new().fallback(move |uri: Uri| {
        let q = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
            .into_owned()
            .collect();
        let result = answer(uri.path(), q);
        async move { result }
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

#[tokio::test]
async fn add_refusals_do_not_classify_releases_by_diagnostic_text() {
    let base = serve(|_, q| {
        assert_eq!(q["mode"], "addurl");
        json!({"status":false, "error":q["nzbname"]}).to_string()
    })
    .await;
    let client = SabnzbdClient::new(
        serde_json::from_value(json!({"url":base,"api_key":"test","complete_dir":"/done"}))
            .unwrap(),
    )
    .unwrap();
    for message in [
        "Invalid NZB file",
        "Invalid URL",
        "Empty NZB",
        "Abgebrochen",
        "",
    ] {
        let result = client
            .add_url("file", message, "movie", Priority::Normal)
            .await;
        assert!(
            matches!(result, Err(strimi_acquire::Error::Refused { detail, .. }) if detail == "command failed")
        );
    }
}

#[tokio::test]
async fn mixed_history_keeps_coverage_but_never_discards_an_owned_error() {
    let base = serve(|path, q| {
        assert_eq!(q["mode"], "history");
        let mut history: Value =
            serde_json::from_str(include_str!("wire/sab-history.json")).unwrap();
        let rows = history["history"]["slots"].as_array_mut().unwrap();
        rows[10]["storage"] = Value::Null;
        if path == "/correlated/api" {
            rows[10]["name"] = json!("strimi-test Film");
        }
        let failed: Value = serde_json::from_str(include_str!("wire/sab-failed.json")).unwrap();
        rows[19] = failed["history"]["slots"][0].clone();
        rows[19]["incomplete"] = json!(true);
        rows[18] = rows[19].clone();
        rows[18]["nzo_id"] = json!("translated");
        rows[18]["fail_message"] = json!("Abgebrochen - https://sabnzbd.org/not-complete");
        rows[17] = rows[19].clone();
        rows[17]["incomplete"] = json!(false);
        rows[17]["nzo_id"] = json!("generic");
        rows[17]["fail_message"] = json!("disk full");
        if q["limit"] == "0" {
            return include_str!("wire/sab-limit-zero.json").into();
        }
        let start = q["start"].parse::<usize>().unwrap();
        *rows = rows.iter().skip(start).take(10).cloned().collect();
        history.to_string()
    })
    .await;
    let client = |prefix: &str| {
        SabnzbdClient::new(
            serde_json::from_value(
                json!({"url":format!("{base}{prefix}"),"api_key":"test","complete_dir":"/done"}),
            )
            .unwrap(),
        )
        .unwrap()
    };
    let cap: Value = reqwest::get(format!("{base}/api?mode=history&limit=0"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cap["history"]["slots"].as_array().unwrap().len(), 10);
    assert_eq!(cap["history"]["noofslots"], 20);
    let rows = client("").history().await.unwrap();
    assert_eq!(rows.len(), 19);
    assert!(matches!(rows[0].status, TransferStatus::Completed { .. }));
    assert!(matches!(
        rows[16].status,
        TransferStatus::Failed {
            incomplete: false,
            ..
        }
    ));
    for r in &rows[17..] {
        assert!(matches!(
            r.status,
            TransferStatus::Failed {
                incomplete: true,
                ..
            }
        ));
    }
    assert!(
        client("")
            .history_for(&BTreeSet::from(["SABnzbd_nzo_test10".into()]))
            .await
            .is_err()
    );
    assert!(client("/correlated").history().await.is_err());
}

#[tokio::test]
async fn cloud_list_and_object_cache_are_decoded() {
    let base = serve(|path, _| {
        match path {
            "/torrents/mylist" => include_str!("wire/torbox-mylist.json"),
            "/torrents/checkcached" => include_str!("wire/torbox-checkcached.json"),
            _ => panic!(),
        }
        .into()
    })
    .await;
    let client = TorBoxClient::new(
        serde_json::from_value(
            json!({"provider":"torbox","url":base,"api_key":"test","download_dir":"/cloud"}),
        )
        .unwrap(),
    )
    .unwrap();
    let rows = client.list_transfers().await.unwrap();
    assert_eq!(rows[0].status, TransferStatus::Queued);
    assert!(matches!(
        rows[1].status,
        TransferStatus::Failed {
            incomplete: true,
            ..
        }
    ));
    assert_eq!(rows[2].files.len(), 2);
    let hash = String::from("0123456789abcdef0123456789abcdef01234567");
    assert!(
        client
            .check_cached(std::slice::from_ref(&hash))
            .await
            .unwrap()
            .contains(&hash)
    );
}

#[tokio::test]
async fn independent_caps_fallback_and_expiration_even_for_a_lead_episode() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let calls = log.clone();
    let base = serve(move |path, q| {
        calls.lock().unwrap().push((path.to_string(), q.clone()));
        match (path, q["t"].as_str()) {
            ("/nzbgeek", "caps") => include_str!("wire/nzbgeek-caps.xml"),
            ("/nyaa", "caps") => include_str!("wire/nyaa-caps.xml"),
            ("/knaben", "caps") => include_str!("wire/knaben-caps.xml"),
            ("/yts", "caps") => include_str!("wire/yts-caps.xml"),
            (_, "caps") => "unavailable",
            ("/nzbgeek", "tvsearch") => include_str!("wire/nzbgeek.xml"),
            ("/nyaa", "tvsearch") => include_str!("wire/nyaa.xml"),
            ("/knaben", "tvsearch") => include_str!("wire/knaben.xml"),
            // A hit on another feed must not suppress the YTS text retry.
            ("/knaben", "movie") | ("/yts", "movie") if q.contains_key("q") => {
                include_str!("wire/yts.xml")
            }
            _ => "<rss><channel/></rss>",
        }
        .into()
    })
    .await;
    let time = Arc::new(AtomicI64::new(1));
    let clock = time.clone();
    let configs = ["nzbgeek", "nyaa", "knaben", "yts", "unknown"].map(|name| {
        let protocol = if name == "nzbgeek" {
            "newznab"
        } else {
            "torznab"
        };
        serde_json::from_value(json!({
            "id":name, "name":name, "protocol":protocol, "url":format!("{base}/{name}")
        }))
        .unwrap()
    });
    let feeds = FeedSet::new(&configs, Arc::new(move || clock.load(Ordering::Relaxed))).unwrap();
    let tv = TvQuery {
        ids: ProviderIds {
            tvdb: Some(267440),
            tmdb: Some(1429),
            imdb: Some("tt2560140".into()),
        },
        title: "Attack on Titan".into(),
        season: Some(3),
        episode: Some(4),
    };
    for _ in 0..2 {
        let result = feeds.search_tv(&tv).await;
        assert_eq!(result.releases.len(), 3);
        assert!(!result.degraded());
    }
    let movie = feeds
        .search_movie(&MovieQuery {
            ids: ProviderIds {
                tmdb: Some(603),
                imdb: Some("tt0133093".into()),
                ..Default::default()
            },
            title: "The Matrix".into(),
            year: Some(1999),
        })
        .await;
    assert_eq!(
        movie
            .releases
            .iter()
            .map(|r| r.feed_id.as_str())
            .collect::<Vec<_>>(),
        ["knaben", "yts"]
    );
    let count = || {
        log.lock()
            .unwrap()
            .iter()
            .filter(|(_, q)| q["t"] == "caps")
            .count()
    };
    assert_eq!(count(), 5);
    time.store(302, Ordering::Relaxed);
    feeds.search_tv(&tv).await;
    assert_eq!(count(), 6);
    time.store(3602, Ordering::Relaxed);
    feeds.search_tv(&tv).await;
    assert_eq!(count(), 11);
    for (path, q) in log.lock().unwrap().iter() {
        assert!(!q.contains_key("tmdbid"));
        if q["t"] == "tvsearch" {
            assert!(!q.contains_key("imdbid"));
            if path == "/nzbgeek" {
                assert_eq!(q["tvdbid"], "267440");
                assert!(!q.contains_key("q"));
            } else {
                assert_eq!(q["q"], "Attack on Titan");
                assert!(!q.contains_key("tvdbid"));
            }
            assert_eq!(q["ep"], "4");
        }
    }
    let movies: Vec<_> = log
        .lock()
        .unwrap()
        .iter()
        .filter(|(path, q)| path == "/yts" && q["t"] == "movie")
        .cloned()
        .collect();
    assert_eq!(movies[0].1["imdbid"], "0133093");
    assert_eq!(movies[1].1["q"], "The Matrix 1999");
    assert!(!movies[1].1.contains_key("imdbid"));
}

#[tokio::test]
async fn a_sixth_page_is_budget_not_failure_but_a_stuck_cursor_is_not() {
    let base=serve(|path,q|{
        let start=q["offset"].parse::<usize>().unwrap();
        let items=(start..start+100).map(|i|format!("<item><title>Film</title><guid>{i}</guid><link>https://example.invalid/{i}</link></item>")).collect::<String>();
        let offset=if path=="/stuck"{0}else{start};
        format!("<rss><channel><response offset='{offset}' total='601'/>{items}</channel></rss>")
    }).await;
    for path in ["large", "stuck"] {
        let cfg = serde_json::from_value(
            json!({"id":"test","name":"test","protocol":"newznab","url":format!("{base}/{path}")}),
        )
        .unwrap();
        let result = FeedSet::new(&[cfg], Arc::new(|| 1))
            .unwrap()
            .search_raw(None, "Film")
            .await;
        assert_eq!(result.degraded(), path == "stuck");
        assert_eq!(result.budget_exhausted, usize::from(path == "large"));
        assert_eq!(
            result.releases.len(),
            if path == "large" { 500 } else { 100 }
        );
    }
}
