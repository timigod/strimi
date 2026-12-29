//! The part of the move from the first Strimi that is about films and shows:
//! diaries, what people asked for, and what they took off Continue Watching.

use std::collections::HashSet;

use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, Nonce, Payload},
};
use rusqlite::{Connection, Row, params};
use serde_json::json;

use crate::{
    catalog::own_poster,
    error::Result,
    migrate_v1::Summary,
    util::{is_day, today},
};

/// Opens the reviews of the old database, which are sealed there.
pub type ReviewKey = [u8; 32];

struct Entry {
    id: String,
    friend: String,
    tmdb_id: i64,
    media_type: String,
    title: String,
    year: Option<String>,
    poster: Option<String>,
    item_id: Option<String>,
    play_session_id: Option<String>,
    device_name: Option<String>,
    watched_date: String,
    rating: Option<f64>,
    liked: bool,
    rewatch: bool,
    review: Option<String>,
    /// There is a review, and it stays behind because it cannot be opened.
    is_sealed: bool,
    contains_spoilers: bool,
    review_published: bool,
    remote_entry_id: Option<String>,
    remote_status: &'static str,
    remote_error: Option<String>,
    dismissed_at: Option<i64>,
    created_at: i64,
    updated_at: i64,
}

struct Wish {
    friend: String,
    media_type: String,
    tmdb_id: i64,
    created_at: i64,
    done_at: Option<i64>,
}

struct Requester {
    friend: String,
    media_type: String,
    tmdb_id: i64,
    added_at: i64,
}

struct Dismissal {
    id: String,
    friend: String,
    media_type: String,
    tmdb_id: Option<i64>,
    item_id: String,
    series_id: Option<String>,
    previous_ticks: i64,
    previous_played_at: i64,
    dismissed_at: i64,
    operation_id: String,
}

#[derive(Default)]
pub struct Media {
    entries: Vec<Entry>,
    wishes: Vec<Wish>,
    requesters: Vec<Requester>,
    dismissals: Vec<Dismissal>,
}

