//! The first page: what is new, what somebody was watching, and what comes
//! next. Also the seasons and episodes of the shows on it.

use std::{collections::HashMap, sync::Arc, time::Duration};

use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use serde_json::{Value, json};

use crate::{
    app::App,
    attribution::recent_for_viewer,
    auth::Session,
    bridges::{Ask, Rating},
    continue_watching::{episode_label, still},
    error::{Error, Result},
    library::{place_in, require_item_id},
    media::{MediaType, Title},
    requests::Desk,
    shelf::Shelf,
    upstream::{LibraryItem, Viewer},
};

const TICKS_PER_MS: i64 = 10_000;
const HERO: usize = 6;
const NEWEST: usize = 32;
/// The first page does not wait longer than this for scores.
const PATIENCE: Duration = Duration::from_millis(1_200);

fn image(item: &LibraryItem, kind: &str, width: u32) -> String {
    format!("/api/library/image/{}?kind={kind}&w={width}", item.id)
}

impl App {
    /// Films and shows by when they came, newest first. A show counts from its
    /// newest episode, and only once it has one.
    async fn newest(&self, viewer: &Viewer) -> Result<Vec<LibraryItem>> {
        let upstream = self.require_upstream()?;
        let limit = NEWEST.to_string();
        let query = |kind, by| {
            [
                ("recursive", "true"),
                ("includeItemTypes", kind),
                ("sortBy", by),
                ("sortOrder", "Descending"),
                ("limit", limit.as_str()),
                (
                    "fields",
                    "ProviderIds,Overview,DateCreated,DateLastMediaAdded,RecursiveItemCount",
                ),
            ]
        };
        let films = query("Movie", "DateCreated");
        let shows = query("Series", "DateLastContentAdded,DateCreated");
        let (mut all, shows) = tokio::try_join!(
            upstream.library(viewer, &films),
            upstream.library(viewer, &shows)
        )?;
        let started = |show: &LibraryItem| show.recursive_item_count != Some(0);
        all.extend(shows.into_iter().filter(started));
        all.sort_by_key(|item| -item.added_at());
        Ok(all)
    }

    /// What to press play on for a title: the film, or the next episode.
    pub async fn playable_item(
        &self,
        session: &Session,
        viewer: &Viewer,
        title: Title,
        shelf: &Shelf,
    ) -> Option<String> {
        let item = shelf.find(title).filter(|_| shelf.is_watchable(title))?;
        if title.is_movie() {
            return Some(item.id.clone());
        }
        // The page is still of use without it.
        let next = self.playable_episode(session, viewer, &item.id).await;
        next.unwrap_or_default()
    }

    /// Where somebody goes on in a show: in the middle of an episode, or else
    /// with the next one.
    async fn playable_episode(
        &self,
        session: &Session,
        viewer: &Viewer,
        series_id: &str,
    ) -> Result<Option<String>> {
        match self.begun_episode(session, viewer, series_id).await {
            Ok(Some(begun)) => return Ok(Some(begun)),
            Ok(None) => {}
            Err(error) => eprintln!("an episode in progress was not found: {error}"),
        }
        let upstream = self.require_upstream()?;
        upstream.next_episode(viewer, series_id).await
    }
}

/// How a title is known when the catalog may not have a number for it.
fn key(item: &LibraryItem) -> String {
    item.title().map_or_else(|| item.id.clone(), Title::key)
}

/// What every card about something new says.
fn new_card(item: &LibraryItem, session: &Session, desk: &Desk, ratings: &Ratings) -> Value {
    let is_show = item.kind == "Series";
    let title = item.title();
    let ready = item.recursive_item_count.unwrap_or(0);
    let mut card = json!({
        "itemId": item.id,
        "kind": if is_show { MediaType::Tv } else { MediaType::Movie },
        "mediaType": if is_show { MediaType::Tv } else { MediaType::Movie },
        "tmdbId": title.map(|title| title.tmdb_id),
        "title": item.name,
        "year": item.production_year,
        "posterUrl": item.has_image("Primary").then(|| image(item, "Primary", 342)),
        "addedAt": item.added_at(),
        "played": item.seen().played,
        "addedByYou": title.is_some_and(|title| desk.is_theirs(&session.user_id, title)),
        "ratings": title.and_then(|title| ratings.get(&title)),
    });
    if is_show {
        let out = title
            .and_then(|title| desk.episodes_out(title))
            .unwrap_or(0);
        let total = out.max(ready);
        card["readyEpisodes"] = json!(ready);
        card["totalEpisodes"] = json!(total);
        card["partial"] = json!(ready < total);
    }
    if let Some(title) = title {
        desk.card_arrival(&mut card, title, ready);
    }
    // Only ever set for the owner.
    if let Some(names) = title.and_then(|title| desk.added_by(session, title, false)) {
        card["addedBy"] = json!(names);
    }
    card
}

