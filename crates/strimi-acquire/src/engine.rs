//! One writer owns the connection. The host supplies catalogue and library
//! adapters and calls tick periodically. Times in SQLite are Unix seconds.
//! Ready means playable. Missing episodes continue in the background.
use crate::{
    AcquireConfig, Error, Result,
    config::FeedProtocol,
    db,
    feeds::{FeedSet, MovieQuery, TvQuery},
    http,
    importer::{self, Sidecars},
    retention::{self, DiskUsage, Intent, Intents, RetentionItem, Show, WatchProgress},
    scoring::{Candidate, SeasonSize, Target, Wanted, quality_profile, rank_releases},
    subtitles::{SubtitleMetadata, ensure_subtitles},
    transfers::{
        Priority, SabnzbdClient, TorBoxClient, Torrent, Transfer, TransferStatus, choose_priority,
        disk_paused,
    },
    types::{BoxFuture, Clock, DAY, EpisodeKey, GIB, MediaType, system_clock},
};
use rusqlite::{Connection, params};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

/// The map in target must describe the full catalogue, including unaired
/// episodes. The requested subset is selected separately on each pass.
#[derive(Clone, Debug)]
pub struct CatalogueTitle {
    pub target: Target,
    pub details: Sidecars,
    pub air_times: BTreeMap<EpisodeKey, i64>,
    pub anime_ids: BTreeMap<EpisodeKey, u64>,
}
impl CatalogueTitle {
    fn aired(&self, sn: u32, now: i64) -> Vec<u32> {
        self.air_times
            .iter()
            .filter_map(|(&(s, e), &at)| (s == sn && e > 0 && at > 0 && at <= now).then_some(e))
            .collect()
    }
    fn seasons(&self) -> Vec<SeasonSize> {
        let mut totals = BTreeMap::new();
        for &(s, e) in self.air_times.keys() {
            if s > 0 && e > 0 {
                *totals.entry(s).or_default() += 1
            }
        }
        totals
            .into_iter()
            .map(|(number, episodes)| SeasonSize { number, episodes })
            .collect()
    }
}
pub trait Metadata {
    fn lookup(&self, kind: MediaType, tmdb: i64) -> BoxFuture<'_, Result<CatalogueTitle>>;
}
/// Return None on incomplete or ambiguous viewer, file or playback evidence.
/// Each item must include favorites and in-progress playback from every user.
/// A changed viewer roster invalidates a pending deletion.
#[derive(Debug, Default, Clone)]
pub struct Inventory {
    pub viewers: BTreeSet<String>,
    pub items: Vec<RetentionItem>,
    pub shows: Vec<Show>,
    pub progress: WatchProgress,
    pub intents: Intents,
}
pub trait Library {
    fn streaming(&self) -> BoxFuture<'_, Result<bool>>;
    fn refresh(&self, kind: MediaType, id: i64) -> BoxFuture<'_, Result<()>>;
    /// Only confirm a missing viewer after an authoritative removal. A short
    /// page or a failed read must not weaken playback protections.
    fn viewer_removed<'a>(&'a self, _id: &'a str) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async { Ok(false) })
    }
    fn inventory(&self) -> BoxFuture<'_, Result<Option<Inventory>>> {
        Box::pin(async { Ok(None) })
    }
}
#[derive(Default, Debug)]
pub struct TickReport {
    pub retention: Option<serde_json::Value>,
    pub submitted: usize,
    pub failed: usize,
    pub imported: usize,
    pub prefetched: Vec<(i64, u32)>,
    pub freed_bytes: u64,
    pub errors: Vec<Error>,
}

pub struct AcquireEngine<M, L> {
    db: Connection,
    cfg: AcquireConfig,
    metadata: M,
    library: L,
    clock: Clock,
    feeds: FeedSet,
    sab: Option<SabnzbdClient>,
    cloud: Option<TorBoxClient>,
}
#[derive(Debug)]
struct Job {
    id: i64,
    kind: MediaType,
    tmdb: i64,
    sn: u32,
    guid: String,
    release: String,
    backend: String,
    remote: String,
    episodes: Vec<u32>,
    status: String,
}
struct Search {
    kind: MediaType,
    id: i64,
    sn: u32,
    target: Target,
    automatic: bool,
    lead: bool,
}
impl Search {
    fn ep(&self) -> Option<u32> {
        if let Wanted::Episode((_, ep)) = self.target.wanted {
            Some(ep)
        } else {
            None
        }
    }
}
impl<M: Metadata, L: Library> AcquireEngine<M, L> {
    pub fn new(db: Connection, cfg: AcquireConfig, metadata: M, library: L) -> Result<Self> {
        Self::with_clock(db, cfg, metadata, library, system_clock())
    }
    pub fn with_clock(
        db: Connection,
        cfg: AcquireConfig,
        metadata: M,
        library: L,
        clock: Clock,
    ) -> Result<Self> {
        cfg.validate()?;
        db::init_schema(&db)?;
        for path in std::iter::once(&cfg.roots.staging_dir)
            .chain(cfg.debrid.iter().map(|c| &c.download_dir))
        {
            importer::directory(path)?;
        }
        let feeds = FeedSet::new(&cfg.feeds, clock.clone())?;
        let sab = cfg.sabnzbd.clone().map(SabnzbdClient::new).transpose()?;
        let cloud = cfg.debrid.clone().map(TorBoxClient::new).transpose()?;
        Ok(Self {
            db,
            cfg,
            metadata,
            library,
            clock,
            feeds,
            sab,
            cloud,
        })
    }
    pub fn feed_health(&self) -> Vec<serde_json::Value> {
        self.feeds.health()
    }

