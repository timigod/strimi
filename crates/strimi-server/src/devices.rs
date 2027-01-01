//! Where people are signed in: browsers here, and TVs on the media server.

use std::{convert::Infallible, net::IpAddr, net::SocketAddr, sync::Arc};

use axum::{
    Json,
    extract::{ConnectInfo, FromRequestParts, Path, State},
    http::{Extensions, HeaderMap, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    app::App,
    auth::{self, Me, session_token},
    error::{Error, Result},
    passkeys,
    upstream::MediaDevice,
    util::{encode, line, now, sha256},
};

/// How long somebody has to pick the device that makes room for a new one.
const REPLACE_SECONDS: i64 = 60 * 5;
pub const MAX_LABEL: usize = 60;
const MAX_PLACE: usize = 100;

const NO_DEVICE: Error = Error::new(
    StatusCode::NOT_FOUND,
    "no_such_device",
    "That device is not signed in any more.",
);
const SHARED: Error = Error::new(
    StatusCode::CONFLICT,
    "device_shared",
    "Other people use that device too. Sign out on the device itself.",
);
pub const NOT_ACCEPTED: Error = Error::new(
    StatusCode::UNAUTHORIZED,
    "passkey_not_accepted",
    "That did not work. Try again.",
);

/// Roughly where somebody is, when the proxy in front says so. Strimi never
/// looks this up itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    country: Option<String>,
    region: Option<String>,
    city: Option<String>,
    isp: Option<String>,
}

impl Place {
    fn from(headers: &HeaderMap) -> Self {
        let text = |name: &str| {
            let value = std::str::from_utf8(headers.get(name)?.as_bytes()).ok()?;
            line(value, MAX_PLACE)
        };
        // These two stand for an address nobody can place.
        let country = text("cf-ipcountry").filter(|code| !matches!(code.as_str(), "XX" | "T1"));
        Self {
            country: country.or_else(|| text("x-geo-country")),
            region: text("x-geo-region"),
            city: text("x-geo-city"),
            isp: text("x-geo-isp"),
        }
    }
}

/// The browser behind a request: where it is, what to call it, and the
/// session it already has.
#[derive(Clone, Debug, Default)]
pub struct Caller {
    pub ip: Option<String>,
    pub place: Place,
    pub label: String,
    session_hash: Option<Vec<u8>>,
}

impl Caller {
    /// Pairing always adds a new session, even if the poll carried a cookie.
    pub(crate) fn desktop(mut self, label: String) -> Self {
        self.session_hash = None;
        self.label = label;
        self
    }

    /// Uses the name somebody gave their device, when they gave one.
    pub fn named(mut self, label: Option<&str>) -> Self {
        if let Some(label) = label.and_then(|label| line(label, MAX_LABEL)) {
            self.label = label;
        }
        self
    }
}

impl<S: Sync> FromRequestParts<S> for Caller {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>();
        let near = peer.is_some_and(|ConnectInfo(peer)| is_near(peer.ip()));
        let text = |name| {
            parts
                .headers
                .get(name)
                .and_then(|value| value.to_str().ok())
        };
        Ok(Self {
            ip: address_of(&parts.extensions, &parts.headers).map(|ip| ip.to_string()),
            place: if near {
                Place::from(&parts.headers)
            } else {
                Place::default()
            },
            label: browser_name(text(header::USER_AGENT).unwrap_or_default()),
            session_hash: session_token(&parts.headers).map(|token| sha256(&token)),
        })
    }
}

/// The address a request came from, when the server knows its connection.
pub fn address_of(extensions: &Extensions, headers: &HeaderMap) -> Option<IpAddr> {
    let ConnectInfo(peer) = extensions.get::<ConnectInfo<SocketAddr>>()?;
    Some(address(peer.ip(), headers))
}

fn is_near(peer: IpAddr) -> bool {
    match peer.to_canonical() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
    }
}

/// A proxy next to this program says who it speaks for. Nobody else is
/// believed, and only the last name counts: that is the one the proxy wrote.
fn address(peer: IpAddr, headers: &HeaderMap) -> IpAddr {
    let peer = peer.to_canonical();
    let named = || {
        let last = headers.get_all("x-forwarded-for").iter().next_back()?;
        let last = last.to_str().ok()?.rsplit(',').next()?.trim();
        Some(last.parse::<IpAddr>().ok()?.to_canonical())
    };
    if is_near(peer) {
        named().unwrap_or(peer)
    } else {
        peer
    }
}

