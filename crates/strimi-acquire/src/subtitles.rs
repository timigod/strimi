//! Sidecar lookup. Only search for languages that are still missing.
//! A service key is never forwarded to a signed download address.
use crate::{
    Error, Result,
    config::SubtitleConfig,
    http,
    importer::{Source, atomic_write},
    types::{BoxFuture, EpisodeKey, ProviderIds, Secret, ServiceUrl},
};
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const OPEN: &str = "OpenSubtitles";
const ANIME: &str = "AnimeTosho";
const BLOCK: usize = 65536;

/// The length plus the first and last 64 KiB as little endian words, modulo 2^64.
pub fn compute_opensubtitles_hash(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    if size < 2 * BLOCK as u64 {
        return Err(Error::NotImportable("too small for a media hash".into()));
    }
    let mut buf = vec![0; BLOCK];
    let mut sum = size;
    for start in [0, size - BLOCK as u64] {
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut buf)?;
        for word in buf.as_chunks::<8>().0 {
            sum = sum.wrapping_add(u64::from_le_bytes(*word));
        }
    }
    Ok(format!("{sum:016x}"))
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SubtitleMetadata {
    /// Full span of the file. For more than one episode only a verified
    /// whole-file match is sufficient. Older single-episode requests omit it.
    pub episodes: Vec<EpisodeKey>,
    pub ids: ProviderIds,
    pub episode: Option<EpisodeKey>,
    pub hash: Option<String>,
    /// A verified episode id for the public anime feed.
    pub anidb_episode_id: Option<u64>,
    pub release: String,
}
#[derive(Debug, Clone)]
pub struct Subtitle {
    pub file_id: u64,
    pub filename: String,
    pub score: u64,
}
pub trait SubtitleProvider: Sync {
    fn search<'a>(
        &'a self,
        meta: &'a SubtitleMetadata,
        lang: &'a str,
    ) -> BoxFuture<'a, Result<Vec<Subtitle>>>;
    fn download<'a>(&'a self, file: &'a Subtitle) -> BoxFuture<'a, Result<Vec<u8>>>;
}

pub struct OpenSubtitlesClient {
    http: Client,
    url: ServiceUrl,
    key: Secret,
}
impl OpenSubtitlesClient {
    pub fn new(url: ServiceUrl, key: Secret) -> Result<Self> {
        if !url.is_private() {
            return Err(Error::Config("subtitle service requires HTTPS".into()));
        }
        Ok(Self {
            http: http::client()?,
            url,
            key,
        })
    }
    async fn lookup(&self, m: &SubtitleMetadata, lang: &str) -> Result<Vec<Subtitle>> {
        let mut url = self.url.join(&["subtitles"]);
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("languages", lang);
            if let Some(hash) = &m.hash {
                q.append_pair("moviehash", hash);
            }
            let episode = m.episode.is_some();
            if let Some(id) = m.ids.tmdb {
                q.append_pair(
                    if episode { "parent_tmdb_id" } else { "tmdb_id" },
                    &id.to_string(),
                );
            }
            if let Some(id) = m.ids.imdb_number() {
                q.append_pair(
                    if episode { "parent_imdb_id" } else { "imdb_id" },
                    &id.to_string(),
                );
            }
            if let Some((sn, ep)) = m.episode {
                q.append_pair("season_number", &sn.to_string())
                    .append_pair("episode_number", &ep.to_string());
            }
        }
        if m.hash.is_none() && m.ids.tmdb.is_none() && m.ids.imdb_number().is_none() {
            return Ok(vec![]);
        }
        let data: Value = http::json(
            OPEN,
            self.http.get(url).header("Api-Key", self.key.expose()),
        )
        .await?;
        let mut result = vec![];
        for row in rows(&data["data"]) {
            let a = &row["attributes"];
            if a["language"] != lang || a["foreign_parts_only"] == true {
                continue;
            }
            let details = &a["feature_details"];
            if let Some((sn, ep)) = m.episode
                && (details["season_number"]
                    .as_u64()
                    .is_some_and(|v| v != u64::from(sn))
                    || details["episode_number"]
                        .as_u64()
                        .is_some_and(|v| v != u64::from(ep)))
            {
                continue;
            }
            let id = if m.episode.is_some() {
                "parent_tmdb_id"
            } else {
                "tmdb_id"
            };
            if let Some(known) = m.ids.tmdb
                && details[id].as_i64().is_some_and(|v| v != known)
            {
                continue;
            }
            let hash_match = m.hash.is_some() && a["moviehash_match"] == true;
            let identified = m.ids.tmdb.is_some_and(|v| details[id].as_i64() == Some(v))
                || m.ids.imdb_number().is_some_and(|v| {
                    details[if m.episode.is_some() {
                        "parent_imdb_id"
                    } else {
                        "imdb_id"
                    }]
                    .as_u64()
                        == Some(v)
                });
            let episode_match = m.episode.is_none_or(|(s, e)| {
                details["season_number"] == s && details["episode_number"] == e
            });
            if !hash_match && (!identified || !episode_match || m.episodes.len() > 1) {
                continue;
            }
            let score = u64::from(hash_match) * 1_000_000_000
                + u64::from(!m.release.is_empty() && a["release"] == m.release) * 100_000_000
                + a["download_count"]
                    .as_u64()
                    .unwrap_or_default()
                    .min(99_999_999);
            let files = rows(&a["files"]);
            if files.len() != 1 {
                continue;
            }
            for f in files {
                if let Some(file_id) = f["file_id"].as_u64() {
                    result.push(Subtitle {
                        file_id,
                        filename: f["file_name"].as_str().unwrap_or("subtitle.srt").into(),
                        score,
                    })
                }
            }
        }
        Ok(result)
    }
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
impl SubtitleProvider for OpenSubtitlesClient {
    fn search<'a>(
        &'a self,
        m: &'a SubtitleMetadata,
        lang: &'a str,
    ) -> BoxFuture<'a, Result<Vec<Subtitle>>> {
        Box::pin(self.lookup(m, lang))
    }
    fn download<'a>(&'a self, file: &'a Subtitle) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let data: Value = http::json(
                OPEN,
                self.http
                    .post(self.url.join(&["download"]))
                    .header("Api-Key", self.key.expose())
                    .json(&json!({"file_id":file.file_id,"sub_format":"srt"})),
            )
            .await?;
            let link: ServiceUrl = data["link"]
                .as_str()
                .ok_or_else(|| Error::unexpected(OPEN, "no link"))?
                .parse()?;
            if link.url().scheme() != "https" && link.url().origin() != self.url.url().origin() {
                return Err(Error::refused(OPEN, "insecure link"));
            }
            http::bytes(
                OPEN,
                http::send(OPEN, self.http.get(link.url().clone())).await?,
            )
            .await
        })
    }
}

