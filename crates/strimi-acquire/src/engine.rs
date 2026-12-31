//! One writer owns the connection. The host supplies catalogue and library
//! adapters and calls tick periodically. Times in SQLite are Unix seconds.
//! Ready means playable. Missing episodes continue in the background.
mod lifecycle;
mod replacement;
mod storage;
use crate::{
    AcquireConfig, Error, Result,
    config::FeedProtocol,
    db,
    feeds::{FeedSet, MovieQuery, Release, SearchOutcome, TvQuery},
    http,
    importer::{self, Sidecars},
    parser::Resolution,
    retention::{self, DiskUsage, Intent, Intents, RetentionItem, Show, WatchProgress},
    scoring::{Candidate, QualityProfile, SeasonSize, Target, Wanted, quality_profile},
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

const STALL_SECONDS: i64 = 900;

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
    /// Playable identities, including files this worker did not import. This
    /// is evidence of presence only, never permission to replace or delete.
    fn episodes(&self, id: i64) -> BoxFuture<'_, Result<BTreeSet<EpisodeKey>>> {
        let inventory = self.inventory();
        Box::pin(async move {
            let mut present = BTreeSet::new();
            if let Some(inv) = inventory.await? {
                for show in inv.shows.into_iter().filter(|s| s.tmdb_id == id) {
                    for (sn, season) in show.seasons {
                        present.extend(
                            season
                                .episodes
                                .into_iter()
                                .filter_map(|(ep, (_, here))| here.then_some((sn, ep))),
                        );
                    }
                }
            }
            Ok(present)
        })
    }
    /// Available and total space for the volume holding `path`.
    fn disk_usage(&self, path: &std::path::Path) -> Result<retention::DiskUsage> {
        retention::disk_usage(path)
    }
    /// Return None to veto. Hosts can return an owned lock shared with playback
    /// starts. It remains held across the final inventory check and unlink.
    fn reserve_eviction<'a>(
        &'a self,
        _path: &'a std::path::Path,
    ) -> BoxFuture<'a, Result<Option<Box<dyn Send>>>> {
        Box::pin(async { Ok(Some(Box::new(()) as Box<dyn Send>)) })
    }
    /// A refresh request can merely queue a scan. Require an indexed file
    /// before retiring its source. Synchronous hosts can attest directly.
    fn indexed<'a>(
        &'a self,
        kind: MediaType,
        id: i64,
        sn: u32,
        files: &'a [importer::ImportedFile],
    ) -> BoxFuture<'a, Result<bool>> {
        let inventory = self.inventory();
        Box::pin(async move {
            let Some(inv) = inventory.await? else {
                return Ok(false);
            };
            let Some(item) = inv
                .items
                .iter()
                .find(|i| i.media_type == kind && i.tmdb_id == id && i.season_number == sn)
            else {
                return Ok(false);
            };
            let season = inv
                .shows
                .iter()
                .find(|show| show.tmdb_id == id)
                .and_then(|show| show.seasons.get(&sn));
            // Jellyfin indexes a multi-episode path once under its first
            // episode. The validated range NFO supplies the remaining span.
            Ok(files.iter().all(|file| {
                item.files.iter().any(|p| p.path == file.path)
                    && (kind == MediaType::Movie
                        || file.episodes.first().is_some_and(|key| {
                            season
                                .and_then(|s| s.episodes.get(&key.1))
                                .is_some_and(|v| v.1)
                        }))
            }))
        })
    }
    /// Hosts without per-title evidence must defer while anything is playing.
    fn is_playing(&self, _kind: MediaType, _id: i64) -> BoxFuture<'_, Result<bool>> {
        self.streaming()
    }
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
    pub feeds: FeedCounts,
    pub retention: Option<serde_json::Value>,
    pub submitted: usize,
    pub failed: usize,
    pub wake: bool,
    pub imported: usize,
    pub upgraded: usize,
    pub prefetched: Vec<(i64, u32)>,
    pub freed_bytes: u64,
    pub errors: Vec<Error>,
}

#[derive(Default, Debug)]
pub struct FeedCounts {
    pub answered: usize,
    pub failed: usize,
    pub cooling_down: usize,
    pub malformed: usize,
    pub truncated: usize,
    pub budget_exhausted: usize,
}
pub struct AcquireEngine<M, L> {
    workers: BTreeMap<i64, storage::Worker>,
    worker_wait: std::time::Duration,
    retry_stalls: BTreeSet<i64>,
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
    upgrade: bool,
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
    correlation: String,
    absences: u32,
    bulk: bool,
    cleanup: bool,
    budget: u64,
    retry_at: i64,
}
impl Job {
    fn parked(&self) -> bool {
        matches!(self.status.as_str(), "stalled" | "mismatch")
    }
    fn in_flight(&self) -> bool {
        matches!(
            self.status.as_str(),
            "submitting" | "queued" | "downloading" | "extracting" | "verifying"
        )
    }
}

struct Search {
    upgrade: bool,
    kind: MediaType,
    id: i64,
    sn: u32,
    target: Target,
    automatic: bool,
    lead: bool,
    lookahead: Option<u32>,
    missing: BTreeSet<u32>,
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
struct Found {
    ranked: Vec<Candidate>,
    outcome: SearchOutcome,
    cache_error: Option<Error>,
    exhausted: bool,
}

struct Dispatch {
    upgrade: bool,
    blocked: BTreeSet<String>,
    missing: BTreeSet<u32>,
    season: u32,
    paused: bool,
    sab: Option<u64>,
    cloud: Option<(u64, u64)>,
}

fn prioritize_fast_start(ranked: &mut [Candidate]) -> bool {
    let Some(index) = ranked.iter().position(|c| {
        c.resolution == Resolution::Hd1080
            && !c.fallback_audio
            && c.release.size_bytes.is_some_and(|bytes| bytes <= 8 * GIB)
    }) else {
        return false;
    };
    ranked[..=index].rotate_right(1);
    true
}

fn budget(c: &Candidate, target: &Target) -> u64 {
    c.release
        .size_bytes
        .unwrap_or_else(|| crate::scoring::size_bounds(target, c.resolution, c.episodes.len()).1)
}

impl Dispatch {
    fn eligible(&self, r: &Release, target: &Target) -> Option<(Candidate, u64)> {
        if self.blocked.contains(&r.key()) {
            return None;
        }
        let c = crate::scoring::evaluate(r, target).ok()?;
        if !c.eligible(self.upgrade)
            || c.episodes
                .iter()
                .any(|(sn, ep)| *sn != self.season || !self.missing.contains(ep))
        {
            return None;
        }
        let limit = match r.protocol {
            FeedProtocol::Newznab if r.link.is_some() => self.sab?,
            FeedProtocol::Torznab
                if r.magnet.is_some() || r.link.is_some() || r.infohash.is_some() =>
            {
                let (single, other) = self.cloud?;
                if c.episodes.len() == 1 { single } else { other }
            }
            _ => return None,
        };
        Some((c, limit))
    }

