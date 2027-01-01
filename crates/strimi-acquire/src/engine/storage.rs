use super::*;
use crate::transfers::CloudFile;
use std::{fs, os::unix::fs::MetadataExt, path::Path};

fn volume(path: &Path, library: &impl Library) -> Result<(u64, DiskUsage)> {
    let existing = path
        .ancestors()
        .find(|p| p.exists())
        .ok_or_else(|| Error::UnsafePath("missing volume".into()))?;
    Ok((existing.metadata()?.dev(), library.disk_usage(existing)?))
}

struct Plan {
    copies: BTreeMap<i64, u64>,
    limit: u64,
}

/// The search and the transaction use exactly the same device and copy counts.
/// Incoming and extracted data share a reservation when on the same volume.
fn plan(
    db: &Connection,
    cfg: &AcquireConfig,
    media: &impl Library,
    kind: MediaType,
    sab: bool,
    single: bool,
    upgrade: bool,
) -> Result<Plan> {
    let library = volume(
        if kind == MediaType::Movie {
            &cfg.roots.movies_dir
        } else {
            &cfg.roots.tv_dir
        },
        media,
    )?;
    let staging = volume(&cfg.roots.staging_dir, media)?;
    let source = if sab {
        cfg.sabnzbd.as_ref().map(|c| &c.complete_dir)
    } else {
        cfg.debrid.as_ref().map(|c| &c.download_dir)
    };
    let source = volume(source.unwrap_or(&cfg.roots.staging_dir), media)?;
    let mut needs = vec![source];
    if sab || kind == MediaType::Tv && single && staging.0 != source.0 && staging.0 != library.0 {
        needs.push(staging);
    }
    if library.0 != source.0 {
        needs.push(library);
    }
    let mut copies = BTreeMap::new();
    let mut limit = u64::MAX;
    let floor = cfg.min_free_gib().saturating_mul(GIB);
    for (dev, usage) in needs {
        let mut available = usage.avail_bytes.saturating_sub(floor);
        if upgrade {
            let high = (usage.total_bytes as f64 * cfg.retention.high_pct) as u64;
            available = available.min(high.saturating_sub(usage.used_bytes));
        }
        let dev = bytes_sql(dev)?;
        let count = copies.entry(dev).or_insert(0);
        *count += 1;
        let reserved: i64 = db.query_row(
            "SELECT coalesce(sum(bytes),0) FROM acquire_reservations WHERE device=?",
            [dev],
            |r| r.get(0),
        )?;
        limit = limit.min(available.saturating_sub(reserved as u64) / *count);
    }
    Ok(Plan { copies, limit })
}

pub(super) fn capacity(
    db: &Connection,
    cfg: &AcquireConfig,
    media: &impl Library,
    kind: MediaType,
    protocol: FeedProtocol,
    single: bool,
    upgrade: bool,
) -> Result<u64> {
    Ok(plan(
        db,
        cfg,
        media,
        kind,
        protocol == FeedProtocol::Newznab,
        single,
        upgrade,
    )?
    .limit)
}

pub(super) fn reserve(
    db: &Connection,
    cfg: &AcquireConfig,
    media: &impl Library,
    j: &Job,
    admit: bool,
) -> Result<bool> {
    // This job has no reservation yet, either on insertion or on startup
    // after clearing the reservation table. Refresh free space at commit.
    let plan = plan(
        db,
        cfg,
        media,
        j.kind,
        j.backend == "sabnzbd",
        j.episodes.len() == 1,
        j.upgrade,
    )?;
    if admit && j.budget > plan.limit {
        return Ok(false);
    }
    for (dev, count) in plan.copies {
        db.execute(
            "INSERT INTO acquire_reservations VALUES(?,?,?)",
            params![j.id, dev, bytes_sql(j.budget.saturating_mul(count))?],
        )?;
    }
    Ok(true)
}

