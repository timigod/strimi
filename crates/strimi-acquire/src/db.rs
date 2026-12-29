//! Acquisition owns only tables prefixed with acquire_. The host database
//! may have its own schema version and transaction policy.
use crate::Result;
use rusqlite::{Connection, OptionalExtension, params};

pub fn init_schema(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch("
    CREATE TABLE IF NOT EXISTS acquire_titles(
        media_type TEXT NOT NULL, tmdb_id INTEGER NOT NULL, tvdb_id INTEGER, imdb_id TEXT,
        title TEXT NOT NULL, year INTEGER, quality_profile TEXT NOT NULL, status TEXT NOT NULL,
        requested_by TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
        next_search INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(media_type,tmdb_id));
    CREATE TABLE IF NOT EXISTS acquire_seasons(
        tmdb_id INTEGER NOT NULL, season_number INTEGER NOT NULL, status TEXT NOT NULL,
        total_episodes INTEGER NOT NULL, aired_episodes INTEGER NOT NULL,
        ready_episodes INTEGER NOT NULL DEFAULT 0, active_job_id INTEGER, updated_at INTEGER NOT NULL,
        automatic INTEGER NOT NULL DEFAULT 0, next_search INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(tmdb_id,season_number));
    CREATE TABLE IF NOT EXISTS acquire_transfers(
        id INTEGER PRIMARY KEY, media_type TEXT NOT NULL, tmdb_id INTEGER NOT NULL,
        season_number INTEGER NOT NULL, episode_number INTEGER, release_guid TEXT NOT NULL,
        release_title TEXT NOT NULL, feed_id TEXT NOT NULL, backend TEXT NOT NULL,
        remote_id TEXT NOT NULL, size_bytes INTEGER, status TEXT NOT NULL, error TEXT,
        created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, episodes TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS acquire_pending ON acquire_transfers(status,media_type,tmdb_id);
    CREATE TABLE IF NOT EXISTS acquire_blocklist(
        release_guid TEXT NOT NULL, media_type TEXT NOT NULL, tmdb_id INTEGER NOT NULL,
        reason TEXT NOT NULL, created_at INTEGER NOT NULL, PRIMARY KEY(release_guid,media_type,tmdb_id));
    CREATE TABLE IF NOT EXISTS acquire_keep(
        media_type TEXT NOT NULL, tmdb_id INTEGER NOT NULL, pinned_by TEXT NOT NULL,
        created_at INTEGER NOT NULL, PRIMARY KEY(media_type,tmdb_id,pinned_by));
    CREATE TABLE IF NOT EXISTS acquire_meta(key TEXT PRIMARY KEY,value TEXT NOT NULL, updated_at INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS acquire_retention_log(
        id INTEGER PRIMARY KEY,ran_at INTEGER NOT NULL,dry_run INTEGER NOT NULL,
        used_pct REAL NOT NULL,planned_bytes INTEGER NOT NULL,freed_bytes INTEGER NOT NULL,summary_json TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS acquire_files(
        media_type TEXT NOT NULL,tmdb_id INTEGER NOT NULL,season_number INTEGER NOT NULL,
        episode_number INTEGER NOT NULL,path TEXT NOT NULL,size_bytes INTEGER NOT NULL,
        PRIMARY KEY(media_type,tmdb_id,season_number,episode_number));")?;
    tx.commit()?;
    Ok(())
}
pub(crate) fn put(db: &Connection, key: &str, value: &str, now: i64) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO acquire_meta VALUES(?1,?2,?3)",
        params![key, value, now],
    )?;
    Ok(())
}
pub(crate) fn get(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db
        .query_row("SELECT value FROM acquire_meta WHERE key=?", [key], |r| {
            r.get(0)
        })
        .optional()?)
}
