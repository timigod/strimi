//! Scores, critics and other diaries. Strimi has none of these itself. It asks
//! a private program next to it when there is one, and scores can also come
//! from MDBList. Without them everything else works the same.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
};
use rusqlite::params;
use serde::{Deserialize, Serialize, Serializer, ser::SerializeStruct};
use serde_json::{Value, json};

use crate::{
    app::App,
    catalog::{Brief, Detail},
    config::Services,
    error::{Error, Result},
    media::{MediaType, Title},
    remote::{Answer, Key, Remote, Silence, TIMEOUT},
};

const SECRET_HEADER: &str = "x-strimi-bridge-secret";
const RATED: Duration = Duration::from_secs(60 * 60 * 6);
/// A new film gets its scores soon, so not having any is not kept for long.
const UNRATED: Duration = Duration::from_secs(60 * 10);
/// MDBList counts requests by the day, and asking on only makes it worse.
const REST: Duration = Duration::from_secs(60 * 15);
const MOST_RATINGS: usize = 200;
const REVIEWS_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Bridges {
    ratings: Option<Remote>,
    reviews: Option<Remote>,
    pub diary: Option<Remote>,
    mdblist: Option<Remote>,
    tmdb: Option<Remote>,
}

/// What Metacritic and Rotten Tomatoes say, each out of a hundred.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Rating {
    pub score: Option<i64>,
    pub metacritic: Option<i64>,
    pub rotten_tomatoes: Option<i64>,
}

impl Rating {
    /// 65 parts Metacritic to 35 parts Rotten Tomatoes. One alone is no score.
    fn new(metacritic: Option<i64>, rotten_tomatoes: Option<i64>) -> Self {
        let fits = |score: &i64| (0..=100).contains(score);
        let metacritic = metacritic.filter(fits);
        let rotten_tomatoes = rotten_tomatoes.filter(fits);
        let both = metacritic.zip(rotten_tomatoes);
        Self {
            score: both.map(|(metacritic, tomatoes)| (65 * metacritic + 35 * tomatoes + 50) / 100),
            metacritic,
            rotten_tomatoes,
        }
    }

    fn is_empty(self) -> bool {
        self.metacritic.is_none() && self.rotten_tomatoes.is_none()
    }
}

impl Serialize for Rating {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let tier = self.score.map(|score| match score {
            80.. => "great",
            70.. => "good",
            _ => "low",
        });
        let mut fields = serializer.serialize_struct("Rating", 4)?;
        fields.serialize_field("score", &self.score)?;
        fields.serialize_field("tier", &tier)?;
        fields.serialize_field("metacritic", &self.metacritic)?;
        fields.serialize_field("rottenTomatoes", &self.rotten_tomatoes)?;
        fields.end()
    }
}

/// A title to be scored. When it came out decides how often to look again.
#[derive(Clone, Debug)]
pub struct Ask {
    pub title: Title,
    pub released: Option<String>,
    pub ended: bool,
}

impl From<&Brief> for Ask {
    fn from(brief: &Brief) -> Self {
        Self {
            title: brief.title,
            released: brief.released.clone(),
            ended: false,
        }
    }
}

impl Bridges {
    pub fn new(services: &Services, client: &reqwest::Client) -> Self {
        let bridge = |name, base: &Option<url::Url>| {
            let key = services.bridge_secret.clone();
            let key = key.map_or(Key::None, |secret| Key::Header(SECRET_HEADER, secret));
            Some(Remote::new(name, client, base.clone()?, key))
        };
        let keyed = |name, base: &url::Url, field, key: &Option<crate::config::Secret>| {
            let key = Key::Query(field, key.clone()?);
            Some(Remote::new(name, client, base.clone(), key))
        };
        Self {
            ratings: bridge("the ratings bridge", &services.ratings_bridge),
            reviews: bridge("the reviews bridge", &services.reviews_bridge),
            diary: bridge("the diary bridge", &services.diary_bridge),
            mdblist: keyed(
                "MDBList",
                &services.mdblist_url,
                "apikey",
                &services.mdblist_key,
            ),
            tmdb: keyed("TMDB", &services.tmdb_url, "api_key", &services.tmdb_key),
        }
    }

