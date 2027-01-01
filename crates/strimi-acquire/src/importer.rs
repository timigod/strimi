//! Validate an entire download before creating library entries. File names
//! come from catalogue data. Nothing in a download chooses a destination.
use crate::{
    Error, Result,
    config::MediaRoots,
    parser::{self, EpisodeSpec, ParsedRelease, VIDEO_EXTENSIONS},
    scoring::{Target, Wanted, matches_target, name_refusal},
    types::{EpisodeKey, MIB, ProviderIds},
};
use serde::{Deserialize, Serialize};
use std::os::unix::fs::MetadataExt;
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
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImportedFile {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub episodes: Vec<EpisodeKey>,
}
#[derive(Debug, Default, Serialize, Deserialize)]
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
    tmp.persist_noclobber(dest).map_err(|e| e.error)?;
    Ok(())
}
pub(crate) fn digest(path: &Path) -> Result<Vec<u8>> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    use std::io::Read;
    let mut file = fs::File::open(path)?;
    let mut bytes = [0; 65536];
    loop {
        let n = file.read(&mut bytes)?;
        if n == 0 {
            break;
        }
        hash.update(&bytes[..n]);
    }
    Ok(hash.finalize().to_vec())
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Source {
    pub path: PathBuf,
    device: u64,
    inode: u64,
    modified: (i64, i64),
    size: u64,
}
impl Source {
    pub fn inspect(path: &Path) -> Result<Self> {
        let m = fs::symlink_metadata(path)?;
        if !m.is_file() || path.canonicalize()? != path {
            return Err(invalid());
        }
        Ok(Self {
            path: path.into(),
            device: m.dev(),
            inode: m.ino(),
            modified: (m.mtime(), m.mtime_nsec()),
            size: m.len(),
        })
    }
    pub fn same(&self, path: &Path) -> bool {
        Self::inspect(path).is_ok_and(|s| {
            (s.device, s.inode, s.modified, s.size)
                == (self.device, self.inode, self.modified, self.size)
        })
    }
    pub fn retire(&self) -> Result<()> {
        if self.same(&self.path) {
            fs::remove_file(&self.path)?
        }
        Ok(())
    }
}
enum Contents {
    Video(PathBuf),
    Xml(String),
}
impl Contents {
    fn matches(&self, dest: &Path, m: &fs::Metadata) -> Result<bool> {
        if !m.is_file() {
            return Ok(false);
        }
        match self {
            Self::Video(src) => {
                let a = src.metadata()?;
                Ok((a.dev() == m.dev() && a.ino() == m.ino())
                    || (a.len() == m.len() && digest(src)? == digest(dest)?))
            }
            Self::Xml(text) => {
                Ok(m.len() == text.len() as u64 && fs::read(dest)? == text.as_bytes())
            }
        }
    }
    fn stage(self, path: &Path) -> Result<()> {
        match self {
            Self::Video(src) => match fs::hard_link(&src, path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
                    let mut out = fs::File::create_new(path)?;
                    io::copy(&mut fs::File::open(&src)?, &mut out)?;
                    out.sync_all()?;
                    if digest(path)? != digest(&src)? {
                        return Err(invalid());
                    }
                }
                Err(e) => return Err(e.into()),
            },
            Self::Xml(data) => {
                let mut out = fs::File::create_new(path)?;
                out.write_all(data.as_bytes())?;
                out.sync_all()?;
            }
        }
        Ok(())
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Manifest {
    #[serde(default)]
    superseded: Option<Source>,
    #[serde(default)]
    verified_uhd: bool,
    #[serde(default)]
    old_nfo: Option<Source>,
    pub result: ImportResult,
    #[serde(default)]
    title_id: Option<i64>,
    pub sources: Vec<Source>,
    pub installed: Vec<Source>,
    #[serde(default)]
    private: Vec<(Source, PathBuf)>,
    #[serde(default)]
    pub earlier: Vec<u32>,
    #[serde(default)]
    held_parts: Vec<Source>,
}
impl Manifest {
    pub fn discard_staging(&self) -> Result<()> {
        for part in self.private.iter().map(|(p, _)| p).chain(&self.held_parts) {
            if part.same(&part.path) {
                part.retire()?;
            }
            if let Some(dir) = part.path.parent()
                && dir
                    .file_name()
                    .is_some_and(|n| n.as_encoded_bytes().starts_with(b".import-"))
            {
                let _ = fs::remove_dir(dir);
            }
        }
        Ok(())
    }
    // Recheck destinations after a hold. An earlier episode may have installed
    // the same show metadata, and staging can be on a different filesystem.
    pub fn resume(mut self) -> Result<Batch> {
        let mut outputs = vec![];
        for (part, dest) in std::mem::take(&mut self.private) {
            directory(dest.parent().ok_or_else(invalid)?)?;
            if !part.same(&part.path) {
                return Err(invalid());
            }
            outputs.push((dest, Contents::Video(part.path.clone())));
            self.held_parts.push(part);
        }
        self.earlier.clear();
        Batch::prepare(self, outputs)
    }
    /// Only replace the recorded copy, never a file that appeared during a
    /// hold. The journal survives each rename and the cross-extension unlink.
    pub fn install_upgrade(&self) -> Result<&Path> {
        let old = self.superseded.as_ref().ok_or_else(invalid)?;
        let [(video, dest), (metadata, nfo)] = self.private.as_slice() else {
            return Err(invalid());
        };
        let folder = old.path.parent().ok_or_else(invalid)?;
        if folder.canonicalize()? != folder
            || dest.parent() != Some(folder)
            || *nfo != folder.join("movie.nfo")
            || dest.file_stem() != old.path.file_stem()
            || !is_video(dest)
        {
            return Err(invalid());
        }
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            if is_video(&path) && path != old.path && path != *dest {
                return Err(invalid());
            }
        }
        let same_path = old.path == *dest;
        let installed = video.same(dest);
        // A hold saved by an older importer has no frame-size evidence.
        // An interrupted swap that already installed the video must finish.
        if !installed && !self.verified_uhd {
            return Err(Error::NotImportable("not uhd resolution".into()));
        }
        if (!installed && (!video.same(&video.path) || !old.same(&old.path)))
            || (!same_path && old.path.try_exists()? && !old.same(&old.path))
            || (!metadata.same(nfo)
                && (!metadata.same(&metadata.path)
                    || self
                        .old_nfo
                        .as_ref()
                        .map_or(nfo.try_exists()?, |prior| !prior.same(nfo))))
        {
            return Err(invalid());
        }
        let dir = fs::File::open(folder)?;
        if !installed {
            if same_path {
                fs::rename(&video.path, dest)?;
            } else {
                fs::hard_link(&video.path, dest)?;
            }
        }
        if !metadata.same(nfo) {
            if self.old_nfo.is_some() {
                fs::rename(&metadata.path, nfo)?;
            } else {
                fs::hard_link(&metadata.path, nfo)?;
            }
        }
        dir.sync_all()?;
        if !video.same(dest) || !metadata.same(nfo) {
            return Err(invalid());
        }
        if !same_path {
            old.retire()?;
            dir.sync_all()?;
            if old.path.try_exists()? {
                return Err(invalid());
            }
        }
        self.discard_staging()?;
        Ok(&old.path)
    }

