//! Durable transitions from verified download to indexed media and cleanup.
use super::*;
use crate::importer::Manifest;
use rusqlite::OptionalExtension;

impl<M: Metadata, L: Library> AcquireEngine<M, L> {
    pub(super) fn finish(
        &mut self,
        j: &Job,
        status: &str,
        reason: Option<&str>,
        now: i64,
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        if let Some(reason) = reason {
            tx.execute(
                "INSERT OR REPLACE INTO acquire_blocklist VALUES(?,?,?,?,?)",
                params![j.guid, j.kind.as_str(), j.tmdb, reason, now],
            )?;
        }
        tx.execute(
            "UPDATE acquire_transfers SET status=?,error=?,cleanup=1,updated_at=? WHERE id=?",
            params![status, reason, now, j.id],
        )?;
        wake(&tx, j, now)?;
        tx.commit()?;
        Ok(())
    }
    pub(super) fn cleaned(&mut self, j: &Job) -> Result<()> {
        self.workers.remove(&j.id);
        storage::remove_stage(&self.cfg, j)?;
        if let Some(manifest) = self.manifest(j.id)? {
            manifest.discard_staging()?;
            let completed: bool = self.db.query_row(
                "SELECT status='completed' FROM acquire_transfers WHERE id=?",
                [j.id],
                |r| r.get(0),
            )?;
            if completed && manifest.installed.iter().all(|s| s.same(&s.path)) {
                for s in manifest.sources {
                    s.retire()?
                }
            }
        }
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM acquire_imports WHERE job=?", [j.id])?;
        tx.execute("DELETE FROM acquire_reservations WHERE job=?", [j.id])?;
        tx.execute("UPDATE acquire_transfers SET cleanup=0 WHERE id=?", [j.id])?;
        tx.commit()?;
        Ok(())
    }
    fn manifest(&self, id: i64) -> Result<Option<Manifest>> {
        let text: Option<String> = self
            .db
            .query_row(
                "SELECT manifest FROM acquire_imports WHERE job=?",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        text.map(|v| {
            serde_json::from_str(&v).map_err(|_| Error::Internal("invalid import journal".into()))
        })
        .transpose()
    }
    pub(super) fn has_manifest(&self, id: i64) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM acquire_imports WHERE job=?)",
            [id],
            |r| r.get(0),
        )?)
    }
    pub(super) async fn import(
        &mut self,
        j: &Job,
        slot: &Transfer,
        mut path: PathBuf,
        now: i64,
    ) -> Result<bool> {
        if !self.workers.contains_key(&j.id) {
            let (root, cloud) = if j.backend == "torbox" {
                path = storage::cloud_path(&self.cfg, j)?;
                (
                    self.cfg
                        .debrid
                        .as_ref()
                        .expect("configured")
                        .download_dir
                        .clone(),
                    Some((
                        self.cloud.as_ref().expect("polled").clone(),
                        remote_id(j)?,
                        slot.files.clone(),
                    )),
                )
            } else {
                (
                    self.cfg
                        .sabnzbd
                        .as_ref()
                        .expect("configured")
                        .complete_dir
                        .clone(),
                    None,
                )
            };
            let title = self.lookup(j.kind, j.tmdb).await?;
            let mut target = title.target;
            target.wanted = match j.episodes.as_slice() {
                _ if j.kind == MediaType::Movie => Wanted::Movie,
                [ep] if !matches!(
                    crate::parser::parse(&j.release).episode_spec,
                    crate::parser::EpisodeSpec::SeasonPack { .. }
                        | crate::parser::EpisodeSpec::AbsolutePack(..)
                ) =>
                {
                    Wanted::Episode((j.sn, *ep))
                }
                _ => Wanted::Season {
                    season: j.sn,
                    episodes: j.episodes.clone(),
                },
            };
            let roots = self.cfg.roots.clone();
            let budget = j.budget;
            let task = tokio::spawn(async move {
                if let Some((client, id, files)) = cloud {
                    storage::download(client, id, files, budget, path.clone()).await?;
                }
                tokio::task::spawn_blocking(move || {
                    importer::prepare(&roots, &root, &path, &target, &title.details, Some(budget))
                })
                .await
                .map_err(|_| Error::Internal("import interrupted".into()))?
            });
            self.workers.insert(j.id, storage::Worker(task));
        }
        // File transfer, hashing and cross-volume copies all run outside the
        // scheduler. Only the single writer can publish a finished batch.
        let worker = self.workers.get_mut(&j.id).expect("worker started");
        let Ok(done) =
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut worker.0).await
        else {
            return Ok(false);
        };
        self.workers.remove(&j.id);
        let batch = done.map_err(|_| Error::Internal("transfer interrupted".into()))??;
        let text = serde_json::to_string(&batch.manifest)
            .map_err(|_| Error::Internal("invalid import path".into()))?;
        self.db.execute(
            "INSERT OR REPLACE INTO acquire_imports VALUES(?,?)",
            params![j.id, text],
        )?;
        batch.publish()?;
        Ok(self.confirm(j, now).await?.unwrap_or(false))
    }
    /// None means a crash interrupted publication. Re-run the preflight
    /// against the source and reuse only the byte-identical part of the batch.
    pub(super) async fn confirm(&mut self, j: &Job, now: i64) -> Result<Option<bool>> {
        let Some(manifest) = self.manifest(j.id)? else {
            return Ok(None);
        };
        manifest.recover_publication()?;
        if !manifest.installed.iter().all(|s| s.same(&s.path)) {
            return Ok(None);
        }
        let files = &manifest.result.files;
        self.db.execute(
            "UPDATE acquire_transfers SET status='verifying' WHERE id=?",
            [j.id],
        )?;
        self.library.refresh(j.kind, j.tmdb).await?;
        if !self.library.indexed(j.kind, j.tmdb, j.sn, files).await?
            || !manifest.installed.iter().all(|s| s.same(&s.path))
        {
            return Ok(Some(false));
        }
        let title = self.lookup(j.kind, j.tmdb).await?;
        let tx = self.db.transaction()?;
        for file in files {
            let path = file.path.to_string_lossy();
            let episode = file.episodes.first().copied();
            let keys = if j.kind == MediaType::Movie {
                &[(0, 0)][..]
            } else {
                &file.episodes
            };
            for &(sn, ep) in keys {
                tx.execute(
                    "INSERT OR IGNORE INTO acquire_files VALUES(?,?,?,?,?,?)",
                    params![
                        j.kind.as_str(),
                        j.tmdb,
                        sn,
                        ep,
                        path,
                        bytes_sql(file.size_bytes)?
                    ],
                )?;
            }
            let meta = SubtitleMetadata {
                episodes: file.episodes.clone(),
                ids: title.target.ids.clone(),
                episode,
                release: j.release.clone(),
                anidb_episode_id: episode.and_then(|key| title.anime_ids.get(&key).copied()),
                hash: None,
            };
            for lang in &self.cfg.subtitles.languages {
                if self.cfg.subtitles.opensubtitles_api_key.is_some()
                    || self.cfg.subtitles.animetosho_enabled
                {
                    tx.execute(
                        "INSERT OR REPLACE INTO acquire_subtitles VALUES(?,?,?,'pending',?)",
                        params![path, lang, serde_json::json!(meta).to_string(), now],
                    )?;
                }
            }
        }
        tx.execute(
            "UPDATE acquire_transfers SET status='completed',cleanup=1,updated_at=? WHERE id=?",
            params![now, j.id],
        )?;
        tx.execute("UPDATE acquire_titles SET status='ready',updated_at=? WHERE media_type=? AND tmdb_id=?",params![now,j.kind.as_str(),j.tmdb])?;
        wake(&tx, j, now)?;
        tx.commit()?;
        Ok(Some(true))
    }
    pub(super) async fn subtitle_work(&self, now: i64, report: &mut TickReport) -> Result<()> {
        let due=self.db.prepare("SELECT path,lang,metadata FROM acquire_subtitles WHERE next_check_at<=? ORDER BY next_check_at LIMIT 16")?.query_map([now],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for (path, lang, data) in due {
            let video = std::path::Path::new(&path);
            if !video.is_file()
                || video.canonicalize()? != video
                || !self.cfg.subtitles.languages.contains(&lang)
            {
                self.db.execute(
                    "DELETE FROM acquire_subtitles WHERE path=? AND lang=?",
                    params![path, lang],
                )?;
                continue;
            }
            let meta = serde_json::from_str(&data)
                .map_err(|_| Error::Internal("invalid subtitle request".into()))?;
            let cfg = crate::config::SubtitleConfig {
                languages: vec![lang.clone()],
                ..self.cfg.subtitles.clone()
            };
            let (state, next) = match ensure_subtitles(video, &meta, &cfg).await {
                Err(e) => {
                    report.errors.push(e);
                    ("retry", now + 60)
                }
                Ok(_) if crate::subtitles::present(video, &lang) => ("ready", i64::MAX),
                _ => ("missing", now + DAY),
            };
            self.db.execute(
                "UPDATE acquire_subtitles SET status=?,next_check_at=? WHERE path=? AND lang=?",
                params![state, next, path, lang],
            )?;
        }
        Ok(())
    }
}
fn wake(db: &Connection, j: &Job, now: i64) -> Result<()> {
    db.execute(
        "UPDATE acquire_titles SET next_check_at=0,next_search=0 WHERE media_type=? AND tmdb_id=?",
        params![j.kind.as_str(), j.tmdb],
    )?;
    if j.kind == MediaType::Tv {
        db.execute("UPDATE acquire_seasons SET active_job_id=NULL,next_search=0,next_check_at=0,updated_at=? WHERE tmdb_id=? AND season_number=?",params![now,j.tmdb,j.sn])?;
    }
    Ok(())
}