    fn can_dispatch(&self, r: &Release, target: &Target) -> Option<Candidate> {
        let (c, limit) = self.eligible(r, target)?;
        let size = budget(&c, target);
        if size > limit
            || self.paused && (size > 15 * GIB || matches!(target.wanted, Wanted::Season { .. }))
        {
            return None;
        }
        Some(c)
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
        let engine = Self {
            workers: BTreeMap::new(),
            worker_wait: std::time::Duration::from_millis(100),
            retry_stalls: BTreeSet::new(),
            db,
            cfg,
            metadata,
            library,
            clock,
            feeds,
            sab,
            cloud,
        };
        let tx = engine.db.unchecked_transaction()?;
        tx.execute("DELETE FROM acquire_reservations", [])?;
        for j in &engine.jobs()? {
            storage::reserve(&tx, &engine.cfg, &engine.library, j, false)?;
        }
        tx.commit()?;
        Ok(engine)
    }
    /// Limit the time a scheduler tick can spend awaiting each import.
    /// Single-step callers can wait for the worker without polling again.
    pub fn with_worker_wait(mut self, wait: std::time::Duration) -> Self {
        self.worker_wait = wait;
        self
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
    async fn present(&self, id: i64) -> Result<BTreeSet<EpisodeKey>> {
        let mut present = self.library.episodes(id).await?;
        // The importer can already see its own published files on disk
        // before the media server confirms them. They are still busy.
        for job in self.jobs()?.into_iter().filter(|j| {
            j.kind == MediaType::Tv
                && j.tmdb == id
                && matches!(j.status.as_str(), "verifying" | "mismatch")
        }) {
            for ep in job.episodes {
                present.remove(&(job.sn, ep));
            }
        }
        let mut stmt = self.db.prepare("SELECT season_number,episode_number FROM acquire_files WHERE media_type='tv' AND tmdb_id=?")?;
        for row in stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))? {
            present.insert(row?);
        }
        Ok(present)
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
        let present = if kind == MediaType::Tv {
            self.present(id).await?
        } else {
            BTreeSet::new()
        };
        let t = &title.target;
        let now = (self.clock)();
        let tx = self.db.transaction()?;
        tx.execute("INSERT INTO acquire_titles(media_type,tmdb_id,tvdb_id,imdb_id,title,year,quality_profile,status,requested_by,created_at,updated_at)
            VALUES(?1,?2,?3,?4,?5,?6,?7,'pending',?8,?9,?9)
            ON CONFLICT(media_type,tmdb_id) DO UPDATE SET
            status=CASE WHEN status='ready' THEN 'ready' ELSE 'pending' END,
            quality_profile=excluded.quality_profile,requested_by=CASE WHEN ?10 THEN requested_by ELSE excluded.requested_by END,
            updated_at=?9,next_search=0,next_check_at=0",params![kind.as_str(),id,t.ids.tvdb,t.ids.imdb,t.title,t.year,t.profile.as_str(),by,now,automatic])?;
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
                let aired = title.aired(sn, now);
                let owned = aired
                    .iter()
                    .filter(|&&ep| present.contains(&(sn, ep)))
                    .count();
                tx.execute("INSERT INTO acquire_seasons(tmdb_id,season_number,status,total_episodes,aired_episodes,updated_at,automatic,ready_episodes,refill)
                 VALUES(?1,?2,'pending',?3,?4,?5,?6,?7,?8) ON CONFLICT(tmdb_id,season_number) DO UPDATE SET
                 status='pending',automatic=?6,updated_at=?5,next_search=0,next_check_at=0,total_episodes=?3,aired_episodes=?4,
                 ready_episodes=?7,refill=?8",
                 params![id,sn,s.episodes,aired.len() as i64,now,automatic,owned as i64,!automatic && owned>0 && owned<aired.len()])?;
                tx.execute(
                    "DELETE FROM acquire_evictions WHERE kind='tv' AND title=? AND season=?",
                    params![id, sn],
                )?;
                if automatic {
                    db::put(&tx, &format!("prefetch:{id}:{sn}"), "1", now)?
                } else {
                    tx.execute(
                        "DELETE FROM acquire_meta WHERE key IN (?1,?2) OR key GLOB ?3",
                        params![
                            format!("evicted:{id}:{sn}"),
                            format!("prefetch:{id}:{sn}"),
                            format!("miss:{id}:{sn}:*"),
                        ],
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
        if tx.execute("UPDATE acquire_titles SET status=CASE WHEN status='ready' AND upgrade_pending=1 THEN status ELSE 'pending' END,next_search=0,next_check_at=0,updated_at=?3 WHERE media_type=?1 AND tmdb_id=?2 AND status!='removed'",params![kind.as_str(),id,now])?==0{return Err(Error::NotFound("title".into()))}
        if kind == MediaType::Tv {
            tx.execute("UPDATE acquire_seasons SET status='pending',next_search=0,next_check_at=0,updated_at=?2 WHERE tmdb_id=?1 AND status!='evicted'",params![id,now])?;
        }
        tx.execute(
            "UPDATE acquire_transfers SET retry_at=0,retry_delay=0
             WHERE media_type=?1 AND tmdb_id=?2 AND status IN ('stalled','mismatch')",
            params![kind.as_str(), id],
        )?;
        tx.execute(
            "DELETE FROM acquire_meta WHERE key GLOB ?",
            [format!("miss:{id}:*")],
        )?;
        let stalled = tx
            .prepare(
                "SELECT id FROM acquire_transfers WHERE media_type=? AND tmdb_id=?
            AND status='stalled' AND backend='sabnzbd' AND remote_id!=''",
            )?
            .query_map(params![kind.as_str(), id], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        tx.commit()?;
        self.retry_stalls.extend(stalled);
        Ok(())
    }
    pub fn cancel(&mut self, kind: MediaType, id: i64) -> Result<()> {
        self.stop(kind, id, "cancelled", &BTreeSet::new())
    }
    /// Include seasons found on disk before the worker began tracking this show.
    pub fn cancel_refill(&mut self, id: i64, occupied: &BTreeSet<u32>) -> Result<()> {
        self.stop(MediaType::Tv, id, "cancelled", occupied)
    }
    /// Remove the request and stop future prefetch. This does not authorize
    /// deletion of library files. Only retention executes approved deletions.
    pub fn remove_title(&mut self, kind: MediaType, id: i64) -> Result<()> {
        self.stop(kind, id, "removed", &BTreeSet::new())
    }
    fn stop(
        &mut self,
        kind: MediaType,
        id: i64,
        status: &str,
        occupied: &BTreeSet<u32>,
    ) -> Result<()> {
        let now = (self.clock)();
        let tx = self.db.transaction()?;
        if tx.execute(
            "UPDATE acquire_titles SET status=?3,updated_at=?4 WHERE media_type=?1 AND tmdb_id=?2",
            params![kind.as_str(), id, status, now],
        )? == 0
        {
            return Err(Error::NotFound("title".into()));
        }
        tx.execute("UPDATE acquire_transfers SET status='stopping',updated_at=?3 WHERE media_type=?1 AND tmdb_id=?2 AND status IN ('queued','downloading','extracting','submitting','reconciling','verifying','holding','stalled','mismatch')",params![kind.as_str(),id,now])?;
        if kind == MediaType::Tv {
            tx.execute("UPDATE acquire_seasons SET status=?2,active_job_id=NULL,updated_at=?3 WHERE tmdb_id=?1 AND status!='evicted'",params![id,status,now])?;
            if status == "cancelled" {
                tx.execute(
                    "UPDATE acquire_seasons SET status='partial'
                    WHERE tmdb_id=?1 AND status='cancelled' AND (ready_episodes>0 OR EXISTS (
                      SELECT 1 FROM acquire_files f WHERE f.media_type='tv' AND f.tmdb_id=?1
                      AND f.season_number=acquire_seasons.season_number))",
                    [id],
                )?;
                for sn in occupied {
                    tx.execute(
                        "UPDATE acquire_seasons SET status='partial'
                        WHERE tmdb_id=? AND season_number=? AND status='cancelled'",
                        params![id, sn],
                    )?;
                }
            }
        }
        tx.commit()?;
        for j in self.jobs()?.into_iter().filter(|j| j.status == "stopping") {
            self.workers.remove(&j.id);
        }
        Ok(())
    }
    fn jobs(&self) -> Result<Vec<Job>> {
        let mut stmt=self.db.prepare("SELECT id,media_type,tmdb_id,season_number,release_guid,release_title,backend,remote_id,episodes,status,correlation,absences,bulk,cleanup,budget,retry_at,upgrade FROM acquire_transfers WHERE cleanup=1 OR status IN ('queued','downloading','extracting','stopping','submitting','reconciling','verifying','holding','stalled','mismatch') ORDER BY coalesce(episode_number,0),id")?;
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
                correlation: r.get(10)?,
                absences: r.get(11)?,
                bulk: r.get(12)?,
                cleanup: r.get(13)?,
                budget: r.get::<_, i64>(14)? as u64,
                retry_at: r.get(15)?,
                upgrade: r.get(16)?,
            })
        }
        Ok(jobs)
    }

