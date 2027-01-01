use reqwest::Method;
use serde_json::{Value, json};
use strimi_server::config::Secret;

use crate::world::{ADA, World, code, each};

#[tokio::test]
async fn only_a_live_session_can_see_the_configured_tv_host() {
    let host = "living-room.internal:8096";
    let world = World::with(|config, _| config.services.tv_host = Some(host.into())).await;
    let ada = world.person("Ada", None).await;
    let path = "/api/capabilities";
    let public = reqwest::get(format!("{}{path}", ada.origin)).await.unwrap();
    assert_eq!(public.status(), 200);
    let body: Value = public.json().await.unwrap();
    assert!(body["connect"]["tvHost"].is_null());
    assert!(!body.to_string().contains(host));
    assert_eq!(ada.ok(path).await["connect"]["tvHost"], host);
    assert_eq!(ada.send(Method::DELETE, "/api/session", None).await.0, 204);
    assert!(ada.ok(path).await["connect"]["tvHost"].is_null());
}

#[tokio::test]
async fn the_guides_name_the_place_a_tv_connects_to() {
    let world = World::with(|config, _| config.services.tv_host = Some("tv.example".into())).await;
    let [_, ada, _] = world.people().await;
    let guides = ada.ok("/api/connect/guides").await;
    assert_eq!(
        (&guides["host"], &guides["address"]),
        (&json!("tv.example"), &json!("https://tv.example"))
    );
    let devices = [
        "apple-tv",
        "lg",
        "samsung",
        "google-tv",
        "fire-tv",
        "roku",
        "xbox",
        "iphone",
        "android",
        "computer",
    ];
    assert_eq!(each(&guides["guides"], "id"), devices);
    let computer = guides["guides"]
        .as_array()
        .unwrap()
        .iter()
        .find(|guide| guide["id"] == "computer")
        .unwrap();
    let apps = &computer["apps"];
    assert_eq!(
        each(apps, "id"),
        ["browser", "strimi-desktop", "sodalite", "infuse"]
    );
    assert_eq!(apps[1]["name"], "Strimi Desktop");
    assert_eq!(apps[1]["steps"][0]["address"], "https://watch.example");
    assert_eq!(apps[1]["steps"][1]["slot"], "code");
    let text = guides.to_string();
    for said in [
        "turn off **Direct Mode** (use Library Mode)",
        "The free plan plays standard 1080p video. For 4K HDR",
        "iCloud Sync",
        "No iPhone? Set up on the Apple TV",
        "The screen may go blank for 10 to 20 seconds.",
        "Do you see the Google Play Store?",
        "Sodalite",
        "Wholphin",
        "Streamyfin",
        "Open **watch.example** in Safari",
        "type the 10 characters",
    ] {
        assert!(text.contains(said), "{said}");
    }
    let checks = &guides["finder"]["checks"];
    let homes = ["samsung", "lg", "roku", "fire-tv", "apple-tv"].map(Value::from);
    assert_eq!(each(&checks[1]["answers"], "guide")[..5], homes.each_ref());
    assert_eq!(checks[1]["answers"][5]["check"], "stick");

    let signed_out = reqwest::get(format!("{}/api/connect/guides", ada.origin)).await;
    assert_eq!(signed_out.unwrap().status(), 401);
}