/// The columns of a table, or none if the old database is from before it.
fn columns(db: &Connection, table: &str) -> Result<HashSet<String>> {
    Ok(db
        .prepare("SELECT name FROM pragma_table_info(?1)")?
        .query_map([table], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn rows<T>(
    db: &Connection,
    sql: &str,
    read: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    Ok(db
        .prepare(sql)?
        .query_map([], read)?
        .collect::<rusqlite::Result<_>>()?)
}

fn open_review(
    key: &ReviewKey,
    friend: &str,
    id: &str,
    [sealed, nonce, tag]: [Option<Vec<u8>>; 3],
) -> Option<String> {
    let nonce: [u8; 12] = nonce?.try_into().ok()?;
    let message = [sealed?, tag?].concat();
    let owner = json!(["diary", friend, id, 1, 1]).to_string();
    let payload = Payload {
        msg: &message,
        aad: owner.as_bytes(),
    };
    let text = Aes256Gcm::new(&(*key).into())
        .decrypt(&Nonce::<Aes256Gcm>::from(nonce), payload)
        .ok()?;
    String::from_utf8(text).ok()
}

/// Times over there are in milliseconds.
fn seconds(ms: i64) -> i64 {
    ms / 1000
}

fn read_entry(row: &Row, key: Option<&ReviewKey>) -> rusqlite::Result<Entry> {
    let (id, friend): (String, String) = (row.get(0)?, row.get(1)?);
    let sealed: [Option<Vec<u8>>; 3] = [row.get(14)?, row.get(15)?, row.get(16)?];
    let has_review = sealed[0].is_some();
    let review = key.and_then(|key| open_review(key, &friend, &id, sealed));
    let status: String = row.get(20)?;
    let created_at = seconds(row.get(23)?);
    let day: String = row.get(10)?;
    let steps = row.get::<_, Option<f64>>(11)?;
    Ok(Entry {
        tmdb_id: row.get(2)?,
        media_type: row.get(3)?,
        title: row.get(4)?,
        year: row.get(5)?,
        poster: (row.get::<_, Option<String>>(6)?).and_then(|poster| own_poster(&poster)),
        item_id: row.get(7)?,
        play_session_id: row.get(8)?,
        device_name: row.get(9)?,
        watched_date: if is_day(&day) {
            day
        } else {
            today(created_at, "UTC")
        },
        rating: steps.filter(|stars| (0.5..=5.0).contains(stars)),
        liked: row.get(12)?,
        rewatch: row.get(13)?,
        is_sealed: has_review && review.is_none(),
        review,
        contains_spoilers: row.get(17)?,
        review_published: row.get(18)?,
        remote_entry_id: row.get(19)?,
        // What was still on its way is finished by the program that began it.
        remote_status: match status.as_str() {
            "published" => "synced",
            "failed" => "failed",
            _ => "local",
        },
        remote_error: row.get(21)?,
        dismissed_at: row.get::<_, Option<i64>>(22)?.map(seconds),
        created_at,
        updated_at: seconds(row.get(24)?),
        id,
        friend,
    })
}

impl Media {
    pub fn read(db: &Connection, key: Option<&ReviewKey>) -> Result<Self> {
        let mut media = Self::default();
        if !columns(db, "diary_entries")?.is_empty() {
            media.entries = rows(
                db,
                "SELECT id, friend, tmdb_id, media_type, title, year, poster, jellyfin_item_id,
                   play_session_id, device_name, watched_date, rating, liked, rewatch,
                   review_ciphertext, review_iv, review_tag, contains_spoilers, review_published,
                   remote_entry_id, remote_status, remote_error, dismissed_at, created_at,
                   updated_at
                 FROM diary_entries WHERE undone_at IS NULL ORDER BY rowid",
                |row| read_entry(row, key),
            )?;
        }
        let wishes = columns(db, "wishes")?;
        if !wishes.is_empty() {
            let has = |name: &str| wishes.contains(name);
            let created = if has("created_at") { "created_at" } else { "0" };
            let active = if has("active") { "active = 1" } else { "1" };
            media.wishes = rows(
                db,
                &format!(
                    "SELECT friend, media_type, tmdb_id, {created}, done_at FROM wishes
                     WHERE {active} ORDER BY rowid"
                ),
                |row| {
                    Ok(Wish {
                        friend: row.get(0)?,
                        media_type: row.get(1)?,
                        tmdb_id: row.get(2)?,
                        created_at: seconds(row.get(3)?),
                        done_at: row.get::<_, Option<i64>>(4)?.map(seconds),
                    })
                },
            )?;
        }
        let requesters = columns(db, "external_requesters")?;
        if !requesters.is_empty() {
            // Somebody whose request was taken back did not ask for it any more.
            let own = if requesters.contains("retired_at") {
                "added_at > retired_at"
            } else {
                "1"
            };
            let title = if columns(db, "retired_orders")?.is_empty() {
                "1"
            } else {
                "NOT EXISTS (SELECT 1 FROM retired_orders r WHERE r.media_type = e.media_type
                   AND r.tmdb_id = e.tmdb_id AND r.retired_at >= e.added_at)"
            };
            media.requesters = rows(
                db,
                &format!(
                    "SELECT friend, media_type, tmdb_id, added_at FROM external_requesters e
                     WHERE {own} AND {title} ORDER BY rowid"
                ),
                |row| {
                    Ok(Requester {
                        friend: row.get(0)?,
                        media_type: row.get(1)?,
                        tmdb_id: row.get(2)?,
                        added_at: seconds(row.get(3)?),
                    })
                },
            )?;
        }
        let dismissals = columns(db, "continue_dismissals")?;
        if !dismissals.is_empty() {
            let confirmed = if dismissals.contains("confirmed") {
                "confirmed = 1"
            } else {
                "1"
            };
            media.dismissals = rows(
                db,
                &format!(
                    "SELECT id, friend, media_type, tmdb_id, item_id, series_id, previous_ticks,
                       previous_played_at, dismissed_at, operation_id
                     FROM continue_dismissals WHERE undone_at IS NULL AND {confirmed}
                     ORDER BY rowid"
                ),
                |row| {
                    Ok(Dismissal {
                        id: row.get(0)?,
                        friend: row.get(1)?,
                        media_type: row.get(2)?,
                        tmdb_id: row.get(3)?,
                        item_id: row.get(4)?,
                        series_id: row.get(5)?,
                        previous_ticks: row.get(6)?,
                        previous_played_at: row.get(7)?,
                        dismissed_at: row.get(8)?,
                        operation_id: row.get(9)?,
                    })
                },
            )?;
        }
        Ok(media)
    }

    /// Only for people who came over. What was changed here since stays.
    pub fn write(
        &self,
        db: &Connection,
        people: &HashSet<&str>,
        summary: &mut Summary,
    ) -> Result<()> {
        for entry in &self.entries {
            if people.contains(entry.friend.as_str()) {
                entry.save(db)?;
                summary.migrated_diary_entries += 1;
                summary.reviews_left_out += usize::from(entry.is_sealed);
            }
        }
        for wish in &self.wishes {
            if people.contains(wish.friend.as_str()) {
                db.execute(
                    "INSERT INTO wishes (user_id, media_type, tmdb_id, created_at, done_at)
                     VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
                    params![
                        wish.friend,
                        wish.media_type,
                        wish.tmdb_id,
                        wish.created_at,
                        wish.done_at
                    ],
                )?;
                summary.migrated_wishes += 1;
            }
        }
        for asked in &self.requesters {
            if people.contains(asked.friend.as_str()) {
                db.execute(
                    "INSERT INTO external_requesters (user_id, media_type, tmdb_id, added_at)
                     VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
                    params![
                        asked.friend,
                        asked.media_type,
                        asked.tmdb_id,
                        asked.added_at
                    ],
                )?;
                summary.migrated_requesters += 1;
            }
        }
        for dismissal in &self.dismissals {
            if people.contains(dismissal.friend.as_str()) {
                dismissal.save(db)?;
                summary.migrated_continue_dismissals += 1;
            }
        }
        Ok(())
    }
}

impl Entry {
    fn save(&self, db: &Connection) -> Result<()> {
        db.execute(
            "INSERT INTO diary_entries (id, user_id, tmdb_id, media_type, title, year, poster,
               item_id, play_session_id, device_name, watched_date, rating, liked, rewatch,
               review_text, contains_spoilers, review_published, remote_entry_id, remote_status,
               remote_error, dismissed_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
               ?18, ?19, ?20, ?21, ?22, ?23)
             ON CONFLICT (id) DO UPDATE SET watched_date = excluded.watched_date,
               rating = excluded.rating, liked = excluded.liked, rewatch = excluded.rewatch,
               review_text = CASE WHEN ?24 THEN review_text ELSE excluded.review_text END,
               contains_spoilers = excluded.contains_spoilers,
               review_published = CASE WHEN ?24 THEN review_published
                 ELSE excluded.review_published END,
               remote_entry_id = excluded.remote_entry_id,
               remote_status = excluded.remote_status, remote_error = excluded.remote_error,
               dismissed_at = excluded.dismissed_at, updated_at = excluded.updated_at
             WHERE user_id = excluded.user_id AND excluded.updated_at >= updated_at",
            params![
                self.id,
                self.friend,
                self.tmdb_id,
                self.media_type,
                self.title,
                self.year,
                self.poster,
                self.item_id,
                self.play_session_id,
                self.device_name,
                self.watched_date,
                self.rating,
                self.liked,
                self.rewatch,
                self.review,
                self.contains_spoilers,
                // Nobody can read what did not come along.
                self.review_published && self.review.is_some(),
                self.remote_entry_id,
                self.remote_status,
                self.remote_error,
                self.dismissed_at,
                self.created_at,
                self.updated_at,
                self.is_sealed
            ],
        )?;
        Ok(())
    }
}

impl Dismissal {
    fn save(&self, db: &Connection) -> Result<()> {
        db.execute(
            "INSERT INTO continue_dismissals (id, user_id, media_type, tmdb_id, item_id, series_id,
               previous_ticks, previous_played_at, dismissed_at, operation_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) ON CONFLICT DO NOTHING",
            params![
                self.id,
                self.friend,
                self.media_type,
                self.tmdb_id,
                self.item_id,
                self.series_id,
                self.previous_ticks,
                self.previous_played_at,
                self.dismissed_at,
                self.operation_id
            ],
        )?;
        Ok(())
    }
}
