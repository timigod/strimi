//! Validate an entire download before creating library entries. File names
//! come from catalogue data. Nothing in a download chooses a destination.
use crate::{
    Error, Result,
    config::MediaRoots,
    parser::{self, EpisodeSpec, VIDEO_EXTENSIONS},
    scoring::{Target, Wanted, matches_target},
    types::{EpisodeKey, MIB, ProviderIds},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Clone, Debug, Default)]
pub struct Details {
    pub title: String,
    pub overview: String,
    pub air_date: String,
    pub ids: ProviderIds,
}
#[derive(Clone, Debug, Default)]
pub struct Sidecars {
    pub title: Details,
    pub episodes: BTreeMap<EpisodeKey, Details>,
}
#[derive(Clone, Debug)]
pub struct ImportedFile {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub episodes: Vec<EpisodeKey>,
}
#[derive(Debug, Default)]
pub struct ImportResult {
    pub files: Vec<ImportedFile>,
    pub sidecars: Vec<PathBuf>,
}

fn invalid() -> Error {
    Error::NotImportable("unidentified or ambiguous video".into())
}
pub(crate) fn safe_name(name: &str) -> Result<String> {
    if name.split(['/', '\\']).any(|s| s == ".." || s == ".") || name.starts_with(['/', '\\']) {
        return Err(Error::UnsafePath("invalid name".into()));
    }
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = clean.trim_matches(['.', ' ']);
    if clean.is_empty() || clean.len() > 180 {
        return Err(invalid());
    }
    Ok(clean.into())
}

fn xml(s: &str) -> String {
    s.chars().filter(|c|matches!(c,'\t'|'\n'|'\r'|'\u{20}'..='\u{d7ff}'|'\u{e000}'..='\u{fffd}'|'\u{10000}'..='\u{10ffff}')).collect::<String>()
    .replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;").replace('\'',"&apos;")
}
fn nfo(tag: &str, title: &str, ids: &ProviderIds, d: &Details, key: Option<EpisodeKey>) -> String {
    let mut text = format!(
        "<{tag}><title>{}</title><plot>{}</plot>",
        xml(title),
        xml(&d.overview)
    );
    if let Some((sn, ep)) = key {
        text += &format!("<season>{sn}</season><episode>{ep}</episode>")
    }
    let date = if key.is_some() { "aired" } else { "premiered" };
    if !d.air_date.is_empty() {
        text += &format!("<{date}>{}</{date}>", xml(&d.air_date))
    }
    for (kind, id) in [("tmdb", ids.tmdb), ("tvdb", ids.tvdb)] {
        if let Some(id) = id.filter(|id| *id > 0) {
            text += &format!("<uniqueid type=\"{kind}\">{id}</uniqueid>")
        }
    }
    text + &format!("</{tag}>\n")
}
pub(crate) fn atomic_write(dest: &Path, data: &[u8]) -> Result<()> {
    let mut tmp = NamedTempFile::new_in(dest.parent().ok_or_else(invalid)?)?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(dest).map_err(|e| e.error)?;
    Ok(())
}
fn install(src: &Path, dest: &Path) -> Result<()> {
    match fs::hard_link(src, dest) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::CrossesDevices => {
            let mut tmp = NamedTempFile::new_in(dest.parent().ok_or_else(invalid)?)?;
            io::copy(&mut fs::File::open(src)?, &mut tmp)?;
            tmp.as_file().sync_all()?;
            tmp.persist_noclobber(dest).map_err(|e| e.error)?;
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            use std::os::unix::fs::MetadataExt;
            let a = fs::metadata(src)?;
            let b = fs::symlink_metadata(dest)?;
            if a.dev() == b.dev() && a.ino() == b.ino() {
                Ok(())
            } else {
                Err(invalid())
            }
        }
        Err(err) => Err(err.into()),
    }
}
pub(crate) fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| VIDEO_EXTENSIONS.contains(&s.to_ascii_lowercase().as_str()))
}
fn scan(path: &Path, files: &mut Vec<(PathBuf, u64)>) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_symlink() {
        return Err(Error::UnsafePath(path.display().to_string()));
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(invalid)?;
    if parser::is_sample(name) {
        return Ok(());
    }
    if meta.is_dir() {
        for child in fs::read_dir(path)? {
            scan(&child?.path(), files)?
        }
    } else if meta.is_file() && meta.len() > 0 && is_video(path) {
        files.push((path.to_owned(), meta.len()))
    }
    Ok(())
}
pub(crate) fn directory(dir: &Path) -> Result<()> {
    if !dir.try_exists()? {
        fs::create_dir(dir)?
    }
    if !dir.is_dir() || dir.canonicalize()? != dir {
        return Err(Error::UnsafePath(dir.display().to_string()));
    }
    Ok(())
}

