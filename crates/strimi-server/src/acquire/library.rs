//! Match disk files to every viewer. Pin unindexed files individually and
//! refuse the pass when a viewer or page cannot be verified.
use super::metadata::ServerMetadata;
use crate::{
    db::Db,
    upstream::{Upstream, Viewer},
    util::{now, upstream_id},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use strimi_acquire::{
    Error, Result,
    config::MediaRoots,
    engine::{Inventory, Library, Metadata},
    importer::is_video,
    parser::{self, EpisodeSpec, VIDEO_EXTENSIONS},
    retention::{MediaFile, RetentionItem, Show},
    types::{BoxFuture, EpisodeKey, MediaType},
};

#[derive(Clone)]
pub(super) struct ServerLibrary {
    pub upstream: Option<Arc<Upstream>>,
    pub db: Db,
    pub playback: Arc<tokio::sync::RwLock<()>>,
    pub roots: MediaRoots,
    pub metadata: ServerMetadata,
    pub refresh_pending: Arc<AtomicBool>,
    pub unmatched_count: Arc<AtomicUsize>,
}
fn missing() -> Error {
    Error::Internal("incomplete Jellyfin library information".into())
}

async fn page(up: &Upstream, path: &str, query: &[(&str, &str)]) -> Option<Value> {
    up.inventory_page(path, query).await.ok()
}
async fn pages(up: &Upstream, path: &str, users: bool) -> crate::error::Result<Vec<Value>> {
    let incomplete = || crate::error::Error::Upstream("incomplete listing".into());
    let mut rows = vec![];
    let mut total = None;
    let mut seen = BTreeSet::new();
    loop {
        let offset = rows.len().to_string();
        // Ask for the whole user array. Only send a limit once the server
        // has confirmed it returns a page with a total.
        let mut query = vec![];
        if !users || !rows.is_empty() {
            query.extend([("startIndex", offset.as_str()), ("limit", "200")]);
        }
        if !users {
            query.extend([
                ("recursive", "true"),
                ("includeItemTypes", "Movie,Series,Season,Episode"),
                ("fields", "Path,ProviderIds,DateCreated"),
                ("enableUserData", "true"),
                ("enableTotalRecordCount", "true"),
                ("sortBy", "SortName"),
            ]);
        }
        let data = up.inventory_page(path, &query).await?;
        // /Users normally returns one complete array. A paged response
        // must prove its total and keep it stable across all pages.
        let items = if users && data.is_array() && rows.is_empty() {
            let list = data.as_array().ok_or_else(incomplete)?;
            total = Some(list.len());
            list
        } else {
            let n = usize::try_from(data["TotalRecordCount"].as_u64().ok_or_else(incomplete)?)
                .map_err(|_| incomplete())?;
            if total.is_some_and(|v| v != n)
                || data
                    .get("StartIndex")
                    .is_some_and(|v| v.as_u64() != Some(rows.len() as u64))
            {
                return Err(incomplete());
            }
            total = Some(n);
            data["Items"].as_array().ok_or_else(incomplete)?
        };
        for item in items {
            if !seen.insert(
                item["Id"]
                    .as_str()
                    .and_then(upstream_id)
                    .ok_or_else(incomplete)?,
            ) {
                return Err(incomplete());
            }
            rows.push(item.clone());
        }
        if rows.len() == total.ok_or_else(incomplete)? {
            return Ok(rows);
        }
        if items.is_empty() || rows.len() > total.ok_or_else(incomplete)? {
            return Err(incomplete());
        }
    }
}
pub(super) async fn viewers(up: &Upstream) -> crate::error::Result<BTreeSet<String>> {
    let ids: BTreeSet<_> = pages(up, "Users", true)
        .await?
        .iter()
        .map(|r| upstream_id(r["Id"].as_str()?))
        .collect::<Option<_>>()
        .ok_or_else(|| crate::error::Error::Upstream("invalid viewer".into()))?;
    (!ids.is_empty())
        .then_some(ids)
        .ok_or_else(|| crate::error::Error::Upstream("empty viewer list".into()))
}
async fn playing(up: &Upstream) -> Option<Vec<Value>> {
    let data = page(up, "Sessions", &[]).await?;
    let mut result = vec![];
    for session in data.as_array()? {
        let row = session.as_object()?;
        if let Some(item) = row.get("NowPlayingItem").filter(|v| !v.is_null()) {
            item.as_object()?;
            result.push(item.clone());
        }
    }
    Some(result)
}

impl ServerLibrary {
    async fn local_streaming(&self) -> Option<Vec<String>> {
        self.db
            .read(|db| {
                let mut stmt = db.prepare(
                    "SELECT DISTINCT item_id FROM watch_leases
                 WHERE revoked_at IS NULL AND live_until > ?1 AND expires_at > ?1",
                )?;
                Ok(stmt
                    .query_map([now()], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            })
            .await
            .ok()
    }
}

impl Library for ServerLibrary {
    fn episodes(&self, id: i64) -> BoxFuture<'_, Result<BTreeSet<EpisodeKey>>> {
        Box::pin(async move {
            let mut present = BTreeSet::new();
            // A tagged file can predate this installation or still be waiting
            // for a scan. Only use explicit coordinates in the right folder.
            for (path, ((_, _, sn), _)) in
                scan_files(&self.roots, Some((MediaType::Tv, id)), Scan::Videos)?
            {
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(missing)?;
                match parser::parse(name).episode_spec {
                    EpisodeSpec::SingleEpisode { season, episode } if season == sn => {
                        present.insert((sn, episode));
                    }
                    EpisodeSpec::MultiEpisode { season, episodes } if season == sn => {
                        present.extend(episodes.into_iter().map(|ep| (sn, ep)));
                    }
                    _ => {}
                }
            }
            let Some(up) = &self.upstream else {
                return Ok(present);
            };
            // The playback index also covers legacy folders, arbitrary file
            // names and remote libraries. A partial read cannot prove absence.
            let viewer = Viewer {
                user_id: None,
                device_id: "strimi".into(),
            };
            let parents = up.series_parents().await.map_err(|_| missing())?;
            for (sid, _) in parents.iter().filter(|(_, tmdb)| **tmdb == id) {
                let episodes = up
                    .episodes(&viewer, sid, None)
                    .await
                    .map_err(|_| missing())?;
                for item in episodes.iter().filter(|e| {
                    let parent = e.series_id.as_ref().unwrap_or(sid);
                    parents.get(parent) == Some(&id) && e.playable_in(parent)
                }) {
                    if let (Some(sn), Some(first), Some(last)) =
                        (item.season, item.number, item.end_number())
                        && (1..=9999).contains(&sn)
                        && first > 0
                        && last <= 9999
                    {
                        present.extend((first..=last).map(|ep| (sn as u32, ep as u32)));
                    }
                }
            }
            Ok(present)
        })
    }

    fn reserve_eviction<'a>(&'a self, _: &'a Path) -> BoxFuture<'a, Result<Option<Box<dyn Send>>>> {
        // A manual removal can hold this lock while waiting for the worker.
        // Veto a busy pass instead of waiting on our own command queue.
        Box::pin(async move {
            Ok(self
                .playback
                .clone()
                .try_write_owned()
                .ok()
                .map(|guard| Box::new(guard) as Box<dyn Send>))
        })
    }
    fn is_playing(&self, kind: MediaType, id: i64) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async move {
            let up = self.upstream.as_ref().ok_or_else(missing)?;
            let title = crate::media::Title::parse(kind.as_str(), &id.to_string())
                .map_err(|_| missing())?;
            crate::removal::is_playing(&self.db, up, title)
                .await
                .map_err(|_| missing())
        })
    }
    fn streaming(&self) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async move {
            if !self.local_streaming().await.ok_or_else(missing)?.is_empty() {
                return Ok(true);
            }
            let up = self.upstream.as_ref().ok_or_else(missing)?;
            Ok(!playing(up).await.ok_or_else(missing)?.is_empty())
        })
    }
    fn viewer_removed<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move {
            let Some(up) = &self.upstream else {
                return Ok(false);
            };
            up.viewer_absent(id).await.map_err(|_| missing())
        })
    }
    fn refresh(&self, _: MediaType, _: i64) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            // The worker sends one refresh after the final import or
            // deletion in this batch. A failed scan stays pending.
            self.refresh_pending.store(true, Ordering::Release);
            Ok(())
        })
    }
    fn inventory(&self) -> BoxFuture<'_, Result<Option<Inventory>>> {
        Box::pin(async move { Ok(self.scan().await) })
    }
    fn indexed<'a>(
        &'a self,
        kind: MediaType,
        id: i64,
        sn: u32,
        files: &'a [strimi_acquire::importer::ImportedFile],
    ) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move { self.is_indexed(kind, id, sn, files).await })
    }
}

