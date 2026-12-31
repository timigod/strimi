//! Takes a title out of everything at once: the library, the programs that
//! fetch it, and the requests. Only the owner can.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    app::App,
    error::{Error, Result},
    library::require_item_id,
    media::{BAD_TITLE, MediaType, Title},
    upstream::{LibraryItem, Upstream, Viewer},
};

const OWNER_ONLY: Error = Error::new(
    StatusCode::FORBIDDEN,
    "owner_only",
    "Only the owner can remove titles.",
);
const NOT_FOUND: Error = Error::new(
    StatusCode::NOT_FOUND,
    "title_not_found",
    "That title is not here any more.",
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Removal {
    media_type: MediaType,
    tmdb_id: Option<i64>,
    item_id: Option<String>,
    // Accepted for older clients. Playback always protects a title.
    #[serde(default, rename = "force")]
    _force: bool,
}

pub async fn remove(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Removal>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    if !session.me.is_owner {
        return Err(OWNER_ONLY);
    }
    let named = body.tmdb_id.map(|id| Title::new(body.media_type, id));
    let named = named.transpose()?;
    if let Some(id) = &body.item_id {
        require_item_id(id)?;
    }
    if named.is_none() && body.item_id.is_none() {
        return Err(BAD_TITLE);
    }
    let viewer = app.viewer(&session)?;
    App::to_the_end(async move { take_out(&app, &viewer, body, named).await }).await
}

/// Done in an order that can be done again. Whatever is already gone counts as
/// done, so after a failure the same request carries on where it stopped.
async fn take_out(
    app: &Arc<App>,
    viewer: &Viewer,
    body: Removal,
    named: Option<Title>,
) -> Result<Json<Value>> {
    let _exclusive = app.playback.write().await;
    let shelf = app.shelf(viewer, true).await?;
    let item = match (&body.item_id, named) {
        (Some(id), _) => {
            let item = shelf.by_id(id).ok_or(NOT_FOUND)?;
            let theirs = item.title.map(|title| title.media_type);
            // An id for one thing and a number for another is a mistake.
            let same = named.is_none() || item.title == named;
            if !same || theirs.is_some_and(|theirs| theirs != body.media_type) {
                return Err(BAD_TITLE);
            }
            Some(item)
        }
        (None, Some(title)) => shelf.find(title),
        (None, None) => None,
    };
    let title = named.or_else(|| item?.title);
    let _turn = title.map(|title| app.turns.title(title)).transpose()?;
    let scope = removal_scope(
        app,
        viewer,
        title,
        item.map(|i| i.id.as_str()),
        body.media_type,
    )
    .await?;
    if (app.acquire.is_some() || body.media_type == MediaType::Tv)
        && (!shelf.complete
            || (app.acquire.is_some() && scope.unverified)
            || (app.acquire.is_none() && scope.grouped))
    {
        return Err(NOT_OWNED);
    }
    // First whoever would fetch it again, and last the note that it was wanted.
    let downloads = if let Some(native) = &app.acquire {
        let indexed = scope.files.into_iter().collect();
        let removed = native.remove(title.ok_or(NOT_FOUND)?, indexed).await?;
        if !removed && item.is_some() {
            return Err(NOT_FOUND);
        }
        removed
    } else {
        match title {
            Some(title) => app.downloads.remove(title).await?,
            None => false,
        }
    };
    if app.acquire.is_none()
        && let Some(upstream) = &app.upstream
    {
        if let Some(item) = item {
            // Playback protects the wider alias group. Only a matching
            // movie number authorizes deleting a second library item.
            for id in &scope.movie_copies {
                if *id != item.id {
                    upstream.delete_item(id).await?;
                }
            }
            upstream.delete_item(&item.id).await?;
        } else if downloads && let Err(error) = upstream.refresh_library().await {
            // It looks at its folders by itself too, only later.
            eprintln!("the library was not refreshed: {error}");
        }
    }
    app.caches.shelves.clear();
    let requests = match title {
        Some(title) => app.withdraw(title).await?,
        None => false,
    };
    if item.is_none() && !downloads && !requests {
        return Err(NOT_FOUND);
    }
    Ok(Json(json!({
        "ok": true,
        "removed": {
            "library": item.is_some(),
            "downloads": downloads,
            "requests": requests,
        },
    })))
}

const PLAYING: Error = Error::new(
    StatusCode::CONFLICT,
    "currently_playing",
    "Someone is watching this now.",
);
pub(crate) const NO_COPY: Error = Error::new(
    StatusCode::CONFLICT,
    "copy_unavailable",
    "This copy cannot be replaced safely.",
);

pub(crate) const NOT_OWNED: Error = Error::new(
    StatusCode::CONFLICT,
    "unverified_files",
    "Strimi cannot safely remove all the files for this title. Nothing was removed.",
);

#[derive(Default)]
struct Scope {
    movie_copies: Vec<String>,
    ids: HashSet<String>,
    unrelated: HashSet<String>,
    providers: HashSet<(String, String)>,
    folders: HashSet<PathBuf>,
    files: HashSet<PathBuf>,
    unverified: bool,
    grouped: bool,
}

fn providers(row: &LibraryItem) -> impl Iterator<Item = (String, String)> + '_ {
    row.provider_ids
        .iter()
        .flatten()
        .filter_map(|(key, value)| {
            let key = key.to_ascii_lowercase();
            let value = value.as_ref()?.trim();
            (matches!(key.as_str(), "tmdb" | "tvdb" | "imdb") && !value.is_empty())
                .then(|| (key, value.to_ascii_lowercase()))
        })
}