#[tokio::test]
async fn a_tv_is_let_in_with_its_six_digits() {
    let world = World::start().await;
    let [_, ada, _] = world.people().await;
    let kit = world.person("Kit", None).await;
    let path = "/api/connect/quick-connect";
    for bad in ["12345", "1234567", "12345a", "", "١٢٣٤٥٦"] {
        let (status, answer) = ada.post(path, json!({ "code": bad })).await;
        assert_eq!((status, code(&answer)), (400, "bad_code"), "{bad}");
        assert_eq!(
            answer["error"]["message"],
            "Enter the 6 digits shown on your device."
        );
    }
    let (status, answer) = ada.post(path, json!({ "code": "654321" })).await;
    assert_eq!((status, code(&answer)), (404, "code_not_found"));
    assert_eq!(
        answer["error"]["message"],
        "That code did not work. Check it, or get a new one on your device."
    );
    let (status, answer) = ada.post(path, json!({ "code": "123 456" })).await;
    assert_eq!((status, &answer), (200, &json!({ "ok": true })));
    let events = "SELECT COUNT(*) FROM access_events WHERE event = 'tv_connected'";
    assert_eq!(world.one::<i64>(events), 1);
    let calls = world.stand.calls_to("POST /jf/QuickConnect/Authorize");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].query["code"], "654321");
    assert_eq!(calls[1].query["code"], "123456");
    assert_eq!(calls.last().unwrap().query["userId"], ADA);
    let (status, answer) = kit.post(path, json!({ "code": "123456" })).await;
    assert_eq!((status, code(&answer)), (403, "viewer_not_linked"));

    // This browser and four TVs are five.
    let tv = |number: i64| {
        json!({ "Id": format!("tv{number}"), "LastUserId": ADA, "AppName": "Moonfin",
            "Name": "Living room", "DateLastActivity": "2026-12-01T10:00:00.0000000Z" })
    };
    world.stand.devices.lock().unwrap().extend((1..=4).map(tv));
    let before = world
        .stand
        .calls_to("POST /jf/QuickConnect/Authorize")
        .len();
    let (status, answer) = ada.post(path, json!({ "code": "123456" })).await;
    assert_eq!(
        (status, &answer["code"]),
        (409, &json!("device_limit_reached")),
        "{answer}"
    );
    assert_eq!(answer["limit"], 5);
    assert_eq!(answer["devices"].as_array().unwrap().len(), 5);
    let after = world
        .stand
        .calls_to("POST /jf/QuickConnect/Authorize")
        .len();
    assert_eq!(before, after);
    world.stand.devices.lock().unwrap().pop();
    assert_eq!(ada.post(path, json!({ "code": "123456" })).await.0, 200);
}

#[tokio::test]
async fn an_app_sign_in_is_made_once_and_kept_sealed() {
    let world = World::start().await;
    let [_, ada, ben] = world.people().await;
    let path = "/api/connect/app-login";
    let set = format!("POST /jf/Users/{ADA}/Password");
    let answer = ada.ok(path).await;
    assert_eq!(
        (&answer["configured"], &answer["host"]),
        (&json!(false), &json!("watch.example"))
    );
    assert_eq!(answer.get("password"), None);

    let (status, made) = ada.post(path, json!({})).await;
    assert_eq!(status, 200, "{made}");
    assert_eq!(
        (&made["configured"], &made["username"]),
        (&json!(true), &json!("ada.tv"))
    );
    let password = made["password"].as_str().unwrap();
    assert_eq!(password.len(), 24);
    assert_eq!(world.stand.calls_to(&set)[0].body["NewPw"], password);
    assert_eq!(ada.ok(path).await, made);
    assert_eq!(
        ada.post(path, json!({})).await.1,
        made,
        "the same one again"
    );
    assert_eq!(world.stand.calls_to(&set).len(), 1);
    assert_eq!(ben.ok(path).await["configured"], false);

    let kept: Vec<u8> = world.one("SELECT password_ciphertext FROM app_logins");
    let bytes = password.as_bytes();
    assert!(!kept.windows(bytes.len()).any(|part| part == bytes));
    // Moved to somebody else, it is worth nothing.
    world.run(
        "INSERT INTO app_logins SELECT (SELECT id FROM users WHERE name = 'Ben'), username,
           password_ciphertext, password_nonce, generation, created_at, updated_at FROM app_logins",
    );
    assert_eq!(ben.ok(path).await["configured"], false);

    let (_, reset) = ada.post(path, json!({ "reset": true })).await;
    assert_ne!(reset["password"], made["password"]);
    assert_eq!(ada.ok(path).await, reset);

    // When the media server says no, nobody is told a password that does not work.
    world.stand.answer(&set, 500, json!({}));
    assert!(ada.post(path, json!({ "reset": true })).await.0 >= 500);
    assert_eq!(ada.ok(path).await["configured"], false);
}

