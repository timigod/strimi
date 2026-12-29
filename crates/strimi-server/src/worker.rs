//! Work that outlives a request: stopping encodings, and clearing what ended.

use std::{sync::Arc, time::Duration};

use rusqlite::{Connection, params};

use crate::{
    accounts,
    app::App,
    diary,
    error::{Error, Result},
    leases::{self, LEASE_SECONDS},
    reports, requests,
    upstream::Viewer,
    util::now,
};

const TICK: Duration = Duration::from_secs(5);
const CLEANUP_SECONDS: i64 = 60 * 60;
/// About a quarter of an hour. By then the media server ended it by itself.
const MAX_ATTEMPTS: i64 = 8;

/// Everything else has a loop of its own, so a slow one never keeps an
/// encoding going.
pub async fn run(app: Arc<App>) {
    tokio::join!(
        reports::run(Arc::clone(&app)),
        accounts::run(Arc::clone(&app)),
        diary::run(Arc::clone(&app)),
        requests::run(Arc::clone(&app)),
        stop_worker(Arc::clone(&app)),
        end_streams(app)
    );
}

/// Keep a bounded number of independent calls in flight. A batch is always
/// drained before selecting again, so an outstanding row cannot run twice.
pub async fn deliver<T: Send + 'static, F: Future<Output = Result<()>> + Send + 'static>(
    app: &Arc<App>,
    due: Vec<T>,
    send: impl Fn(Arc<App>, T) -> F,
) -> Result<()> {
    let mut calls = tokio::task::JoinSet::new();
    let mut pending = due.into_iter();
    let mut result = Ok(());
    loop {
        while calls.len() < 4
            && let Some(row) = pending.next()
        {
            calls.spawn(send(app.clone(), row));
        }
        let Some(done) = calls.join_next().await else {
            return result;
        };
        if let Err(error) = done
            .map_err(|e| Error::Internal(e.to_string()))
            .and_then(|r| r)
        {
            result = Err(error);
        }
    }
}

async fn stop_worker(app: Arc<App>) {
    loop {
        if let Err(error) = stop_encodings(&app).await {
            eprintln!("error: stopping encodings: {error}");
        }
        let _ = tokio::time::timeout(TICK, app.stops.notified()).await;
    }
}

async fn end_streams(app: Arc<App>) {
    let mut next_cleanup = 0;
    loop {
        if let Err(error) = end_lapsed(&app).await {
            eprintln!("error: ending abandoned streams: {error}");
        }
        if now() >= next_cleanup {
            next_cleanup = now() + CLEANUP_SECONDS;
            if let Err(error) = app.db.write(|db| clean_up(db, now())).await {
                eprintln!("error: cleaning up: {error}");
            }
        }
        tokio::time::sleep(TICK).await;
    }
}

/// Ends what nobody has watched for a while, so that its encoding stops too.
async fn end_lapsed(app: &App) -> Result<()> {
    let lapsed = app.db.read(|db| leases::lapsed(db, now())).await?;
    if lapsed.is_empty() {
        return Ok(());
    }
    app.db
        .write(move |db| {
            // One may have been replaced since, which gave it a new deadline.
            for lease_id in leases::lapsed(db, now())? {
                leases::revoke_where(db, "lease_id", &lease_id)?;
            }
            Ok(())
        })
        .await?;
    app.stops.notify_one();
    app.reports.notify_one();
    Ok(())
}

async fn stop_encodings(app: &Arc<App>) -> Result<()> {
    if app.upstream.is_none() {
        return Ok(());
    };
    let due: Vec<(Viewer, String)> = app
        .db
        .read(|db| {
            Ok(db
                .prepare_cached(
                    "SELECT upstream_user_id, device_id, play_session_id FROM encoding_stops
                     WHERE next_attempt_at <= ?1 AND attempts < ?2 ORDER BY next_attempt_at LIMIT 20",
                )?
                .query_map([now(), MAX_ATTEMPTS], |row| {
                    let viewer = Viewer {
                        user_id: row.get(0)?,
                        device_id: row.get(1)?,
                    };
                    Ok((viewer, row.get(2)?))
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    deliver(app, due, |app, (viewer, play)| async move {
        let upstream = app.require_upstream()?;
        let stopped = upstream.stop_encoding(&viewer, &play).await;
        if let Err(error) = &stopped {
            eprintln!("an encoding did not stop, trying again: {error}");
        }
        app.db
            .write(move |db| settle(db, &viewer.device_id, &play, stopped.is_ok(), now()))
            .await
    })
    .await
}

fn settle(db: &Connection, device: &str, play: &str, stopped: bool, at: i64) -> Result<()> {
    if !stopped {
        db.execute(
            "UPDATE encoding_stops
             SET attempts = attempts + 1, next_attempt_at = ?3 + (4 << attempts)
             WHERE device_id = ?1 AND play_session_id = ?2",
            params![device, play, at],
        )?;
    }
    db.execute(
        "DELETE FROM encoding_stops
         WHERE device_id = ?1 AND play_session_id = ?2 AND ?3",
        params![device, play, stopped],
    )?;
    Ok(())
}

fn clean_up(db: &Connection, at: i64) -> Result<()> {
    db.execute("DELETE FROM sign_in_codes WHERE expires_at <= ?1", [at])?;
    db.execute("DELETE FROM watch_leases WHERE expires_at <= ?1", [at])?;
    db.execute("DELETE FROM sessions WHERE expires_at <= ?1", [at])?;
    db.execute(
        "DELETE FROM webauthn_challenges WHERE expires_at <= ?1",
        [at],
    )?;
    db.execute("DELETE FROM device_add_codes WHERE expires_at <= ?1", [at])?;
    // No address signed with these can still be inside its own expiry.
    db.execute(
        "DELETE FROM signing_keys WHERE retired_at <= ?1",
        [at - LEASE_SECONDS],
    )?;
    Ok(())
}
