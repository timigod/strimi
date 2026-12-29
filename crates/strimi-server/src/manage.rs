//! Running the place: people, their devices, invites and who signed in.
//!
//! The same routes are mounted twice. `/api/manage` is for the owner, and for
//! people the owner made admins. `/api/admin` is for a private admin page that
//! knows `STRIMI_ADMIN_SECRET`, and for the owner. Admins manage their own invitees. They can
//! also issue recovery codes for any account except the owner.

use std::sync::Arc;

use axum::{
    Extension, Json, Router,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::Response,
    routing::{delete, get, patch, post},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

use crate::{
    accounts,
    app::App,
    auth::end_everywhere,
    devices::{MAX_LABEL, record},
    error::{Error, Result},
    util::{encode, hex, line, now, random_bytes, sha256, unhex},
};

const DAY: i64 = 60 * 60 * 24;
const INVITE_DAYS: i64 = 30;
const MAX_NAME: usize = 50;
const EVENTS: i64 = 100;
const MAX_LIMIT: i64 = 5;

const FORBIDDEN: Error = Error::new(
    StatusCode::FORBIDDEN,
    "not_allowed",
    "You cannot do that here.",
);
const NO_FRIEND: Error = Error::new(
    StatusCode::NOT_FOUND,
    "no_such_friend",
    "That person is not here any more.",
);

/// Whoever is running things. Only `authorize` makes one.
#[derive(Clone, Debug)]
struct Actor {
    /// None for the private admin page, which is nobody in particular.
    id: Option<String>,
    is_owner: bool,
}

#[derive(Clone, Copy)]
enum Door {
    Manage,
    Admin,
}

pub fn routes(app: &Arc<App>) -> Router<Arc<App>> {
    Router::new()
        .nest("/manage", behind(app, Door::Manage))
        .nest("/admin", behind(app, Door::Admin))
}

fn behind(app: &Arc<App>, door: Door) -> Router<Arc<App>> {
    let guard = move |State(app): State<Arc<App>>, request: Request, next: Next| async move {
        authorize(&app, door, request, next).await
    };
    let routes = if matches!(door, Door::Admin) && app.acquire.is_some() {
        Router::new()
            .route("/acquire/status", get(acquire_status))
            .route("/acquire/tick", post(acquire_tick))
            .route("/acquire/keep", post(pin))
            .route("/acquire/keep/{media_type}/{tmdb_id}", delete(unpin))
            .route("/retention/plan", get(retention_plan))
            .route("/retention/run", post(retention_run))
    } else {
        Router::new()
    };
    let routes = if matches!(door, Door::Manage) {
        routes.route("/users/{id}/sign-in-code", post(sign_in_code))
    } else {
        routes
    };
    routes
        .route("/friends", get(friends))
        .route("/friends/{id}", patch(change_friend))
        .route("/friends/{id}/revoke", post(revoke_friend))
        .route("/friends/{id}/devices", get(friend_devices))
        .route(
            "/friends/{id}/devices/{kind}/{device_id}",
            delete(remove_friend_device),
        )
        .route("/invites", get(invites).post(create_invite))
        .route("/invites/{hash}/cancel", post(cancel_invite))
        .route("/activity", get(activity))
        .route("/health", get(health))
        .route_layer(middleware::from_fn_with_state(Arc::clone(app), guard))
}

async fn sign_in_code(
    State(app): State<Arc<App>>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    app.db.write(move |db| {
        let owner: bool = db.query_row(
            "SELECT role = 'owner' FROM users WHERE id = ?1 AND revoked_at IS NULL AND role <> 'guest'",
            [&id], |row| row.get(0)
        ).optional()?.ok_or(NO_FRIEND)?;
        if owner && !actor.is_owner { return Err(FORBIDDEN); }
        let expires = now() + crate::auth::CODE_SECONDS;
        let code = crate::auth::issue_code(db, &id, expires)?;
        Ok(Json(json!({"code": code, "expiresAt": expires})))
    }).await
}

async fn authorize(app: &App, door: Door, mut request: Request, next: Next) -> Result<Response> {
    let actor = match door {
        Door::Manage => signed_in(app, request.headers()).await?.ok_or(FORBIDDEN)?,
        Door::Admin => match request.headers().get("x-strimi-admin-secret") {
            // A wrong secret is refused, whoever else is signed in.
            Some(given) => {
                let expected = app.config.admin_secret.as_deref().ok_or(FORBIDDEN)?;
                if !bool::from(expected.as_bytes().ct_eq(given.as_bytes())) {
                    return Err(FORBIDDEN);
                }
                Actor {
                    id: None,
                    is_owner: true,
                }
            }
            None => signed_in(app, request.headers())
                .await?
                .filter(|actor| actor.is_owner)
                .ok_or(FORBIDDEN)?,
        },
    };
    request.extensions_mut().insert(actor);
    Ok(next.run(request).await)
}

/// The person behind a session, if they run things at all.
async fn signed_in(app: &App, headers: &HeaderMap) -> Result<Option<Actor>> {
    let session = app.require_session(headers).await?;
    let is_owner = session.me.is_owner;
    Ok((is_owner || session.me.is_admin).then_some(Actor {
        id: Some(session.user_id),
        is_owner,
    }))
}

struct Friend {
    is_owner: bool,
    device_limit: Option<i64>,
}

/// Finds somebody this actor may change. An admin hears the same about people
/// who do not exist as about people who are not theirs.
fn managed(db: &Connection, actor: &Actor, id: &str) -> Result<Friend> {
    let found: Option<(bool, bool, Option<i64>, Option<String>)> = db
        .query_row(
            "SELECT role = 'owner', is_admin, device_limit, invited_by FROM users
             WHERE id = ?1 AND role <> 'guest' AND revoked_at IS NULL",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    if actor.is_owner {
        let (is_owner, _, device_limit, _) = found.ok_or(NO_FRIEND)?;
        return Ok(Friend {
            is_owner,
            device_limit,
        });
    }
    let (is_owner, is_admin, device_limit, invited_by) = found.ok_or(FORBIDDEN)?;
    if is_owner || is_admin || actor.id.is_none() || invited_by != actor.id {
        return Err(FORBIDDEN);
    }
    Ok(Friend {
        is_owner,
        device_limit,
    })
}

async fn friends(
    State(app): State<Arc<App>>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Value>> {
    let friends: Vec<Value> = app
        .db
        .read(move |db| {
            Ok(db
                .prepare(
                    "SELECT u.id, u.name, u.role, u.is_admin, u.device_limit, u.invited_by, i.name,
                       u.created_at,
                       (SELECT MAX(s.last_seen_at) FROM sessions s WHERE s.user_id = u.id)
                     FROM users u LEFT JOIN users i ON i.id = u.invited_by
                     WHERE u.role <> 'guest' AND u.revoked_at IS NULL
                     ORDER BY u.created_at DESC, u.id",
                )?
                .query_map([], |row| {
                    let role: String = row.get(2)?;
                    let is_owner = role == "owner";
                    let is_admin: bool = row.get(3)?;
                    let invited_by: Option<String> = row.get(5)?;
                    let theirs = invited_by.is_some() && invited_by == actor.id;
                    Ok(json!({
                        "id": row.get::<_, String>(0)?,
                        "name": row.get::<_, String>(1)?,
                        "role": role,
                        "isOwner": is_owner,
                        "isAdmin": is_admin,
                        "deviceLimit": row.get::<_, Option<i64>>(4)?,
                        "invitedBy": invited_by,
                        "invitedByName": row.get::<_, Option<String>>(6)?,
                        "createdAt": row.get::<_, i64>(7)?,
                        "lastSeenAt": row.get::<_, Option<i64>>(8)?,
                        "canManage": actor.is_owner || (theirs && !is_owner && !is_admin),
                    }))
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    Ok(Json(json!({ "friends": friends })))
}

/// Tells a value that was left out from one that was sent as null.
fn sent<'de, D: Deserializer<'de>>(value: D) -> Result<Option<Option<i64>>, D::Error> {
    Option::deserialize(value).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Change {
    name: Option<String>,
    is_admin: Option<bool>,
    /// Null for as many devices as they like.
    #[serde(default, deserialize_with = "sent")]
    device_limit: Option<Option<i64>>,
}

async fn change_friend(
    State(app): State<Arc<App>>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
    Json(change): Json<Change>,
) -> Result<Json<Value>> {
    let name = match change.name.as_deref() {
        Some(name) => Some(line(name, MAX_NAME).ok_or(Error::bad_request(
            "bad_name",
            "Give a name of at most 50 letters.",
        ))?),
        None => None,
    };
    let limit = change.device_limit;
    if matches!(limit, Some(Some(limit)) if !(1..=MAX_LIMIT).contains(&limit)) {
        return Err(Error::bad_request(
            "bad_limit",
            "Choose between 1 and 5 devices.",
        ));
    }
    // Making somebody an admin, or lifting their limit, is the owner's to do.
    if !actor.is_owner && (change.is_admin.is_some() || limit == Some(None)) {
        return Err(FORBIDDEN);
    }
    let (who, target) = (actor.clone(), id.clone());
    let friend = app.db.read(move |db| managed(db, &who, &target)).await?;
    if friend.is_owner && limit.is_some() {
        return Err(Error::bad_request(
            "owner_has_no_limit",
            "An owner can use as many devices as they like.",
        ));
    }
    let tvs = match limit {
        Some(Some(_)) => app.tvs(&id).await?,
        _ => Vec::new(),
    };
    app.db
        .write(move |db| {
            let friend = managed(db, &actor, &id)?;
            if let Some(limit) = limit {
                if !actor.is_owner && friend.device_limit.is_none() {
                    return Err(FORBIDDEN);
                }
                set_limit(db, &id, limit, crate::devices::tv_slots(db, &id, &tvs)?)?;
            }
            if let Some(is_admin) = change.is_admin {
                if friend.is_owner {
                    return Err(FORBIDDEN);
                }
                db.execute(
                    "UPDATE users SET is_admin = ?2 WHERE id = ?1",
                    params![id, is_admin],
                )?;
                if !is_admin {
                    cancel_invites_of(db, &id)?;
                }
            }
            if let Some(name) = name {
                db.execute("UPDATE users SET name = ?2 WHERE id = ?1", [&id, &name])?;
            }
            Ok(())
        })
        .await?;
    Ok(Json(json!({ "ok": true })))
}

fn set_limit(db: &Connection, id: &str, limit: Option<i64>, tvs: usize) -> Result<()> {
    if let Some(limit) = limit {
        let browsers: i64 = db.query_row(
            "SELECT COUNT(*) FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.user_id = ?1 AND s.revoked_at IS NULL AND s.expires_at > ?2
               AND s.user_epoch = u.revocation_epoch",
            params![id, now()],
            |row| row.get(0),
        )?;
        if browsers.saturating_add_unsigned(tvs as u64) > limit {
            return Err(Error::new(
                StatusCode::CONFLICT,
                "too_many_devices",
                "Remove some of their devices first.",
            ));
        }
    }
    db.execute(
        "UPDATE users SET device_limit = ?2 WHERE id = ?1",
        params![id, limit],
    )?;
    Ok(())
}

fn cancel_invites_of(db: &Connection, id: &str) -> Result<()> {
    db.execute(
        "UPDATE invites SET cancelled_at = ?2
         WHERE created_by = ?1 AND redeemed_at IS NULL AND cancelled_at IS NULL",
        params![id, now()],
    )?;
    Ok(())
}

async fn revoke_friend(
    State(app): State<Arc<App>>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let (account, managed) = app
        .db
        .write(move |db| {
            let friend = managed(db, &actor, &id)?;
            if actor.id.as_deref() == Some(&id) {
                return Err(FORBIDDEN);
            }
            let owners: i64 = db.query_row(
                "SELECT COUNT(*) FROM users WHERE role = 'owner' AND revoked_at IS NULL",
                [],
                |row| row.get(0),
            )?;
            if friend.is_owner && owners <= 1 {
                return Err(Error::new(
                    StatusCode::CONFLICT,
                    "last_owner",
                    "Somebody has to own this place.",
                ));
            }
            revoke(db, &id)
        })
        .await?;
    app.streams_ended();
    app.forget_board();
    // What became of their account on the media server, for other apps.
    let state = match account {
        None => "none",
        // Strimi did not make it, so it is not Strimi's to delete.
        Some(_) if !managed => "kept",
        Some(account) if accounts::remove(&app, account.clone()).await => "removed",
        Some(_) => "pending",
    };
    Ok(Json(json!({ "ok": true, "mediaAccount": state })))
}

/// Ends everything somebody has here, for good. Returns their account on the
/// media server, and whether Strimi made it.
fn revoke(db: &Connection, id: &str) -> Result<(Option<String>, bool)> {
    let at = now();
    end_everywhere(db, id)?;
    record(db, id, "revoked", None)?;
    db.execute("DELETE FROM app_logins WHERE user_id = ?1", [id])?;
    db.execute(
        "UPDATE sign_in_codes SET used_at = ?2 WHERE user_id = ?1 AND used_at IS NULL",
        params![id, at],
    )?;
    db.execute("DELETE FROM passkeys WHERE user_id = ?1", [id])?;
    db.execute("DELETE FROM device_add_codes WHERE user_id = ?1", [id])?;
    cancel_invites_of(db, id)?;
    // The people they invited are the owner's from now on.
    db.execute(
        "UPDATE users SET invited_by = NULL WHERE invited_by = ?1",
        [id],
    )?;
    let (account, managed): (Option<String>, bool) = db.query_row(
        "SELECT upstream_user_id, upstream_managed FROM users WHERE id = ?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    db.execute(
        "UPDATE users SET revoked_at = ?2, is_admin = 0,
           upstream_user_id = CASE upstream_managed WHEN 1 THEN NULL ELSE upstream_user_id END
         WHERE id = ?1",
        params![id, at],
    )?;
    crate::requests::release_pending_for_user(db, id)?;
    if let (Some(account), true) = (&account, managed) {
        // Tried at once by the request itself, so this one can wait a little.
        accounts::remove_later(db, account, at + 60)?;
    }
    Ok((account, managed))
}

async fn friend_devices(
    State(app): State<Arc<App>>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let target = id.clone();
    app.db.read(move |db| managed(db, &actor, &target)).await?;
    Ok(Json(app.devices_of(&id, None).await?))
}

async fn remove_friend_device(
    State(app): State<Arc<App>>,
    Extension(actor): Extension<Actor>,
    Path((id, kind, device_id)): Path<(String, String, String)>,
) -> Result<Json<Value>> {
    let target = id.clone();
    app.db.read(move |db| managed(db, &actor, &target)).await?;
    app.remove_device(&id, &kind, device_id, None).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn invites(
    State(app): State<Arc<App>>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Value>> {
    let invites: Vec<Value> = app
        .db
        .read(move |db| {
            Ok(db
                .prepare(
                    "SELECT i.hash, i.label, i.expires_at, i.is_owner, i.unlimited, i.created_by,
                       u.name
                     FROM invites i LEFT JOIN users u ON u.id = i.created_by
                     WHERE i.redeemed_at IS NULL AND i.cancelled_at IS NULL AND i.expires_at > ?1
                       AND (?2 OR i.created_by = ?3)
                     ORDER BY i.expires_at, i.hash",
                )?
                .query_map(params![now(), actor.is_owner, actor.id], |row| {
                    Ok(json!({
                        "hash": hex(&row.get::<_, Vec<u8>>(0)?),
                        "label": row.get::<_, Option<String>>(1)?,
                        "expiresAt": row.get::<_, i64>(2)?,
                        "isOwner": row.get::<_, bool>(3)?,
                        "unlimited": row.get::<_, bool>(4)?,
                        "createdBy": row.get::<_, Option<String>>(5)?,
                        "createdByName": row.get::<_, Option<String>>(6)?,
                    }))
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    Ok(Json(json!({ "invites": invites })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewInvite {
    label: Option<String>,
    days: Option<i64>,
    #[serde(default)]
    unlimited: bool,
    /// Makes whoever uses it an owner too.
    #[serde(default)]
    is_owner: bool,
}

async fn create_invite(
    State(app): State<Arc<App>>,
    Extension(actor): Extension<Actor>,
    headers: HeaderMap,
    Json(body): Json<NewInvite>,
) -> Result<(StatusCode, Json<Value>)> {
    if !actor.is_owner && (body.unlimited || body.is_owner) {
        return Err(FORBIDDEN);
    }
    let label = match body.label.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(label) => Some(line(label, MAX_LABEL).ok_or(Error::bad_request(
            "bad_label",
            "Use at most 60 letters for the label.",
        ))?),
    };
    let days = body.days.unwrap_or(INVITE_DAYS);
    if !(1..=INVITE_DAYS).contains(&days) {
        return Err(Error::bad_request("bad_days", "Choose 1 to 30 days."));
    }
    let site = app.site(&headers)?;
    let token = encode(&random_bytes::<32>());
    let hash = sha256(token.as_bytes());
    let expires_at = now() + days * DAY;
    let answer = json!({
        "url": format!("{}/invite/{token}", site.origin),
        "token": token,
        "hash": hex(&hash),
        "expiresAt": expires_at,
    });
    app.db
        .write(move |db| {
            db.execute(
                "INSERT INTO invites (hash, label, created_by, is_owner, unlimited, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    hash,
                    label,
                    actor.id,
                    body.is_owner,
                    body.unlimited || body.is_owner,
                    expires_at
                ],
            )?;
            Ok(())
        })
        .await?;
    Ok((StatusCode::CREATED, Json(answer)))
}

async fn cancel_invite(
    State(app): State<Arc<App>>,
    Extension(actor): Extension<Actor>,
    Path(hash): Path<String>,
) -> Result<Json<Value>> {
    app.db
        .write(move |db| {
            const GONE: Error = Error::new(
                StatusCode::NOT_FOUND,
                "no_such_invite",
                "That invite is not open any more.",
            );
            let hash = unhex(&hash).ok_or(GONE)?;
            let created_by: Option<String> = db
                .query_row(
                    "SELECT created_by FROM invites
                     WHERE hash = ?1 AND redeemed_at IS NULL AND cancelled_at IS NULL",
                    [&hash],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(GONE)?;
            if !actor.is_owner && created_by != actor.id {
                return Err(FORBIDDEN);
            }
            db.execute(
                "UPDATE invites SET cancelled_at = ?2 WHERE hash = ?1",
                params![hash, now()],
            )?;
            Ok(())
        })
        .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    user_id: Option<String>,
    /// Only what came before this event, for the next page.
    before: Option<i64>,
}

/// Who signed in from where. The owner sees everybody. An admin sees themselves
/// and the friends they look after, the same ones `managed` lets them change.
async fn activity(
    State(app): State<Arc<App>>,
    Extension(actor): Extension<Actor>,
    Query(window): Query<Window>,
) -> Result<Json<Value>> {
    let events: Vec<Value> = app
        .db
        .read(move |db| {
            Ok(db
                .prepare(
                    "SELECT id, user_id, user_name, at, event, ip, country, region, city, isp
                     FROM access_events
                     WHERE id < ?1 AND (?2 IS NULL OR user_id = ?2)
                       AND (?4 OR user_id = ?5 OR user_id IN (SELECT id FROM users
                         WHERE invited_by = ?5 AND role = 'friend' AND is_admin = 0))
                     ORDER BY id DESC LIMIT ?3",
                )?
                .query_map(
                    params![
                        window.before.unwrap_or(i64::MAX),
                        window.user_id,
                        EVENTS,
                        actor.is_owner,
                        actor.id
                    ],
                    |row| {
                        let text = |at| row.get::<_, Option<String>>(at);
                        Ok(json!({
                            "id": row.get::<_, i64>(0)?,
                            "userId": text(1)?,
                            "name": text(2)?,
                            "at": row.get::<_, i64>(3)?,
                            "event": text(4)?,
                            "ip": text(5)?,
                            "country": text(6)?,
                            "region": text(7)?,
                            "city": text(8)?,
                            "isp": text(9)?,
                        }))
                    },
                )?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    Ok(Json(json!({ "events": events })))
}

async fn health(State(app): State<Arc<App>>) -> Result<Json<Value>> {
    let upstream = match &app.upstream {
        Some(upstream) => upstream.is_well().await,
        None => false,
    };
    let (friends, invites): (i64, i64) = app
        .db
        .read(|db| {
            Ok(db.query_row(
                "SELECT
                   (SELECT COUNT(*) FROM users WHERE role <> 'guest' AND revoked_at IS NULL),
                   (SELECT COUNT(*) FROM invites WHERE redeemed_at IS NULL
                      AND cancelled_at IS NULL AND expires_at > ?1)",
                [now()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .await?;
    Ok(Json(json!({
        "ok": true,
        "upstream": upstream,
        "activeFriends": friends,
        "pendingInvites": invites,
    })))
}

fn native(app: &App) -> Result<&crate::acquire::AcquireHandle> {
    app.acquire.as_ref().ok_or(FORBIDDEN)
}
async fn acquire_status(State(app): State<Arc<App>>) -> Result<Json<Value>> {
    Ok(Json(native(&app)?.status_snapshot()))
}
async fn acquire_tick(State(app): State<Arc<App>>) -> Result<Json<Value>> {
    native(&app)?.tick().await.map(Json)
}
async fn retention_plan(State(app): State<Arc<App>>) -> Result<Json<Value>> {
    native(&app)?.retention(None).await.map(Json)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RetentionRun {
    #[serde(default)]
    execute: bool,
}
async fn retention_run(
    State(app): State<Arc<App>>,
    Json(body): Json<RetentionRun>,
) -> Result<Json<Value>> {
    native(&app)?.retention(Some(body.execute)).await.map(Json)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Keep {
    media_type: crate::media::MediaType,
    tmdb_id: i64,
}
async fn pin(State(app): State<Arc<App>>, Json(body): Json<Keep>) -> Result<Json<Value>> {
    native(&app)?
        .keep(
            crate::media::Title::new(body.media_type, body.tmdb_id)?,
            true,
        )
        .await
        .map(Json)
}
async fn unpin(
    State(app): State<Arc<App>>,
    Path((kind, id)): Path<(String, String)>,
) -> Result<Json<Value>> {
    native(&app)?
        .keep(crate::media::Title::parse(&kind, &id)?, false)
        .await
        .map(Json)
}
