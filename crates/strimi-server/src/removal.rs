//! Takes a title out of everything at once: the library, the programs that
//! fetch it, and the requests. Only the owner can.

use std::sync::Arc;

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
    upstream::Viewer,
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
    #[serde(default)]
    force: bool,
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
    if !body.force {
        ensure_idle(
            app,
            viewer,
            title,
            item.map(|i| i.id.as_str()),
            body.media_type,
        )
        .await?;
    }
    // First whoever would fetch it again, and last the note that it was wanted.
    let downloads = if let Some(native) = &app.acquire {
        let removed = native.remove(title.ok_or(NOT_FOUND)?).await?;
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

/// This runs under the write side of the playback lock. Web starts take the
/// read side before looking up their media, through committing the lease.
async fn ensure_idle(
    app: &App,
    viewer: &Viewer,
    title: Option<Title>,
    item: Option<&str>,
    kind: MediaType,
) -> Result<()> {
    let mut ids = std::collections::HashSet::new();
    if let Some(show) = title.filter(|t| !t.is_movie()) {
        let parents = app
            .require_upstream()?
            .series_parents()
            .await
            .map_err(|_| NO_COPY)?;
        if item
            .and_then(|id| parents.get(id))
            .is_some_and(|&id| id != show.tmdb_id)
        {
            return Err(NO_COPY);
        }
        ids.extend(
            parents
                .into_iter()
                .filter_map(|(id, tmdb)| (tmdb == show.tmdb_id).then_some(id)),
        );
    }
    if let Some(id) = item {
        ids.insert(id.to_owned());
        if kind == MediaType::Tv {
            for ep in app.require_upstream()?.episodes(viewer, id, None).await? {
                ids.insert(ep.id);
            }
        }
    }
    let web = app
        .db
        .read({
            let ids = ids.clone();
            move |db| {
                let mut query = db.prepare(
                    "SELECT item_id,series_id,movie_tmdb_id,item_kind FROM watch_leases
                WHERE revoked_at IS NULL AND live_until>?1 AND expires_at>?1",
                )?;
                let mut rows = query.query([crate::util::now()])?;
                while let Some(row) = rows.next()? {
                    let id: String = row.get(0)?;
                    let series: Option<String> = row.get(1)?;
                    let movie: Option<i64> = row.get(2)?;
                    let ty: Option<String> = row.get(3)?;
                    if ids.contains(&id)
                        || series.is_some_and(|s| ids.contains(&s))
                        || title.is_some_and(|t| t.is_movie() && movie == Some(t.tmdb_id))
                        || ids.is_empty()
                            && ty
                                .as_deref()
                                .is_none_or(|k| (k == "Movie") == (kind == MediaType::Movie))
                    {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
        })
        .await?;
    if web {
        return Err(PLAYING);
    }
    let sessions = app
        .require_upstream()?
        .inventory_page("Sessions", &[])
        .await?;
    for session in sessions.as_array().ok_or(NO_COPY)? {
        let playing = &session.as_object().ok_or(NO_COPY)?.get("NowPlayingItem");
        let Some(p) = playing.filter(|v| !v.is_null()) else {
            continue;
        };
        if ["Id", "SeriesId"]
            .iter()
            .any(|k| p[*k].as_str().is_some_and(|id| ids.contains(id)))
        {
            return Err(PLAYING);
        }
        let ty = p["Type"].as_str();
        if matches!(
            (kind, ty),
            (MediaType::Movie, Some("Series" | "Episode")) | (MediaType::Tv, Some("Movie"))
        ) {
            continue;
        }
        if ty != Some("Episode")
            && let Some(t) = title
            && let Some(n) = p["ProviderIds"]["Tmdb"]
                .as_i64()
                .or_else(|| p["ProviderIds"]["Tmdb"].as_str()?.parse().ok())
        {
            if t.tmdb_id == n {
                return Err(PLAYING);
            }
            continue;
        }
        if ids.is_empty()
            || p["Id"].as_str().is_none()
            || (kind == MediaType::Tv && p["SeriesId"].as_str().is_none())
        {
            return Err(PLAYING);
        }
    }
    Ok(())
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
        ensure_idle(&app, &viewer, Some(title), id, title.media_type).await?;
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
