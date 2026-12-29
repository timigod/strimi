use reqwest::{Method, header};
use serde_json::{Value, json};

use crate::{
    authenticator::ORIGIN,
    world::{Browser, World},
};

fn film() -> Value {
    json!({ "mediaType": "movie", "tmdbId": 27205, "title": "\"Harbour\" <Lights>", "year": "2010",
        "overview": "A film about\nlight & water.", "posterPath": "/a1_b-C.jpg" })
}

async fn location(browser: &mut Browser, path: &str) -> (u16, String) {
    let response = browser.raw(Method::GET, path, &[], None).await;
    let to = response.headers().get(header::LOCATION);
    let to = to.map(|to| to.to_str().unwrap().to_owned());
    (response.status().as_u16(), to.unwrap_or_default())
}

#[tokio::test]
async fn a_link_shows_a_card_to_strangers_and_the_title_to_members() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let (mut ada, _) = world.join(&mut owner, "Ada").await;
    let mut stranger = world.browser();
    assert_eq!(stranger.post("/api/share", film()).await.0, 401);

    let (status, link) = owner.post("/api/share", film()).await;
    assert_eq!(status, 200, "{link}");
    let token = link["token"].as_str().unwrap();
    assert_eq!(link["url"], format!("{ORIGIN}/s/{token}"));
    assert_eq!(token.len(), 22);
    assert_eq!(
        ada.post("/api/share", film()).await.1,
        link,
        "one link for one title"
    );

    let path = format!("/s/{token}");
    let to = (302, "/app/title/movie/27205".to_owned());
    assert_eq!(location(&mut ada, &path).await, to);

    let response = stranger.raw(Method::GET, &path, &[], None).await;
    assert_eq!(response.status(), 200);
    let policy = response.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(policy.starts_with("default-src 'none'"), "{policy}");
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let page = response.text().await.unwrap();
    for part in [
        "<meta property=\"og:site_name\" content=\"Strimi\">",
        "<meta property=\"og:type\" content=\"video.movie\">",
        "<meta property=\"og:title\" content=\"&quot;Harbour&quot; &lt;Lights&gt; (2010)\">",
        "<meta property=\"og:description\" content=\"A film about light &amp; water.\">",
        "<meta name=\"twitter:card\" content=\"summary\">",
        "content=\"0;url=/?next=/app/title/movie/27205\"",
    ] {
        assert!(page.contains(part), "{part} in {page}");
    }
    // Not who sent it, not where it plays, not whether it is here.
    for secret in ["Timi", "Ada", "/stream/", "/api/", "available", "<Lights>"] {
        assert!(!page.contains(secret), "{secret}");
    }

    let response = stranger.raw(Method::GET, "/s/not-a-link", &[], None).await;
    assert_eq!(response.status(), 404);
    let page = response.text().await.unwrap();
    assert!(page.contains("This page does not exist.") && !page.contains("og:"));
}

#[tokio::test]
async fn the_front_door_only_leads_into_the_app() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    let mut stranger = world.browser();
    let title = "/app/title/tv/1396";
    let front = format!("/?next={title}");
    assert_eq!(location(&mut owner, &front).await, (307, title.into()));
    let kept = (307, format!("/app?next={title}"));
    assert_eq!(location(&mut stranger, &front).await, kept);
    for next in [
        "",
        "?next=//evil.example",
        "?next=https://evil.example/app",
        "?next=/%5Cevil.example",
        "?next=/app/..//evil.example",
        "?next=/api/session",
    ] {
        for browser in [&mut owner, &mut stranger] {
            let to = location(browser, &format!("/{next}")).await;
            assert_eq!(to, (307, "/app".into()), "{next}");
        }
    }
}

#[tokio::test]
async fn only_real_titles_can_be_shared() {
    let world = World::start().await;
    let mut owner = world.owner().await;
    for (name, value) in [
        ("title", json!(" ")),
        ("tmdbId", json!(0)),
        ("year", json!("soon")),
        ("posterPath", json!("//evil.example/a.jpg")),
    ] {
        let mut body = film();
        body[name] = value;
        assert_eq!(owner.post("/api/share", body).await.0, 400, "{name}");
    }
    let mut body = film();
    body["mediaType"] = json!("book");
    assert_eq!(owner.post("/api/share", body).await.0, 422);
}