    pub fn recover_publication(&self) -> Result<()> {
        // A process can die between two no-clobber links. Finish only the
        // journaled batch, or retire just its own links on a new collision.
        if !self.private.iter().any(|(part, _)| part.same(&part.path)) {
            return Ok(());
        }
        for (part, dest) in &self.private {
            if part.same(dest) {
                continue;
            }
            if !part.same(&part.path)
                || dest.try_exists()?
                || dest
                    .parent()
                    .is_none_or(|p| p.canonicalize().ok().as_deref() != Some(p))
            {
                for (owned, published) in &self.private {
                    if owned.same(published) {
                        fs::remove_file(published)?
                    }
                }
                self.discard_staging()?;
                return Ok(());
            }
            fs::hard_link(&part.path, dest)?;
        }
        self.discard_staging()
    }
}
// A held episode can resume after another job installed the show NFO.
// Check both the legacy spelling and the uniqueid that this importer writes.
fn reuse_shared(dest: &Path, m: &fs::Metadata, expected: Option<i64>) -> Result<bool> {
    if !matches!(
        dest.file_name().and_then(|n| n.to_str()),
        Some("tvshow.nfo" | "movie.nfo")
    ) {
        return Ok(false);
    }
    let conflict = || Error::refused("library", "conflicting shared metadata");
    if !m.is_file() || m.len() > 4 * MIB {
        return Err(conflict());
    }
    let text = fs::read_to_string(dest)?;
    let doc = roxmltree::Document::parse(&text).map_err(|_| conflict())?;
    for node in doc.root_element().children().filter(|n| {
        n.has_tag_name("tmdbid")
            || n.has_tag_name("uniqueid") && n.attribute("type") == Some("tmdb")
    }) {
        if let (Some(id), Some(found)) = (
            expected,
            node.text().and_then(|s| s.trim().parse::<i64>().ok()),
        ) && found != id
        {
            return Err(conflict());
        }
    }
    Ok(true)
}

