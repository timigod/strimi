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
        if j.backend == "sabnzbd" && matches!(reason, Some("incomplete" | "encrypted")) {
            for ep in j
                .episodes
                .iter()
                .copied()
                .chain(j.episodes.is_empty().then_some(0))
            {
                let key = format!("{}:{}:{ep}", j.tmdb, j.sn);
                db::put(&tx, &format!("usenet_failed:{key}"), &now.to_string(), now)?;
                tx.execute(
                    "DELETE FROM acquire_meta WHERE key=?",
                    [format!("miss:{key}")],
                )?;
            }
        }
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
        if j.kind == MediaType::Movie && !j.upgrade {
            tx.execute("UPDATE acquire_titles SET upgrade_pending=0 WHERE media_type='movie' AND tmdb_id=? AND status='pending'", [j.tmdb])?;
        }
        wake(&tx, j, now)?;
        tx.commit()?;
        Ok(())
    }
    pub(super) fn reject_import(
        &mut self,
        j: &Job,
        error: Error,
        now: i64,
        report: &mut TickReport,
    ) -> Result<()> {
        // Import checks supply fixed reasons. Unsafe paths can contain private filenames.
        let reason = match error {
            Error::NotImportable(_) if j.status == "holding" => "unverified files".into(),
            Error::NotImportable(reason) => reason,
            Error::UnsafePath(_) => "unsafe path".into(),
            other => return Err(other),
        };
        self.finish(j, "failed", Some(&reason), now)?;
        report.failed += 1;
        let step = if j.status == "holding" {
            "held import"
        } else {
            "import"
        };
        report.errors.push(Error::refused(step, reason));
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
            if (completed && manifest.installed.iter().all(|s| s.same(&s.path)))
                || (j.upgrade && !completed)
            {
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
            let earlier = match j.episodes.as_slice() {
                [ep] if j.kind == MediaType::Tv => {
                    let aired = title.aired(j.sn, now);
                    self.missing_before(j, &aired, *ep).await?
                }
                _ => vec![],
            };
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
            let mode = if j.upgrade {
                let receipt:String = self.db.query_row(
                    "SELECT value FROM acquire_meta m JOIN acquire_files f
                        ON m.key='upgrade_source:'||f.tmdb_id AND json_extract(value,'$.path')=f.path
                        AND json_extract(value,'$.size')=f.size_bytes
                     WHERE media_type='movie' AND tmdb_id=? AND season_number=0 AND episode_number=0",
                    [j.tmdb],|r|r.get(0))?;
                importer::Preparation::Upgrade(
                    serde_json::from_str(&receipt)
                        .map_err(|_| Error::Internal("invalid movie receipt".into()))?,
                )
            } else {
                importer::Preparation::Initial(earlier)
            };
            let roots = self.cfg.roots.clone();
            let budget = j.budget;
            let task = tokio::spawn(async move {
                if let Some((client, id, files)) = cloud {
                    storage::download(client, id, files, budget, path.clone()).await?;
                }
                tokio::task::spawn_blocking(move || {
                    importer::prepare(
                        &roots,
                        &root,
                        &path,
                        &target,
                        &title.details,
                        Some(budget),
                        mode,
                    )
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
        if j.upgrade || !batch.manifest.earlier.is_empty() {
            self.journal(j, &batch.manifest, true, now)?;
            batch.keep();
            return Ok(false);
        }
        self.publish(j, batch, now).await
    }
    async fn missing_before(&self, j: &Job, aired: &[u32], ep: u32) -> Result<Vec<u32>> {
        let present = self.present(j.tmdb).await?;
        Ok(aired
            .iter()
            .copied()
            .filter(|n| *n < ep && !present.contains(&(j.sn, *n)))
            .collect())
    }
    fn journal(&mut self, j: &Job, manifest: &Manifest, hold: bool, now: i64) -> Result<()> {
        let text = serde_json::to_string(manifest)
            .map_err(|_| Error::Internal("invalid import path".into()))?;
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO acquire_imports VALUES(?,?)",
            params![j.id, text],
        )?;
        tx.execute("UPDATE acquire_transfers SET status=?1,updated_at=?2,last_progress_at=?2,retry_at=0,retry_delay=0,
            hold_started_at=CASE WHEN ?3 THEN coalesce(hold_started_at,?2) ELSE hold_started_at END WHERE id=?4",
            params![if hold {"holding"} else {"verifying"},now,hold,j.id])?;
        tx.commit()?;
        Ok(())
    }
    async fn publish(&mut self, j: &Job, batch: importer::Batch, now: i64) -> Result<bool> {
        self.journal(j, &batch.manifest, false, now)?;
        batch.publish()?;
        Ok(self.confirm(j, now).await?.unwrap_or(false))
    }
    async fn blocked(&self, j: &Job, manifest: &Manifest, now: i64) -> Result<bool> {
        if j.upgrade {
            return self.library.is_playing(j.kind, j.tmdb).await;
        }
        let (started, due): (i64, i64) = self.db.query_row(
            "SELECT t.hold_started_at,s.next_search FROM acquire_transfers t JOIN acquire_seasons s
             USING(tmdb_id,season_number) WHERE t.id=?",
            [j.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if now.saturating_sub(started) >= 900 {
            return Ok(false);
        }
        let missing = self
            .missing_before(j, &manifest.earlier, j.episodes[0])
            .await?;
        Ok(!missing.is_empty()
            && (due <= now + 300
                || self.jobs()?.iter().any(|prior| {
                    prior.kind == j.kind
                        && prior.tmdb == j.tmdb
                        && prior.sn == j.sn
                        && prior.in_flight()
                        && prior.episodes.iter().any(|ep| missing.contains(ep))
                })))
    }
    async fn release_upgrade(&mut self, j: &Job, manifest: &Manifest, now: i64) -> Result<bool> {
        let [file] = manifest.result.files.as_slice() else {
            return Err(Error::Internal("invalid movie manifest".into()));
        };
        // The same guard excludes playback starts during removal and upgrade.
        let Some(guard) = self.library.reserve_eviction(&file.path).await? else {
            return Ok(false);
        };
        if self.blocked(j, manifest, now).await? {
            return Ok(false);
        }
        // Until this transaction commits, recovery sees a held journal and
        // rechecks playback before completing either half of a swap.
        let old = manifest.install_upgrade()?;
        let tx = self.db.transaction()?;
        {
            let mut stmt = tx.prepare(
                "DELETE FROM acquire_subtitles WHERE path=?
                 RETURNING lang,status,metadata -> 'installed'",
            )?;
            let mut rows = stmt.query([old.to_string_lossy()])?;
            while let Some(row) = rows.next()? {
                if row.get::<_, String>(1)? == "ready" {
                    crate::subtitles::retire(old, &row.get::<_, String>(0)?, row.get(2)?)?;
                }
            }
        }
        tx.execute(
            "DELETE FROM acquire_files WHERE media_type='movie' AND tmdb_id=?",
            [j.tmdb],
        )?;
        tx.execute(
            "INSERT INTO acquire_files VALUES('movie',?,0,0,?,?)",
            params![
                j.tmdb,
                file.path.to_string_lossy(),
                bytes_sql(file.size_bytes)?
            ],
        )?;
        tx.execute("UPDATE acquire_transfers SET status='verifying',last_progress_at=?1,updated_at=?1 WHERE id=?2",
            params![now,j.id])?;
        tx.commit()?;
        drop(guard);
        Ok(self.confirm(j, now).await?.unwrap_or(false))
    }

    pub(super) async fn release_holds(
        &mut self,
        now: i64,
        report: &mut TickReport,
        include_upgrades: bool,
    ) -> Result<()> {
        for j in self.jobs()?.into_iter().filter(|j| j.status == "holding") {
            if j.upgrade && !include_upgrades {
                continue;
            }
            let manifest = self
                .manifest(j.id)?
                .ok_or_else(|| Error::Internal("missing held import".into()))?;
            if j.upgrade {
                match self.release_upgrade(&j, &manifest, now).await {
                    Ok(true) => report.upgraded += 1,
                    Ok(false) => (),
                    Err(e @ (Error::NotImportable(_) | Error::UnsafePath(_))) => {
                        self.reject_import(&j, e, now, report)?
                    }
                    Err(e) => report.errors.push(e),
                }
                continue;
            }
            if self.blocked(&j, &manifest, now).await? {
                continue;
            }
            let resumed = tokio::task::spawn_blocking(move || manifest.resume())
                .await
                .map_err(|_| Error::Internal("import interrupted".into()))?;
            match resumed {
                Ok(batch) => match self.publish(&j, batch, now).await {
                    Ok(true) => report.imported += 1,
                    Ok(false) => (),
                    Err(e) => report.errors.push(e),
                },
                Err(e @ (Error::NotImportable(_) | Error::UnsafePath(_))) => {
                    self.reject_import(&j, e, now, report)?;
                }
                Err(e) => report.errors.push(e),
            }
        }
        Ok(())
    }
    /// None means a crash interrupted publication. Re-run the preflight
    /// against the source and reuse only the byte-identical part of the batch.
    pub(super) async fn confirm(&mut self, j: &Job, now: i64) -> Result<Option<bool>> {
        let Some(manifest) = self.manifest(j.id)? else {
            return Ok(None);
        };
        if !j.upgrade {
            manifest.recover_publication()?;
        }
        if !manifest.installed.iter().all(|s| s.same(&s.path)) {
            return Ok(None);
        }
        let files = &manifest.result.files;
        // Check indexing independently of the more expensive scan request.
        // A newly published batch starts a fresh verification window.
        let refresh_due =
            j.retry_at <= now || !matches!(j.status.as_str(), "verifying" | "mismatch");
        if refresh_due {
            self.backoff(j.id, now)?;
            self.library.refresh(j.kind, j.tmdb).await?;
        }
        if !self.library.indexed(j.kind, j.tmdb, j.sn, files).await?
            || !manifest.installed.iter().all(|s| s.same(&s.path))
        {
            return Ok(Some(false));
        }
        // The host flushes its cache and sends arrival notifications on a
        // refresh in the completing tick, even if indexing finished early.
        if !refresh_due {
            self.library.refresh(j.kind, j.tmdb).await?;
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
        // A pack can contain fewer episodes than advertised. Save its
        // actual coverage for a later single-episode replacement.
        let covered: BTreeSet<_> = files
            .iter()
            .flat_map(|f| f.episodes.iter().map(|key| key.1))
            .collect();
        tx.execute(
            "UPDATE acquire_transfers SET status='completed',cleanup=1,updated_at=?,episodes=? WHERE id=?",
            params![now, serde_json::json!(covered).to_string(), j.id],
        )?;
        if j.upgrade {
            tx.execute("UPDATE acquire_titles SET upgrade_pending=0 WHERE media_type='movie' AND tmdb_id=?", [j.tmdb])?;
        } else {
            tx.execute("UPDATE acquire_titles SET status='ready',updated_at=? WHERE media_type=? AND tmdb_id=?",params![now,j.kind.as_str(),j.tmdb])?;
            wake(&tx, j, now)?;
            if j.kind==MediaType::Movie && tx.execute(
                "UPDATE acquire_titles SET next_check_at=? WHERE media_type='movie' AND tmdb_id=? AND upgrade_pending=1",
                params![now+1,j.tmdb])?==1 {
                let original=importer::Source::inspect(&files[0].path)?;
                let receipt=serde_json::to_string(&original).map_err(|_|Error::Internal("invalid movie receipt".into()))?;
                db::put(&tx,&format!("upgrade_source:{}",j.tmdb),&receipt,now)?;
            }
        }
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
            let (state, next, installed) = match ensure_subtitles(video, &meta, &cfg).await {
                Err(e) => {
                    report.errors.push(e);
                    ("retry", now + 60, None)
                }
                Ok(files) if crate::subtitles::present(video, &lang) => {
                    // A file already on disk satisfies this request but is not ours.
                    let installed = files
                        .first()
                        .map(|p| importer::Source::inspect(p))
                        .transpose()?;
                    ("ready", i64::MAX, installed)
                }
                _ => ("missing", now + DAY, None),
            };
            self.db.execute(
                "UPDATE acquire_subtitles SET status=?,next_check_at=?,
                 metadata=json_set(metadata,'$.installed',json(?)) WHERE path=? AND lang=?",
                params![
                    state,
                    next,
                    serde_json::json!(installed).to_string(),
                    path,
                    lang
                ],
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
        // Releasing a later episode must not reset an exhausted frontier.
        db.execute("UPDATE acquire_seasons SET active_job_id=NULL,next_check_at=0,updated_at=?1,
            next_search=CASE WHEN EXISTS(SELECT 1 FROM acquire_transfers WHERE id=?4
                AND hold_started_at IS NOT NULL AND status='completed') THEN next_search ELSE 0 END,
            ready_episodes=max(ready_episodes,(SELECT count(*) FROM acquire_files WHERE media_type='tv' AND tmdb_id=?2 AND season_number=?3))
            WHERE tmdb_id=?2 AND season_number=?3",params![now,j.tmdb,j.sn,j.id])?;
    }
    Ok(())
}
