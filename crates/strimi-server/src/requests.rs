//! Asking for titles that are not here yet: who asked, how far along each one
//! is, and how many somebody may have waiting before they start one.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::OwnedMutexGuard;

use crate::{
    app::App,
    attribution::{format_added_by, has_started},
    auth::{Me, Session},
    catalog::{Brief, Detail, MediaInfo},
    downloads::{Film, Show},
    error::{Error, Result},
    media::{MediaType, Title},
    progress::{
        Facts, Phase, Progress, Said, Transfer, at_limit, limit_message, progress, time_span,
        transfer_state,
    },
    remote::{Remote, TIMEOUT, UNAVAILABLE},
    shelf::Shelf,
    upstream::Viewer,
    util::{now, today, unix_time, upstream_id},
};

/// How long one title has to rest before it is looked for again.
pub const RETRY_SECONDS: i64 = 60;
const PAGE: usize = 100;
const MAX_PAGES: usize = 1_000;
/// A title that has been ready this long is no longer news.
const NEWS_SECONDS: i64 = 60 * 60 * 24 * 14;
const SHOWN: usize = 100;
const ARRIVALS: Duration = Duration::from_secs(60);

// How the program that takes requests numbers its states.
const DECLINED: i64 = 3;
const FAILED: i64 = 4;
const BLOCKED: i64 = 6;
const DELETED: i64 = 7;
const PARTIAL: i64 = 4;
const AVAILABLE: i64 = 5;

const BUSY: Error = Error::new(
    StatusCode::CONFLICT,
    "title_busy",
    "This title is being updated. Try again in a moment.",
);
pub(crate) const NOT_ASKED: Error = Error::new(
    StatusCode::NOT_FOUND,
    "not_requested",
    "Nobody has asked for that title.",
);
const NOT_YOURS: Error = Error::new(
    StatusCode::FORBIDDEN,
    "not_yours",
    "Only the person who asked for this can cancel it.",
);
pub(crate) const ALREADY_HERE: Error = Error::new(
    StatusCode::CONFLICT,
    "already_here",
    "This title is already here, so it cannot be cancelled.",
);
const MEMBERS_ONLY: Error = Error::new(
    StatusCode::FORBIDDEN,
    "members_only",
    "Guests cannot ask for titles.",
);
const TOO_SOON: Error = Error::new(
    StatusCode::TOO_MANY_REQUESTS,
    "checked_recently",
    "Already checked recently. Try again in a moment.",
);
const NOT_OUT: Error = Error::new(StatusCode::CONFLICT, "not_out_yet", "This is not out yet.");
const BAD_SEASONS: Error = Error::bad_request("bad_seasons", "Choose seasons this show has.");

/// Lets one thing at a time happen to a person or a title.
#[derive(Default)]
pub struct Turns(Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>);

impl Turns {
    fn door(&self, name: String) -> Arc<tokio::sync::Mutex<()>> {
        let mut doors = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(door) = doors.get(&name).and_then(Weak::upgrade) {
            return door;
        }
        doors.retain(|_, door| door.strong_count() > 0);
        let door = Arc::new(tokio::sync::Mutex::new(()));
        doors.insert(name, Arc::downgrade(&door));
        door
    }

    pub async fn wait(&self, name: String) -> OwnedMutexGuard<()> {
        self.door(name).lock_owned().await
    }

    pub fn try_take(&self, name: String) -> Option<OwnedMutexGuard<()>> {
        self.door(name).try_lock_owned().ok()
    }

    pub fn title(&self, title: Title) -> Result<OwnedMutexGuard<()>> {
        self.try_take(title.key()).ok_or(BUSY)
    }
}

/// Everything asked for about one title, as the other program has it.
#[derive(Clone, Debug, Default)]
pub struct Order {
    /// Account on the media server, when, and whether it was Strimi asking.
    askers: Vec<(String, i64, bool)>,
    /// No attempt is still open, and the last ones did not work.
    failed: bool,
    status: i64,
    requested_at: i64,
    pub seasons: BTreeSet<i64>,
    pub(crate) refilling: bool,
    pub(crate) publishing: bool,
    pub(crate) queued: bool,
    transfers: Vec<Transfer>,
}

/// What the other programs said last.
#[derive(Default)]
pub struct Board {
    native: bool,
    orders_complete: bool,
    films_complete: bool,
    shows_complete: bool,
    /// None when there is no such program, or when it did not answer.
    orders: Option<HashMap<Title, Order>>,
    films: Option<HashMap<i64, Film>>,
    shows: Option<HashMap<i64, Show>>,
}