type Ratings = HashMap<Title, Rating>;

fn next_card(item: &LibraryItem, shelf: &Shelf) -> Value {
    let series = item.series_id.as_deref().and_then(|id| shelf.by_id(id));
    json!({
        "itemId": item.id,
        "kind": MediaType::Tv,
        "mediaType": MediaType::Tv,
        "tmdbId": series.and_then(|series| series.title).map(|title| title.tmdb_id),
        "seriesId": item.series_id,
        "title": item.series_name.as_ref().or(item.name.as_ref()),
        "label": episode_label(item),
        "episodeName": item.name,
        "imageUrl": still(item),
        "durationMs": item.run_time_ticks.unwrap_or(0) / TICKS_PER_MS,
    })
}

pub async fn home(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let viewer = app.viewer(&session)?;
    let Some(upstream) = &app.upstream else {
        return Ok(Json(json!({
            "hero": [], "continueWatching": [], "recentlyAdded": [], "nextUp": [],
        })));
    };
    let next = async {
        // Nobody in particular has no next episode.
        if session.upstream_user_id.is_none() {
            return Vec::new();
        }
        let next = upstream.next_up(&viewer).await;
        next.unwrap_or_else(|error| {
            eprintln!("the next episodes are missing from a page: {error}");
            Vec::new()
        })
    };
    let (newest, shelf, desk, next) = tokio::join!(
        app.newest(&viewer),
        app.shelf(&viewer, false),
        app.desk(false),
        next
    );
    let (newest, shelf, desk) = (newest?, shelf?, desk?);
    let resume = app.continue_cards(&session, &viewer, &shelf).await?;

    let mut heroes: Vec<LibraryItem> = newest
        .iter()
        .filter(|item| item.has_backdrop())
        .cloned()
        .collect();
    let is_theirs = |item: &LibraryItem| {
        (item.title()).is_some_and(|title| desk.is_theirs(&session.user_id, title))
    };
    heroes = recent_for_viewer(heroes, key, is_theirs);
    heroes.truncate(HERO);
    let recent = recent_for_viewer(newest, key, |_| false);
    let asks = heroes.iter().chain(&recent).filter_map(|item| {
        Some(Ask {
            title: item.title()?,
            released: None,
            ended: false,
        })
    });
    let ratings = app.ratings(asks.collect(), PATIENCE).await;

    let hero: Vec<Value> = heroes
        .iter()
        .map(|item| {
            let mut card = new_card(item, &session, &desk, &ratings);
            card["overview"] = json!(item.overview);
            card["backdropUrl"] = json!(image(item, "Backdrop", 1920));
            card
        })
        .collect();
    let recently: Vec<Value> = recent
        .iter()
        .take(NEWEST)
        .map(|item| new_card(item, &session, &desk, &ratings))
        .collect();
    let resumed = |item: &&LibraryItem| {
        let same = |card: &Value| item.series_id.as_deref() == card["seriesId"].as_str();
        item.series_id.is_some() && resume.iter().any(same)
    };
    let next: Vec<Value> = next
        .iter()
        .filter(|item| !resumed(item))
        .map(|item| next_card(item, &shelf))
        .collect();
    Ok(Json(json!({
        "hero": hero,
        "continueWatching": resume,
        "recentlyAdded": recently,
        "nextUp": next,
    })))
}