    pub(crate) async fn probe_ratings(&self) -> Option<Result<(), String>> {
        let remote = self.ratings.as_ref()?;
        let result = ratings_batch(remote, &[], Duration::from_secs(2)).await;
        Some(match result {
            Err(_) => Err("no_response".into()),
            Ok(answer) if answer.status != StatusCode::OK => {
                Err(format!("http_{}", answer.status.as_u16()))
            }
            Ok(answer) => {
                let body = answer.body;
                let empty_batch = body["ratings"]
                    .as_object()
                    .is_some_and(|rows| rows.is_empty());
                let flags = ["complete", "degraded"]
                    .iter()
                    .all(|key| body.get(key).is_none_or(Value::is_boolean));
                // Older bridges report the number of pending lookups.
                let pending = body
                    .get("inFlight")
                    .is_none_or(|v| v.is_boolean() || v.is_u64());
                if empty_batch && flags && pending {
                    Ok(())
                } else {
                    Err("invalid_response".into())
                }
            }
        })
    }

    /// Where scores come from, by the name the app is told.
    pub fn ratings_provider(&self) -> Option<&'static str> {
        match (&self.ratings, &self.mdblist) {
            (Some(_), _) => Some("bridge"),
            (None, Some(_)) => Some("mdblist"),
            (None, None) => None,
        }
    }

    pub fn review_sources(&self) -> Vec<&'static str> {
        let mut sources = vec!["friends"];
        if self.tmdb.is_some() {
            sources.push("tmdb");
        }
        if self.reviews.is_some() {
            sources.push("critics");
        }
        sources
    }
}

/// Scores to display, and whether this batch needs no further lookup.
type Scores = (HashMap<Title, Rating>, bool);

async fn ratings_batch(
    remote: &Remote,
    asks: &[Ask],
    budget: Duration,
) -> std::result::Result<Answer, Silence> {
    let items: Vec<Value> = asks
        .iter()
        .map(|ask| {
            let mut item = json!({
                "mediaType": ask.title.media_type,
                "id": ask.title.tmdb_id,
                "ended": ask.ended,
            });
            if let Some(released) = &ask.released {
                item["released"] = json!(released);
            }
            item
        })
        .collect();
    let body = json!({ "items": items, "budgetMs": budget.as_millis() as u64 });
    remote
        .send(
            Method::POST,
            "internal/ratings/batch",
            &[],
            Some(&body),
            budget,
        )
        .await
}

async fn ask_bridge(remote: &Remote, asks: &[Ask], budget: Duration) -> Option<Scores> {
    let answer = ratings_batch(remote, asks, budget).await.ok()?;
    if !answer.status.is_success() {
        eprintln!("the ratings bridge answered {}", answer.status);
        return None;
    }
    let rows = answer.body["ratings"].as_object()?;
    let mut valid = true;
    let found = asks.iter().filter_map(|ask| {
        let Some(row) = rows.get(&ask.title.key()) else {
            valid = false;
            return None;
        };
        if row.is_null() {
            return None;
        }
        if !row.is_object()
            || !["metacritic", "rottenTomatoes"].iter().all(|key| {
                row.get(*key).is_some_and(Value::is_null)
                    || row[*key]
                        .as_f64()
                        .is_some_and(|v| (0.0..=100.0).contains(&v))
            })
        {
            valid = false;
            return None;
        }
        let part = |name: &str| row[name].as_f64().map(|score| score.round() as i64);
        Some((
            ask.title,
            Rating::new(part("metacritic"), part("rottenTomatoes")),
        ))
    });
    let found = found.collect();
    let complete = valid
        && answer.body.get("complete").is_none_or(|v| v == true)
        && answer.body.get("degraded").is_none_or(|v| v == false)
        && answer
            .body
            .get("inFlight")
            .is_none_or(|v| v == false || v.as_u64() == Some(0));
    Some((found, complete))
}

