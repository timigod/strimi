//! What the owner of a server sets up. Every part except the folders is optional.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::{
    error::{Error, Result},
    types::{DAY, Secret, ServiceUrl},
};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcquireConfig {
    pub roots: MediaRoots,
    #[serde(default)]
    pub feeds: Vec<FeedConfig>,
    #[serde(default)]
    pub sabnzbd: Option<SabnzbdConfig>,
    #[serde(default)]
    pub debrid: Option<DebridConfig>,
    #[serde(default)]
    pub subtitles: SubtitleConfig,
    #[serde(default)]
    pub retention: RetentionConfig,
}

/// Hard links need the staging folder and the library on one file system.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaRoots {
    pub movies_dir: PathBuf,
    pub tv_dir: PathBuf,
    pub staging_dir: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FeedProtocol {
    Newznab,
    Torznab,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeedConfig {
    /// Short and stable. Transfers and the blocklist refer to it.
    pub id: String,
    pub name: String,
    pub protocol: FeedProtocol,
    /// The address of the API, up to and including `/api`.
    pub url: ServiceUrl,
    #[serde(default)]
    pub api_key: Secret,
    /// A smaller number wins between two releases that are otherwise equal.
    #[serde(default = "defaults::feed_priority")]
    pub priority: u32,
    #[serde(default = "defaults::yes")]
    pub enabled: bool,
    /// Leave this empty to search films under 2000 and shows under 5000.
    #[serde(default)]
    pub categories: Vec<u32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SabnzbdConfig {
    pub url: ServiceUrl,
    pub api_key: Secret,
    #[serde(default = "defaults::movie_category")]
    pub movie_category: String,
    #[serde(default = "defaults::tv_category")]
    pub tv_category: String,
    /// Its folder for finished downloads, as this program sees it.
    pub complete_dir: PathBuf,
    /// The limit while nobody watches.
    #[serde(default = "defaults::idle_speed")]
    pub idle_speed_mbps: u32,
    /// The limit while somebody watches.
    #[serde(default = "defaults::streaming_speed")]
    pub streaming_speed_mbps: u32,
    /// Large packs wait while less than this is free.
    #[serde(default = "defaults::min_free")]
    pub min_free_gib: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DebridProvider {
    TorBox,
}

/// A cloud service does the transfer. This server only ever talks HTTPS to it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DebridConfig {
    pub provider: DebridProvider,
    /// The address of the API, up to and including `/v1/api`.
    pub url: ServiceUrl,
    pub api_key: Secret,
    pub download_dir: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SubtitleConfig {
    pub opensubtitles_api_key: Option<Secret>,
    pub opensubtitles_url: ServiceUrl,
    pub animetosho_enabled: bool,
    /// The JSON feed. There is no address here until the owner gives one.
    pub animetosho_feed_url: Option<ServiceUrl>,
    /// Where extracted attachments are kept.
    pub animetosho_storage_url: Option<ServiceUrl>,
    /// Two letters each, best first.
    pub languages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RetentionConfig {
    /// Above this part of the disk, files are removed.
    pub high_pct: f64,
    /// Until this part is left.
    pub low_pct: f64,
    pub prefetch_max_used_pct: f64,
    /// How much of a season somebody has to finish before the next one is fetched.
    pub prefetch_progress_pct: f64,
    pub later_season_grace_days: u32,
    pub unstarted_grace_days: u32,
    pub finished_tv_grace_days: u32,
    pub finished_movie_grace_days: u32,
    /// Without this, a plan is made and written down but nothing is removed.
    pub execute: bool,
}

mod defaults {
    pub fn yes() -> bool {
        true
    }
    pub fn feed_priority() -> u32 {
        25
    }
    pub fn movie_category() -> String {
        "movies".into()
    }
    pub fn tv_category() -> String {
        "tv".into()
    }
    pub fn idle_speed() -> u32 {
        50
    }
    pub fn streaming_speed() -> u32 {
        35
    }
    pub fn min_free() -> u64 {
        super::MIN_FREE_GIB
    }
}

/// Used when no download client says otherwise.
pub const MIN_FREE_GIB: u64 = 150;

impl Default for SubtitleConfig {
    fn default() -> Self {
        Self {
            opensubtitles_api_key: None,
            opensubtitles_url: "https://api.opensubtitles.com/api/v1"
                .parse()
                .expect("a valid address"),
            animetosho_enabled: false,
            animetosho_feed_url: None,
            animetosho_storage_url: None,
            languages: vec!["en".into()],
        }
    }
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            high_pct: 0.80,
            low_pct: 0.70,
            prefetch_max_used_pct: 0.78,
            prefetch_progress_pct: 0.60,
            later_season_grace_days: 2,
            unstarted_grace_days: 10,
            finished_tv_grace_days: 7,
            finished_movie_grace_days: 14,
            execute: false,
        }
    }
}

impl RetentionConfig {
    pub(crate) fn later_season_grace(&self) -> i64 {
        i64::from(self.later_season_grace_days) * DAY
    }
    pub(crate) fn unstarted_grace(&self) -> i64 {
        i64::from(self.unstarted_grace_days) * DAY
    }
    pub(crate) fn finished_tv_grace(&self) -> i64 {
        i64::from(self.finished_tv_grace_days) * DAY
    }
    pub(crate) fn finished_movie_grace(&self) -> i64 {
        i64::from(self.finished_movie_grace_days) * DAY
    }

    pub fn validate(&self) -> Result<()> {
        let part = |value: f64| (0.0..=1.0).contains(&value);
        if !(part(self.high_pct) && part(self.low_pct) && self.low_pct < self.high_pct) {
            return Err(Error::Config(
                "retention.low_pct must be less than retention.high_pct, both between 0 and 1"
                    .into(),
            ));
        }
        if !(part(self.prefetch_max_used_pct) && part(self.prefetch_progress_pct)) {
            return Err(Error::Config(
                "retention.prefetch_max_used_pct and retention.prefetch_progress_pct must be between 0 and 1".into(),
            ));
        }
        Ok(())
    }
}

fn field_error(path: &str, error: &serde_json::Error) -> Error {
    let position = format!("line {}, column {}", error.line(), error.column());
    let mut field = path.trim_matches('.').to_owned();
    // Missing and duplicate keys are reported at the enclosing object.
    let message = error.to_string();
    for kind in ["missing", "duplicate"] {
        if let Some((key, _)) = message
            .strip_prefix(&format!("{kind} field `"))
            .and_then(|rest| rest.split_once('`'))
            && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            if !field.is_empty() {
                field.push('.');
            }
            field.push_str(key);
            return Error::Config(format!("{kind} field {field} ({position})"));
        }
    }
    if field.is_empty()
        || !field
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.[]".contains(&b))
    {
        return Error::Config(format!("invalid JSON at {position}"));
    }
    if message.starts_with("unknown field `") {
        return Error::Config(format!("unknown field {field} ({position})"));
    }
    Error::Config(format!("check {field} at {position}"))
}

impl AcquireConfig {
    pub fn from_json(text: &str) -> Result<Self> {
        // Report field paths and positions only. Decoder messages can contain
        // the entire submitted value, including credentials.
        let mut decoder = serde_json::Deserializer::from_str(text);
        let config: Self = serde_path_to_error::deserialize(&mut decoder)
            .map_err(|err| field_error(&err.path().to_string(), err.inner()))?;
        decoder.end().map_err(|err| field_error("", &err))?;
        config.validate()?;
        Ok(config)
    }

    pub fn min_free_gib(&self) -> u64 {
        self.sabnzbd
            .as_ref()
            .map_or(MIN_FREE_GIB, |sabnzbd| sabnzbd.min_free_gib)
    }

    pub fn validate(&self) -> Result<()> {
        self.roots.validate()?;
        self.retention.validate()?;
        let mut seen = HashSet::new();
        for (index, feed) in self.feeds.iter().enumerate() {
            if feed.id.trim().is_empty() || !seen.insert(feed.id.as_str()) {
                return Err(Error::Config(format!(
                    "feeds[{index}].id must be nonempty and unique"
                )));
            }
            web_address(&feed.url, &format!("feeds[{index}].url"))?;
        }
        if let Some(sabnzbd) = &self.sabnzbd {
            web_address(&sabnzbd.url, "sabnzbd.url")?;
            absolute(&sabnzbd.complete_dir, "sabnzbd.complete_dir")?;
            if sabnzbd.idle_speed_mbps == 0 || sabnzbd.streaming_speed_mbps == 0 {
                return Err(Error::Config(
                    "sabnzbd.idle_speed_mbps and sabnzbd.streaming_speed_mbps must be positive"
                        .into(),
                ));
            }
        }
        if let Some(debrid) = &self.debrid {
            absolute(&debrid.download_dir, "debrid.download_dir")?;
            if !debrid.url.is_private() {
                return Err(Error::Config("debrid.url requires HTTPS".into()));
            }
        }
        let subtitles = &self.subtitles;
        if subtitles.opensubtitles_api_key.is_some() && !subtitles.opensubtitles_url.is_private() {
            return Err(Error::Config(
                "subtitles.opensubtitles_url requires HTTPS".into(),
            ));
        }
        for (name, root) in [
            (
                "sabnzbd.complete_dir",
                self.sabnzbd.as_ref().map(|v| &v.complete_dir),
            ),
            (
                "debrid.download_dir",
                self.debrid.as_ref().map(|v| &v.download_dir),
            ),
        ] {
            if let Some(root) = root {
                for (other, library) in self.roots.library_dirs() {
                    separate(name, root, other, library)?;
                }
            }
        }
        if subtitles.animetosho_enabled
            && (subtitles.animetosho_feed_url.is_none()
                || subtitles.animetosho_storage_url.is_none())
        {
            return Err(Error::Config(
                "set both subtitles.animetosho_feed_url and subtitles.animetosho_storage_url"
                    .into(),
            ));
        }
        for (index, language) in subtitles.languages.iter().enumerate() {
            if language.len() != 2 || !language.bytes().all(|byte| byte.is_ascii_lowercase()) {
                return Err(Error::Config(format!(
                    "subtitles.languages[{index}] must have two lowercase letters"
                )));
            }
        }
        Ok(())
    }
}

impl MediaRoots {
    fn library_dirs(&self) -> [(&'static str, &Path); 2] {
        [
            ("roots.movies_dir", &self.movies_dir),
            ("roots.tv_dir", &self.tv_dir),
        ]
    }

    pub fn validate(&self) -> Result<()> {
        let [movies, tv] = self.library_dirs();
        let roots = [
            movies,
            tv,
            ("roots.staging_dir", self.staging_dir.as_path()),
        ];
        for (index, (name, root)) in roots.into_iter().enumerate() {
            absolute(root, name)?;
            for &(other, path) in &roots[index + 1..] {
                separate(name, root, other, path)?;
            }
        }
        Ok(())
    }
}

fn separate(name: &str, path: &Path, other: &str, folder: &Path) -> Result<()> {
    if path.starts_with(folder) || folder.starts_with(path) {
        return Err(Error::Config(format!(
            "{name} and {other} must not overlap"
        )));
    }
    Ok(())
}

fn absolute(path: &Path, field: &str) -> Result<()> {
    let climbs = path
        .components()
        .any(|part| matches!(part, std::path::Component::ParentDir));
    // A root of `/` would make every path on the machine look like media.
    if !path.is_absolute() || climbs || path.parent().is_none() {
        return Err(Error::Config(format!(
            "{field} must be an absolute folder path below the filesystem root, without .."
        )));
    }
    Ok(())
}

fn web_address(address: &ServiceUrl, name: &str) -> Result<()> {
    let url = address.url();
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(Error::Config(format!("{name} needs an http address")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"{
        "roots": { "movies_dir": "/media/movies", "tv_dir": "/media/tv", "staging_dir": "/media/staging" },
        "feeds": [{ "id": "one", "name": "One", "protocol": "newznab",
                    "url": "https://feed.example/api", "api_key": "feed-secret" }],
        "sabnzbd": { "url": "http://sab.example:8080", "api_key": "sab-secret", "complete_dir": "/media/done" },
        "debrid": { "provider": "torbox", "url": "https://cloud.example/v1/api",
                    "api_key": "cloud-secret", "download_dir": "/media/staging/cloud" },
        "subtitles": { "opensubtitles_api_key": "words-secret", "languages": ["en", "de"] }
    }"#;

    #[test]
    fn a_short_file_gets_the_documented_defaults() {
        let config = AcquireConfig::from_json(FULL).unwrap();
        let sabnzbd = config.sabnzbd.as_ref().unwrap();
        assert_eq!(
            (
                sabnzbd.idle_speed_mbps,
                sabnzbd.streaming_speed_mbps,
                sabnzbd.min_free_gib
            ),
            (50, 35, 150)
        );
        assert_eq!(config.retention, RetentionConfig::default());
        assert!(!config.retention.execute, "removal is off until asked for");
        assert!(config.feeds[0].enabled);
    }

    #[test]
    fn no_secret_survives_printing() {
        let printed = format!("{:?}", AcquireConfig::from_json(FULL).unwrap());
        assert!(!printed.contains("secret"), "{printed}");
    }

    #[test]
    fn a_broken_file_does_not_quote_itself() {
        let error = AcquireConfig::from_json(&FULL.replace("\"newznab\"", "\"feed-secret\""));
        assert!(!error.unwrap_err().to_string().contains("secret"));
    }

    #[test]
    fn mistakes_are_refused() {
        let refused = |from: &str, to: &str| {
            assert!(FULL.contains(from), "{from}");
            AcquireConfig::from_json(&FULL.replace(from, to)).is_err()
        };
        assert!(refused("/media/tv\"", "/media/movies/tv\""));
        assert!(refused("/media/movies", "media/movies"));
        assert!(refused("/media/movies", "/"));
        assert!(refused("/media/movies", "/media/../movies"));
        assert!(refused("https://cloud.example", "http://cloud.example"));
        assert!(refused("https://feed.example", "ftp://feed.example"));
        assert!(refused("\"de\"", "\"German\""));
        assert!(refused("\"id\": \"one\"", "\"id\": \"\""));
        assert!(refused(
            "\"languages\"",
            "\"animetosho_enabled\": true, \"languages\""
        ));
        let upside_down = RetentionConfig {
            low_pct: 0.9,
            ..RetentionConfig::default()
        };
        assert!(upside_down.validate().is_err());
    }
}
