//! Everything there is to watch, whether or not it is here yet. The answers
//! come from TMDB, or from the program that takes requests, which passes on the
//! same ones in another spelling.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode},
    response::Response,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::task::JoinSet;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use crate::{
    app::App,
    auth::Session,
    bridges::{Ask, Rating},
    error::{Error, Result},
    library::{BAD_IMAGE, NO_IMAGE, pass_on},
    media::{MediaType, Title},
    remote::{Remote, TIMEOUT, UNAVAILABLE},
    requests::{Desk, Standing},
    share::is_poster,
    shelf::Shelf,
    upstream::Viewer,
    util::{now, today},
};

/// News, talk shows, soaps and reality crowd out what people look for.
const EVERYDAY: [i64; 4] = [10_763, 10_764, 10_766, 10_767];
/// The catalog refuses pages past this one.
const MAX_PAGES: i64 = 500;
const MAX_CAST: usize = 16;
/// A page of only good titles may need several pages of the catalog.
const GOOD_PAGES: i64 = 4;
const GOOD_ENOUGH: usize = 20;
const GOOD_TIME: Duration = Duration::from_millis(2_500);
/// What a page about a title needs beyond the title itself, in one question.
const FILM_EXTRAS: &str = "credits,videos,external_ids,alternative_titles";
const SHOW_EXTRAS: &str = "credits,videos,external_ids,episode_groups,alternative_titles";
const PICTURE_SIZES: &[&str] = &["w185", "w342", "w500", "w780", "w1280"];

const NO_CATALOG: Error = Error::new(
    StatusCode::SERVICE_UNAVAILABLE,
    "no_catalog",
    "This Strimi has no catalog to look in.",
);
const UNKNOWN_TITLE: Error = Error::new(
    StatusCode::NOT_FOUND,
    "title_not_found",
    "That title is not in the catalog.",
);