#[tokio::test]
async fn an_app_sign_in_can_be_sealed_with_a_key_of_ones_own() {
    let world = World::with(|config, _| {
        config.services.credential_key = Some(Secret([7; 32]));
    })
    .await;
    let [_, ada, _] = world.people().await;
    let (status, made) = ada.post("/api/connect/app-login", json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(ada.ok("/api/connect/app-login").await, made);
    let stored = "SELECT COUNT(*) FROM server_meta WHERE key = 'credential_key'";
    assert_eq!(world.one::<i64>(stored), 0);
}

#[tokio::test]
async fn a_server_says_what_it_can_do() {
    let plain = World::start().await;
    let owner = plain.person("Timi", None).await;
    let can = owner.ok("/api/capabilities").await;
    assert_eq!(can["version"], 1);
    assert_eq!(
        can["ratings"],
        json!({ "available": false, "provider": null })
    );
    assert_eq!(
        can["reviews"],
        json!({ "available": true, "sources": ["friends"] })
    );
    assert_eq!(
        can["diary"],
        json!({ "available": true, "providers": ["csv"] })
    );
    assert_eq!(can["catalog"], json!({ "available": false }));
    assert_eq!(
        can["requests"],
        json!({ "available": false, "unwatchedLimit": 5 })
    );
    assert_eq!(
        can["connect"],
        json!({ "available": true, "tvHost": "watch.example" })
    );

    let full = World::with(|config, around| {
        around.everything(&mut config.services);
        around.tmdb(&mut config.services);
    })
    .await;
    let owner = full.person("Timi", None).await;
    let can = owner.ok("/api/capabilities").await;
    assert_eq!(
        can["ratings"],
        json!({ "available": true, "provider": "bridge" })
    );
    assert_eq!(
        can["reviews"]["sources"],
        json!(["friends", "tmdb", "critics"])
    );
    assert_eq!(can["diary"]["providers"], json!(["letterboxd", "csv"]));
    assert_eq!(can["catalog"]["available"], true);
    assert_eq!(can["requests"]["available"], true);
    for name in ["push", "passkeys", "streaming"] {
        assert_eq!(can[name]["available"], true, "{name}");
    }
}

#[tokio::test]
async fn too_many_tries_from_one_address_have_to_wait() {
    let world = World::with(|config, _| config.services.rate_limit = 20).await;
    let [_, ada, _] = world.people().await;
    let path = "/api/connect/quick-connect";
    let wrong = json!({ "code": "654321" });
    for _ in 0..5 {
        assert_eq!(ada.post(path, wrong.clone()).await.0, 404);
    }
    let request = ada.request(Method::POST, path).json(&wrong);
    let answer = request.send().await.unwrap();
    assert_eq!(answer.status(), 429);
    assert_eq!(answer.headers()["retry-after"], "60");
    let answer: Value = answer.json().await.unwrap();
    assert_eq!(code(&answer), "rate_limited");
    // Everything else goes on as it was.
    ada.ok("/api/home").await;
    assert_eq!(ada.get("/api/connect/app-login").await.0, 200);
}

#[tokio::test]
async fn somebody_says_which_time_zone_they_are_in() {
    let world = World::start().await;
    let [_, ada, _] = world.people().await;
    let path = "/api/me/timezone";
    let (status, answer) = ada.patch(path, json!({ "timezone": "Africa/Lagos" })).await;
    assert_eq!(status, 200, "{answer}");
    let me = ada.ok("/api/session").await;
    assert_eq!(me["user"]["timezone"], "Africa/Lagos");
    for bad in ["Mars/Base", "", "../etc/passwd"] {
        assert_eq!(ada.patch(path, json!({ "timezone": bad })).await.0, 400);
    }
}

#[tokio::test]
async fn a_tv_that_was_let_in_is_listed_with_the_place_the_proxy_says() {
    let world = World::start().await;
    let [_, ada, _] = world.people().await;
    let request = ada
        .request(Method::POST, "/api/connect/quick-connect")
        .header("cf-ipcountry", "GB")
        .header("x-geo-city", "Leeds")
        .json(&json!({ "code": "123456" }));
    assert_eq!(request.send().await.unwrap().status(), 200);
    let place = "SELECT country || '/' || city || '/' || user_name FROM access_events
        WHERE event = 'tv_connected'";
    assert_eq!(world.one::<String>(place), "GB/Leeds/Ada");
}
