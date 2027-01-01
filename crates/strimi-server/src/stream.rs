//! Serves `/stream/*` directly. Playlists and subtitles always come through
//! here. In production the reverse proxy serves the media itself, and this
//! passes the same bytes along when there is no proxy in front.

use rusqlite::OptionalExtension;
use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header},
    response::Response,
};

use crate::{
    app::App,
    error::{Error, Result},
    gate::{Grant, Kind, grant_for},
    leases::{Minter, save_resources},
    manifest::{self, Child, Refused},
    upstream::Upstream,
};

const MAX_PLAYLIST_BYTES: usize = 16 * 1024 * 1024;
/// Everything else, cookies above all, stays on the upstream side.
const RETURNED: &[HeaderName] = &[
    header::CONTENT_LENGTH,
    header::CONTENT_RANGE,
    header::ACCEPT_RANGES,
    header::ETAG,
    header::LAST_MODIFIED,
];

impl From<Refused> for Error {
    fn from(refused: Refused) -> Self {
        Self::Upstream(refused.to_string())
    }
}

pub async fn serve(
    State(app): State<Arc<App>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Result<Response> {
    let path = uri
        .path_and_query()
        .map_or("", |both| both.as_str())
        .to_owned();
    let grant = grant_for(&app, path, false).await?;
    let upstream = app
        .upstream
        .as_ref()
        .ok_or_else(|| Error::Upstream("no media server is configured".into()))?;
    match grant.kind {
        Kind::Playlist => playlist(&app, upstream, grant).await,
        _ => media(upstream, &grant, method, &headers).await,
    }
}

async fn playlist(app: &App, upstream: &Upstream, grant: Grant) -> Result<Response> {
    if let Some(local) = grant.upstream_path.strip_prefix("webvtt:") {
        let (ms, handle) = local.split_once(':').ok_or(Refused("bad caption"))?;
        let ms = ms.parse().map_err(|_| Refused("bad duration"))?;
        let p = &grant.path;
        let vtt = grant.key.url(
            &p.lease_id,
            p.generation,
            handle,
            p.expires_at,
            "subtitles.vtt",
        );
        return respond(
            StatusCode::OK,
            "m3u8",
            Body::from(manifest::webvtt(ms, &vtt)),
        );
    }
    let mut answer = upstream
        .fetch(Method::GET, &grant.upstream_path, &HeaderMap::new())
        .await?;
    if !answer.status().is_success() {
        return Err(Error::Upstream(format!("playlist: {}", answer.status())));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = answer.chunk().await? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_PLAYLIST_BYTES {
            return Err(Refused("too large").into());
        }
    }
    let text = String::from_utf8(bytes).map_err(|_| Refused("not text"))?;

    let mut minter = Minter {
        upstream,
        key: &grant.key,
        lease_id: &grant.path.lease_id,
        generation: grant.path.generation,
        expires_at: grant.path.expires_at,
        rows: Default::default(),
    };
    let rewritten = manifest::rewrite::<Error>(&text, |kind, uri| {
        let leaf = child_leaf(kind, uri).ok_or(Refused("a segment has an unknown type"))?;
        minter.mint(kind.kind(), &grant.upstream_path, uri, leaf)
    })?;
    let rewritten = if grant.path.leaf == "master.m3u8" && rewritten.contains("#EXT-X-STREAM-INF:")
    {
        let id = grant.path.lease_id.clone();
        let generation = grant.path.generation;
        let (map, duration): (String, Option<i64>) = app.db.read(move |db| db.query_row(
            "SELECT resource_map_json,runtime_ms FROM watch_leases WHERE lease_id=? AND generation=?",
            rusqlite::params![id,generation],|r|Ok((r.get(0)?,r.get(1)?))
        ).optional()?.ok_or(crate::leases::LEASE_GONE)).await?;
        let map: serde_json::Value =
            serde_json::from_str(&map).map_err(|_| Refused("bad track list"))?;
        let mut lines = String::new();
        if let (Some(tracks), Some(ms)) = (map["captions"].as_array(), duration.filter(|n| *n > 0))
        {
            for track in tracks {
                let handle = track["handle"].as_str().ok_or(Refused("bad caption"))?;
                let local = format!("webvtt:{ms}:{handle}");
                let url = minter.register(Kind::Playlist, local, "subtitles.m3u8");
                let name = track["label"]
                    .as_str()
                    .unwrap_or("Subtitles")
                    .replace(['"', '\r', '\n'], "");
                let lang = track["language"]
                    .as_str()
                    .filter(|l| {
                        !l.is_empty()
                            && l.len() <= 16
                            && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                    })
                    .unwrap_or("und");
                let default = if track["default"] == true {
                    "YES"
                } else {
                    "NO"
                };
                lines.push_str(&format!("#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"{name}\",LANGUAGE=\"{lang}\",DEFAULT={default},AUTOSELECT={default},URI=\"{url}\"\n"));
            }
        }
        manifest::subtitles(&rewritten, &lines)?
    } else {
        rewritten
    };
    // Nothing should be left to find. If something is, nobody receives it.
    if rewritten.contains(upstream.token()) || rewritten.contains(&upstream.origin()) {
        return Err(Refused("an upstream address was left in").into());
    }
    let rows = std::mem::take(&mut minter.rows);
    let (lease_id, generation) = (grant.path.lease_id, grant.path.generation);
    app.db
        .write(move |db| save_resources(db, &lease_id, generation, &rows))
        .await?;
    respond(StatusCode::OK, "m3u8", Body::from(rewritten))
}

fn child_leaf(kind: Child, uri: &str) -> Option<&'static str> {
    if kind == Child::Playlist {
        return Some("media.m3u8");
    }
    let path = uri.split(['?', '#']).next()?.to_ascii_lowercase();
    let file = path.rsplit('/').next()?;
    if kind == Child::Map && !file.is_empty() && !file.contains('.') {
        return Some("segment.mp4");
    }
    match file.rsplit_once('.')?.1 {
        "ts" => Some("segment.ts"),
        "m4s" => Some("segment.m4s"),
        "mp4" => Some("segment.mp4"),
        "aac" => Some("segment.aac"),
        "vtt" => Some("subtitles.vtt"),
        _ => None,
    }
}

