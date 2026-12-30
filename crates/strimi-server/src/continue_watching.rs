//! What somebody is part way through, and taking things off that list. A title
//! taken off goes back to the start in every app, and an undo puts it back
//! where it was, unless it was played again meanwhile.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    app::App,
    auth::Session,
    error::{Error, Result},
    library::{place_in, require_item_id},
    media::{MediaType, Title},
    shelf::Shelf,
    upstream::{LibraryItem, Viewer},
    util::{now, now_ms, random_id},
};

const TICKS_PER_MS: i64 = 10_000;
/// How long somebody can change their mind.
const UNDO_MS: i64 = 30_000;

const PLAYING: Error = Error::new(
    StatusCode::CONFLICT,
    "playing_now",
    "This is playing on another device. Stop it there first.",
);
const BUSY: Error = Error::new(
    StatusCode::CONFLICT,
    "continue_busy",
    "Continue Watching is being updated. Try again in a moment.",
);
const CHANGED: Error = Error::new(
    StatusCode::CONFLICT,
    "continue_changed",
    "Continue Watching changed. Try again.",
);
const NOT_THERE: Error = Error::new(
    StatusCode::NOT_FOUND,
    "not_in_continue_watching",
    "That is not in Continue Watching any more.",
);
const NOTHING: Error = Error::new(
    StatusCode::NOT_FOUND,
    "nothing_to_undo",
    "There is nothing to undo.",
);

/// One film or episode somebody has not finished.
#[derive(Clone, Debug)]
struct Unfinished {
    item: LibraryItem,
    ticks: i64,
    played_at_ms: i64,
}

impl Unfinished {
    /// Episodes of one show are one card.
    fn card(&self) -> &str {
        self.item.series_id.as_deref().unwrap_or(&self.item.id)
    }
}

/// What the list looked like when somebody was asked whether to clear it.
#[derive(Clone)]
pub struct Snapshot {
    token: String,
    places: HashMap<String, (i64, i64)>,
}