/// The trusted source root must be the configured completion or download
/// directory. Accept one file or one job directory, never the root itself.
pub fn import_completed(
    roots: &MediaRoots,
    source_root: &Path,
    job: &Path,
    target: &Target,
    metadata: &Sidecars,
) -> Result<ImportResult> {
    roots.validate()?;
    if !source_root.is_absolute()
        || source_root.parent().is_none()
        || source_root.canonicalize()? != source_root
        || job == source_root
        || !job.starts_with(source_root)
        || job.canonicalize()? != job
    {
        return Err(Error::UnsafePath(job.display().to_string()));
    }
    let movie = target.wanted == Wanted::Movie;
    let root = if movie {
        &roots.movies_dir
    } else {
        &roots.tv_dir
    };
    let mut title = safe_name(&target.title)?;
    if let Some(year) = target.year {
        title += &format!(" ({year})")
    }
    if let Some(id) = target.ids.tmdb {
        title += &format!(" [tmdbid-{id}]")
    }
    let folder = root.join(&title);
    let mut files = vec![];
    scan(job, &mut files)?;
    files.sort();
    if files.iter().any(|(_, size)| *size >= 15 * MIB) {
        files.retain(|(_, size)| *size >= 15 * MIB)
    }
    if files.is_empty() || movie && files.len() != 1 {
        return Err(invalid());
    }
    let mut seen = BTreeSet::new();
    let mut work = vec![];
    for (path, size) in files {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(invalid)?;
        let parsed = parser::parse(name);
        let mut check = target.clone();
        if let Wanted::Season { season, episodes } = &target.wanted {
            if matches!(
                parsed.episode_spec,
                EpisodeSpec::SeasonPack { .. } | EpisodeSpec::AbsolutePack(..)
            ) {
                return Err(invalid());
            }
            let mapped = target
                .episode_map
                .resolve(&parsed.episode_spec)
                .map_err(|_| invalid())?;
            let first = *mapped.first().ok_or_else(invalid)?;
            if mapped.iter().any(|k| k.0 != *season) {
                return Err(invalid());
            }
            check.wanted = Wanted::Episode(first);
            matches_target(&parsed, &ProviderIds::default(), &check).map_err(|_| invalid())?;
            if mapped.iter().all(|k| !episodes.contains(&k.1)) {
                continue;
            }
        }
        let keys = matches_target(&parsed, &ProviderIds::default(), &check)
            .map_err(|_| invalid())?
            .episodes;
        if keys.iter().any(|k| !seen.insert(*k)) {
            return Err(invalid());
        }
        let mut stem = title.clone();
        let mut dir = folder.clone();
        let mut episode_xml = String::new();
        if let Some(&(sn, _)) = keys.first() {
            dir.push(format!("Season {sn:02}"));
            stem += &format!(" - S{sn:02}");
            for &key in &keys {
                stem += &format!("E{:02}", key.1);
                let fallback = Details {
                    title: format!("Episode {}", key.1),
                    ..Details::default()
                };
                let details = metadata.episodes.get(&key).unwrap_or(&fallback);
                episode_xml += &nfo(
                    "episodedetails",
                    &details.title,
                    &details.ids,
                    details,
                    Some(key),
                );
            }
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .ok_or_else(invalid)?
            .to_ascii_lowercase();
        let dest = dir.join(format!("{stem}.{ext}"));
        work.push((
            path,
            ImportedFile {
                path: dest,
                size_bytes: size,
                episodes: keys,
            },
            episode_xml,
        ));
    }
    if work.is_empty() {
        return Err(invalid());
    }
    directory(root)?;
    directory(&folder)?;
    let mut result = ImportResult::default();
    for (src, file, episode_xml) in work {
        directory(file.path.parent().ok_or_else(invalid)?)?;
        install(&src, &file.path)?;
        if !episode_xml.is_empty() {
            let path = file.path.with_extension("nfo");
            atomic_write(&path, episode_xml.as_bytes())?;
            result.sidecars.push(path);
        }
        result.files.push(file);
    }
    let tag = if movie { "movie" } else { "tvshow" };
    let sidecar = folder.join(format!("{tag}.nfo"));
    atomic_write(
        &sidecar,
        nfo(tag, &target.title, &target.ids, &metadata.title, None).as_bytes(),
    )?;
    result.sidecars.push(sidecar);
    Ok(result)
}
