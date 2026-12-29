//! What somebody watched and what they thought of it. Films they finish here
//! are written down by themselves. Nobody else sees any of it, except a review
//! somebody chooses to show.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use crate::{
    app::App,
    auth::{Me, Session},
    bridges::Synced,
    catalog::own_poster,
    csv,
    error::{Error, Result},
    media::{MediaType, Title},
    upstream::Viewer,
    util::{evening, is_day, line, now, random_id, today},
};

pub const MAX_REVIEW: usize = 10_000;
const MAX_ROWS: usize = 10_000;
const EXPORT_PAGE: usize = 1_000;
/// Films an import may look up in the catalog. Doing it again goes on from there.
const MAX_LOOKUPS: usize = 300;
/// How long a film the catalog did not know is not asked for again.
const MISS_SECONDS: i64 = 60 * 60 * 24;
/// How long a finished film is asked about.
const PROMPT_SECONDS: i64 = 60 * 60 * 24 * 3;
const TICK: Duration = Duration::from_secs(5);
const MAX_ATTEMPTS: i64 = 8;
/// How often putting a place back may fail before the last try.
const MAX_RESTORES: i64 = 4;
const HEADINGS: [&str; 7] = [
    "Date", "Name", "Year", "Rating", "Rewatch", "Review", "Tags",
];

const NOT_OUT_YET: &str = "Letterboxd could not take this film out yet. Strimi will try again.";

const NO_ENTRY: Error = Error::new(
    StatusCode::NOT_FOUND,
    "no_such_entry",
    "That is not in your diary.",
);
const BAD_ENTRY: Error = Error::bad_request("bad_entry", "Check the details and try again.");
const BAD_CSV: Error = Error::bad_request(
    "bad_csv",
    "Choose a CSV file with a Name and a Date column.",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReviewIntent {
    Keep,
    Publish,
    Withdraw,
}

impl ReviewIntent {
    fn as_str(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::Publish => "publish",
            Self::Withdraw => "withdraw",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    id: String,
    user_id: String,
    title: Title,
    name: String,
    year: Option<String>,
    poster: Option<String>,
    item_id: Option<String>,
    device: Option<String>,
    watched_date: String,
    rating: Option<f64>,
    liked: bool,
    rewatch: bool,
    review: Option<String>,
    spoilers: bool,
    published: bool,
    remote_id: Option<String>,
    remote_status: String,
    remote_error: Option<String>,
    undone: bool,
    is_automatic: bool,
    created_at: i64,
    dismissed: bool,
    review_intent: ReviewIntent,
    restore_exhausted: bool,
}

const COLUMNS: &str = "id, user_id, media_type, tmdb_id, title, year, poster, item_id, device_name,
  watched_date, rating, liked, rewatch, review_text, contains_spoilers, review_published,
  remote_entry_id, remote_status, remote_error, undone_at IS NOT NULL,
  play_session_id IS NOT NULL, created_at, dismissed_at IS NOT NULL, review_intent, restore_exhausted";

impl Entry {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        let media_type: String = row.get(2)?;
        Ok(Self {
            id: row.get(0)?,
            user_id: row.get(1)?,
            title: Title {
                media_type: MediaType::parse(&media_type).unwrap_or(MediaType::Movie),
                tmdb_id: row.get(3)?,
            },
            name: row.get(4)?,
            year: row.get(5)?,
            poster: row.get(6)?,
            item_id: row.get(7)?,
            device: row.get(8)?,
            watched_date: row.get(9)?,
            rating: row.get(10)?,
            liked: row.get(11)?,
            rewatch: row.get(12)?,
            review: row.get(13)?,
            spoilers: row.get(14)?,
            published: row.get(15)?,
            remote_id: row.get(16)?,
            remote_status: row.get(17)?,
            remote_error: row.get(18)?,
            undone: row.get(19)?,
            is_automatic: row.get(20)?,
            created_at: row.get(21)?,
            dismissed: row.get(22)?,
            review_intent: match row.get::<_, String>(23)?.as_str() {
                "publish" => ReviewIntent::Publish,
                "withdraw" => ReviewIntent::Withdraw,
                _ => ReviewIntent::Keep,
            },
            restore_exhausted: row.get(24)?,
        })
    }

    /// One entry of one person. Somebody else's is not there at all.
    fn find(db: &Connection, user_id: &str, id: &str) -> Result<Self> {
        db.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM diary_entries WHERE id = ?1 AND user_id = ?2"
        ))?
        .query_row([id, user_id], Self::from_row)
        .optional()?
        .ok_or(NO_ENTRY)
    }

    /// Newest first. `title` narrows it to one film.
    fn all(db: &Connection, user_id: &str, title: Option<Title>) -> Result<Vec<Self>> {
        Ok(db
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM diary_entries
                 WHERE user_id = ?1 AND undone_at IS NULL
                   AND (?2 IS NULL OR (media_type = ?2 AND tmdb_id = ?3))
                 ORDER BY watched_date DESC, created_at DESC, id LIMIT 20000"
            ))?
            .query_map(
                params![
                    user_id,
                    title.map(|title| title.media_type.as_str()),
                    title.map(|title| title.tmdb_id)
                ],
                Self::from_row,
            )?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Taken out here, while the copy in the other diary would not go.
    fn left_behind(db: &Connection, user_id: &str) -> Result<Vec<Self>> {
        Ok(db
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM diary_entries
                 WHERE user_id = ?1 AND undone_at IS NOT NULL AND (restore_exhausted OR
                   (remote_entry_id IS NOT NULL AND remote_error IS NOT NULL))
                 ORDER BY undone_at DESC, id LIMIT 100"
            ))?
            .query_map([user_id], Self::from_row)?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "mediaType": self.title.media_type,
            "tmdbId": self.title.tmdb_id,
            "title": self.name,
            "year": self.year,
            "poster": self.poster,
            "itemId": self.item_id,
            "deviceName": self.device,
            "watchedDate": self.watched_date,
            "rating": self.rating,
            "liked": self.liked,
            "rewatch": self.rewatch,
            "reviewText": self.review,
            "containsSpoilers": self.spoilers,
            "publishReview": self.published,
            "automatic": self.is_automatic,
            "undone": self.undone,
            "inOtherDiary": self.remote_id.is_some(),
            "remoteStatus": self.remote_status,
            "remoteError": if self.restore_exhausted {
                Some("Your watch history could not be restored.")
            } else { self.remote_error.as_deref() },
            "createdAt": self.created_at,
        })
    }

    /// What the other diary gets. A review stays here until it is shown to
    /// others. One that was, and is not any more, is taken out there too.
    fn for_bridge(&self) -> Value {
        let mut entry = json!({
            "tmdbId": self.title.tmdb_id,
            "watchedDate": self.watched_date,
            "rating": self.rating,
            "liked": self.liked,
            "rewatch": self.rewatch,
            "containsSpoilers": self.spoilers,
        });
        entry["entryId"] = json!(self.id);
        match self.review_intent {
            ReviewIntent::Keep => {}
            ReviewIntent::Publish => entry["review"] = json!(self.review),
            ReviewIntent::Withdraw => entry["review"] = Value::Null,
        }
        entry
    }
}