/// Every film and show there is, by name. A show is on it from its first episode.
pub async fn library(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let viewer = app.viewer(&session)?;
    let Some(upstream) = &app.upstream else {
        return Ok(Json(json!({ "items": [] })));
    };
    let query = [
        ("recursive", "true"),
        ("includeItemTypes", "Movie,Series"),
        ("sortBy", "SortName"),
        (
            "fields",
            "ProviderIds,DateCreated,DateLastMediaAdded,RecursiveItemCount",
        ),
    ];
    let (mut items, desk) = tokio::try_join!(upstream.library(&viewer, &query), app.desk(false))?;
    items.retain(|item| item.kind != "Series" || item.recursive_item_count != Some(0));
    let asks = items.iter().filter_map(|item| {
        Some(Ask {
            title: item.title()?,
            released: None,
            ended: false,
        })
    });
    let ratings = app.ratings(asks.collect(), PATIENCE).await;
    let items: Vec<Value> = items
        .iter()
        .map(|item| new_card(item, &session, &desk, &ratings))
        .collect();
    Ok(Json(json!({ "items": items })))
}

pub async fn seasons(
    State(app): State<Arc<App>>,
    Path(series_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let viewer = app.viewer(&session)?;
    require_item_id(&series_id)?;
    let upstream = app.require_upstream()?;
    let (seasons, shelf, desk) = tokio::try_join!(
        upstream.seasons(&viewer, &series_id),
        app.shelf(&viewer, false),
        app.desk(false)
    )?;
    let title = shelf.by_id(&series_id).and_then(|series| series.title);
    let seasons: Vec<Value> = seasons
        .iter()
        .filter_map(|season| {
            let number = season.number?;
            let here = season
                .recursive_item_count
                .or(season.child_count)
                .unwrap_or(0);
            let unseen = season.seen().unplayed.unwrap_or(here);
            let out = title.and_then(|title| desk.season_out(title, number));
            // The shared user's watching is nobody's.
            let watched = if session.upstream_user_id.is_some() {
                here - unseen
            } else {
                0
            };
            let poster = if season.has_image("Primary") {
                image(season, "Primary", 342)
            } else {
                format!("/api/library/image/{series_id}?kind=Primary&w=342")
            };
            Some(json!({
                "seasonNumber": number,
                "name": season.name,
                "episodeCount": out.unwrap_or(0).max(here),
                "availableCount": here,
                "watchedCount": watched.max(0),
                "posterUrl": poster,
            }))
        })
        .collect();
    Ok(Json(json!({ "seriesId": series_id, "seasons": seasons })))
}

/// The same for a page that no catalog told about it.
pub async fn next_episode(
    State(app): State<Arc<App>>,
    Path(series_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let viewer = app.viewer(&session)?;
    require_item_id(&series_id)?;
    let next = app.playable_episode(&session, &viewer, &series_id).await?;
    Ok(Json(json!({ "itemId": next })))
}

pub async fn episodes(
    State(app): State<Arc<App>>,
    Path((series_id, season)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let viewer = app.viewer(&session)?;
    require_item_id(&series_id)?;
    let number = season.parse::<i64>().ok();
    let number = number.filter(|number| (0..=9_999).contains(number));
    let number = number.ok_or(Error::bad_request("bad_season", "There is no such season."))?;
    let upstream = app.require_upstream()?;
    let mut episodes = upstream
        .episodes(&viewer, &series_id, Some(&number.to_string()))
        .await?;
    // Specials can be listed between the episodes they belong to.
    episodes.retain(|episode| episode.season.is_none_or(|season| season == number));
    let answer = app
        .db
        .read(move |db| {
            episodes
                .iter()
                .map(|episode| {
                    let seen = episode.user_data.as_ref();
                    let length = episode.run_time_ticks;
                    let place = place_in(db, &session, &episode.id, length, seen)?;
                    Ok(json!({
                        "itemId": episode.id,
                        "episodeNumber": episode.number,
                        "name": episode.name,
                        "overview": episode.overview,
                        "durationMs": length.unwrap_or(0) / TICKS_PER_MS,
                        "positionMs": place.resume_ms,
                        "played": place.played,
                        "stillUrl": still(episode),
                        "airedAt": episode.premiere_date,
                    }))
                })
                .collect::<Result<Vec<Value>>>()
        })
        .await?;
    Ok(Json(json!({
        "seriesId": series_id,
        "seasonNumber": number,
        "episodes": answer,
    })))
}