pub struct AnimeToshoClient {
    http: Client,
    feed: ServiceUrl,
    storage: ServiceUrl,
}
impl AnimeToshoClient {
    pub fn new(feed: ServiceUrl, storage: ServiceUrl) -> Result<Self> {
        if !feed.is_private() || !storage.is_private() {
            return Err(Error::Config("subtitle service requires HTTPS".into()));
        }
        Ok(Self {
            http: http::client()?,
            feed,
            storage,
        })
    }
    async fn lookup(&self, m: &SubtitleMetadata, lang: &str) -> Result<Vec<Subtitle>> {
        if m.episodes.len() > 1 {
            return Ok(vec![]);
        }
        let Some(eid) = m.anidb_episode_id else {
            return Ok(vec![]);
        };
        let data: Value = http::json(
            ANIME,
            self.http
                .get(self.feed.url().clone())
                .query(&[("eid", eid)]),
        )
        .await?;
        let mut result = vec![];
        for entry in rows(&data).iter().take(8) {
            if entry["anidb_eid"].as_u64().is_some_and(|v| v != eid) {
                continue;
            }
            let exact = !m.release.is_empty() && entry["title"] == m.release;
            let mut files = rows(&entry["files"]).to_vec();
            if files.is_empty()
                && let Some(id) = entry["id"].as_u64()
            {
                let details: Value = http::json(
                    ANIME,
                    self.http
                        .get(self.feed.url().clone())
                        .query(&[("show", "torrent"), ("id", &id.to_string())]),
                )
                .await?;
                files = rows(&details["files"]).to_vec();
            }
            let single = files.len() == 1 && entry["anidb_eid"] == eid;
            for file in files {
                if file["anidb_eid"].as_u64().map_or(!single, |v| v != eid) {
                    continue;
                }
                for a in rows(&file["attachments"]) {
                    let (Some(file_id), Some(name)) = (
                        a["id"].as_u64(),
                        a["filename"].as_str().or_else(|| a["name"].as_str()),
                    ) else {
                        continue;
                    };
                    let name_lower = name.to_ascii_lowercase();
                    if !name_lower.ends_with(".ass") && !name_lower.ends_with(".srt") {
                        continue;
                    }
                    let language = a["language"]
                        .as_str()
                        .or_else(|| a["info"]["lang"].as_str())
                        .unwrap_or_default();
                    let codes = match lang {
                        "en" => &["eng", "english"][..],
                        "ja" => &["jpn", "japanese"],
                        "fr" => &["fre", "fra"],
                        "es" => &["spa"],
                        "de" => &["ger", "deu"],
                        _ => &[],
                    };
                    let matches = |s: &str| s == lang || codes.contains(&s);
                    if !matches(language)
                        && !(language.is_empty()
                            && name_lower.split(|c: char| !c.is_alphabetic()).any(matches))
                    {
                        continue;
                    }
                    let score =
                        1 + u64::from(exact) * 100 + u64::from(name_lower.ends_with(".ass")) * 10;
                    result.push(Subtitle {
                        file_id,
                        filename: name.into(),
                        score,
                    });
                }
            }
        }
        Ok(result)
    }
}
impl SubtitleProvider for AnimeToshoClient {
    fn search<'a>(
        &'a self,
        m: &'a SubtitleMetadata,
        lang: &'a str,
    ) -> BoxFuture<'a, Result<Vec<Subtitle>>> {
        Box::pin(self.lookup(m, lang))
    }
    fn download<'a>(&'a self, file: &'a Subtitle) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let url = self.storage.join(&[
                "attach",
                &format!("{:08x}", file.file_id),
                &format!("{}.xz", file.filename),
            ]);
            let data = http::bytes(ANIME, http::send(ANIME, self.http.get(url)).await?).await?;
            if !data.starts_with(b"\xfd7zXZ\0") {
                return Ok(data);
            }
            // Bound both the dictionary and expanded bytes, including malformed streams.
            let mut output = Vec::new();
            let reader = lzma_rust2::XzReader::new_mem_limit(data.as_slice(), false, 64 * 1024);
            const MAX: u64 = 16 * 1024 * 1024;
            reader
                .take(MAX + 1)
                .read_to_end(&mut output)
                .map_err(|_| Error::unexpected(ANIME, "invalid compressed attachment"))?;
            if output.len() as u64 > MAX {
                return Err(Error::unexpected(ANIME, "attachment too large"));
            }
            Ok(output)
        })
    }
}