type Key = (MediaType, i64, u32);
type Files = BTreeMap<PathBuf, (Key, MediaFile)>;

pub(super) fn root(roots: &MediaRoots, kind: MediaType) -> &Path {
    match kind {
        MediaType::Movie => &roots.movies_dir,
        MediaType::Tv => &roots.tv_dir,
    }
}
fn verified(path: &Path) -> std::io::Result<()> {
    if path.canonicalize()? != path || path.symlink_metadata()?.is_symlink() {
        return Err(std::io::Error::other("library alias"));
    }
    Ok(())
}
pub(crate) fn tagged(path: &Path) -> Option<i64> {
    let name = path.file_name()?.to_str()?;
    let (_, id) = name.strip_suffix(']')?.rsplit_once(" [tmdbid-")?;
    if !id.bytes().all(|b| b.is_ascii_digit()) || id.starts_with('0') {
        return None;
    }
    id.parse().ok().filter(|v| crate::media::is_tmdb_id(*v))
}
// A tagged directory can also contain somebody else's extras. Owner removal
// only takes files with the exact stems and sidecars written by the importer.
fn imported(name: &str, title: &str, kind: MediaType, sn: u32, ext: &str) -> bool {
    if sn == 0
        && name
            == if kind == MediaType::Movie {
                "movie.nfo"
            } else {
                "tvshow.nfo"
            }
    {
        return true;
    }
    let Some((mut stem, _)) = name.rsplit_once('.') else {
        return false;
    };
    if !VIDEO_EXTENSIONS.contains(&ext) && ext != "nfo" {
        let Some((base, lang)) = stem.rsplit_once('.') else {
            return false;
        };
        if lang.len() != 2 || !lang.bytes().all(|b| b.is_ascii_lowercase()) {
            return false;
        }
        stem = base;
    }
    if kind == MediaType::Movie {
        return stem == title;
    }
    let Some(episodes) = stem.strip_prefix(&format!("{title} - S{sn:02}E")) else {
        return false;
    };
    sn > 0
        && episodes.split('E').all(|ep| {
            ep.parse::<u32>()
                .is_ok_and(|n| n > 0 && ep == format!("{n:02}"))
        })
}

