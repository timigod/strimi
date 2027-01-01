//! Searches Newznab and Torznab feeds, which share one RSS dialect.
//!
//! A feed that fails rests for a while, and the others answer without it.

use std::sync::{Arc, Mutex, PoisonError};

use jiff::fmt::rfc2822;
use percent_encoding::percent_decode_str;
use reqwest::{Client, StatusCode, header::HeaderMap};
use roxmltree::{Document, Node};
use sha2::{Digest, Sha256};
use tokio::task::JoinSet;
use url::Url;

use crate::{
    config::{FeedConfig, FeedProtocol},
    error::{Error, Result},
    http,
    types::{Clock, Link, MediaType, ProviderIds},
};

const SERVICE: &str = "a feed";
const RESULTS: &str = "100";
const LONGEST_REST: i64 = 86_400;

/// One entry of a feed.
#[derive(Debug, Clone)]
pub struct Release {
    pub feed_id: String,
    pub feed_priority: u32,
    pub protocol: FeedProtocol,
    pub title: String,
    /// Often a link itself, so it is kept out of sight like one.
    pub guid: Link,
    pub link: Option<Link>,
    pub magnet: Option<Link>,
    /// Forty lower case hex digits.
    pub infohash: Option<String>,
    pub size_bytes: Option<u64>,
    pub published_at: Option<i64>,
    pub ids: ProviderIds,
    pub seeders: Option<u32>,
    pub peers: Option<u32>,
    pub grabs: Option<u32>,
    pub categories: Vec<u32>,
    pub language: Option<String>,
}

impl Release {
    /// Names this release in the database. A guid can be a link with a key in
    /// it, so only a digest of it is ever stored.
    pub fn key(&self) -> String {
        hex::encode(Sha256::digest(format!(
            "{}\0{}",
            self.feed_id,
            self.guid.expose()
        )))
    }
}

#[derive(Debug, Clone, Default)]
pub struct MovieQuery {
    pub ids: ProviderIds,
    pub title: String,
    pub year: Option<u16>,
}

#[derive(Debug, Clone, Default)]
pub struct TvQuery {
    pub ids: ProviderIds,
    pub title: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
}

/// What the feeds that answered had, and why the others did not.
#[derive(Debug, Default)]
pub struct SearchOutcome {
    pub releases: Vec<Release>,
    pub failures: Vec<FeedFailure>,
    /// How many feeds gave an answer, even an empty one.
    pub answered: usize,
    pub cooling_down: usize,
    pub malformed: usize,
    pub truncated: usize,
    pub budget_exhausted: usize,
    pub retry_at: Option<i64>,
}

impl SearchOutcome {
    pub(crate) fn merge(&mut self, other: Self) {
        self.releases.extend(other.releases);
        self.failures.extend(other.failures);
        self.answered += other.answered;
        self.cooling_down += other.cooling_down;
        self.malformed += other.malformed;
        self.truncated += other.truncated;
        self.budget_exhausted += other.budget_exhausted;
        self.retry_at = self.retry_at.into_iter().chain(other.retry_at).min();
    }
    pub fn degraded(&self) -> bool {
        !self.failures.is_empty() || self.cooling_down + self.malformed + self.truncated > 0
    }
}
#[derive(Debug)]
pub struct FeedFailure {
    pub feed_id: String,
    pub error: Error,
}

#[derive(Default)]
struct Rest {
    until: i64,
    failures: u32,
}

struct Feed {
    config: FeedConfig,
    rest: Mutex<Rest>,
    gate: tokio::sync::Mutex<Option<(i64, Capabilities)>>,
}

#[derive(Clone)]
pub struct FeedSet {
    feeds: Vec<Arc<Feed>>,
    http: Client,
    clock: Clock,
}

pub(crate) type CanDispatch = Arc<dyn Fn(&Release) -> bool + Send + Sync>;