pub(crate) struct Batch {
    pub manifest: Manifest,
    staged: Vec<(tempfile::TempDir, PathBuf)>,
}
impl Batch {
    fn prepare(manifest: Manifest, outputs: Vec<(PathBuf, Contents)>) -> Result<Self> {
        Self::prepare_in(manifest, outputs, None)
    }
    fn prepare_in(
        mut manifest: Manifest,
        outputs: Vec<(PathBuf, Contents)>,
        staging: Option<&Path>,
    ) -> Result<Self> {
        let mut pending = Vec::new();
        let mut names = BTreeSet::new();
        for (dest, data) in outputs {
            if !names.insert(dest.clone()) {
                return Err(invalid());
            }
            if let Some(old) = &manifest.superseded {
                if is_video(&dest) {
                    if dest.parent() != old.path.parent()
                        || dest.file_stem() != old.path.file_stem()
                        || !old.same(&old.path)
                        || dest != old.path && dest.try_exists()?
                    {
                        return Err(invalid());
                    }
                } else if dest.try_exists()? {
                    if !reuse_shared(&dest, &dest.symlink_metadata()?, manifest.title_id)? {
                        return Err(invalid());
                    }
                    manifest.old_nfo = Some(Source::inspect(&dest)?);
                }
                pending.push((dest, data));
                continue;
            }
            match fs::symlink_metadata(&dest) {
                Ok(m)
                    if reuse_shared(&dest, &m, manifest.title_id)?
                        || data.matches(&dest, &m)? =>
                {
                    manifest.installed.push(Source::inspect(&dest)?)
                }
                Ok(_) => return Err(invalid()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => pending.push((dest, data)),
                Err(e) => return Err(e.into()),
            }
        }
        let mut staged = Vec::new();
        for (dest, data) in pending {
            // A long playback hold must not introduce unknown files into the
            // movie's removal inventory. Stage beside the folder on its volume.
            let parent = if manifest.superseded.is_some() {
                dest.parent().and_then(Path::parent)
            } else {
                staging.or_else(|| dest.parent())
            };
            let dir = tempfile::Builder::new()
                .prefix(".import-")
                .tempdir_in(parent.ok_or_else(invalid)?)?;
            let path = dir.path().join("part");
            data.stage(&path)?;
            if manifest.superseded.is_some() {
                fs::File::open(&path)?.sync_all()?;
                fs::File::open(dir.path())?.sync_all()?;
            }
            manifest
                .private
                .push((Source::inspect(&path)?, dest.clone()));
            if staging.is_none() {
                let mut expected = Source::inspect(&path)?;
                expected.path = dest.clone();
                manifest.installed.push(expected);
            }
            staged.push((dir, dest));
        }
        Ok(Self { manifest, staged })
    }
    pub fn keep(self) {
        for (dir, _) in self.staged {
            let _ = dir.keep();
        }
    }
    pub fn publish(self) -> Result<Manifest> {
        for (index, (dir, dest)) in self.staged.iter().enumerate() {
            if let Err(e) = fs::hard_link(dir.path().join("part"), dest) {
                for (prior, path) in self.staged[..index].iter().rev() {
                    if Source::inspect(&prior.path().join("part")).is_ok_and(|s| s.same(path)) {
                        let _ = fs::remove_file(path);
                    }
                }
                return Err(e.into());
            }
        }
        Ok(self.manifest)
    }
}
/// Whether the importer recognizes this media extension.
pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| VIDEO_EXTENSIONS.contains(&s.to_ascii_lowercase().as_str()))
}
pub(crate) fn check_companion(path: &Path) -> Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let ext = name
        .trim_end_matches([' ', '.'])
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    if matches!(
        ext.as_deref(),
        Some(
            "exe"
                | "lnk"
                | "scr"
                | "bat"
                | "cmd"
                | "com"
                | "msi"
                | "ps1"
                | "vbs"
                | "js"
                | "hta"
                | "jar"
                | "apk"
                | "rar"
                | "r00"
                | "zip"
                | "7z"
                | "iso"
        )
    ) {
        return Err(Error::NotImportable("suspect companion file".into()));
    }
    Ok(())
}