/// Has the worker bring the copy in the other diary up to date.
fn queue_sync(db: &Connection, app: &App, entry_id: &str) -> Result<()> {
    if app.bridges.diary.is_none() {
        return Ok(());
    }
    // Nobody knows whether one that failed halfway arrived. Trying it again by
    // itself could write it down twice, so that takes somebody asking for it.
    db.execute(
        "INSERT INTO diary_syncs (entry_id, next_attempt_at)
         SELECT id, ?2 FROM diary_entries
         WHERE id = ?1 AND (remote_status <> 'failed' OR remote_entry_id IS NOT NULL)
         ON CONFLICT (entry_id) DO UPDATE SET revision = revision + 1, attempts = 0,
           next_attempt_at = excluded.next_attempt_at",
        params![entry_id, now()],
    )?;
    Ok(())
}

impl App {
    /// Has everything sent that failed before, now that somebody has connected
    /// their other diary again. The bridge remembers what it never got an
    /// answer to, so nothing is written down twice over there.
    pub async fn send_failed_entries(&self, user_id: String, auto_on: bool) -> Result<()> {
        self.db
            .write(move |db| {
                let filter = if auto_on {
                    "user_id = ?1 AND undone_at IS NULL AND remote_status = 'failed'"
                } else {
                    "user_id = ?1 AND undone_at IS NULL AND remote_status = 'failed'
                     AND remote_entry_id IS NOT NULL"
                };
                db.execute(
                    &format!(
                        "INSERT INTO diary_syncs (entry_id, next_attempt_at)
                         SELECT id, ?2 FROM diary_entries WHERE {filter}
                         ON CONFLICT (entry_id) DO UPDATE SET revision = revision + 1,
                           attempts = 0, next_attempt_at = excluded.next_attempt_at"
                    ),
                    params![user_id, now()],
                )?;
                db.execute(
                    &format!(
                        "UPDATE diary_entries SET remote_status = 'pending', remote_error = NULL
                         WHERE {filter}"
                    ),
                    [user_id],
                )?;
                Ok(())
            })
            .await?;
        self.finishes.notify_waiters();
        Ok(())
    }
}

pub async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let (entries, left_behind, failures) = app
        .db
        .read(move |db| {
            let entries = Entry::all(db, &session.user_id, None)?;
            let failures = db.prepare("SELECT item_id,finished_at FROM diary_finishes WHERE user_id=?1 AND attempts>=?2")?
                .query_map(params![session.user_id,MAX_ATTEMPTS],|r|Ok(json!({"itemId":r.get::<_,String>(0)?,"finishedAt":r.get::<_,i64>(1)?})))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((entries, Entry::left_behind(db, &session.user_id)?, failures))
        })
        .await?;
    let prompt = entries
        .iter()
        .filter(|entry| {
            entry.is_automatic
                && !entry.dismissed
                && entry.rating.is_none()
                && entry.created_at > now() - PROMPT_SECONDS
        })
        .max_by_key(|entry| entry.created_at);
    let shown = |entries: &[Entry]| entries.iter().map(Entry::json).collect::<Vec<_>>();
    let mut answer = json!({
        "entries": shown(&entries), "pendingPrompt": prompt.map(Entry::json), "leftBehind": shown(&left_behind),
    });
    if !failures.is_empty() {
        answer["failedFinishes"] = json!(failures);
    }
    Ok(Json(answer))
}

pub async fn of_title(
    State(app): State<Arc<App>>,
    Path(tmdb_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let title = Title::parse("movie", &tmdb_id)?;
    let entries = app
        .db
        .read(move |db| Entry::all(db, &session.user_id, Some(title)))
        .await?;
    let entries: Vec<Value> = entries.iter().map(Entry::json).collect();
    Ok(Json(json!({ "entries": entries })))
}

impl App {
    /// The little a page about a title says about somebody's own diary.
    pub async fn diary_summary(&self, session: &Session, title: Title) -> Result<Value> {
        let user_id = session.user_id.clone();
        let entries = self
            .db
            .read(move |db| Entry::all(db, &user_id, Some(title)))
            .await?;
        let Some(last) = entries.first() else {
            return Ok(Value::Null);
        };
        Ok(json!({
            "entryId": last.id,
            "count": entries.len(),
            "lastWatched": last.watched_date,
            "rating": entries.iter().find_map(|entry| entry.rating),
            "liked": entries.iter().any(|entry| entry.liked),
        }))
    }
}

/// Tells a field that was left out from one that was emptied.
fn given<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Change {
    watched_date: Option<String>,
    #[serde(deserialize_with = "given")]
    rating: Option<Option<f64>>,
    liked: Option<bool>,
    rewatch: Option<bool>,
    #[serde(deserialize_with = "given")]
    review_text: Option<Option<String>>,
    contains_spoilers: Option<bool>,
    publish_review: Option<bool>,
    /// They closed the question about it.
    dismissed: Option<bool>,
}

impl Change {
    /// Puts the change into an entry, unless some of it cannot be.
    fn apply(self, entry: &mut Entry, zone: &str) -> Result<()> {
        if let Some(day) = self.watched_date {
            if !is_day(&day) || day > today(now(), zone) || day.as_str() < "1900" {
                return Err(Error::bad_request(
                    "bad_date",
                    "Choose a day that is not in the future.",
                ));
            }
            entry.watched_date = day;
        }
        if let Some(rating) = self.rating {
            let fits = |stars: f64| (0.5..=5.0).contains(&stars) && (stars * 2.0).fract() == 0.0;
            if !rating.is_none_or(fits) {
                return Err(Error::bad_request(
                    "bad_rating",
                    "Give half a star to five stars.",
                ));
            }
            entry.rating = rating;
        }
        entry.liked = self.liked.unwrap_or(entry.liked);
        entry.rewatch = self.rewatch.unwrap_or(entry.rewatch);
        let was_published = entry.published;
        let changed_spoilers = self.contains_spoilers.is_some_and(|v| v != entry.spoilers);
        let changed_text = self
            .review_text
            .as_ref()
            .is_some_and(|v| v != &entry.review);
        entry.spoilers = self.contains_spoilers.unwrap_or(entry.spoilers);
        if let Some(text) = self.review_text {
            let text = text.filter(|text| !text.trim().is_empty());
            let long = |text: &String| text.chars().count() > MAX_REVIEW;
            if text.as_ref().is_some_and(long) {
                return Err(Error::bad_request(
                    "review_too_long",
                    "Use at most 10,000 letters for a review.",
                ));
            }
            // What others can read is never changed without saying so.
            entry.published &= text == entry.review;
            entry.review = text;
        }
        if let Some(published) = self.publish_review {
            if published && entry.review.is_none() {
                return Err(Error::bad_request("no_review", "Write a review first."));
            }
            entry.published = published;
        }
        if entry.published && (!was_published || changed_text || changed_spoilers) {
            entry.review_intent = ReviewIntent::Publish;
        } else if was_published && !entry.published {
            entry.review_intent = ReviewIntent::Withdraw;
        }
        entry.dismissed = self.dismissed.unwrap_or(entry.dismissed);
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewEntry {
    tmdb_id: i64,
    title: String,
    year: Option<String>,
    poster: Option<String>,
    #[serde(flatten)]
    rest: serde_json::Map<String, Value>,
}

fn year(text: Option<String>) -> Result<Option<String>> {
    let text = text.filter(|text| !text.is_empty());
    let fits = |text: &String| text.len() == 4 && text.bytes().all(|b| b.is_ascii_digit());
    let good = text.as_ref().is_none_or(fits);
    good.then_some(text).ok_or(BAD_ENTRY)
}

/// `play` names the sitting an entry comes from, and `before` is what the media
/// server knew about the film until then.
fn insert(
    db: &Connection,
    entry: &Entry,
    play: Option<&str>,
    upstream_play: Option<&str>,
    before: Option<&str>,
) -> Result<bool> {
    let added = db.execute(
        "INSERT INTO diary_entries (id, user_id, media_type, tmdb_id, title, year, poster, item_id,
           play_session_id, device_name, watched_date, rating, liked, rewatch, review_text,
           contains_spoilers, review_published, created_at, updated_at, pre_state_json, review_intent, upstream_play_session_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
           ?18, ?19, ?20, ?21)
         ON CONFLICT DO NOTHING",
        params![
            entry.id,
            entry.user_id,
            entry.title.media_type.as_str(),
            entry.title.tmdb_id,
            entry.name,
            entry.year,
            entry.poster,
            entry.item_id,
            play,
            entry.device,
            entry.watched_date,
            entry.rating,
            entry.liked,
            entry.rewatch,
            entry.review,
            entry.spoilers,
            entry.published,
            entry.created_at,
            before,
            entry.review_intent.as_str(),
            upstream_play
        ],
    )?;
    Ok(added == 1)
}

fn blank(user_id: &str, title: Title, name: String, watched_date: String) -> Entry {
    Entry {
        id: random_id(),
        user_id: user_id.to_owned(),
        title,
        name,
        year: None,
        poster: None,
        item_id: None,
        device: None,
        watched_date,
        rating: None,
        liked: false,
        rewatch: false,
        review: None,
        spoilers: false,
        published: false,
        remote_id: None,
        remote_status: "local".into(),
        remote_error: None,
        review_intent: ReviewIntent::Keep,
        restore_exhausted: false,
        undone: false,
        is_automatic: false,
        created_at: now(),
        dismissed: false,
    }
}

fn has_seen(db: &Connection, user_id: &str, title: Title) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS (SELECT 1 FROM diary_entries
           WHERE user_id = ?1 AND media_type = ?2 AND tmdb_id = ?3 AND undone_at IS NULL)",
        params![user_id, title.media_type.as_str(), title.tmdb_id],
        |row| row.get(0),
    )?)
}

