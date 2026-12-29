//! The programs that fetch films and shows: what they have, what is on its way,
//! and how to have them look again or let go of something.

use std::collections::{HashMap, HashSet};

use axum::http::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    error::Result,
    media::{MediaType, Title},
    progress::{Said, Transfer, time_span, transfer_state},
    remote::{Remote, UNAVAILABLE},
    util::{now, unix_time},
};

pub struct Downloads {
    pub movies: Option<Remote>,
    pub shows: Option<Remote>,
}

#[derive(Clone, Debug)]
pub struct Film {
    pub id: i64,
    pub name: Option<String>,
    pub has_file: bool,
    /// Whether it is out in a form that can be had.
    pub is_out: bool,
    pub transfers: Vec<Transfer>,
}

#[derive(Clone, Debug)]
pub struct ShowSeason {
    pub number: i64,
    pub monitored: bool,
    pub done: i64,
    /// Episodes that are out, and all that are planned.
    pub out: i64,
    pub planned: i64,
}

#[derive(Clone, Debug)]
pub struct Show {
    pub id: i64,
    pub name: Option<String>,
    pub seasons: Vec<ShowSeason>,
    pub transfers: Vec<Transfer>,
}

impl Show {
    pub fn season(&self, number: i64) -> Option<&ShowSeason> {
        self.seasons.iter().find(|season| season.number == number)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFilm {
    id: i64,
    tmdb_id: Option<i64>,
    title: Option<String>,
    has_file: bool,
    is_available: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawShow {
    id: i64,
    tmdb_id: Option<i64>,
    title: Option<String>,
    seasons: Vec<RawSeason>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSeason {
    season_number: i64,
    #[serde(default)]
    monitored: bool,
    statistics: Statistics,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Statistics {
    episode_file_count: i64,
    #[serde(default)]
    episode_count: i64,
    #[serde(default)]
    total_episode_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Queue {
    page: Option<usize>,
    total_records: Option<usize>,
    page_size: Option<usize>,
    records: Vec<Row>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Row {
    id: i64,
    movie_id: Option<i64>,
    series_id: Option<i64>,
    season_number: Option<i64>,
    episode_id: Option<i64>,
    size: f64,
    sizeleft: f64,
    status: Option<String>,
    tracked_download_state: Option<String>,
    tracked_download_status: Option<String>,
    error_message: Option<String>,
    timeleft: Option<String>,
    estimated_completion_time: Option<String>,
}

impl Row {
    fn said(&self) -> Said<'_> {
        Said {
            status: self.status.as_deref().unwrap_or_default(),
            tracked: self.tracked_download_state.as_deref().unwrap_or_default(),
            tracked_status: self.tracked_download_status.as_deref().unwrap_or_default(),
            error: self.error_message.as_deref().unwrap_or_default(),
            size: self.size,
            left: self.sizeleft,
        }
    }

    fn transfer(&self) -> Transfer {
        let ends = self.estimated_completion_time.as_deref();
        let left = self.timeleft.as_deref().and_then(time_span);
        Transfer {
            episode: self.episode_id,
            season: self.season_number,
            size: self.size,
            left: self.sizeleft,
            ends_at: ends.and_then(unix_time).or(left.map(|left| now() + left)),
            state: transfer_state(self.said()),
        }
    }

    /// A finished download that is being put in its place counts as a file.
    fn is_arriving(&self) -> bool {
        let state = self.tracked_download_state.as_deref().unwrap_or_default();
        matches!(
            state.to_ascii_lowercase().as_str(),
            "importpending" | "importing" | "imported"
        )
    }
}

async fn queue(remote: &Remote, unknown: &str) -> Result<Vec<Row>> {
    let mut records = Vec::new();
    let mut seen = HashSet::new();
    let mut total = None;
    for n in 1..=100 {
        let page: Queue = remote
            .get(
                "api/v3/queue",
                &[
                    ("pageSize", "1000"),
                    ("page", &n.to_string()),
                    (unknown, "false"),
                ],
            )
            .await?;
        if page.page.is_some_and(|number| number != n) || (n > 1 && total != page.total_records) {
            return Err(UNAVAILABLE);
        }
        total = page.total_records;
        let count = page.records.len();
        for row in page.records {
            let owner = if unknown == "includeUnknownMovieItems" {
                row.movie_id
            } else {
                row.series_id
            };
            if row.id <= 0 || owner.is_none_or(|id| id <= 0) || !seen.insert(row.id) {
                return Err(UNAVAILABLE);
            }
            records.push(row);
        }
        if total == Some(records.len()) || total.is_none() && count < page.page_size.unwrap_or(1000)
        {
            return Ok(records);
        }
        if count == 0 || total.is_some_and(|v| v < records.len()) {
            break;
        }
    }
    Err(UNAVAILABLE)
}

async fn films(remote: &Remote) -> Result<HashMap<i64, Film>> {
    let (list, queue) = tokio::try_join!(
        remote.get::<Vec<RawFilm>>("api/v3/movie", &[]),
        queue(remote, "includeUnknownMovieItems")
    )?;
    let film = |raw: RawFilm| {
        let tmdb_id = raw.tmdb_id.filter(|id| *id > 0)?;
        let coming = queue.iter().filter(|row| row.movie_id == Some(raw.id));
        Some((
            tmdb_id,
            Film {
                id: raw.id,
                name: raw.title,
                has_file: raw.has_file,
                is_out: raw.is_available.unwrap_or(true),
                transfers: coming.map(Row::transfer).collect(),
            },
        ))
    };
    list.into_iter()
        .map(|row| film(row).ok_or(UNAVAILABLE))
        .collect()
}

async fn shows(remote: &Remote) -> Result<HashMap<i64, Show>> {
    let (list, queue) = tokio::try_join!(
        remote.get::<Vec<RawShow>>("api/v3/series", &[]),
        queue(remote, "includeUnknownSeriesItems")
    )?;
    let show = |raw: RawShow| {
        let tmdb_id = raw.tmdb_id.filter(|id| *id > 0)?;
        let coming = queue.iter().filter(|row| row.series_id == Some(raw.id));
        let seasons = raw.seasons.into_iter();
        Some((
            tmdb_id,
            Show {
                id: raw.id,
                name: raw.title,
                seasons: seasons
                    .map(|season| {
                        let counts = season.statistics;
                        ShowSeason {
                            number: season.season_number,
                            monitored: season.monitored,
                            done: counts.episode_file_count,
                            out: counts.episode_count.max(counts.episode_file_count),
                            planned: counts.total_episode_count,
                        }
                    })
                    .collect(),
                transfers: coming.map(Row::transfer).collect(),
            },
        ))
    };
    list.into_iter()
        .map(|row| show(row).ok_or(UNAVAILABLE))
        .collect()
}

impl Downloads {
    /// Every film they know, by its number in the catalog. None when nobody
    /// fetches films, or when they did not answer.
    pub async fn films(&self) -> Option<HashMap<i64, Film>> {
        films(self.movies.as_ref()?).await.ok()
    }

    pub async fn all_shows(&self) -> Option<HashMap<i64, Show>> {
        shows(self.shows.as_ref()?).await.ok()
    }

    fn remote(&self, media_type: MediaType) -> Option<&Remote> {
        match media_type {
            MediaType::Movie => self.movies.as_ref(),
            MediaType::Tv => self.shows.as_ref(),
        }
    }

    /// The entry for one title, asked for afresh, with everything on its way.
    async fn entry(&self, title: Title) -> Result<Option<Entry<'_>>> {
        let Some(remote) = self.remote(title.media_type) else {
            return Ok(None);
        };
        let (id, has_files, unknown) = if title.is_movie() {
            let tmdb_id = title.tmdb_id.to_string();
            let list: Vec<RawFilm> = remote.get("api/v3/movie", &[("tmdbId", &tmdb_id)]).await?;
            if list
                .iter()
                .any(|row| row.id <= 0 || row.tmdb_id.is_none_or(|id| id <= 0))
            {
                return Err(UNAVAILABLE);
            }
            let found = list
                .into_iter()
                .find(|film| film.tmdb_id == Some(title.tmdb_id));
            let Some(film) = found else { return Ok(None) };
            (film.id, film.has_file, "includeUnknownMovieItems")
        } else {
            let list: Vec<RawShow> = remote.get("api/v3/series", &[]).await?;
            if list
                .iter()
                .any(|row| row.id <= 0 || row.tmdb_id.is_none_or(|id| id <= 0))
            {
                return Err(UNAVAILABLE);
            }
            let found = list
                .into_iter()
                .find(|show| show.tmdb_id == Some(title.tmdb_id));
            let Some(show) = found else { return Ok(None) };
            let seasons = show.seasons;
            let files = seasons
                .iter()
                .any(|season| season.statistics.episode_file_count > 0);
            (show.id, files, "includeUnknownSeriesItems")
        };
        let mut coming = queue(remote, unknown).await?;
        coming.retain(|row| {
            let owner = if title.is_movie() {
                row.movie_id
            } else {
                row.series_id
            };
            owner == Some(id)
        });
        Ok(Some(Entry {
            remote,
            path: format!(
                "api/v3/{}/{id}",
                if title.is_movie() { "movie" } else { "series" }
            ),
            has_files,
            coming,
        }))
    }

    /// Lets go of a title that has no files. False when it has some after all,
    /// and then nothing about it is changed.
    pub async fn cancel(&self, title: Title) -> Result<bool> {
        let Some(entry) = self.entry(title).await? else {
            return Ok(true);
        };
        if entry.has_files || entry.coming.iter().any(Row::is_arriving) {
            return Ok(false);
        }
        entry.stop_transfers().await?;
        // One may have landed while the others were being stopped.
        match self.entry(title).await? {
            Some(entry) if entry.has_files || !entry.coming.is_empty() => Ok(false),
            Some(entry) => entry.delete(false).await.map(|()| true),
            None => Ok(true),
        }
    }

    /// Deletes a title with everything it has. False when it was not there.
    pub async fn remove(&self, title: Title) -> Result<bool> {
        let Some(entry) = self.entry(title).await? else {
            return Ok(false);
        };
        entry.stop_transfers().await?;
        entry.delete(true).await?;
        Ok(true)
    }

    /// Mark the grab that produced this exact file as failed, then request
    /// only the missing movie or episode. Never delete the parent series.
    pub async fn replace_copy(&self, title: Title, sn: u32, ep: u32) -> Result<()> {
        use crate::removal::NO_COPY;
        let entry = self.entry(title).await?.ok_or(NO_COPY)?;
        let remote = entry.remote;
        let parent: Value = remote.get(&entry.path, &[]).await?;
        let positive = |v: &Value| v.as_i64().filter(|id| *id > 0).ok_or(NO_COPY);
        let id = positive(&parent["id"])?;
        if parent["tmdbId"] != title.tmdb_id || !entry.path.ends_with(&format!("/{id}")) {
            return Err(NO_COPY);
        }
        let parent_id = id.to_string();
        let (file_path, query, command) = if title.is_movie() {
            let file = positive(&parent["movieFile"]["id"])?;
            (
                format!("api/v3/moviefile/{file}"),
                "movieId",
                json!({"name":"MoviesSearch","movieIds":[id]}),
            )
        } else {
            let episodes: Vec<Value> = remote
                .get("api/v3/episode", &[("seriesId", &parent_id)])
                .await?;
            let row = episodes
                .iter()
                .find(|v| {
                    v["seriesId"] == id && v["seasonNumber"] == sn && v["episodeNumber"] == ep
                })
                .ok_or(NO_COPY)?;
            let file = positive(&row["episodeFileId"])?;
            if episodes
                .iter()
                .filter(|v| v["episodeFileId"] == file)
                .count()
                != 1
            {
                return Err(NO_COPY);
            }
            (
                format!("api/v3/episodefile/{file}"),
                "seriesId",
                json!({"name":"EpisodeSearch","episodeIds":[positive(&row["id"])?]}),
            )
        };
        let file: Value = remote.get(&file_path, &[]).await?;
        if file[query] != id || !file_path.ends_with(&format!("/{}", positive(&file["id"])?)) {
            return Err(NO_COPY);
        }
        let path = file["path"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(NO_COPY)?;
        let history = if title.is_movie() {
            "api/v3/history/movie"
        } else {
            "api/v3/history/series"
        };
        let events: Vec<Value> = remote.get(history, &[(query, &parent_id)]).await?;
        let imported = events
            .iter()
            .filter(|v| {
                v[query] == id
                    && v["eventType"] == "downloadFolderImported"
                    && v["data"]["importedPath"] == path
            })
            .max_by_key(|v| v["id"].as_i64())
            .ok_or(NO_COPY)?;
        let download = imported["downloadId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(NO_COPY)?;
        let grab = events
            .iter()
            .find(|v| v[query] == id && v["eventType"] == "grabbed" && v["downloadId"] == download)
            .ok_or(NO_COPY)?;
        let failed = format!("api/v3/history/failed/{}", positive(&grab["id"])?);
        remote.call(Method::POST, &failed, &[], None).await?;
        remote.delete(&file_path, &[]).await?;
        self.command(title.media_type, &command).await
    }

    pub async fn look_for_film(&self, id: i64) -> Result<()> {
        let body = json!({ "name": "MoviesSearch", "movieIds": [id] });
        self.command(MediaType::Movie, &body).await
    }

    pub async fn look_for_season(&self, id: i64, season: i64) -> Result<()> {
        let body = json!({ "name": "SeasonSearch", "seriesId": id, "seasonNumber": season });
        self.command(MediaType::Tv, &body).await
    }

    async fn command(&self, media_type: MediaType, body: &Value) -> Result<()> {
        if let Some(remote) = self.remote(media_type) {
            remote
                .call(Method::POST, "api/v3/command", &[], Some(body))
                .await?;
        }
        Ok(())
    }
}

struct Entry<'a> {
    remote: &'a Remote,
    path: String,
    has_files: bool,
    coming: Vec<Row>,
}

impl Entry<'_> {
    async fn stop_transfers(&self) -> Result<()> {
        let query = [("removeFromClient", "true"), ("blocklist", "false")];
        for row in &self.coming {
            let path = format!("api/v3/queue/{}", row.id);
            self.remote.delete(&path, &query).await?;
        }
        Ok(())
    }

    async fn delete(&self, files: bool) -> Result<()> {
        let excluded = if self.path.contains("/movie/") {
            "addImportExclusion"
        } else {
            "addImportListExclusion"
        };
        let files = if files { "true" } else { "false" };
        let query = [("deleteFiles", files), (excluded, "false")];
        self.remote.delete(&self.path, &query).await
    }
}