    /// A failure in one backend or one title leaves other work runnable.
    pub async fn tick(&mut self) -> Result<TickReport> {
        let result = self.run_tick().await;
        let now = (self.clock)();
        let tx = self.db.transaction()?;
        let parked: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM acquire_transfers WHERE status IN ('stalled','mismatch'))",
            [],
            |row| row.get(0),
        )?;
        let success = !parked
            && result
                .as_ref()
                .is_ok_and(|r| r.errors.is_empty() && r.failed == 0);
        if success {
            db::put(&tx, "last_success_at", &now.to_string(), now)?;
            db::put(&tx, "consecutive_errors", "0", now)?;
        } else {
            tx.execute(
                "INSERT OR IGNORE INTO acquire_meta VALUES('last_success_at','0',?)",
                [now],
            )?;
            tx.execute(
                "INSERT INTO acquire_meta VALUES('consecutive_errors','1',?1)
                ON CONFLICT(key) DO UPDATE SET value=value+1,updated_at=?1",
                [now],
            )?;
        }
        tx.commit()?;
        result
    }

    async fn run_tick(&mut self) -> Result<TickReport> {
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
        self.release_holds(now, &mut report, true).await?;
        self.subtitle_work(now, &mut report).await?;
        let usage = self.library.disk_usage(&self.cfg.roots.staging_dir)?;
        let paused = disk_paused(
            usage.avail_bytes,
            self.cfg.min_free_gib(),
            db::get(&self.db, "paused")?.as_deref() == Some("1"),
        );
        db::put(&self.db, "paused", if paused { "1" } else { "0" }, now)?;
        self.dispatch(now, paused, usage, &mut report).await?;
        // A search can have entered backoff since the poll.
        self.release_holds(now, &mut report, false).await?;
        if playback_known {
            self.space(now, paused, usage, &mut report, None).await?;
        }
        Ok(report)
    }

    async fn poll(&mut self, now: i64, report: &mut TickReport) -> Result<()> {
        // Expire the slot even when the backend is unreachable or a local
        // file copy keeps failing. Parked work still owns its reservation.
        self.db.execute("UPDATE acquire_transfers SET status=CASE WHEN status='verifying'
            THEN 'mismatch' ELSE 'stalled' END
            WHERE status IN ('queued','downloading','extracting','submitting','reconciling','verifying')
            AND coalesce(last_progress_at,created_at)<=?", [now.saturating_sub(STALL_SECONDS)])?;
        let mut jobs = self.jobs()?;
        // Stop expired downloads before retry backoff can hide a stalled job.
        // Held and published imports still need their playback and indexing checks.
        for j in &mut jobs {
            if j.upgrade
                && matches!(
                    j.status.as_str(),
                    "queued"
                        | "downloading"
                        | "extracting"
                        | "submitting"
                        | "reconciling"
                        | "stalled"
                )
                && self.upgrade_expired(j.tmdb, now)?
            {
                let tx = self.db.transaction()?;
                tx.execute(
                    "UPDATE acquire_transfers SET status='stopping',updated_at=? WHERE id=?",
                    params![now, j.id],
                )?;
                Self::end_upgrade(&tx, j.tmdb)?;
                tx.commit()?;
                self.workers.remove(&j.id);
                j.status = "stopping".into();
            }
        }
        // A renamed transfer is still ours while parked or awaiting publication.
        let owned = jobs
            .iter()
            .filter(|j| j.backend == "sabnzbd")
            .map(|j| j.remote.clone())
            .collect();
        jobs.retain(|j| j.status != "holding" && (!j.parked() || j.retry_at <= now));
        let mut remote = BTreeMap::new();
        let mut observed = BTreeSet::new();
        if jobs.iter().any(|j| j.backend == "sabnzbd")
            && let Some(sab) = &self.sab
        {
            let (queue, history) = tokio::join!(sab.queue(), sab.history_for(&owned));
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
        // A viewer retry applies once, only to the jobs stalled when they tapped.
        let retry_stalls = std::mem::take(&mut self.retry_stalls);
        for mut j in jobs {
            let complete = observed.contains(j.backend.as_str());
            if j.cleanup && j.remote.is_empty() {
                self.cleaned(&j)?;
                continue;
            }
            if j.status == "stalled" {
                self.backoff(j.id, now)?;
            }
            if !j.cleanup && j.status != "stopping" && self.has_manifest(j.id)? {
                match self.confirm(&j, now).await {
                    Ok(Some(done)) => {
                        if !done {
                            continue;
                        }
                        if j.upgrade {
                            report.upgraded += 1;
                        } else {
                            report.imported += 1;
                        }
                        j.cleanup = true;
                        j.status = "completed".into();
                    }
                    Ok(None) => {}
                    Err(e) => {
                        report.errors.push(e);
                        continue;
                    }
                }
            }
            if j.remote.is_empty() && complete && !j.correlation.is_empty() {
                let mut matches = remote.iter().filter(|((backend, _), (t, _))| {
                    *backend == j.backend
                        && t.name.split_whitespace().next() == Some(&j.correlation)
                });
                if let Some(((_, id), _)) = matches.next() {
                    if matches.next().is_some() {
                        report
                            .errors
                            .push(Error::Internal("ambiguous transfer identity".into()));
                        continue;
                    }
                    j.remote = id.clone();
                    self.db.execute(
                        "UPDATE acquire_transfers SET remote_id=?,absences=0 WHERE id=?",
                        params![id, j.id],
                    )?;
                }
            }
            let Some((slot, history)) = remote.get(&(j.backend.as_str(), j.remote.clone())) else {
                if !complete {
                    continue;
                }
                if j.cleanup || j.status == "stopping" && !j.remote.is_empty() {
                    if !j.cleanup {
                        self.finish(&j, "cancelled", None, now)?
                    }
                    self.cleaned(&j)?;
                } else if j.absences >= 2 {
                    let status = if j.status == "stopping" {
                        "cancelled"
                    } else {
                        "lost"
                    };
                    self.finish(&j, status, None, now)?;
                    self.cleaned(&j)?;
                    report.errors.push(Error::Internal(
                        "remote job absent on three complete polls".into(),
                    ));
                } else {
                    self.db.execute("UPDATE acquire_transfers SET absences=absences+1,status=CASE WHEN status IN ('stopping','stalled','mismatch') THEN status ELSE 'reconciling' END,updated_at=? WHERE id=?",params![now,j.id])?;
                }
                continue;
            };
            if j.absences != 0 {
                self.db
                    .execute("UPDATE acquire_transfers SET absences=0 WHERE id=?", [j.id])?;
            }
            if !j.cleanup && j.status != "stopping" {
                match &slot.status {
                    TransferStatus::Failed {
                        reason,
                        encrypted,
                        incomplete,
                    } => {
                        report.wake |= j.backend == "sabnzbd" && (*encrypted || *incomplete);
                        self.finish(&j, "failed", Some(reason), now)?;
                        report.failed += 1;
                        j.status = "failed".into();
                    }
                    TransferStatus::Completed { path } => {
                        self.progress(&j, "extracting", Some(1.0), now)?;
                        match self.import(&j, slot, path.clone(), now).await {
                            Ok(false) => continue,
                            Ok(true) => {
                                report.imported += 1;
                                j.status = "completed".into();
                            }
                            Err(e @ (Error::NotImportable(_) | Error::UnsafePath(_))) => {
                                self.reject_import(&j, e, now, report)?;
                                j.status = "failed".into();
                            }
                            Err(e) => {
                                report.errors.push(e);
                                continue;
                            }
                        }
                    }
                    _ if complete
                        && !history
                        && retry_stalls.contains(&j.id)
                        && j.status == "stalled" =>
                    {
                        // History wins over the queue. A resumed download must
                        // also survive the retry, even if it was parked locally.
                        self.progress(&j, "downloading", slot.fraction, now)?;
                        let frozen: bool = self.db.query_row(
                            "SELECT status='stalled' FROM acquire_transfers WHERE id=?",
                            [j.id],
                            |r| r.get(0),
                        )?;
                        if frozen {
                            self.finish(&j, "failed", Some("stalled"), now)?;
                            report.failed += 1;
                            j.status = "failed".into();
                        }
                    }
                    _ => {}
                }
            }
            if j.cleanup || matches!(j.status.as_str(), "stopping" | "failed" | "completed") {
                if j.status == "stopping" {
                    self.finish(&j, "cancelled", None, now)?
                }
                self.workers.remove(&j.id);
                if j.status == "failed" {
                    storage::remove_stage(&self.cfg, &j)?;
                }
                let stop = if j.backend == "sabnzbd" {
                    let sab = self.sab.as_ref().expect("polled backend");
                    if *history {
                        if j.status == "failed"
                            && matches!(slot.status, TransferStatus::Completed { .. })
                        {
                            sab.delete_history(&j.remote, true).await
                        } else {
                            sab.delete_history(&j.remote, false).await
                        }
                    } else {
                        sab.delete_job(&j.remote, j.status != "completed").await
                    }
                } else {
                    self.cloud
                        .as_ref()
                        .expect("polled backend")
                        .delete_transfer(remote_id(&j)?)
                        .await
                };
                match stop {
                    Ok(()) => self.cleaned(&j)?,
                    Err(e) => report.errors.push(e),
                }
                continue;
            }
            let status = match slot.status {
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
            self.progress(&j, status, slot.fraction, now)?;
        }
        Ok(())
    }

    fn progress(&self, job: &Job, status: &str, fraction: Option<f64>, now: i64) -> Result<()> {
        // Keep a high water mark. Alternating stale and current reports or
        // a missing percentage must never restart the stall deadline.
        self.db.execute(
            "UPDATE acquire_transfers SET updated_at=?2,
            status=CASE WHEN status='stalled' AND coalesce(?3,0)<=coalesce(last_fraction,0)
                THEN status ELSE ?4 END,
            last_progress_at=CASE WHEN ?3>coalesce(last_fraction,0) THEN ?2
                ELSE coalesce(last_progress_at,created_at) END,
            last_fraction=max(coalesce(last_fraction,0),coalesce(?3,0)),
            retry_at=CASE WHEN ?3>coalesce(last_fraction,0) THEN 0 ELSE retry_at END,
            retry_delay=CASE WHEN ?3>coalesce(last_fraction,0) THEN 0 ELSE retry_delay END
            WHERE id=?1",
            params![job.id, now, fraction.map(|f| f.clamp(0.0, 1.0)), status],
        )?;
        Ok(())
    }

    fn backoff(&self, id: i64, now: i64) -> Result<()> {
        self.db.execute(
            "UPDATE acquire_transfers SET
            retry_delay=min(300,max(30,retry_delay*2)),
            retry_at=?1+min(300,max(30,retry_delay*2)) WHERE id=?2",
            params![now, id],
        )?;
        Ok(())
    }

    async fn searches(
        &self,
        now: i64,
        paused: bool,
        usage: DiskUsage,
        report: &mut TickReport,
    ) -> Result<Vec<Search>> {
        let jobs: Vec<_> = self.jobs()?.into_iter().filter(|j| !j.cleanup).collect();
        let mut bulk = jobs
            .iter()
            .any(|j| j.bulk && j.status != "holding" && !j.parked());
        let upgrades_allowed = !paused && usage.used_pct() < self.cfg.retention.high_pct;
        let rows=self.db.prepare("SELECT media_type,tmdb_id,status='ready' AND upgrade_pending=1 AS upgrading FROM acquire_titles t INDEXED BY acquire_due_title
            WHERE status IN ('pending','ready','scheduled') AND next_check_at<=?1 AND next_search<=?1
            AND ((media_type='movie' AND NOT ?2 AND (status='pending' OR (upgrading AND ?3)) AND NOT EXISTS(
                SELECT 1 FROM acquire_transfers WHERE media_type='movie' AND tmdb_id=t.tmdb_id AND status IN ('queued','downloading','extracting','submitting','reconciling','verifying','holding','stalled','mismatch','stopping')))
                OR (media_type='tv' AND EXISTS(SELECT 1 FROM acquire_seasons s WHERE s.tmdb_id=t.tmdb_id
                AND s.status IN ('pending','ready','active','scheduled') AND s.next_check_at<=?1 AND s.next_search<=?1)))
            ORDER BY upgrading,next_check_at,tmdb_id LIMIT 12")?
            .query_map(params![now,bulk,upgrades_allowed],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,bool>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut searches = vec![];
        for (name, id, upgrade) in rows {
            if upgrade && self.upgrade_expired(id, now)? {
                Self::end_upgrade(&self.db, id)?;
                continue;
            }
            let kind = name.parse()?;
            let active: Vec<_> = jobs
                .iter()
                .filter(|j| j.kind == kind && j.tmdb == id)
                .collect();
            self.db.execute(
                "UPDATE acquire_titles SET next_check_at=? WHERE media_type=? AND tmdb_id=?",
                params![now + 60, name, id],
            )?;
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
                        upgrade,
                        automatic: upgrade,
                        lead: false,
                        lookahead: None,
                        missing: BTreeSet::new(),
                    });
                }
                continue;
            }
            let present = match self.present(id).await {
                Ok(episodes) => episodes,
                Err(e) => {
                    report.errors.push(e);
                    continue;
                }
            };
            let seasons=self.db.prepare("SELECT season_number,automatic,max(next_search,next_check_at) FROM acquire_seasons WHERE tmdb_id=? AND status IN ('pending','ready','active','scheduled') ORDER BY automatic,season_number")?
                .query_map([id],|r|Ok((r.get::<_,u32>(0)?,r.get::<_,bool>(1)?,r.get::<_,i64>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for (index, (sn, automatic, due)) in seasons.into_iter().enumerate() {
                if due > now {
                    continue;
                }
                let aired = title.aired(sn, now);

                let ready = |ep: &u32| present.contains(&(sn, *ep));
                let busy: BTreeSet<_> = active
                    .iter()
                    .filter(|j| j.sn == sn)
                    .flat_map(|j| j.episodes.iter().copied())
                    .collect();
                let missing: Vec<_> = aired
                    .iter()
                    .copied()
                    .filter(|e| !ready(e) && !busy.contains(e))
                    .collect();
                let owned = aired.iter().filter(|e| ready(e)).count();
                let state = if aired.is_empty() {
                    "scheduled"
                } else if owned == aired.len() {
                    "ready"
                } else if aired.iter().any(|e| busy.contains(e) && !ready(e)) {
                    "active"
                } else {
                    "pending"
                };
                let next = if missing.is_empty() {
                    title
                        .air_times
                        .iter()
                        .filter_map(|(&(n, _), &at)| (sn == n && at > now).then_some(at))
                        .min()
                        .unwrap_or(now + DAY)
                        .min(now + DAY)
                } else {
                    now + 60
                };
                self.db.execute("UPDATE acquire_seasons SET status=?,aired_episodes=?,ready_episodes=?,total_episodes=?,next_check_at=?,active_job_id=?,
                    refill=CASE WHEN ?1='ready' THEN 0 ELSE refill END WHERE tmdb_id=? AND season_number=?",
                    params![state,aired.len() as i64,owned as i64,title.air_times.keys().filter(|k|k.0==sn && k.1>0).count() as i64,next,active.iter().find(|j|j.sn==sn).map(|j|j.id),id,sn])?;
                if missing.is_empty()
                    || automatic
                        && (paused || usage.used_pct() > self.cfg.retention.prefetch_max_used_pct)
                {
                    continue;
                }
                let mut push = |wanted, lead, lookahead| {
                    let mut target = title.target.clone();
                    target.wanted = wanted;
                    searches.push(Search {
                        upgrade: false,
                        kind,
                        id,
                        sn,
                        target,
                        automatic,
                        lead,
                        lookahead,
                        missing: missing.iter().copied().collect(),
                    });
                };
                // Find the frontier before subtracting busy work. A transfer in
                // flight permits just its immediate neighbour, never the next hole.
                let Some(&front) = aired.iter().find(|e| !ready(e)) else {
                    continue;
                };
                let lookahead = busy.contains(&front);
                let ep = if lookahead {
                    let Some(next) = front.checked_add(1) else {
                        continue;
                    };
                    if !missing.contains(&next)
                        || !active
                            .iter()
                            .any(|j| j.sn == sn && j.episodes.contains(&front) && j.in_flight())
                    {
                        continue;
                    }
                    next
                } else {
                    front
                };
                let miss = db::get(&self.db, &format!("miss:{id}:{sn}:{ep}"))?
                    .and_then(|s| s.parse::<i64>().ok())
                    .is_some_and(|until| until > now);
                if index == 0 && !automatic && !miss {
                    let next = ep
                        .checked_add(1)
                        .filter(|n| !lookahead && missing.contains(n));
                    push(Wanted::Episode((sn, ep)), true, next);
                } else if !paused && !lookahead {
                    push(
                        Wanted::Season {
                            season: sn,
                            episodes: missing.clone(),
                        },
                        false,
                        None,
                    )
                }
            }
            self.schedule_tv(id)?;
        }
        searches.sort_by_key(|s| (s.automatic, !s.lead, s.sn));
        // One bulk slot, with a second reserved for fast starts.
        searches.retain(|s| s.lead || !std::mem::replace(&mut bulk, true));
        searches.truncate(2);
        Ok(searches)
    }
    fn schedule_tv(&self, id: i64) -> Result<()> {
        self.db.execute("UPDATE acquire_titles SET next_check_at=coalesce((SELECT min(max(next_search,next_check_at)) FROM acquire_seasons WHERE tmdb_id=?1 AND status IN ('pending','ready','active','scheduled')),9223372036854775807),
            status=CASE WHEN EXISTS(SELECT 1 FROM acquire_seasons WHERE tmdb_id=?1 AND ready_episodes>0) THEN 'ready'
            WHEN EXISTS(SELECT 1 FROM acquire_seasons WHERE tmdb_id=?1 AND status IN ('pending','active')) THEN 'pending'
            ELSE 'scheduled' END WHERE media_type='tv' AND tmdb_id=?1 AND status IN ('pending','ready','scheduled')",[id])?;
        Ok(())
    }
    fn dispatch_policy(&self, s: &Search, paused: bool) -> Result<Dispatch> {
        let mut blocked = self
            .db
            .prepare(
                "SELECT release_guid FROM acquire_blocklist WHERE media_type=?1 AND tmdb_id=?2",
            )?
            .query_map(params![s.kind.as_str(), s.id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<BTreeSet<_>>>()?;
        let mut missing = s.missing.clone();
        for job in self.jobs()?.into_iter().filter(|job| !job.cleanup) {
            blocked.insert(job.guid);
            if job.kind == s.kind && job.tmdb == s.id && job.sn == s.sn {
                for ep in job.episodes {
                    missing.remove(&ep);
                }
            }
        }
        let capacity = |protocol, single| {
            storage::capacity(
                &self.db,
                &self.cfg,
                &self.library,
                s.kind,
                protocol,
                single,
                s.upgrade,
            )
        };
        let sab = self
            .sab
            .as_ref()
            .map(|_| capacity(FeedProtocol::Newznab, false))
            .transpose()?;
        let cloud = if self.cloud.is_some() {
            let other = capacity(FeedProtocol::Torznab, false)?;
            let single = if s.kind == MediaType::Tv {
                capacity(FeedProtocol::Torznab, true)?
            } else {
                other
            };
            Some((single, other))
        } else {
            None
        };
        Ok(Dispatch {
            upgrade: s.upgrade,
            blocked,
            missing,
            season: s.sn,
            paused,
            sab,
            cloud,
        })
    }

    async fn find(&self, s: &Search, now: i64, paused: bool) -> Result<Found> {
        let mut cache_error = None;
        let t = &s.target;
        let policy = std::sync::Arc::new(self.dispatch_policy(s, paused)?);
        let predicate = |target: &Target| -> crate::feeds::CanDispatch {
            let (target, policy) = (target.clone(), policy.clone());
            std::sync::Arc::new(move |r| policy.can_dispatch(r, &target).is_some())
        };
        let mut outcome = if s.kind == MediaType::Movie {
            self.feeds
                .search_movie_for(
                    &MovieQuery {
                        ids: t.ids.clone(),
                        title: t.title.clone(),
                        year: t.year,
                    },
                    predicate(t),
                )
                .await
        } else {
            self.feeds
                .search_tv_for(
                    &TvQuery {
                        ids: t.ids.clone(),
                        title: t.title.clone(),
                        season: Some(s.sn),
                        episode: s.ep(),
                    },
                    predicate(t),
                )
                .await
        };
        let candidates = |outcome: &SearchOutcome, target: &Target| {
            outcome
                .releases
                .iter()
                .filter_map(|r| policy.can_dispatch(r, target))
                .collect::<Vec<_>>()
        };
        let mut ranked = candidates(&outcome, t);
        if ranked.is_empty()
            && let Wanted::Season { episodes, .. } = &t.wanted
        {
            let mut single = t.clone();
            if let Some(&ep) = episodes.first() {
                single.wanted = Wanted::Episode((s.sn, ep));
                let answer = self
                    .feeds
                    .search_tv_for(
                        &TvQuery {
                            ids: t.ids.clone(),
                            title: t.title.clone(),
                            season: Some(s.sn),
                            episode: Some(ep),
                        },
                        predicate(&single),
                    )
                    .await;
                outcome.merge(answer);
                ranked = candidates(&outcome, &single);
            }
        }
        let ep = match &t.wanted {
            Wanted::Season { episodes, .. } => episodes.first().copied(),
            _ => s.ep(),
        }
        .unwrap_or_default();
        let usenet_failed = db::get(&self.db, &format!("usenet_failed:{}:{}:{ep}", s.id, s.sn))?
            .and_then(|v| v.parse::<i64>().ok())
            .is_some_and(|at| (0..6 * 3600).contains(&now.saturating_sub(at)));
        let hashes: Vec<_> = ranked
            .iter()
            .filter(|c| c.release.protocol == FeedProtocol::Torznab)
            .filter_map(|c| c.release.infohash.clone())
            .collect();
        let cached = match &self.cloud {
            Some(cloud) if !hashes.is_empty() => {
                cloud.check_cached(&hashes).await.unwrap_or_else(|error| {
                    cache_error = Some(error);
                    BTreeSet::new()
                })
            }
            _ => BTreeSet::new(),
        };
        crate::scoring::prefer_alternatives(
            &mut ranked,
            &cached,
            usenet_failed,
            s.kind == MediaType::Movie,
        );
        let exhausted = s.upgrade
            && ranked.is_empty()
            && !outcome.degraded()
            && outcome.budget_exhausted == 0
            && !outcome
                .releases
                .iter()
                .any(|r| policy.eligible(r, t).is_some());
        Ok(Found {
            ranked,
            outcome,
            cache_error,
            exhausted,
        })
    }
    fn upgrade_expired(&self, id: i64, now: i64) -> Result<bool> {
        Ok(db::get(&self.db, &format!("upgrade_until:{id}"))?
            .and_then(|v| v.parse::<i64>().ok())
            .is_none_or(|until| now >= until))
    }

    fn end_upgrade(db: &Connection, id: i64) -> Result<()> {
        db.execute("UPDATE acquire_titles SET upgrade_pending=0,next_search=0 WHERE media_type='movie' AND tmdb_id=?", [id])?;
        Ok(())
    }

    async fn dispatch(
        &mut self,
        now: i64,
        paused: bool,
        usage: DiskUsage,
        report: &mut TickReport,
    ) -> Result<()> {
        let searches = self.searches(now, paused, usage, report).await?;
        // Search feeds concurrently within one request. Start the next
        // request only after reserving this one's space, guid and episodes.
        let mut pending = std::collections::VecDeque::from(searches);
        let mut spare = pending.len() == 1;
        while let Some(s) = pending.pop_front() {
            let Found {
                mut ranked,
                outcome,
                cache_error,
                exhausted,
            } = self.find(&s, now, paused).await?;
            report.errors.extend(cache_error);
            let degraded = outcome.degraded();
            let mut retry_at = if degraded {
                outcome.retry_at.unwrap_or(now + 60)
            } else if matches!(s.target.wanted, Wanted::Season { .. }) {
                now + 600
            } else {
                now + 300
            };
            report.feeds.answered += outcome.answered;
            report.feeds.failed += outcome.failures.len();
            report.feeds.malformed += outcome.malformed;
            report.feeds.cooling_down += outcome.cooling_down;
            report.feeds.truncated += outcome.truncated;
            report.feeds.budget_exhausted += outcome.budget_exhausted;
            if degraded && outcome.failures.is_empty() {
                report
                    .errors
                    .push(Error::unexpected("feeds", "incomplete search"))
            }
            report
                .errors
                .extend(outcome.failures.into_iter().map(|f| f.error));
            let fast_start = !s.upgrade
                && s.kind == MediaType::Movie
                && s.target.profile == QualityProfile::Uhd4kOr1080p
                && ranked
                    .first()
                    .is_some_and(|c| c.resolution == Resolution::Uhd2160 && !c.cached)
                && prioritize_fast_start(&mut ranked);
            let mut sent = false;
            let mut attempted = BTreeSet::new();
            for (index, c) in ranked.into_iter().enumerate() {
                if !attempted.insert(c.release.key()) {
                    continue;
                }
                let size = budget(&c, &s.target);
                match self
                    .submit(&s, &c, size, now, fast_start && index == 0)
                    .await
                {
                    Ok(()) => {
                        sent = true;
                        report.submitted += 1;
                        break;
                    }
                    Err(e) => {
                        let rejected = definite_rejection(&e);
                        let fallback = c.release.protocol == FeedProtocol::Torznab && declined(&e);
                        if !rejected {
                            retry_at = now + 60;
                        }
                        report.errors.push(e);
                        if rejected {
                            report.failed += 1;
                        }
                        if rejected || fallback {
                            continue;
                        }
                        break;
                    }
                }
            }
            if !sent {
                if let Some(ep) = s.ep() {
                    db::put(
                        &self.db,
                        &format!("miss:{}:{}:{ep}", s.id, s.sn),
                        &retry_at.to_string(),
                        now,
                    )?;
                } else if s.kind == MediaType::Movie {
                    // Require two complete empty searches. Outages and temporary
                    // submission refusals can retry until the original deadline.
                    if exhausted {
                        let key = format!("upgrade_miss:{}", s.id);
                        if db::get(&self.db, &key)?.is_some() {
                            Self::end_upgrade(&self.db, s.id)?;
                            continue;
                        }
                        db::put(&self.db, &key, "1", now)?;
                    }
                    self.db.execute("UPDATE acquire_titles SET next_check_at=?1,next_search=?1 WHERE media_type='movie' AND tmdb_id=?2",params![retry_at,s.id])?;
                } else {
                    self.db.execute("UPDATE acquire_seasons SET next_search=?1,next_check_at=?1 WHERE tmdb_id=?2 AND season_number=?3",params![retry_at,s.id,s.sn])?;
                }
            }
            if s.kind == MediaType::Tv {
                if sent || s.lead {
                    let due = if !sent && degraded { retry_at } else { 0 };
                    self.db.execute("UPDATE acquire_seasons SET next_check_at=? WHERE tmdb_id=? AND season_number=?",params![due,s.id,s.sn])?;
                }
                self.schedule_tv(s.id)?;
                if sent
                    && spare
                    && let Some(ep) = s.lookahead
                    && self.jobs()?.iter().any(|job| {
                        job.kind == s.kind
                            && job.tmdb == s.id
                            && job.sn == s.sn
                            && job.in_flight()
                            && job.episodes.contains(&(ep - 1))
                            && !job.episodes.contains(&ep)
                    })
                    && db::get(&self.db, &format!("miss:{}:{}:{ep}", s.id, s.sn))?
                        .and_then(|v| v.parse::<i64>().ok())
                        .is_none_or(|until| until <= now)
                {
                    spare = false;
                    let mut next = s;
                    next.lookahead = None;
                    next.target.wanted = Wanted::Episode((next.sn, ep));
                    pending.push_back(next);
                }
            }
        }
        Ok(())
    }
    async fn submit(
        &mut self,
        s: &Search,
        c: &Candidate,
        size: u64,
        now: i64,
        fast_start: bool,
    ) -> Result<()> {
        let r = &c.release;
        let backend = match r.protocol {
            FeedProtocol::Newznab => "sabnzbd",
            FeedProtocol::Torznab => "torbox",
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
        let (id,key):(i64,String)=tx.query_row("INSERT INTO acquire_transfers(media_type,tmdb_id,season_number,episode_number,release_guid,release_title,feed_id,backend,remote_id,size_bytes,status,created_at,updated_at,episodes,correlation,bulk,budget,last_progress_at,upgrade)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'',?9,'submitting',?10,?10,?11,'strimi-'||lower(hex(randomblob(16))),?12,?13,?10,?14) RETURNING id,correlation",
            params![s.kind.as_str(),s.id,s.sn,s.ep().or_else(||if episodes.len()==1{episodes.first().copied()}else{None}),r.key(),r.title,r.feed_id,backend,r.size_bytes.map(bytes_sql).transpose()?,now,serde_json::json!(episodes).to_string(),!s.lead,bytes_sql(size)?,s.upgrade],|r|Ok((r.get(0)?,r.get(1)?)))?;
        let j = Job {
            upgrade: s.upgrade,
            id,
            correlation: key,
            kind: s.kind,
            tmdb: s.id,
            sn: s.sn,
            guid: r.key(),
            release: r.title.clone(),
            backend: backend.into(),
            remote: String::new(),
            episodes,
            status: "submitting".into(),
            absences: 0,
            bulk: !s.lead,
            cleanup: false,
            budget: size,
            retry_at: 0,
        };
        if !storage::reserve(&tx, &self.cfg, &self.library, &j, true)? {
            return Err(Error::refused("disk", "insufficient unreserved space"));
        }
        if s.kind == MediaType::Tv {
            tx.execute("UPDATE acquire_seasons SET active_job_id=?,status='active',updated_at=? WHERE tmdb_id=? AND season_number=?",params![id,now,s.id,s.sn])?;
        }
        if s.upgrade {
            tx.execute(
                "DELETE FROM acquire_meta WHERE key=?",
                [format!("upgrade_miss:{}", s.id)],
            )?;
        } else if s.kind == MediaType::Movie {
            // Commit the intent before the remote call so an interrupted
            // acknowledgement can still recover the correct next step.
            tx.execute("UPDATE acquire_titles SET upgrade_pending=? WHERE media_type='movie' AND tmdb_id=?",params![fast_start,s.id])?;
            if fast_start {
                db::put(
                    &tx,
                    &format!("upgrade_until:{}", s.id),
                    &(now + DAY).to_string(),
                    now,
                )?;
            }
        }
        tx.commit()?;
        let name = format!("{} {}", j.correlation, r.title);
        match self.send(s, c, size, &name).await {
            Ok(remote) => {
                // A backend may deduplicate two magnets to an existing job.
                // Only its original owner can import or delete that job.
                if self.jobs()?.iter().any(|other| {
                    other.id != id && other.backend == backend && other.remote == remote
                }) {
                    self.finish(&j, "deferred", None, now)?;
                    self.cleaned(&j)?;
                    return Err(Error::refused("transfer", "already in progress"));
                }
                self.db.execute(
                    "UPDATE acquire_transfers SET remote_id=?,status='queued' WHERE id=?",
                    params![remote, id],
                )?;
                Ok(())
            }
            Err(e) => {
                if definite_rejection(&e) {
                    self.finish(&j, "failed", Some("release refused"), now)?;
                    self.cleaned(&j)?;
                } else if declined(&e) {
                    self.finish(&j, "deferred", None, now)?;
                    self.cleaned(&j)?;
                }
                // A timeout or malformed acknowledgement may follow acceptance.
                // Leave the intent durable for reconciliation by name.
                Err(e)
            }
        }
    }
    async fn send(&self, s: &Search, c: &Candidate, size: u64, name: &str) -> Result<String> {
        let r = &c.release;
        let remote = match r.protocol {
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
                    choose_priority(s.lead, size)
                };
                sab.add_url(
                    r.link.as_ref().expect("eligible").expose(),
                    name,
                    category,
                    priority,
                )
                .await?
            }
            FeedProtocol::Torznab => {
                let cloud = self.cloud.as_ref().expect("eligible");
                let id = if let Some(m) = &r.magnet {
                    cloud
                        .submit(Torrent::Magnet(m.expose()), name, c.cached)
                        .await?
                } else if let Some(hash) = &r.infohash {
                    cloud
                        .submit(
                            Torrent::Magnet(&format!("magnet:?xt=urn:btih:{hash}")),
                            name,
                            c.cached,
                        )
                        .await?
                } else {
                    let url = r.link.as_ref().expect("eligible").expose();
                    let response = http::send("torrent file", http::client()?.get(url)).await?;
                    let data = http::bytes("torrent file", response).await?;
                    cloud
                        .add_magnet_or_torrent(Torrent::Bytes(&data), name)
                        .await?
                };
                id.to_string()
            }
        };
        Ok(remote)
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
        item.active_intent|=self.db.query_row("SELECT
            (?1='movie' AND EXISTS(SELECT 1 FROM acquire_titles WHERE media_type=?1 AND tmdb_id=?2 AND (status='pending' OR updated_at>=?3)))
            OR EXISTS(SELECT 1 FROM acquire_transfers WHERE media_type=?1 AND tmdb_id=?2 AND season_number=?4 AND status IN ('queued','downloading','extracting','submitting','reconciling','verifying','holding','stalled','mismatch'))
            OR (?1='tv' AND EXISTS(SELECT 1 FROM acquire_seasons WHERE tmdb_id=?2 AND season_number=?4 AND status IN ('pending','active')))",
            params![kind,id,now-10*DAY,item.season_number],|r|r.get::<_,bool>(0))?;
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
        tx.execute(
            "DELETE FROM acquire_subtitles WHERE path=?",
            [path.to_string_lossy()],
        )?;
        let recorded=tx.execute("UPDATE acquire_evictions SET removed=1 WHERE kind=? AND title=? AND season=? AND path=?",params![kind,id,sn,path.to_string_lossy()])?;
        // A legacy one-path journal cannot prove a whole season was retired.
        let complete=recorded==1 && tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM acquire_evictions WHERE kind=?1 AND title=?2 AND season=?3 AND removed=0)
            AND NOT EXISTS(SELECT 1 FROM acquire_files WHERE media_type=?1 AND tmdb_id=?2 AND season_number=?3)",params![kind,id,sn],|r|r.get::<_,bool>(0))?;
        if kind == "tv" {
            if complete {
                db::put(&tx, &format!("evicted:{id}:{sn}"), "1", now)?;
            }
            tx.execute("UPDATE acquire_seasons SET status=?4,
                ready_episodes=(SELECT count(*) FROM acquire_files WHERE media_type='tv' AND tmdb_id=?2 AND season_number=?3),
                updated_at=?1 WHERE tmdb_id=?2 AND season_number=?3",params![now,id,sn,if complete{"evicted"}else{"partial"}])?;
            tx.execute(
                "UPDATE acquire_titles SET status='evicted',updated_at=?1
                WHERE media_type='tv' AND tmdb_id=?2 AND NOT EXISTS(
                    SELECT 1 FROM acquire_seasons WHERE tmdb_id=?2 AND status!='evicted')",
                params![now, id],
            )?;
        } else if complete {
            tx.execute("UPDATE acquire_titles SET status='evicted',updated_at=? WHERE media_type='movie' AND tmdb_id=?",params![now,id])?;
        }
        if complete {
            tx.execute(
                "DELETE FROM acquire_evictions WHERE kind=? AND title=? AND season=?",
                params![kind, id, sn],
            )?;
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
                match self.library.viewer_removed(missing).await {
                    Ok(true) => {}
                    Ok(false) => return Ok(()),
                    Err(error) => {
                        // Keep an incomplete plan and the prior roster. Only a
                        // confirmed removal permits an eviction on this pass.
                        report.errors.push(error);
                        return Ok(());
                    }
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
            let mut stmt=self.db.prepare("SELECT t.tmdb_id,t.status,s.season_number FROM acquire_titles t
                LEFT JOIN acquire_seasons s ON t.tmdb_id=s.tmdb_id AND s.status IN ('pending','active','ready','scheduled','partial')
                WHERE t.media_type='tv'")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let id = r.get(0)?;
                if matches!(r.get::<_, String>(1)?.as_str(), "cancelled" | "removed") {
                    inv.intents.insert(id, Intent::Stopped);
                } else if let Some(sn) = r.get::<_, Option<u32>>(2)?
                    && let Intent::Active(set) = inv
                        .intents
                        .entry(id)
                        .or_insert_with(|| Intent::Active([sn].into()))
                    && !set.is_empty()
                {
                    set.insert(sn);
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
        // Preserve logical file sizes for the host CLI. Decisions and the
        // journal use allocated blocks, also exposed separately in the plan.
        let logical_planned = plan
            .evictions()
            .iter()
            .flat_map(|(_, i)| &i.files)
            .filter(|f| f.reclaimable() > 0)
            .map(|f| f.size)
            .fold(0u64, u64::saturating_add);
        let mut logical_freed = 0u64;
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
                if file.reclaimable() == 0 {
                    continue;
                }
                let Some(_lease) = self.library.reserve_eviction(&file.path).await? else {
                    break;
                };
                let Some(fresh) = self.library.inventory().await? else {
                    break;
                };
                if fresh.viewers != inv.viewers {
                    break;
                }
                // A veto or a partial removal of a later season invalidates
                // approval to remove the beginning of the show.
                if item.media_type == MediaType::Tv
                    && fresh.items.iter().any(|other| {
                        other.media_type == MediaType::Tv
                            && other.tmdb_id == id
                            && other.season_number > sn
                            && !other.files.is_empty()
                    })
                {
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
                if retention::disk_usage(&item.media_root)?.used_pct() <= cfg.low_pct {
                    break;
                }
                if !removed {
                    let tx = self.db.transaction()?;
                    for f in &item.files {
                        tx.execute("INSERT OR REPLACE INTO acquire_evictions(kind,title,season,path) VALUES(?,?,?,?)",params![kind,id,sn,f.path.to_str().ok_or_else(||Error::UnsafePath("invalid path".into()))?])?;
                    }
                    tx.commit()?;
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
                logical_freed = logical_freed.saturating_add(file.size);
                if retention::disk_usage(&item.media_root)?.used_pct() <= cfg.low_pct {
                    break;
                }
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
            "plannedBytes":logical_planned,"freedBytes":logical_freed,
            "plannedAllocatedBytes":plan.planned_bytes,"freedAllocatedBytes":report.freed_bytes,
            "evictions":plan.evictions().iter().map(|(rank,item)|serde_json::json!({
                "mediaType":item.media_type.as_str(),"tmdbId":item.tmdb_id,"seasonNumber":item.season_number,
                "tier":rank.tier,"sizeBytes":item.size_bytes
            })).collect::<Vec<_>>(),"prefetch":candidates
        }));
        let tx = self.db.transaction()?;
        if !cfg.execute {
            tx.execute("DELETE FROM acquire_retention_log WHERE dry_run=1", [])?;
        }
        tx.execute("INSERT INTO acquire_retention_log(ran_at,dry_run,used_pct,planned_bytes,freed_bytes,summary_json) VALUES(?,?,?,?,?,?)",params![now,!cfg.execute,usage.used_pct(),bytes_sql(plan.planned_bytes)?,bytes_sql(report.freed_bytes)?,serde_json::json!(summary).to_string()])?;
        tx.execute("DELETE FROM acquire_retention_log WHERE id IN (SELECT id FROM acquire_retention_log ORDER BY id DESC LIMIT -1 OFFSET 128)",[])?;
        tx.commit()?;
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

fn definite_rejection(e: &Error) -> bool {
    matches!(
        e,
        Error::Status {
            status: 404 | 410 | 422,
            ..
        } | Error::NotImportable(_)
    )
}

fn declined(e: &Error) -> bool {
    matches!(
        e,
        Error::Refused { .. }
            | Error::Status {
                status: 400..=499,
                ..
            }
            | Error::Unreachable {
                service: "torrent file",
                ..
            }
    )
}
