//! Explicit repairs never unlink media. The host owns playback checks.
use super::*;

impl<M: Metadata, L: Library> AcquireEngine<M, L> {
    /// Reopen just the requested partial season. Retention itself never
    /// schedules a refill, even when the worker restarts.
    pub fn request_missing_season(&mut self, tmdb_id: i64, season: u32) -> Result<()> {
        let now = (self.clock)();
        let tx = self.db.transaction()?;
        let partial = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM acquire_seasons WHERE tmdb_id=? AND season_number=? AND status='partial')",
            params![tmdb_id, season], |r| r.get::<_, bool>(0))?;
        if !partial {
            return Err(Error::NotFound("partial season".into()));
        }
        reopen(&tx, MediaType::Tv, tmdb_id, season, now)?;
        tx.commit()?;
        Ok(())
    }

    /// Reject a movie, season, or single episode. A combined file that also
    /// belongs to an unaffected episode stays in the library.
    pub fn replace_media(
        &mut self,
        kind: MediaType,
        tmdb_id: i64,
        season: Option<u32>,
        episode: Option<u32>,
        reason: &str,
    ) -> Result<Vec<PathBuf>> {
        let sn = match (kind, season, episode) {
            (MediaType::Movie, None, None) => 0,
            (MediaType::Tv, Some(sn @ 1..), None | Some(1..)) => sn,
            _ => return Err(Error::Config("invalid replacement target".into())),
        };
        let now = (self.clock)();
        let tx = self.db.transaction()?;
        let paths = tx
            .prepare(
                "DELETE FROM acquire_files WHERE media_type=?1 AND tmdb_id=?2
            AND season_number=?3 AND (?4 IS NULL OR episode_number=?4) RETURNING path",
            )?
            .query_map(params![kind.as_str(), tmdb_id, sn, episode], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<BTreeSet<_>>>()?;
        if paths.is_empty() {
            return Err(Error::NotFound("owned media".into()));
        }
        tx.execute(
            "INSERT OR REPLACE INTO acquire_blocklist
            SELECT release_guid,media_type,tmdb_id,?5,?6 FROM acquire_transfers
            WHERE status='completed' AND media_type=?1 AND tmdb_id=?2 AND season_number=?3
            AND (?4 IS NULL OR episode_number=?4 OR EXISTS(
                SELECT 1 FROM json_each(episodes) WHERE value=?4))",
            params![kind.as_str(), tmdb_id, sn, episode, reason, now],
        )?;
        let mut unowned = vec![];
        for path in paths {
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM acquire_files WHERE path=?)",
                [&path],
                |r| r.get::<_, bool>(0),
            )? {
                tx.execute("DELETE FROM acquire_subtitles WHERE path=?", [&path])?;
                unowned.push(PathBuf::from(path));
            }
        }
        reopen(&tx, kind, tmdb_id, sn, now)?;
        tx.commit()?;
        Ok(unowned)
    }
}

fn reopen(tx: &Connection, kind: MediaType, id: i64, sn: u32, now: i64) -> Result<()> {
    if tx.execute(
        "UPDATE acquire_titles SET status='pending',updated_at=?3,next_search=?3,next_check_at=?3
        WHERE media_type=?1 AND tmdb_id=?2 AND status NOT IN ('removed','cancelled')",
        params![kind.as_str(), id, now],
    )? == 0
    {
        return Err(Error::NotFound("title".into()));
    }
    if kind == MediaType::Tv {
        if tx.execute(
            "UPDATE acquire_seasons SET status='pending',automatic=0,refill=1,updated_at=?3,
            next_search=?3,next_check_at=?3,ready_episodes=(SELECT count(*) FROM acquire_files
            WHERE media_type='tv' AND tmdb_id=?1 AND season_number=?2)
            WHERE tmdb_id=?1 AND season_number=?2",
            params![id, sn, now],
        )? == 0
        {
            return Err(Error::NotFound("season".into()));
        }
        tx.execute(
            "DELETE FROM acquire_meta WHERE key IN (?,?) OR key GLOB ?",
            params![
                format!("evicted:{id}:{sn}"),
                format!("prefetch:{id}:{sn}"),
                format!("miss:{id}:{sn}:*")
            ],
        )?;
    }
    tx.execute(
        "DELETE FROM acquire_evictions WHERE kind=? AND title=? AND season=?",
        params![kind.as_str(), id, sn],
    )?;
    Ok(())
}