fn timestamp(value: &str, kind: &str) -> Option<u64> {
    let (time, fraction) = value
        .trim()
        .split_once(if kind == "srt" { ',' } else { '.' })?;
    let num = |s: &str, n: usize| {
        (s.len() == n && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u64>().ok())
            .flatten()
    };
    let ms = if kind == "ass" {
        num(fraction, 2)? * 10
    } else {
        num(fraction, 3)?
    };
    let mut clock = time.rsplit(':');
    let sec = num(clock.next()?, 2)?;
    let min = num(clock.next()?, 2)?;
    let hour = match clock.next() {
        None if kind == "vtt" => 0,
        Some(h) if kind == "ass" && h.len() == 1 => num(h, 1)?,
        Some(h) => num(h, 2)?,
        _ => return None,
    };
    (clock.next().is_none() && min < 60 && sec < 60)
        .then_some(((hour * 60 + min) * 60 + sec) * 1000 + ms)
}
fn format_of(bytes: &[u8]) -> Result<&'static str> {
    let bad = || Error::unexpected("subtitles", "expected timed text");
    let text = std::str::from_utf8(bytes)
        .map_err(|_| bad())?
        .trim_start_matches('\u{feff}')
        .trim();
    if text.contains('\0') || text.starts_with('<') || text.to_ascii_lowercase().contains("<html") {
        return Err(bad());
    }
    let kind = if text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().next())
        == Some("WEBVTT")
    {
        "vtt"
    } else {
        "srt"
    };
    let timed = |a: &str, b: &str, k: &str| matches!((timestamp(a,k),timestamp(b,k)),(Some(start),Some(end)) if end>start);
    let mut events = false;
    let mut lines = text.lines().map(str::trim).peekable();
    while let Some(line) = lines.next() {
        if line.starts_with('[') {
            events = line.eq_ignore_ascii_case("[events]")
        }
        if events
            && let Some((key, data)) = line.split_once(':')
            && key.eq_ignore_ascii_case("Dialogue")
        {
            let parts = data.splitn(10, ',').collect::<Vec<_>>();
            if parts.len() == 10 && timed(parts[1], parts[2], "ass") && !parts[9].trim().is_empty()
            {
                return Ok("ass");
            }
        }
        if let Some((a, b)) = line.split_once("-->") {
            let end = if kind == "vtt" {
                b.split_whitespace().next().unwrap_or_default()
            } else {
                b
            };
            if timed(a, end, kind)
                && lines
                    .peek()
                    .is_some_and(|l| !l.is_empty() && !l.contains("-->"))
            {
                return Ok(kind);
            }
        }
    }
    Err(bad())
}
pub(crate) fn present(video: &Path, lang: &str) -> bool {
    ["ass", "srt", "vtt", "ssa"].iter().any(|ext| {
        let path = video.with_extension(format!("{lang}.{ext}"));
        path.symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 16 * 1024 * 1024)
            && std::fs::read(path)
                .ok()
                .and_then(|v| format_of(&v).ok())
                .is_some_and(|k| k == *ext || (k == "ass" && *ext == "ssa"))
    })
}

