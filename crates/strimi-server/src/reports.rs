//! Tells the media server who is watching what, so that every other app on it
//! knows the same place and the same watched titles.
//!
//! Two things are sent. A session report says what is playing now. With an API
//! key it belongs to nobody, and the media server saves no place from it. So
//! somebody's place is also written to their own record, which is what other
//! apps resume from. That write is tried again until it arrives.

use std::{sync::Arc, time::Duration};

use rusqlite::{Connection, OptionalExtension, params};

use crate::{
    app::App,
    error::{Error, Result},
    upstream::Viewer,
    util::now,
};

const TICK: Duration = Duration::from_secs(5);
/// About a quarter of an hour. The place is kept here too, and is sent again
/// the next time the title is played.
const MAX_ATTEMPTS: i64 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Start,
    Progress,
    Stop,
}

impl Step {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Progress => "progress",
            Self::Stop => "stop",
        }
    }
}

pub struct Report {
    seq: i64,
    lease_id: String,
    revision: i64,
    attempts: i64,
    pub step: Step,
    pub viewer: Viewer,
    pub item_id: String,
    pub media_source_id: String,
    pub play_session_id: String,
    pub play_method: Option<String>,
    pub position_ms: i64,
    pub paused: bool,
    pub event: String,
    pub watched: bool,
    /// Watched to the end before, which the media server may not know yet.
    pub mark_played: bool,
    saves_place: bool,
    at_unix: i64,
    at_ms: i64,
    /// When it happened, in the form the media server writes its own dates.
    pub at: String,
}

/// Past nine tenths is the credits. The media server draws the line there too.
pub fn is_watched(position_ms: i64, duration_ms: i64) -> bool {
    duration_ms > 0 && position_ms.saturating_mul(10) >= duration_ms.saturating_mul(9)
}

/// Remembers that a lease opened or ended.
pub fn queue(db: &Connection, lease_id: &str, step: Step, at: i64) -> Result<()> {
    insert(
        db,
        lease_id,
        step,
        "timeupdate",
        false,
        false,
        at,
        at.saturating_mul(1000),
    )
}

/// Remembers where the player of a lease is. Reaching the credits is written
/// once, however long they run and however often the quality changes.
pub fn queue_place(
    db: &Connection,
    lease_id: &str,
    position_ms: i64,
    duration_ms: i64,
    paused: bool,
    at: i64,
    at_ms: i64,
) -> Result<()> {
    let (was_paused, was_watched, linked): (bool, bool, bool) = db.query_row(
        "SELECT paused, watched, upstream_user_id IS NOT NULL FROM watch_leases WHERE lease_id = ?1",
        [lease_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let watched = is_watched(position_ms, duration_ms);
    db.execute(
        "UPDATE watch_leases SET position_ms = ?2, paused = ?3, watched = ?4, has_progress = 1 WHERE lease_id = ?1",
        params![lease_id, position_ms, paused, watched],
    )?;
    let event = match (was_paused, paused) {
        (false, true) => "pause",
        (true, false) => "unpause",
        _ => "timeupdate",
    };
    // Without a length, the player does not know yet where it is.
    let saves_place = linked && duration_ms > 0 && !(watched && was_watched);
    let carried_played = saves_place && take_over_older(db, lease_id)?;
    insert(
        db,
        lease_id,
        Step::Progress,
        event,
        saves_place,
        carried_played,
        at,
        at_ms,
    )
}

/// An older place in the same title, still waiting to be tried again, must not
/// arrive after a newer one. True when it had yet to say the title was watched,
/// which the newer one then has to say instead.
fn take_over_older(db: &Connection, lease_id: &str) -> Result<bool> {
    let carried_played = db.query_row(
        "SELECT EXISTS (
           SELECT 1 FROM playback_reports
           WHERE lease_id <> ?1 AND saves_place AND (watched OR mark_played)
             AND (upstream_user_id, item_id) =
               (SELECT upstream_user_id, item_id FROM watch_leases WHERE lease_id = ?1))",
        [lease_id],
        |row| row.get(0),
    )?;
    db.execute(
        "UPDATE playback_reports SET saves_place = 0
         WHERE lease_id <> ?1 AND saves_place AND (upstream_user_id, item_id) =
           (SELECT upstream_user_id, item_id FROM watch_leases WHERE lease_id = ?1)",
        [lease_id],
    )?;
    Ok(carried_played)
}

#[allow(clippy::too_many_arguments)]
fn insert(
    db: &Connection,
    lease_id: &str,
    step: Step,
    event: &str,
    saves_place: bool,
    carried_played: bool,
    at: i64,
    at_ms: i64,
) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO playback_reports (lease_id, step, upstream_user_id, device_id, item_id,
           media_source_id, play_session_id, position_ms, paused, event, watched, saves_place,
           mark_played, at, at_ms, next_attempt_at, generation, play_method)
         SELECT lease_id, ?2, upstream_user_id, device_id, item_id, media_source_id,
           play_session_id, position_ms, paused, ?3, watched, ?4, watched OR ?5, ?6, ?7, ?6, generation, play_method
         FROM watch_leases WHERE lease_id = ?1
         ON CONFLICT (lease_id, generation, step) DO UPDATE SET
           media_source_id = excluded.media_source_id, play_session_id = excluded.play_session_id,
           position_ms = excluded.position_ms, paused = excluded.paused, event = excluded.event,
           watched = excluded.watched, saves_place = excluded.saves_place OR saves_place,
           mark_played = mark_played OR excluded.mark_played,
           at = CASE WHEN excluded.saves_place OR NOT saves_place THEN excluded.at ELSE at END,
           at_ms = CASE WHEN excluded.saves_place OR NOT saves_place THEN excluded.at_ms ELSE at_ms END,
           revision = revision + 1,
           attempts = CASE WHEN excluded.saves_place OR NOT saves_place THEN 0 ELSE attempts END,
           next_attempt_at = CASE WHEN excluded.saves_place OR NOT saves_place
             THEN excluded.next_attempt_at ELSE next_attempt_at END",
    )?
    .execute(params![
        lease_id,
        step.as_str(),
        event,
        saves_place,
        carried_played,
        at,
        at_ms
    ])?;
    Ok(())
}