impl Scope {
    fn matches_path(&self, path: &Path) -> bool {
        self.files.contains(path)
            || path.ancestors().any(|dir| {
                self.folders.contains(dir)
                    || crate::acquire::tagged(dir)
                        .is_some_and(|n| self.providers.contains(&("tmdb".into(), n.to_string())))
            })
    }

    fn contains(&self, row: &LibraryItem) -> bool {
        self.ids.contains(&row.id)
            || row
                .series_id
                .as_ref()
                .is_some_and(|id| self.ids.contains(id))
            || row.path.as_deref().is_some_and(|p| self.matches_path(p))
    }

    fn include(&mut self, row: &LibraryItem) {
        self.ids.insert(row.id.clone());
        self.providers.extend(providers(row));
        if row.kind == "Series" {
            if let Some(path) = row.path.as_ref().filter(|p| !p.as_os_str().is_empty()) {
                self.folders.insert(path.clone());
            }
        } else {
            self.playable(row);
        }
    }

    fn playable(&mut self, row: &LibraryItem) {
        self.ids.insert(row.id.clone());
        // A single library card can represent several playable versions.
        let sources = row.media_sources.iter().flatten().map(|s| s.path.as_ref());
        for path in std::iter::once(row.path.as_ref()).chain(sources) {
            let Some(path) = path.filter(|p| !p.as_os_str().is_empty()) else {
                self.unverified = true;
                continue;
            };
            self.files.insert(path.clone());
            if row.is_episode()
                && let Some(parent) = path.parent()
            {
                self.folders.insert(parent.to_owned());
            }
        }
    }

    fn protects(&self, row: &LibraryItem, kind: MediaType) -> bool {
        if self.contains(row) {
            return true;
        }
        if matches!(
            (kind, row.kind.as_str()),
            (MediaType::Movie, "Episode" | "Series") | (MediaType::Tv, "Movie")
        ) {
            return false;
        }
        if providers(row).any(|p| self.providers.contains(&p)) {
            return true;
        }
        // Episode provider numbers identify the episode, not its show.
        let known_other = self.unrelated.contains(&row.id)
            || row
                .series_id
                .as_ref()
                .is_some_and(|id| self.unrelated.contains(id));
        let different_title = matches!(row.kind.as_str(), "Series" | "Movie")
            && row.title().is_some()
            && self.providers.iter().any(|(key, _)| key == "tmdb");
        !known_other && !different_title
    }
}

/// The playback write lock covers the entire check and the subsequent mutation.
async fn removal_scope(
    app: &App,
    viewer: &Viewer,
    title: Option<Title>,
    item: Option<&str>,
    kind: MediaType,
) -> Result<Scope> {
    let up = app.require_upstream()?;
    let scope = title_scope(up, viewer, title, item, kind).await?;
    if playing(&app.db, up, &scope, kind).await? {
        return Err(PLAYING);
    }
    Ok(scope)
}

