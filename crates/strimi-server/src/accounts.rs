//! Accounts Strimi makes on the media server, and takes away again.
//!
//! Every account is first written down as one to remove. Letting its person in
//! takes that note away in the same step. So whatever fails, or stops halfway,
//! no account stays behind that nobody has.

use std::{sync::Arc, time::Duration};

use rusqlite::{Connection, params};

use crate::{app::App, error::Result, upstream::Upstream, util::now};

const TICK: Duration = Duration::from_secs(60);
/// Longer than any sign up takes.
const GRACE_SECONDS: i64 = 60 * 10;
const MAX_WAIT_SECONDS: i64 = 60 * 60;

pub async fn create(app: &App, upstream: &Upstream, name: &str) -> Result<String> {
    let id = upstream.create_user(name).await?;
    let account = id.clone();
    let noted = app
        .db
        .write(move |db| remove_later(db, &account, now() + GRACE_SECONDS));
    if let Err(error) = noted.await {
        upstream.delete_user(&id).await?;
        return Err(error);
    }
    Ok(id)
}

/// Somebody has this account now.
pub fn keep(db: &Connection, account: &str) -> Result<()> {
    db.execute(
        "DELETE FROM upstream_removals WHERE upstream_user_id = ?1",
        [account],
    )?;
    Ok(())
}

pub fn remove_later(db: &Connection, account: &str, at: i64) -> Result<()> {
    db.execute(
        "INSERT INTO upstream_removals (upstream_user_id, next_attempt_at) VALUES (?1, ?2)
         ON CONFLICT (upstream_user_id) DO UPDATE SET next_attempt_at = excluded.next_attempt_at",
        params![account, at],
    )?;
    Ok(())
}

/// Tries to remove an account that was written down. If that fails the note
/// stays, and it is tried again later. Returns whether the account is gone.
pub async fn remove(app: &App, account: String) -> bool {
    let Some(upstream) = &app.upstream else {
        return false;
    };
    let removed = upstream.delete_user(&account).await;
    if let Err(error) = &removed {
        eprintln!("an account was not removed, trying again: {error}");
    }
    let gone = removed.is_ok();
    let noted = app.db.write(move |db| {
        if gone {
            return keep(db, &account);
        }
        db.execute(
            "UPDATE upstream_removals SET attempts = attempts + 1,
               next_attempt_at = ?2 + MIN(?3, 30 << MIN(attempts, 10))
             WHERE upstream_user_id = ?1",
            params![account, now(), MAX_WAIT_SECONDS],
        )?;
        Ok(())
    });
    if let Err(error) = noted.await {
        eprintln!("error: noting a removed account: {error}");
    }
    gone
}

pub async fn run(app: Arc<App>) {
    loop {
        if let Err(error) = remove_due(&app).await {
            eprintln!("error: removing accounts: {error}");
        }
        tokio::time::sleep(TICK).await;
    }
}

async fn remove_due(app: &App) -> Result<()> {
    if app.upstream.is_none() {
        return Ok(());
    }
    let due: Vec<String> = app
        .db
        .read(|db| {
            Ok(db
                .prepare(
                    // Somebody's account is never one to remove.
                    "SELECT upstream_user_id FROM upstream_removals r
                     WHERE next_attempt_at <= ?1 AND NOT EXISTS (
                       SELECT 1 FROM users u WHERE u.upstream_user_id = r.upstream_user_id
                         AND u.revoked_at IS NULL)
                     ORDER BY next_attempt_at LIMIT 20",
                )?
                .query_map([now()], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    for account in due {
        remove(app, account).await;
    }
    Ok(())
}