pub async fn run(app: Arc<App>) {
    loop {
        loop {
            match send_next(&app).await {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => {
                    eprintln!("error: reporting playback: {error}");
                    break;
                }
            }
        }
        let _ = tokio::time::timeout(TICK, app.reports.notified()).await;
    }
}

/// Sends the oldest report that is due. False when there is none.
async fn send_next(app: &App) -> Result<bool> {
    let Some(upstream) = &app.upstream else {
        return Ok(false);
    };
    let Some(report) = app.db.read(|db| next_due(db, now())).await? else {
        return Ok(false);
    };
    let check_theirs = report.saves_place && (report.attempts > 0 || now() > report.at_unix);
    enum SaveAction {
        None,
        Full,
        MarkPlayed,
    }
    let (action, skip_session, lookup_err) = if !report.saves_place {
        (SaveAction::None, false, None)
    } else if check_theirs {
        match upstream.item(&report.viewer, &report.item_id).await {
            Ok(item) => {
                let theirs = item.user_data.unwrap_or_default();
                let date = theirs.last_played_date.clone();
                let their_ticks = theirs.playback_position_ticks;
                let user_id = report.viewer.user_id.clone();
                let item_id = report.item_id.clone();
                let at_unix = report.at_unix;
                let at_ms = report.at_ms;
                let retry = report.attempts > 0;
                let newer = app
                    .db
                    .read(move |db| {
                        superseded(
                            db,
                            user_id.as_deref(),
                            &item_id,
                            date.as_deref(),
                            their_ticks,
                            at_unix,
                            at_ms,
                            retry,
                        )
                    })
                    .await?;
                if newer {
                    let act = if (report.watched || report.mark_played) && !theirs.played {
                        SaveAction::MarkPlayed
                    } else {
                        SaveAction::None
                    };
                    (act, report.step == Step::Progress, None)
                } else {
                    (SaveAction::Full, false, None)
                }
            }
            Err(error) => (SaveAction::None, false, Some(error)),
        }
    } else {
        (SaveAction::Full, false, None)
    };
    // One failing must not keep the other from being tried.
    let told = if skip_session {
        Ok(())
    } else {
        upstream.report_session(&report).await
    };
    let saved_full = matches!(action, SaveAction::Full) && lookup_err.is_none();
    let saved = match (lookup_err, action) {
        (Some(error), _) => Err(error),
        (None, SaveAction::None) => Ok(()),
        (None, SaveAction::Full) => upstream.save_place(&report).await,
        (None, SaveAction::MarkPlayed) => upstream.mark_played(&report).await,
    };
    let recorded_save = saved_full && saved.is_ok();
    let sent = told.and(saved);
    if let Err(error) = &sent {
        eprintln!("a playback report did not arrive: {error}");
    }
    // A start is news only while it is new. The next place says the same and
    // more. And what was refused, for a title now gone, always will be.
    let done = matches!(sent, Ok(()) | Err(Error::Refused { .. })) || report.step == Step::Start;
    app.db
        .write(move |db| settle(db, &report, done, recorded_save, now()))
        .await?;
    Ok(true)
}