pub(crate) async fn is_playing(db: &crate::db::Db, up: &Upstream, title: Title) -> Result<bool> {
    let viewer = Viewer {
        user_id: None,
        device_id: "strimi".into(),
    };
    let scope = title_scope(up, &viewer, Some(title), None, title.media_type).await?;
    playing(db, up, &scope, title.media_type).await
}

async fn title_scope(
    up: &Upstream,
    viewer: &Viewer,
    title: Option<Title>,
    item: Option<&str>,
    kind: MediaType,
) -> Result<Scope> {
    let mut scope = Scope::default();
    if let Some(t) = title {
        scope
            .providers
            .insert(("tmdb".into(), t.tmdb_id.to_string()));
    }
    if let Some(id) = item {
        scope.ids.insert(id.to_owned());
    }
    let tv = kind == MediaType::Tv;
    let rows = up
        .identity_rows(if tv { "Series" } else { "Movie" })
        .await
        .map_err(|_| NO_COPY)?;
    // Start with confirmed parents, then include aliases even when only an
    // external number or a media folder survived grouping.
    for row in &rows {
        if item == Some(&row.id) && row.title().is_some() && title.is_some() && row.title() != title
        {
            return Err(NO_COPY);
        }
        if scope.ids.contains(&row.id) || title.is_some() && row.title() == title {
            if !tv && title.is_some() && row.title() == title {
                scope.movie_copies.push(row.id.clone());
            }
            scope.include(row);
        }
    }
    // A folder can supply the identifier that links a third parent. Resolve
    // the whole group independently of the order of pages in the index.
    loop {
        let before = scope.ids.len();
        for row in &rows {
            if !scope.ids.contains(&row.id)
                && (scope.contains(row) || providers(row).any(|p| scope.providers.contains(&p)))
            {
                scope.include(row);
            }
        }
        if scope.ids.len() == before {
            break;
        }
    }
    scope.grouped = scope.ids.len() > 1;
    for row in &rows {
        if !scope.ids.contains(&row.id) && row.title().is_some() && title.is_some() {
            scope.unrelated.insert(row.id.clone());
        }
    }
    if tv {
        let episodes = up.identity_rows("Episode").await.map_err(|_| NO_COPY)?;
        if let Some(id) = item {
            for ep in up.episodes(viewer, id, None).await? {
                let parent = ep.series_id.as_deref().unwrap_or(id);
                if ep.playable_in(parent) && !scope.unrelated.contains(parent) {
                    scope.playable(&ep);
                }
            }
        }
        for ep in &episodes {
            if !ep.playable_in(ep.series_id.as_deref().unwrap_or_default()) {
                continue;
            }
            if scope.contains(ep) {
                scope.playable(ep);
            } else if ep
                .series_id
                .as_ref()
                .is_some_and(|id| scope.unrelated.contains(id))
            {
                scope.unrelated.insert(ep.id.clone());
            }
        }
        // A second folder without episode paths cannot prove importer ownership.
        for row in rows.iter().filter(|r| scope.ids.contains(&r.id)) {
            if row.path.as_ref().map_or(scope.grouped, |folder| {
                !scope.files.iter().any(|file| file.starts_with(folder))
                    && crate::acquire::tagged(folder) != title.map(|t| t.tmdb_id)
            }) {
                scope.unverified = true;
            }
        }
    }
    Ok(scope)
}