fn browser_name(agent: &str) -> String {
    let first = |names: &[(&str, &'static str)]| {
        let mut names = names.iter();
        Some(names.find(|(mark, _)| agent.contains(mark))?.1)
    };
    // Every browser also claims to be the ones after it.
    let browser = first(&[
        ("Edg", "Edge"),
        ("Firefox", "Firefox"),
        ("FxiOS", "Firefox"),
        ("Chrome", "Chrome"),
        ("CriOS", "Chrome"),
        ("Safari", "Safari"),
    ]);
    let system = first(&[
        ("Android", "Android"),
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Windows", "Windows"),
        ("Macintosh", "Mac"),
        ("Linux", "Linux"),
    ]);
    let browser = browser.unwrap_or("Browser");
    system.map_or_else(
        || browser.to_owned(),
        |system| format!("{browser} · {system}"),
    )
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    id: String,
    kind: &'static str,
    name: String,
    seen_at: Option<i64>,
    current: bool,
    shared: bool,
}

/// The media server's own id for a device can say what program it runs.
fn tv_id(device: &MediaDevice) -> String {
    encode(&sha256(device.id.as_bytes()))
}

fn device_list(browsers: Vec<Device>, tvs: &[MediaDevice]) -> Vec<Device> {
    let tvs = tvs.iter().map(|tv| Device {
        id: tv_id(tv),
        kind: "tv",
        name: tv.name.clone(),
        seen_at: tv.seen_at,
        current: false,
        shared: tv.shared,
    });
    browsers.into_iter().chain(tvs).collect()
}

fn browsers(db: &Connection, user_id: &str, current: Option<&str>) -> Result<Vec<Device>> {
    Ok(db
        .prepare_cached(
            "SELECT s.id, s.label, s.last_seen_at FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.user_id = ?1 AND s.revoked_at IS NULL AND s.expires_at > ?2
               AND s.user_epoch = u.revocation_epoch
             ORDER BY s.last_seen_at DESC, s.id",
        )?
        .query_map(params![user_id, now()], |row| {
            let id: String = row.get(0)?;
            Ok(Device {
                current: current == Some(&id),
                id,
                kind: "web",
                name: row.get(1)?,
                seen_at: row.get(2)?,
                shared: false,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// Notes what happened, and where from when they did it themselves.
pub fn record(db: &Connection, user_id: &str, event: &str, from: Option<&Caller>) -> Result<()> {
    let ip = from.and_then(|caller| caller.ip.as_deref());
    let place = from.map(|caller| caller.place.clone()).unwrap_or_default();
    db.execute(
        "INSERT INTO access_events (user_id, user_name, at, event, ip, country, region, city, isp)
         SELECT id, name, ?2, ?3, ?4, ?5, ?6, ?7, ?8 FROM users WHERE id = ?1",
        params![
            user_id,
            now(),
            event,
            ip,
            place.country,
            place.region,
            place.city,
            place.isp
        ],
    )?;
    Ok(())
}

pub(crate) fn tv_slots(db: &Connection, user_id: &str, tvs: &[MediaDevice]) -> Result<usize> {
    let count = tvs.iter().filter(|tv| tv.infuse).count();
    if count > 1
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM app_logins WHERE user_id=?)",
            [user_id],
            |r| r.get::<_, bool>(0),
        )?
    {
        Ok(tvs.len() - count + 1)
    } else {
        Ok(tvs.len())
    }
}

/// How signing in ended.
pub enum Entry {
    Open { token: String, me: Me },
    Full(Value),
}

/// Signs somebody in, unless they are on as many devices as they may have.
/// Then they are offered the list, to pick one to remove.
pub fn enter(
    db: &Connection,
    user_id: &str,
    caller: &Caller,
    tvs: &[MediaDevice],
    event: &str,
) -> Result<Entry> {
    let me = Me::find(db, user_id)?.ok_or(NOT_ACCEPTED)?;
    // The session this browser had is replaced, so it takes no room.
    let previous: Option<(String, String)> = db
        .query_row(
            "SELECT id, user_id FROM sessions WHERE token_hash = ?1 AND revoked_at IS NULL",
            [&caller.session_hash],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let previous_id = previous.as_ref().map(|(id, _)| id.as_str());
    let open = browsers(db, user_id, previous_id)?;
    let others = open.iter().filter(|device| !device.current).count();
    if let Some(limit) = me.device_limit
        && i64::try_from(others + tv_slots(db, user_id, tvs)?).unwrap_or(i64::MAX) >= limit
    {
        let payload = json!({ "userId": user_id });
        let pending = passkeys::begin(db, passkeys::Kind::Replace, "", &payload, REPLACE_SECONDS)?;
        let message = "Remove a device to sign in on this one.";
        return Ok(Entry::Full(json!({
            "code": "device_limit_reached",
            "error": { "code": "device_limit_reached", "message": message },
            "pending": pending,
            "limit": limit,
            "devices": device_list(open, tvs),
        })));
    }
    if let Some(id) = previous_id {
        auth::end_session(db, id)?;
    }
    let token = auth::open_session(db, user_id, &caller.label)?.ok_or(NOT_ACCEPTED)?;
    record(db, user_id, event, Some(caller))?;
    Ok(Entry::Open { token, me })
}

impl App {
    /// One app login can be synced across a household's Apple devices.
    /// Keep individual registrations for sign-out, but count the group once.
    pub async fn device_slots(&self, user_id: &str) -> Result<usize> {
        let tvs = self.tvs(user_id).await?;
        let id = user_id.to_owned();
        self.db
            .read(move |db| Ok(browsers(db, &id, None)?.len() + tv_slots(db, &id, &tvs)?))
            .await
    }

    /// The TVs that count towards somebody's limit. If the media server cannot
    /// say, nobody gets past the limit.
    pub async fn tvs(&self, user_id: &str) -> Result<Vec<MediaDevice>> {
        let user_id = user_id.to_owned();
        let upstream_user: Option<String> = self
            .db
            .read(move |db| {
                Ok(db
                    .query_row(
                        "SELECT upstream_user_id FROM users WHERE id = ?1",
                        [user_id],
                        |row| row.get(0),
                    )
                    .optional()?
                    .flatten())
            })
            .await?;
        match (&self.upstream, upstream_user) {
            (Some(upstream), Some(user)) => upstream.list_devices(&user).await,
            _ => Ok(Vec::new()),
        }
    }

    /// The same, but only asked when there is a limit to count towards.
    pub async fn counted_tvs(&self, user_id: &str) -> Result<Vec<MediaDevice>> {
        let id = user_id.to_owned();
        let me = self.db.read(move |db| Me::find(db, &id)).await?;
        match me.ok_or(NOT_ACCEPTED)?.device_limit {
            Some(_) => self.tvs(user_id).await,
            None => Ok(Vec::new()),
        }
    }

    pub fn entered(&self, entry: Entry) -> Response {
        self.streams_ended();
        match entry {
            Entry::Open { token, me } => {
                let mut response = Json(json!({ "ok": true, "user": me })).into_response();
                let cookie = self.session_cookie(&token);
                response.headers_mut().insert(header::SET_COOKIE, cookie);
                response
            }
            Entry::Full(offer) => (StatusCode::CONFLICT, Json(offer)).into_response(),
        }
    }

    pub async fn devices_of(&self, user_id: &str, current: Option<String>) -> Result<Value> {
        let tvs = self.tvs(user_id).await?;
        let user_id = user_id.to_owned();
        self.db
            .read(move |db| {
                let me = Me::find(db, &user_id)?.ok_or(NO_DEVICE)?;
                let devices = device_list(browsers(db, &user_id, current.as_deref())?, &tvs);
                Ok(json!({ "limit": me.device_limit, "devices": devices }))
            })
            .await
    }

    /// Signs one device of one person out. `from` is the browser they did it
    /// on, or none when somebody else did it for them.
    pub async fn remove_device(
        &self,
        user_id: &str,
        kind: &str,
        device_id: String,
        from: Option<Caller>,
    ) -> Result<()> {
        let id = user_id.to_owned();
        match kind {
            "web" => {
                self.db
                    .write(move |db| {
                        let theirs = browsers(db, &id, None)?;
                        if !theirs.iter().any(|device| device.id == device_id) {
                            return Err(NO_DEVICE);
                        }
                        auth::end_session(db, &device_id)?;
                        record(db, &id, "device_removed", from.as_ref())
                    })
                    .await?;
                self.streams_ended();
                Ok(())
            }
            "tv" => {
                let tvs = self.tvs(user_id).await?;
                let tv = tvs.iter().find(|tv| tv_id(tv) == device_id);
                let tv = tv.ok_or(NO_DEVICE)?;
                if tv.shared {
                    return Err(SHARED);
                }
                let upstream = self.upstream.as_ref().ok_or(NO_DEVICE)?;
                upstream.delete_device(&tv.id).await?;
                self.db
                    .write(move |db| record(db, &id, "device_removed", from.as_ref()))
                    .await
            }
            _ => Err(NO_DEVICE),
        }
    }
}

pub async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>> {
    let session = app.require_session(&headers).await?;
    let devices = app.devices_of(&session.user_id, Some(session.id)).await?;
    Ok(Json(devices))
}

pub async fn remove(
    State(app): State<Arc<App>>,
    Path((kind, device_id)): Path<(String, String)>,
    headers: HeaderMap,
    caller: Caller,
) -> Result<Response> {
    let session = app.require_session(&headers).await?;
    let signed_out = kind == "web" && device_id == session.id;
    app.remove_device(&session.user_id, &kind, device_id, Some(caller))
        .await?;
    let mut response = Json(json!({ "ok": true, "signedOut": signed_out })).into_response();
    if signed_out {
        let cookie = app.cookie("", 0);
        response.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    Ok(response)
}

/// Removes the device somebody picked, and signs them in on this one.
pub async fn replace(
    app: &App,
    pending: String,
    device_id: String,
    caller: Caller,
) -> Result<Response> {
    let token = pending.clone();
    let user_id: String = app
        .db
        .read(move |db| {
            let (_, payload) = passkeys::peek(db, passkeys::Kind::Replace, &token)?;
            let user_id = payload["userId"].as_str().ok_or(NOT_ACCEPTED)?;
            Ok(user_id.to_owned())
        })
        .await?;
    let mut tvs = app.counted_tvs(&user_id).await?;
    if tvs.iter().any(|tv| tv_id(tv) == device_id) {
        let id = device_id.clone();
        app.remove_device(&user_id, "tv", id, Some(caller.clone()))
            .await?;
        tvs.retain(|tv| tv_id(tv) != device_id);
    } else {
        let id = device_id.clone();
        let theirs = user_id.clone();
        let known = app.db.read(move |db| {
            Ok(browsers(db, &theirs, None)?
                .iter()
                .any(|device| device.id == id))
        });
        if known.await? {
            app.remove_device(&user_id, "web", device_id, Some(caller.clone()))
                .await?;
        } else {
            return Err(NO_DEVICE);
        }
    }
    let entry = app
        .db
        .write(move |db| {
            // Used up only now, so a device that would not go can be picked again.
            passkeys::take(db, passkeys::Kind::Replace, &pending)?;
            enter(db, &user_id, &caller, &tvs, "sign_in")
        })
        .await?;
    Ok(app.entered(entry))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_nearby_proxy_names_the_visitor() {
        let mut headers = HeaderMap::new();
        headers.append("x-forwarded-for", "6.6.6.6, 81.2.69.142".parse().unwrap());
        for (peer, expected) in [
            ("127.0.0.1", "81.2.69.142"),
            ("::ffff:172.18.0.2", "81.2.69.142"),
            ("203.0.113.9", "203.0.113.9"),
        ] {
            let seen = address(peer.parse().unwrap(), &headers);
            assert_eq!(seen.to_string(), expected, "{peer}");
        }
        let nobody = address("127.0.0.1".parse().unwrap(), &HeaderMap::new());
        assert_eq!(nobody.to_string(), "127.0.0.1");
    }

    #[test]
    fn a_place_is_what_the_proxy_says() {
        let mut headers = HeaderMap::new();
        headers.insert("cf-ipcountry", "XX".parse().unwrap());
        assert_eq!(Place::from(&headers), Place::default());
        headers.insert("x-geo-country", "NG".parse().unwrap());
        let city = axum::http::HeaderValue::from_bytes("São Paulo".as_bytes()).unwrap();
        headers.insert("x-geo-city", city);
        headers.insert("x-geo-isp", "x".repeat(200).parse().unwrap());
        let place = Place::from(&headers);
        assert_eq!(place.country.as_deref(), Some("NG"));
        assert_eq!(place.city.as_deref(), Some("São Paulo"));
        assert_eq!((place.region, place.isp), (None, None));
    }

    #[test]
    fn browsers_have_short_names() {
        for (agent, expected) in [
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 26_0 like Mac OS X) Version/26.0 Safari/604.1",
                "Safari · iPhone",
            ),
            (
                "Mozilla/5.0 (Windows NT 10.0) Chrome/140.0 Safari/537.36 Edg/140.0",
                "Edge · Windows",
            ),
            ("curl/8", "Browser"),
        ] {
            assert_eq!(browser_name(agent), expected);
        }
    }
}
