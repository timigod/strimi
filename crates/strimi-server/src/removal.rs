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