pub(super) struct Worker(pub tokio::task::JoinHandle<Result<importer::Batch>>);
impl Drop for Worker {
    fn drop(&mut self) {
        self.0.abort()
    }
}
pub(super) fn cloud_path(cfg: &AcquireConfig, j: &Job) -> Result<PathBuf> {
    if importer::correlation_suffix(&j.correlation) != Some("") {
        return Err(Error::UnsafePath("invalid staging key".into()));
    }
    Ok(cfg
        .debrid
        .as_ref()
        .ok_or_else(|| Error::Config("cloud disabled".into()))?
        .download_dir
        .join(&j.correlation))
}
pub(super) fn remove_stage(cfg: &AcquireConfig, j: &Job) -> Result<()> {
    if j.backend == "torbox" && cfg.debrid.is_some() {
        let root = cloud_path(cfg, j)?;
        if root.try_exists()? && root.canonicalize()? == root {
            // Only this randomly named, private transfer directory is owned.
            fs::remove_dir_all(root)?;
        }
    }
    Ok(())
}

fn file_map(
    files: &[CloudFile],
    budget: u64,
    root: &Path,
    target: &Target,
) -> Result<Vec<(u64, u64, PathBuf)>> {
    for file in files {
        importer::check_companion(Path::new(&file.name))?;
    }
    let mut plan = Vec::new();
    let mut remaining = budget;
    let mut ids = BTreeSet::new();
    for f in files {
        let path = Path::new(&f.name);
        if path.is_absolute()
            || f.name.contains(['\\', '\0'])
            || path
                .components()
                .any(|p| !matches!(p, std::path::Component::Normal(_)))
            || !ids.insert(f.id)
        {
            return Err(Error::UnsafePath("invalid cloud file".into()));
        }
        if !importer::is_video(path)
            || crate::scoring::name_refusal(&importer::parse_video_path(path, target), target)
                .is_some()
        {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or_else(|| Error::UnsafePath("missing filename".into()))?;
        if f.size == 0 || f.size > remaining {
            return Err(Error::NotImportable("pack exceeds reservation".into()));
        }
        remaining -= f.size;
        plan.push((
            f.id,
            f.size,
            root.join(f.id.to_string()).join(importer::safe_name(name)?),
        ));
    }
    if plan.is_empty() {
        return Err(Error::NotImportable("no videos".into()));
    }
    Ok(plan)
}
async fn hash(path: PathBuf) -> Result<Vec<u8>> {
    tokio::task::spawn_blocking(move || importer::digest(&path))
        .await
        .map_err(|_| Error::Internal("hash interrupted".into()))?
}
pub(super) async fn download(
    client: TorBoxClient,
    id: u64,
    files: Vec<CloudFile>,
    budget: u64,
    root: PathBuf,
    target: &Target,
) -> Result<()> {
    let plan = file_map(&files, budget, &root, target)?;
    importer::directory(&root)?;
    for (file, size, path) in plan {
        let dir = path.parent().unwrap();
        importer::directory(dir)?;
        let receipt = dir.join(".sha256");
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == size)
            && receipt
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 32)
            && fs::read(&receipt)? == hash(path.clone()).await?
        {
            continue;
        }
        for p in [&path, &receipt] {
            if p.try_exists()? {
                fs::remove_file(p)?
            }
        }
        let url = client.request_download_link(id, file).await?;
        client
            .download_bounded(&url, &path, size, Some(size))
            .await?;
        importer::atomic_write(&receipt, &hash(path).await?)?;
    }
    Ok(())
}
#[cfg(test)]
fn show() -> Target {
    Target {
        title: "Show".into(),
        aliases: vec![],
        ids: Default::default(),
        year: None,
        country: None,
        is_anime: false,
        original_language: None,
        profile: Default::default(),
        wanted: Wanted::Episode((1, 1)),
        episode_map: crate::scoring::EpisodeMap::new([(1, 1)])
            .with_episode_titles([((1, 1), "Sample Size".into())]),
    }
}

#[cfg(test)]
#[path = "../../tests/support/clip_paths.rs"]
mod clip_paths;