pub async fn create(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<NewEntry>,
) -> Result<(StatusCode, Json<Value>)> {
    let session = app.require_session(&headers).await?;
    let title = Title::new(MediaType::Movie, body.tmdb_id)?;
    let name = line(&body.title, 200).ok_or(BAD_ENTRY)?;
    let change: Change = serde_json::from_value(Value::Object(body.rest)).map_err(|_| BAD_ENTRY)?;
    let zone = session.me.timezone.clone();
    let mut entry = blank(&session.user_id, title, name, evening(now(), &zone));
    entry.year = year(body.year)?;
    entry.poster = match body.poster.filter(|poster| !poster.is_empty()) {
        Some(poster) => Some(own_poster(&poster).ok_or(BAD_ENTRY)?),
        None => None,
    };
    let says_rewatch = change.rewatch.is_some();
    change.apply(&mut entry, &zone)?;
    let shared = Arc::clone(&app);
    let entry = app
        .db
        .write(move |db| {
            if !says_rewatch {
                entry.rewatch = has_seen(db, &entry.user_id, title)?;
            }
            insert(db, &entry, None, None, None)?;
            queue_sync(db, &shared, &entry.id)?;
            Entry::find(db, &entry.user_id, &entry.id)
        })
        .await?;
    app.finishes.notify_waiters();
    Ok((
        StatusCode::CREATED,
        Json(json!({ "ok": true, "entry": entry.json() })),
    ))
}

pub async fn change(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Change>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let shared = Arc::clone(&app);
    let entry = app
        .db
        .write(move |db| {
            let mut entry = Entry::find(db, &session.user_id, &id)?;
            if entry.undone {
                return Err(NO_ENTRY);
            }
            let before = entry.for_bridge();
            body.apply(&mut entry, &session.me.timezone)?;
            db.execute(
                "UPDATE diary_entries SET watched_date = ?2, rating = ?3, liked = ?4, rewatch = ?5,
                   review_text = ?6, contains_spoilers = ?7, review_published = ?8,
                   review_intent = ?9,
                   dismissed_at = CASE WHEN ?10 THEN COALESCE(dismissed_at, ?11) END,
                   updated_at = ?11
                 WHERE id = ?1",
                params![
                    entry.id,
                    entry.watched_date,
                    entry.rating,
                    entry.liked,
                    entry.rewatch,
                    entry.review,
                    entry.spoilers,
                    entry.published,
                    entry.review_intent.as_str(),
                    entry.dismissed,
                    now()
                ],
            )?;
            // Closing the question is nobody else's business.
            if entry.for_bridge() != before {
                queue_sync(db, &shared, &entry.id)?;
            }
            Entry::find(db, &session.user_id, &entry.id)
        })
        .await?;
    app.finishes.notify_waiters();
    Ok(Json(json!({ "ok": true, "entry": entry.json() })))
}

impl App {
    async fn set_undone(
        self: &Arc<Self>,
        user_id: String,
        id: String,
        undone: bool,
        queue: bool,
    ) -> Result<Entry> {
        let app = Arc::clone(self);
        let entry = self
            .db
            .write(move |db| {
                Entry::find(db, &user_id, &id)?;
                // A refusal was about the entry as it stood until now.
                let changed = db.execute(
                    "UPDATE diary_entries SET undone_at = CASE WHEN ?2 THEN ?3 END, updated_at = ?3,
                       remote_error = CASE WHEN remote_entry_id IS NULL THEN remote_error END
                     WHERE id = ?1 AND (undone_at IS NOT NULL) <> ?2",
                    params![id, undone, now()],
                )?;
                if changed > 0 {
                    if undone {
                        disown(db, &id, app.upstream.is_some())?;
                    } else {
                        own(db, &id)?;
                    }
                    if queue {
                        queue_sync(db, &app, &id)?;
                    }
                }
                Entry::find(db, &user_id, &id)
            })
            .await?;
        self.finishes.notify_waiters();
        Ok(entry)
    }
}