/// True when the media server already holds a newer place than this report, or
/// a same-second retry whose upstream value did not come from our own earlier save.
#[allow(clippy::too_many_arguments)]
fn superseded(
    db: &Connection,
    upstream_user_id: Option<&str>,
    item_id: &str,
    theirs: Option<&str>,
    their_ticks: i64,
    at_unix: i64,
    at_ms: i64,
    retry: bool,
) -> Result<bool> {
    let Some(date) = theirs else {
        return Ok(false);
    };
    let their_ms: Option<f64> =
        db.query_row("SELECT unixepoch(?1, 'subsec') * 1000.0", [date], |row| {
            row.get(0)
        })?;
    let Some(t_ms) = their_ms else {
        return Ok(false);
    };
    if t_ms > at_ms as f64 {
        return Ok(true);
    }
    let whole_second_tie = t_ms == (at_unix * 1000) as f64;
    if retry && (t_ms == at_ms as f64 || whole_second_tie) {
        let ours_earlier: bool = upstream_user_id
            .map(|uid| {
                db.query_row(
                    "SELECT EXISTS (
                       SELECT 1 FROM watch_leases
                       WHERE upstream_user_id = ?1 AND item_id = ?2
                         AND saved_at = ?3 AND saved_ticks = ?4)",
                    params![uid, item_id, at_unix, their_ticks],
                    |row| row.get(0),
                )
            })
            .transpose()?
            .unwrap_or(false);
        return Ok(!ours_earlier);
    }
    Ok(false)
}

/// The reports of one lease go out in order: nothing plays before it started.
fn next_due(db: &Connection, at: i64) -> Result<Option<Report>> {
    Ok(db
        .prepare_cached(
            "SELECT seq, lease_id, revision, attempts, step, upstream_user_id, device_id, item_id,
               media_source_id, play_session_id, position_ms, paused, event, watched,
               mark_played, saves_place, at, at_ms, strftime('%Y-%m-%dT%H:%M:%SZ', at, 'unixepoch'), play_method
             FROM playback_reports r
             WHERE next_attempt_at <= ?1 AND NOT EXISTS (
               SELECT 1 FROM playback_reports earlier
               WHERE earlier.lease_id = r.lease_id AND earlier.seq < r.seq)
             ORDER BY seq LIMIT 1",
        )?
        .query_row([at], |row| {
            Ok(Report {
                seq: row.get(0)?,
                lease_id: row.get(1)?,
                revision: row.get(2)?,
                attempts: row.get(3)?,
                step: match row.get::<_, String>(4)?.as_str() {
                    "start" => Step::Start,
                    "progress" => Step::Progress,
                    _ => Step::Stop,
                },
                viewer: Viewer {
                    user_id: row.get(5)?,
                    device_id: row.get(6)?,
                },
                item_id: row.get(7)?,
                media_source_id: row.get(8)?,
                play_session_id: row.get(9)?,
                position_ms: row.get(10)?,
                paused: row.get(11)?,
                event: row.get(12)?,
                watched: row.get(13)?,
                mark_played: row.get(14)?,
                saves_place: row.get(15)?,
                at_unix: row.get(16)?,
                at_ms: row.get(17)?,
                at: row.get(18)?,
                play_method: row.get(19)?,
            })
        })
        .optional()?)
}

fn settle(
    db: &Connection,
    report: &Report,
    done: bool,
    recorded_save: bool,
    at: i64,
) -> Result<()> {
    if recorded_save {
        let ticks = if report.watched {
            0
        } else {
            report.position_ms.saturating_mul(10_000)
        };
        db.execute(
            "UPDATE watch_leases SET saved_at = ?2, saved_ticks = ?3 WHERE lease_id = ?1",
            params![report.lease_id, report.at_unix, ticks],
        )?;
    }
    // A newer place that took this row over meanwhile is still to be sent.
    if !done {
        db.execute(
            "UPDATE playback_reports
             SET attempts = attempts + 1, next_attempt_at = ?3 + (4 << attempts)
             WHERE seq = ?1 AND revision = ?2",
            params![report.seq, report.revision, at],
        )?;
    }
    db.execute(
        "DELETE FROM playback_reports
         WHERE seq = ?1 AND revision = ?2 AND (?3 OR attempts >= ?4)",
        params![report.seq, report.revision, done, MAX_ATTEMPTS],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watched_starts_at_nine_tenths() {
        for (position, duration, expected) in [
            (89_999, 100_000, false),
            (90_000, 100_000, true),
            (0, 0, false),
            (5, 0, false),
            (i64::MAX, i64::MAX, true),
        ] {
            assert_eq!(
                is_watched(position, duration),
                expected,
                "{position}/{duration}"
            );
        }
    }
}
