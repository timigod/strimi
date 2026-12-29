//! Waterlines, watch progress and deletion. All times are Unix seconds.
//! The library supplies a complete, verified inventory for all viewers. Missing
//! evidence must be omitted, never represented as a viewer who has not watched.
use crate::{
    Error, Result,
    config::RetentionConfig,
    types::{DAY, MediaType},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy)]
pub struct DiskUsage {
    pub total_bytes: u64,
    pub avail_bytes: u64,
    pub used_bytes: u64,
}
impl DiskUsage {
    pub fn new(total: u64, available: u64) -> Result<Self> {
        if total == 0 || available > total {
            return Err(Error::Config("invalid disk usage".into()));
        }
        Ok(Self {
            total_bytes: total,
            avail_bytes: available,
            used_bytes: total - available,
        })
    }
    pub fn used_pct(self) -> f64 {
        self.used_bytes as f64 / self.total_bytes as f64
    }
}
/// Report the same space as df. Reserved space is neither used nor available.
pub fn filesystem_usage(path: &Path) -> Result<DiskUsage> {
    let v = rustix::fs::statvfs(path).map_err(std::io::Error::from)?;
    let bytes = |n: u64| {
        n.checked_mul(v.f_frsize)
            .ok_or_else(|| Error::Internal("invalid block count".into()))
    };
    let mut usage = DiskUsage::new(bytes(v.f_blocks)?, bytes(v.f_bavail)?)?;
    usage.used_bytes = usage
        .total_bytes
        .checked_sub(bytes(v.f_bfree)?)
        .ok_or_else(|| Error::Internal("invalid free space".into()))?;
    Ok(usage)
}
/// Retention budgets include reserved blocks as unavailable to this process.
pub fn disk_usage(path: &Path) -> Result<DiskUsage> {
    let usage = filesystem_usage(path)?;
    DiskUsage::new(usage.total_bytes, usage.avail_bytes)
}

