//! What a plugin on the media server tells and asks, for TVs and other apps
//! that never talk to Strimi themselves: which films were watched there, how
//! good a title is, and who asked for it.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use axum::{
    Json,
    body::Bytes,
    extract::{Query, State},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    app::App,
    auth::Me,
    bridges::{Ask, Rating},
    diary::{Viewing, log_viewing},
    error::{Error, Result},
    media::{BAD_TITLE, MediaType, Title},
    upstream::device_name,
    util::{line, moment, now, upstream_id},
};

const MOST_ITEMS: usize = 50;
/// The plugin gives up on a page of scores after two and a half seconds. A
/// bridge may take half a second more than it is given.
const SCORES_PATIENCE: Duration = Duration::from_millis(1_800);
/// And on who asked for one title after little more than half a second.
const NAMES_PATIENCE: Duration = Duration::from_millis(400);

const BAD_VIEWING: Error = Error::bad_request("bad_viewing", "That is not a finished film.");

/// The names here are the plugin's own.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Finished {
    jellyfin_user_id: String,
    jellyfin_item_id: String,
    tmdb_id: i64,
    title: String,
    year: Option<i64>,
    media_type: Option<String>,
    device_name: Option<String>,
    play_session_id: String,
    position_ticks: i64,
    runtime_ticks: i64,
    played_ticks: i64,
    pre_state: Option<WatchState>,
    finished_at: Option<String>,
}

/// What the media server knew about a film before somebody began it. It goes
/// back there as it came, so every part of it has to be there.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct WatchState {
    played: bool,
    play_count: i32,
    last_played_date: Option<String>,
    playback_position_ticks: i64,
}

impl WatchState {
    fn is_possible(&self) -> bool {
        let date = self.last_played_date.as_deref();
        self.play_count >= 0
            && self.playback_position_ticks >= 0
            && date.is_none_or(|date| moment(date).is_some())
    }
}

impl Finished {
    /// They got to nine tenths of a film, and really watched six tenths of it.
    fn is_watched(&self) -> bool {
        let [position, runtime, played] =
            [self.position_ticks, self.runtime_ticks, self.played_ticks].map(i128::from);
        self.media_type
            .as_deref()
            .is_none_or(|kind| kind == "movie")
            && runtime > 0
            && position >= 0
            && played >= 0
            && position * 100 >= runtime * 90
            && played * 100 >= runtime * 60
    }

    fn viewing(self) -> Result<Viewing> {
        if !self.pre_state.as_ref().is_none_or(WatchState::is_possible) {
            return Err(BAD_VIEWING);
        }
        let before = self.pre_state.as_ref().map(serde_json::to_string);
        let before = before
            .transpose()
            .map_err(|error| Error::Internal(error.to_string()))?;
        let name: String = self.title.trim().chars().take(200).collect();
        let device = self.device_name.filter(|name| !name.trim().is_empty());
        let finished_at = self.finished_at.as_deref().and_then(moment);
        Ok(Viewing {
            item_id: upstream_id(&self.jellyfin_item_id).ok_or(BAD_VIEWING)?,
            title: Title::new(MediaType::Movie, self.tmdb_id)?,
            name: line(&name, 200).ok_or(BAD_VIEWING)?,
            year: (self.year.filter(|year| (1_000..=9_999).contains(year)))
                .map(|year| year.to_string()),
            device: device.map(|name| device_name(&[Some(&name)])),
            play: line(&self.play_session_id, 200).ok_or(BAD_VIEWING)?,
            finished_at: finished_at
                .filter(|at| *at > 0)
                .unwrap_or(i64::MAX)
                .min(now()),
            before,
        })
    }
}

