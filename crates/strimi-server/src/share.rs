//! Links to a title that people can send each other. Whoever is not signed in
//! learns its name and nothing else: not who sent it, nor whether it is here.

use std::sync::{Arc, LazyLock};

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    app::App,
    error::{Error, Result},
    util::{is_url_safe, line, now, random_id, sha256},
};

const MAX_TITLE: usize = 200;
const MAX_OVERVIEW: usize = 500;
const POSTERS: &str = "https://image.tmdb.org/t/p/w500";
const STYLE: &str = "body{font:16px/1.5 system-ui,sans-serif;margin:20vh auto;max-width:28rem;\
    padding:0 1.5rem;text-align:center}a{color:inherit;display:inline-block;padding:.75rem 1rem}";

/// These pages have nothing on them but words, so nothing else may load.
static PAGE_POLICY: LazyLock<HeaderValue> = LazyLock::new(|| {
    let style = STANDARD.encode(sha256(STYLE.as_bytes()));
    let policy = format!(
        "default-src 'none'; style-src 'sha256-{style}'; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'"
    );
    HeaderValue::from_str(&policy).expect("base64 is a valid header")
});

/// Where to go after signing in. Only a plain path inside the app comes
/// through, so a link can never lead to another site.
pub fn safe_next(next: &str) -> Option<&str> {
    let inside = next.strip_prefix("/app")?;
    let plain = inside.is_empty()
        || inside
            .strip_prefix('/')?
            .split('/')
            .all(|part| is_url_safe(part, 128));
    (plain && next.len() <= 512).then_some(next)
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum MediaType {
    Movie,
    Tv,
}

impl MediaType {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Tv => "tv",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sharing {
    media_type: MediaType,
    tmdb_id: i64,
    title: String,
    year: Option<String>,
    overview: Option<String>,
    poster_path: Option<String>,
}

/// `/name.jpg` and nothing longer, because it becomes part of an address.
fn is_poster(path: &str) -> bool {
    path.strip_prefix('/')
        .and_then(|name| name.rsplit_once('.'))
        .is_some_and(|(stem, extension)| {
            is_url_safe(stem, 100) && matches!(extension, "jpg" | "png" | "webp")
        })
}

pub async fn create(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Sharing>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    if session.role == "guest" {
        return Err(Error::new(
            StatusCode::FORBIDDEN,
            "members_only",
            "Guests cannot share titles.",
        ));
    }
    let title = line(&body.title, MAX_TITLE);
    let year = body.year.filter(|year| !year.is_empty());
    let year_fits = year
        .as_ref()
        .is_none_or(|year| year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()));
    let poster = body.poster_path.filter(|path| !path.is_empty());
    let poster_fits = poster.as_deref().is_none_or(is_poster);
    let id_fits = (1..1_000_000_000).contains(&body.tmdb_id);
    let (Some(title), true) = (title, year_fits && poster_fits && id_fits) else {
        return Err(Error::bad_request(
            "bad_title",
            "That title cannot be shared.",
        ));
    };
    let overview = body.overview.map(|text| {
        let words: Vec<&str> = text.split_whitespace().collect();
        words
            .join(" ")
            .chars()
            .take(MAX_OVERVIEW)
            .collect::<String>()
    });
    let site = app.site(&headers)?;
    let token = app
        .db
        .write(move |db| {
            db.execute(
                "INSERT INTO share_links (token, created_by, media_type, tmdb_id, title, year,
                   overview, poster_path, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (media_type, tmdb_id) DO NOTHING",
                params![
                    random_id(),
                    session.user_id,
                    body.media_type.as_str(),
                    body.tmdb_id,
                    title,
                    year,
                    overview.filter(|text| !text.is_empty()),
                    poster,
                    now()
                ],
            )?;
            let token: String = db.query_row(
                "SELECT token FROM share_links WHERE media_type = ?1 AND tmdb_id = ?2",
                params![body.media_type.as_str(), body.tmdb_id],
                |row| row.get(0),
            )?;
            Ok(token)
        })
        .await?;
    let url = format!("{}/s/{token}", site.origin);
    Ok(Json(json!({ "token": token, "url": url })))
}

struct Shared {
    path: String,
    kind: &'static str,
    title: String,
    year: Option<String>,
    overview: Option<String>,
    poster_path: Option<String>,
}

pub async fn open(
    State(app): State<Arc<App>>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Result<Response> {
    let shared = app
        .db
        .read(move |db| {
            Ok(db
                .query_row(
                    "SELECT media_type, tmdb_id, title, year, overview, poster_path
                     FROM share_links WHERE token = ?1",
                    [token],
                    |row| {
                        let media_type: String = row.get(0)?;
                        let id: i64 = row.get(1)?;
                        Ok(Shared {
                            path: format!("/app/title/{media_type}/{id}"),
                            kind: if media_type == "tv" {
                                "video.tv_show"
                            } else {
                                "video.movie"
                            },
                            title: row.get(2)?,
                            year: row.get(3)?,
                            overview: row.get(4)?,
                            poster_path: row.get(5)?,
                        })
                    },
                )
                .optional()?)
        })
        .await?;
    let Some(shared) = shared else {
        let body = "<p>This page does not exist.</p><p><a href=\"/\">Go to Strimi</a></p>";
        return Ok(page(StatusCode::NOT_FOUND, "Not found", "", body));
    };
    if app.session(&headers).await?.is_some() {
        return Ok((StatusCode::FOUND, [(header::LOCATION, shared.path)]).into_response());
    }
    Ok(preview(&shared))
}

/// What a chat app reads to draw its card. A browser goes on to sign in.
fn preview(shared: &Shared) -> Response {
    let name = match &shared.year {
        Some(year) => format!("{} ({year})", shared.title),
        None => shared.title.clone(),
    };
    let about = shared.overview.as_deref().unwrap_or("Watch it on Strimi.");
    let mut tags = vec![
        ("property", "og:site_name", "Strimi".to_owned()),
        ("property", "og:type", shared.kind.to_owned()),
        ("property", "og:title", name.clone()),
        ("property", "og:description", about.to_owned()),
        ("name", "twitter:card", "summary".to_owned()),
        ("name", "twitter:title", name.clone()),
        ("name", "twitter:description", about.to_owned()),
    ];
    if let Some(path) = &shared.poster_path {
        tags.push(("property", "og:image", format!("{POSTERS}{path}")));
        tags.push(("name", "twitter:image", format!("{POSTERS}{path}")));
    }
    let next = format!("/?next={}", shared.path);
    let mut head: String = tags
        .iter()
        .map(|(kind, name, content)| {
            format!("<meta {kind}=\"{name}\" content=\"{}\">", escape(content))
        })
        .collect();
    head += &format!("<meta http-equiv=\"refresh\" content=\"0;url={next}\">");
    let body = format!(
        "<h1>{}</h1><p><a href=\"{next}\">Sign in to watch</a></p>",
        escape(&name)
    );
    page(StatusCode::OK, &name, &head, &body)
}

fn page(status: StatusCode, title: &str, head: &str, body: &str) -> Response {
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"color-scheme\" content=\"dark light\"><meta name=\"robots\" content=\"noindex\">\
         <title>{}</title>{head}<style>{STYLE}</style></head><body>{body}</body></html>",
        escape(title)
    );
    let policy = [(header::CONTENT_SECURITY_POLICY, PAGE_POLICY.clone())];
    (status, policy, Html(html)).into_response()
}

fn escape(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            '"' => safe.push_str("&quot;"),
            '\'' => safe.push_str("&#39;"),
            c => safe.push(c),
        }
    }
    safe
}