async fn media(
    upstream: &Upstream,
    grant: &Grant,
    method: Method,
    headers: &HeaderMap,
) -> Result<Response> {
    let answer = upstream
        .fetch(method, &grant.upstream_path, headers)
        .await?;
    let status = answer.status();
    if !matches!(
        status,
        StatusCode::OK | StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE
    ) {
        return Err(Error::Upstream(format!("{:?}: {status}", grant.kind)));
    }
    let kept: Vec<_> = RETURNED
        .iter()
        .filter_map(|name| Some((name.clone(), answer.headers().get(name)?.clone())))
        .collect();
    let mut response = respond(
        status,
        grant.path.extension(),
        Body::from_stream(answer.bytes_stream()),
    )?;
    response.headers_mut().extend(kept);
    Ok(response)
}

/// The type comes from the signed leaf and never from upstream, so an upstream
/// error page cannot run as a page on Strimi's own address.
fn respond(status: StatusCode, extension: &str, body: Body) -> Result<Response> {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let out = response.headers_mut();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(extension)),
    );
    out.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    // A cached segment would outlive a revoked lease.
    out.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}

/// What a signed leaf is served as. The reverse proxy is told the same.
pub fn content_type(extension: &str) -> &'static str {
    match extension {
        "m3u8" => "application/vnd.apple.mpegurl",
        "vtt" => "text/vtt; charset=utf-8",
        "ass" => "text/x-ssa; charset=utf-8",
        "ts" => "video/mp2t",
        "m4s" | "mp4" => "video/mp4",
        "aac" => "audio/aac",
        "jpg" => "image/jpeg",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "ttc" => "font/collection",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        // Includes original.bin, whose container is probed by the player.
        _ => "application/octet-stream",
    }
}

#[test]
fn only_maps_can_name_extensionless_initialization_segments() {
    for uri in ["init", "init?version=2", "dir.v1/init"] {
        assert_eq!(child_leaf(Child::Map, uri), Some("segment.mp4"));
        assert_eq!(child_leaf(Child::Segment, uri), None);
    }
    assert_eq!(child_leaf(Child::Map, "init.unknown?file=.mp4"), None);
}