/// Bind approval to the observed file, even if the same name is later reused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFile {
    pub path: PathBuf,
    device: u64,
    inode: u64,
    pub(crate) size: u64,
    allocated: u64,
    links: u64,
    changed: (i64, i64),
}
impl MediaFile {
    // The unit of cancellation is one path. A shared inode cannot be
    // credited on the assumption that a later unlink will be allowed.
    pub(crate) fn reclaimable(&self) -> u64 {
        if self.links == 1 { self.allocated } else { 0 }
    }
    pub fn inspect(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let m = fs::symlink_metadata(&path)?;
        if !m.is_file() {
            return Err(Error::UnsafePath(path.display().to_string()));
        }
        Ok(Self {
            path,
            device: m.dev(),
            inode: m.ino(),
            size: m.len(),
            allocated: m.blocks().saturating_mul(512),
            links: m.nlink(),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionItem {
    pub media_type: MediaType,
    pub tmdb_id: i64,
    pub season_number: u32,
    pub media_root: PathBuf,
    pub files: Vec<MediaFile>,
    pub size_bytes: u64,
    pub added_at: i64,
    pub last_played_at: i64,
    pub started: bool,
    pub finished: bool,
    pub first_season: Option<bool>,
    pub series_started: bool,
    pub active_seasons: Vec<u32>,
    pub favorite: bool,
    pub keep_pinned: bool,
    pub playing: bool,
    pub active_intent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct EvictionRank {
    pub tier: u8,
    order: i128,
    size: i128,
}

pub fn rank(item: &RetentionItem, now: i64, cfg: &RetentionConfig) -> Option<EvictionRank> {
    let age = now.saturating_sub(item.added_at);
    if item.size_bytes == 0
        || item.added_at <= 0
        || age < 2 * DAY
        || item.favorite
        || item.keep_pinned
        || item.playing
        || item.active_intent
    {
        return None;
    }
    let size = -i128::from(item.size_bytes);
    let last = item.last_played_at;
    let finished =
        |grace| age >= 7 * DAY && item.finished && last > 0 && now.saturating_sub(last) > grace;
    let order = |tier, order| Some(EvictionRank { tier, order, size });
    if item.media_type == MediaType::Tv {
        let sn = item.season_number;
        if sn == 0 || item.active_seasons.iter().any(|s| *s <= sn) {
            return None;
        }
        if finished(cfg.finished_tv_grace()) {
            return order(1, last.into());
        }
        if item.series_started || item.started || item.finished {
            return None;
        }
        if !item.first_season.unwrap_or(sn == 1) {
            return if age > cfg.later_season_grace() {
                order(2, -i128::from(sn))
            } else {
                None
            };
        }
    } else if finished(cfg.finished_movie_grace()) {
        return order(4, last.into());
    }
    if !item.started && !item.finished && age > cfg.unstarted_grace() {
        return Some(EvictionRank {
            tier: 3,
            order: size * i128::from(age),
            size: 0,
        });
    }
    None
}

#[derive(Debug, Clone)]
pub struct RetentionPlan {
    pub bytes_to_free: u64,
    pub planned_bytes: u64,
    evictions: Vec<(EvictionRank, RetentionItem)>,
}
impl RetentionPlan {
    pub fn evictions(&self) -> &[(EvictionRank, RetentionItem)] {
        &self.evictions
    }
}
pub fn plan_retention(
    items: &[RetentionItem],
    usage: DiskUsage,
    now: i64,
    cfg: &RetentionConfig,
) -> Result<RetentionPlan> {
    cfg.validate()?;
    if DiskUsage::new(usage.total_bytes, usage.avail_bytes)?.used_bytes != usage.used_bytes {
        return Err(Error::Config("inconsistent disk usage".into()));
    }
    let mut plan = RetentionPlan {
        bytes_to_free: 0,
        planned_bytes: 0,
        evictions: vec![],
    };
    if usage.used_pct() <= cfg.high_pct {
        return Ok(plan);
    }
    plan.bytes_to_free = usage
        .used_bytes
        .saturating_sub((usage.total_bytes as f64 * cfg.low_pct) as u64);
    // A finished early season is an entry point for the next viewer.
    // Preserve it if a later season must stay. Otherwise retire finished
    // seasons from the end, even if the first one was watched years ago.
    let mut protected = BTreeMap::<i64, u32>::new();
    for i in items.iter().filter(|i| i.media_type == MediaType::Tv) {
        if rank(i, now, cfg).is_none()
            || (!i.files.is_empty() && i.files.iter().any(|f| f.reclaimable() == 0))
        {
            let highest = protected.entry(i.tmdb_id).or_default();
            *highest = (*highest).max(i.season_number);
        }
    }
    let mut ranked: Vec<_> = items
        .iter()
        .filter(|i| {
            i.media_type != MediaType::Tv
                || protected
                    .get(&i.tmdb_id)
                    .is_none_or(|sn| *sn <= i.season_number)
        })
        .filter_map(|i| Some((rank(i, now, cfg)?, i)))
        .collect();
    ranked.sort_by_key(|(r, i)| {
        let later_first = if r.tier == 1 { i.season_number } else { 0 };
        (
            r.tier,
            std::cmp::Reverse(later_first),
            *r,
            i.media_type,
            i.tmdb_id,
            i.season_number,
        )
    });
    let mut inodes = BTreeSet::new();
    for (r, i) in ranked {
        // Abstract estimates (no paths) are not executable, see preflight.
        let bytes = if i.files.is_empty() {
            i.size_bytes
        } else {
            i.files
                .iter()
                .filter(|f| inodes.insert((f.device, f.inode)))
                .map(MediaFile::reclaimable)
                .fold(0u64, u64::saturating_add)
        };
        if bytes == 0 {
            continue;
        }
        plan.planned_bytes = plan.planned_bytes.saturating_add(bytes);
        plan.evictions.push((r, i.clone()));
        if plan.planned_bytes >= plan.bytes_to_free {
            break;
        }
    }
    Ok(plan)
}

#[derive(Debug, Clone, Default)]
pub struct Season {
    pub total: u32,
    pub occupied: bool,
    /// Each known episode, its air time and whether it has a file.
    pub episodes: BTreeMap<u32, (i64, bool)>,
}
#[derive(Debug, Clone)]
pub struct Show {
    pub tmdb_id: i64,
    pub seasons: BTreeMap<u32, Season>,
}
pub type WatchProgress = BTreeMap<(i64, u32), Vec<BTreeSet<u32>>>;
#[derive(Debug, Clone)]
pub enum Intent {
    Stopped,
    Active(BTreeSet<u32>),
}
pub type Intents = BTreeMap<i64, Intent>;

/// An empty set of requested seasons means all seasons.
#[allow(clippy::too_many_arguments)]
pub fn prefetch_candidates(
    shows: &[Show],
    watch_progress: &WatchProgress,
    disk_paused: bool,
    used_pct: f64,
    existing_intents: &Intents,
    meta: &BTreeSet<String>,
    now: i64,
    cfg: &RetentionConfig,
) -> Vec<(i64, u32)> {
    if disk_paused || !(0.0..=cfg.prefetch_max_used_pct).contains(&used_pct) {
        return vec![];
    }
    let mut result = BTreeSet::new();
    for show in shows {
        let id = show.tmdb_id;
        for (&sn, current) in &show.seasons {
            let Some(next) = sn.checked_add(1) else {
                continue;
            };
            let Some(following) = show.seasons.get(&next) else {
                continue;
            };
            if sn == 0
                || current.episodes.contains_key(&0)
                || current.episodes.len() < current.total as usize
                || !current.episodes.values().any(|v| v.1)
                || following.occupied
                || following.episodes.values().any(|v| v.1)
                || !following.episodes.values().any(|v| v.0 > 0 && v.0 <= now)
                || ["prefetch", "evicted"]
                    .iter()
                    .any(|prefix| meta.contains(&format!("{prefix}:{id}:{next}")))
            {
                continue;
            }
            match existing_intents.get(&id) {
                Some(Intent::Stopped) => continue,
                Some(Intent::Active(seasons)) if seasons.is_empty() || seasons.contains(&next) => {
                    continue;
                }
                _ => {}
            }
            if watch_progress.get(&(id, sn)).is_some_and(|viewers| {
                viewers.iter().any(|seen| {
                    let n = current
                        .episodes
                        .keys()
                        .filter(|ep| seen.contains(ep))
                        .count();
                    n as f64 / current.episodes.len() as f64 >= cfg.prefetch_progress_pct
                })
            }) {
                result.insert((id, next));
            }
        }
    }
    result.into_iter().collect()
}

#[derive(Default, Debug)]
pub struct Deletion {
    pub freed_bytes: u64,
    pub deleted: Vec<PathBuf>,
}

fn verify(file: &MediaFile, root: &Path) -> Result<()> {
    let path = &file.path;
    if root.parent().is_none()
        || root.canonicalize()? != root
        || !path.starts_with(root)
        || path.canonicalize()? != *path
        || path == root
        || MediaFile::inspect(path)? != *file
        || fs::metadata(root)?.dev() != file.device
    {
        return Err(Error::UnsafePath(path.display().to_string()));
    }
    Ok(())
}

pub(crate) fn preflight(plan: &RetentionPlan) -> Result<()> {
    let mut paths = BTreeSet::new();
    for (_, item) in &plan.evictions {
        if item.files.is_empty() {
            return Err(Error::UnsafePath("empty inventory".into()));
        }
        for file in &item.files {
            verify(file, &item.media_root)?;
            if !paths.insert(&file.path) {
                return Err(Error::UnsafePath("duplicate file".into()));
            }
        }
    }
    Ok(())
}

/// Preflight the entire batch before touching anything. Refuse symlink aliases,
/// replaced files and duplicate approvals. Never recurse through a directory.
pub fn execute_retention_plan(plan: &RetentionPlan, dry_run: bool) -> Result<Deletion> {
    let mut result = Deletion::default();
    if dry_run {
        return Ok(result);
    }
    preflight(plan)?;
    for (_, item) in &plan.evictions {
        for file in &item.files {
            verify(file, &item.media_root)?;
            let path = &file.path;
            if file.reclaimable() == 0 {
                continue;
            }
            fs::remove_file(path)?;
            result.freed_bytes = result.freed_bytes.saturating_add(file.reclaimable());
            result.deleted.push(path.clone());
            for dir in path
                .ancestors()
                .skip(1)
                .take(if item.media_type == MediaType::Tv {
                    2
                } else {
                    1
                })
            {
                if dir == item.media_root || fs::remove_dir(dir).is_err() {
                    break;
                }
            }
        }
    }
    Ok(result)
}
