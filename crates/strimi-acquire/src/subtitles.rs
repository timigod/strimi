//! Sidecar lookup. Only search for languages that are still missing.
//! A service key is never forwarded to a signed download address.
use crate::{
    Error, Result,
    config::SubtitleConfig,
    http,
    importer::atomic_write,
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

#[derive(Debug, Clone, Default)]
pub struct SubtitleMetadata {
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
            let score = u64::from(a["moviehash_match"] == true) * 1_000_000_000
                + u64::from(!m.release.is_empty() && a["release"] == m.release) * 100_000_000
                + a["download_count"]
                    .as_u64()
                    .unwrap_or_default()
                    .min(99_999_999);
            for f in rows(&a["files"]) {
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
            for file in files {
                if file["anidb_eid"].as_u64().is_some_and(|v| v != eid) {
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

fn format_of(bytes: &[u8]) -> Result<&'static str> {
    let text = std::str::from_utf8(bytes)
        .unwrap_or_default()
        .trim_start_matches('\u{feff}')
        .trim()
        .to_ascii_lowercase();
    if !text.is_empty()
        && !text.contains('\0')
        && !text.starts_with('<')
        && !text.contains("<html")
        && !text.contains("<!doctype")
    {
        if text.contains("[events]") && text.contains("dialogue:") {
            return Ok("ass");
        }
        if text.lines().any(|l| l.contains("-->") && l.contains(':')) {
            return Ok("srt");
        }
    }
    Err(Error::unexpected("subtitles", "expected timed text"))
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
    for lang in &cfg.languages {
        if lang.len() != 2 || !lang.bytes().all(|b| b.is_ascii_lowercase()) {
            return Err(Error::Config("invalid language".into()));
        }
        if providers.is_empty()
            || ["ass", "srt", "vtt", "ssa"].iter().any(|ext| {
                video
                    .with_extension(format!("{lang}.{ext}"))
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() > 0)
            })
        {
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
                atomic_write(&dest, &data)?;
                written.push(dest);
                failure = None;
                break 'provider;
            }
        }
        if let Some(err) = failure {
            return Err(err);
        }
    }
    Ok(written)
}