/// Whoever this was, it was not them. The same sitting is never written down
/// again, and the media server is to forget it too.
fn disown(db: &Connection, id: &str, can_restore: bool) -> Result<()> {
    db.execute(
        "DELETE FROM watch_progress WHERE (user_id,item_id) IN
        (SELECT user_id,item_id FROM diary_entries WHERE id=?1 AND play_session_id IS NOT NULL
          AND (watch_progress.lease_id=diary_entries.play_session_id
            OR (watch_progress.lease_id IS NULL AND watch_progress.updated_at <= diary_entries.created_at)))",
        [id],
    )?;
    db.execute(
        "UPDATE playback_reports SET saves_place=0, mark_played=0
        WHERE lease_id=(SELECT play_session_id FROM diary_entries WHERE id=?1)",
        [id],
    )?;
    db.execute(
        "INSERT INTO suppressed_sessions (user_id, upstream_item_id, play_session_id, created_at)
         SELECT user_id, item_id, play_session_id, ?2 FROM diary_entries
         WHERE id = ?1 AND item_id IS NOT NULL AND play_session_id IS NOT NULL
         ON CONFLICT DO NOTHING",
        params![id, now()],
    )?;
    db.execute(
        "UPDATE diary_entries SET restore_pending = 1, restore_exhausted = 0, restore_attempts = 0, restore_after = 0
         WHERE id = ?1 AND ?2 AND item_id IS NOT NULL AND play_session_id IS NOT NULL
           AND pre_state_json IS NOT NULL",
        params![id, can_restore],
    )?;
    Ok(())
}

/// It was them after all.
fn own(db: &Connection, id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM suppressed_sessions
         WHERE (user_id, upstream_item_id, play_session_id) IN
           (SELECT user_id, item_id, play_session_id FROM diary_entries WHERE id = ?1)",
        [id],
    )?;
    db.execute(
        "UPDATE diary_entries SET restore_pending = 0, restore_exhausted = 0,
          review_intent = CASE WHEN review_published THEN 'publish' ELSE review_intent END WHERE id = ?1",
        [id],
    )?;
    Ok(())
}

/// Takes an entry out. It is kept, so that the same viewing is not written
/// down again by itself, and so that it can come back.
pub async fn undo(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let entry = app.set_undone(session.user_id, id, true, true).await?;
    Ok(Json(json!({ "ok": true, "entry": entry.json() })))
}

pub async fn restore(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let entry = app.set_undone(session.user_id, id, false, true).await?;
    Ok(Json(json!({ "ok": true, "entry": entry.json() })))
}

pub async fn export(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response> {
    let session = app.require_session(&headers).await?;
    // A single SQLite cursor pins the read snapshot for all pages, even if
    // the viewer edits the diary during the export.
    let table = app
        .db
        .read(move |db| {
            let mut query = db.prepare(&format!(
                "SELECT {COLUMNS} FROM diary_entries
            WHERE user_id = ?1 AND undone_at IS NULL AND media_type = 'movie'
            ORDER BY watched_date DESC, created_at DESC, id"
            ))?;
            let mut rows = query.query_map([session.user_id], Entry::from_row)?;
            let mut table = csv::row(&HEADINGS);
            loop {
                let page = rows
                    .by_ref()
                    .take(EXPORT_PAGE)
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                if page.is_empty() {
                    break;
                }
                for entry in page {
                    table += &csv::row(&[
                        entry.watched_date.as_str(),
                        &entry.name,
                        entry.year.as_deref().unwrap_or_default(),
                        &entry
                            .rating
                            .map(|stars| stars.to_string())
                            .unwrap_or_default(),
                        if entry.rewatch { "Yes" } else { "" },
                        entry.review.as_deref().unwrap_or_default(),
                        "",
                    ]);
                }
            }
            Ok(table)
        })
        .await?;
    let headers = [
        (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
        (
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"strimi-diary.csv\"",
        ),
    ];
    Ok((headers, table).into_response())
}

struct Imported {
    row: usize,
    name: String,
    year: Option<String>,
    day: String,
    tmdb_id: Option<i64>,
    rating: Option<f64>,
    rewatch: bool,
    review: Option<String>,
}

/// Reads the table another diary gives people. Rows without a film or a day
/// are left out, and which ones is said.
fn read_table(text: &str, last_day: &str) -> Result<(Vec<Imported>, Vec<usize>)> {
    let mut rows = csv::parse(text).ok_or(BAD_CSV)?.into_iter();
    let headings: Vec<String> = rows
        .next()
        .ok_or(BAD_CSV)?
        .iter()
        .map(|heading| heading.trim().to_ascii_lowercase().replace([' ', '_'], ""))
        .collect();
    let column = |names: &[&str]| {
        (names.iter()).find_map(|name| headings.iter().position(|heading| heading == name))
    };
    let name = column(&["name", "title"]).ok_or(BAD_CSV)?;
    // `Date` is when it was written down. The day it was watched is better.
    let days = [column(&["watcheddate"]), column(&["date"])];
    if days.iter().all(Option::is_none) {
        return Err(BAD_CSV);
    }
    let [years, ids, ratings, rewatches, reviews] = [
        column(&["year"]),
        column(&["tmdbid"]),
        column(&["rating"]),
        column(&["rewatch"]),
        column(&["review"]),
    ];
    let (mut found, mut bad) = (Vec::new(), Vec::new());
    for (at, row) in rows.enumerate() {
        if at >= MAX_ROWS {
            return Err(Error::bad_request(
                "too_many_rows",
                "Import at most 10,000 films at a time.",
            ));
        }
        let cell = |column: Option<usize>| -> Option<&str> {
            let text = row.get(column?)?.trim();
            (!text.is_empty()).then_some(text)
        };
        let day = days
            .iter()
            .find_map(|day| cell(*day).filter(|day| is_day(day)));
        let stars = cell(ratings).and_then(|text| text.parse::<f64>().ok());
        let film = cell(Some(name)).and_then(|text| line(text, 200));
        // Two for the headings and for counting from one, as a spreadsheet does.
        let row_number = at + 2;
        let (Some(name), Some(day)) = (film, day.filter(|day| *day <= last_day)) else {
            bad.push(row_number);
            continue;
        };
        found.push(Imported {
            row: row_number,
            name,
            year: cell(years)
                .filter(|year| year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()))
                .map(str::to_owned),
            day: day.to_owned(),
            tmdb_id: cell(ids)
                .and_then(|id| id.parse().ok())
                .filter(|id| crate::media::is_tmdb_id(*id)),
            rating: stars
                .filter(|stars| (0.5..=5.0).contains(stars) && (stars * 2.0).fract() == 0.0),
            rewatch: cell(rewatches).is_some_and(|text| {
                matches!(text.to_ascii_lowercase().as_str(), "yes" | "true" | "1")
            }),
            review: cell(reviews).map(|text| text.chars().take(MAX_REVIEW).collect()),
        });
    }
    Ok((found, bad))
}

type Named = (String, Option<String>);

impl App {
    /// Which of these the catalog did not know a short while ago.
    async fn missed_lately(&self, films: Vec<Named>) -> Result<HashSet<Named>> {
        self.db
            .read(move |db| {
                let mut asked = db.prepare_cached(
                    "SELECT EXISTS (SELECT 1 FROM catalog_import_misses
                       WHERE title_key = ?1 AND year = ?2 AND expires_at > ?3)",
                )?;
                let mut missed = HashSet::new();
                for (name, year) in films {
                    let film = params![name, year.as_deref().unwrap_or_default(), now()];
                    if asked.query_row(film, |row| row.get(0))? {
                        missed.insert((name, year));
                    }
                }
                Ok(missed)
            })
            .await
    }

    async fn remember_missed(&self, films: Vec<Named>) -> Result<()> {
        self.db
            .write(move |db| {
                let at = now();
                db.execute(
                    "DELETE FROM catalog_import_misses WHERE expires_at <= ?1",
                    [at],
                )?;
                for (name, year) in films {
                    db.execute(
                        "INSERT INTO catalog_import_misses (title_key, year, expires_at)
                         VALUES (?1, ?2, ?3)
                         ON CONFLICT DO UPDATE SET expires_at = excluded.expires_at",
                        params![name, year.unwrap_or_default(), at + MISS_SECONDS],
                    )?;
                }
                Ok(())
            })
            .await
    }
}