pub(super) enum Scan<'a> {
    Videos,
    Imported,
    Removal(&'a mut BTreeSet<PathBuf>),
}

/// Only the importer's exact layout grants ownership. The index, journal
/// and disk are independent evidence of presence, never deletion authority.
pub(super) fn removal_inventory(
    db: &rusqlite::Connection,
    roots: &MediaRoots,
    kind: MediaType,
    id: i64,
    indexed: Vec<PathBuf>,
) -> crate::error::Result<Files> {
    use crate::removal::NOT_OWNED;
    let mut known: BTreeSet<_> = indexed.into_iter().collect();
    let mut rows =
        db.prepare("SELECT DISTINCT path FROM acquire_files WHERE media_type=? AND tmdb_id=?")?;
    for path in rows.query_map(rusqlite::params![kind.as_str(), id], |row| {
        row.get::<_, String>(0)
    })? {
        known.insert(path?.into());
    }
    let owned =
        scan_files(roots, Some((kind, id)), Scan::Removal(&mut known)).map_err(|_| NOT_OWNED)?;
    if known
        .iter()
        .any(|path| !owned.contains_key(path) || !is_video(path))
    {
        return Err(NOT_OWNED);
    }
    Ok(owned)
}

/// Only folders in the importer's layout are owned by the server.
pub(super) fn scan_files(
    roots: &MediaRoots,
    only: Option<(MediaType, i64)>,
    mut scan: Scan<'_>,
) -> Result<Files> {
    let sidecars = !matches!(scan, Scan::Videos);
    let mut files = Files::new();
    let mut titles = BTreeSet::new();
    for kind in [MediaType::Movie, MediaType::Tv] {
        let base = root(roots, kind);
        if only.is_some_and(|(k, _)| k != kind) || !base.try_exists()? {
            continue;
        }
        verified(base)?;
        for entry in fs::read_dir(base)? {
            let folder = entry?.path();
            let Some(id) = tagged(&folder) else { continue };
            if only.is_some_and(|(_, n)| n != id) {
                continue;
            }
            if !titles.insert((kind, id)) {
                return Err(missing());
            }
            verified(&folder)?;
            let title = folder
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(missing)?;
            let mut dirs = vec![(folder.clone(), Some(0))];
            while let Some((dir, sn)) = dirs.pop() {
                for entry in fs::read_dir(dir)? {
                    let path = entry?.path();
                    let name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .ok_or_else(missing)?;
                    if kind == MediaType::Tv && sn == Some(0) && name.starts_with("Season ") {
                        verified(&path)?;
                        let n = name[7..]
                            .parse::<u32>()
                            .ok()
                            .filter(|v| *v > 0)
                            .ok_or_else(missing)?;
                        if name != format!("Season {n:02}") {
                            return Err(missing());
                        }
                        dirs.push((path, Some(n)));
                        continue;
                    }
                    let ext = path
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if let Scan::Removal(known) = &mut scan {
                        // Inspect nonstandard subfolders too, without granting
                        // importer ownership to any of their contents.
                        verified(&path)?;
                        let metadata = path.symlink_metadata()?;
                        if metadata.is_dir() {
                            dirs.push((path, None));
                            continue;
                        }
                        if !metadata.is_file() {
                            return Err(missing());
                        }
                        // An importer or container probe cannot rule out an
                        // alternate format. Only explicit sidecars are exempt.
                        if !matches!(
                            ext.as_str(),
                            "nfo"
                                | "srt"
                                | "ass"
                                | "ssa"
                                | "vtt"
                                | "sub"
                                | "idx"
                                | "sup"
                                | "jpg"
                                | "jpeg"
                                | "png"
                                | "webp"
                                | "bif"
                                | "txt"
                                | "json"
                        ) {
                            known.insert(path.clone());
                        }
                    }
                    let Some(sn) = sn else { continue };
                    if is_video(&path)
                        || sidecars && matches!(ext.as_str(), "nfo" | "srt" | "ass" | "vtt" | "ssa")
                    {
                        verified(&path)?;
                        if sidecars && !imported(name, title, kind, sn, &ext) {
                            continue;
                        }
                        if kind == MediaType::Tv && sn == 0 && name != "tvshow.nfo" {
                            return Err(missing());
                        }
                        let file = MediaFile::inspect(path.clone())?;
                        files.insert(path, ((kind, id, sn), file));
                    }
                }
            }
        }
    }
    Ok(files)
}
fn verified_legacy(roots: &MediaRoots, kind: MediaType, path: &Path) -> Option<Option<MediaFile>> {
    let base = root(roots, kind);
    if !base.try_exists().ok()? {
        return Some(None);
    }
    verified(base).ok()?;
    let rel = match path.strip_prefix(base) {
        Ok(rel) => rel,
        Err(_) => return Some(None),
    };
    let mut comps = rel.components();
    let first = comps.next()?;
    let folder = base.join(first);
    // Tagged folders belong strictly to scan_files; an unlisted path inside one
    // must not be adopted via the legacy fallback.
    if tagged(&folder).is_some() {
        return Some(None);
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !VIDEO_EXTENSIONS.contains(&ext.as_str()) {
        return Some(None);
    }
    let mut cur = path.parent()?;
    while cur != base {
        verified(cur).ok()?;
        cur = cur.parent()?;
    }
    verified(path).ok()?;
    Some(Some(MediaFile::inspect(path.to_path_buf()).ok()?))
}

fn timestamp(value: &Value) -> Option<i64> {
    Some(value.as_str()?.parse::<jiff::Timestamp>().ok()?.as_second())
}
fn tmdb(row: &Value) -> Option<i64> {
    let value = &row["ProviderIds"]["Tmdb"];
    value
        .as_i64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| crate::media::is_tmdb_id(*n))
}
#[derive(Default)]
struct Record {
    favorite: bool,
    playing: bool,
    started: bool,
    added: i64,
    last: i64,
    active: bool,
    episodes: BTreeSet<u32>,
    seen: BTreeSet<u32>,
}
impl Record {
    fn observe(&mut self, row: &Value, ep: u32) -> Option<bool> {
        let data = &row["UserData"];
        self.favorite |= data["IsFavorite"].as_bool()?;
        self.added = self.added.max(timestamp(&row["DateCreated"])?);
        let played = data["Played"].as_bool()?;
        let count = data["PlayCount"].as_u64()?;
        let ticks = data["PlaybackPositionTicks"].as_u64()?;
        let percent = if data["PlayedPercentage"].is_null() {
            0.0
        } else {
            data["PlayedPercentage"].as_f64()?
        };
        if !(0.0..=100.0).contains(&percent) {
            return None;
        }
        let last = if data["LastPlayedDate"].is_null() {
            0
        } else {
            timestamp(&data["LastPlayedDate"])?
        };
        self.last = self.last.max(last);
        let started = played || count > 0 || ticks > 0 || percent > 0.0 || last > 0;
        self.started |= started;
        self.episodes.insert(ep);
        if played {
            self.seen.insert(ep);
        }
        if started && (!played || ticks > 0 || (percent > 0.0 && percent < 100.0) || last == 0) {
            self.active = true;
        }
        Some(played)
    }
}