#[derive(Clone)]
pub struct Catalog {
    remote: Remote,
    /// The one that takes requests writes everything its own way.
    is_requests: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Genre {
    pub id: i64,
    pub name: String,
}

/// Both spellings of one title.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Raw {
    id: Option<i64>,
    #[serde(alias = "media_type")]
    media_type: Option<String>,
    title: Option<String>,
    name: Option<String>,
    #[serde(alias = "release_date")]
    release_date: Option<String>,
    #[serde(alias = "first_air_date")]
    first_air_date: Option<String>,
    #[serde(alias = "poster_path")]
    poster_path: Option<String>,
    #[serde(alias = "backdrop_path")]
    backdrop_path: Option<String>,
    overview: Option<String>,
    #[serde(alias = "genre_ids")]
    genre_ids: Option<Vec<i64>>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawDetail {
    #[serde(alias = "original_language")]
    original_language: Option<String>,
    #[serde(alias = "origin_country")]
    origin_country: Option<Vec<String>>,
    #[serde(alias = "original_title", alias = "original_name")]
    original: Option<String>,
    #[serde(alias = "alternative_titles")]
    alternative_titles: Value,
    #[serde(flatten)]
    brief: Raw,
    tagline: Option<String>,
    runtime: Option<i64>,
    #[serde(alias = "episode_run_time")]
    episode_run_time: Option<Vec<i64>>,
    genres: Option<Vec<Genre>>,
    status: Option<String>,
    seasons: Option<Vec<RawSeason>>,
    credits: Option<RawCredits>,
    related_videos: Option<Vec<RawVideo>>,
    videos: Option<RawVideos>,
    #[serde(alias = "external_ids")]
    external_ids: Option<RawIds>,
    #[serde(alias = "episode_groups")]
    episode_groups: Option<RawGroups>,
    media_info: Option<MediaInfo>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawSeason {
    #[serde(alias = "season_number")]
    season_number: Option<i64>,
    name: Option<String>,
    #[serde(alias = "episode_count")]
    episode_count: Option<i64>,
    #[serde(alias = "air_date")]
    air_date: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawEpisode {
    runtime: Option<i64>,
    id: Option<i64>,
    #[serde(alias = "anidb_episode_id")]
    anidb_episode_id: Option<u64>,
    #[serde(alias = "episode_number")]
    episode_number: Option<i64>,
    name: Option<String>,
    overview: Option<String>,
    #[serde(alias = "air_date")]
    air_date: Option<String>,
}

#[derive(Deserialize)]
struct RawGroups {
    results: Option<Vec<RawGroup>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RawGroup {
    id: Option<String>,
    name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<i64>,
    group_count: Option<i64>,
    episode_count: Option<i64>,
}

#[derive(Deserialize)]
struct RawCredits {
    cast: Option<Vec<RawPerson>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPerson {
    name: Option<String>,
    character: Option<String>,
    #[serde(alias = "profile_path")]
    profile_path: Option<String>,
}

#[derive(Deserialize)]
struct RawVideos {
    results: Option<Vec<RawVideo>>,
}

#[derive(Deserialize)]
struct RawVideo {
    site: Option<String>,
    key: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIds {
    #[serde(alias = "tvdb_id")]
    tvdb_id: Option<i64>,
    #[serde(alias = "imdb_id")]
    imdb_id: Option<String>,
}

/// What the program that takes requests knows about a title.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaInfo {
    pub id: Option<i64>,
    pub status: Option<i64>,
    pub seasons: Option<Vec<SeasonInfo>>,
    pub requests: Option<Vec<RequestInfo>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SeasonInfo {
    pub season_number: Option<i64>,
    pub status: Option<i64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RequestInfo {
    pub id: Option<i64>,
    pub status: Option<i64>,
    #[serde(rename = "is4k")]
    pub is_4k: Option<bool>,
    pub seasons: Option<Vec<SeasonInfo>>,
}

/// Enough to draw a title in a list.
#[derive(Clone, Debug)]
pub struct Brief {
    pub aliases: Vec<String>,
    pub title: Title,
    pub name: String,
    pub year: Option<String>,
    /// The day it came out, or will.
    pub released: Option<String>,
    pub overview: Option<String>,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    everyday: bool,
}

impl Brief {
    /// None when nobody knows the day.
    pub fn is_out(&self) -> Option<bool> {
        let day = self.released.as_deref()?;
        Some(day <= today(now(), "UTC").as_str())
    }
}

#[derive(Clone, Debug)]
pub struct Season {
    pub number: i64,
    pub name: String,
    pub episodes: i64,
    pub air_date: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Episode {
    pub runtime: Option<i64>,
    pub id: Option<i64>,
    pub anidb_episode_id: Option<u64>,
    pub number: i64,
    pub title: String,
    pub overview: Option<String>,
    pub air_date: Option<String>,
}

/// Another order the episodes of a show are told in, such as the one on disc.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EpisodeGroup {
    pub id: String,
    pub name: String,
    /// TMDB numbers the kinds: 1 is by air date, 3 by disc, 6 by story, 7 by TV.
    pub kind: i64,
    pub groups: i64,
    pub episodes: i64,
}

/// What other lists call a title.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExternalIds {
    pub imdb: Option<String>,
    pub tvdb: Option<i64>,
}

#[derive(Clone)]
pub struct Detail {
    pub language: Option<String>,
    pub country: Option<String>,
    pub brief: Brief,
    pub runtime: Option<i64>,
    pub genres: Vec<String>,
    pub animated: bool,
    pub tagline: Option<String>,
    pub trailer_key: Option<String>,
    pub cast: Vec<Value>,
    pub ended: bool,
    pub seasons: Vec<Season>,
    pub ids: ExternalIds,
    /// Only TMDB itself knows these.
    pub episode_groups: Vec<EpisodeGroup>,
    pub media: MediaInfo,
    /// Episodes in the library by season, when nothing else counts them.
    pub here: HashMap<i64, i64>,
}

pub struct Listing {
    pub total_pages: i64,
    pub items: Vec<Brief>,
}

/// The address of a picture here. The browser asks this server and no other.
pub fn picture(size: &str, path: Option<&str>) -> Option<String> {
    let path = path.filter(|path| is_poster(path))?;
    Some(format!("/api/catalog/image/{size}{path}"))
}

fn day(text: Option<&str>) -> Option<String> {
    let day = text?.get(..10)?;
    crate::util::is_day(day).then(|| day.to_owned())
}

fn words(text: Option<String>, max: usize) -> Option<String> {
    let text: String = text?.trim().chars().take(max).collect();
    (!text.is_empty()).then_some(text)
}

impl Raw {
    fn brief(self, known: Option<MediaType>) -> Option<Brief> {
        // People are listed among the titles too.
        let named = self.media_type.as_deref().map(MediaType::parse);
        let title = Title::new(named.unwrap_or(known)?, self.id?).ok()?;
        let released = day(self.release_date.as_deref()).or(day(self.first_air_date.as_deref()));
        let genres = self.genre_ids.unwrap_or_default();
        Some(Brief {
            aliases: Vec::new(),
            title,
            name: words(self.title, 200).or(words(self.name, 200))?,
            year: released.as_deref().map(|day| day[..4].to_owned()),
            released,
            overview: words(self.overview, 2_000),
            poster: picture("w342", self.poster_path.as_deref()),
            backdrop: picture("w1280", self.backdrop_path.as_deref()),
            everyday: genres.iter().any(|genre| EVERYDAY.contains(genre)),
        })
    }
}

fn listing(answer: &Value, known: Option<MediaType>) -> Result<Listing> {
    let pages = answer["totalPages"]
        .as_i64()
        .or(answer["total_pages"].as_i64());
    let rows = answer["results"].as_array().ok_or(UNAVAILABLE)?;
    let mut items = Vec::new();
    let mut people = 0;
    for row in rows {
        let Ok(raw) = serde_json::from_value::<Raw>(row.clone()) else {
            continue;
        };
        if raw.media_type.as_deref() == Some("person")
            && raw.id.is_some_and(crate::media::is_tmdb_id)
            && raw
                .name
                .as_deref()
                .is_some_and(|name| !name.trim().is_empty())
        {
            people += 1;
        } else if let Some(item) = raw.brief(known) {
            items.push(item);
        }
    }
    if items.is_empty() && people != rows.len() {
        return Err(UNAVAILABLE);
    }
    Ok(Listing {
        total_pages: pages.unwrap_or(1).clamp(1, MAX_PAGES),
        items,
    })
}

impl RawIds {
    fn ids(self) -> ExternalIds {
        let is_imdb = |id: &String| {
            let digits = id.strip_prefix("tt").unwrap_or_default();
            (5..=12).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
        };
        ExternalIds {
            imdb: self.imdb_id.filter(is_imdb),
            tvdb: self.tvdb_id.filter(|id| *id > 0),
        }
    }
}

impl RawGroup {
    fn group(self) -> Option<EpisodeGroup> {
        Some(EpisodeGroup {
            id: self.id.filter(|id| crate::util::is_url_safe(id, 64))?,
            name: words(self.name, 100).unwrap_or_default(),
            kind: self.kind.unwrap_or(0),
            groups: self.group_count.unwrap_or(0),
            episodes: self.episode_count.unwrap_or(0),
        })
    }
}

impl RawEpisode {
    fn episode(self) -> Option<Episode> {
        let number = self.episode_number.filter(|number| *number > 0)?;
        Some(Episode {
            runtime: self.runtime.filter(|minutes| *minutes > 0),
            id: self.id,
            anidb_episode_id: self.anidb_episode_id,
            number,
            title: words(self.name, 200).unwrap_or(format!("Episode {number}")),
            overview: words(self.overview, 2_000),
            air_date: day(self.air_date.as_deref()),
        })
    }
}

impl RawDetail {
    fn detail(self, title: Title) -> Option<Detail> {
        let trailer_key = self.trailer_key();
        let mut brief = self.brief.brief(Some(title.media_type))?;
        if brief.title != title {
            return None;
        }
        let field = if title.is_movie() {
            "titles"
        } else {
            "results"
        };
        let alternatives = self.alternative_titles[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["title"].as_str())
            .map(str::to_owned);
        let mut seen = HashSet::from([brief.name.clone()]);
        brief.aliases = self
            .original
            .into_iter()
            .chain(alternatives)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty() && s.chars().count() <= 200 && seen.insert(s.clone()))
            .collect();
        let minutes = |length: &i64| *length > 0;
        let cast = self.credits.and_then(|credits| credits.cast);
        let seasons = self.seasons.unwrap_or_default().into_iter();
        Some(Detail {
            language: self.original_language,
            country: self.origin_country.and_then(|v| v.into_iter().next()),
            runtime: self.runtime.filter(minutes).or_else(|| {
                let lengths = self.episode_run_time?;
                lengths.into_iter().find(|length| minutes(length))
            }),
            animated: self
                .genres
                .iter()
                .flatten()
                .any(|genre| genre.id == 16 || genre.name == "Animation"),
            genres: (self.genres.unwrap_or_default().into_iter())
                .map(|genre| genre.name)
                .take(4)
                .collect(),
            tagline: words(self.tagline, 200),
            trailer_key,
            cast: (cast.unwrap_or_default().into_iter())
                .filter_map(|person| {
                    Some(json!({
                        "name": words(person.name, 100)?,
                        "character": words(person.character, 80),
                        "photoUrl": picture("w185", person.profile_path.as_deref()),
                    }))
                })
                .take(MAX_CAST)
                .collect(),
            ended: self.status.is_some_and(|status| {
                matches!(
                    status.to_ascii_lowercase().as_str(),
                    "ended" | "canceled" | "cancelled"
                )
            }),
            seasons: seasons
                .filter_map(|season| {
                    // Season zero is specials, which nobody asks for by season.
                    let number = season.season_number.filter(|number| *number > 0)?;
                    Some(Season {
                        number,
                        name: words(season.name, 60).unwrap_or(format!("Season {number}")),
                        episodes: season.episode_count.unwrap_or(0),
                        air_date: day(season.air_date.as_deref()),
                    })
                })
                .collect(),
            ids: self.external_ids.map(RawIds::ids).unwrap_or_default(),
            episode_groups: (self.episode_groups.and_then(|groups| groups.results))
                .into_iter()
                .flatten()
                .filter_map(RawGroup::group)
                .collect(),
            media: self.media_info.unwrap_or_default(),
            here: HashMap::new(),
            brief,
        })
    }

    /// A trailer if there is one, and else a teaser.
    fn trailer_key(&self) -> Option<String> {
        let ours = self.related_videos.as_ref();
        let theirs = || self.videos.as_ref()?.results.as_ref();
        let videos = ours.or_else(theirs)?;
        ["Trailer", "Teaser"].into_iter().find_map(|kind| {
            videos.iter().find_map(|video| {
                let key = video.key.as_ref()?;
                let fits = video.site.as_deref() == Some("YouTube")
                    && video.kind.as_deref() == Some(kind)
                    && (6..=20).contains(&key.len())
                    && crate::util::is_url_safe(key, 20);
                fits.then(|| key.clone())
            })
        })
    }
}

impl Catalog {
    pub fn new(remote: Remote, is_requests: bool) -> Self {
        Self {
            remote,
            is_requests,
        }
    }

    async fn genres(&self, media_type: MediaType) -> Result<Vec<Genre>> {
        let kind = media_type.as_str();
        let list = if self.is_requests {
            self.remote.get(&format!("genres/{kind}"), &[]).await?
        } else {
            let path = format!("genre/{kind}/list");
            let answer: Value = self.remote.get(&path, &[]).await?;
            answer["genres"].clone()
        };
        serde_json::from_value(list).map_err(|_| UNAVAILABLE)
    }

    async fn browse(&self, shelf: Kind, genre: Option<i64>, page: i64) -> Result<Listing> {
        let page = page.to_string();
        let genre = genre.map(|genre| genre.to_string());
        let mut query = vec![("page", page.as_str())];
        // Without this, popular shows are mostly the ones few have heard of.
        let popular_shows = shelf == Kind::Tv && genre.is_none();
        let popular = shelf != Kind::Trending && genre.is_none();
        let everyday = EVERYDAY.map(|id| id.to_string()).join(",");
        let path = match (self.is_requests, shelf) {
            (true, Kind::Trending) => "discover/trending",
            (true, Kind::Movie) => "discover/movies",
            (true, Kind::Tv) => "discover/tv",
            (false, Kind::Trending) => "trending/all/week",
            (false, Kind::Movie) => "discover/movie",
            (false, Kind::Tv) => "discover/tv",
        };
        let genre_name = if self.is_requests {
            "genre"
        } else {
            "with_genres"
        };
        if let Some(genre) = &genre {
            query.push((genre_name, genre));
        }
        if popular_shows {
            let votes = if self.is_requests {
                "voteCountGte"
            } else {
                "vote_count.gte"
            };
            query.push((votes, "200"));
        }
        if !self.is_requests && shelf != Kind::Trending {
            // The program that takes requests says these two by itself.
            query.push(("sort_by", "popularity.desc"));
            query.push(("include_adult", "false"));
            if popular {
                query.push(("without_genres", &everyday));
            }
        }
        let answer: Value = self.remote.get(path, &query).await?;
        let mut listing = listing(&answer, shelf.media_type())?;
        if popular_shows {
            listing.items.retain(|item| !item.everyday);
        }
        Ok(listing)
    }

    pub(crate) async fn search_page(
        &self,
        text: &str,
        year: Option<&str>,
        page: i64,
    ) -> Result<Listing> {
        self.search_listing(text, year, page)
            .await
            .map_err(|_| UNAVAILABLE)
    }

    pub(crate) async fn search_listing(
        &self,
        text: &str,
        year: Option<&str>,
        page: i64,
    ) -> Result<Listing> {
        let movie = !self.is_requests && year.is_some();
        let path = if self.is_requests {
            "search"
        } else if movie {
            "search/movie"
        } else {
            "search/multi"
        };
        let page = page.to_string();
        let mut query = vec![("query", text), ("page", page.as_str())];
        if !self.is_requests {
            query.push(("include_adult", "false"));
        }
        if let Some(year) = year {
            query.push(("year", year));
        }
        let answer = self
            .remote
            .send(Method::GET, path, &query, None, TIMEOUT)
            .await
            .map_err(|_| Error::Connect)?;
        if !answer.status.is_success() {
            return Err(Error::Http(answer.status));
        }
        listing(&answer.body, movie.then_some(MediaType::Movie))
    }

    /// Whether TMDB itself is asked, and nobody in between.
    pub fn is_direct(&self) -> bool {
        !self.is_requests
    }

    /// Everything the catalog has about one title.
    pub async fn detail_metadata(&self, title: Title) -> Result<Detail> {
        let path = format!("{}/{}", title.media_type.as_str(), title.tmdb_id);
        let extras = if title.is_movie() {
            FILM_EXTRAS
        } else {
            SHOW_EXTRAS
        };
        let more = [("append_to_response", extras)];
        let query = if self.is_requests { &[][..] } else { &more };
        let raw: RawDetail = self.one(&path, query).await?;
        raw.detail(title).ok_or(UNAVAILABLE)
    }

    /// The episodes of one season in order. Season zero holds the specials.
    pub async fn season_episodes(&self, tmdb_id: i64, season_number: i64) -> Result<Vec<Episode>> {
        let show = Title::new(MediaType::Tv, tmdb_id)?;
        if !(0..=9_999).contains(&season_number) {
            return Err(UNKNOWN_TITLE);
        }
        let path = format!("tv/{}/season/{season_number}", show.tmdb_id);
        let answer: Value = self.one(&path, &[]).await?;
        let rows = answer["episodes"].as_array().ok_or(UNAVAILABLE)?;
        let mut episodes: Vec<Episode> = rows
            .iter()
            .filter_map(|row| RawEpisode::deserialize(row).ok()?.episode())
            .collect();
        episodes.sort_by_key(|episode| episode.number);
        Ok(episodes)
    }

    /// The other orders a show is told in. None of them are known to the
    /// program that takes requests.
    pub async fn episode_groups(&self, tmdb_id: i64) -> Result<Vec<EpisodeGroup>> {
        let show = Title::new(MediaType::Tv, tmdb_id)?;
        Ok(self.detail_metadata(show).await?.episode_groups)
    }

    pub(crate) async fn episode_group(&self, group: &EpisodeGroup) -> Result<Value> {
        self.one(&format!("tv/episode_group/{}", group.id), &[])
            .await
    }

    pub(crate) async fn absolute_order(
        &self,
        group: &EpisodeGroup,
    ) -> Result<Vec<(u32, (u32, u32))>> {
        let data = self.episode_group(group).await?;
        let mut groups = data["groups"].as_array().ok_or(UNAVAILABLE)?.clone();
        groups.sort_by_key(|g| g["order"].as_u64());
        let mut order = vec![];
        for g in groups {
            let mut rows = g["episodes"].as_array().ok_or(UNAVAILABLE)?.clone();
            rows.sort_by_key(|e| e["order"].as_u64());
            for ep in rows {
                let n = |field: &str| {
                    ep[field]
                        .as_u64()
                        .and_then(|v| u32::try_from(v).ok())
                        .ok_or(UNAVAILABLE)
                };
                order.push((
                    order.len() as u32 + 1,
                    (n("season_number")?, n("episode_number")?),
                ));
            }
        }
        Ok(order)
    }

    pub async fn external_ids(&self, title: Title) -> Result<ExternalIds> {
        Ok(self.detail_metadata(title).await?.ids)
    }

    /// One thing that may not be there, which is not the catalog's fault.
    async fn one<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        let answer = (self.remote)
            .send(Method::GET, path, query, None, TIMEOUT)
            .await
            .map_err(|_| UNAVAILABLE)?;
        if answer.status == StatusCode::NOT_FOUND {
            return Err(UNKNOWN_TITLE);
        }
        if !answer.status.is_success() {
            eprintln!("the catalog answered {}", answer.status);
            return Err(UNAVAILABLE);
        }
        serde_json::from_value(answer.body).map_err(|_| UNAVAILABLE)
    }
}

impl App {
    pub fn require_catalog(&self) -> Result<&Catalog> {
        self.catalog.as_ref().ok_or(NO_CATALOG)
    }

    pub async fn detail(&self, title: Title) -> Result<Detail> {
        let detail = self.require_catalog()?.detail_metadata(title).await?;
        self.caches.briefs.put(title, detail.brief.clone());
        Ok(detail)
    }

    /// The viewer's playable episodes count with any catalog.
    pub async fn seasons_here(
        &self,
        viewer: &Viewer,
        title: Title,
        shelf: &Shelf,
    ) -> HashMap<i64, i64> {
        if title.is_movie() {
            return HashMap::new();
        }
        let (Some(upstream), Some(item)) = (&self.upstream, shelf.find(title)) else {
            return HashMap::new();
        };
        let mut counts: HashMap<_, _> = item
            .seasons
            .iter()
            .map(|(&sn, &(count, _))| (sn, count))
            .collect();
        if let Ok(seasons) = shelf.seasons(upstream, viewer, &item.id).await {
            for season in seasons {
                if let (Some(number), Some(count)) = (
                    season.number,
                    season.recursive_item_count.or(season.child_count),
                ) {
                    counts.entry(number).or_insert(count);
                }
            }
        }
        counts
    }

    /// The few words about each of these titles that a list needs. One the
    /// catalog cannot say anything about is left out.
    pub async fn briefs(self: &Arc<Self>, titles: Vec<Title>) -> HashMap<Title, Brief> {
        let mut known = HashMap::new();
        let mut waiting = titles.into_iter().collect::<HashSet<_>>().into_iter();
        let mut under_way = JoinSet::new();
        loop {
            while under_way.len() < 8
                && let Some(title) = waiting.next()
            {
                if let Some(brief) = self.caches.briefs.get(&title) {
                    known.insert(title, brief);
                } else if self.catalog.is_some() {
                    let app = Arc::clone(self);
                    under_way.spawn(async move {
                        let _turn = app.turns.wait(format!("brief:{}", title.key())).await;
                        if let Some(brief) = app.caches.briefs.get(&title) {
                            return Some(brief);
                        }
                        Some(app.detail(title).await.ok()?.brief)
                    });
                }
            }
            match under_way.join_next().await {
                Some(Ok(Some(brief))) => {
                    known.insert(brief.title, brief);
                }
                Some(_) => {}
                None => return known,
            }
        }
    }

    // Warm only viewer-visible titles, with the existing brief cache and
    // concurrency limit. Catalog latency must never block the local shelf.
    pub async fn library_aliases(self: &Arc<Self>, titles: Vec<Title>) {
        if self.catalog.as_ref().is_some_and(Catalog::is_direct) {
            let _ = tokio::time::timeout(Duration::from_millis(1200), self.briefs(titles)).await;
        }
    }

    /// Titles whose name and year are exactly these.
    pub async fn film_named(&self, name: &str, year: Option<&str>) -> Result<Option<Brief>> {
        let catalog = self.require_catalog()?;
        let mut page = 1;
        let name_key = name.to_lowercase();
        loop {
            let found = catalog.search_page(name, year, page).await?;
            if let Some(item) = found.items.into_iter().find(|item| {
                item.title.is_movie()
                    && item.name.to_lowercase() == name_key
                    && (year.is_none() || item.year.as_deref() == year)
            }) {
                return Ok(Some(item));
            }
            if page >= found.total_pages {
                return Ok(None);
            }
            // Do not cache a negative match for a search that ran out of budget.
            if page >= 5 {
                return Err(UNAVAILABLE);
            }
            page += 1;
        }
    }
}

fn partial(ready: i64, total: Option<i64>) -> bool {
    ready > 0 && total.is_some_and(|count| count > ready)
}

/// One title in a list, with where it stands here.
pub fn card(
    brief: &Brief,
    shelf: &Shelf,
    standing: Option<&Standing>,
    episodes_out: Option<i64>,
    rating: Option<&Rating>,
    added_by: Option<String>,
) -> Value {
    let item = shelf.find(brief.title);
    let mut card = json!({
        "mediaType": brief.title.media_type,
        "tmdbId": brief.title.tmdb_id,
        "title": brief.name,
        "year": brief.year,
        "released": brief.released,
        "overview": brief.overview,
        "posterUrl": brief.poster,
        "backdropUrl": brief.backdrop,
        "inLibrary": shelf.is_watchable(brief.title),
        "itemId": item.map(|item| &item.id),
        "readyEpisodes": item.filter(|_| !brief.title.is_movie()).map(|item| item.episodes),
        "partial": !brief.title.is_movie() && item.is_some_and(|i| partial(i.episodes, episodes_out.or_else(|| standing.map(|s| s.total)))),
        "requestStatus": standing.map(|standing| standing.progress.phase),
        "ratings": rating,
    });
    if let Some(names) = added_by {
        card["addedBy"] = json!(names);
    }
    card
}

#[derive(Deserialize)]
pub struct GenreQuery {
    #[serde(rename = "type")]
    media_type: MediaType,
}

pub async fn genres(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(query): Query<GenreQuery>,
) -> Result<Json<Value>> {
    app.require_session(&headers).await?;
    let catalog = app.require_catalog()?;
    let genres = match app.caches.genres.get(&query.media_type) {
        Some(genres) => genres,
        None => {
            let genres = Arc::new(catalog.genres(query.media_type).await?);
            app.caches.genres.put(query.media_type, Arc::clone(&genres));
            genres
        }
    };
    Ok(Json(json!({ "genres": *genres })))
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Trending,
    Movie,
    Tv,
}

impl Kind {
    const fn media_type(self) -> Option<MediaType> {
        match self {
            Self::Trending => None,
            Self::Movie => Some(MediaType::Movie),
            Self::Tv => Some(MediaType::Tv),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseQuery {
    #[serde(rename = "type")]
    kind: Kind,
    #[serde(default)]
    genre: String,
    #[serde(default)]
    page: String,
    #[serde(default)]
    min_score: String,
}

const BAD_BROWSE: Error = Error::bad_request("bad_browse", "There is no such page.");

/// A number that may be left out, or left empty as a form does.
fn optional(text: &str, fits: std::ops::RangeInclusive<i64>) -> Result<Option<i64>> {
    if text.is_empty() {
        return Ok(None);
    }
    let number = text.parse().ok().filter(|number| fits.contains(number));
    number.map(Some).ok_or(BAD_BROWSE)
}

pub async fn browse(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(query): Query<BrowseQuery>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let catalog = app.require_catalog()?;
    let genre = optional(&query.genre, 1..=999_999)?;
    let page = optional(&query.page, 1..=MAX_PAGES)?.unwrap_or(1);
    let min_score = optional(&query.min_score, 1..=100)?;
    if genre.is_some() && query.kind == Kind::Trending {
        return Err(BAD_BROWSE);
    }
    let mut found = catalog.browse(query.kind, genre, page).await?;
    let (mut last, mut total) = (page, found.total_pages);
    let mut ratings = HashMap::new();
    let mut retry_page = None;
    let mut ratings_unavailable = false;
    if let Some(min_score) = min_score {
        if !app.has_ratings() {
            return Err(Error::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "no_ratings",
                "Scores are not available here.",
            ));
        }
        let until = Instant::now() + GOOD_TIME;
        let mut good = Vec::new();
        loop {
            let asks = found.items.iter().map(Ask::from).collect();
            let remaining = until.saturating_duration_since(Instant::now());
            let (scores, complete) = app.rating_page(asks, remaining).await;
            ratings.extend(scores);
            good.extend(found.items.into_iter().filter(|item| {
                let rating: Option<&Rating> = ratings.get(&item.title);
                rating.and_then(|rating| rating.score) >= Some(min_score)
            }));
            if !complete {
                ratings_unavailable = true;
                // Do not consume a page whose filter could not be evaluated.
                retry_page = Some(last);
                break;
            }
            let more = last < total && last < page + GOOD_PAGES - 1;
            if good.len() >= GOOD_ENOUGH || !more || Instant::now() >= until {
                break;
            }
            // What was found so far is still worth showing.
            let remaining = until.saturating_duration_since(Instant::now());
            let Ok(Ok(next)) =
                tokio::time::timeout(remaining, catalog.browse(query.kind, genre, last + 1)).await
            else {
                retry_page = Some(last + 1);
                break;
            };
            last += 1;
            total = next.total_pages;
            found = next;
        }
        found = Listing {
            total_pages: total,
            items: good,
        };
    } else {
        let asks = found.items.iter().map(Ask::from).collect();
        let (scores, complete) = app.rating_page(asks, Duration::from_millis(1_200)).await;
        ratings = scores;
        ratings_unavailable = !complete;
    }
    let mut seen = HashSet::new();
    found.items.retain(|item| seen.insert(item.title));
    Ok(Json(json!({
        "page": page,
        "totalPages": total,
        // A page of good titles can use up several, so the next one is not always one on.
        "nextPage": retry_page.or((last < total).then_some(last + 1)),
        "degraded": retry_page.is_some(),
        "ratingsUnavailable": ratings_unavailable,
        "items": cards(&app, &session, &found.items, &ratings).await?,
    })))
}

async fn cards(
    app: &Arc<App>,
    session: &Session,
    items: &[Brief],
    ratings: &HashMap<Title, Rating>,
) -> Result<Vec<Value>> {
    let viewer = app.viewer(session)?;
    let shelf = app.shelf(&viewer, false).await?;
    let desk = app.desk(false).await?;
    Ok(draw_cards(session, items, ratings, &shelf, &desk))
}

fn draw_cards(
    session: &Session,
    items: &[Brief],
    ratings: &HashMap<Title, Rating>,
    shelf: &Shelf,
    desk: &Desk,
) -> Vec<Value> {
    items
        .iter()
        .map(|brief| {
            let standing = desk.standing(brief.title, shelf, Some(brief));
            card(
                brief,
                shelf,
                standing.as_ref(),
                desk.episodes_out(brief.title),
                ratings.get(&brief.title),
                desk.added_by(session, brief.title, false),
            )
        })
        .collect()
}

#[derive(Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    page: String,
}

fn search_text(text: &str) -> String {
    text.nfkd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase()
        .replace('’', "'")
        .split_whitespace()
        .map(|word| if word == "&" { "and" } else { word })
        .collect::<Vec<_>>()
        .join(" ")
}

fn compact(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric()).collect()
}

fn numeral(word: &str) -> String {
    let Ok(n @ 1..=20) = word.parse::<usize>() else {
        return word.into();
    };
    let units = n % 10;
    let suffix = match units {
        9 => "ix".into(),
        4 => "iv".into(),
        _ => "v".repeat(units / 5) + &"i".repeat(units % 5),
    };
    "x".repeat(n / 10) + &suffix
}

fn typo(a: &[char], word: &str) -> bool {
    let b: Vec<_> = word.chars().collect();
    if b.len() < 4 || a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let Some(i) = a.iter().zip(&b).position(|(x, y)| x != y) else {
        return true;
    };
    (i > 0 && (a[i + 1..] == b[i + 1..] || a[i + 1..] == b[i..] || a[i..] == b[i + 1..]))
        || (a.get(i + 1) == Some(&b[i]) && b.get(i + 1) == Some(&a[i]) && a[i + 2..] == b[i + 2..])
}

/// Keep local search in step with ShelfGrid when the catalog is unavailable.
fn title_search(query: &str) -> impl Fn(&str) -> bool {
    let normalized = search_text(query);
    let joined = compact(&normalized);
    let collapse = joined.chars().count() >= 4;
    let words: Vec<_> = normalized
        .split_whitespace()
        .map(|word| {
            let token = compact(word);
            let letters: Vec<_> = token.chars().collect();
            (word.to_owned(), letters, numeral(&token), token)
        })
        .collect();
    move |title| {
        let name = search_text(title);
        if collapse && compact(&name).contains(&joined) {
            return true;
        }
        let parts: Vec<_> = name.split_whitespace().map(compact).collect();
        let runs: Vec<_> = name
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect();
        let initials: String = runs.iter().filter_map(|part| part.chars().next()).collect();
        words.iter().all(|(word, letters, number, token)| {
            if runs.iter().any(|part| numeral(part) == *number) {
                return true;
            }
            if letters.len() == 2 {
                return initials == *token
                    || runs.iter().any(|part| part.starts_with(token))
                    || parts.iter().any(|part| part.starts_with(token));
            }
            name.contains(word)
                || (letters.len() >= 3
                    && (initials.contains(token) || parts.iter().any(|p| p.contains(token))))
                || (letters.len() >= 4
                    && letters.iter().any(|c| c.is_alphabetic())
                    && runs.iter().any(|p| typo(letters, p)))
        })
    }
}

/// Looks in the library and in the catalog, and says each title once. What is
/// only in the library is found without a catalog too.
pub async fn search(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let text = query.q.trim();
    if text.is_empty() {
        return Ok(Json(json!({ "items": [], "ratingsUnavailable": false })));
    }
    if text.chars().count() > 100 || text.chars().any(char::is_control) {
        return Err(Error::bad_request("bad_search", "Search for less."));
    }
    let viewer = app.viewer(&session)?;
    let shelf = app.shelf(&viewer, false).await?;
    let page = optional(&query.page, 1..=MAX_PAGES)?.unwrap_or(1);
    let (found, degraded) = match &app.catalog {
        Some(catalog) => match catalog.search_page(text, None, page).await {
            Ok(found) => (found.items, false),
            Err(_) => (Vec::new(), true),
        },
        None => (Vec::new(), false),
    };
    let desk = app.desk_within(Duration::from_millis(1200)).await?;
    let matches = title_search(text);
    if page == 1 && !degraded && found.is_empty() {
        app.library_aliases(shelf.items().iter().filter_map(|i| i.title).collect())
            .await;
    }
    let mut seen: HashSet<Title> = found.iter().map(|item| item.title).collect();
    let mut here = Vec::new();
    let mut asks: Vec<_> = found.iter().map(Ask::from).collect();
    for item in shelf.items() {
        if page > 1
            || here.len() >= 20
            || !(matches(&item.name)
                || item
                    .title
                    .and_then(|t| app.caches.briefs.get(&t))
                    .is_some_and(|b| b.aliases.iter().any(|a| matches(a))))
        {
            continue;
        }
        if let Some(title) = item.title
            && !seen.insert(title)
        {
            continue;
        }
        if let Some(title) = item.title {
            asks.push(Ask {
                title,
                released: None,
                ended: false,
            });
        }
        here.push((item.title, json!({
            "mediaType": item.title.map(|title| title.media_type),
            "tmdbId": item.title.map(|title| title.tmdb_id),
            "title": item.name,
            "year": item.year.map(|year| year.to_string()),
            "released": null,
            "overview": null,
            "posterUrl": format!("/api/library/image/{}?kind=Primary&w=342", item.id),
            "backdropUrl": null,
            "inLibrary": true,
            "itemId": item.id,
            "readyEpisodes": item.title.filter(|title| !title.is_movie()).map(|_| item.episodes),
            "partial": item.title.is_some_and(|t| !t.is_movie() && partial(item.episodes, desk.episodes_out(t))),
            "requestStatus": null,
        })));
    }
    let (ratings, complete) = app.rating_page(asks, Duration::from_millis(1_200)).await;
    let here = here.into_iter().map(|(title, mut card)| {
        card["ratings"] = json!(title.and_then(|t| ratings.get(&t)));
        card
    });
    let mut items = draw_cards(&session, &found, &ratings, &shelf, &desk);
    // What can be played now comes first. The catalog's own order is kept otherwise.
    items.sort_by_key(|item| item["inLibrary"] != true);
    let playable = items.partition_point(|item| item["inLibrary"] == true);
    items.splice(playable..playable, here);
    Ok(Json(
        json!({ "items": items, "degraded": degraded || !shelf.complete, "ratingsUnavailable": !complete }),
    ))
}

pub async fn title(
    State(app): State<Arc<App>>,
    Path((media_type, tmdb_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let title = Title::parse(&media_type, &tmdb_id)?;
    let viewer = app.viewer(&session)?;
    let (mut detail, shelf, desk) = tokio::try_join!(
        app.detail(title),
        app.shelf(&viewer, false),
        app.desk(false)
    )?;
    let ask = Ask {
        ended: detail.ended,
        ..Ask::from(&detail.brief)
    };
    let ((ratings, complete), diary, playable, here) = tokio::join!(
        app.rating_page(vec![ask], Duration::from_secs(2)),
        app.diary_summary(&session, title),
        async {
            if let Some(item) = shelf
                .find(title)
                .filter(|_| !title.is_movie() && shelf.is_watchable(title))
            {
                crate::next_episode::Series {
                    app: &app,
                    session: &session,
                    viewer: &viewer,
                    shelf: &shelf,
                    desk: &desk,
                }
                .play(&item.id, Some(&detail))
                .await
                .unwrap_or_default()
            } else {
                Default::default()
            }
        },
        app.seasons_here(&viewer, title, &shelf)
    );
    detail.here = here;
    let standing = desk.standing(title, &shelf, Some(&detail.brief));
    let seasons = desk.seasons(&detail);
    let item = shelf.find(title);
    let ready = item.map_or(0, |item| if title.is_movie() { 0 } else { item.episodes });
    // How many are out, by whoever fetches them, or else by the catalog.
    let total = desk.episodes_out(title).unwrap_or_else(|| {
        let day = today(now(), "UTC");
        let out = |season: &&Season| season.air_date.as_ref().is_some_and(|date| *date <= day);
        let seasons = detail.seasons.iter().filter(out);
        seasons.map(|season| season.episodes).sum()
    });
    let brief = &detail.brief;
    let mut answer = json!({
        "mediaType": title.media_type,
        "tmdbId": title.tmdb_id,
        "title": brief.name,
        "year": brief.year,
        "released": brief.released,
        "runtime": detail.runtime,
        "genres": detail.genres,
        "overview": brief.overview,
        "tagline": detail.tagline,
        "backdropUrl": brief.backdrop,
        "posterUrl": brief.poster,
        "trailerKey": detail.trailer_key,
        "cast": detail.cast,
        "status": standing.as_ref().map(|standing| standing.progress.phase),
        "ratings": ratings.get(&title),
        "ratingsUnavailable": !complete,
        "library": {
            "available": shelf.is_watchable(title),
            "itemId": item.map(|item| &item.id),
            "playableItemId": if title.is_movie() {item.map(|i|i.id.as_str())} else {playable.id()},
            "nextGap":playable.gap(),
            "partial": !title.is_movie() && ready > 0 && ready < total,
            "readyEpisodes": ready,
            "totalEpisodes": if title.is_movie() { 0 } else { total.max(ready) },
            "seasons": seasons,
        },
        "request": app.request_state(&session, &detail, &shelf, &desk),
        "diarySummary": diary?,
    });
    if let Some(names) = desk.added_by(&session, title, true) {
        answer["addedBy"] = json!(names);
    }
    Ok(Json(answer))
}

/// A picture from the catalog, fetched here so that no browser has to go there.
pub async fn image(
    State(app): State<Arc<App>>,
    Path((size, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response> {
    app.require_session(&headers).await?;
    if !PICTURE_SIZES.contains(&size.as_str()) || !is_poster(&format!("/{file}")) {
        return Err(BAD_IMAGE);
    }
    let base = &app.config.services.pictures_url;
    let url = base
        .join(&format!("{size}/{file}"))
        .map_err(|_| BAD_IMAGE)?;
    let answer = (app.pictures.get(url).timeout(TIMEOUT).send().await).map_err(|error| {
        eprintln!("a picture did not arrive: {}", error.without_url());
        UNAVAILABLE
    })?;
    if !answer.status().is_success() {
        return Err(NO_IMAGE);
    }
    pass_on(answer, "private, max-age=604800")
}

/// A poster kept with a diary entry has to be one of ours. One given by its own
/// address at the catalog becomes ours.
pub fn own_poster(address: &str) -> Option<String> {
    if let Some(rest) = address.strip_prefix("https://image.tmdb.org/t/p/") {
        let (size, file) = rest.split_once('/')?;
        let size = PICTURE_SIZES.iter().find(|known| **known == size);
        return picture(size.unwrap_or(&"w342"), Some(&format!("/{file}")));
    }
    if let Some(rest) = address.strip_prefix("/api/catalog/image/") {
        let (size, file) = rest.split_once('/')?;
        let known = PICTURE_SIZES.contains(&size) && is_poster(&format!("/{file}"));
        return known.then(|| address.to_owned());
    }
    let rest = address.strip_prefix("/api/library/image/")?;
    let (id, query) = rest.split_once('?').unwrap_or((rest, ""));
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"=&_-".contains(&b);
    let fits = crate::util::is_url_safe(id, 64) && query.len() <= 64 && query.bytes().all(plain);
    fits.then(|| address.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_search_matches_words_and_initials_without_short_fragments() {
        for (query, title) in [
            ("ma", "The Matrix"),
            ("ma", "Spider-Man"),
            ("ma", "The Amazing Spider-Man"),
            ("ma", "Ant-Man"),
            ("me", "X-Men"),
            ("wa", "Star-Wars"),
            ("bl", "Scream:Bloodlines"),
            ("br", "Breaking Bad"),
            ("a.t", "Attack on Titan"),
            ("ET", "E.T. the Extra-Terrestrial"),
            ("ET", "One:ET!"),
            ("bladerunner", "Blade Runner"),
            ("the offce", "The Office"),
            ("intersteller", "Interstellar"),
            ("fofice", "Office"),
            ("offiec", "Office"),
            ("ofifice", "Office"),
            ("godfather 2", "The Godfather Part II"),
            ("dune part 2", "Dune: Part II"),
            ("part XI", "Part 11"),
            ("19", "Part XIX"),
            ("20", "Part XX"),
            ("14", "Part XIV"),
            ("AOT", "Attack on Titan"),
            ("a.o.t. TIT", "Attack on Titan"),
            ("aot", "A.O.T."),
            ("LOTR", "The Lord of the Rings"),
            ("GoT", "Game of Thrones"),
            ("SM", "Spider-Man"),
            ("spiderman", "Spider-Man"),
            ("ocean’s", "Ocean's Eleven"),
            ("oceans eleven", "Ocean’s Eleven"),
            ("Fast and Furious", "Fast & Furious"),
            ("Fast & Furious", "Fast and Furious"),
            ("e:2", "Été: 2020"),
            ("  tIt   ÁTT  ", "Attack on Titan"),
            ("a", "Game of Thrones"),
        ] {
            assert!(title_search(query)(title), "{query} in {title}");
        }
        for (query, title) in [
            ("ET", "Pokémon Detective Pikachu"),
            ("et", "Pet Shop"),
            ("Xoffice", "Office"),
            ("ffoice", "Office"),
            ("1234", "1235"),
            ("abdc", "abc"),
            ("dune part 2", "Dune: Part III"),
            ("21", "Part XXI"),
            ("a", "River"),
            ("a.", "Attack"),
            ("ao", "Attack on Titan"),
            ("a.t", "Army on Titan"),
            ("AOT missing", "Attack on Titan"),
            ("ltr", "The Lord of the Rings"),
            ("𐐨T", "𐐨 Two Three"),
        ] {
            assert!(!title_search(query)(title), "{query} in {title}");
        }
    }

    #[test]
    fn both_spellings_say_the_same() {
        let theirs = json!({ "total_pages": 900, "results": [
            { "id": 603, "media_type": "movie", "title": "The Matrix", "release_date": "1999-03-30",
              "poster_path": "/a.jpg", "backdrop_path": null, "overview": " Wake up. " },
            { "id": 6, "media_type": "person", "name": "Somebody" },
            { "id": "odd" } ] });
        let ours = json!({ "totalPages": 900, "results": [
            { "id": 603, "mediaType": "movie", "title": "The Matrix", "releaseDate": "1999-03-30",
              "posterPath": "/a.jpg", "overview": "Wake up." } ] });
        for answer in [theirs, ours] {
            let list = listing(&answer, None).unwrap();
            assert_eq!((list.total_pages, list.items.len()), (500, 1));
            let film = &list.items[0];
            assert_eq!(film.title.key(), "movie:603");
            assert_eq!(film.year.as_deref(), Some("1999"));
            assert_eq!(
                film.poster.as_deref(),
                Some("/api/catalog/image/w342/a.jpg")
            );
            assert_eq!(film.overview.as_deref(), Some("Wake up."));
            assert_eq!(film.is_out(), Some(true));
        }
    }

    #[test]
    fn posters_are_always_fetched_from_here() {
        for (address, expected) in [
            (
                "https://image.tmdb.org/t/p/w500/a.jpg",
                Some("/api/catalog/image/w500/a.jpg"),
            ),
            (
                "https://image.tmdb.org/t/p/original/a.jpg",
                Some("/api/catalog/image/w342/a.jpg"),
            ),
            ("https://image.tmdb.org/t/p/w500/../a.jpg", None),
            ("https://elsewhere/t/p/w500/a.jpg", None),
            (
                "/api/catalog/image/w342/a.jpg",
                Some("/api/catalog/image/w342/a.jpg"),
            ),
            ("/api/catalog/image/w9/a.jpg", None),
            (
                "/api/library/image/abc?kind=Primary&w=342",
                Some("/api/library/image/abc?kind=Primary&w=342"),
            ),
            ("/api/library/image/abc/../../session", None),
            ("javascript:alert(1)", None),
        ] {
            assert_eq!(own_poster(address).as_deref(), expected, "{address}");
        }
    }
}