/// Brings in a table from another diary. Doing it twice changes nothing.
pub async fn import(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: String,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let (rows, bad) = read_table(&body, &today(now(), &session.me.timezone))?;
    // A film is found by its name and year: in their diary, in the library, and
    // at last in the catalog, which is slow for a long list.
    let named = |name: &str, year: Option<&str>| (name.to_lowercase(), year.map(str::to_owned));
    let mut known: HashMap<Named, (i64, Option<String>)> = HashMap::new();
    let viewer = app.viewer(&session)?;
    for item in app.shelf(&viewer, false).await?.items() {
        if let Some(title) = item.title.filter(|title| title.is_movie()) {
            let year = item.year.map(|year| year.to_string());
            known.insert(named(&item.name, year.as_deref()), (title.tmdb_id, None));
        }
    }
    let user_id = session.user_id.clone();
    let theirs = app
        .db
        .read(move |db| Entry::all(db, &user_id, None))
        .await?;
    for entry in theirs {
        let key = named(&entry.name, entry.year.as_deref());
        known.insert(key, (entry.title.tmdb_id, entry.poster));
    }
    let asked = rows
        .iter()
        .map(|row| named(&row.name, row.year.as_deref()))
        .collect();
    let mut not_found = app.missed_lately(asked).await?;
    let (mut lookups, mut left, mut missed) = (0, 0, Vec::new());
    let mut films = Vec::new();
    for row in rows {
        let key = named(&row.name, row.year.as_deref());
        let film = match (row.tmdb_id, known.get(&key)) {
            (Some(id), _) => Some((id, None)),
            (None, Some(film)) => Some(film.clone()),
            (None, None) if not_found.contains(&key) || app.catalog.is_none() => None,
            (None, None) if lookups >= MAX_LOOKUPS => {
                left += 1;
                continue;
            }
            (None, None) => {
                lookups += 1;
                match app.film_named(&row.name, row.year.as_deref()).await {
                    Ok(Some(brief)) => Some((brief.title.tmdb_id, brief.poster)),
                    Ok(None) => {
                        missed.push(key.clone());
                        None
                    }
                    Err(error) => {
                        app.remember_missed(missed).await?;
                        return Err(error);
                    }
                }
            }
        };
        match film {
            Some(film) => {
                known.insert(key, film.clone());
                films.push((row, film));
            }
            None => {
                not_found.insert(key);
                films.push((row, (0, None)));
            }
        }
    }
    app.remember_missed(missed).await?;
    let user_id = session.user_id;
    let (mut unmatched, mut to_add) = (Vec::new(), Vec::new());
    for (row, film) in films {
        if film.0 == 0 {
            unmatched.push(json!({ "row": row.row, "name": row.name, "year": row.year }));
        } else {
            to_add.push((row, film));
        }
    }
    let (imported, skipped) = app
        .db
        .write(move |db| {
            let (mut imported, mut skipped) = (0, 0);
            // Read oldest first, so that what was seen before is there already.
            to_add.sort_by(|(a, _), (b, _)| a.day.cmp(&b.day));
            let mut occurrences = HashMap::new();
            for (row, (tmdb_id, poster)) in to_add {
                let title = Title {
                    media_type: MediaType::Movie,
                    tmdb_id,
                };
                // One that was undone counts too. They took it out on purpose.
                let key = (tmdb_id, row.day.clone(), row.rating.map(f64::to_bits), row.rewatch, row.review.clone());
                let occurrence = occurrences.entry(key).or_insert(0_i64);
                *occurrence += 1;
                let there: i64 = db.prepare_cached(
                    "SELECT count(*) FROM diary_entries WHERE user_id=?1 AND media_type='movie'
                       AND tmdb_id=?2 AND watched_date=?3 AND rating IS ?4 AND rewatch=?5 AND review_text IS ?6"
                )?.query_row(params![user_id, tmdb_id, row.day, row.rating, row.rewatch, row.review], |r|r.get(0))?;
                if there >= *occurrence {
                    skipped += 1;
                    continue;
                }
                let mut entry = blank(&user_id, title, row.name, row.day);
                entry.year = row.year;
                entry.poster = poster;
                entry.rating = row.rating;
                entry.rewatch = row.rewatch;
                entry.review = row.review;
                // Not sent on: this is most likely where it came from.
                insert(db, &entry, None, None, None)?;
                imported += 1;
            }
            Ok((imported, skipped))
        })
        .await?;
    Ok(Json(json!({
        "ok": true,
        "imported": imported,
        "alreadyThere": skipped,
        "notFound": unmatched,
        "unreadableRows": bad,
        // More than one go could look up. The same file again goes on from here.
        "left": left,
    })))
}

/// Remembers that somebody finished something. Which film it is, or whether it
/// is one, has to be asked of the media server, so that comes later. A play is
/// one sitting: changing the quality halfway does not make it another.
pub fn queue_finish(db: &Connection, lease_id: &str, at: i64) -> Result<()> {
    db.execute(
        "INSERT INTO diary_finishes (user_id, item_id, play_session_id, finished_at,
           next_attempt_at, movie_tmdb_id, pre_state_json, upstream_play_session_id)
         SELECT user_id, item_id, lease_id, ?2, ?2, movie_tmdb_id, pre_state_json, play_session_id
         FROM watch_leases WHERE lease_id = ?1 AND coalesce(item_kind,'Movie') IN ('Movie','')
         ON CONFLICT DO NOTHING",
        params![lease_id, at],
    )?;
    Ok(())
}

pub async fn run(app: Arc<App>) {
    async fn repeat(app: &Arc<App>, work: impl AsyncFn(&Arc<App>) -> Result<()>) {
        loop {
            let wake = app.finishes.notified();
            tokio::pin!(wake);
            wake.as_mut().enable();
            if let Err(error) = work(app).await {
                eprintln!("error: keeping the diary: {error}");
            }
            let _ = tokio::time::timeout(TICK, wake).await;
        }
    }
    tokio::join!(
        repeat(&app, write_down),
        repeat(&app, restore_places),
        repeat(&app, sync)
    );
}