    pub fn connection(&self) -> &Connection {
        &self.db
    }
    pub fn into_connection(self) -> Connection {
        self.db
    }
    async fn lookup(&self, kind: MediaType, id: i64) -> Result<CatalogueTitle> {
        let mut title = self.metadata.lookup(kind, id).await?;
        if id <= 0 || title.target.ids.tmdb != Some(id) || title.target.title.trim().is_empty() {
            return Err(Error::Config("catalogue identity mismatch".into()));
        }
        if kind == MediaType::Tv {
            title.target.profile = quality_profile(&title.seasons())
        }
        Ok(title)
    }
    pub async fn request_movie(&mut self, id: i64, by: &str) -> Result<()> {
        self.request(MediaType::Movie, id, &[], by, false).await
    }
    /// An empty selection requests all regular seasons.
    pub async fn request_tv(&mut self, id: i64, seasons: &[u32], by: &str) -> Result<()> {
        self.request(MediaType::Tv, id, seasons, by, false).await
    }
    async fn request(
        &mut self,
        kind: MediaType,
        id: i64,
        seasons: &[u32],
        by: &str,
        automatic: bool,
    ) -> Result<()> {
        let title = self.lookup(kind, id).await?;
        let t = &title.target;
        let now = (self.clock)();
        let tx = self.db.transaction()?;
        tx.execute("INSERT INTO acquire_titles(media_type,tmdb_id,tvdb_id,imdb_id,title,year,quality_profile,status,requested_by,created_at,updated_at)
            VALUES(?1,?2,?3,?4,?5,?6,?7,'pending',?8,?9,?9)
            ON CONFLICT(media_type,tmdb_id) DO UPDATE SET
            status=CASE WHEN status='ready' THEN 'ready' ELSE 'pending' END,
            quality_profile=excluded.quality_profile,requested_by=CASE WHEN ?10 THEN requested_by ELSE excluded.requested_by END,
            updated_at=?9,next_search=0",params![kind.as_str(),id,t.ids.tvdb,t.ids.imdb,t.title,t.year,t.profile.as_str(),by,now,automatic])?;
        if kind == MediaType::Tv {
            let sizes = title.seasons();
            if sizes.is_empty()
                || seasons
                    .iter()
                    .any(|s| !sizes.iter().any(|v| v.number == *s))
            {
                return Err(Error::NotFound("season".into()));
            }
            for s in sizes
                .into_iter()
                .filter(|s| seasons.is_empty() || seasons.contains(&s.number))
            {
                let sn = s.number;
                tx.execute("INSERT INTO acquire_seasons(tmdb_id,season_number,status,total_episodes,aired_episodes,updated_at,automatic)
                 VALUES(?1,?2,'pending',?3,?4,?5,?6) ON CONFLICT(tmdb_id,season_number) DO UPDATE SET
                 status='pending',automatic=?6,updated_at=?5,next_search=0,total_episodes=?3,aired_episodes=?4",
                 params![id,sn,s.episodes,title.aired(sn,now).len() as i64,now,automatic])?;
                if automatic {
                    db::put(&tx, &format!("prefetch:{id}:{sn}"), "1", now)?
                } else {
                    tx.execute(
                        "DELETE FROM acquire_meta WHERE key IN (?1,?2)",
                        params![format!("evicted:{id}:{sn}"), format!("prefetch:{id}:{sn}")],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }
    pub fn retry(&mut self, kind: MediaType, id: i64) -> Result<()> {
        let tx = self.db.transaction()?;
        let now = (self.clock)();
        if tx.execute("UPDATE acquire_titles SET status='pending',next_search=0,updated_at=?3 WHERE media_type=?1 AND tmdb_id=?2 AND status!='removed'",params![kind.as_str(),id,now])?==0{return Err(Error::NotFound("title".into()))}
        if kind == MediaType::Tv {
            tx.execute("UPDATE acquire_seasons SET status='pending',next_search=0,updated_at=?2 WHERE tmdb_id=?1 AND status!='evicted'",params![id,now])?;
        }
        tx.execute(
            "DELETE FROM acquire_meta WHERE key GLOB ?",
            [format!("miss:{id}:*")],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn cancel(&mut self, kind: MediaType, id: i64) -> Result<()> {
        self.stop(kind, id, "cancelled")
    }
    /// Remove the request and stop future prefetch. This does not authorize
    /// deletion of library files. Only retention executes approved deletions.
    pub fn remove_title(&mut self, kind: MediaType, id: i64) -> Result<()> {
        self.stop(kind, id, "removed")
    }
    fn stop(&mut self, kind: MediaType, id: i64, status: &str) -> Result<()> {
        let now = (self.clock)();
        let tx = self.db.transaction()?;
        if tx.execute(
            "UPDATE acquire_titles SET status=?3,updated_at=?4 WHERE media_type=?1 AND tmdb_id=?2",
            params![kind.as_str(), id, status, now],
        )? == 0
        {
            return Err(Error::NotFound("title".into()));
        }
        tx.execute("UPDATE acquire_transfers SET status='stopping',updated_at=?3 WHERE media_type=?1 AND tmdb_id=?2 AND status IN ('queued','downloading','extracting')",params![kind.as_str(),id,now])?;
        if kind == MediaType::Tv {
            tx.execute("UPDATE acquire_seasons SET status=?2,active_job_id=NULL,updated_at=?3 WHERE tmdb_id=?1 AND status!='evicted'",params![id,status,now])?;
        }
        tx.commit()?;
        Ok(())
    }
    fn jobs(&self) -> Result<Vec<Job>> {
        let mut stmt=self.db.prepare("SELECT id,media_type,tmdb_id,season_number,release_guid,release_title,backend,remote_id,episodes,status FROM acquire_transfers WHERE status IN ('queued','downloading','extracting','stopping') ORDER BY id")?;
        let mut rows = stmt.query([])?;
        let mut jobs = vec![];
        while let Some(r) = rows.next()? {
            jobs.push(Job {
                id: r.get(0)?,
                kind: r.get::<_, String>(1)?.parse()?,
                tmdb: r.get(2)?,
                sn: r.get(3)?,
                guid: r.get(4)?,
                release: r.get(5)?,
                backend: r.get(6)?,
                remote: r.get(7)?,
                episodes: serde_json::from_str(&r.get::<_, String>(8)?)
                    .map_err(|_| Error::Internal("invalid episode list".into()))?,
                status: r.get(9)?,
            })
        }
        Ok(jobs)
    }

    /// A failure in one backend or one title leaves other work runnable.
    pub async fn tick(&mut self) -> Result<TickReport> {
        let mut report = TickReport::default();
        let now = (self.clock)();
        if let Some(saved) = db::get(&self.db, "retention_pending")? {
            let (kind, id, sn, path): (String, i64, u32, PathBuf) = serde_json::from_str(&saved)
                .map_err(|_| Error::Internal("invalid retention journal".into()))?;
            // A crash cannot authorize another unlink. Only reconcile a path
            // already absent, then wait for a new inventory and a new plan.
            if !path.try_exists()? {
                self.record_removal(&kind, id, sn, &path, now)?;
                self.library.refresh(kind.parse()?, id).await?;
            } else {
                self.db
                    .execute("DELETE FROM acquire_meta WHERE key='retention_pending'", [])?;
            }
        }
        let mut playback_known = true;
        let streaming = match self.library.streaming().await {
            Ok(v) => v,
            Err(e) => {
                report.errors.push(e);
                playback_known = false;
                true
            }
        };
        if let (Some(sab), Some(cfg)) = (&self.sab, &self.cfg.sabnzbd) {
            let limit = if streaming {
                cfg.streaming_speed_mbps
            } else {
                cfg.idle_speed_mbps
            };
            if let Err(e) = sab.set_speed_limit_mbps(limit).await {
                report.errors.push(e)
            }
        }
        self.poll(now, &mut report).await?;
        let usage = retention::disk_usage(&self.cfg.roots.staging_dir)?;
        let paused = disk_paused(
            usage.avail_bytes,
            self.cfg.min_free_gib(),
            db::get(&self.db, "paused")?.as_deref() == Some("1"),
        );
        db::put(&self.db, "paused", if paused { "1" } else { "0" }, now)?;
        self.dispatch(now, paused, usage, &mut report).await?;
        if playback_known {
            self.space(now, paused, usage, &mut report, None).await?;
        }
        Ok(report)
    }

    async fn poll(&mut self, now: i64, report: &mut TickReport) -> Result<()> {
        let jobs = self.jobs()?;
        let mut remote = BTreeMap::new();
        let mut observed = BTreeSet::new();
        if jobs.iter().any(|j| j.backend == "sabnzbd")
            && let Some(sab) = &self.sab
        {
            let (queue, history) = tokio::join!(sab.queue(), sab.history());
            if queue.is_ok() && history.is_ok() {
                observed.insert("sabnzbd");
            }
            for (history, answer) in [(false, queue), (true, history)] {
                match answer {
                    Ok(slots) => {
                        for slot in slots {
                            remote.insert(("sabnzbd", slot.id.clone()), (slot, history));
                        }
                    }
                    Err(e) => report.errors.push(e),
                }
            }
        }
        if jobs.iter().any(|j| j.backend == "torbox")
            && let Some(cloud) = &self.cloud
        {
            match cloud.list_transfers().await {
                Ok(slots) => {
                    observed.insert("torbox");
                    for slot in slots {
                        remote.insert(("torbox", slot.id.clone()), (slot, false));
                    }
                }
                Err(e) => report.errors.push(e),
            }
        }
        for j in jobs {
            let Some((slot, history)) = remote.get(&(j.backend.as_str(), j.remote.clone())) else {
                if j.status == "stopping" && observed.contains(j.backend.as_str()) {
                    self.finish(&j, "cancelled", None, now)?;
                }
                continue;
            };
            if j.status == "stopping" || matches!(slot.status, TransferStatus::Failed { .. }) {
                let stop = if j.backend == "sabnzbd" {
                    let sab = self.sab.as_ref().expect("polled backend");
                    if *history {
                        sab.delete_history(&j.remote, j.status != "stopping").await
                    } else {
                        sab.delete_job(&j.remote, true).await
                    }
                } else {
                    self.cloud
                        .as_ref()
                        .expect("polled backend")
                        .delete_transfer(remote_id(&j)?)
                        .await
                };
                if let Err(e) = stop {
                    report.errors.push(e);
                    continue;
                }
                if j.status == "stopping" {
                    self.finish(&j, "cancelled", None, now)?
                } else if let TransferStatus::Failed { reason, .. } = &slot.status {
                    self.finish(&j, "failed", Some(reason), now)?;
                    report.failed += 1
                }
                continue;
            }
            let status = match &slot.status {
                TransferStatus::Completed { path } => {
                    match self.import(&j, slot, path.clone(), now, report).await {
                        Ok(()) => report.imported += 1,
                        Err(Error::NotImportable(_) | Error::UnsafePath(_)) => {
                            self.finish(&j, "failed", Some("unverified files"), now)?;
                            report.failed += 1
                        }
                        Err(e) => report.errors.push(e),
                    }
                    continue;
                }
                TransferStatus::Downloading => "downloading",
                TransferStatus::Extracting => "extracting",
                _ => "queued",
            };
            db::put(
                &self.db,
                &format!("progress:{}", j.id),
                &serde_json::json!([
                    slot.fraction.map(|v| v.clamp(0.0, 1.0)),
                    slot.eta_seconds
                        .filter(|n| *n > 0)
                        .map(|n| now.saturating_add(n))
                ])
                .to_string(),
                now,
            )?;
            self.db.execute(
                "UPDATE acquire_transfers SET status=?,updated_at=? WHERE id=?",
                params![status, now, j.id],
            )?;
        }
        Ok(())
    }
    fn finish(&mut self, j: &Job, status: &str, reason: Option<&str>, now: i64) -> Result<()> {
        let tx = self.db.transaction()?;
        if let Some(reason) = reason {
            tx.execute(
                "INSERT OR REPLACE INTO acquire_blocklist VALUES(?,?,?,?,?)",
                params![j.guid, j.kind.as_str(), j.tmdb, reason, now],
            )?;
        }
        tx.execute(
            "UPDATE acquire_transfers SET status=?,error=?,updated_at=? WHERE id=?",
            params![status, reason, now, j.id],
        )?;
        tx.execute("UPDATE acquire_seasons SET active_job_id=NULL,next_search=0,updated_at=? WHERE active_job_id=?",params![now,j.id])?;
        tx.commit()?;
        Ok(())
    }
    async fn stage_cloud(&self, j: &Job, slot: &Transfer, path: &std::path::Path) -> Result<()> {
        let cloud = self.cloud.as_ref().expect("polled service");
        importer::directory(path)?;
        let mut names = BTreeSet::new();
        for f in &slot.files {
            let src = std::path::Path::new(&f.name);
            if !importer::is_video(src) || crate::parser::is_sample(&f.name) {
                continue;
            }
            if src.is_absolute()
                || src
                    .components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                return Err(Error::UnsafePath("invalid cloud filename".into()));
            }
            let name = src
                .file_name()
                .and_then(|v| v.to_str())
                .ok_or_else(|| Error::UnsafePath("missing filename".into()))?;
            let dest = path.join(importer::safe_name(name)?);
            if !names.insert(dest.clone()) {
                return Err(Error::NotImportable("duplicate name".into()));
            }
            if dest
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == f.size)
            {
                continue;
            }
            let url = cloud.request_download_link(remote_id(j)?, f.id).await?;
            let size = cloud.download_file_to(&url, &dest).await?;
            if size != f.size {
                return Err(Error::unexpected("TorBox", "incomplete file"));
            }
        }
        Ok(())
    }
    async fn import(
        &mut self,
        j: &Job,
        slot: &Transfer,
        path: PathBuf,
        now: i64,
        report: &mut TickReport,
    ) -> Result<()> {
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
        let root = if j.backend == "torbox" {
            self.stage_cloud(j, slot, &path).await?;
            &self.cfg.debrid.as_ref().expect("configured").download_dir
        } else {
            &self.cfg.sabnzbd.as_ref().expect("configured").complete_dir
        };
        let roots = self.cfg.roots.clone();
        let root = root.clone();
        let ids = target.ids.clone();
        // A cross-device copy must not stall the async runtime.
        let result = tokio::task::spawn_blocking(move || {
            importer::import_completed(&roots, &root, &path, &target, &title.details)
        })
        .await
        .map_err(|_| Error::Internal("import interrupted".into()))??;
        for file in &result.files {
            let episode = file.episodes.first().copied();
            let meta = SubtitleMetadata {
                ids: ids.clone(),
                episode,
                release: j.release.clone(),
                anidb_episode_id: episode.and_then(|key| title.anime_ids.get(&key).copied()),
                hash: None,
            };
            if let Err(e) = ensure_subtitles(&file.path, &meta, &self.cfg.subtitles).await {
                report.errors.push(e)
            }
        }
        self.library.refresh(j.kind, j.tmdb).await?;
        let tx = self.db.transaction()?;
        for file in result.files {
            let keys = if j.kind == MediaType::Movie {
                vec![(0, 0)]
            } else {
                file.episodes
            };
            for (sn, ep) in keys {
                tx.execute(
                    "INSERT OR IGNORE INTO acquire_files VALUES(?,?,?,?,?,?)",
                    params![
                        j.kind.as_str(),
                        j.tmdb,
                        sn,
                        ep,
                        file.path.to_string_lossy(),
                        bytes_sql(file.size_bytes)?
                    ],
                )?;
            }
        }
        tx.execute(
            "UPDATE acquire_transfers SET status='completed',updated_at=? WHERE id=?",
            params![now, j.id],
        )?;
        tx.execute("UPDATE acquire_titles SET status='ready',updated_at=? WHERE media_type=? AND tmdb_id=?",params![now,j.kind.as_str(),j.tmdb])?;
        if j.kind == MediaType::Tv {
            tx.execute("UPDATE acquire_seasons SET ready_episodes=(SELECT count(*) FROM acquire_files WHERE media_type='tv' AND tmdb_id=?1 AND season_number=?2),status='ready',next_search=0,active_job_id=NULL,updated_at=?3 WHERE tmdb_id=?1 AND season_number=?2",params![j.tmdb,j.sn,now])?;
        }
        tx.commit()?;
        Ok(())
    }
    async fn searches(
        &self,
        now: i64,
        paused: bool,
        usage: DiskUsage,
        report: &mut TickReport,
    ) -> Result<Vec<Search>> {
        let jobs = self.jobs()?;
        let rows=self.db.prepare("SELECT media_type,tmdb_id FROM acquire_titles WHERE status IN ('pending','ready') AND next_search<=? AND (media_type='tv' OR status='pending') ORDER BY updated_at,tmdb_id")?
            .query_map([now],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut searches = vec![];
        for (name, id) in rows {
            let kind = name.parse()?;
            let active: Vec<_> = jobs
                .iter()
                .filter(|j| j.kind == kind && j.tmdb == id)
                .collect();
            let title = match self.lookup(kind, id).await {
                Ok(t) => t,
                Err(e) => {
                    report.errors.push(e);
                    continue;
                }
            };
            if kind == MediaType::Movie {
                if active.is_empty() {
                    let mut target = title.target;
                    target.wanted = Wanted::Movie;
                    searches.push(Search {
                        kind,
                        id,
                        sn: 0,
                        target,
                        automatic: false,
                        lead: false,
                    });
                }
                continue;
            }
            let seasons=self.db.prepare("SELECT season_number,automatic,next_search FROM acquire_seasons WHERE tmdb_id=? AND status IN ('pending','ready','active') ORDER BY automatic,season_number")?
                .query_map([id],|r|Ok((r.get::<_,u32>(0)?,r.get::<_,bool>(1)?,r.get::<_,i64>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for (index, (sn, automatic, due)) in seasons.into_iter().enumerate() {
                if due > now
                    || automatic
                        && (paused || usage.used_pct() > self.cfg.retention.prefetch_max_used_pct)
                {
                    continue;
                }
                let aired = title.aired(sn, now);
                self.db.execute("UPDATE acquire_seasons SET aired_episodes=? WHERE tmdb_id=? AND season_number=?",params![aired.len() as i64,id,sn])?;
                let ready=self.db.prepare("SELECT episode_number FROM acquire_files WHERE media_type='tv' AND tmdb_id=? AND season_number=?")?
                    .query_map(params![id,sn],|r|r.get::<_,u32>(0))?.collect::<rusqlite::Result<BTreeSet<_>>>()?;
                let busy: BTreeSet<_> = active
                    .iter()
                    .filter(|j| j.sn == sn)
                    .flat_map(|j| j.episodes.iter().copied())
                    .collect();
                let missing: Vec<_> = aired
                    .into_iter()
                    .filter(|e| !ready.contains(e) && !busy.contains(e))
                    .collect();
                if missing.is_empty() {
                    continue;
                }
                let mut push = |wanted, lead| {
                    let mut target = title.target.clone();
                    target.wanted = wanted;
                    searches.push(Search {
                        kind,
                        id,
                        sn,
                        target,
                        automatic,
                        lead,
                    });
                };
                let fast = index == 0 && !automatic && !title.target.is_anime;
                let mut leads = false;
                if fast {
                    for &ep in missing.iter().filter(|&&e| e <= 2) {
                        let key = format!("miss:{id}:{sn}:{ep}");
                        if db::get(&self.db, &key)?
                            .and_then(|s| s.parse::<i64>().ok())
                            .is_none_or(|until| until <= now)
                        {
                            push(Wanted::Episode((sn, ep)), true);
                            leads = true;
                        }
                    }
                }
                if !leads && !paused && busy.iter().all(|&ep| ep <= 2) {
                    push(
                        Wanted::Season {
                            season: sn,
                            episodes: missing,
                        },
                        false,
                    )
                }
            }
        }
        searches.sort_by_key(|s| (s.automatic, !s.lead, s.sn));
        // One bulk slot, with a second reserved for fast starts.
        let mut bulk = false;
        searches.retain(|s| s.lead || !std::mem::replace(&mut bulk, true));
        searches.truncate(2);
        Ok(searches)
    }
    async fn find(&self, s: &Search) -> Result<Vec<Candidate>> {
        let t = &s.target;
        let mut outcome = if s.kind == MediaType::Movie {
            self.feeds
                .search_movie(&MovieQuery {
                    ids: t.ids.clone(),
                    title: t.title.clone(),
                    year: t.year,
                })
                .await
        } else {
            self.feeds
                .search_tv(&TvQuery {
                    ids: t.ids.clone(),
                    title: t.title.clone(),
                    season: Some(s.sn),
                    episode: s.ep(),
                })
                .await
        };
        let blocked=self.db.prepare("SELECT release_guid FROM acquire_blocklist WHERE media_type=?1 AND tmdb_id=?2 UNION SELECT release_guid FROM acquire_transfers WHERE media_type=?1 AND tmdb_id=?2 AND status IN ('queued','downloading','extracting')")?.query_map(params![s.kind.as_str(),s.id],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<BTreeSet<_>>>()?;
        let eligible = |r: &crate::feeds::Release| {
            !blocked.contains(&r.key())
                && match r.protocol {
                    FeedProtocol::Newznab => self.sab.is_some() && r.link.is_some(),
                    FeedProtocol::Torznab => {
                        self.cloud.is_some()
                            && (r.magnet.is_some() || r.link.is_some() || r.infohash.is_some())
                    }
                }
        };
        outcome.releases.retain(eligible);
        let mut ranked = rank_releases(&outcome.releases, t);
        if ranked.is_empty() && !s.lead {
            let words = if s.sn == 0 {
                t.title.clone()
            } else {
                format!("{} S{:02}", t.title, s.sn)
            };
            let raw = self.feeds.search_raw(Some(s.kind), &words).await;
            outcome
                .releases
                .extend(raw.releases.into_iter().filter(eligible));
            ranked = rank_releases(&outcome.releases, t);
        }
        if ranked.is_empty()
            && let Wanted::Season { episodes, .. } = &t.wanted
        {
            let mut single = t.clone();
            for &ep in episodes {
                single.wanted = Wanted::Episode((s.sn, ep));
                ranked = rank_releases(&outcome.releases, &single);
                if !ranked.is_empty() {
                    break;
                }
            }
            if ranked.is_empty()
                && let Some(&ep) = episodes.first()
            {
                single.wanted = Wanted::Episode((s.sn, ep));
                let answer = self
                    .feeds
                    .search_tv(&TvQuery {
                        ids: t.ids.clone(),
                        title: t.title.clone(),
                        season: Some(s.sn),
                        episode: Some(ep),
                    })
                    .await;
                ranked = rank_releases(
                    &answer
                        .releases
                        .into_iter()
                        .filter(eligible)
                        .collect::<Vec<_>>(),
                    &single,
                );
            }
        }
        Ok(ranked)
    }
    async fn dispatch(
        &mut self,
        now: i64,
        paused: bool,
        usage: DiskUsage,
        report: &mut TickReport,
    ) -> Result<()> {
        let searches = self.searches(now, paused, usage, report).await?;
        let results = match searches.as_slice() {
            [a, b] => {
                let (first, second) = tokio::join!(self.find(a), self.find(b));
                vec![first?, second?]
            }
            [a] => vec![self.find(a).await?],
            _ => vec![],
        };
        for (s, ranked) in searches.into_iter().zip(results) {
            let mut sent = false;
            for c in ranked {
                let size = c.release.size_bytes.unwrap_or_default();
                if paused && (size > 15 * GIB || matches!(s.target.wanted, Wanted::Season { .. })) {
                    continue;
                }
                let active = self.jobs()?;
                if active.iter().any(|j| {
                    j.guid == c.release.key()
                        || j.tmdb == s.id
                            && j.kind == s.kind
                            && j.sn == s.sn
                            && c.episodes.iter().any(|key| j.episodes.contains(&key.1))
                }) {
                    continue;
                }
                match self.submit(&s, &c, now).await {
                    Ok(()) => {
                        sent = true;
                        report.submitted += 1;
                        break;
                    }
                    Err(e) => {
                        report.errors.push(e);
                        break;
                    }
                }
            }
            if !sent {
                if let Some(ep) = s.ep() {
                    db::put(
                        &self.db,
                        &format!("miss:{}:{}:{ep}", s.id, s.sn),
                        &(now + 300).to_string(),
                        now,
                    )?;
                } else if s.kind == MediaType::Movie {
                    self.db.execute("UPDATE acquire_titles SET next_search=? WHERE media_type='movie' AND tmdb_id=?",params![now+300,s.id])?;
                } else {
                    self.db.execute("UPDATE acquire_seasons SET next_search=? WHERE tmdb_id=? AND season_number=?",params![now+300,s.id,s.sn])?;
                }
            }
        }
        Ok(())
    }
    async fn submit(&mut self, s: &Search, c: &Candidate, now: i64) -> Result<()> {
        let r = &c.release;
        let size = r.size_bytes.map(bytes_sql).transpose()?;
        let (backend, remote) = match r.protocol {
            FeedProtocol::Newznab => {
                let sab = self.sab.as_ref().expect("eligible");
                let cfg = self.cfg.sabnzbd.as_ref().expect("configured");
                let category = if s.kind == MediaType::Movie {
                    &cfg.movie_category
                } else {
                    &cfg.tv_category
                };
                let priority = if s.automatic {
                    Priority::Low
                } else {
                    choose_priority(s.lead, r.size_bytes.unwrap_or_default())
                };
                (
                    "sabnzbd",
                    sab.add_url(
                        r.link.as_ref().expect("eligible").expose(),
                        &r.title,
                        category,
                        priority,
                    )
                    .await?,
                )
            }
            FeedProtocol::Torznab => {
                let cloud = self.cloud.as_ref().expect("eligible");
                let id = if let Some(m) = &r.magnet {
                    cloud
                        .add_magnet_or_torrent(Torrent::Magnet(m.expose()), &r.title)
                        .await?
                } else if let Some(hash) = &r.infohash {
                    cloud
                        .add_magnet_or_torrent(
                            Torrent::Magnet(&format!("magnet:?xt=urn:btih:{hash}")),
                            &r.title,
                        )
                        .await?
                } else {
                    let url = r.link.as_ref().expect("eligible").expose();
                    let response = http::send("torrent file", http::client()?.get(url)).await?;
                    let data = http::bytes("torrent file", response).await?;
                    cloud
                        .add_magnet_or_torrent(Torrent::Bytes(&data), &r.title)
                        .await?
                };
                ("torbox", id.to_string())
            }
        };
        let episodes: Vec<_> = c
            .episodes
            .iter()
            .filter(|k| match &s.target.wanted {
                Wanted::Season { episodes, .. } => episodes.contains(&k.1),
                _ => true,
            })
            .map(|k| k.1)
            .collect();
        let tx = self.db.transaction()?;
        tx.execute("INSERT INTO acquire_transfers(media_type,tmdb_id,season_number,episode_number,release_guid,release_title,feed_id,backend,remote_id,size_bytes,status,created_at,updated_at,episodes)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'queued',?11,?11,?12)",
        params![s.kind.as_str(),s.id,s.sn,s.ep().or_else(||if episodes.len()==1{episodes.first().copied()}else{None}),r.key(),r.title,r.feed_id,backend,remote,size,now,serde_json::json!(episodes).to_string()])?;
        if s.kind == MediaType::Tv {
            tx.execute("UPDATE acquire_seasons SET active_job_id=?,status='active',updated_at=? WHERE tmdb_id=? AND season_number=?",params![tx.last_insert_rowid(),now,s.id,s.sn])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn protect(&self, item: &mut RetentionItem, now: i64) -> Result<()> {
        let kind = item.media_type.as_str();
        let id = item.tmdb_id;
        let root = if item.media_type == MediaType::Tv {
            &self.cfg.roots.tv_dir
        } else {
            &self.cfg.roots.movies_dir
        };
        use std::os::unix::fs::MetadataExt;
        if &item.media_root != root
            || item.tmdb_id <= 0
            || item.files.is_empty()
            || !root.is_dir()
            || root.metadata()?.dev() != self.cfg.roots.staging_dir.metadata()?.dev()
        {
            item.keep_pinned = true
        }
        item.keep_pinned |= self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM acquire_keep WHERE media_type=? AND tmdb_id=?)",
            params![kind, id],
            |r| r.get::<_, bool>(0),
        )?;
        item.active_intent|=self.db.query_row("SELECT EXISTS(SELECT 1 FROM acquire_titles WHERE media_type=?1 AND tmdb_id=?2 AND (status='pending' OR (?1='movie' AND updated_at>=?3))) OR EXISTS(SELECT 1 FROM acquire_transfers WHERE media_type=?1 AND tmdb_id=?2 AND status IN ('queued','downloading','extracting')) OR (?1='tv' AND EXISTS(SELECT 1 FROM acquire_seasons WHERE tmdb_id=?2 AND status='pending'))",params![kind,id,now-10*DAY],|r|r.get::<_,bool>(0))?;
        Ok(())
    }
    fn record_removal(
        &mut self,
        kind: &str,
        id: i64,
        sn: u32,
        path: &std::path::Path,
        now: i64,
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM acquire_files WHERE media_type=? AND tmdb_id=? AND season_number=? AND path=?",
            params![kind,id,sn,path.to_string_lossy()])?;
        if kind == "tv" {
            db::put(&tx, &format!("evicted:{id}:{sn}"), "1", now)?;
            tx.execute("UPDATE acquire_seasons SET status='evicted',
                ready_episodes=(SELECT count(*) FROM acquire_files WHERE media_type='tv' AND tmdb_id=?2 AND season_number=?3),
                updated_at=?1 WHERE tmdb_id=?2 AND season_number=?3",params![now,id,sn])?;
            tx.execute(
                "UPDATE acquire_titles SET status='evicted',updated_at=?1
                WHERE media_type='tv' AND tmdb_id=?2 AND NOT EXISTS(
                    SELECT 1 FROM acquire_seasons WHERE tmdb_id=?2 AND status!='evicted')",
                params![now, id],
            )?;
        } else {
            tx.execute("UPDATE acquire_titles SET status='evicted',updated_at=? WHERE media_type='movie' AND tmdb_id=?",params![now,id])?;
        }
        tx.execute("DELETE FROM acquire_meta WHERE key='retention_pending'", [])?;
        tx.commit()?;
        Ok(())
    }
    /// A manual pass never polls downloads or submits prefetch requests.
    pub async fn retention(&mut self, execute: bool) -> Result<TickReport> {
        if execute && !self.cfg.retention.execute {
            return Err(Error::Config("retention execution disabled".into()));
        }
        let usage = retention::disk_usage(&self.cfg.roots.staging_dir)?;
        let paused = disk_paused(
            usage.avail_bytes,
            self.cfg.min_free_gib(),
            db::get(&self.db, "paused")?.as_deref() == Some("1"),
        );
        let mut report = TickReport::default();
        self.space((self.clock)(), paused, usage, &mut report, Some(execute))
            .await?;
        Ok(report)
    }

    async fn space(
        &mut self,
        now: i64,
        paused: bool,
        usage: DiskUsage,
        report: &mut TickReport,
        manual: Option<bool>,
    ) -> Result<()> {
        let Some(mut inv) = self.library.inventory().await? else {
            return Ok(());
        };
        if inv.viewers.is_empty() || inv.viewers.iter().any(|v| v.trim().is_empty()) {
            return Ok(());
        }
        if let Some(value) = db::get(&self.db, "verified_viewers")? {
            let prior: BTreeSet<String> = serde_json::from_str(&value)
                .map_err(|_| Error::Internal("invalid viewer roster".into()))?;
            for missing in prior.difference(&inv.viewers) {
                if !self.library.viewer_removed(missing).await? {
                    return Ok(());
                }
            }
        }
        db::put(
            &self.db,
            "verified_viewers",
            &serde_json::json!(inv.viewers).to_string(),
            now,
        )?;
        let mut cfg = self.cfg.retention.clone();
        cfg.execute &= manual.unwrap_or(true);
        let meta = self
            .db
            .prepare("SELECT key FROM acquire_meta")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<BTreeSet<String>>>()?;
        {
            let mut stmt = self
                .db
                .prepare("SELECT tmdb_id,status FROM acquire_titles WHERE media_type='tv'")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let id = r.get(0)?;
                if matches!(r.get::<_, String>(1)?.as_str(), "cancelled" | "removed") {
                    inv.intents.insert(id, Intent::Stopped);
                    continue;
                }
                let seasons=self.db.prepare("SELECT season_number FROM acquire_seasons WHERE tmdb_id=? AND status IN ('pending','active','ready')")?.query_map([id],|r|r.get(0))?.collect::<rusqlite::Result<BTreeSet<_>>>()?;
                if !seasons.is_empty() {
                    match inv
                        .intents
                        .entry(id)
                        .or_insert_with(|| Intent::Active(seasons.clone()))
                    {
                        Intent::Active(set) if !set.is_empty() => set.extend(seasons),
                        _ => {}
                    }
                }
            }
        }
        let candidates = retention::prefetch_candidates(
            &inv.shows,
            &inv.progress,
            paused,
            usage.used_pct(),
            &inv.intents,
            &meta,
            now,
            &cfg,
        );
        for &(id, sn) in candidates.iter().filter(|_| manual.is_none()) {
            match self
                .request(MediaType::Tv, id, &[sn], "prefetch", true)
                .await
            {
                Ok(()) => report.prefetched.push((id, sn)),
                Err(e) => report.errors.push(e),
            }
        }
        let mut counts = BTreeMap::new();
        for item in &inv.items {
            *counts
                .entry((item.media_type, item.tmdb_id, item.season_number))
                .or_insert(0) += 1;
        }
        for item in &mut inv.items {
            if counts[&(item.media_type, item.tmdb_id, item.season_number)] != 1 {
                item.keep_pinned = true
            }
            self.protect(item, now)?
        }
        let plan = retention::plan_retention(&inv.items, usage, now, &cfg)?;
        if cfg.execute {
            retention::preflight(&plan)?;
        }
        let mut summary = vec![];
        for (rank, item) in plan.evictions() {
            let kind = item.media_type.as_str();
            let (id, sn) = (item.tmdb_id, item.season_number);
            summary.push(serde_json::json!([kind, id, sn, rank.tier]));
            if !cfg.execute {
                continue;
            }
            let disk = retention::disk_usage(&item.media_root)?;
            if disk.used_pct() <= cfg.low_pct {
                break;
            }
            // Validate each file against the live roster and watch state. If a
            // viewer starts watching mid-season, leave the remaining files alone.
            let mut removed = false;
            for file in &item.files {
                let Some(fresh) = self.library.inventory().await? else {
                    break;
                };
                if fresh.viewers != inv.viewers {
                    break;
                }
                let mut matching = fresh.items.into_iter().filter(|v| {
                    v.media_type == item.media_type && v.tmdb_id == id && v.season_number == sn
                });
                let Some(mut check) = matching.next() else {
                    break;
                };
                if matching.next().is_some() {
                    break;
                }
                self.protect(&mut check, now)?;
                if !removed && &check != item {
                    break;
                }
                if check.media_root != item.media_root
                    || check.files.iter().any(|f| !item.files.contains(f))
                    || !check.files.contains(file)
                    || retention::rank(&check, now, &cfg).is_none_or(|r| r.tier != rank.tier)
                {
                    break;
                }
                check.files = vec![file.clone()];
                let one = retention::plan_retention(&[check], usage, now, &cfg)?;
                let path = file
                    .path
                    .to_str()
                    .ok_or_else(|| Error::UnsafePath("invalid library path".into()))?;
                db::put(
                    &self.db,
                    "retention_pending",
                    &serde_json::json!([kind, id, sn, path]).to_string(),
                    now,
                )?;
                let result = retention::execute_retention_plan(&one, false)?;
                if result.deleted.is_empty() {
                    break;
                }
                self.record_removal(kind, id, sn, &file.path, now)?;
                removed = true;
                report.freed_bytes += result.freed_bytes;
            }
            if !removed {
                continue;
            }
            if let Err(e) = self.library.refresh(item.media_type, id).await {
                report.errors.push(e)
            }
        }
        report.retention = Some(serde_json::json!({
            "complete":true,"dryRun":!cfg.execute,"bytesToFree":plan.bytes_to_free,
            "plannedBytes":plan.planned_bytes,"freedBytes":report.freed_bytes,
            "evictions":plan.evictions().iter().map(|(rank,item)|serde_json::json!({
                "mediaType":item.media_type.as_str(),"tmdbId":item.tmdb_id,"seasonNumber":item.season_number,
                "tier":rank.tier,"sizeBytes":item.size_bytes
            })).collect::<Vec<_>>(),"prefetch":candidates
        }));
        self.db.execute("INSERT INTO acquire_retention_log(ran_at,dry_run,used_pct,planned_bytes,freed_bytes,summary_json) VALUES(?,?,?,?,?,?)",params![now,!cfg.execute,usage.used_pct(),bytes_sql(plan.planned_bytes)?,bytes_sql(report.freed_bytes)?,serde_json::json!(summary).to_string()])?;
        Ok(())
    }
}

fn bytes_sql(size: u64) -> Result<i64> {
    i64::try_from(size).map_err(|_| Error::Internal("size out of range".into()))
}
fn remote_id(j: &Job) -> Result<u64> {
    j.remote
        .parse()
        .map_err(|_| Error::unexpected("TorBox", "invalid transfer id"))
}
