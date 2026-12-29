use std::sync::Arc;

use axum::{
    Json,
    body::Body,
    extract::{Path, RawQuery, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::form_urlencoded;

use crate::{
    app::App,
    auth::Session,
    diary::queue_finish,
    error::{Error, Result},
    leases::{LIVE_SECONDS, renew},
    reports::{is_watched, queue_place},
    upstream::{Item, Upstream, UserData},
    util::{is_url_safe, now, now_ms},
};

const TICKS_PER_MS: i64 = 10_000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Title {
    id: String,
    title: String,
    kind: &'static str,
    year: Option<i32>,
    duration_ms: i64,
    overview: Option<String>,
}

/// `Harbour Lights`, or `Night Ferry, S1 E2` for an episode. The last space
/// does not break, so the episode stays with its season.
pub fn title(item: &Item) -> String {
    match (&item.series_name, item.season, item.episode) {
        (Some(series), Some(season), Some(episode)) => {
            format!("{series}, S{season}\u{a0}E{episode}")
        }
        (Some(series), _, _) => format!("{series}, {}", item.name),
        _ => item.name.clone(),
    }
}

pub async fn titles(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let items = match &app.upstream {
        Some(upstream) => upstream.items(&app.viewer(&session)?).await?,
        None => Vec::new(),
    };
    let titles: Vec<Title> = items
        .into_iter()
        .map(|item| Title {
            title: title(&item),
            kind: kind(&item),
            year: item.production_year,
            duration_ms: item.run_time_ticks.unwrap_or(0) / TICKS_PER_MS,
            overview: item.overview,
            id: item.id,
        })
        .collect();
    Ok(Json(json!({ "titles": titles })))
}

fn kind(item: &Item) -> &'static str {
    if item.series_name.is_some() {
        "episode"
    } else {
        "film"
    }
}

const NO_MEDIA_SERVER: Error = Error::new(
    StatusCode::SERVICE_UNAVAILABLE,
    "no_media_server",
    "This Strimi is not connected to a media server yet.",
);

impl App {
    pub fn require_upstream(&self) -> Result<&Upstream> {
        self.upstream.as_ref().ok_or(NO_MEDIA_SERVER)
    }
}

pub fn require_item_id(id: &str) -> Result<()> {
    if is_url_safe(id, 64) {
        return Ok(());
    }
    Err(Error::bad_request("bad_item", "That is not a title."))
}

/// How far somebody is in a title, from whichever app they watched it in last.
pub struct Place {
    pub resume_ms: i64,
    pub played: bool,
}

/// Weighs the place kept here against the one on the media server. The later
/// one counts, and on a tie theirs, where it may have been changed since. The
/// shared user's place is nobody's, so it is never offered to anybody.
pub fn find_place(db: &Connection, session: &Session, item: &Item) -> Result<Place> {
    let seen = item.user_data.as_ref();
    place_in(db, session, &item.id, item.run_time_ticks, seen)
}

/// The same for anything the library lists, from the few things it takes.
pub fn place_in(
    db: &Connection,
    session: &Session,
    item_id: &str,
    run_time_ticks: Option<i64>,
    seen: Option<&UserData>,
) -> Result<Place> {
    let theirs = seen
        .cloned()
        .filter(|_| session.upstream_user_id.is_some())
        .unwrap_or_default();
    let ours: Option<(i64, i64, Option<bool>)> = db
        .prepare_cached(
            "SELECT position_ms, duration_ms, finished FROM watch_progress
             WHERE user_id = ?1 AND item_id = ?2 AND (
               ?3 IS NULL
               OR unixepoch(?3) IS NULL
               OR updated_at > unixepoch(?3)
               OR (
                 updated_at = unixepoch(?3) AND (
                   (unixepoch(?3, 'subsec') * 1000.0 < updated_at_ms
                     AND unixepoch(?3, 'subsec') * 1000.0 <> updated_at * 1000.0)
                   OR (
                     unixepoch(?3, 'subsec') * 1000.0 = updated_at * 1000.0
                     AND EXISTS (
                       SELECT 1 FROM watch_leases
                       WHERE upstream_user_id = ?4 AND item_id = ?2
                         AND saved_at = updated_at AND saved_ticks = ?5
                     )
                   )
                 )
               )
             )",
        )?
        .query_row(
            params![
                session.user_id,
                item_id,
                theirs.last_played_date,
                session.upstream_user_id,
                theirs.playback_position_ticks
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let (position_ms, duration_ms, finished) = ours.unwrap_or((
        theirs.playback_position_ticks / TICKS_PER_MS,
        run_time_ticks.unwrap_or(0) / TICKS_PER_MS,
        None,
    ));
    let over = finished.unwrap_or_else(|| is_watched(position_ms, duration_ms));
    // Do not reopen on the final frame. This affects only the start point,
    // never the saved position or whether the viewing counts as watched.
    let last_frame = duration_ms > 0 && duration_ms.saturating_sub(position_ms) < 1_000;
    Ok(Place {
        resume_ms: if over || last_frame { 0 } else { position_ms },
        played: over || theirs.played,
    })
}

/// One title by its id, whether or not the list reaches as far as it.
pub async fn title_by_id(
    State(app): State<Arc<App>>,
    Path(item_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let viewer = app.viewer(&session)?;
    require_item_id(&item_id)?;
    let item = app.require_upstream()?.item(&viewer, &item_id).await?;
    let (item, place) = app
        .db
        .read(move |db| {
            let place = find_place(db, &session, &item)?;
            Ok((item, place))
        })
        .await?;
    let ms = |ticks: Option<i64>| ticks.unwrap_or(0) / TICKS_PER_MS;
    // A source also knows where its file is. That stays on this side.
    let sources: Vec<Value> = item
        .media_sources
        .iter()
        .map(|source| {
            json!({
                "id": source.id,
                "name": source.name,
                "container": source.container,
                "runtimeMs": ms(source.run_time_ticks),
                "bitrate": source.bitrate,
                "size": source.size,
            })
        })
        .collect();
    Ok(Json(json!({
        "id": item.id,
        "title": title(&item),
        "kind": kind(&item),
        "seriesName": item.series_name,
        "seasonNumber": item.season,
        "episodeNumber": item.episode,
        "year": item.production_year,
        "overview": item.overview,
        "runtimeMs": ms(item.run_time_ticks),
        "resumeMs": place.resume_ms,
        "played": place.played,
        "hasPrimaryArt": item.image_tags.contains_key("Primary"),
        "hasBackdropArt": !item.backdrop_image_tags.is_empty(),
        "mediaSources": sources,
    })))
}

const IMAGE_TYPES: &[&str] = &["image/jpeg", "image/png", "image/webp"];

/// Passes one picture on, as a picture and nothing else.
pub async fn image(
    State(app): State<Arc<App>>,
    Path(item_id): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Result<Response> {
    let session = app.require_session(&headers).await?;
    let viewer = app.viewer(&session)?;
    require_item_id(&item_id)?;
    // Only these few are ever asked for, so nobody can have others made.
    let query = query.unwrap_or_default();
    let asked = |name: &str| {
        form_urlencoded::parse(query.as_bytes())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    let (image, plain) = match asked("kind").as_deref() {
        Some("primary") => ("Primary", false),
        Some("backdrop") => ("Backdrop/0", false),
        // Entries of the diary can hold the second spelling.
        Some("Primary" | "poster") => ("Primary", true),
        None if asked("w").is_some() => ("Primary", true),
        Some("Backdrop") => ("Backdrop/0", true),
        Some("Thumb") => ("Thumb", true),
        _ => return Err(BAD_IMAGE),
    };
    let max_width = match asked("w") {
        Some(width) if plain => {
            let width: u32 = width.parse().map_err(|_| BAD_IMAGE)?;
            width.clamp(120, 1920).to_string()
        }
        None if plain => "640".into(),
        _ => asked("maxWidth")
            .filter(|width| matches!(width.as_str(), "320" | "640" | "1280"))
            .ok_or(BAD_IMAGE)?,
    };
    let upstream = app.require_upstream()?;
    let answer = upstream
        .image(&viewer, &item_id, image, &max_width)
        .await
        .map_err(|error| match error {
            Error::Refused { .. } => NO_IMAGE,
            error => error,
        })?;
    pass_on(answer, "private, max-age=3600")
}

/// Sends a picture from another program on to the browser, if it is one.
pub fn pass_on(answer: reqwest::Response, keep: &'static str) -> Result<Response> {
    let named = answer.headers().get(header::CONTENT_TYPE);
    let content_type = IMAGE_TYPES
        .iter()
        .find(|known| named.is_some_and(|named| named.as_bytes() == known.as_bytes()))
        .ok_or_else(|| Error::Upstream("a picture has an unknown type".into()))?;
    let mut response = Response::new(Body::from_stream(answer.bytes_stream()));
    for (name, value) in [
        (header::CONTENT_TYPE, *content_type),
        (header::CACHE_CONTROL, keep),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        ),
    ] {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    Ok(response)
}

pub const BAD_IMAGE: Error = Error::bad_request("bad_image", "There is no picture of that kind.");
pub const NO_IMAGE: Error = Error::new(
    StatusCode::NOT_FOUND,
    "no_image",
    "This title has no such picture.",
);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityRow {
    /// Stays the same while the row changes, so the page can update it in place.
    key: String,
    title: String,
    pub position_ms: i64,
    duration_ms: i64,
    updated_at: i64,
    pub playing: bool,
}

/// What this person is part way through, most recent first.
pub async fn activity(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let rows = app
        .db
        .read(move |db| activity_rows(db, &session.user_id, now()))
        .await?;
    Ok(Json(json!({ "rows": rows })))
}

/// A film counts as playing while its stream is open and its place still moves.
/// A paused player keeps its stream, and stops saving its place.
pub fn activity_rows(db: &Connection, user_id: &str, at: i64) -> Result<Vec<ActivityRow>> {
    Ok(db
        .prepare_cached(
            "SELECT p.item_id, p.title, p.position_ms, p.duration_ms, p.updated_at,
               p.updated_at > ?2 - ?3 AND EXISTS (SELECT 1 FROM watch_leases l
                 WHERE l.user_id = p.user_id AND l.item_id = p.item_id
                   AND l.revoked_at IS NULL AND l.live_until > ?2)
             FROM watch_progress p WHERE p.user_id = ?1
             ORDER BY p.updated_at DESC, p.item_id LIMIT 50",
        )?
        .query_map(params![user_id, at, LIVE_SECONDS], |row| {
            Ok(ActivityRow {
                key: row.get(0)?,
                title: row.get(1)?,
                position_ms: row.get(2)?,
                duration_ms: row.get(3)?,
                updated_at: row.get(4)?,
                playing: row.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Progress {
    lease_id: String,
    generation: i64,
    title: String,
    position_ms: i64,
    duration_ms: i64,
    #[serde(default)]
    paused: bool,
}

impl Progress {
    pub fn check(&self) -> Result<()> {
        if self.position_ms < 0 || self.duration_ms < 0 || self.title.len() > 500 {
            return Err(Error::bad_request(
                "bad_progress",
                "That is not a position in a title.",
            ));
        }
        Ok(())
    }
}

pub async fn progress(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Progress>,
) -> Result<StatusCode> {
    let session = app.require_session(&headers).await?;
    body.check()?;
    app.db
        .write(move |db| {
            let at_ms = now_ms();
            save_progress_at(db, &session.user_id, &body, at_ms / 1000, at_ms)
        })
        .await?;
    app.reports.notify_one();
    app.finishes.notify_waiters();
    Ok(StatusCode::NO_CONTENT)
}

/// Keeps the place, and the stream it came from, unless that stream is over.
pub fn save_progress(db: &Connection, user_id: &str, body: &Progress, at: i64) -> Result<()> {
    save_progress_at(db, user_id, body, at, at.saturating_mul(1000))
}

pub fn save_progress_at(
    db: &Connection,
    user_id: &str,
    body: &Progress,
    at: i64,
    at_ms: i64,
) -> Result<()> {
    renew(db, user_id, &body.lease_id, body.generation, at)?;
    // A late heartbeat from a disowned sitting cannot recreate its place.
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM suppressed_sessions s JOIN watch_leases l
         ON s.user_id=l.user_id AND s.upstream_item_id=l.item_id AND s.play_session_id=l.lease_id
         WHERE l.lease_id=?1)",
        [&body.lease_id],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    let position_ms = body.position_ms.min(body.duration_ms);
    let (
        was_paused,
        prev_position_ms,
        was_watched,
        has_progress,
        played,
        sampled,
        runtime,
        episode,
    ) = db.query_row(
        "SELECT paused, position_ms, watched, has_progress, played_ms,
               coalesce(sampled_at_ms, created_at*1000), runtime_ms, item_kind IS 'Episode'
             FROM watch_leases WHERE lease_id=?1",
        [&body.lease_id],
        |row| {
            Ok((
                row.get::<_, bool>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<i64>>(6)?,
                row.get::<_, bool>(7)?,
            ))
        },
    )?;
    // A seek saves its destination, but earns at most the time actually spent
    // playing. A paused interval, a rewind or an unchanged position earns none.
    let elapsed = at_ms.saturating_sub(sampled).max(0);
    let advanced = position_ms.saturating_sub(prev_position_ms).max(0);
    let played = played.saturating_add(if was_paused { 0 } else { advanced.min(elapsed) });
    let runtime = runtime.filter(|n| *n > 0).unwrap_or(body.duration_ms);
    let watched = is_watched(position_ms, runtime)
        && (episode || was_watched || i128::from(played) * 5 >= i128::from(runtime) * 3);
    db.execute(
        "UPDATE watch_leases SET sampled_at_ms=?2,played_ms=?3 WHERE lease_id=?1",
        params![body.lease_id, at_ms, played],
    )?;
    // A tab that resumed at a place and never moved must not re-write it over another app's place.
    if !has_progress && position_ms > 0 && position_ms == prev_position_ms {
        return Ok(());
    }
    // Closing or refreshing an unchanged paused tab must not re-date our place over another app's.
    if has_progress
        && was_paused
        && body.paused
        && position_ms == prev_position_ms
        && watched == was_watched
    {
        return Ok(());
    }
    db.execute(
        "INSERT INTO watch_progress (user_id, item_id, title, position_ms, duration_ms, updated_at, updated_at_ms, played_ms, finished, lease_id)
         SELECT user_id, item_id, ?2, ?3, ?4, ?5, ?6, played_ms, ?7, lease_id FROM watch_leases WHERE lease_id = ?1
         ON CONFLICT (user_id, item_id) DO UPDATE SET title = excluded.title,
           position_ms = excluded.position_ms, duration_ms = excluded.duration_ms,
           updated_at = excluded.updated_at, updated_at_ms = excluded.updated_at_ms, played_ms=excluded.played_ms,
           finished=excluded.finished, lease_id=excluded.lease_id",
        params![
            body.lease_id,
            body.title,
            position_ms,
            body.duration_ms,
            at,
            at_ms, watched
        ],
    )?;
    if watched && !was_watched {
        queue_finish(db, &body.lease_id, at)?;
    }
    queue_place(
        db,
        &body.lease_id,
        position_ms,
        watched,
        body.duration_ms > 0,
        body.paused,
        at,
        at_ms,
    )
}