pub(crate) fn retire(video: &Path, lang: &str, installed: Option<String>) -> Result<()> {
    if lang.len() != 2 || !lang.bytes().all(|b| b.is_ascii_lowercase()) {
        return Ok(());
    }
    let paths = ["ass", "srt", "vtt"].map(|ext| video.with_extension(format!("{lang}.{ext}")));
    if let Some(receipt) = installed {
        let file: Option<Source> = serde_json::from_str(&receipt)
            .map_err(|_| Error::Internal("invalid subtitle receipt".into()))?;
        if let Some(file) = file
            && paths.contains(&file.path)
        {
            file.retire()?;
        }
    } else {
        // Older ready rows recorded only the language. Leave ambiguous sets alone.
        let mut files = paths.iter().filter_map(|path| Source::inspect(path).ok());
        if let Some(file) = files.next()
            && files.next().is_none()
        {
            file.retire()?;
        }
    }
    Ok(())
}

#[test]
fn needs_timed_dialogue() {
    for bad in [
        "Status: waiting --> retry",
        "[Events]\nDialogue: error",
        "00:70:01,000 --> 00:80:01,000\nhello",
        "01:01:01,000 --> 01:01:00,000\nno",
        "00:00:01,000 --> 00:00:02,000",
    ] {
        assert!(format_of(bad.as_bytes()).is_err());
    }
    assert_eq!(
        format_of(b"WEBVTT\n\n00:01.000 --> 00:02.000\nHi").unwrap(),
        "vtt"
    );
}

/// Returns newly installed files. Provider failures do not hide another
/// provider's answer. Existing subtitles are never requested a second time.
pub async fn ensure_subtitles(
    video: &Path,
    metadata: &SubtitleMetadata,
    cfg: &SubtitleConfig,
) -> Result<Vec<PathBuf>> {
    let mut providers: Vec<Box<dyn SubtitleProvider + Send>> = vec![];
    if cfg.animetosho_enabled && metadata.anidb_episode_id.is_some() {
        let (Some(feed), Some(storage)) = (&cfg.animetosho_feed_url, &cfg.animetosho_storage_url)
        else {
            return Err(Error::Config("missing subtitle addresses".into()));
        };
        providers.push(Box::new(AnimeToshoClient::new(
            feed.clone(),
            storage.clone(),
        )?));
    }
    if let Some(key) = &cfg.opensubtitles_api_key {
        providers.push(Box::new(OpenSubtitlesClient::new(
            cfg.opensubtitles_url.clone(),
            key.clone(),
        )?))
    }
    let mut meta = metadata.clone();
    let mut written = vec![];
    let mut last_failure = None;
    for lang in &cfg.languages {
        if lang.len() != 2 || !lang.bytes().all(|b| b.is_ascii_lowercase()) {
            return Err(Error::Config("invalid language".into()));
        }
        if providers.is_empty() || present(video, lang) {
            continue;
        }
        if meta.hash.is_none() {
            meta.hash = compute_opensubtitles_hash(video).ok()
        }
        let mut failure = None;
        'provider: for provider in &providers {
            let mut matches = match provider.search(&meta, lang).await {
                Ok(rows) => rows,
                Err(err) => {
                    failure = Some(err);
                    continue;
                }
            };
            matches.sort_by_key(|s| std::cmp::Reverse(s.score));
            for file in matches.iter().take(3) {
                let data = match provider.download(file).await {
                    Ok(data) => data,
                    Err(err) => {
                        failure = Some(err);
                        continue;
                    }
                };
                let ext = match format_of(&data) {
                    Ok(ext) => ext,
                    Err(err) => {
                        failure = Some(err);
                        continue;
                    }
                };
                let dest = video.with_extension(format!("{lang}.{ext}"));
                if let Err(e) = atomic_write(&dest, &data) {
                    failure = Some(e);
                    continue;
                }
                written.push(dest);
                failure = None;
                break 'provider;
            }
        }
        if let Some(err) = failure {
            last_failure = Some(err);
        }
    }
    last_failure.map_or(Ok(written), Err)
}