struct Finish {
    user_id: String,
    item_id: String,
    play: String,
    at: i64,
    account: Option<String>,
    device: Option<String>,
    movie: Option<i64>,
    before: Option<String>,
    upstream_play: Option<String>,
}

/// Writes down the films that were just finished.
pub async fn write_down(app: &Arc<App>) -> Result<()> {
    if app.upstream.is_none() {
        return Ok(());
    }
    let due: Vec<Finish> = app
        .db
        .read(|db| {
            Ok(db
                .prepare_cached(
                    "SELECT f.user_id, f.item_id, f.play_session_id, f.finished_at,
                       u.upstream_user_id, s.label, f.movie_tmdb_id, f.pre_state_json,
                       COALESCE(f.upstream_play_session_id, l.play_session_id)
                     FROM diary_finishes f JOIN users u ON u.id = f.user_id
                       LEFT JOIN watch_leases l ON l.lease_id = f.play_session_id
                       LEFT JOIN sessions s ON s.id = l.session_id
                     WHERE f.next_attempt_at <= ?1 AND f.attempts < ?2 AND NOT EXISTS (
                       SELECT 1 FROM diary_finishes older
                       WHERE older.attempts < ?2 AND older.user_id = f.user_id AND older.item_id = f.item_id
                         AND (older.finished_at, older.play_session_id) < (f.finished_at, f.play_session_id))
                     ORDER BY f.finished_at, f.play_session_id LIMIT 20",
                )?
                .query_map(params![now(), MAX_ATTEMPTS], |row| {
                    Ok(Finish {
                        user_id: row.get(0)?,
                        item_id: row.get(1)?,
                        play: row.get(2)?,
                        at: row.get(3)?,
                        account: row.get(4)?,
                        device: row.get(5)?,
                        movie: row.get(6)?,
                        before: row.get(7)?,
                        upstream_play: row.get(8)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    crate::worker::deliver(app, due, |app, finish| async move {
        let upstream = app.require_upstream()?;
        let _turn = app
            .turns
            .wait(format!("finish:{}:{}", finish.user_id, finish.item_id))
            .await;
        let shared = app
            .config
            .upstream
            .as_ref()
            .and_then(|media| media.user_id.clone());
        let viewer = Viewer {
            user_id: finish.account.clone().or(shared),
            device_id: "strimi".into(),
        };
        let query = [("ids", finish.item_id.as_str()), ("fields", "ProviderIds")];
        let found = upstream.library(&viewer, &query).await;
        if let Err(error) = &found {
            eprintln!("a finished film could not be looked up: {error}");
        }
        let shared = Arc::clone(&app);
        app.db
            .write(move |db| match found {
                Ok(items) => {
                    let Some(film) = items.into_iter().find(|item| item.id == finish.item_id)
                    else {
                        return forget_finish(db, &finish, false);
                    };
                    if film.kind == "Episode" && finish.movie.is_none() {
                        return forget_finish(db, &finish, true);
                    }
                    if let Some(title) = film
                        .title()
                        .filter(|t| t.is_movie() && finish.movie.is_none_or(|n| n == t.tmdb_id))
                    {
                        let length = film.run_time_ticks.unwrap_or(0) / 10_000_000;
                        let name = film.name.unwrap_or_default();
                        let year = film.production_year.map(|year| year.to_string());
                        log_finish(db, &shared, &finish, title, name, year, length)?;
                    } else {
                        return forget_finish(db, &finish, false);
                    }
                    forget_finish(db, &finish, true)
                }
                Err(_) => forget_finish(db, &finish, false),
            })
            .await?;
        app.finishes.notify_waiters();
        Ok(())
    })
    .await
}

fn forget_finish(db: &Connection, finish: &Finish, done: bool) -> Result<()> {
    let row = params![finish.user_id, finish.item_id, finish.play, now()];
    if !done {
        db.execute(
            "UPDATE diary_finishes
             SET attempts = attempts + 1, next_attempt_at = ?4 + (30 << attempts)
             WHERE user_id = ?1 AND item_id = ?2 AND play_session_id = ?3",
            row,
        )?;
    }
    if done {
        db.execute(
            "DELETE FROM diary_finishes WHERE user_id=?1 AND item_id=?2 AND play_session_id=?3",
            params![finish.user_id, finish.item_id, finish.play],
        )?;
    }
    Ok(())
}

fn log_finish(
    db: &Connection,
    app: &App,
    finish: &Finish,
    title: Title,
    name: String,
    year: Option<String>,
    length: i64,
) -> Result<()> {
    // Opening the last minutes again is not watching it again. That takes at
    // least half as long as the film does, and an undone entry stays undone.
    let just_now: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM diary_entries WHERE user_id = ?1 AND item_id = ?2
           AND play_session_id IS NOT NULL AND created_at > ?3)",
        params![finish.user_id, finish.item_id, finish.at - length / 2],
        |row| row.get(0),
    )?;
    let Some(me) = Me::find(db, &finish.user_id)?.filter(|_| !just_now) else {
        return Ok(());
    };
    let mut entry = blank(
        &finish.user_id,
        title,
        name,
        evening(finish.at, &me.timezone),
    );
    entry.year = year;
    entry.poster = Some(format!(
        "/api/library/image/{}?kind=Primary&w=342",
        finish.item_id
    ));
    entry.item_id = Some(finish.item_id.clone());
    entry.device.clone_from(&finish.device);
    entry.rewatch = has_seen(db, &finish.user_id, title)?;
    entry.created_at = finish.at;
    if insert(
        db,
        &entry,
        Some(&finish.play),
        finish.upstream_play.as_deref(),
        finish.before.as_deref(),
    )? {
        queue_sync(db, app, &entry.id)?;
    }
    Ok(())
}

/// A film somebody watched to its end in another app, as the media server
/// tells it.
pub struct Viewing {
    pub item_id: String,
    pub title: Title,
    pub name: String,
    pub year: Option<String>,
    pub device: Option<String>,
    pub play: String,
    pub finished_at: i64,
    /// What it knew about the film before they began, in JSON.
    pub before: Option<String>,
}

/// Writes one down, unless that sitting is known already. Returns the entry.
pub fn log_viewing(
    db: &Connection,
    app: &App,
    me: &Me,
    viewing: &Viewing,
) -> Result<Option<String>> {
    // What plays in Strimi itself is told by its own player, and the media
    // server hears about it too.
    let known: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM suppressed_sessions
             WHERE user_id = ?1 AND upstream_item_id = ?2 AND play_session_id = ?3)
           OR EXISTS (SELECT 1 FROM diary_entries
             WHERE user_id = ?1 AND item_id = ?2 AND (play_session_id = ?3 OR upstream_play_session_id = ?3))
           OR EXISTS (SELECT 1 FROM watch_leases
             WHERE user_id = ?1 AND item_id = ?2 AND play_session_id = ?3)",
        params![me.id, viewing.item_id, viewing.play],
        |row| row.get(0),
    )?;
    if known {
        return Ok(None);
    }
    let mut entry = blank(
        &me.id,
        viewing.title,
        viewing.name.clone(),
        evening(viewing.finished_at, &me.timezone),
    );
    entry.year.clone_from(&viewing.year);
    entry.poster = Some(format!(
        "/api/library/image/{}?kind=poster&w=320",
        viewing.item_id
    ));
    entry.item_id = Some(viewing.item_id.clone());
    entry.device.clone_from(&viewing.device);
    entry.rewatch = has_seen(db, &me.id, viewing.title)?;
    entry.created_at = viewing.finished_at;
    if !insert(
        db,
        &entry,
        Some(&viewing.play),
        Some(&viewing.play),
        viewing.before.as_deref(),
    )? {
        return Ok(None);
    }
    queue_sync(db, app, &entry.id)?;
    Ok(Some(entry.id))
}

struct Restore {
    account: String,
    item_id: String,
    play: String,
    before: String,
    undone_at: i64,
}

/// Has the media server forget the viewings that were taken out.
pub async fn restore_places(app: &Arc<App>) -> Result<()> {
    if app.upstream.is_none() {
        return Ok(());
    }
    let due: Vec<String> = app
        .db
        .read(|db| {
            Ok(db
                .prepare_cached(
                    "SELECT d.id FROM diary_entries d JOIN users u ON u.id = d.user_id
                     WHERE d.restore_pending = 1 AND d.restore_after <= ?1
                       AND u.upstream_user_id IS NOT NULL
                     ORDER BY d.restore_after LIMIT 20",
                )?
                .query_map([now()], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    crate::worker::deliver(app, due, |app, id| async move {
        let upstream = app.require_upstream()?;
        // Read only now, because it may have been brought back meanwhile.
        let entry_id = id.clone();
        let restore = app
            .db
            .read(move |db| {
                Ok(db
                    .prepare_cached(
                        "SELECT u.upstream_user_id, d.item_id,
                           COALESCE(d.upstream_play_session_id, l.play_session_id, d.play_session_id),
                           d.pre_state_json, d.undone_at
                         FROM diary_entries d JOIN users u ON u.id = d.user_id
                         LEFT JOIN watch_leases l ON l.lease_id = d.play_session_id
                         WHERE d.id = ?1 AND d.restore_pending = 1 AND d.undone_at IS NOT NULL
                           AND u.upstream_user_id IS NOT NULL",
                    )?
                    .query_row([entry_id], |row| {
                        Ok(Restore {
                            account: row.get(0)?,
                            item_id: row.get(1)?,
                            play: row.get(2)?,
                            before: row.get(3)?,
                            undone_at: row.get(4)?,
                        })
                    })
                    .optional()?)
            })
            .await?;
        let Some(restore) = restore else {
            return Ok(());
        };
        let before: Value = serde_json::from_str(&restore.before)
            .map_err(|_| Error::Internal("a kept place cannot be read".into()))?;
        let body = json!({
            "jellyfinUserId": restore.account,
            "jellyfinItemId": restore.item_id,
            "preState": before,
            "playSessionId": restore.play,
        });
        let settled = match upstream.restore_watch_state(&body).await {
            Ok(reply) if reply.status().is_success() => true,
            Ok(reply)
                if matches!(reply.status().as_u16(), 404 | 410)
                    && reply
                        .headers()
                        .get("x-strimi-bridge")
                        .is_some_and(|v| v == "1") =>
            {
                #[derive(Deserialize)]
                struct Missing {
                    reason: String,
                }
                reply.json::<Missing>().await.is_ok_and(|body| {
                    matches!(body.reason.as_str(), "item_not_found" | "user_not_found")
                })
            }
            Ok(_) => false,
            Err(error) => {
                eprintln!("a place was not put back: {error}");
                false
            }
        };
        app.db
            .write(move |db| {
                db.execute(
                    "UPDATE diary_entries SET
                       restore_pending = NOT (?3 OR restore_attempts >= ?4),
                       restore_exhausted = NOT ?3 AND restore_attempts >= ?4,
                       restore_after = CASE WHEN ?3 THEN 0 ELSE ?5 + (30 << restore_attempts) END,
                       restore_attempts = restore_attempts + NOT ?3
                     WHERE id = ?1 AND undone_at = ?2 AND restore_pending = 1",
                    params![id, restore.undone_at, settled, MAX_RESTORES, now()],
                )?;
                Ok(())
            })
            .await?;
        if settled {
            app.caches.shelves.clear();
        }
        Ok(())
    })
    .await
}

/// Brings the other diaries up to date.
async fn sync(app: &Arc<App>) -> Result<()> {
    let due: Vec<String> = app
        .db
        .read(|db| {
            Ok(db
                .prepare_cached(
                    "SELECT entry_id FROM diary_syncs WHERE next_attempt_at <= ?1
                     ORDER BY next_attempt_at LIMIT 20",
                )?
                .query_map([now()], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    crate::worker::deliver(app, due, |app, id| async move {
        sync_entry(&app, id, false).await
    })
    .await
}

/// Sends one entry to the other diary. `wanted` is for when somebody asked for
/// exactly this, whatever they chose for all of them.
async fn sync_entry(app: &Arc<App>, id: String, wanted: bool) -> Result<()> {
    // The worker and somebody's own button must not both write it down.
    let _turn = app.turns.wait(format!("diary:{id}")).await;
    let entry_id = id.clone();
    let (entry, revision) = app
        .db
        .read(move |db| {
            let entry = db
                .prepare_cached(&format!(
                    "SELECT {COLUMNS} FROM diary_entries WHERE id = ?1"
                ))?
                .query_row([&entry_id], Entry::from_row)
                .optional()?
                .ok_or(NO_ENTRY)?;
            let revision: Option<i64> = db
                .query_row(
                    "SELECT revision FROM diary_syncs WHERE entry_id = ?1",
                    [&entry_id],
                    |row| row.get(0),
                )
                .optional()?;
            Ok((entry, revision))
        })
        .await?;
    if revision.is_none() && !wanted {
        // Somebody's button was quicker.
        return Ok(());
    }
    let content = (!entry.undone && entry.title.is_movie()).then(|| entry.for_bridge());
    let not_yet = content.is_none().then_some(NOT_OUT_YET);
    let result = app
        .sync_diary(
            &entry.user_id,
            &entry.id,
            entry.remote_id.as_deref(),
            content,
            wanted,
        )
        .await;
    app.db
        .write(move |db| {
            let say = |status: &str, error: Option<&str>| {
                db.execute(
                    "UPDATE diary_entries SET remote_status = ?2, remote_error = ?3 WHERE id = ?1",
                    params![id, status, error],
                )
            };
            match &result {
                Synced::Done(remote_id) => {
                    db.execute(
                        "UPDATE diary_entries SET remote_entry_id = ?2 WHERE id = ?1",
                        params![id, remote_id],
                    )?;
                    let status = if remote_id.is_some() {
                        "synced"
                    } else {
                        "local"
                    };
                    say(status, None)?;
                    // A delayed response cannot clear a newer edit.
                    db.execute(
                        "UPDATE diary_entries SET review_intent = 'keep' WHERE id = ?1
                         AND (SELECT revision FROM diary_syncs WHERE entry_id = ?1) IS ?2",
                        params![id, revision],
                    )?;
                }
                Synced::NotWanted => {
                    say("local", None)?;
                }
                Synced::Failed(message) => {
                    say("failed", Some(message))?;
                }
                Synced::Later(wait) => {
                    say("pending", not_yet)?;
                    // A button that did not get through is tried again as well.
                    db.execute(
                        "INSERT INTO diary_syncs (entry_id, attempts, next_attempt_at)
                         VALUES (?1, 1, ?2)
                         ON CONFLICT (entry_id) DO UPDATE SET attempts = attempts + 1,
                           next_attempt_at = ?3 + MAX(?4, 30 << attempts)",
                        params![id, now() + 30, now(), wait.unwrap_or(0).clamp(0, 86_400)],
                    )?;
                    let over = db.execute(
                        "DELETE FROM diary_syncs WHERE entry_id = ?1 AND attempts >= ?2",
                        params![id, MAX_ATTEMPTS],
                    )?;
                    if over > 0 {
                        say("failed", Some("Letterboxd could not be reached."))?;
                    }
                    return Ok(());
                }
            }
            // One changed meanwhile is sent once more.
            db.execute(
                "DELETE FROM diary_syncs WHERE entry_id = ?1 AND revision = ?2",
                params![id, revision],
            )?;
            Ok(())
        })
        .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Which {
    entry_id: String,
}

/// Sends one entry now, for somebody who asks for it.
pub async fn sync_now(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Which>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    app.require_diary_bridge()?;
    let (user_id, id) = (session.user_id.clone(), body.entry_id.clone());
    let entry = app
        .db
        .read(move |db| Entry::find(db, &user_id, &id))
        .await?;
    if entry.undone {
        return Err(NO_ENTRY);
    }
    let entry = finish_sync(app, session.user_id, body.entry_id).await?;
    let fine = entry.remote_status == "synced";
    Ok(Json(json!({ "ok": fine, "entry": entry.json() })))
}

/// Takes one entry out here and there, now. It is only said to be removed once
/// the other diary has let go of it.
pub async fn sync_undo(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Which>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    app.require_diary_bridge()?;
    let user_id = session.user_id.clone();
    app.set_undone(user_id, body.entry_id.clone(), true, false)
        .await?;
    let entry = finish_sync(app, session.user_id, body.entry_id).await?;
    let pending = entry.remote_status == "pending";
    Ok(Json(if entry.remote_id.is_none() {
        json!({ "ok": true, "status": "removed", "entry": entry.json() })
    } else {
        json!({
            "ok": false,
            "pending": pending,
            "status": if pending { "pending" } else { "failed" },
            "message": entry.remote_error,
            "entry": entry.json(),
        })
    }))
}

async fn finish_sync(app: Arc<App>, user_id: String, id: String) -> Result<Entry> {
    App::to_the_end(async move {
        sync_entry(&app, id.clone(), true).await?;
        app.db.read(move |db| Entry::find(db, &user_id, &id)).await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> Entry {
        let title = Title {
            media_type: MediaType::Movie,
            tmdb_id: 1,
        };
        blank("ada", title, "Harbour Lights".into(), "2026-01-02".into())
    }

    fn changed(entry: &mut Entry, change: Value) -> Result<()> {
        let change: Change = serde_json::from_value(change).unwrap();
        change.apply(entry, "UTC")
    }

    #[test]
    fn a_change_only_touches_what_it_names() {
        let mut it = entry();
        changed(&mut it, json!({ "rating": 3.5, "reviewText": "Fine." })).unwrap();
        changed(&mut it, json!({ "publishReview": true })).unwrap();
        changed(&mut it, json!({ "liked": true })).unwrap();
        assert_eq!((it.rating, it.liked, it.published), (Some(3.5), true, true));
        // The same words again change nothing. New ones are not shown by themselves.
        changed(&mut it, json!({ "reviewText": "Fine." })).unwrap();
        assert!(it.published);
        changed(&mut it, json!({ "reviewText": "Better." })).unwrap();
        assert!(!it.published);
        changed(&mut it, json!({ "rating": null, "reviewText": null })).unwrap();
        assert_eq!((it.rating, it.review.as_deref()), (None, None));
        for bad in [
            json!({ "rating": 0 }),
            json!({ "rating": 5.5 }),
            json!({ "rating": 3.2 }),
            json!({ "watchedDate": "2999-01-01" }),
            json!({ "watchedDate": "2026-02-30" }),
            json!({ "publishReview": true }),
            json!({ "reviewText": "x".repeat(MAX_REVIEW + 1) }),
        ] {
            assert!(changed(&mut it, bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_private_review_stays_here() {
        let mut it = entry();
        it.remote_id = Some("there".into());
        changed(&mut it, json!({"reviewText":"Mine."})).unwrap();
        assert!(it.for_bridge().get("review").is_none());
        changed(&mut it, json!({"publishReview":true})).unwrap();
        assert_eq!(it.for_bridge()["review"], "Mine.");
        changed(&mut it, json!({"reviewText":null})).unwrap();
        changed(
            &mut it,
            json!({"reviewText":"Draft", "publishReview":false}),
        )
        .unwrap();
        assert_eq!(it.for_bridge().get("review"), Some(&Value::Null));
    }

    #[test]
    fn reviews_count_unicode_scalars() {
        let mut it = entry();
        for text in [
            "🍿".repeat(MAX_REVIEW),
            format!("{}🍿", "a".repeat(MAX_REVIEW - 1)),
        ] {
            changed(&mut it, json!({"reviewText":text})).unwrap();
            assert!(changed(&mut it, json!({"reviewText":format!("{text}🍿")})).is_err());
        }
    }

    #[test]
    fn tables_from_other_diaries_are_read() {
        let table = "Date,Name,Year,Letterboxd URI,Rating,Rewatch,Tags,Watched Date\n\
            2026-01-05,Harbour Lights,2019,https://x,4.5,Yes,,2026-01-02\n\
            2026-01-05,,2019,,,,,\n\
            2999-01-05,Tomorrow,2019,,,,,\n\
            2026-01-06,Night Ferry,19,,9,,,\n";
        let (rows, bad) = read_table(table, "2026-12-29").unwrap();
        assert_eq!(bad, [3, 4]);
        assert_eq!(
            (rows[0].day.as_str(), rows[0].rating),
            ("2026-01-02", Some(4.5))
        );
        assert!(rows[0].rewatch);
        assert_eq!((rows[1].day.as_str(), rows[1].rating), ("2026-01-06", None));
        assert_eq!(rows[1].year, None);
        for bad in ["", "Name\nx", "Date,\"Name", "Date,Year\n1,2"] {
            assert!(read_table(bad, "2026-12-29").is_err(), "{bad}");
        }
    }
}
