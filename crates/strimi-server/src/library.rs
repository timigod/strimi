use std::sync::Arc;

use axum::{Json, extract::State, http::HeaderMap};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    app::App,
    error::{Error, Result},
    upstream::Item,
    util::now,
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
    app.require_session(&headers).await?;
    let items = match &app.upstream {
        Some(upstream) => upstream.items().await?,
        None => Vec::new(),
    };
    let titles: Vec<Title> = items
        .into_iter()
        .map(|item| Title {
            title: title(&item),
            kind: if item.series_name.is_some() {
                "episode"
            } else {
                "film"
            },
            year: item.production_year,
            duration_ms: item.run_time_ticks.unwrap_or(0) / TICKS_PER_MS,
            overview: item.overview,
            id: item.id,
        })
        .collect();
    Ok(Json(json!({ "titles": titles })))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivityRow {
    /// Stays the same while the row changes, so the page can update it in place.
    key: String,
    title: String,
    position_ms: i64,
    duration_ms: i64,
    updated_at: i64,
    playing: bool,
}

/// What this person is part way through, most recent first.
pub async fn activity(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let rows: Vec<ActivityRow> = app
        .db
        .read(move |db| {
            let mut statement = db.prepare_cached(
                "SELECT p.item_id, p.title, p.position_ms, p.duration_ms, p.updated_at,
                   EXISTS (SELECT 1 FROM watch_leases l
                     WHERE l.user_id = p.user_id AND l.item_id = p.item_id
                       AND l.revoked_at IS NULL AND l.expires_at > ?2)
                 FROM watch_progress p WHERE p.user_id = ?1
                 ORDER BY p.updated_at DESC, p.item_id LIMIT 50",
            )?;
            let rows = statement
                .query_map(params![session.user_id, now()], |row| {
                    Ok(ActivityRow {
                        key: row.get(0)?,
                        title: row.get(1)?,
                        position_ms: row.get(2)?,
                        duration_ms: row.get(3)?,
                        updated_at: row.get(4)?,
                        playing: row.get(5)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(json!({ "rows": rows })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Progress {
    lease_id: String,
    generation: i64,
    title: String,
    position_ms: i64,
    duration_ms: i64,
}

pub async fn progress(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Progress>,
) -> Result<axum::http::StatusCode> {
    let session = app.require_session(&headers).await?;
    if body.position_ms < 0 || body.duration_ms < 0 || body.title.len() > 500 {
        return Err(Error::bad_request(
            "bad_progress",
            "That is not a position in a title.",
        ));
    }
    app.db
        .write(move |db| {
            let saved = db.execute(
                "INSERT INTO watch_progress
                   (user_id, item_id, title, position_ms, duration_ms, updated_at)
                 SELECT user_id, item_id, ?4, MIN(?5, ?6), ?6, ?7 FROM watch_leases
                 WHERE lease_id = ?1 AND generation = ?2 AND user_id = ?3 AND revoked_at IS NULL
                 ON CONFLICT (user_id, item_id) DO UPDATE SET title = excluded.title,
                   position_ms = excluded.position_ms, duration_ms = excluded.duration_ms,
                   updated_at = excluded.updated_at",
                params![
                    body.lease_id,
                    body.generation,
                    session.user_id,
                    body.title,
                    body.position_ms,
                    body.duration_ms,
                    now()
                ],
            )?;
            if saved == 0 {
                return Err(Error::new(
                    axum::http::StatusCode::CONFLICT,
                    "stream_ended",
                    "This stream has ended.",
                ));
            }
            Ok(axum::http::StatusCode::NO_CONTENT)
        })
        .await
}