#[test]
fn cloud_selection_checks_title_folders_before_flattening_paths() {
    for &(title, episode, name, expected) in clip_paths::CASES {
        let mut target = show();
        target.title = title.into();
        target.year = Some(2020);
        if let Some(episode) = episode {
            target.episode_map = target
                .episode_map
                .with_episode_titles([((1, 1), episode.into())]);
        } else {
            target.wanted = Wanted::Movie;
        }
        let file = CloudFile {
            id: 1,
            name: name.into(),
            size: 3248,
        };
        let map = file_map(&[file], 3248, Path::new("private"), &target);
        if expected {
            let leaf = Path::new(name).file_name().unwrap();
            assert_eq!(
                map.unwrap(),
                [(1, 3248, Path::new("private/1").join(leaf))],
                "{name}"
            );
        } else {
            assert!(
                matches!(map, Err(Error::NotImportable(ref why)) if why == "no videos"),
                "{name}: {map:?}"
            );
        }
    }
}

#[test]
fn cloud_selection_excludes_only_clips_before_reserving_bytes() {
    let files = [
        "Show.S01E01.Sample.Size/Show.S01E01.Sample.Size.1080p.mkv",
        "Sample/Show.S01E01.Sample.Size.mkv",
        "Show.S01E01.Sample.Size.TRAILER.1080p.mkv",
        "sample.mkv",
    ]
    .into_iter()
    .enumerate()
    .map(|(id, name)| CloudFile {
        id: id as u64,
        name: name.into(),
        size: 10,
    })
    .collect::<Vec<_>>();
    let map = file_map(&files, 10, Path::new("private"), &show()).unwrap();
    assert_eq!(map.len(), 1);
    assert_eq!(map[0].0, 0);
}

#[test]
fn pack_paths_separate_identical_names_before_io() {
    let file = |id, name: &str| CloudFile {
        id,
        name: name.into(),
        size: 10,
    };
    let mut files = vec![file(1, "a/Episode.mkv"), file(2, "b/Episode.mkv")];
    let root = Path::new("private");
    let map = file_map(&files, 20, root, &show()).unwrap();
    assert_ne!(map[0].2, map[1].2);
    assert!(map[0].2.ends_with("Episode.mkv"));
    assert!(file_map(&files, 19, root, &show()).is_err());
    files.push(file(3, "../unsafe.mkv"));
    assert!(file_map(&files, 30, root, &show()).is_err());
}

#[test]
fn cloud_manifest_checks_every_companion_before_selecting_a_video() {
    let file = |id, name: &str| CloudFile {
        id,
        name: name.into(),
        size: 10,
    };
    let root = Path::new("private");
    let mut files = vec![
        file(1, "Film.mkv"),
        file(2, "poster.jpg"),
        file(3, "Film.en.srt"),
    ];
    assert_eq!(file_map(&files, 10, root, &show()).unwrap().len(), 1);
    for name in [
        "Sample/codec.eXe",
        "play.lnk",
        "install.PS1",
        "film.rar",
        "extra/.zip",
    ] {
        files.push(file(4, name));
        assert!(
            matches!(file_map(&files,10,root,&show()),Err(Error::NotImportable(s)) if s=="suspect companion file")
        );
        files.pop();
    }
}

#[cfg(test)]
#[path = "../../tests/support/release_cases.rs"]
mod release_cases;

#[test]
fn cloud_selection_uses_catalogue_and_track_evidence_before_flattening() {
    for case in release_cases::cases() {
        let mut target = show();
        target.title = "River".into();
        target.ids = crate::types::ProviderIds {
            tvdb: Some(13),
            imdb: Some("tt0000011".into()),
            ..crate::types::ProviderIds::tmdb(10)
        };
        target.year = Some(2020);
        target.original_language = Some("ja".into());
        target.is_anime = case.anime;
        target.episode_map = target
            .episode_map
            .with_episode_titles([((1, 1), case.episode.into())]);
        let mut name = case.name;
        if !name.ends_with(".mkv") {
            name += ".mkv";
        }
        let parsed = importer::parse_video_path(Path::new(&name), &target);
        assert_eq!(parsed.languages, case.languages, "{name}: {parsed:?}");
        if !case.accepted {
            assert!(!parsed.is_dual_audio, "{name}");
        }
        let file = CloudFile {
            id: 1,
            name: name.clone(),
            size: 10,
        };
        let plan = file_map(&[file], 10, Path::new("private"), &target);
        assert_eq!(plan.is_ok(), case.accepted, "{name}: {plan:?}");
    }
}
