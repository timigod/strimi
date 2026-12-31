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
    continue_watching::still,
    error::{Error, Result},
    library::{place_in, require_item_id},
    media::{MediaType, Title},
    next_episode::{Next, Series},
    requests::Desk,
    upstream::{LibraryItem, Viewer},
};

const TICKS_PER_MS: i64 = 10_000;
const HERO: usize = 6;
const NEWEST: usize = 32;
/// How long to wait for one batch of scores.
const RATINGS_BATCH_TIMEOUT: Duration = Duration::from_millis(1_200);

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
}

/// How a title is known when the catalog may not have a number for it.
fn key(item: &LibraryItem) -> String {
    item.title().map_or_else(|| item.id.clone(), Title::key)
}

/// What every card about something new says.
fn new_card(
    item: &LibraryItem,
    session: &Session,
    desk: &Desk,
    ratings: &Ratings,
    shelf: &crate::shelf::Shelf,
) -> Value {
    let is_show = item.kind == "Series";
    let title = item.title();
    let ready = shelf
        .by_id(&item.id)
        .map_or_else(|| item.recursive_item_count.unwrap_or(0), |i| i.episodes);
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

async fn next_card(series: &Series<'_>, id: &str) -> Option<Value> {
    let parent = series.shelf.by_id(id)?;
    let mut card = json!({"kind":"tv","mediaType":"tv","seriesId":id,"title":parent.name,
        "tmdbId":parent.title.map(|t|t.tmdb_id)});
    match series.next(id, None).await.ok()? {
        Next::Ready(item) => {
            card["itemId"] = json!(item.item_id);
            card["label"] = json!(format!("S{} E{}", item.season_number, item.episode_number));
            card["episodeName"] = json!(item.title);
            card["imageUrl"] = json!(item.still_url);
            card["durationMs"] = json!(item.duration_ms);
            card["playable"] = json!(true);
        }
        Next::Blocked(gap) => {
            card["playable"] = json!(false);
            card["label"] = json!(format!("S{} E{}", gap.season_number, gap.episode_number));
            card["imageUrl"] = json!(format!("/api/library/image/{id}?kind=Backdrop&w=640"));
            card["gap"] = json!({"seasonNumber":gap.season_number,"episodeNumber":gap.episode_number,"phase":gap.phase});
        }
        _ => return None,
    }
    Some(card)
}

pub async fn home(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let viewer = app.viewer(&session)?;
    let Some(upstream) = &app.upstream else {
        return Ok(Json(json!({
            "hero": [], "continueWatching": [], "recentlyAdded": [], "nextUp": [], "ratingsUnavailable": false,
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
    let mut recent = recent_for_viewer(newest, key, is_theirs);
    recent.truncate(NEWEST);
    let asks = heroes.iter().chain(&recent).filter_map(|item| {
        Some(Ask {
            title: item.title()?,
            released: None,
            ended: false,
        })
    });
    let (ratings, complete) = app.rating_page(asks.collect(), RATINGS_BATCH_TIMEOUT).await;

    let hero: Vec<Value> = heroes
        .iter()
        .map(|item| {
            let mut card = new_card(item, &session, &desk, &ratings, &shelf);
            card["overview"] = json!(item.overview);
            card["backdropUrl"] = json!(image(item, "Backdrop", 1920));
            card
        })
        .collect();
    let recently: Vec<Value> = recent
        .iter()
        .map(|item| new_card(item, &session, &desk, &ratings, &shelf))
        .collect();
    let series = Series {
        app: &app,
        session: &session,
        viewer: &viewer,
        shelf: &shelf,
        desk: &desk,
    };
    let mut seen = std::collections::HashSet::new();
    let mut ids = next
        .iter()
        .filter_map(|hint| hint.series_id.as_deref())
        .map(|id| shelf.visible_id(id))
        .filter(|id| seen.insert(*id) && !resume.iter().any(|card| card["seriesId"] == *id));
    let mut next = vec![];
    // NextUp supplies only the order of the shows. Bound the extra reads and
    // keep the rest of Home available if a listing stalls.
    let read = async {
        while let Some(id) = ids.next() {
            let second = ids.next();
            let (one, two) = tokio::join!(next_card(&series, id), async {
                match second {
                    Some(id) => next_card(&series, id).await,
                    None => None,
                }
            });
            next.extend(one);
            next.extend(two);
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(2), read).await;
    Ok(Json(json!({
        "hero": hero,
        "ratingsUnavailable": !complete,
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
        return Ok(Json(json!({ "items": [], "ratingsUnavailable": false })));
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
    let ((mut items, _), desk, shelf) = tokio::try_join!(
        upstream.library_snapshot(&viewer, "Items", &query),
        app.desk(false),
        app.shelf(&viewer, false)
    )?;
    let mut seen = std::collections::HashSet::new();
    items.retain(|item| {
        (item.kind != "Series" || item.recursive_item_count != Some(0)) && seen.insert(key(item))
    });
    let asks = items.iter().filter_map(|item| {
        Some(Ask {
            title: item.title()?,
            released: None,
            ended: false,
        })
    });
    let ((ratings, complete), ()) = tokio::join!(
        app.rating_page(asks.collect(), RATINGS_BATCH_TIMEOUT),
        app.library_aliases(items.iter().filter_map(LibraryItem::title).collect())
    );
    let items: Vec<Value> = items
        .iter()
        .map(|item| {
            let mut card = new_card(item, &session, &desk, &ratings, &shelf);
            if let Some(brief) = item.title().and_then(|t| app.caches.briefs.get(&t)) {
                card["aliases"] = json!(brief.aliases);
            }
            card
        })
        .collect();
    Ok(Json(
        json!({ "items": items, "ratingsUnavailable": !complete }),
    ))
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
    let (shelf, desk) = tokio::try_join!(app.shelf(&viewer, false), app.desk(false))?;
    let seasons = shelf.seasons(upstream, &viewer, &series_id).await?;
    let title = shelf.by_id(&series_id).and_then(|series| series.title);
    let seasons: Vec<Value> = seasons
        .iter()
        .filter_map(|season| {
            let number = season.number?;
            let file_count = season
                .recursive_item_count
                .or(season.child_count)
                .unwrap_or(0);
            let unseen = season.seen().unplayed.unwrap_or(file_count);
            let (here, played) = shelf
                .by_id(&series_id)
                .and_then(|item| item.seasons.get(&number))
                .copied()
                .unwrap_or((file_count, file_count - unseen));
            let out = title.and_then(|title| desk.season_out(title, number));
            // The shared user's watching is nobody's.
            let watched = if session.upstream_user_id.is_some() {
                played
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
    let (shelf, desk) = tokio::try_join!(app.shelf(&viewer, false), app.desk(false))?;
    let next = Series {
        app: &app,
        session: &session,
        viewer: &viewer,
        shelf: &shelf,
        desk: &desk,
    }
    .play(&series_id, None)
    .await?;
    Ok(Json(json!({ "itemId": next.id(), "nextGap":next.gap() })))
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
    let (shelf, desk) = tokio::try_join!(app.shelf(&viewer, false), app.desk(false))?;
    let mut episodes = shelf
        .episodes(upstream, &viewer, &series_id, Some(&number.to_string()))
        .await?;
    // Specials can be listed between the episodes they belong to.
    episodes.retain(|episode| episode.season.is_none_or(|season| season == number));
    let missing = Series {
        app: &app,
        session: &session,
        viewer: &viewer,
        shelf: &shelf,
        desk: &desk,
    }
    .missing(&series_id, number, &episodes)
    .await;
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
                        "episodeNumberEnd": episode.end_number(),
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
        "missingEpisodes": missing,
    })))
}
