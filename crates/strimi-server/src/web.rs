//! The web app: the copy built into this program, or a directory in its place.

use std::{borrow::Cow, path::Path, sync::Arc};

use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Redirect, Response},
};
use rust_embed::RustEmbed;

use crate::{app::App, util::encode, util::sha256};

#[derive(RustEmbed)]
#[folder = "../../apps/web/dist"]
#[allow_missing = true]
struct Embedded;

/// The subtitle renderer is LGPL, so anybody running Strimi can swap in their
/// own build of it by putting the file here under the data directory.
pub const REPLACEABLE_WASM: &str = "wasm/jassub-worker.wasm";

pub async fn serve(State(app): State<Arc<App>>, uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.is_empty() {
        return Redirect::temporary("/app").into_response();
    }
    let page = path == "app" || path.starts_with("app/");
    let name = if page { "index.html" } else { path };
    match find(&app, name).await {
        Some(bytes) => file(name, bytes, &headers),
        None if page => (
            StatusCode::NOT_FOUND,
            "The web app is not in this build. Run `npm run build` first.",
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "Not found").into_response(),
    }
}

async fn find(app: &App, name: &str) -> Option<Cow<'static, [u8]>> {
    let plain = name
        .split('/')
        .all(|part| !part.is_empty() && !part.starts_with('.') && !part.contains(['\\', '%']));
    if !plain {
        return None;
    }
    if name == REPLACEABLE_WASM {
        let replacement = app.config.data_dir.join("web-overrides").join(name);
        if let Some(bytes) = read(&replacement).await {
            return Some(bytes);
        }
    }
    match &app.config.web_dir {
        Some(dir) => read(&dir.join(name)).await,
        None => Embedded::get(name).map(|file| file.data),
    }
}

async fn read(path: &Path) -> Option<Cow<'static, [u8]>> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || std::fs::read(path).ok())
        .await
        .ok()?
        .map(Cow::Owned)
}

fn file(name: &str, bytes: Cow<'static, [u8]>, headers: &HeaderMap) -> Response {
    // Names under assets/ carry a hash of their content. Nothing else does.
    let cache = if name.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let etag = format!("\"{}\"", encode(&sha256(&bytes)[..12]));
    let etag = HeaderValue::from_str(&etag).expect("base64 is a valid header");
    // Compression turns the tag into a weak one, which still names these bytes.
    let known = headers.get(header::IF_NONE_MATCH).is_some_and(|sent| {
        etag == sent
            .as_bytes()
            .strip_prefix(b"W/")
            .unwrap_or(sent.as_bytes())
    });
    let mut response = if known {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        Response::new(Body::from(bytes))
    };
    let out = response.headers_mut();
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    let mime = if mime.type_() == "text" {
        format!("{mime}; charset=utf-8")
    } else {
        mime.to_string()
    };
    if let Ok(mime) = HeaderValue::from_str(&mime) {
        out.insert(header::CONTENT_TYPE, mime);
    }
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    out.insert(header::ETAG, etag);
    response
}