/// The front door. It keeps where somebody was going, if that is a place in
/// the app, and takes people who are signed in straight there.
pub async fn front_door(app: &App, query: Option<&str>, headers: &HeaderMap) -> Result<Response> {
    let next = url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .find(|(name, _)| name == "next")
        .map(|(_, next)| next.into_owned());
    let Some(next) = next.as_deref().and_then(safe_next) else {
        return Ok(Redirect::temporary("/app").into_response());
    };
    if app.session(headers).await?.is_some() {
        return Ok(Redirect::temporary(next).into_response());
    }
    Ok(Redirect::temporary(&format!("/app?next={next}")).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_places_in_the_app_come_next() {
        for next in ["/app", "/app/title/movie/27205", "/app/watch/a_b-9"] {
            assert_eq!(safe_next(next), Some(next));
        }
        for next in [
            "",
            "/",
            "//evil.example",
            "/\\evil.example",
            "https://evil.example/app",
            "/apple",
            "/app/",
            "/app//evil.example",
            "/app/../api/session",
            "/app/%2e%2e/api",
            "/app/title\r\nSet-Cookie: a=b",
            "/app?next=//evil.example",
            "/app/title#x",
            "javascript:alert(1)",
        ] {
            assert_eq!(safe_next(next), None, "{next}");
        }
    }

    #[test]
    fn posters_are_one_plain_file() {
        assert!(is_poster("/a9_B-c.jpg"));
        for path in [
            "a.jpg", "/a/b.jpg", "/..jpg", "/a.svg", "/a.jpg?x", "//a.jpg",
        ] {
            assert!(!is_poster(path), "{path}");
        }
    }
}