async fn ask_mdblist(app: &App, asks: &[Ask], budget: Duration) -> Option<Scores> {
    let remote = app.bridges.mdblist.as_ref()?;
    if app.caches.resting.get(&()).is_some() {
        return None;
    }
    let mut found = HashMap::new();
    let until = Instant::now() + budget;
    for (media_type, kind) in [(MediaType::Movie, "movie"), (MediaType::Tv, "show")] {
        let ids: Vec<i64> = asks
            .iter()
            .filter(|ask| ask.title.media_type == media_type)
            .map(|ask| ask.title.tmdb_id)
            .collect();
        if ids.is_empty() {
            continue;
        }
        let left = until.saturating_duration_since(Instant::now());
        let path = format!("tmdb/{kind}/");
        let body = json!({ "ids": ids });
        let answer = remote
            .send(Method::POST, &path, &[], Some(&body), left)
            .await
            .ok()?;
        if answer.status == StatusCode::TOO_MANY_REQUESTS {
            app.caches.resting.put_for((), (), REST);
        }
        if !answer.status.is_success() {
            eprintln!("MDBList answered {}", answer.status);
            return None;
        }
        for row in answer.body.as_array()? {
            let id = row["ids"]["tmdb"].as_i64().or(row["id"].as_i64());
            let Some(id) = id.filter(|id| ids.contains(id)) else {
                continue;
            };
            let part = |name: &str| {
                let mut parts = row["ratings"].as_array().into_iter().flatten();
                let part = parts.find(|part| part["source"] == name)?;
                Some(part["value"].as_f64()?.round() as i64)
            };
            let title = Title {
                media_type,
                tmdb_id: id,
            };
            found.insert(title, Rating::new(part("metacritic"), part("tomatoes")));
        }
    }
    Some((found, true))
}

impl App {
    pub fn has_ratings(&self) -> bool {
        self.bridges.ratings_provider().is_some()
    }

    /// The scores of these titles, as far as they are known in time. Each batch
    /// gets its own deadline, including on a cold library scan.
    pub async fn ratings(&self, asks: Vec<Ask>, budget: Duration) -> HashMap<Title, Rating> {
        self.rating_page(asks, budget).await.0
    }

    pub async fn rating_page(&self, asks: Vec<Ask>, budget: Duration) -> Scores {
        if !self.has_ratings() {
            return (HashMap::new(), true);
        }
        let mut found = HashMap::new();
        let mut seen = HashSet::new();
        let mut unknown = Vec::new();
        for ask in asks {
            match self.caches.ratings.get(&ask.title) {
                Some(rating) => {
                    found.insert(ask.title, rating);
                }
                None if seen.insert(ask.title) => unknown.push(ask),
                None => {}
            }
        }
        // The bridge limit is per request. Commit each healthy batch before
        // advancing so retries skip it even if a later request fails.
        let mut resolved = true;
        for batch in unknown.chunks(MOST_RATINGS) {
            if budget.is_zero() {
                resolved = false;
                break;
            }
            let answer = match &self.bridges.ratings {
                Some(remote) => ask_bridge(remote, batch, budget).await,
                None => ask_mdblist(self, batch, budget).await,
            };
            let Some((answer, complete)) = answer else {
                resolved = false;
                break;
            };
            if complete {
                for ask in batch {
                    let rating = answer.get(&ask.title).copied().unwrap_or_default();
                    let ttl = if rating.is_empty() { UNRATED } else { RATED };
                    self.caches.ratings.put_for(ask.title, rating, ttl);
                }
            }
            // Flagged values can still be displayed, but must be retried.
            resolved &= complete;
            found.extend(answer);
        }
        found.retain(|_, rating| !rating.is_empty());
        (found, resolved)
    }
}

#[derive(Deserialize)]
pub struct ReviewQuery {
    #[serde(default)]
    season: String,
    #[serde(default)]
    retry: String,
}

/// What friends here, people on TMDB and the critics wrote about a title.
pub async fn reviews(
    State(app): State<Arc<App>>,
    Path((media_type, tmdb_id)): Path<(String, String)>,
    Query(query): Query<ReviewQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    app.require_session(&headers).await?;
    let title = Title::parse(&media_type, &tmdb_id)?;
    let season = match query.season.as_str() {
        "" => None,
        text => {
            let season = text.parse::<u32>().ok().filter(|n| (1..=99).contains(n));
            let season = season.filter(|_| !title.is_movie());
            Some(season.ok_or(Error::bad_request("bad_season", "There is no such season."))?)
        }
    };
    let (friends, tmdb, critics) = tokio::join!(
        friend_reviews(&app, title),
        tmdb_reviews(&app, title),
        critics(&app, title, season, query.retry == "1")
    );
    Ok(Json(json!({
        "friends": friends?,
        "tmdb": tmdb,
        "critics": critics,
    })))
}