pub(crate) fn correlation_suffix(name: &str) -> Option<&str> {
    let (key, suffix) = name.strip_prefix("strimi-")?.split_at_checked(32)?;
    key.bytes().all(|c| c.is_ascii_hexdigit()).then_some(suffix)
}

// A downloader can restore the job label in place of an obfuscated filename.
// Strip only the delimited job key. The release still has to match in full.
pub(crate) fn candidate_name(name: &str) -> &str {
    correlation_suffix(name)
        .and_then(|s| s.strip_prefix(|c: char| c.is_whitespace() || c.is_ascii_punctuation()))
        .unwrap_or(name)
}

// Inspect every component below the trusted root, even when a downloader
// gives us a single file inside a sample directory rather than the whole job.
pub(crate) fn parse_video_path(relative: &Path, target: &Target) -> ParsedRelease {
    let mut parts = relative.iter();
    let leaf = parts.next_back().unwrap_or_default().to_string_lossy();
    let mut video = parser::parse_for_target(candidate_name(&leaf), target);
    for (depth, part) in parts.enumerate() {
        let part = part.to_string_lossy();
        let folder = candidate_name(&part);
        // The video must identify itself without borrowing the folder name.
        if depth == 0
            && parser::is_clip_title_folder(folder, target)
            && video_episodes(&video, target).is_ok()
        {
            continue;
        }
        if parser::parse_for_target(folder, target).is_sample {
            video.is_sample = true;
            break;
        }
    }
    video
}

// An individual file in a season download identifies its own episodes.
fn video_episodes(parsed: &ParsedRelease, target: &Target) -> Result<Vec<EpisodeKey>> {
    let mut check;
    let wanted = if let Wanted::Season { season, .. } = &target.wanted {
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
        check = target.clone();
        check.wanted = Wanted::Episode(first);
        &check
    } else {
        target
    };
    Ok(matches_target(parsed, &ProviderIds::default(), wanted)
        .map_err(|_| invalid())?
        .episodes)
}

struct Video {
    path: PathBuf,
    size: u64,
    parsed: ParsedRelease,
}