fn range(row: &Value) -> Option<(u32, u32)> {
    let first = u32::try_from(row["IndexNumber"].as_u64()?).ok()?;
    let end = if row["IndexNumberEnd"].is_null() {
        first
    } else {
        u32::try_from(row["IndexNumberEnd"].as_u64()?).ok()?
    };
    (first > 0 && end >= first && end - first < 1000).then_some((first, end))
}

impl ServerLibrary {
    pub async fn flush(&self) -> Result<bool> {
        if !self.refresh_pending.load(Ordering::Acquire) {
            return Ok(false);
        }
        self.upstream
            .as_ref()
            .ok_or_else(missing)?
            .refresh_library()
            .await
            .map_err(|_| missing())?;
        self.refresh_pending.store(false, Ordering::Release);
        Ok(true)
    }
    async fn is_indexed(
        &self,
        kind: MediaType,
        id: i64,
        sn: u32,
        files: &[strimi_acquire::importer::ImportedFile],
    ) -> Result<bool> {
        if files.is_empty() {
            return Ok(false);
        }
        let Some(up) = self.upstream.as_ref() else {
            return Ok(false);
        };
        let rows = pages(up, "Items", false).await.map_err(|_| missing())?;
        let mut series = BTreeMap::new();
        for row in rows.iter().filter(|v| v["Type"] == "Series") {
            if let Some(tid) = tmdb(row)
                && let Some(sid) = row["Id"].as_str()
            {
                series.insert(sid.to_owned(), tid);
            }
        }
        let mut indexed = BTreeMap::<PathBuf, Option<(u32, u32)>>::new();
        for row in &rows {
            let Some(path) = row["Path"].as_str().map(PathBuf::from) else {
                continue;
            };
            match kind {
                MediaType::Movie if row["Type"] == "Movie" && tmdb(row) == Some(id) => {
                    indexed.insert(path, None);
                }
                MediaType::Tv
                    if row["Type"] == "Episode"
                        && row["SeriesId"]
                            .as_str()
                            .and_then(|s| series.get(s))
                            .copied()
                            == Some(id)
                        && row["ParentIndexNumber"].as_u64() == Some(u64::from(sn)) =>
                {
                    let ep = range(row);
                    if ep.is_some() {
                        indexed.insert(path, ep);
                    }
                }
                _ => {}
            }
        }
        Ok(files.iter().all(|file| match indexed.get(&file.path) {
            Some(None) => kind == MediaType::Movie,
            Some(Some((first, end))) => {
                kind == MediaType::Tv
                    && file
                        .episodes
                        .iter()
                        .copied()
                        .eq((*first..=*end).map(|ep| (sn, ep)))
            }
            None => false,
        }))
    }
    async fn scan(&self) -> Option<Inventory> {
        let up = self.upstream.as_ref()?;
        let roster = viewers(up).await.ok()?;
        let mut files = scan_files(&self.roots, None, Scan::Videos).ok()?;
        let mut inv = Inventory {
            viewers: roster.clone(),
            ..Default::default()
        };
        let mut records = BTreeMap::<Key, Record>::new();
        let mut by_title = BTreeMap::<Key, Vec<MediaFile>>::new();
        for (key, file) in files.values() {
            by_title.entry(*key).or_default().push(file.clone());
        }
        let mut ids = BTreeMap::new();
        let mut favorites = BTreeSet::new();

        let mut known = BTreeMap::new();
        let parents = up.series_parents().await.ok()?;
        let mut all_series = parents.clone();
        let mut unmatched = BTreeSet::new();
        for (index, user) in roster.iter().enumerate() {
            let rows = pages(up, &format!("Users/{user}/Items"), false)
                .await
                .ok()?;
            let mut series = parents.clone();
            let mut matched = BTreeSet::new();
            let mut watched = BTreeMap::<(i64, u32), BTreeSet<u32>>::new();
            for row in rows.iter().filter(|v| v["Type"] == "Series") {
                if let Some(id) = tmdb(row) {
                    let key = row["Id"].as_str()?.to_owned();
                    if all_series
                        .insert(key.clone(), id)
                        .is_some_and(|old| old != id)
                    {
                        return None;
                    }
                    if series.insert(key, id).is_some_and(|old| old != id) {
                        return None;
                    }
                    if row["UserData"]["IsFavorite"].as_bool()? {
                        favorites.insert(id);
                    }
                }
            }
            for row in &rows {
                match row["Type"].as_str()? {
                    "Series" => continue,
                    "Season" => {
                        if let Some(id) = series.get(row["SeriesId"].as_str()?)
                            && row["UserData"]["IsFavorite"].as_bool()?
                        {
                            favorites.insert(*id);
                        }
                        continue;
                    }
                    "Movie" | "Episode" => {}
                    _ => return None,
                }
                if row["Type"] == "Episode"
                    && let Some(&id) = row["SeriesId"].as_str().and_then(|id| series.get(id))
                    && all_series
                        .insert(row["Id"].as_str()?.to_owned(), id)
                        .is_some_and(|old| old != id)
                {
                    return None;
                }
                let path = PathBuf::from(row["Path"].as_str()?);
                if !files.contains_key(&path) && index == 0 {
                    let legacy_key = if row["Type"] == "Movie" {
                        tmdb(row).map(|id| (MediaType::Movie, id, 0))
                    } else {
                        let id = row["SeriesId"]
                            .as_str()
                            .and_then(|s| series.get(s))
                            .copied();
                        let sn = row["ParentIndexNumber"]
                            .as_u64()
                            .and_then(|n| u32::try_from(n).ok())
                            .filter(|n| *n > 0);
                        let ep = row["IndexNumber"]
                            .as_u64()
                            .and_then(|n| u32::try_from(n).ok())
                            .filter(|n| *n > 0);
                        match (id, sn, ep) {
                            (Some(id), Some(sn), Some(_)) => Some((MediaType::Tv, id, sn)),
                            _ => None,
                        }
                    };
                    if let Some(key @ (kind, _, _)) = legacy_key
                        && let Some(media) = verified_legacy(&self.roots, kind, &path)?
                    {
                        by_title.entry(key).or_default().push(media.clone());
                        files.insert(path.clone(), (key, media));
                    }
                }
                let Some(&((kind, id, sn), _)) = files.get(&path) else {
                    continue;
                };
                if !matched.insert(path.clone()) {
                    return None;
                }
                let item = row["Id"].as_str()?.to_owned();
                let covered = match kind {
                    MediaType::Movie if row["Type"] == "Movie" && tmdb(row) == Some(id) => {
                        Some((0, 0))
                    }
                    MediaType::Tv
                        if row["Type"] == "Episode"
                            && row["SeriesId"].as_str().and_then(|s| series.get(s))
                                == Some(&id)
                            && row["ParentIndexNumber"].as_u64() == Some(u64::from(sn)) =>
                    {
                        range(row)
                    }
                    _ => None,
                };
                let Some((first, end)) = covered else {
                    unmatched.insert(path);
                    continue;
                };
                let key = (kind, id, sn);
                if known
                    .insert(path.clone(), (item.clone(), first, end))
                    .is_some_and(|old| old != (item.clone(), first, end))
                {
                    unmatched.insert(path);
                    continue;
                }
                if ids.insert(item, key).is_some_and(|old| old != key) {
                    return None;
                }
                for ep in first..=end {
                    if records.entry(key).or_default().observe(row, ep)? && kind == MediaType::Tv {
                        watched.entry((id, sn)).or_default().insert(ep);
                    }
                }
            }
            unmatched.extend(files.keys().filter(|p| !matched.contains(*p)).cloned());
            for (key, seen) in watched {
                let record = records.get_mut(&(MediaType::Tv, key.0, key.1))?;
                if seen != record.episodes {
                    record.active = true;
                }
                inv.progress.entry(key).or_default().push(seen);
            }
        }
        let shows: BTreeSet<_> = records
            .keys()
            .filter_map(|&(k, id, _)| (k == MediaType::Tv).then_some(id))
            .collect();
        for id in shows {
            let Ok(title) = self.metadata.lookup(MediaType::Tv, id).await else {
                continue;
            };
            let mut show = Show {
                tmdb_id: id,
                seasons: Default::default(),
            };
            for ((sn, ep), at) in title.air_times {
                let s = show.seasons.entry(sn).or_default();
                s.total += 1;
                let here = records
                    .get(&(MediaType::Tv, id, sn))
                    .is_some_and(|r| r.episodes.contains(&ep));
                s.episodes.insert(ep, (at, here));
                s.occupied |= here;
            }
            let fits = records
                .iter()
                .filter(|((k, tid, _), _)| *k == MediaType::Tv && *tid == id)
                .all(|((_, _, sn), r)| {
                    show.seasons
                        .get(sn)
                        .is_some_and(|s| r.episodes.iter().all(|e| s.episodes.contains_key(e)))
                });
            if fits {
                inv.shows.push(show);
            }
        }
        for path in &unmatched {
            let key = files.get(path)?.0;
            records.entry(key).or_default().active = true;
            if key.0 == MediaType::Tv {
                inv.shows.retain(|show| show.tmdb_id != key.1);
            }
        }
        self.unmatched_count
            .store(unmatched.len(), Ordering::Release);
        // Episodes map to their series even when their own file is outside
        // the scanned roots. An unknown active lease vetoes the entire pass.
        for item in self.local_streaming().await? {
            let show = match ids.get(&item) {
                Some(key @ (MediaType::Movie, _, _)) => {
                    records.get_mut(key)?.playing = true;
                    continue;
                }
                Some((MediaType::Tv, id, _)) => *id,
                None => *all_series.get(&item)?,
            };
            for (&(kind, id, _), record) in &mut records {
                if kind == MediaType::Tv && id == show {
                    record.playing = true;
                }
            }
        }
        for item in playing(up).await? {
            if let Some(&(kind, id, _)) = item["Id"].as_str().and_then(|id| ids.get(id)) {
                for (&(k, t, _), record) in &mut records {
                    if k == kind && t == id {
                        record.playing = true;
                    }
                }
                continue;
            }
            let series = item["SeriesId"]
                .as_str()
                .and_then(|id| all_series.get(id))
                .copied();
            let kind = match item["Type"].as_str() {
                Some("Movie") => Some(MediaType::Movie),
                Some("Episode" | "Series") => Some(MediaType::Tv),
                _ if series.is_some() => Some(MediaType::Tv),
                _ => None,
            };
            let target =
                series.or_else(|| (item["Type"] != "Episode").then(|| tmdb(&item)).flatten());
            let mapped = records
                .keys()
                .any(|&(k, t, _)| Some(k) == kind && Some(t) == target);
            for (&(k, t, _), record) in &mut records {
                if kind.is_none_or(|x| x == k) && (!mapped || Some(t) == target) {
                    record.playing = true;
                }
            }
        }
        if viewers(up).await.ok()? != roster {
            return None;
        }
        for (&key @ (kind, id, sn), r) in &records {
            let mut active = vec![];
            let mut started = false;
            if kind == MediaType::Tv {
                for (&(k, n, s), rec) in &records {
                    if k == kind && n == id {
                        started |= rec.started;
                        if rec.playing || rec.active || rec.started && rec.episodes != rec.seen {
                            active.push(s);
                        }
                    }
                }
            }
            let media = by_title.remove(&key)?;
            let size = media.iter().try_fold(0u64, |n, file| {
                n.checked_add(file.path.metadata().ok()?.len())
            })?;
            inv.items.push(RetentionItem {
                media_type: kind,
                tmdb_id: id,
                season_number: sn,
                media_root: root(&self.roots, kind).into(),
                files: media,
                size_bytes: size,
                added_at: r.added,
                last_played_at: r.last,
                started: r.started,
                finished: !r.active && r.episodes == r.seen,
                first_season: None,
                series_started: started,
                active_seasons: active,
                favorite: r.favorite || kind == MediaType::Tv && favorites.contains(&id),
                keep_pinned: r.active,
                playing: r.playing,
                active_intent: false,
            });
        }
        Some(inv)
    }
}