/// Only what somebody chose to show, and never which device or when they wrote it.
async fn friend_reviews(app: &App, title: Title) -> Result<Vec<Value>> {
    app.db
        .read(move |db| {
            Ok(db
                .prepare_cached(
                    "SELECT d.id, u.name, d.rating, d.liked, d.review_text, d.contains_spoilers,
                       d.watched_date
                     FROM diary_entries d JOIN users u ON u.id = d.user_id
                     WHERE d.media_type = ?1 AND d.tmdb_id = ?2 AND d.review_published = 1
                       AND d.review_text IS NOT NULL AND d.undone_at IS NULL
                       AND u.revoked_at IS NULL AND u.role <> 'guest'
                     ORDER BY d.watched_date DESC, d.updated_at DESC LIMIT 100",
                )?
                .query_map(params![title.media_type.as_str(), title.tmdb_id], |row| {
                    Ok(json!({
                        "id": row.get::<_, String>(0)?,
                        "reviewer": row.get::<_, String>(1)?,
                        "rating": row.get::<_, Option<f64>>(2)?,
                        "liked": row.get::<_, bool>(3)?,
                        "reviewText": row.get::<_, String>(4)?,
                        "containsSpoilers": row.get::<_, bool>(5)?,
                        "watchedDate": row.get::<_, String>(6)?,
                    }))
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await
}

async fn tmdb_reviews(app: &App, title: Title) -> Vec<Value> {
    let Some(remote) = &app.bridges.tmdb else {
        return Vec::new();
    };
    let path = format!("{}/{}/reviews", title.media_type.as_str(), title.tmdb_id);
    // One source being down is no reason to hide the others.
    let Ok(answer) = remote.get::<Value>(&path, &[("page", "1")]).await else {
        return Vec::new();
    };
    let rows = answer["results"].as_array().into_iter().flatten();
    rows.filter_map(|row| {
        let text: String = row["content"]
            .as_str()?
            .trim()
            .chars()
            .take(10_000)
            .collect();
        let id = row["id"].as_str()?;
        let author = row["author"].as_str().unwrap_or_default().trim();
        let day = row["created_at"].as_str().and_then(|date| date.get(..10));
        (!text.is_empty()).then(|| {
            json!({
                "id": id,
                "author": if author.is_empty() { "Somebody on TMDB" } else { author },
                // Theirs are out of ten.
                "rating": row["author_details"]["rating"].as_f64().map(|rating| rating / 2.0),
                "reviewText": text,
                "writtenAt": day,
                "url": crate::util::is_url_safe(id, 64)
                    .then(|| format!("https://www.themoviedb.org/review/{id}")),
            })
        })
    })
    .take(20)
    .collect()
}

async fn critics(app: &Arc<App>, title: Title, season: Option<u32>, retry: bool) -> Value {
    let none = json!({ "available": false });
    let Some(remote) = &app.bridges.reviews else {
        return none;
    };
    // The bridge finds a title by its name.
    let Ok(Detail { brief, ended, .. }) = app.detail(title).await else {
        return none;
    };
    let season = season.map(|season| season.to_string());
    let mut query = vec![("title", brief.name.as_str())];
    let optional = [
        ("year", brief.year.as_deref()),
        ("released", brief.released.as_deref()),
        ("ended", ended.then_some("1")),
        ("season", season.as_deref()),
        ("retry", retry.then_some("1")),
    ];
    query.extend(
        optional
            .into_iter()
            .filter_map(|(name, value)| Some((name, value?))),
    );
    let path = format!(
        "internal/reviews/{}/{}",
        title.media_type.as_str(),
        title.tmdb_id
    );
    let answer = remote
        .send(Method::GET, &path, &query, None, REVIEWS_TIMEOUT)
        .await;
    match answer {
        Ok(answer) if answer.status.is_success() && answer.body.is_object() => {
            let mut critics = json!({ "available": true });
            for name in ["unreleased", "metacritic", "rottenTomatoes"] {
                if let Some(part) = answer.body.get(name) {
                    critics[name] = part.clone();
                }
            }
            critics
        }
        Ok(answer) => {
            eprintln!("the reviews bridge answered {}", answer.status);
            none
        }
        Err(Silence { .. }) => none,
    }
}

const NO_DIARY_SYNC: Error = Error::new(
    StatusCode::SERVICE_UNAVAILABLE,
    "no_diary_sync",
    "This Strimi does not sync with other diaries.",
);
const DIARY_SILENT: Error = Error::new(
    StatusCode::BAD_GATEWAY,
    "diary_sync_unavailable",
    "Letterboxd could not be reached. Try again.",
);

impl App {
    pub fn require_diary_bridge(&self) -> Result<&Remote> {
        self.bridges.diary.as_ref().ok_or(NO_DIARY_SYNC)
    }

    /// One call about somebody's other diary. The bridge only ever hears the
    /// id Strimi has for them, and `userId` is never taken from a browser.
    async fn ask_diary(
        &self,
        method: Method,
        route: &str,
        user_id: &str,
        mut body: Value,
    ) -> Result<Answer> {
        let remote = self.require_diary_bridge()?;
        let path = format!("internal/letterboxd/{route}");
        let answer = if method == Method::GET {
            let query = [("userId", user_id)];
            remote.send(method, &path, &query, None, TIMEOUT).await
        } else {
            body["userId"] = json!(user_id);
            // Signing in over there can take a while.
            let patience = Duration::from_secs(30);
            remote.send(method, &path, &[], Some(&body), patience).await
        };
        answer.map_err(|_| DIARY_SILENT)
    }
}

/// Passes on what the bridge said, in the shape every refusal here has. Being
/// refused by the bridge never looks like having to sign in to Strimi.
fn relay(answer: Answer) -> Response {
    if answer.status.is_success() {
        let body = if answer.body.is_object() {
            answer.body
        } else {
            json!({ "ok": true })
        };
        return Json(body).into_response();
    }
    let theirs = matches!(answer.status.as_u16(), 400 | 404 | 409 | 422 | 429);
    let said = answer.body["message"].as_str().filter(|_| theirs);
    let Some(message) = said else {
        eprintln!("the diary bridge answered {}", answer.status);
        return if answer.status == StatusCode::SERVICE_UNAVAILABLE {
            NO_DIARY_SYNC.into_response()
        } else {
            DIARY_SILENT.into_response()
        };
    };
    let message: String = message.chars().take(300).collect();
    let body = json!({ "error": { "code": "diary_sync_refused", "message": message } });
    (answer.status, Json(body)).into_response()
}

pub async fn sync_status(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response> {
    let session = app.require_session(&headers).await?;
    let answer = app.ask_diary(Method::GET, "status", &session.user_id, json!({}));
    Ok(relay(answer.await?))
}

/// Goes straight through to the bridge. Strimi keeps neither of the two.
#[derive(Deserialize)]
pub struct Credentials {
    username: String,
    password: String,
}

pub async fn sync_connect(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Credentials>,
) -> Result<Response> {
    let session = app.require_session(&headers).await?;
    let long = |text: &str| text.is_empty() || text.len() > 500;
    if long(body.username.trim()) || long(&body.password) {
        return Err(Error::bad_request(
            "bad_sign_in",
            "Enter your Letterboxd username and password.",
        ));
    }
    let sign_in = json!({ "username": body.username.trim(), "password": body.password });
    App::to_the_end(async move {
        let answer = app
            .ask_diary(Method::POST, "connect", &session.user_id, sign_in)
            .await?;
        let connected = answer.body["connected"] == true;
        let auto_on = answer.body["autoLog"] != false;
        if answer.status.is_success() && connected {
            app.send_failed_entries(session.user_id, auto_on).await?;
        }
        Ok(relay(answer))
    })
    .await
}

pub async fn sync_disconnect(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response> {
    let session = app.require_session(&headers).await?;
    let answer = app.ask_diary(Method::POST, "disconnect", &session.user_id, json!({}));
    Ok(relay(answer.await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SyncSettings {
    auto_log: bool,
}

pub async fn sync_settings(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<SyncSettings>,
) -> Result<Response> {
    let session = app.require_session(&headers).await?;
    let settings = json!({ "autoLog": body.auto_log });
    let answer = app.ask_diary(Method::PATCH, "settings", &session.user_id, settings);
    Ok(relay(answer.await?))
}

/// How bringing one entry up to date over there went.
#[derive(Debug, Eq, PartialEq)]
pub enum Synced {
    Done(Option<String>),
    /// They have no other diary, or do not want this one in it.
    NotWanted,
    /// Worth another try, perhaps only after so many seconds.
    Later(Option<i64>),
    /// Not worth one, with what to tell them.
    Failed(String),
}

const UNCONFIRMED: &str =
    "Strimi could not confirm whether this was saved to Letterboxd. Check your diary there.";
const NOT_TAKEN_OUT: &str = "Letterboxd did not take this film out. Check your diary there.";
const NOT_SENT: &str = "Connect Letterboxd again to send this film.";
const NOT_CONNECTED: &str = "Connect Letterboxd again to take this film out there too.";

impl App {
    /// Writes an entry to the other diary, or takes it out again when `entry`
    /// is none. `wanted` skips asking whether they want that at all.
    pub async fn sync_diary(
        &self,
        user_id: &str,
        entry_id: &str,
        remote_id: Option<&str>,
        entry: Option<Value>,
        wanted: bool,
    ) -> Synced {
        let Some(remote) = &self.bridges.diary else {
            return Synced::NotWanted;
        };
        if entry.is_none() && remote_id.is_none() {
            return Synced::Done(None);
        }
        let leaving = entry.is_none();
        let status = self.ask_diary(Method::GET, "status", user_id, json!({}));
        match status.await {
            Ok(status) if status.status.is_success() => {
                let status = status.body;
                let auto = status["autoLog"] == true || wanted || remote_id.is_some();
                let connected = status["connected"] == true;
                if leaving && !connected {
                    // Its copy is still there, so this is no time to say it is done.
                    return Synced::Failed(NOT_CONNECTED.into());
                }
                let signed_out = matches!(status["status"].as_str(), Some("expired" | "reconnect"));
                if !connected && (wanted || (signed_out && auto)) {
                    return Synced::Failed(NOT_SENT.into());
                }
                if !connected || !auto {
                    return Synced::NotWanted;
                }
            }
            _ => return Synced::Later(None),
        }
        let (route, body) = match entry {
            Some(mut entry) => {
                entry["remoteEntryId"] = json!(remote_id);
                ("sync", json!({ "userId": user_id, "entry": entry }))
            }
            None => (
                "undo",
                json!({ "userId": user_id, "entryId": entry_id, "remoteEntryId": remote_id }),
            ),
        };
        let path = format!("internal/letterboxd/{route}");
        // The bridge asks Letterboxd several things, one after the other.
        let patience = Duration::from_secs(60);
        let answer = remote
            .send(Method::POST, &path, &[], Some(&body), patience)
            .await;
        let answer = match answer {
            Ok(answer) => answer,
            // Changing an entry twice comes to the same. Making one twice does not.
            Err(Silence { may_have_arrived }) if may_have_arrived && remote_id.is_none() => {
                return Synced::Failed(UNCONFIRMED.into());
            }
            Err(_) => return Synced::Later(None),
        };
        if answer.status.is_success() && answer.body["ok"] != false {
            let id = answer.body["remoteEntryId"].as_str().map(str::to_owned);
            return Synced::Done(if leaving {
                None
            } else {
                id.or_else(|| remote_id.map(str::to_owned))
            });
        }
        let again = if leaving {
            match answer.status.as_u16() {
                // Whatever took it out before, it is out.
                404 | 410 => return Synced::Done(None),
                // Taking it out twice comes to the same, so any fault is worth a try.
                408 | 429 | 500.. => true,
                200..300 => answer.body["retryable"] == true,
                _ => false,
            }
        } else {
            answer.body["retryable"] == true
                || (remote_id.is_some()
                    && answer.body["retryable"] != false
                    && matches!(answer.status.as_u16(), 408 | 429 | 500..))
        };
        if again {
            return Synced::Later(answer.retry_after);
        }
        let unsaid = if leaving { NOT_TAKEN_OUT } else { UNCONFIRMED };
        let said = answer.body["message"].as_str().unwrap_or(unsaid);
        Synced::Failed(said.chars().take(300).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_score_needs_both() {
        let score = |metacritic, tomatoes| Rating::new(metacritic, tomatoes).score;
        assert_eq!(score(Some(80), Some(90)), Some(84));
        assert_eq!(score(Some(73), Some(64)), Some(70));
        assert_eq!(score(Some(80), None), None);
        assert_eq!(score(Some(101), Some(90)), None);
        let shown = serde_json::to_value(Rating::new(Some(80), Some(90))).unwrap();
        assert_eq!(
            shown,
            json!({ "score": 84, "tier": "great", "metacritic": 80, "rottenTomatoes": 90 })
        );
        assert!(Rating::new(None, Some(-1)).is_empty());
    }
}