async fn playing(
    db: &crate::db::Db,
    up: &Upstream,
    scope: &Scope,
    kind: MediaType,
) -> Result<bool> {
    let leases = db
        .read(|db| {
            let mut query = db.prepare(
                "SELECT item_id,series_id,movie_tmdb_id,item_kind FROM watch_leases
            WHERE revoked_at IS NULL AND live_until>?1 AND expires_at>?1",
            )?;
            let rows = query.query_map([crate::util::now()], |row| {
                let movie: Option<i64> = row.get(2)?;
                Ok(LibraryItem {
                    id: row.get(0)?,
                    series_id: row.get(1)?,
                    kind: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    provider_ids: movie.map(|n| [("Tmdb".into(), Some(n.to_string()))].into()),
                    ..Default::default()
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await?;
    if leases.iter().any(|lease| scope.protects(lease, kind)) {
        return Ok(true);
    }
    let sessions = up
        .inventory_page("Sessions", &[])
        .await
        .map_err(|_| PLAYING)?;
    for session in sessions.as_array().ok_or(PLAYING)? {
        if let Some(playing) = session
            .as_object()
            .ok_or(PLAYING)?
            .get("NowPlayingItem")
            .filter(|v| !v.is_null())
        {
            let row: LibraryItem = serde_json::from_value(playing.clone()).map_err(|_| PLAYING)?;
            if scope.protects(&row, kind) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CopyRequest {
    media_type: MediaType,
    tmdb_id: i64,
    season_number: Option<u32>,
    episode_number: Option<u32>,
    reason: Option<String>,
    note: Option<String>,
    position_ms: Option<i64>,
}
impl CopyRequest {
    fn target(&self) -> Result<Title> {
        let title = Title::new(self.media_type, self.tmdb_id)?;
        match (title.is_movie(), self.season_number, self.episode_number) {
            (true, None, None) | (false, Some(1..), Some(1..)) => Ok(title),
            _ => Err(BAD_TITLE),
        }
    }
}

pub async fn report(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<CopyRequest>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let title = body.target()?;
    let reason =
        crate::util::line(body.reason.as_deref().unwrap_or_default(), 100).ok_or(BAD_TITLE)?;
    if body.note.as_ref().is_some_and(|n| n.chars().count() > 1000)
        || body.position_ms.is_some_and(|n| n < 0)
    {
        return Err(BAD_TITLE);
    }
    let id = crate::util::random_id();
    let saved = id.clone();
    let episode = body
        .season_number
        .zip(body.episode_number)
        .map_or(String::new(), |(s, e)| format!(" S{s:02}E{e:02}"));
    let message = crate::push::Message {
        title: "Problem with video".into(),
        body: format!("{reason}{episode}"),
        url: format!("/app/title/{}/{}", title.media_type.as_str(), title.tmdb_id),
        tag: format!("report-{id}"),
    };
    let admins=app.db.write(move |db|{
        db.execute("INSERT INTO media_reports(id,user_id,media_type,tmdb_id,season_number,episode_number,reason,note,position_ms,created_at)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",rusqlite::params![saved,session.user_id,title.media_type.as_str(),title.tmdb_id,
            body.season_number,body.episode_number,reason,body.note,body.position_ms,crate::util::now()])?;
        Ok(db.prepare("SELECT id FROM users WHERE (role='owner' OR is_admin) AND revoked_at IS NULL")?
            .query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)
    }).await?;
    tokio::spawn(async move {
        for admin in admins {
            if app.alert(&admin, &message).await.is_err() {
                eprintln!("video report alert failed");
            }
        }
    });
    Ok(Json(json!({"ok":true,"id":id})))
}

pub async fn replace(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<CopyRequest>,
) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    if !session.me.is_owner && !session.me.is_admin {
        return Err(OWNER_ONLY);
    }
    let title = body.target()?;
    let viewer = app.viewer(&session)?;
    App::to_the_end(async move {
        let _turn = app.turns.title(title)?;
        let _exclusive = app.playback.write().await;
        let shelf = app.shelf(&viewer, true).await?;
        if !shelf.complete {
            return Err(NO_COPY);
        }
        let id = shelf.find(title).map(|i| i.id.as_str());
        removal_scope(&app, &viewer, Some(title), id, title.media_type).await?;
        let (sn, ep) = (
            body.season_number.unwrap_or_default(),
            body.episode_number.unwrap_or_default(),
        );
        if let Some(native) = &app.acquire {
            native.replace_copy(title, sn, ep).await?;
        } else {
            app.downloads.replace_copy(title, sn, ep).await?;
            app.require_upstream()?.refresh_library().await?;
        }
        app.caches.shelves.clear();
        app.forget_board();
        app.db
            .write(move |db| {
                db.execute(
                    "UPDATE media_reports SET resolved_at=?1 WHERE media_type=?2 AND tmdb_id=?3
                AND season_number IS ?4 AND episode_number IS ?5 AND resolved_at IS NULL",
                    rusqlite::params![
                        crate::util::now(),
                        title.media_type.as_str(),
                        title.tmdb_id,
                        body.season_number,
                        body.episode_number
                    ],
                )?;
                Ok(())
            })
            .await?;
        Ok(Json(json!({"ok":true})))
    })
    .await
}