impl App {
    /// Everything unfinished, last watched first, without what was taken off
    /// and not played since. Somebody who is nobody on the media server has
    /// only the places kept here. The shared user's are never theirs.
    async fn unfinished(&self, session: &Session, viewer: &Viewer) -> Result<Vec<Unfinished>> {
        let Some(upstream) = &self.upstream else {
            return Ok(Vec::new());
        };
        let user_id = session.user_id.clone();
        let dismissed: HashMap<String, i64> = self
            .db
            .read(move |db| {
                Ok(db
                    .prepare_cached(
                        "SELECT item_id, MAX(dismissed_at) FROM continue_dismissals
                         WHERE user_id = ?1 AND undone_at IS NULL AND confirmed = 1
                         GROUP BY item_id",
                    )?
                    .query_map([user_id], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?)
            })
            .await?;
        let mut all: Vec<Unfinished> = if session.upstream_user_id.is_some() {
            let items = upstream.resumable(viewer).await?.into_iter();
            items
                .map(|item| Unfinished {
                    ticks: item.position_ticks(),
                    played_at_ms: item.played_at_ms(),
                    item,
                })
                .filter(|unfinished| unfinished.ticks > 0)
                .collect()
        } else {
            self.unfinished_here(session, viewer).await?
        };
        all.retain(|unfinished| {
            let taken_off = dismissed.get(&unfinished.item.id);
            taken_off.is_none_or(|at| unfinished.played_at_ms > *at)
        });
        if all.iter().any(|place| place.item.series_id.is_some()) {
            let shelf = self.shelf(viewer, false).await?;
            for place in &mut all {
                if let Some(id) = &mut place.item.series_id
                    && let Some(series) = shelf.by_id(id)
                {
                    id.clone_from(&series.id);
                }
            }
        }
        all.sort_by_key(|unfinished| -unfinished.played_at_ms);
        Ok(all)
    }

    async fn unfinished_here(&self, session: &Session, viewer: &Viewer) -> Result<Vec<Unfinished>> {
        let user_id = session.user_id.clone();
        let mut places: HashMap<String, (i64, i64)> = self
            .db
            .read(move |db| {
                Ok(db
                    .prepare_cached(
                        "SELECT item_id, position_ms, MAX(updated_at_ms, updated_at * 1000)
                         FROM watch_progress
                         WHERE user_id = ?1 AND position_ms > 0
                           AND position_ms * 10 < duration_ms * 9
                         ORDER BY updated_at DESC LIMIT 100",
                    )?
                    .query_map([user_id], |row| {
                        Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
                    })?
                    .collect::<rusqlite::Result<_>>()?)
            })
            .await?;
        let ids: Vec<String> = places.keys().cloned().collect();
        let items = self.library_items(viewer, &ids).await?.into_iter();
        Ok(items
            .filter_map(|item| {
                let (position_ms, played_at_ms) = places.remove(&item.id)?;
                Some(Unfinished {
                    ticks: position_ms * TICKS_PER_MS,
                    played_at_ms,
                    item,
                })
            })
            .collect())
    }

    /// The cards of Continue Watching.
    pub async fn continue_cards(
        &self,
        session: &Session,
        viewer: &Viewer,
        shelf: &Shelf,
    ) -> Result<Vec<Value>> {
        let mut seen = HashSet::new();
        let mut all = self.unfinished(session, viewer).await?;
        all.retain(|unfinished| seen.insert(unfinished.card().to_owned()));
        all.truncate(24);
        let session = session.clone();
        let places = self
            .db
            .read(move |db| {
                all.into_iter()
                    .map(|unfinished| {
                        let item = &unfinished.item;
                        let seen = item.user_data.as_ref();
                        let place = place_in(db, &session, &item.id, item.run_time_ticks, seen)?;
                        Ok((unfinished, place.resume_ms))
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .await?;
        Ok(places
            .into_iter()
            // Finished here a moment ago, and the media server is about to hear.
            .filter(|(_, resume_ms)| *resume_ms > 0)
            .map(|(unfinished, resume_ms)| resume_card(&unfinished, resume_ms, shelf))
            .collect())
    }

    /// The episode of a show this person is in the middle of, the last one if
    /// there are several.
    pub async fn begun_episode(
        &self,
        session: &Session,
        viewer: &Viewer,
        series_id: &str,
    ) -> Result<Option<String>> {
        let mut all = self.unfinished(session, viewer).await?;
        all.retain(|unfinished| unfinished.item.series_id.as_deref() == Some(series_id));
        let session = session.clone();
        self.db
            .read(move |db| {
                for Unfinished { item, .. } in all {
                    let seen = item.user_data.as_ref();
                    let place = place_in(db, &session, &item.id, item.run_time_ticks, seen)?;
                    if place.resume_ms > 0 && !place.played {
                        return Ok(Some(item.id));
                    }
                }
                Ok(None)
            })
            .await
    }

    /// What this person is watching at this moment, here and in other apps.
    async fn playing_now(&self, session: &Session) -> Result<HashSet<String>> {
        let user_id = session.user_id.clone();
        let mut playing: HashSet<String> = self
            .db
            .read(move |db| {
                Ok(db
                    .prepare_cached(
                        "SELECT item_id FROM watch_leases
                         WHERE user_id = ?1 AND revoked_at IS NULL AND live_until > ?2",
                    )?
                    .query_map(params![user_id, now()], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            })
            .await?;
        if let (Some(upstream), Some(account)) = (&self.upstream, &session.upstream_user_id) {
            playing.extend(upstream.now_playing(account).await?);
        }
        if !playing.is_empty() {
            let shelf = self.shelf(&self.viewer(session)?, false).await?;
            playing = playing
                .into_iter()
                .map(|id| shelf.visible_id(&id).to_owned())
                .collect();
        }
        Ok(playing)
    }
}

/// `S1 E2`, as short as it can be said.
pub fn episode_label(item: &LibraryItem) -> Option<String> {
    let (season, number) = item.season.zip(item.number)?;
    item.is_episode().then(|| format!("S{season} E{number}"))
}

/// A wide picture of an item: its own, or else that of its show.
pub fn still(item: &LibraryItem) -> Option<String> {
    let address = |id: &str, kind| format!("/api/library/image/{id}?kind={kind}&w=640");
    if item.has_image("Thumb") {
        return Some(address(&item.id, "Thumb"));
    }
    // An episode's own picture is a scene from it. A film's is its poster.
    if item.is_episode() && item.has_image("Primary") {
        return Some(address(&item.id, "Primary"));
    }
    if item.has_backdrop() {
        return Some(address(&item.id, "Backdrop"));
    }
    if let Some(parent) = &item.parent_backdrop_item_id {
        return Some(address(parent, "Backdrop"));
    }
    (item.has_image("Primary")).then(|| address(&item.id, "Primary"))
}

fn resume_card(unfinished: &Unfinished, resume_ms: i64, shelf: &Shelf) -> Value {
    let item = &unfinished.item;
    let series = item.series_id.as_deref().and_then(|id| shelf.by_id(id));
    let title = item.title().or_else(|| series?.title);
    let duration_ms = item.run_time_ticks.unwrap_or(0) / TICKS_PER_MS;
    let progress = if duration_ms > 0 {
        (resume_ms * 100 / duration_ms).clamp(1, 99)
    } else {
        0
    };
    json!({
        "itemId": item.id,
        "kind": if item.is_episode() { MediaType::Tv } else { MediaType::Movie },
        "mediaType": if item.is_episode() { MediaType::Tv } else { MediaType::Movie },
        "tmdbId": title.map(|title| title.tmdb_id),
        "seriesId": item.series_id,
        "title": item.series_name.as_ref().or(item.name.as_ref()),
        "label": episode_label(item),
        "episodeName": item.name.as_ref().filter(|_| item.is_episode()),
        "year": item.production_year,
        "imageUrl": still(item),
        "progress": progress,
        "resumeMs": resume_ms,
        "durationMs": duration_ms,
        "playedAt": unfinished.played_at_ms / 1000,
    })
}

struct Dismissal {
    id: String,
    item_id: String,
    ticks: i64,
}

impl App {
    /// Takes these off the list, all of them or none. It is written down first
    /// and confirmed at the end, so a crash halfway hides nothing.
    async fn take_off(
        &self,
        session: &Session,
        viewer: &Viewer,
        places: Vec<Unfinished>,
    ) -> Result<String> {
        let upstream = self.require_upstream()?;
        let series: HashSet<String> = places
            .iter()
            .filter_map(|place| place.item.series_id.clone())
            .collect();
        let series: Vec<String> = series.into_iter().collect();
        let titles: HashMap<String, Title> = self
            .library_items(viewer, &series)
            .await?
            .into_iter()
            .filter_map(|item| Some((item.id.clone(), item.title()?)))
            .collect();
        let operation = random_id();
        let (user_id, shared) = (session.user_id.clone(), operation.clone());
        let dismissals: Vec<Dismissal> = self
            .db
            .write(move |db| {
                let at = now_ms();
                places
                    .into_iter()
                    .map(|place| {
                        let item = &place.item;
                        let series = item.series_id.as_ref();
                        let title = item.title().or_else(|| titles.get(series?).copied());
                        let media_type = if item.is_episode() { "tv" } else { "movie" };
                        let id = random_id();
                        db.execute(
                            "INSERT INTO continue_dismissals (id, user_id, media_type, tmdb_id,
                               item_id, series_id, previous_ticks, previous_played_at,
                               dismissed_at, operation_id, confirmed)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0)",
                            params![
                                id,
                                user_id,
                                media_type,
                                title.map(|title| title.tmdb_id),
                                item.id,
                                item.series_id,
                                place.ticks,
                                place.played_at_ms,
                                at,
                                shared
                            ],
                        )?;
                        Ok(Dismissal {
                            id,
                            item_id: place.item.id,
                            ticks: place.ticks,
                        })
                    })
                    .collect()
            })
            .await?;
        if session.upstream_user_id.is_some() {
            for (at, dismissal) in dismissals.iter().enumerate() {
                let sent = upstream.set_position(viewer, &dismissal.item_id, 0).await;
                let Err(error) = sent else { continue };
                // The one that failed may have arrived all the same.
                for done in &dismissals[..=at] {
                    let back = upstream.set_position(viewer, &done.item_id, done.ticks);
                    if let Err(error) = back.await {
                        eprintln!("a place could not be put back: {error}");
                    }
                }
                let shared = operation.clone();
                self.db
                    .write(move |db| {
                        db.execute(
                            "DELETE FROM continue_dismissals WHERE operation_id = ?1",
                            [shared],
                        )?;
                        Ok(())
                    })
                    .await?;
                return Err(error);
            }
        }
        let (user_id, account) = (session.user_id.clone(), session.upstream_user_id.clone());
        self.db
            .write(move |db| {
                for dismissal in &dismissals {
                    db.execute(
                        "UPDATE continue_dismissals SET confirmed = 1 WHERE id = ?1",
                        [&dismissal.id],
                    )?;
                    // Otherwise the place kept here would bring it back.
                    db.execute(
                        "DELETE FROM watch_progress WHERE user_id = ?1 AND item_id = ?2",
                        [&user_id, &dismissal.item_id],
                    )?;
                    // And so would an older place still on its way.
                    db.execute(
                        "UPDATE playback_reports SET saves_place = 0
                         WHERE upstream_user_id = ?1 AND item_id = ?2",
                        params![account, dismissal.item_id],
                    )?;
                }
                Ok(())
            })
            .await?;
        Ok(operation)
    }
}

/// Everybody's own list changes one thing at a time.
fn turn(app: &App, session: &Session) -> Result<tokio::sync::OwnedMutexGuard<()>> {
    let name = format!("continue:{}", session.user_id);
    app.turns.try_take(name).ok_or(BUSY)
}

pub async fn remove(
    State(app): State<Arc<App>>,
    Path(item_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    require_item_id(&item_id)?;
    let viewer = app.viewer(&session)?;
    App::to_the_end(async move {
        let _turn = turn(&app, &session)?;
        let all = app.unfinished(&session, &viewer).await?;
        let named = |place: &&Unfinished| place.item.id == item_id || place.card() == item_id;
        let Some(card) = all.iter().find(named).map(|place| place.card().to_owned()) else {
            return earlier(&app, &session, item_id).await;
        };
        // Every episode of the show that was started, or the next one takes its place.
        let places: Vec<Unfinished> = all
            .into_iter()
            .filter(|place| place.card() == card)
            .collect();
        let playing = app.playing_now(&session).await?;
        let is_playing = |place: &Unfinished| playing.contains(&place.item.id);
        if playing.contains(&card) || places.iter().any(is_playing) {
            return Err(PLAYING);
        }
        let is_show = places.iter().any(|place| place.item.is_episode());
        let removed = places.len();
        let operation = app.take_off(&session, &viewer, places).await?;
        Ok(Json(json!({
            "ok": true,
            "operationId": operation,
            "kind": if is_show { MediaType::Tv } else { MediaType::Movie },
            "removed": removed,
        })))
    })
    .await
}

/// A second tap on the same card answers as the first one did.
async fn earlier(app: &App, session: &Session, item_id: String) -> Result<Json<Value>> {
    let user_id = session.user_id.clone();
    app.db
        .read(move |db| {
            let last = "SELECT operation_id FROM continue_dismissals
                 WHERE user_id = ?1 AND (item_id = ?2 OR series_id = ?2) AND dismissed_at > ?3
                   AND undone_at IS NULL AND confirmed = 1
                 ORDER BY dismissed_at DESC LIMIT 1";
            let (operation, media_type, count): (Option<String>, Option<String>, i64) = db
                .query_row(
                    &format!(
                        "SELECT MAX(operation_id), MAX(media_type), COUNT(*)
                         FROM continue_dismissals WHERE operation_id = ({last})"
                    ),
                    params![user_id, item_id, now_ms() - UNDO_MS],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?;
            let operation = operation.ok_or(NOT_THERE)?;
            Ok(Json(json!({
                "ok": true,
                "operationId": operation,
                "kind": media_type,
                "removed": count,
            })))
        })
        .await
}

/// How many cards there are, and how many of them are playing.
fn count(all: &[Unfinished], playing: &HashSet<String>) -> (usize, HashSet<String>) {
    let cards: HashSet<&str> = all.iter().map(Unfinished::card).collect();
    let is_playing =
        |place: &&Unfinished| playing.contains(place.card()) || playing.contains(&place.item.id);
    let active = all.iter().filter(is_playing);
    (
        cards.len(),
        active.map(|place| place.card().to_owned()).collect(),
    )
}

pub async fn preview(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let viewer = app.viewer(&session)?;
    let all = app.unfinished(&session, &viewer).await?;
    let playing = app.playing_now(&session).await?;
    let (total, active) = count(&all, &playing);
    let token = random_id();
    let places = all.into_iter();
    let snapshot = Snapshot {
        token: token.clone(),
        places: places
            .map(|place| (place.item.id, (place.ticks, place.played_at_ms)))
            .collect(),
    };
    app.caches
        .snapshots
        .put(session.user_id, Arc::new(snapshot));
    Ok(Json(json!({
        "total": total,
        "removable": total - active.len(),
        "activePlaying": active.len(),
        "snapshot": token,
    })))
}

#[derive(Deserialize)]
pub struct Clear {
    snapshot: String,
}

/// Clears what somebody was shown, and nothing that came since.
pub async fn clear(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Clear>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let viewer = app.viewer(&session)?;
    App::to_the_end(async move {
        let _turn = turn(&app, &session)?;
        let snapshot = app.caches.snapshots.take(&session.user_id);
        let snapshot = snapshot.filter(|snapshot| snapshot.token == body.snapshot);
        let snapshot = snapshot.ok_or(CHANGED)?;
        let mut all = app.unfinished(&session, &viewer).await?;
        let playing = app.playing_now(&session).await?;
        let (total, active) = count(&all, &playing);
        // Something that plays right now moves on all the time, and stays anyway.
        all.retain(|place| !active.contains(place.card()));
        let same = |place: &Unfinished| {
            snapshot.places.get(&place.item.id) == Some(&(place.ticks, place.played_at_ms))
        };
        if !all.iter().all(same) {
            return Err(CHANGED);
        }
        let cleared = total - active.len();
        let operation = if all.is_empty() {
            None
        } else {
            Some(app.take_off(&session, &viewer, all).await?)
        };
        Ok(Json(json!({
            "ok": true,
            "operationId": operation,
            "cleared": cleared,
            "skippedActive": active.len(),
        })))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Undo {
    operation_id: String,
}

struct TakenOff {
    id: String,
    item_id: String,
    ticks: i64,
    played_at_ms: i64,
    at_ms: i64,
    is_undone: bool,
}

pub async fn undo(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Undo>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let viewer = app.viewer(&session)?;
    App::to_the_end(async move {
        let _turn = turn(&app, &session)?;
        let user_id = session.user_id.clone();
        let rows: Vec<TakenOff> = app
            .db
            .read(move |db| {
                Ok(db
                    .prepare(
                        "SELECT id, item_id, previous_ticks, previous_played_at, dismissed_at,
                           undone_at IS NOT NULL
                         FROM continue_dismissals
                         WHERE user_id = ?1 AND operation_id = ?2 AND confirmed = 1",
                    )?
                    .query_map([user_id, body.operation_id], |row| {
                        Ok(TakenOff {
                            id: row.get(0)?,
                            item_id: row.get(1)?,
                            ticks: row.get(2)?,
                            played_at_ms: row.get(3)?,
                            at_ms: row.get(4)?,
                            is_undone: row.get(5)?,
                        })
                    })?
                    .collect::<rusqlite::Result<_>>()?)
            })
            .await?;
        let first = rows.first().ok_or(NOTHING)?;
        if now_ms() - first.at_ms > UNDO_MS {
            return Ok(Json(json!({ "ok": true, "restored": 0, "expired": true })));
        }
        let ids: Vec<String> = rows.iter().map(|row| row.item_id.clone()).collect();
        let items = app.library_items(&viewer, &ids).await?;
        let mut restored = 0;
        for row in rows {
            if row.is_undone {
                restored += 1;
                continue;
            }
            let Some(item) = items.iter().find(|item| item.id == row.item_id) else {
                continue;
            };
            restored += usize::from(put_back(&app, &session, &viewer, row, item).await?);
        }
        Ok(Json(
            json!({ "ok": true, "restored": restored, "expired": false }),
        ))
    })
    .await
}

/// Puts somebody back where they were. False when they have played it since,
/// because then the newer place is the one that counts.
async fn put_back(
    app: &App,
    session: &Session,
    viewer: &Viewer,
    row: TakenOff,
    item: &LibraryItem,
) -> Result<bool> {
    let (user_id, item_id) = (session.user_id.clone(), row.item_id.clone());
    let played_here: bool = app
        .db
        .read(move |db| {
            Ok(db.query_row(
                "SELECT EXISTS (SELECT 1 FROM watch_progress WHERE user_id = ?1 AND item_id = ?2)",
                [user_id, item_id],
                |row| row.get(0),
            )?)
        })
        .await?;
    let linked = session.upstream_user_id.is_some();
    let played_there = linked && (item.position_ticks() != 0 || item.played_at_ms() > row.at_ms);
    if played_here || played_there {
        return Ok(false);
    }
    if linked {
        let upstream = app.require_upstream()?;
        upstream
            .set_position(viewer, &row.item_id, row.ticks)
            .await?;
    }
    let user_id = session.user_id.clone();
    let duration_ms = item.run_time_ticks.unwrap_or(0) / TICKS_PER_MS;
    let name = item.name.clone().unwrap_or_default();
    app.db
        .write(move |db| {
            if !linked {
                db.execute(
                    "INSERT INTO watch_progress (user_id, item_id, title, position_ms, duration_ms,
                       updated_at, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6 / 1000, ?6) ON CONFLICT DO NOTHING",
                    params![
                        user_id,
                        row.item_id,
                        name,
                        row.ticks / TICKS_PER_MS,
                        duration_ms,
                        row.played_at_ms
                    ],
                )?;
            }
            db.execute(
                "UPDATE continue_dismissals SET undone_at = ?2 WHERE id = ?1",
                params![row.id, now_ms()],
            )?;
            Ok(true)
        })
        .await
}