type Parameters = Vec<(&'static str, String)>;

impl FeedSet {
    pub fn new(feeds: &[FeedConfig], clock: Clock) -> Result<Self> {
        let feeds = feeds
            .iter()
            .filter(|feed| feed.enabled)
            .map(|config| {
                Arc::new(Feed {
                    config: config.clone(),
                    rest: Mutex::default(),
                    gate: Default::default(),
                })
            })
            .collect();
        Ok(Self {
            feeds,
            http: http::client()?,
            clock,
        })
    }

    pub fn health(&self) -> Vec<serde_json::Value> {
        self.feeds.iter().map(|feed| {
            let rest = feed.rest.lock().unwrap_or_else(PoisonError::into_inner);
            serde_json::json!({"id":feed.config.id,"failures":rest.failures,"retryAt":rest.until,"resting":rest.until>(self.clock)()})
        }).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.feeds.is_empty()
    }

    pub async fn search_movie(&self, query: &MovieQuery) -> SearchOutcome {
        self.search_movie_for(query, Arc::new(|_| true)).await
    }

    pub(crate) async fn search_movie_for(
        &self,
        query: &MovieQuery,
        can_dispatch: CanDispatch,
    ) -> SearchOutcome {
        let mut params = Vec::new();
        push_ids(&mut params, &query.ids);
        self.search(
            Some(MediaType::Movie),
            params,
            with_year(&query.title, query.year),
            false,
            can_dispatch,
        )
        .await
    }

    pub async fn search_tv(&self, query: &TvQuery) -> SearchOutcome {
        self.search_tv_for(query, Arc::new(|_| true)).await
    }

    pub(crate) async fn search_tv_for(
        &self,
        query: &TvQuery,
        can_dispatch: CanDispatch,
    ) -> SearchOutcome {
        let mut params = Vec::new();
        push_ids(&mut params, &query.ids);
        if let Some(season) = query.season {
            params.push(("season", season.to_string()));
        }
        if let Some(episode) = query.episode {
            params.push(("ep", episode.to_string()));
        }
        self.search(
            Some(MediaType::Tv),
            params,
            query.title.clone(),
            false,
            can_dispatch,
        )
        .await
    }

    pub async fn search_raw(&self, media: Option<MediaType>, words: &str) -> SearchOutcome {
        self.search(media, vec![], words.into(), true, Arc::new(|_| true))
            .await
    }

    /// Check each enabled endpoint without running a search or exposing its URL.
    pub async fn probe(&self) -> Vec<Result<()>> {
        let mut results = vec![];
        for feed in &self.feeds {
            results.push(feed.capabilities(&self.http).await.map(drop));
        }
        results
    }

    async fn search(
        &self,
        media: Option<MediaType>,
        wanted: Parameters,
        words: String,
        raw: bool,
        can_dispatch: CanDispatch,
    ) -> SearchOutcome {
        let mut running = JoinSet::new();
        for (index, feed) in self.feeds.iter().enumerate() {
            let (feed, http, clock) = (feed.clone(), self.http.clone(), self.clock.clone());
            let wanted = wanted.clone();
            let words = words.clone();
            let can_dispatch = can_dispatch.clone();
            running.spawn(async move {
                let mut guard = feed.gate.lock().await;
                let answer = if feed.is_resting(clock()) {
                    None
                } else {
                    let queries = if raw {
                        vec![vec![("t", "search".into()), ("q", words)]]
                    } else {
                        if guard.as_ref().is_none_or(|(until, _)| *until <= clock()) {
                            let (ttl, caps) = match feed.capabilities(&http).await {
                                Ok(caps) => (3600, caps),
                                // Some endpoints only implement searches. Try words and retry caps later.
                                Err(_) => (300, Capabilities::text_only()),
                            };
                            *guard = Some((clock().saturating_add(ttl), caps));
                        }
                        guard.as_ref().unwrap().1.queries(media, wanted, words)
                    };
                    let mut result = SearchOutcome::default();
                    for query in queries {
                        let answer = feed.ask(&http, &clock, media, &query).await;
                        // A refusal can apply to just these parameters. Only a
                        // feed-wide pause or a usable hit rules out the next query.
                        let stop =
                            feed.is_resting(clock()) || answer.releases.iter().any(&*can_dispatch);
                        // Keep diagnostics from both queries, counting this feed once.
                        let answered = result.answered.max(answer.answered);
                        result.merge(answer);
                        result.answered = answered;
                        if stop {
                            break;
                        }
                    }
                    Some(result)
                };
                (index, answer)
            });
        }
        let mut answers: Vec<_> = running.join_all().await;
        // The slowest feed must not decide the order.
        answers.sort_by_key(|(index, _)| *index);
        let mut outcome = SearchOutcome::default();
        for (index, answer) in answers {
            if let Some(answer) = answer {
                outcome.merge(answer);
            } else {
                outcome.cooling_down += 1;
            }
            let until = self.feeds[index]
                .rest
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .until;
            if until > (self.clock)() {
                outcome.retry_at = Some(outcome.retry_at.map_or(until, |v| v.min(until)));
            }
        }
        outcome
    }
}

fn with_year(title: &str, year: Option<u16>) -> String {
    year.map_or_else(|| title.to_owned(), |year| format!("{title} {year}"))
}

fn push_ids(wanted: &mut Parameters, ids: &ProviderIds) {
    if let Some(imdb) = ids.imdb_number() {
        wanted.push(("imdbid", format!("{imdb:07}")));
    }
    if let Some(tmdb) = ids.tmdb {
        wanted.push(("tmdbid", tmdb.to_string()));
    }
    if let Some(tvdb) = ids.tvdb {
        wanted.push(("tvdbid", tvdb.to_string()));
    }
}

struct Capabilities {
    movie: Vec<String>,
    tv: Vec<String>,
    general: bool,
}

impl Capabilities {
    fn text_only() -> Self {
        Self {
            movie: vec!["q".into()],
            tv: vec!["q".into(), "season".into(), "ep".into()],
            general: true,
        }
    }

    fn queries(
        &self,
        media: Option<MediaType>,
        wanted: Parameters,
        words: String,
    ) -> Vec<Parameters> {
        let (mode, supported) = if media == Some(MediaType::Movie) {
            ("movie", &self.movie)
        } else {
            ("tvsearch", &self.tv)
        };
        let allows = |key: &str| supported.iter().any(|k| k == key);
        let mut queries = Vec::new();
        let mut ids = vec![("t", mode.to_owned())];
        ids.extend(wanted.iter().filter(|(k, _)| allows(k)).cloned());
        if ids.iter().any(|(k, _)| k.ends_with("id")) {
            queries.push(ids);
        }
        let typed = allows("q");
        if !words.is_empty() && (typed || self.general) {
            let mut params = vec![("t", if typed { mode } else { "search" }.to_owned())];
            let mut text = words;
            for (key, value) in wanted {
                if matches!(key, "season" | "ep") {
                    if typed && allows(key) {
                        params.push((key, value));
                    } else if key == "season" {
                        text.push_str(&format!(" S{value:0>2}"));
                    } else {
                        text.push_str(&format!("E{value:0>2}"));
                    }
                }
            }
            params.push(("q", text));
            queries.push(params);
        }
        queries
    }
}

impl Feed {
    async fn capabilities(&self, client: &Client) -> Result<Capabilities> {
        let mut url = self.config.url.url().clone();
        url.query_pairs_mut().append_pair("t", "caps");
        if !self.config.api_key.is_empty() {
            url.query_pairs_mut()
                .append_pair("apikey", self.config.api_key.expose());
        }
        let body = http::bytes(SERVICE, http::send(SERVICE, client.get(url)).await?).await?;
        let xml = String::from_utf8_lossy(&body);
        let invalid = || Error::unexpected(SERVICE, "invalid capabilities");
        let doc =
            Document::parse(xml.trim_start_matches('\u{feff}').trim()).map_err(|_| invalid())?;
        let root = doc.root_element();
        let searching = root
            .children()
            .find(|n| n.has_tag_name("searching"))
            .ok_or_else(invalid)?;
        let params = |name: &str| -> Vec<String> {
            searching
                .children()
                .find(|n| n.has_tag_name(name))
                .filter(|n| {
                    n.attribute("available").is_none_or(|v| {
                        matches!(v.to_ascii_lowercase().as_str(), "yes" | "1" | "true")
                    })
                })
                .and_then(|n| n.attribute("supportedParams"))
                .into_iter()
                .flat_map(|s| s.split(','))
                .map(|s| s.trim().to_ascii_lowercase())
                .collect()
        };
        let caps = Capabilities {
            tv: params("tv-search"),
            movie: params("movie-search"),
            general: params("search").iter().any(|p| p == "q"),
        };
        if !root.has_tag_name("caps")
            || (!caps.general && caps.movie.is_empty() && caps.tv.is_empty())
        {
            return Err(invalid());
        }
        Ok(caps)
    }

    fn is_resting(&self, now: i64) -> bool {
        self.rest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .until
            > now
    }

    async fn ask(
        &self,
        http: &Client,
        clock: &Clock,
        media: Option<MediaType>,
        wanted: &Parameters,
    ) -> SearchOutcome {
        let mut out = SearchOutcome::default();
        let mut offset = 0;
        let mut total = None;
        for _ in 0..5 {
            let mut params = wanted.clone();
            params.push(("offset", offset.to_string()));
            let answer = self.request(http, media, &params, clock).await;
            let mut rest = self.rest.lock().unwrap_or_else(PoisonError::into_inner);
            match answer {
                Ok(page) => {
                    *rest = Rest::default();
                    out.answered = 1;
                    if page.offset.is_some_and(|v| v != offset)
                        || (offset > 0 && total != page.total)
                        || page.total.is_some_and(|n| n < offset + page.count)
                        || page.count > 100
                    {
                        out.truncated = 1;
                        return out;
                    }
                    total = page.total;
                    out.malformed += page.count - page.releases.len();
                    out.releases.extend(page.releases);
                    offset += page.count;
                    if page.total.is_none_or(|total| offset >= total) {
                        return out;
                    }
                    if page.count == 0 {
                        out.truncated = 1;
                        return out;
                    }
                }
                Err((error, pause)) => {
                    if let Some(pause) = pause {
                        let doubled = pause.seconds << rest.failures.min(8);
                        let seconds = pause.asked.unwrap_or(doubled).clamp(1, LONGEST_REST);
                        rest.failures += 1;
                        rest.until = rest.until.max(clock().saturating_add(seconds));
                    }
                    if matches!(error, Error::Unexpected { .. }) {
                        out.malformed += 1
                    }
                    out.failures.push(FeedFailure {
                        feed_id: self.config.id.clone(),
                        error,
                    });
                    out.truncated = out.answered;
                    return out;
                }
            }
        }
        out.budget_exhausted = 1;
        out
    }

    fn categories(&self, media: Option<MediaType>) -> String {
        let (all, range) = match media {
            Some(MediaType::Movie) => (2000, 2000..3000),
            Some(MediaType::Tv) => (5000, 5000..6000),
            None => return String::new(),
        };
        // A feed can have its own numbers above 100000, for either kind.
        let chosen: Vec<_> = self
            .config
            .categories
            .iter()
            .filter(|number| range.contains(*number) || **number >= 100_000)
            .map(u32::to_string)
            .collect();
        if chosen.is_empty() {
            all.to_string()
        } else {
            chosen.join(",")
        }
    }

    async fn request(
        &self,
        http: &Client,
        media: Option<MediaType>,
        wanted: &Parameters,
        clock: &Clock,
    ) -> Result<Page, (Error, Option<Pause>)> {
        let mut url = self.config.url.url().clone();
        {
            let mut query = url.query_pairs_mut();
            query.extend_pairs(wanted).append_pair("limit", RESULTS);
            query.append_pair("extended", "1");
            let categories = self.categories(media);
            if !categories.is_empty() {
                query.append_pair("cat", &categories);
            }
            if !self.config.api_key.is_empty() {
                query.append_pair("apikey", self.config.api_key.expose());
            }
        }
        let response = http
            .get(url)
            .send()
            .await
            .map_err(|error| (Error::unreachable(SERVICE, error), Some(Pause::short())))?;
        let status = response.status();
        if let Err(error) = http::check(SERVICE, status) {
            let asked = retry_after(response.headers(), clock());
            return Err((error, Pause::after(status, asked)));
        }
        let body = http::bytes(SERVICE, response)
            .await
            .map_err(|error| (error, Some(Pause::short())))?;
        parse_feed(&String::from_utf8_lossy(&body), &self.config).map_err(|failure| match failure {
            FeedError::Said { code, detail } => {
                (Error::refused(SERVICE, detail), Pause::for_code(code))
            }
            FeedError::Broken(detail) => (Error::unexpected(SERVICE, detail), Some(Pause::short())),
        })
    }
}

/// How long to leave a feed alone. It doubles for as long as the feed fails.
struct Pause {
    seconds: i64,
    /// What the feed itself asked for.
    asked: Option<i64>,
}

impl Pause {
    fn short() -> Self {
        Self::of(60)
    }

    fn of(seconds: i64) -> Self {
        Self {
            seconds,
            asked: None,
        }
    }

    fn after(status: StatusCode, asked: Option<i64>) -> Option<Self> {
        let seconds = match status {
            StatusCode::TOO_MANY_REQUESTS => 900,
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => 3600,
            status if status.is_server_error() => 60,
            _ => return None,
        };
        Some(Self { seconds, asked })
    }

    /// 1xx is about the account and 5xx about its limits. The rest is about
    /// this one question, and the next question can be a good one.
    fn for_code(code: u32) -> Option<Self> {
        match code {
            100..=199 | 500..=599 => Some(Self::of(3600)),
            900.. => Some(Self::short()),
            _ => None,
        }
    }
}

fn retry_after(headers: &HeaderMap, now: i64) -> Option<i64> {
    let value = headers.get("retry-after")?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse() {
        return Some(seconds);
    }
    let until = rfc2822::parse(value).ok()?.timestamp().as_second();
    Some(until.saturating_sub(now))
}

#[derive(Debug, PartialEq)]
enum FeedError {
    /// The feed's own `<error>` answer, which arrives with status 200.
    Said {
        code: u32,
        detail: String,
    },
    Broken(String),
}

#[derive(Debug)]
struct Page {
    releases: Vec<Release>,
    count: usize,
    total: Option<usize>,
    offset: Option<usize>,
}
fn parse_feed(xml: &str, feed: &FeedConfig) -> Result<Page, FeedError> {
    // Entities are off, so a small answer cannot grow into a large one.
    let document = Document::parse(xml.trim_start_matches('\u{feff}').trim_start())
        .map_err(|error| FeedError::Broken(format!("XML at {}", error.pos())))?;
    let root = document.root_element();
    if root.tag_name().name() == "error" {
        return Err(FeedError::Said {
            code: root
                .attribute("code")
                .and_then(|code| code.parse().ok())
                .unwrap_or(900),
            detail: format!(
                "code {}",
                root.attribute("code")
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(900)
            ),
        });
    }
    if root.tag_name().name() != "rss" {
        return Err(FeedError::Broken("not an RSS feed".into()));
    }
    let response = root
        .descendants()
        .find(|node| node.tag_name().name() == "response");
    let attr = |key: &str| {
        response
            .and_then(|n| n.attribute(key))
            .map(|s| {
                s.parse::<usize>()
                    .map_err(|_| FeedError::Broken("invalid pagination".into()))
            })
            .transpose()
    };
    let items = root.descendants().filter(|n| n.tag_name().name() == "item");
    let count = items.clone().count();
    Ok(Page {
        count,
        total: attr("total")?,
        offset: attr("offset")?,
        releases: items.filter_map(|item| parse_item(item, feed)).collect(),
    })
}

fn parse_item(item: Node, feed: &FeedConfig) -> Option<Release> {
    let text = |name: &str| {
        item.children()
            .find(|node| node.tag_name().name() == name)
            .and_then(|node| node.text())
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    // The prefix differs between feeds, the name does not.
    let attributes: Vec<_> = item
        .children()
        .filter(|node| node.tag_name().name() == "attr")
        .filter_map(|node| Some((node.attribute("name")?, node.attribute("value")?.trim())))
        .collect();
    let attribute = |names: &[&str]| {
        attributes
            .iter()
            .find(|(name, value)| {
                names.iter().any(|wanted| name.eq_ignore_ascii_case(wanted)) && !value.is_empty()
            })
            .map(|(_, value)| *value)
    };
    let number = |names: &[&str]| attribute(names).and_then(|value| value.parse::<u64>().ok());
    let id = |names: &[&str]| {
        number(names)
            .filter(|id| *id > 0)
            .and_then(|id| i64::try_from(id).ok())
    };
    let count = |names: &[&str]| number(names).and_then(|value| u32::try_from(value).ok());

    // Do not let a repeated, conflicting attribute hide behind the first one.
    for names in [["tmdb", "tmdbid"], ["tvdb", "tvdbid"], ["imdb", "imdbid"]] {
        let mut known = None;
        for (key, value) in &attributes {
            if names.iter().any(|n| key.eq_ignore_ascii_case(n))
                && let Ok(v) = value.trim_start_matches("tt").parse::<u64>()
                && v > 0
                && known.replace(v).is_some_and(|before| before != v)
            {
                return None;
            }
        }
    }
    let title = text("title")?.to_owned();
    let enclosure = item
        .children()
        .find(|node| node.tag_name().name() == "enclosure");
    let links = [
        enclosure.and_then(|node| node.attribute("url")),
        text("link"),
        attribute(&["magneturl"]),
    ]
    .map(|link| link.map(Link::new));
    let link = links
        .iter()
        .flatten()
        .find(|link| is_web(link.expose()))
        .cloned();
    let magnet = links
        .iter()
        .flatten()
        .find(|link| link.is_magnet())
        .cloned();
    let infohash = attribute(&["infohash"])
        .and_then(valid_infohash)
        .or_else(|| infohash_of(magnet.as_ref()?.expose()));
    let guid = text("guid")
        .map(ToOwned::to_owned)
        .or_else(|| infohash.clone())
        .or_else(|| Some(link.as_ref()?.expose().to_owned()))?;
    let size_bytes = number(&["size"])
        .or_else(|| text("size")?.parse().ok())
        .or_else(|| enclosure?.attribute("length")?.trim().parse().ok())
        .filter(|size| *size > 0);
    let categories = attributes
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("category"))
        .filter_map(|(_, value)| value.parse().ok())
        .collect();

    Some(Release {
        feed_id: feed.id.clone(),
        feed_priority: feed.priority,
        protocol: feed.protocol,
        title,
        guid: Link::new(guid),
        link,
        magnet,
        infohash,
        size_bytes,
        published_at: text("pubDate")
            .and_then(|date| rfc2822::parse(date).ok())
            .map(|date| date.timestamp().as_second()),
        ids: ProviderIds {
            tmdb: id(&["tmdbid", "tmdb"]),
            tvdb: id(&["tvdbid", "tvdb"]),
            imdb: attribute(&["imdbid", "imdb"]).map(ToOwned::to_owned),
        },
        seeders: count(&["seeders"]),
        peers: count(&["peers"]),
        grabs: count(&["grabs"]),
        categories,
        language: attribute(&["language"]).and_then(crate::parser::feed_language),
    })
}

fn is_web(link: &str) -> bool {
    Url::parse(link).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

pub(crate) fn valid_infohash(value: &str) -> Option<String> {
    let value = value.trim();
    (value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

/// The hash inside a magnet link, when it is written in hex.
pub(crate) fn infohash_of(magnet: &str) -> Option<String> {
    let (_, query) = magnet.split_once('?')?;
    query.split('&').find_map(|pair| {
        let value = pair
            .strip_prefix("xt=")
            .or_else(|| pair.strip_prefix("xt.1="))?;
        let value = percent_decode_str(value).decode_utf8().ok()?;
        valid_infohash(value.strip_prefix("urn:btih:")?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(protocol: &str) -> FeedConfig {
        serde_json::from_value(serde_json::json!({
            "id": "one", "name": "One", "protocol": protocol,
            "url": "https://feed.example/api", "api_key": "secret",
            "categories": [2040, 5040, 100_123],
        }))
        .unwrap()
    }

    #[test]
    fn registry_languages_survive_feed_decoding_and_ranking() {
        use crate::languages::{ISO, MEMBERS, PREFERRED, language};
        use crate::scoring::{EpisodeMap, Target, Wanted, rank_releases};
        let feed = feed("newznab");
        let parse = |code: &str| {
            let xml = format!(
                r#"<rss xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/">
              <channel><item><title>Signal.S01E01.1080p.WEB-DL</title><guid>one</guid>
              <link>https://feed.example/get</link><newznab:attr name="language" value="{code}"/>
              </item></channel></rss>"#
            );
            parse_feed(&xml, &feed).unwrap().releases
        };
        assert_eq!((MEMBERS.len(), PREFERRED.len(), ISO.len()), (444, 112, 204));
        for &(code, parent) in MEMBERS.iter().chain(PREFERRED).chain(ISO).chain(&[
            ("cn", "zh"),
            ("yue", "zh"),
            ("cmn", "zh"),
            ("adp", "dz"),
        ]) {
            let actual = parse(code);
            let canonical = parse(parent);
            let original = language(parent).unwrap();
            assert_eq!(actual[0].language.as_ref(), Some(&original), "{code}");
            assert_eq!(
                canonical[0].language, actual[0].language,
                "{code} / {parent}"
            );
            let unrelated = if original == "ja" { "de" } else { "ja" };
            for wanted in [original.as_str(), unrelated] {
                let target = Target {
                    title: "Signal".into(),
                    ids: Default::default(),
                    aliases: vec![],
                    year: Some(2023),
                    country: None,
                    original_language: Some(wanted.into()),
                    is_anime: false,
                    profile: Default::default(),
                    wanted: Wanted::Episode((1, 1)),
                    episode_map: EpisodeMap::new([(1, 1)]),
                };
                let points =
                    |items: &[Release]| rank_releases(items, &target).first().map(|r| r.points);
                let result = points(&actual);
                assert_eq!(result, points(&canonical), "{code} / {parent} for {wanted}");
                // A feed's English tag can also describe subtitles.
                assert_eq!(
                    result.is_some(),
                    wanted == original || original == "en",
                    "{code} for {wanted}"
                );
            }
        }
    }

    #[test]
    fn reads_a_newznab_item() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/">
          <channel><item>
            <title>The.Long.Road.2019.1080p.WEB-DL.H264-GRP &amp; Co</title>
            <guid isPermaLink="true">https://feed.example/details/abc</guid>
            <link>https://feed.example/get/abc?apikey=secret</link>
            <pubDate>Tue, 03 Mar 2020 10:00:00 +0000</pubDate>
            <enclosure url="https://feed.example/get/abc.nzb?apikey=secret" length="123" type="application/x-nzb"/>
            <newznab:attr name="category" value="2000"/>
            <newznab:attr name="category" value="2040"/>
            <newznab:attr name="size" value="4000000000"/>
            <newznab:attr name="imdb" value="0133093"/>
            <newznab:attr name="tmdbid" value="603"/>
            <newznab:attr name="tvdbid" value="0"/>
            <newznab:attr name="grabs" value="12"/>
            <newznab:attr name="language" value="pt-BR"/>
          </item></channel></rss>"#;
        let releases = parse_feed(xml, &feed("newznab")).unwrap().releases;
        let release = &releases[0];
        assert_eq!(
            release.title,
            "The.Long.Road.2019.1080p.WEB-DL.H264-GRP & Co"
        );
        assert_eq!(release.size_bytes, Some(4_000_000_000));
        assert_eq!(release.ids.tmdb, Some(603));
        assert_eq!(release.ids.tvdb, None, "zero means unknown");
        assert_eq!(release.ids.imdb_number(), Some(133_093));
        assert_eq!(release.categories, [2000, 2040]);
        assert_eq!(release.grabs, Some(12));
        assert_eq!(release.language.as_deref(), Some("pt"));
        assert_eq!(release.published_at, Some(1_583_229_600));
        assert!(
            release
                .link
                .as_ref()
                .unwrap()
                .expose()
                .ends_with("abc.nzb?apikey=secret")
        );
        assert!(!format!("{release:?}").contains("secret"));
        assert_eq!(release.key().len(), 64);
    }

    #[test]
    fn reads_a_torznab_item_with_only_a_magnet() {
        const HASH: &str = "0123456789ABCDEF0123456789ABCDEF01234567";
        let xml = format!(
            r#"<rss xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel><item>
            <title>Show S01E01 1080p</title><size>900</size>
            <link>magnet:?dn=a&amp;xt=urn%3Abtih%3A{HASH}</link>
            <torznab:attr name="seeders" value="0"/><torznab:attr name="peers" value="4"/>
            </item></channel></rss>"#
        );
        let release = parse_feed(&xml, &feed("torznab"))
            .unwrap()
            .releases
            .remove(0);
        assert_eq!(release.infohash, Some(HASH.to_lowercase()));
        assert_eq!(release.guid.expose(), HASH.to_lowercase());
        assert_eq!((release.seeders, release.peers), (Some(0), Some(4)));
        assert_eq!(release.size_bytes, Some(900));
        assert!(release.link.is_none() && release.magnet.is_some());
    }

    #[test]
    fn errors_and_nonsense_are_not_empty_feeds() {
        let said = parse_feed(
            r#"<error code="100" description="Incorrect key secret"/>"#,
            &feed("newznab"),
        );
        assert_eq!(
            said.unwrap_err(),
            FeedError::Said {
                code: 100,
                detail: "code 100".into()
            }
        );
        assert!(parse_feed("<html></html>", &feed("newznab")).is_err());
        assert!(parse_feed("<rss><item>", &feed("newznab")).is_err());
        let bomb = r#"<!DOCTYPE a [<!ENTITY b "c">]><rss>&b;</rss>"#;
        assert!(parse_feed(bomb, &feed("newznab")).is_err());
    }

    #[test]
    fn each_kind_asks_for_its_own_categories() {
        let feed = Feed {
            config: feed("newznab"),
            rest: Mutex::default(),
            gate: Default::default(),
        };
        assert_eq!(feed.categories(Some(MediaType::Movie)), "2040,100123");
        assert_eq!(feed.categories(Some(MediaType::Tv)), "5040,100123");
        assert_eq!(feed.categories(None), "");
    }

    #[test]
    fn a_question_the_feed_cannot_answer_does_not_rest_it() {
        assert!(Pause::for_code(203).is_none());
        assert_eq!(Pause::for_code(500).unwrap().seconds, 3600);
        assert_eq!(Pause::for_code(100).unwrap().seconds, 3600);
        assert!(Pause::after(StatusCode::NOT_FOUND, None).is_none());
    }
}