fn scan(path: &Path, files: &mut Vec<Video>, root: &Path, target: &Target) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_symlink() {
        return Err(Error::UnsafePath(path.display().to_string()));
    }
    path.file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(invalid)?;
    if meta.is_dir() {
        for child in fs::read_dir(path)? {
            scan(&child?.path(), files, root, target)?
        }
    } else {
        check_companion(path)?;
        if meta.is_file() && meta.len() > 0 && is_video(path) {
            let parsed = parse_video_path(path.strip_prefix(root).map_err(|_| invalid())?, target);
            if !parsed.is_sample {
                files.push(Video {
                    path: path.to_owned(),
                    size: meta.len(),
                    parsed,
                });
            }
        }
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
    Ok(prepare(
        roots,
        source_root,
        job,
        target,
        metadata,
        None,
        Preparation::Initial(vec![]),
    )?
    .publish()?
    .result)
}
pub(crate) enum Preparation {
    Initial(Vec<u32>),
    Upgrade(Source),
}
pub(crate) fn prepare(
    roots: &MediaRoots,
    source_root: &Path,
    job: &Path,
    target: &Target,
    metadata: &Sidecars,
    budget: Option<u64>,
    mode: Preparation,
) -> Result<Batch> {
    let require_uhd = matches!(mode, Preparation::Upgrade(_));
    let (earlier, superseded) = match mode {
        Preparation::Initial(earlier) => (earlier, None),
        Preparation::Upgrade(old) if target.wanted == Wanted::Movie => (vec![], Some(old)),
        _ => return Err(invalid()),
    };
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
    scan(job, &mut files, source_root, target)?;
    if let Some(limit) = budget
        && files
            .iter()
            .try_fold(limit, |remaining, file| remaining.checked_sub(file.size))
            .is_none()
    {
        return Err(Error::NotImportable("videos exceed reserved bytes".into()));
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    if files.iter().any(|file| file.size >= 15 * MIB) {
        files.retain(|file| file.size >= 15 * MIB)
    }
    if files.is_empty() || movie && files.len() != 1 {
        return Err(invalid());
    }
    let mut seen = BTreeSet::new();
    let mut work = vec![];
    for Video { path, size, parsed } in files {
        if superseded.is_some()
            && !matches!(
                parsed.resolution,
                parser::Resolution::Uhd2160 | parser::Resolution::Unknown
            )
        {
            return Err(Error::NotImportable("lower resolution movie".into()));
        }
        let keys = video_episodes(&parsed, target)?;
        if let Wanted::Season { episodes, .. } = &target.wanted
            && keys.iter().all(|k| !episodes.contains(&k.1))
        {
            continue;
        }
        crate::media::validate(&path, target, &keys, require_uhd)?;
        if let Some(reason) = name_refusal(&parsed, target) {
            return Err(Error::NotImportable(reason.to_string()));
        }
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
            }
            // Jellyfin MediaBrowser.XbmcMetadata/Savers/EpisodeNfoSaver.cs
            // WriteCustomElements and Parsers/EpisodeNfoParser.cs
            // FetchDataFromXmlNode use episode + episodenumberend. Its Fetch
            // also accepts Kodi fragments but keeps only the first identity.
            // Emit a single XML document with the first ID and combined text.
            let first = keys[0];
            let mut details = metadata.episodes.get(&first).cloned().unwrap_or_default();
            details.title = keys
                .iter()
                .map(|k| {
                    metadata
                        .episodes
                        .get(k)
                        .map(|d| d.title.clone())
                        .unwrap_or_else(|| format!("Episode {}", k.1))
                })
                .collect::<Vec<_>>()
                .join(" / ");
            details.overview = keys
                .iter()
                .filter_map(|k| metadata.episodes.get(k))
                .map(|d| d.overview.as_str())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" / ");
            episode_xml = nfo(
                "episodedetails",
                &details.title,
                &details.ids,
                &details,
                Some(first),
            );
            if keys.len() > 1 {
                if !keys
                    .windows(2)
                    .all(|w| w[0].0 == w[1].0 && w[0].1.checked_add(1) == Some(w[1].1))
                {
                    return Err(invalid());
                }
                let end = keys.last().unwrap().1;
                episode_xml = episode_xml.replace(
                    "</episode>",
                    &format!("</episode><episodenumberend>{end}</episodenumberend>"),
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
    let mut manifest = Manifest {
        superseded,
        verified_uhd: require_uhd,
        title_id: target.ids.tmdb,
        ..Default::default()
    };
    let mut outputs = Vec::new();
    for (src, file, episode_xml) in work {
        directory(file.path.parent().ok_or_else(invalid)?)?;
        manifest.sources.push(Source::inspect(&src)?);
        outputs.push((file.path.clone(), Contents::Video(src)));
        if !episode_xml.is_empty() {
            let path = file.path.with_extension("nfo");
            outputs.push((path.clone(), Contents::Xml(episode_xml)));
            manifest.result.sidecars.push(path);
        }
        manifest.result.files.push(file);
    }
    let tag = if movie { "movie" } else { "tvshow" };
    let sidecar = folder.join(format!("{tag}.nfo"));
    outputs.push((
        sidecar.clone(),
        Contents::Xml(nfo(tag, &target.title, &target.ids, &metadata.title, None)),
    ));
    manifest.result.sidecars.push(sidecar);
    let staging = (!earlier.is_empty()).then_some(roots.staging_dir.as_path());
    manifest.earlier = earlier;
    Batch::prepare_in(manifest, outputs, staging)
}

#[cfg(test)]
#[path = "../tests/support/avi.rs"]
mod avi;

#[cfg(test)]
mod tests {
    use super::*;

    fn check_publication(bytes: &[u8], ext: &str, original: &str, upgrade: bool, accepted: bool) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let roots = MediaRoots {
            movies_dir: dir.join("movies"),
            tv_dir: dir.join("tv"),
            staging_dir: dir.join("stage"),
        };
        let target = Target {
            title: "River".into(),
            year: Some(2020),
            original_language: Some(original.into()),
            wanted: Wanted::Movie,
            ids: Default::default(),
            aliases: vec![],
            country: None,
            is_anime: false,
            profile: Default::default(),
            episode_map: Default::default(),
        };
        let job = dir.join(format!("River.2020.2160p.{ext}"));
        fs::write(&job, bytes).unwrap();
        let metadata = Sidecars::default();
        let folder = roots.movies_dir.join("River (2020)");
        let old = folder.join("River (2020).mp4");
        let nfo = folder.join("movie.nfo");
        let sub = old.with_extension("en.srt");
        let hd = include_bytes!("../tests/data/1920x1080.mp4");
        let result = if upgrade {
            fs::create_dir_all(&folder).unwrap();
            fs::write(&old, hd).unwrap();
            fs::write(&nfo, "<movie/>").unwrap();
            fs::write(&sub, "original subtitle").unwrap();
            let mode = Preparation::Upgrade(Source::inspect(&old).unwrap());
            prepare(&roots, dir, &job, &target, &metadata, None, mode).and_then(|batch| {
                batch.manifest.install_upgrade()?;
                Ok(())
            })
        } else {
            import_completed(&roots, dir, &job, &target, &metadata).map(|_| ())
        };
        let dest = old.with_extension(ext);
        if accepted {
            result.unwrap();
            assert_eq!(fs::read(dest).unwrap(), bytes);
            assert!(!old.exists());
        } else {
            assert!(
                matches!(result, Err(Error::NotImportable(ref reason)) if reason == "missing target language"),
                "{original} {upgrade}: {result:?}"
            );
            assert!(!dest.exists());
            if upgrade {
                assert_eq!(fs::read(old).unwrap(), hd);
                assert_eq!(fs::read(nfo).unwrap(), b"<movie/>");
                assert_eq!(fs::read(sub).unwrap(), b"original subtitle");
            }
        }
    }

    #[test]
    fn avi_info_before_or_after_movie_data_controls_import_and_replacement() {
        for key in [b"IAS1", b"ILNG"] {
            for late in [false, true] {
                let german = avi::movie(key, b"ger\0", late);
                let unknown = avi::movie(key, b"und\0", late);
                for upgrade in [false, true] {
                    check_publication(&german, "avi", "en", upgrade, false);
                    check_publication(&german, "avi", "de", upgrade, true);
                    check_publication(&unknown, "avi", "en", upgrade, true);
                }
            }
        }
    }

    #[test]
    fn preferred_and_new_member_languages_control_import_and_replacement() {
        let mut bytes = include_bytes!("../tests/data/3840x1600-ger-engsub.mkv").to_vec();
        let start = bytes
            .windows(7)
            .position(|w| w == b"\x22\xb5\x9c\x83ger")
            .unwrap()
            + 4;
        for &(tag, original) in crate::languages::PREFERRED.iter().chain(&[
            ("hnm", "zh"),
            ("luh", "zh"),
            ("sjc", "zh"),
            ("cls", "sa"),
            ("vsn", "sa"),
        ]) {
            bytes[start..start + 3].fill(0);
            bytes[start..start + tag.len()].copy_from_slice(tag.as_bytes());
            for upgrade in [false, true] {
                check_publication(&bytes, "mkv", original, upgrade, true);
                check_publication(&bytes, "mkv", "en", upgrade, false);
            }
        }
    }

    #[test]
    fn movie_upgrades_recover_on_either_side_of_publication() {
        for extension in ["mp4", "mkv"] {
            for interrupted in [false, true] {
                let root = tempfile::tempdir().unwrap();
                let dir = root.path().join("River");
                fs::create_dir(&dir).unwrap();
                let old = dir.join(format!("River.{extension}"));
                let dest = dir.join("River.mkv");
                let nfo = dir.join("movie.nfo");
                fs::write(&old, "original").unwrap();
                fs::write(&nfo, "<movie/>").unwrap();
                let batch = Batch::prepare(
                    Manifest {
                        superseded: Some(Source::inspect(&old).unwrap()),
                        ..Default::default()
                    },
                    vec![
                        (dest.clone(), Contents::Xml("upgrade".into())),
                        (nfo.clone(), Contents::Xml("<movie>new</movie>".into())),
                    ],
                )
                .unwrap();
                let text = serde_json::to_string(&batch.manifest).unwrap();
                batch.keep();
                let mut journal: Manifest = serde_json::from_str(&text).unwrap();
                assert_eq!(fs::read(&old).unwrap(), b"original");
                assert!(matches!(
                    journal.install_upgrade(),
                    Err(Error::NotImportable(_))
                ));
                assert_eq!(fs::read(&old).unwrap(), b"original");
                assert_eq!(fs::read(&nfo).unwrap(), b"<movie/>");
                journal.verified_uhd = true;
                if interrupted {
                    let part = &journal.private[0].0.path;
                    if old == dest {
                        fs::rename(part, &dest).unwrap();
                    } else {
                        fs::hard_link(part, &dest).unwrap();
                    }
                }
                journal.install_upgrade().unwrap();
                journal.install_upgrade().unwrap();
                assert_eq!(fs::read(&dest).unwrap(), b"upgrade");
                assert_eq!(fs::read(&nfo).unwrap(), b"<movie>new</movie>");
                assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
                assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
                assert_eq!(dest.metadata().unwrap().nlink(), 1);
            }
        }
    }

    #[test]
    fn only_a_delimited_job_key_is_removed_before_matching() {
        let key = "strimi-428d0481ec2e8c2ea52982e8c1c27f5a";
        for release in [
            "Iron.Man.3.2013.UHD.BluRay.2160p.DD.5.1.HDR.x265-BHDStudio.mp4",
            "Attack.On.Titan.S01E23.1080p.x265-SiQ.mkv",
            "Other.Movie.2013.mp4",
        ] {
            for separator in [" ", ".", "_", "-"] {
                let name = format!("{key}{separator}{release}");
                assert_eq!(parser::parse(candidate_name(&name)), parser::parse(release));
            }
        }
        for name in [
            format!("{key}0 Movie.mp4"),
            format!("{key}Movie.mp4"),
            format!("{} Movie.mp4", &key[..38]),
            format!("{}g Movie.mp4", &key[..38]),
            format!("other {key} Movie.mp4"),
            format!("{}é Movie.mp4", &key[..38]),
        ] {
            assert_eq!(candidate_name(&name), name);
        }
    }

    #[test]
    fn a_late_collision_rolls_back_only_new_writes() {
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join("existing.nfo");
        let first = dir.path().join("first.nfo");
        let last = dir.path().join("last.nfo");
        fs::write(&existing, "shared").unwrap();
        let batch = Batch::prepare(
            Manifest::default(),
            vec![
                (existing.clone(), Contents::Xml("shared".into())),
                (first.clone(), Contents::Xml("first".into())),
                (last.clone(), Contents::Xml("last".into())),
            ],
        )
        .unwrap();
        fs::write(&last, "someone else").unwrap();
        assert!(batch.publish().is_err());
        assert!(!first.exists());
        assert_eq!(fs::read(existing).unwrap(), b"shared");
        assert_eq!(fs::read(last).unwrap(), b"someone else");
    }

    #[test]
    fn recovering_a_half_published_batch_leaves_no_private_hardlinks() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.nfo");
        let last = dir.path().join("last.nfo");
        let batch = Batch::prepare(
            Manifest::default(),
            vec![
                (first.clone(), Contents::Xml("first".into())),
                (last.clone(), Contents::Xml("last".into())),
            ],
        )
        .unwrap();
        let journal = serde_json::to_string(&batch.manifest).unwrap();
        fs::hard_link(batch.staged[0].0.path().join("part"), &first).unwrap();
        for (private, _) in batch.staged {
            let _ = private.keep();
        }
        let recovered: Manifest = serde_json::from_str(&journal).unwrap();
        recovered.recover_publication().unwrap();
        recovered.recover_publication().unwrap();
        assert_eq!(first.metadata().unwrap().nlink(), 1);
        assert_eq!(fs::read(last).unwrap(), b"last");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