impl Board {
    pub(crate) fn native(
        orders: HashMap<Title, Order>,
        films: HashMap<i64, Film>,
        shows: HashMap<i64, Show>,
    ) -> Self {
        Self {
            native: true,
            orders_complete: true,
            films_complete: true,
            shows_complete: true,
            orders: Some(orders),
            films: Some(films),
            shows: Some(shows),
        }
    }
}
impl Order {
    pub(crate) fn native(requested_at: i64, ready: bool) -> Self {
        Self {
            requested_at,
            status: if ready { AVAILABLE } else { 0 },
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug)]
struct Person {
    id: String,
    name: String,
    account: Option<String>,
    is_here: bool,
}

/// The board, with the people here who asked.
pub struct Desk {
    board: Arc<Board>,
    people: Vec<Person>,
    asks: HashMap<Title, Vec<(String, i64)>>,
    /// Who wants to hear about what, and when they were told.
    wishes: HashMap<(String, Title), Option<i64>>,
    withdrawn: HashMap<(String, Title), i64>,
    looked_for: HashMap<Title, i64>,
    pending: HashMap<Title, BTreeSet<i64>>,
}

#[derive(Clone, Debug)]
pub struct Standing {
    has_retry_target: bool,
    pub progress: Progress,
    pub requested_at: i64,
    pub done: i64,
    pub total: i64,
    /// The seasons it is about, when it is a show.
    pub seasons: Vec<i64>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawOrder {
    id: i64,
    status: i64,
    #[serde(rename = "type")]
    media_type: Option<MediaType>,
    #[serde(rename = "is4k")]
    is_4k: bool,
    created_at: Option<String>,
    media: Option<RawMedia>,
    seasons: Option<Vec<RawSeason>>,
    requested_by: Option<RawAsker>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawMedia {
    tmdb_id: i64,
    status: i64,
    download_status: Option<Vec<RawTransfer>>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawSeason {
    season_number: Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawAsker {
    id: i64,
    jellyfin_user_id: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawTransfer {
    size: f64,
    size_left: f64,
    status: Option<String>,
    time_left: Option<String>,
    estimated_completion_time: Option<String>,
}

impl RawTransfer {
    fn transfer(self) -> Transfer {
        let ends = self.estimated_completion_time.as_deref();
        let left = self.time_left.as_deref().and_then(time_span);
        Transfer {
            episode: None,
            season: None,
            size: self.size,
            left: self.size_left,
            ends_at: ends.and_then(unix_time).or(left.map(|left| now() + left)),
            state: transfer_state(Said {
                status: self.status.as_deref().unwrap_or_default(),
                size: self.size,
                left: self.size_left,
                ..Said::default()
            }),
        }
    }
}

/// Puts every request for a title together. Declined ones, and titles that
/// were blocked or deleted there, are not on their way.
fn orders(rows: Vec<RawOrder>) -> HashMap<Title, Order> {
    let mut orders: HashMap<Title, (Order, bool)> = HashMap::new();
    for row in rows {
        let (Some(media_type), Some(media)) = (row.media_type, row.media) else {
            continue;
        };
        let gone = matches!(media.status, BLOCKED | DELETED);
        let Ok(title) = Title::new(media_type, media.tmdb_id) else {
            continue;
        };
        if row.is_4k || row.status == DECLINED || gone {
            continue;
        }
        let at = row.created_at.as_deref().and_then(unix_time).unwrap_or(0);
        let (order, open) = orders.entry(title).or_default();
        *open |= row.status != FAILED;
        order.failed |= row.status == FAILED;
        order.status = media.status;
        order.requested_at = order.requested_at.max(at);
        let seasons = row.seasons.unwrap_or_default().into_iter();
        order.seasons.extend(
            seasons
                .filter_map(|season| season.season_number)
                .filter(|number| *number > 0),
        );
        if order.transfers.is_empty() {
            let transfers = media.download_status.unwrap_or_default().into_iter();
            order.transfers = transfers.map(RawTransfer::transfer).collect();
        }
        if let Some(asker) = row.requested_by
            && let Some(account) = asker.jellyfin_user_id.as_deref().and_then(upstream_id)
        {
            // The first account there is the one the key belongs to.
            order.askers.push((account, at, asker.id == 1));
        }
    }
    orders
        .into_iter()
        .map(|(title, (order, open))| {
            let failed = order.failed && !open;
            (title, Order { failed, ..order })
        })
        .collect()
}

impl App {
    /// One consistent traversal. A truncated history never becomes evidence
    /// of absence, even after being cached for display.
    async fn load_orders(&self) -> (Option<HashMap<Title, Order>>, bool) {
        let Some(remote) = &self.requests else {
            return (None, true);
        };
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        let mut total = None;
        let mut valid = true;
        for page in 0..MAX_PAGES {
            let skip = seen.len().to_string();
            let take = PAGE.to_string();
            let query = [
                ("take", take.as_str()),
                ("skip", skip.as_str()),
                ("filter", "all"),
                ("sort", "added"),
            ];
            let Ok(answer) = remote.get::<Value>("api/v1/request", &query).await else {
                break;
            };
            let Some(records) = answer["results"].as_array() else {
                break;
            };
            let advertised = &answer["pageInfo"]["results"];
            if !advertised.is_null() && advertised.as_u64().is_none() {
                break;
            }
            let expected = advertised.as_u64().map(|n| n as usize);
            if page > 0 && total != expected {
                break;
            }
            total = expected;
            for value in records {
                let Ok(row) = serde_json::from_value::<RawOrder>(value.clone()) else {
                    valid = false;
                    continue;
                };
                if row.id <= 0
                    || !seen.insert(row.id)
                    || row.media_type.is_none()
                    || row.status <= 0
                    || row.requested_by.as_ref().is_none_or(|a| a.id <= 0)
                    || row
                        .media
                        .as_ref()
                        .is_none_or(|m| m.status <= 0 || !crate::media::is_tmdb_id(m.tmdb_id))
                {
                    valid = false;
                    continue;
                }
                rows.push(row);
            }
            if !valid || total.is_some_and(|n| n < seen.len()) {
                break;
            }
            if total == Some(seen.len()) || total.is_none() && records.len() < PAGE {
                return (Some(orders(rows)), true);
            }
            if records.is_empty() {
                break;
            }
        }
        (Some(orders(rows)), false)
    }

    async fn board(&self, fresh: bool) -> Arc<Board> {
        if let Some(native) = &self.acquire {
            return native.board_state();
        }
        if !fresh && let Some(board) = self.caches.board.get(&()) {
            return board;
        }
        // Many pages may ask at once. The first one asks for all of them.
        let _turn = self.turns.wait("board".into()).await;
        if !fresh && let Some(board) = self.caches.board.get(&()) {
            return board;
        }
        let ((orders, orders_complete), films, shows) = tokio::join!(
            self.load_orders(),
            self.downloads.films(),
            self.downloads.all_shows()
        );
        let board = Arc::new(Board {
            native: false,
            orders_complete,
            films_complete: self.downloads.movies.is_none() || films.is_some(),
            shows_complete: self.downloads.shows.is_none() || shows.is_some(),
            orders,
            films,
            shows,
        });
        self.caches.board.put((), Arc::clone(&board));
        board
    }

    pub async fn desk(&self, fresh: bool) -> Result<Desk> {
        let board = self.board(fresh).await;
        self.desk_with(board).await
    }

    /// The same for somebody who cannot wait. When the other programs take too
    /// long, only what was written down here counts. They are still heard out,
    /// so that the next one to ask need not wait for them.
    pub async fn desk_within(self: &Arc<Self>, patience: Duration) -> Result<Desk> {
        let app = Arc::clone(self);
        let board = tokio::spawn(async move { app.board(false).await });
        let board = tokio::time::timeout(patience, board).await;
        let board = board.ok().and_then(std::result::Result::ok);
        self.desk_with(board.unwrap_or_default()).await
    }

    async fn desk_with(&self, board: Arc<Board>) -> Result<Desk> {
        let looked_for = self.looked_for();
        self.db
            .read(move |db| {
                let mut asks: HashMap<Title, Vec<(String, i64)>> = HashMap::new();
                for (user, title, at) in rows_of(db, "external_requesters", "added_at")? {
                    asks.entry(title).or_default().push((user, at.unwrap_or(0)));
                }
                let wishes = rows_of(db, "wishes", "done_at")?.into_iter();
                let people = people(db)?;
                let pending = {
                    let active: HashSet<&str> = people
                        .iter()
                        .filter(|p| p.is_here)
                        .map(|p| p.id.as_str())
                        .collect();
                    let mut map: HashMap<Title, BTreeSet<i64>> = HashMap::new();
                    let mut query = db.prepare_cached(
                        "SELECT user_id, media_type, tmdb_id, seasons, expected
                         FROM pending_requests",
                    )?;
                    let mut rows = query.query([])?;
                    while let Some(row) = rows.next()? {
                        let user: String = row.get(0)?;
                        if !active.contains(user.as_str()) {
                            continue;
                        }
                        let kind: String = row.get(1)?;
                        let id: i64 = row.get(2)?;
                        let Ok(title) = Title::parse(&kind, &id.to_string()) else {
                            continue;
                        };
                        let seasons_raw: String = row.get(3)?;
                        let expected_raw: String = row.get(4)?;
                        let parsed = serde_json::from_str::<Option<Vec<i64>>>(&seasons_raw)
                            .ok()
                            .flatten()
                            .or_else(|| serde_json::from_str::<Vec<i64>>(&expected_raw).ok())
                            .unwrap_or_default();
                        map.entry(title).or_default().extend(parsed);
                    }
                    map
                };
                Ok(Desk {
                    board,
                    pending,
                    people,
                    withdrawn: rows_of(db, "request_withdrawals", "withdrawn_at")?
                        .into_iter()
                        .map(|(u, t, at)| ((u, t), at.unwrap_or_default()))
                        .collect(),
                    asks,
                    wishes: wishes
                        .map(|(user, title, at)| ((user, title), at))
                        .collect(),
                    looked_for,
                })
            })
            .await
    }

    fn looked_for(&self) -> HashMap<Title, i64> {
        let mut looked = self
            .looked_for
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        looked.retain(|_, at| now() - *at < crate::progress::SEARCH_SECONDS.max(RETRY_SECONDS));
        looked.clone()
    }

    /// What the other programs said before this is out of date.
    pub fn forget_board(&self) {
        self.caches.board.clear();
    }
}

fn people(db: &Connection) -> Result<Vec<Person>> {
    Ok(db
        .prepare_cached(
            "SELECT id, name, upstream_user_id,
               revoked_at IS NULL
             FROM users WHERE role <> 'guest'",
        )?
        .query_map([], |row| {
            Ok(Person {
                id: row.get(0)?,
                name: row.get(1)?,
                account: row.get(2)?,
                is_here: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

type TitleRow = (String, Title, Option<i64>);

/// Every row of one of the tables that name a person and a title.
fn rows_of(db: &Connection, table: &'static str, column: &'static str) -> Result<Vec<TitleRow>> {
    let sql = format!("SELECT user_id, media_type, tmdb_id, {column} FROM {table} ORDER BY 4, 1");
    let rows: Vec<(String, String, i64, Option<i64>)> = db
        .prepare_cached(&sql)?
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(user, media_type, id, at)| {
            Some((
                user,
                Title::new(MediaType::parse(&media_type)?, id).ok()?,
                at,
            ))
        })
        .collect())
}

impl Desk {
    fn complete(&self, title: Title) -> bool {
        self.board.orders_complete
            && if title.is_movie() {
                self.board.films_complete
            } else {
                self.board.shows_complete
            }
    }

    fn arrival(&self, row: &mut Value, title: Title, standing: &Standing) {
        row["percent"] = json!(standing.progress.percent);
        row["etaSeconds"] = json!(standing.progress.seconds_left);
        if let Some(show) = self.show(title) {
            row["episodesReady"] = json!(standing.done);
            row["episodesTotal"] = json!(standing.total);
            let seasons: Vec<_> = show
                .seasons
                .iter()
                .map(|s| {
                    json!({
                        "seasonNumber":s.number,"episodesReady":s.done,"episodesTotal":s.out,
                        "readyEpisodes":s.done,"airedEpisodes":s.out,
                        "status": if s.done>0 && s.done<s.out {"partial"} else if s.done>=s.out && s.done>0 {"ready"} else {"pending"}
                    })
                })
                .collect();
            row["seasons"] = json!(seasons);
        }
    }

    fn order(&self, title: Title) -> Option<&Order> {
        self.board.orders.as_ref()?.get(&title)
    }

    fn film(&self, title: Title) -> Option<&Film> {
        let films = self.board.films.as_ref().filter(|_| title.is_movie())?;
        films.get(&title.tmdb_id)
    }

    pub(crate) fn shows_available(&self) -> bool {
        self.board.shows_complete
    }

    pub(crate) fn show(&self, title: Title) -> Option<&Show> {
        let shows = self.board.shows.as_ref().filter(|_| !title.is_movie())?;
        shows.get(&title.tmdb_id)
    }

    /// The people here who asked for a title, first one first.
    fn askers(&self, title: Title) -> Vec<&Person> {
        let ours = self.asks.get(&title).map_or(&[][..], Vec::as_slice);
        let mut asked: Vec<(i64, &Person)> = ours
            .iter()
            .filter_map(|(user, at)| {
                Some((*at, self.people.iter().find(|person| person.id == *user)?))
            })
            .collect();
        for (account, at, was_strimi) in self.order(title).into_iter().flat_map(|o| &o.askers) {
            // Strimi asks with one key for everybody. It wrote down who it was for.
            if *was_strimi && !ours.is_empty() {
                continue;
            }
            let person =
                (self.people.iter()).find(|person| person.account.as_ref() == Some(account));
            if let Some(person) = person
                && !self
                    .withdrawn
                    .get(&(person.id.clone(), title))
                    .is_some_and(|when| when >= at)
            {
                asked.push((*at, person));
            }
        }
        asked.sort_by_key(|(at, _)| *at);
        let mut seen = HashSet::new();
        asked
            .into_iter()
            .map(|(_, person)| person)
            .filter(|person| seen.insert(&person.id))
            .collect()
    }

    /// Who asked for a title, in words. Nobody but the owner ever gets this.
    pub fn added_by(&self, session: &Session, title: Title, full: bool) -> Option<String> {
        self.added_by_for(&session.me, title, full)
    }

    /// The same for somebody who asks through another program.
    pub fn added_by_for(&self, me: &Me, title: Title, full: bool) -> Option<String> {
        if !me.is_owner {
            return None;
        }
        format_added_by(self.askers(title).iter().map(|person| &person.name), full)
    }

    pub fn is_theirs(&self, user_id: &str, title: Title) -> bool {
        self.askers(title).iter().any(|person| person.id == user_id)
    }

    pub fn is_wished(&self, user_id: &str, title: Title) -> bool {
        let wish = self.wishes.get(&(user_id.to_owned(), title));
        wish.is_some_and(Option::is_none)
    }

    /// Active members currently waiting on an unsettled request for `title`.
    /// When a new unsent retry runs alongside an already-settled order, members
    /// whose earlier wish already completed are excluded unless they join again.
    fn active_waiters(&self, title: Title) -> Vec<&Person> {
        let active: Vec<&Person> = self
            .askers(title)
            .into_iter()
            .filter(|p| p.is_here)
            .collect();
        if self.unsent_pending(title) && !self.has_active_work(title) {
            let waiting: Vec<&Person> = active
                .iter()
                .copied()
                .filter(|p| {
                    !self
                        .wishes
                        .get(&(p.id.clone(), title))
                        .is_some_and(Option::is_some)
                })
                .collect();
            if !waiting.is_empty() {
                return waiting;
            }
        }
        active
    }

    fn shared_by(&self, session: &Session, title: Title) -> bool {
        if session.me.is_owner {
            return false;
        }
        let waiters = self.active_waiters(title);
        waiters.iter().any(|p| p.id == session.user_id)
            && waiters.iter().any(|p| p.id != session.user_id)
    }

    /// Only the owner can stop a transfer that someone else still wants.
    fn may_cancel(&self, session: &Session, title: Title) -> bool {
        if session.me.is_owner {
            return true;
        }
        let mut active = self.active_waiters(title).into_iter();
        active.next().is_some_and(|p| p.id == session.user_id) && active.next().is_none()
    }

    fn has_pending(&self, title: Title) -> bool {
        self.pending.contains_key(&title)
    }

    fn pending_has_season(&self, title: Title, season: i64) -> bool {
        self.pending
            .get(&title)
            .is_some_and(|seasons| seasons.is_empty() || seasons.contains(&season))
    }

    /// True when a backend order or worker currently has unfinished in-flight work.
    fn has_active_work(&self, title: Title) -> bool {
        if let Some(film) = self.film(title)
            && !film.transfers.is_empty()
        {
            return true;
        }
        if let Some(show) = self.show(title)
            && (!show.transfers.is_empty()
                || show.seasons.iter().any(|s| s.monitored && s.done < s.out))
        {
            return true;
        }
        let Some(order) = self.order(title) else {
            return false;
        };
        order.refilling
            || order.publishing
            || !order.transfers.is_empty()
            || (!order.failed && !matches!(order.status, PARTIAL | AVAILABLE))
    }

    /// True when at least one active unsent retry row for `title` is not yet
    /// satisfied by an accepted order (including partial-season refills and new seasons).
    fn unsent_pending(&self, title: Title) -> bool {
        let Some(wanted) = self.pending.get(&title) else {
            return false;
        };
        let Some(order) = self.order(title) else {
            return true;
        };
        if order.failed {
            return true;
        }
        if title.is_movie() {
            return false;
        }
        if wanted.is_empty() {
            return order.seasons.is_empty();
        }
        wanted.iter().any(|season| !order.seasons.contains(season))
    }

    /// The seasons that count for a show: those asked for, or else those that
    /// are being fetched.
    fn scope(&self, title: Title) -> Vec<i64> {
        let mut asked = self
            .order(title)
            .map(|order| order.seasons.clone())
            .unwrap_or_default();
        if let Some(pending) = self.pending.get(&title) {
            asked.extend(pending.iter().copied());
        }
        let Some(show) = self.show(title) else {
            return asked.into_iter().collect();
        };
        let numbers = |keep: &dyn Fn(i64, bool) -> bool| -> Vec<i64> {
            let seasons = show.seasons.iter().filter(|season| season.number > 0);
            seasons
                .filter(|season| keep(season.number, season.monitored))
                .map(|season| season.number)
                .collect()
        };
        // Some shows number their seasons by year over there, and then none match.
        [
            numbers(&|number, _| asked.contains(&number)),
            numbers(&|_, monitored| monitored),
            numbers(&|_, _| true),
        ]
        .into_iter()
        .find(|seasons| !seasons.is_empty())
        .unwrap_or_default()
    }

    /// How far along a title is, or none when nobody asked for it and nothing
    /// of it is on its way.
    pub fn standing(&self, title: Title, shelf: &Shelf, brief: Option<&Brief>) -> Option<Standing> {
        let standing = self.with_library(
            title,
            shelf.is_watchable(title),
            shelf.find(title).map_or(0, |item| item.episodes),
            brief,
        )?;
        if standing.progress.phase != Phase::Upcoming
            && self.order(title).is_none()
            && self.board.orders.is_some()
            && self.absence_confirmed(title, shelf)
            && self.asks.get(&title).is_some_and(|asks| {
                let at = now();
                asks.iter()
                    .all(|(user, asked)| self.ask_expired(user, title, *asked, at))
            })
        {
            return None;
        }
        Some(standing)
    }

    pub(crate) fn card_arrival(&self, card: &mut Value, title: Title, episodes: i64) {
        if self.board.native
            && let Some(standing) =
                self.with_library(title, title.is_movie() || episodes > 0, episodes, None)
        {
            card["requestStatus"] = json!(standing.progress.phase);
            self.arrival(card, title, &standing);
        }
    }

    fn with_library(
        &self,
        title: Title,
        watchable: bool,
        episodes: i64,
        brief: Option<&Brief>,
    ) -> Option<Standing> {
        let order = self.order(title);
        let asks = self.asks.get(&title);
        let asked_at = asks.and_then(|asks| asks.iter().map(|(_, at)| *at).max());
        let active_ask = asks.is_some_and(|asks| {
            asks.iter()
                .any(|(u, _)| self.people.iter().any(|p| p.is_here && p.id == *u))
        });
        let film = self.film(title);
        let show = self.show(title);
        let theirs = film
            .map(|film| &film.transfers)
            .or(show.map(|show| &show.transfers));
        let transfers = theirs.or(order.map(|order| &order.transfers));
        let mut transfers = transfers.cloned().unwrap_or_default();
        if order.is_none() && !active_ask && !self.has_pending(title) && transfers.is_empty() {
            return None;
        }
        let seasons = if title.is_movie() {
            Vec::new()
        } else {
            self.scope(title)
        };
        let mut released = brief.and_then(Brief::is_out).unwrap_or(true);
        let (done, total) = if title.is_movie() {
            released &= film.is_none_or(|film| film.is_out);
            let here = watchable || film.is_some_and(|film| film.has_file);
            (i64::from(here), 1)
        } else if let Some(show) = show {
            transfers.retain(|transfer| transfer.season.is_none_or(|n| seasons.contains(&n)));
            let counts = seasons.iter().filter_map(|number| show.season(*number));
            let (done, out, planned) = counts.fold((0, 0, 0), |sum, season| {
                (
                    sum.0 + season.done,
                    sum.1 + season.out,
                    sum.2 + season.planned,
                )
            });
            released &= out > 0 || planned == 0;
            (done, out)
        } else {
            (episodes, 0)
        };
        let requested_at = [
            order.map(|order| order.requested_at),
            asked_at,
            self.looked_for.get(&title).copied(),
        ];
        let requested_at = requested_at.into_iter().flatten().max().unwrap_or(0);
        let unsent = self.unsent_pending(title);
        let facts = Facts {
            media_type: title.media_type,
            failed: order.is_some_and(|order| order.failed),
            refilling: order.is_some_and(|order| order.refilling) || (!title.is_movie() && unsent),
            available: order.is_some_and(|order| order.status == AVAILABLE) && !unsent,
            // A different season may be watchable while this request is still empty.
            watchable: watchable && (title.is_movie() || total == 0 || done > 0),
            done,
            total,
            released,
            requested_at,
            transfers,
        };
        let mut progress = progress(&facts, now());
        if order.is_some_and(|o| o.queued)
            && matches!(progress.phase, Phase::Searching | Phase::Waiting)
        {
            progress.phase = Phase::Queued;
        }
        if self.board.native
            && progress.phase == Phase::Downloading
            && (progress.percent == Some(100)
                || !facts.transfers.is_empty()
                    && facts
                        .transfers
                        .iter()
                        .all(|t| t.state == crate::progress::State::Finishing))
        {
            progress.phase = Phase::Importing;
        }
        Some(Standing {
            has_retry_target: !self.board.native || order.is_some() || unsent,
            progress,
            requested_at,
            done,
            total,
            seasons,
        })
    }

    /// Episodes of a show that are out, by the program that fetches it.
    pub fn episodes_out(&self, title: Title) -> Option<i64> {
        let seasons = &self.show(title)?.seasons;
        let counted = seasons.iter().filter(|season| season.number > 0);
        Some(counted.map(|season| season.out.max(season.done)).sum())
    }

    /// The same for one season.
    pub fn season_out(&self, title: Title, number: i64) -> Option<i64> {
        let season = self.show(title)?.season(number)?;
        Some(season.out.max(season.done))
    }

    /// The seasons of a show, with where each of them stands.
    pub fn seasons(&self, detail: &Detail) -> Vec<Value> {
        let title = detail.brief.title;
        let show = self.show(title);
        let order = self.order(title);
        let day = today(now(), "UTC");
        let gone = detail.media.status == Some(DELETED);
        detail
            .seasons
            .iter()
            .map(|season| {
                let counts = show.and_then(|show| show.season(season.number));
                let here = detail.here.get(&season.number).copied().unwrap_or(0);
                let known = detail.media.seasons.iter().flatten();
                let known = known
                    .filter(|info| !gone && info.season_number == Some(season.number))
                    .find_map(|info| info.status);
                let pending_season = self.pending_has_season(title, season.number);
                let asked = order.is_some_and(|order| order.seasons.contains(&season.number))
                    || pending_season;
                let ready = counts.map_or(here, |c| c.done.max(here));
                let out = counts.map_or(season.episodes, |c| c.out.max(ready));
                let status = if ready > 0 && ready >= out {
                    "available"
                } else if ready > 0 {
                    "partial"
                } else if asked || matches!(known, Some(2 | 3)) {
                    "requested"
                } else {
                    "none"
                };
                json!({
                    "seasonNumber": season.number,
                    "name": season.name,
                    "episodeCount": season.episodes,
                    "availableCount": ready,
                    "readyEpisodes": ready,
                    "airedEpisodes": counts.map(|_| out),
                    "refilling": (self.board.native || pending_season) && asked && ready > 0 && ready < out,
                    "airDate": season.air_date,
                    "released": season.air_date.as_ref().is_some_and(|date| *date <= day)
                        || counts.is_some_and(|counts| counts.out > 0),
                    "status": status,
                })
            })
            .collect()
    }

    fn absence_confirmed(&self, title: Title, shelf: &Shelf) -> bool {
        if !shelf.complete
            || !self.complete(title)
            || self.has_pending(title)
            || shelf.is_watchable(title)
        {
            return false;
        }
        let on_disk = self.film(title).is_some_and(|film| film.has_file)
            || (self.show(title)).is_some_and(|show| show.seasons.iter().any(|s| s.done > 0));
        let coming = self
            .film(title)
            .is_some_and(|film| !film.transfers.is_empty())
            || (self.show(title)).is_some_and(|show| !show.transfers.is_empty());
        !on_disk && !coming
    }

    fn ask_expired(&self, user: &str, title: Title, asked_at: i64, at: i64) -> bool {
        self.wishes
            .get(&(user.to_owned(), title))
            .is_some_and(Option::is_some)
            || self.board.orders.is_some()
                && self.order(title).is_none()
                && at.saturating_sub(asked_at) > 10 * 60
    }

    /// Whether a title was here, or was let go of, and is not coming. It no
    /// longer waits for anybody.
    fn is_gone(&self, user_id: &str, title: Title, shelf: &Shelf) -> bool {
        if !self.absence_confirmed(title, shelf) {
            return false;
        }
        let asks = self.asks.get(&title).into_iter().flatten();
        let asked_at = asks.map(|(_, at)| *at).max().unwrap_or(0);
        self.ask_expired(user_id, title, asked_at, now())
    }
}

/// How many titles somebody has waiting, and what they could do about it.
struct Waiting {
    count: usize,
    playable: usize,
    cancellable: bool,
    /// Whether there is no room for the title in question.
    full: bool,
}

impl App {
    /// Every title somebody has started, in any app. Clearing one from
    /// Continue Watching does not take that back. Only playing counts: saying
    /// that a film was seen does not.
    async fn started(
        &self,
        session: &Session,
        viewer: &Viewer,
        shelf: &Shelf,
    ) -> Result<HashSet<Title>> {
        let linked = session.upstream_user_id.is_some();
        let mut started: HashSet<Title> = shelf
            .items()
            .iter()
            .filter(|item| linked && has_started(item.seen))
            .filter_map(|item| item.title)
            .collect();
        let user_id = session.user_id.clone();
        let (titles, items): (Vec<TitleRow>, Vec<String>) = self
            .db
            .read(move |db| {
                let titles = db
                    .prepare_cached(
                        "SELECT media_type, tmdb_id FROM continue_dismissals
                           WHERE user_id = ?1 AND tmdb_id IS NOT NULL
                         UNION SELECT media_type, tmdb_id FROM diary_entries
                           WHERE user_id = ?1 AND undone_at IS NULL
                             AND play_session_id IS NOT NULL",
                    )?
                    .query_map([&user_id], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?
                    .into_iter()
                    .filter_map(|(media_type, id)| {
                        let title = Title::new(MediaType::parse(&media_type)?, id).ok()?;
                        Some((user_id.clone(), title, None))
                    })
                    .collect();
                let items = db
                    .prepare_cached(
                        "SELECT item_id FROM watch_progress WHERE user_id = ?1 AND position_ms > 0",
                    )?
                    .query_map([&user_id], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok((titles, items))
            })
            .await?;
        started.extend(titles.into_iter().map(|(_, title, _)| title));
        let Some(upstream) = &self.upstream else {
            return Ok(started);
        };
        let mut unknown = Vec::new();
        for id in items {
            match shelf.by_id(&id) {
                Some(item) => started.extend(item.title),
                // An episode, most likely.
                None => unknown.push(id),
            }
        }
        let mut episodes = Vec::new();
        for ids in unknown.chunks(100) {
            episodes.extend(self.library_items(viewer, ids).await?);
        }
        if linked {
            let (resume, complete) = upstream.resume_snapshot(viewer).await?;
            if !complete {
                return Err(UNAVAILABLE);
            }
            episodes.extend(resume);
        }
        for item in episodes {
            let series = item.series_id.as_ref().and_then(|id| shelf.by_id(id));
            started.extend(item.title().or_else(|| series?.title));
        }
        Ok(started)
    }

    /// Mutations use the same fresh shelf as the availability check. Reads
    /// can still show activity if the progress service is unavailable.
    async fn waiting(
        self: &Arc<Self>,
        session: &Session,
        desk: &Desk,
        shelf: &Shelf,
        adding: Option<Title>,
    ) -> Result<Option<Waiting>> {
        let viewer = self.viewer(session)?;
        if adding.is_some() && (!shelf.complete || !desk.board.orders_complete) {
            return Err(UNAVAILABLE);
        }
        let orders = desk.board.orders.iter().flat_map(HashMap::keys);
        let mut mine: HashSet<Title> = desk.asks.keys().chain(orders).copied().collect();
        mine.retain(|title| {
            desk.is_theirs(&session.user_id, *title)
                && !desk.is_gone(&session.user_id, *title, shelf)
        });
        let limit = self.config.services.unwatched_limit as usize;
        // Below the cap even zero starts cannot block the request.
        if adding.is_some() && mine.len() < limit {
            return Ok(None);
        }
        let started = match self.started(session, &viewer, shelf).await {
            Ok(started) => started,
            Err(_) if adding.is_none() => return Ok(None),
            Err(_) => return Err(UNAVAILABLE),
        };
        mine.retain(|t| !started.contains(t));
        if adding.is_some() {
            if mine.len() < limit {
                return Ok(None);
            }
            if mine.iter().any(|title| !desk.complete(*title)) {
                return Err(UNAVAILABLE);
            }
        }
        let briefs = self.briefs(mine.iter().copied().collect()).await;
        let mut upcoming = HashSet::new();
        let (mut count, mut playable, mut cancellable) = (0, 0, false);
        for title in &mine {
            if adding.is_some() && self.catalog.is_some() && !briefs.contains_key(title) {
                return Err(UNAVAILABLE);
            }
            let Some(standing) = desk.standing(*title, shelf, briefs.get(title)) else {
                continue;
            };
            if standing.progress.phase == Phase::Upcoming {
                upcoming.insert(*title);
            } else if !started.contains(title) {
                count += 1;
                playable += usize::from(shelf.is_watchable(*title));
                cancellable |= can_withdraw(desk, session, *title, &standing, shelf)
                    || can_cancel(desk, session, *title, &standing, shelf);
            }
        }
        let full = |title| at_limit(&title, limit, &mine, &started, &upcoming);
        Ok(Some(Waiting {
            count,
            playable,
            cancellable,
            full: adding.is_some_and(full),
        }))
    }

    /// What somebody can do about one title, and what has become of it.
    pub fn request_state(
        &self,
        session: &Session,
        detail: &Detail,
        shelf: &Shelf,
        desk: &Desk,
    ) -> Value {
        let title = detail.brief.title;
        let standing = desk.standing(title, shelf, Some(&detail.brief));
        let phase = standing.as_ref().map(|standing| standing.progress.phase);
        let member = session.role != "guest";
        // A show that is partly here can always have more of it asked for.
        let more = desk.seasons(detail).iter().any(|season| {
            matches!(season["status"].as_str(), Some("none" | "partial"))
                && season["refilling"] != json!(true)
        });
        let can_request = match phase {
            None if title.is_movie() => !shelf.is_watchable(title),
            None => more || !shelf.is_watchable(title),
            Some(Phase::Failed) => true,
            Some(_) => !title.is_movie() && more,
        };
        let out = detail.brief.is_out();
        let enabled = if self.acquire.is_some() {
            out != Some(false)
        } else {
            self.requests.is_some()
        };
        let can_join = member
            && enabled
            && !desk.is_theirs(&session.user_id, title)
            && standing
                .as_ref()
                .is_some_and(|s| joinable(desk, title, s, shelf));
        let mut result = json!({
            "phase": phase,
            "canJoin": can_join,
            "progress": standing.as_ref().and_then(|standing| standing.progress.percent),
            "done": standing.as_ref().map(|standing| standing.done),
            "total": standing.as_ref().map(|standing| standing.total),
            "canRetry": member && standing.as_ref().is_some_and(can_retry),
            "canWithdraw": member && standing.as_ref().is_some_and(|s| can_withdraw(desk,session,title,s,shelf)),
            "canCancel": member && standing.as_ref()
                .is_some_and(|standing| can_cancel(desk, session, title, standing, shelf)),
            "canRequest": member && can_request && enabled,
            "notOutYet": phase == Some(Phase::Upcoming) || (phase.is_none() && out == Some(false)),
            "wished": desk.is_wished(&session.user_id, title),
            "message": phase.map(Phase::message),
            "secondsLeft": standing.as_ref().and_then(|standing| standing.progress.seconds_left),
        });
        if desk.board.native
            && let Some(standing) = standing
        {
            desk.arrival(&mut result, title, &standing);
        }
        result
    }
}

pub(crate) fn can_retry(standing: &Standing) -> bool {
    let progress = standing.progress;
    let missing =
        progress.phase == Phase::Ready && !progress.more && standing.done < standing.total;
    standing.has_retry_target
        && (matches!(
            progress.phase,
            Phase::Waiting | Phase::Stuck | Phase::Failed
        ) || missing)
}

/// Existing playback and unfinished work can coexist. All actions use the
/// same scope and completion check, including when a viewer already has a file.
fn pending_request(desk: &Desk, title: Title, standing: &Standing, shelf: &Shelf) -> bool {
    shelf.complete
        && desk.complete(title)
        && standing.progress.phase != Phase::Ready
        && (desk.unsent_pending(title)
            || desk.board.native && !title.is_movie() && standing.done < standing.total
            || standing.done == 0 && !shelf.is_watchable(title))
}

fn joinable(desk: &Desk, title: Title, standing: &Standing, shelf: &Shelf) -> bool {
    pending_request(desk, title, standing, shelf)
        && !matches!(standing.progress.phase, Phase::Upcoming | Phase::Failed)
        && !desk.order(title).is_some_and(|order| order.publishing)
}

fn can_withdraw(
    desk: &Desk,
    session: &Session,
    title: Title,
    standing: &Standing,
    shelf: &Shelf,
) -> bool {
    desk.shared_by(session, title) && pending_request(desk, title, standing, shelf)
}

fn can_cancel(
    desk: &Desk,
    session: &Session,
    title: Title,
    standing: &Standing,
    shelf: &Shelf,
) -> bool {
    pending_request(desk, title, standing, shelf)
        && !desk.order(title).is_some_and(|order| order.publishing)
        && (desk.board.native || standing.progress.percent != Some(100))
        && desk.may_cancel(session, title)
}

pub async fn activity(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let viewer = app.viewer(&session)?;
    let desk = app.desk(false).await?;
    let shelf = app.shelf(&viewer, false).await?;
    let orders = desk.board.orders.iter().flat_map(HashMap::keys);
    let titles: HashSet<Title> = desk.asks.keys().chain(orders).copied().collect();
    let mut standings: Vec<(Title, Standing)> = titles
        .into_iter()
        .filter(|title| !desk.is_gone(&session.user_id, *title, &shelf))
        .filter_map(|title| Some((title, desk.standing(title, &shelf, None)?)))
        .filter(|(_, standing)| {
            standing.progress.phase != Phase::Ready
                || standing.progress.more
                || now() - standing.requested_at < NEWS_SECONDS
        })
        .collect();
    standings.sort_by_key(|(title, standing)| (-standing.requested_at, *title));
    standings.truncate(SHOWN);
    let briefs = app.briefs(standings.iter().map(|(title, _)| *title).collect());
    let (briefs, waiting) = tokio::join!(briefs, app.waiting(&session, &desk, &shelf, None));
    let member = session.role != "guest";
    let items: Vec<Value> = standings
        .into_iter()
        .filter_map(|(title, _)| {
            // Said again, now that it is known when each of them comes out.
            let brief = briefs.get(&title);
            let standing = desk.standing(title, &shelf, brief)?;
            let item = shelf.find(title);
            let film = desk.film(title).and_then(|film| film.name.clone());
            let show = desk.show(title).and_then(|show| show.name.clone());
            let name = brief.map(|brief| brief.name.clone());
            let progress = standing.progress;
            let mut row = json!({
                "mediaType": title.media_type,
                "tmdbId": title.tmdb_id,
                "title": name.or(film).or(show).or(item.map(|item| item.name.clone())),
                "year": brief.and_then(|brief| brief.year.clone()),
                "released": brief.and_then(|brief| brief.released.clone()),
                "posterUrl": brief.and_then(|brief| brief.poster.clone()),
                "itemId": item.map(|item| &item.id),
                "phase": progress.phase,
                "progress": progress.percent,
                "secondsLeft": progress.seconds_left,
                "more": progress.more,
                "done": standing.done,
                "total": standing.total,
                "message": progress.phase.message(),
                "requestedAt": standing.requested_at,
                "mine": desk.is_theirs(&session.user_id, title),
                "wished": desk.is_wished(&session.user_id, title),
                "canRetry": member && can_retry(&standing),
                "canWithdraw": member && can_withdraw(&desk,&session,title,&standing,&shelf),
                "canCancel": member && can_cancel(&desk, &session, title, &standing, &shelf),
            });
            if desk.board.native {
                desk.arrival(&mut row, title, &standing);
            }
            if let Some(names) = desk.added_by(&session, title, false) {
                row["addedBy"] = json!(names);
            }
            Some(row)
        })
        .collect();
    let limit = app.config.services.unwatched_limit;
    Ok(Json(json!({
        "items": items,
        "unwatchedCount": waiting?.map_or(0, |waiting| waiting.count),
        // The owner can ask for as many as they like.
        "unwatchedLimit": (!session.me.is_owner).then_some(limit),
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Asked {
    media_type: MediaType,
    tmdb_id: i64,
    /// Left out for every season there is.
    seasons: Option<Vec<i64>>,
    #[serde(default)]
    join: bool,
}

pub async fn create(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Asked>,
) -> Result<Response> {
    let session = app.require_session(&headers).await?;
    if session.role == "guest" {
        return Err(MEMBERS_ONLY);
    }
    let title = Title::new(body.media_type, body.tmdb_id)?;
    let mut seasons = body.seasons.filter(|seasons| !seasons.is_empty());
    if let Some(seasons) = &mut seasons {
        seasons.sort_unstable();
        seasons.dedup();
        let fits = seasons.iter().all(|number| (1..=9_999).contains(number));
        if title.is_movie() || seasons.len() > 100 || !fits {
            return Err(BAD_SEASONS);
        }
    }
    // A browser that goes away does not leave half a request behind.
    App::to_the_end(async move { ask_for(&app, &session, title, seasons, body.join).await }).await
}

async fn ask_for(
    app: &Arc<App>,
    session: &Session,
    title: Title,
    seasons: Option<Vec<i64>>,
    join: bool,
) -> Result<Response> {
    let viewer = app.viewer(session)?;
    let mut detail = match &app.catalog {
        Some(_) => Some(app.detail(title).await?),
        None => None,
    };
    if let (Some(seasons), Some(detail)) = (&seasons, &detail) {
        let known = |number: &i64| detail.seasons.iter().any(|season| season.number == *number);
        if !seasons.iter().all(known) {
            return Err(BAD_SEASONS);
        }
    }
    // One at a time for each person, so that two at once cannot share a place.
    let _person = app.turns.wait(format!("asks:{}", session.user_id)).await;
    let _title = app.turns.title(title)?;
    let shelf = app.shelf(&viewer, true).await?;
    let desk = app.desk(true).await?;
    if let Some(detail) = &mut detail {
        detail.here = app.seasons_here(&viewer, title, &shelf).await;
    }
    let standing = desk.standing(title, &shelf, detail.as_ref().map(|d| &d.brief));
    let pending_work = standing
        .as_ref()
        .filter(|s| joinable(&desk, title, s, &shelf));
    if join && (pending_work.is_none() || app.acquire.is_none() && app.requests.is_none()) {
        return Err(NOT_ASKED);
    }
    if !join && is_all_here(title, detail.as_ref(), seasons.as_deref(), &shelf, &desk) {
        let answer = json!({ "ok": true, "phase": Phase::Ready });
        return Ok(Json(answer).into_response());
    }
    if app.acquire.is_some()
        && let Some(d) = &detail
        && (d.brief.is_out() == Some(false)
            || seasons.as_ref().is_some_and(|wanted| {
                d.seasons
                    .iter()
                    .filter(|s| wanted.contains(&s.number))
                    .all(|s| {
                        s.air_date
                            .as_ref()
                            .is_some_and(|date| *date > today(now(), "UTC"))
                    })
            }))
    {
        return Err(NOT_OUT);
    }
    let waiting = if session.me.is_owner {
        None
    } else {
        app.waiting(session, &desk, &shelf, Some(title)).await?
    };
    if let Some(waiting) = waiting
        && waiting.full
    {
        let limit = app.config.services.unwatched_limit;
        let message = limit_message(waiting.count, waiting.cancellable, waiting.playable);
        let answer = json!({
            "code": "unwatched_limit",
            "error": { "code": "unwatched_limit", "message": message },
            "message": message,
            "limit": limit,
        });
        return Ok((StatusCode::CONFLICT, Json(answer)).into_response());
    }
    let expected = detail
        .as_ref()
        .map(|d| {
            d.seasons
                .iter()
                .filter(|s| s.number > 0)
                .map(|s| s.number)
                .collect()
        })
        .unwrap_or_default();
    let pending = Placement {
        user_id: session.user_id.clone(),
        title,
        seasons,
        expected,
    };
    let save = pending.clone();
    // Joining changes personal ownership and alerts only. Never open extra
    // seasons or reset the search clock of a job already in progress.
    let external = !join && (app.acquire.is_some() || app.requests.is_some());
    let retry = app.db.write(move |db| save.record(db, external)).await?;
    app.forget_board();
    if external {
        pending
            .send(
                app,
                (retry || pending_work.is_some()).then_some(desk.board.as_ref()),
            )
            .await?;
    }
    let brief = detail.as_ref().map(|detail| &detail.brief);
    let phase = if let Some(work) = pending_work.filter(|_| join) {
        work.progress.phase
    } else if brief.and_then(Brief::is_out) == Some(false) {
        Phase::Upcoming
    } else if app.requests.is_none() && app.acquire.is_none() {
        Phase::Waiting
    } else {
        Phase::Searching
    };
    let answer = json!({ "ok": true, "phase": phase });
    Ok((StatusCode::CREATED, Json(answer)).into_response())
}

#[derive(Clone)]
struct Placement {
    user_id: String,
    title: Title,
    seasons: Option<Vec<i64>>,
    // Preserve what "all" meant at submission, even if a new season is announced.
    expected: Vec<i64>,
}

impl Placement {
    // Seasons were sorted and deduplicated before the lock was taken.
    fn key(&self) -> String {
        json!(self.seasons).to_string()
    }

    /// Intent, attribution and readiness subscription commit before any send.
    fn record(&self, db: &Connection, external: bool) -> Result<bool> {
        let kind = self.title.media_type.as_str();
        let id = self.title.tmdb_id;
        db.execute(
            "DELETE FROM request_withdrawals WHERE user_id=?1 AND media_type=?2 AND tmdb_id=?3",
            params![self.user_id, kind, id],
        )?;
        if external {
            let inserted = db.execute(
                "INSERT INTO pending_requests
                   (user_id, media_type, tmdb_id, seasons, expected, next_attempt_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO NOTHING",
                params![
                    self.user_id,
                    kind,
                    id,
                    self.key(),
                    json!(self.expected).to_string(),
                    now()
                ],
            )?;
            if inserted == 0 {
                return Ok(true);
            }
        }
        db.execute(
            "INSERT INTO external_requesters (user_id, media_type, tmdb_id, added_at)
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT (user_id, media_type, tmdb_id)
             DO UPDATE SET added_at = excluded.added_at",
            params![self.user_id, kind, id, now()],
        )?;
        wish(db, &self.user_id, self.title)?;
        Ok(false)
    }

    async fn place(&self, app: &App, retry: Option<&Board>) -> Result<()> {
        let title = self.title;
        let seasons = self.seasons.as_deref();
        if let Some(board) = retry {
            // A lost acknowledgement is common. Reuse an accepted order, and
            // only replay a missing scope after a complete read.
            if !board.orders_complete {
                return Err(UNAVAILABLE);
            }
            let wanted = seasons.unwrap_or(&self.expected);
            if let Some(order) = board.orders.as_ref().and_then(|orders| orders.get(&title))
                && !order.failed
                && (title.is_movie() || wanted.iter().all(|n| order.seasons.contains(n)))
            {
                return Ok(());
            }
        }
        if let Some(native) = &app.acquire {
            if title.is_movie() {
                native.request_movie(title.tmdb_id, &self.user_id).await?;
            } else {
                native
                    .request_tv(
                        title.tmdb_id,
                        seasons
                            .unwrap_or_default()
                            .iter()
                            .map(|n| *n as u32)
                            .collect(),
                        &self.user_id,
                    )
                    .await?;
            }
            Ok(())
        } else {
            let remote = app.requests.as_ref().ok_or(UNAVAILABLE)?;
            place_order(remote, title, seasons).await
        }
    }

    async fn send(self, app: &App, retry: Option<&Board>) -> Result<()> {
        let result = self.place(app, retry).await;
        let done = result.is_ok();
        app.db
            .write(move |db| {
                let key = self.key();
                let params = params![
                    self.user_id,
                    self.title.media_type.as_str(),
                    self.title.tmdb_id,
                    key
                ];
                let sql = if done {
                    "DELETE FROM pending_requests
                 WHERE user_id = ?1 AND media_type = ?2 AND tmdb_id = ?3 AND seasons = ?4"
                } else {
                    "UPDATE pending_requests SET attempts = attempts + 1,
                   next_attempt_at = unixepoch() + (60 << MIN(attempts, 6))
                 WHERE user_id = ?1 AND media_type = ?2 AND tmdb_id = ?3 AND seasons = ?4"
                };
                db.execute(sql, params)?;
                Ok(())
            })
            .await?;
        app.forget_board();
        result
    }
}

async fn reconcile(app: &Arc<App>) -> Result<()> {
    let due = app
        .db
        .read(|db| {
            let mut query = db.prepare(
                "SELECT p.user_id, p.media_type, p.tmdb_id, p.seasons, p.expected
                 FROM pending_requests p JOIN users u ON u.id = p.user_id
                 WHERE u.revoked_at IS NULL AND u.role <> 'guest' AND next_attempt_at <= ?1
                 ORDER BY next_attempt_at LIMIT 20",
            )?;
            let mut rows = query.query([now()])?;
            let mut due = Vec::new();
            while let Some(row) = rows.next()? {
                due.push(Placement {
                    user_id: row.get(0)?,
                    title: Title::parse(
                        &row.get::<_, String>(1)?,
                        &row.get::<_, i64>(2)?.to_string(),
                    )?,
                    expected: serde_json::from_str(&row.get::<_, String>(4)?)
                        .map_err(|_| BAD_SEASONS)?,
                    seasons: serde_json::from_str(&row.get::<_, String>(3)?)
                        .map_err(|_| BAD_SEASONS)?,
                });
            }
            Ok(due)
        })
        .await?;
    if due.is_empty() {
        return Ok(());
    }
    let board = app.board(true).await;
    let mut checked = HashSet::new();
    for pending in due {
        // A preceding write for this title would make our snapshot stale.
        if !checked.insert(pending.title) {
            continue;
        }
        let Ok(_turn) = app.turns.title(pending.title) else {
            continue;
        };
        // Cancellation could have removed this row while another title was sent.
        let check = pending.clone();
        let still_due = app
            .db
            .read(move |db| {
                Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM pending_requests p JOIN users u ON u.id = p.user_id
                 WHERE p.user_id = ?1 AND media_type = ?2 AND tmdb_id = ?3 AND seasons = ?4
                   AND next_attempt_at <= ?5 AND u.revoked_at IS NULL AND u.role <> 'guest')",
                params![check.user_id, check.title.media_type.as_str(), check.title.tmdb_id,
                        check.key(), now()],
                |row| row.get::<_,bool>(0),
            )?)
            })
            .await?;
        if still_due && let Err(error) = pending.send(app, Some(&board)).await {
            eprintln!("a request is still waiting: {error}");
        }
    }
    Ok(())
}

fn wish(db: &Connection, user_id: &str, title: Title) -> Result<()> {
    db.execute(
        "DELETE FROM arrival_alerts WHERE user_id=?1 AND media_type=?2 AND tmdb_id=?3",
        params![user_id, title.media_type.as_str(), title.tmdb_id],
    )?;
    db.execute(
        "INSERT INTO wishes (user_id, media_type, tmdb_id, created_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (user_id, media_type, tmdb_id) DO UPDATE SET
           created_at = excluded.created_at, done_at = NULL",
        params![user_id, title.media_type.as_str(), title.tmdb_id, now()],
    )?;
    Ok(())
}

/// Whether everything somebody asks for can be watched already.
fn is_all_here(
    title: Title,
    detail: Option<&Detail>,
    seasons: Option<&[i64]>,
    shelf: &Shelf,
    desk: &Desk,
) -> bool {
    if !shelf.is_watchable(title) || title.is_movie() {
        return shelf.is_watchable(title);
    }
    let Some(detail) = detail else { return false };
    let rows = desk.seasons(detail);
    let mut wanted = rows
        .iter()
        .filter(|row| match seasons {
            Some(seasons) => seasons.iter().any(|number| row["seasonNumber"] == *number),
            None => row["released"] == true,
        })
        .peekable();
    wanted.peek().is_some() && wanted.all(|row| row["status"] == "available")
}

/// Hands a request on. One that is there already is no error: if it failed
/// before, asking again means trying again.
async fn place_order(remote: &Remote, title: Title, seasons: Option<&[i64]>) -> Result<()> {
    let mut body = json!({
        "mediaType": title.media_type,
        "mediaId": title.tmdb_id,
        "is4k": false,
    });
    if !title.is_movie() {
        body["seasons"] = seasons.map_or(json!("all"), |seasons| json!(seasons));
    }
    let answer = remote
        .send(Method::POST, "api/v1/request", &[], Some(&body), TIMEOUT)
        .await
        .map_err(|_| UNAVAILABLE)?;
    if answer.status == StatusCode::CREATED {
        return Ok(());
    }
    if !answer.status.is_success() && answer.status != StatusCode::CONFLICT {
        eprintln!("a request was answered with {}", answer.status);
        return Err(UNAVAILABLE);
    }
    retry_failed(remote, title, seasons).await.map(drop)
}

async fn media_info(remote: &Remote, title: Title) -> Result<Option<MediaInfo>> {
    let path = format!("api/v1/{}/{}", title.media_type.as_str(), title.tmdb_id);
    let answer = remote
        .send(Method::GET, &path, &[], None, TIMEOUT)
        .await
        .map_err(|_| UNAVAILABLE)?;
    // The catalog behind it can forget a title. Then nobody asked for it either.
    if answer.status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !answer.status.is_success() {
        eprintln!("the requests service answered {}", answer.status);
        return Err(UNAVAILABLE);
    }
    serde_json::from_value(answer.body["mediaInfo"].clone()).map_err(|_| UNAVAILABLE)
}

/// Tries the requests again that did not work. One request can hold several
/// seasons, and trying it again fetches all of them, so it is only tried when
/// every one of them is wanted. True when there was one to try.
async fn retry_failed(remote: &Remote, title: Title, seasons: Option<&[i64]>) -> Result<bool> {
    let info = media_info(remote, title).await?.unwrap_or_default();
    let mut tried = false;
    for request in info.requests.iter().flatten() {
        let Some(id) = request.id.filter(|_| request.status == Some(FAILED)) else {
            continue;
        };
        let theirs = request.seasons.iter().flatten();
        let mut theirs = theirs.filter_map(|season| season.season_number);
        let wanted = seasons.is_none_or(|seasons| theirs.all(|number| seasons.contains(&number)));
        if request.is_4k == Some(true) || !wanted {
            continue;
        }
        let path = format!("api/v1/request/{id}/retry");
        remote.call(Method::POST, &path, &[], None).await?;
        tried = true;
    }
    Ok(tried)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Named {
    media_type: MediaType,
    tmdb_id: i64,
}

/// Looks for a title once more, and only for what of it was asked for.
pub async fn retry(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Named>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    if session.role == "guest" {
        return Err(MEMBERS_ONLY);
    }
    let title = Title::new(body.media_type, body.tmdb_id)?;
    let viewer = app.viewer(&session)?;
    App::to_the_end(async move {
        let _title = app.turns.title(title)?;
        if app
            .looked_for()
            .get(&title)
            .is_some_and(|at| now() - at < RETRY_SECONDS)
        {
            return Err(TOO_SOON);
        }
        let desk = app.desk(true).await?;
        let shelf = app.shelf(&viewer, true).await?;
        let briefs = app.briefs(vec![title]).await;
        let standing = desk
            .standing(title, &shelf, briefs.get(&title))
            .ok_or(NOT_ASKED)?;
        if standing.progress.phase == Phase::Upcoming {
            return Err(NOT_OUT);
        }
        if !standing.has_retry_target {
            return Err(NOT_ASKED);
        }
        if !can_retry(&standing) {
            // It is on its way or here already, so there is nothing to look for.
            return Ok(Json(
                json!({ "ok": true, "phase": standing.progress.phase }),
            ));
        }
        let unsent = desk.unsent_pending(title);
        let active_work = desk.has_active_work(title);
        if unsent {
            retry_pending(&app, &desk.board, title).await?;
        }
        if let Some(native) = &app.acquire {
            if !unsent || active_work && desk.order(title).is_some() {
                native.retry(title).await?;
            }
        } else if !unsent || active_work {
            look_again(&app, &desk, title, &standing).await?;
        }
        // Only now, so that one that did not get through can be tried again.
        let mut looked = app
            .looked_for
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        looked.insert(title, now());
        drop(looked);
        app.forget_board();
        Ok(Json(json!({ "ok": true, "phase": Phase::Searching })))
    })
    .await
}

async fn look_again(app: &App, desk: &Desk, title: Title, standing: &Standing) -> Result<()> {
    if let Some(film) = desk.film(title) {
        return app.downloads.look_for_film(film.id).await;
    }
    if let Some(show) = desk.show(title) {
        let missing = |number: &&i64| {
            let season = show.season(**number);
            season.is_some_and(|season| season.done < season.out)
        };
        for season in standing.seasons.iter().filter(missing) {
            app.downloads.look_for_season(show.id, *season).await?;
        }
        return Ok(());
    }
    let Some(remote) = &app.requests else {
        return Ok(());
    };
    let asked = desk.order(title).map(|order| &order.seasons);
    let seasons: Option<Vec<i64>> = asked
        .filter(|seasons| !seasons.is_empty())
        .map(|seasons| seasons.iter().copied().collect());
    if !retry_failed(remote, title, seasons.as_deref()).await? {
        place_order(remote, title, seasons.as_deref()).await?;
    }
    Ok(())
}

async fn retry_pending(app: &App, board: &Board, title: Title) -> Result<()> {
    let pending = app
        .db
        .read(move |db| {
            let mut query = db.prepare(
                "SELECT p.user_id, p.seasons, p.expected
                 FROM pending_requests p JOIN users u ON u.id = p.user_id
                 WHERE p.media_type = ?1 AND p.tmdb_id = ?2
                   AND u.revoked_at IS NULL AND u.role <> 'guest'
                 ORDER BY p.next_attempt_at",
            )?;
            let mut rows = query.query(params![title.media_type.as_str(), title.tmdb_id])?;
            let mut placements = Vec::new();
            while let Some(row) = rows.next()? {
                placements.push(Placement {
                    user_id: row.get(0)?,
                    title,
                    seasons: serde_json::from_str(&row.get::<_, String>(1)?)
                        .map_err(|_| BAD_SEASONS)?,
                    expected: serde_json::from_str(&row.get::<_, String>(2)?)
                        .map_err(|_| BAD_SEASONS)?,
                });
            }
            Ok(placements)
        })
        .await?;
    for placement in pending {
        placement.send(app, Some(board)).await?;
    }
    Ok(())
}

fn transfer_pending(db: &Connection, user: &str, title: Title) -> Result<()> {
    let row = params![user, title.media_type.as_str(), title.tmdb_id];
    // Copy every unsent scope to the earliest active co-requester still waiting on this request.
    db.execute(
        "WITH successor AS (
            SELECT e.user_id FROM external_requesters e
            JOIN users u ON u.id = e.user_id
            LEFT JOIN wishes w ON w.user_id = e.user_id
              AND w.media_type = e.media_type AND w.tmdb_id = e.tmdb_id
            WHERE e.user_id <> ?1 AND e.media_type = ?2 AND e.tmdb_id = ?3
              AND u.revoked_at IS NULL AND u.role <> 'guest'
              AND w.done_at IS NULL
            ORDER BY e.added_at, e.user_id LIMIT 1
         )
         INSERT INTO pending_requests
            (user_id, media_type, tmdb_id, seasons, expected, next_attempt_at, attempts)
         SELECT s.user_id, p.media_type, p.tmdb_id, p.seasons, p.expected, p.next_attempt_at, p.attempts
         FROM pending_requests p CROSS JOIN successor s
         WHERE p.user_id = ?1 AND p.media_type = ?2 AND p.tmdb_id = ?3
         ON CONFLICT(user_id, media_type, tmdb_id, seasons) DO UPDATE SET
            next_attempt_at = min(next_attempt_at, excluded.next_attempt_at)",
        row,
    )?;
    Ok(())
}

/// Transfer any queued retries owned by a revoked member to an active co-requester,
/// then remove the revoked member's remaining unsent retry rows so none stay stranded.
pub(crate) fn release_pending_for_user(db: &Connection, user: &str) -> Result<()> {
    let titles: Vec<Title> = db
        .prepare("SELECT DISTINCT media_type, tmdb_id FROM pending_requests WHERE user_id = ?1")?
        .query_map([user], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter_map(|(kind, id)| Title::parse(&kind, &id.to_string()).ok())
        .collect();
    for title in titles {
        transfer_pending(db, user, title)?;
        let row = params![user, title.media_type.as_str(), title.tmdb_id];
        for table in ["wishes", "external_requesters"] {
            db.execute(
                &format!(
                    "DELETE FROM {table} WHERE user_id = ?1 AND media_type = ?2 AND tmdb_id = ?3"
                ),
                row,
            )?;
        }
    }
    db.execute("DELETE FROM pending_requests WHERE user_id = ?1", [user])?;
    Ok(())
}

fn leave_request(db: &Connection, user: &str, title: Title) -> Result<()> {
    let row = params![user, title.media_type.as_str(), title.tmdb_id];
    transfer_pending(db, user, title)?;
    for table in ["wishes", "external_requesters"] {
        db.execute(
            &format!("DELETE FROM {table} WHERE user_id = ?1 AND media_type = ?2 AND tmdb_id = ?3"),
            row,
        )?;
    }
    db.execute(
        "INSERT OR REPLACE INTO request_withdrawals VALUES(?1, ?2, ?3, ?4)",
        params![user, title.media_type.as_str(), title.tmdb_id, now()],
    )?;
    Ok(())
}

pub async fn cancel(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Named>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    if session.role == "guest" {
        return Err(MEMBERS_ONLY);
    }
    let title = Title::new(body.media_type, body.tmdb_id)?;
    let viewer = app.viewer(&session)?;
    App::to_the_end(async move {
        let _title = app.turns.title(title)?;
        let desk = app.desk(true).await?;
        let shelf = app.shelf(&viewer, true).await?;
        if !shelf.complete || !desk.complete(title) {
            return Err(UNAVAILABLE);
        }
        if desk.order(title).is_none() && !desk.asks.contains_key(&title) {
            return Err(NOT_ASKED);
        }
        let briefs = app.briefs(vec![title]).await;
        let standing = desk.standing(title, &shelf, briefs.get(&title));
        if standing
            .as_ref()
            .is_some_and(|s| can_withdraw(&desk, &session, title, s, &shelf))
        {
            app.db
                .write(move |db| leave_request(db, &session.user_id, title))
                .await?;
            app.forget_board();
            return Ok(Json(json!({"ok":true,"withdrawn":true})));
        }
        if !desk.may_cancel(&session, title) {
            return Err(NOT_YOURS);
        }
        if app.acquire.is_some()
            && desk.order(title).is_none()
            && desk.absence_confirmed(title, &shelf)
        {
            app.withdraw(title).await?;
            return Ok(Json(json!({ "ok": true })));
        }
        let status = desk.order(title).map(|order| order.status);
        let fetched = desk.film(title).is_some() || desk.show(title).is_some();
        let unsent = desk.unsent_pending(title);
        let active_work = desk.has_active_work(title);
        // Nobody else can say whether there are files, so this has to do.
        let said_here = !unsent && !fetched && matches!(status, Some(PARTIAL | AVAILABLE));
        if said_here
            || !standing
                .as_ref()
                .is_some_and(|s| can_cancel(&desk, &session, title, s, &shelf))
        {
            return Err(ALREADY_HERE);
        }
        // A failed acknowledgement can leave both a pending retry and a live order.
        if unsent && status.is_none() && !fetched {
            app.clear_request(title).await?;
            return Ok(Json(json!({ "ok": true })));
        }
        // When only an unsent retry is pending alongside already-settled media
        // (native or external), clear the unsent retry and its pending waiters
        // without touching existing files, prior orders, or earlier requesters.
        if unsent && (!active_work || app.acquire.is_none() && shelf.is_watchable(title)) {
            app.clear_pending_waiters(title).await?;
            return Ok(Json(json!({ "ok": true })));
        }
        if let Some(native) = &app.acquire {
            native.cancel(title).await?;
        } else if !app.downloads.cancel(title).await? {
            return Err(ALREADY_HERE);
        }
        app.withdraw(title).await?;
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

impl App {
    /// Takes a title off the books: there, and here for everybody.
    pub async fn withdraw(&self, title: Title) -> Result<bool> {
        let mut known = false;
        if self.acquire.is_none()
            && let Some(remote) = &self.requests
        {
            let info = media_info(remote, title).await?;
            if let Some(id) = info.and_then(|info| info.id) {
                remote.delete(&format!("api/v1/media/{id}"), &[]).await?;
                known = true;
            }
        }
        Ok(self.clear_request(title).await? || known)
    }

    async fn clear_request(&self, title: Title) -> Result<bool> {
        let rows = self
            .db
            .write(move |db| {
                let row = params![title.media_type.as_str(), title.tmdb_id];
                let mut rows = 0;
                for table in ["external_requesters", "wishes", "request_withdrawals"] {
                    rows += db.execute(
                        &format!("DELETE FROM {table} WHERE media_type = ?1 AND tmdb_id = ?2"),
                        row,
                    )?;
                }
                Ok(rows)
            })
            .await?;
        self.forget_board();
        Ok(rows > 0)
    }

    async fn clear_pending_waiters(&self, title: Title) -> Result<()> {
        self.db
            .write(move |db| {
                let row = params![title.media_type.as_str(), title.tmdb_id];
                db.execute(
                    "DELETE FROM pending_requests WHERE media_type = ?1 AND tmdb_id = ?2",
                    row,
                )?;
                db.execute(
                    "DELETE FROM external_requesters
                     WHERE media_type = ?1 AND tmdb_id = ?2
                       AND NOT EXISTS (
                         SELECT 1 FROM wishes w
                         WHERE w.user_id = external_requesters.user_id
                           AND w.media_type = external_requesters.media_type
                           AND w.tmdb_id = external_requesters.tmdb_id
                           AND w.done_at IS NOT NULL
                       )",
                    row,
                )?;
                db.execute(
                    "DELETE FROM wishes WHERE media_type = ?1 AND tmdb_id = ?2 AND done_at IS NULL",
                    row,
                )?;
                Ok(())
            })
            .await?;
        self.forget_board();
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Notify {
    media_type: MediaType,
    tmdb_id: i64,
    enabled: bool,
}

/// Turns the alert for when a title is ready on or off.
pub async fn notify(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Notify>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    if session.role == "guest" {
        return Err(MEMBERS_ONLY);
    }
    let title = Title::new(body.media_type, body.tmdb_id)?;
    app.db
        .write(move |db| {
            if body.enabled {
                return wish(db, &session.user_id, title);
            }
            // Whether it was ever ready still counts, so only an open one goes.
            db.execute(
                "DELETE FROM wishes WHERE user_id = ?1 AND media_type = ?2 AND tmdb_id = ?3
                   AND done_at IS NULL",
                params![session.user_id, title.media_type.as_str(), title.tmdb_id],
            )?;
            Ok(())
        })
        .await?;
    Ok(Json(json!({ "ok": true, "wished": body.enabled })))
}

/// Tells people when what they wished for is ready.
pub async fn run(app: Arc<App>) {
    let placement = async {
        loop {
            if let Err(error) = reconcile(&app).await {
                eprintln!("error: placing requests: {error}");
            }
            tokio::time::sleep(ARRIVALS).await;
        }
    };
    let arrivals = async {
        loop {
            if let Err(error) = tell_arrivals(&app).await {
                eprintln!("error: looking for arrivals: {error}");
            }
            tokio::time::sleep(ARRIVALS).await;
        }
    };
    tokio::join!(placement, arrivals);
}

type Wishes = HashMap<(String, Option<String>), Vec<Title>>;

fn unresolved(db: &Connection) -> Result<Wishes> {
    let mut wishers = Wishes::new();
    let mut query = db.prepare(
        "SELECT w.user_id, u.upstream_user_id, w.media_type, w.tmdb_id
        FROM wishes w JOIN users u ON u.id = w.user_id
        WHERE w.done_at IS NULL AND u.revoked_at IS NULL",
    )?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let title = Title::parse(
            &row.get::<_, String>(2)?,
            &row.get::<_, i64>(3)?.to_string(),
        )?;
        wishers
            .entry((row.get(0)?, row.get(1)?))
            .or_default()
            .push(title);
    }
    Ok(wishers)
}

/// Keep readiness even for a viewer with alerts off. Queue one delivery per
/// subscribed browser, so a retry does not repeat successful deliveries.
fn ready(db: &Connection, user: &str, title: Title, name: &str) -> Result<usize> {
    let changed = db.execute(
        "UPDATE wishes SET done_at = ?4
         WHERE user_id = ?1 AND media_type = ?2 AND tmdb_id = ?3 AND done_at IS NULL",
        params![user, title.media_type.as_str(), title.tmdb_id, now()],
    )?;
    if changed > 0 {
        db.execute(
            "INSERT INTO arrival_alerts (user_id, media_type, tmdb_id, title, endpoint, next_attempt_at)
             SELECT u.id, ?2, ?3, ?4, p.endpoint, ?5
             FROM users u JOIN push_subscriptions p ON p.user_id = u.id
             WHERE u.id = ?1 AND u.revoked_at IS NULL AND u.alert_mode <> 'off'
             ON CONFLICT DO NOTHING",
            params![user, title.media_type.as_str(), title.tmdb_id, name, now()],
        )?;
    }
    Ok(changed)
}

pub async fn tell_arrivals(app: &Arc<App>) -> Result<usize> {
    let _turn = app.turns.wait("arrivals".into()).await;
    let wishers = app.db.read(unresolved).await?;
    let mut arrived = 0;
    if !wishers.is_empty() {
        let desk = app.desk(false).await?;
        for ((user, account), titles) in wishers {
            let viewer = Viewer {
                user_id: account.or_else(|| app.config.upstream.as_ref()?.user_id.clone()),
                device_id: "strimi".into(),
            };
            let shelf = match app.shelf(&viewer, false).await {
                Ok(shelf) => shelf,
                Err(error) => {
                    eprintln!("a viewer's shelf was unavailable: {error}");
                    continue;
                }
            };
            let mut ready_titles = Vec::new();
            for title in titles {
                let Some(item) = shelf.find(title).filter(|_| shelf.is_watchable(title)) else {
                    continue;
                };
                if desk
                    .standing(title, &shelf, None)
                    .is_some_and(|s| s.progress.phase != Phase::Ready)
                {
                    continue;
                }
                ready_titles.push((title, item.name.clone()));
            }
            if !ready_titles.is_empty() {
                arrived += app
                    .db
                    .write(move |db| {
                        let mut count = 0;
                        for (title, name) in ready_titles {
                            count += ready(db, &user, title, &name)?;
                        }
                        Ok(count)
                    })
                    .await?;
            }
        }
    }
    crate::push::deliver_arrivals(app).await?;
    Ok(arrived)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(rows: Value) -> HashMap<Title, Order> {
        orders(serde_json::from_value(rows).unwrap())
    }

    #[test]
    fn requests_for_one_title_come_together() {
        let row = |id: i64, status: i64, media: i64, extra: Value| {
            let mut row = json!({ "id": id, "status": status, "type": "tv", "is4k": false,
                "createdAt": format!("2026-01-0{id}T00:00:00Z"),
                "media": { "tmdbId": 7, "status": media }, "seasons": [{ "seasonNumber": id }],
                "requestedBy": { "id": id, "jellyfinUserId": format!("jf-{id}") } });
            for (name, value) in extra.as_object().unwrap() {
                row[name] = value.clone();
            }
            row
        };
        let none = json!({});
        let found = order(json!([
            row(1, 2, 3, none.clone()),
            row(2, 4, 3, none.clone()),
            row(3, DECLINED, 3, none.clone()),
            row(4, 2, 3, json!({ "is4k": true })),
        ]));
        let title = Title::new(MediaType::Tv, 7).unwrap();
        let both = &found[&title];
        assert!(!both.failed, "one of them is still open");
        assert_eq!(both.seasons, BTreeSet::from([1, 2]));
        let askers: Vec<_> = both
            .askers
            .iter()
            .map(|(who, _, ours)| (&**who, *ours))
            .collect();
        assert_eq!(askers, [("jf-1", true), ("jf-2", false)]);
        assert!(order(json!([row(2, FAILED, 3, none.clone())]))[&title].failed);
        assert!(order(json!([row(1, 2, DELETED, none)])).is_empty());
    }

    #[tokio::test]
    async fn turns_are_taken_one_at_a_time() {
        let turns = Turns::default();
        let title = Title::new(MediaType::Movie, 1).unwrap();
        let first = turns.title(title).unwrap();
        assert!(turns.title(title).is_err());
        assert!(turns.try_take("other".into()).is_some());
        drop(first);
        assert!(turns.title(title).is_ok());
    }
}