/// Writes down a film somebody finished on a TV. The plugin may send the same
/// one again, which changes nothing.
pub async fn playback(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>> {
    app.require_playback_secret(&headers)?;
    let finished: Finished = serde_json::from_slice(&body).map_err(|_| BAD_VIEWING)?;
    let refused = json!({ "accepted": false });
    if !finished.is_watched() {
        return Ok(Json(refused));
    }
    let account = finished.jellyfin_user_id.clone();
    let shared = Arc::clone(&app);
    let id = app
        .db
        .write(move |db| {
            let Some(me) = Me::of_account(db, &account)? else {
                return Ok(None);
            };
            log_viewing(db, &shared, &me, &finished.viewing()?)
        })
        .await?;
    let Some(id) = id else {
        return Ok(Json(refused));
    };
    app.finishes.notify_waiters();
    Ok(Json(json!({ "accepted": true, "id": id })))
}

/// `movie:603`, as the plugin names a title.
fn title_of(key: &str) -> Result<Title> {
    let (media_type, tmdb_id) = key.trim().split_once(':').ok_or(BAD_TITLE)?;
    Title::parse(media_type, tmdb_id)
}

impl App {
    /// Who asked for these titles, for the owner. Nobody else is told anything,
    /// whatever they may manage here, and neither is somebody unknown.
    async fn names_for(
        self: &Arc<Self>,
        account: Option<String>,
        titles: &[Title],
        patience: Duration,
    ) -> Result<HashMap<Title, String>> {
        let Some(account) = account else {
            return Ok(HashMap::new());
        };
        let me = self.db.read(move |db| Me::of_account(db, &account)).await?;
        let Some(me) = me.filter(|me| me.is_owner) else {
            return Ok(HashMap::new());
        };
        let desk = self.desk_within(patience).await?;
        let named = |title: &Title| Some((*title, desk.added_by_for(&me, *title, false)?));
        Ok(titles.iter().filter_map(named).collect())
    }
}

/// One title's scores the way the plugin reads them.
fn score(rating: Rating) -> Value {
    json!({
        "metacritic": rating.metacritic,
        "rottenTomatoes": rating.rotten_tomatoes,
        "composite": rating.score,
        "tier": rating.score.map(|score| match score {
            70.. => "good",
            50.. => "mixed",
            _ => "bad",
        }),
        "passes": rating.score.is_some_and(|score| score >= 70),
    })
}

#[derive(Deserialize)]
pub struct RatingsQuery {
    #[serde(default)]
    items: String,
    user: Option<String>,
}

/// The scores of a page of titles. One without any is left out, unless there
/// is something else to say about it.
pub async fn ratings(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(query): Query<RatingsQuery>,
) -> Result<Json<Value>> {
    app.require_playback_secret(&headers)?;
    let mut seen = HashSet::new();
    let titles: Vec<Title> = query
        .items
        .split(',')
        .filter_map(|key| title_of(key).ok())
        .filter(|title| seen.insert(*title))
        .take(MOST_ITEMS)
        .collect();
    let asks = titles.iter().map(|title| Ask {
        title: *title,
        released: app
            .caches
            .briefs
            .get(title)
            .and_then(|brief| brief.released),
        ended: false,
    });
    let (ratings, names) = tokio::join!(
        app.ratings(asks.collect(), SCORES_PATIENCE),
        app.names_for(query.user, &titles, SCORES_PATIENCE)
    );
    let names = names?;
    let mut answer = serde_json::Map::new();
    for title in titles {
        let (rating, names) = (ratings.get(&title), names.get(&title));
        if rating.is_none() && names.is_none() {
            continue;
        }
        let mut row = score(rating.copied().unwrap_or_default());
        if let Some(names) = names {
            row["addedBy"] = json!(names);
        }
        answer.insert(title.key(), row);
    }
    Ok(Json(Value::Object(answer)))
}

#[derive(Deserialize)]
pub struct AddedByQuery {
    #[serde(default)]
    item: String,
    user: Option<String>,
}

pub async fn added_by(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(query): Query<AddedByQuery>,
) -> Result<Json<Value>> {
    app.require_playback_secret(&headers)?;
    let title = title_of(&query.item)?;
    let names = app.names_for(query.user, &[title], NAMES_PATIENCE).await?;
    Ok(Json(json!({ "addedBy": names.get(&title) })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finished(position: i64, runtime: i64, played: i64, kind: Option<&str>) -> bool {
        let finished: Finished = serde_json::from_value(json!({
            "jellyfinUserId": "ada", "jellyfinItemId": "one", "tmdbId": 1, "title": "One",
            "mediaType": kind, "playSessionId": "p", "positionTicks": position,
            "runtimeTicks": runtime, "playedTicks": played,
        }))
        .unwrap();
        finished.is_watched()
    }

    #[test]
    fn a_film_has_to_be_watched_and_not_only_opened_at_its_end() {
        for (position, runtime, played, kind, expected) in [
            (900, 1_000, 600, None, true),
            (900, 1_000, 600, Some("movie"), true),
            (i64::MAX, i64::MAX, i64::MAX, None, true),
            (899, 1_000, 1_000, None, false),
            (1_000, 1_000, 599, None, false),
            (900, 0, 600, None, false),
            (-1, -1, -1, None, false),
            (900, 1_000, -1, None, false),
            (900, 1_000, 600, Some("episode"), false),
        ] {
            let watched = finished(position, runtime, played, kind);
            assert_eq!(
                watched, expected,
                "{position}/{runtime}, {played}, {kind:?}"
            );
        }
    }

    #[test]
    fn scores_are_written_the_way_the_plugin_reads_them() {
        let rating = |score, metacritic, rotten_tomatoes| Rating {
            score,
            metacritic,
            rotten_tomatoes,
        };
        for (composite, tier, passes) in [
            (100, "good", true),
            (70, "good", true),
            (69, "mixed", false),
            (50, "mixed", false),
            (49, "bad", false),
        ] {
            let row = score(rating(Some(composite), Some(1), Some(2)));
            let expected = json!({ "metacritic": 1, "rottenTomatoes": 2, "composite": composite,
                "tier": tier, "passes": passes });
            assert_eq!(row, expected);
        }
        let expected = json!({ "metacritic": 80, "rottenTomatoes": null, "composite": null,
            "tier": null, "passes": false });
        assert_eq!(score(rating(None, Some(80), None)), expected);
    }
}
