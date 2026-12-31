//! The one decision about whether a stream URL may be served.
//!
//! The reverse proxy asks through `/api/internal/stream-gate`, and the server's
//! own `/stream/*` route calls the same function. Nothing here is cached: every
//! request reads the lease, session and person as they are now.

use std::sync::Arc;

use axum::{
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension, params};
use subtle::ConstantTimeEq;

use crate::{
    app::App,
    error::{Error, Result},
    signing::{SigningKey, StreamPath, find_key},
    stream::content_type,
    util::now,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Playlist,
    Text,
    /// Byte ranges of a segment or a complete original file.
    Segment,
    Font,
    Image,
}

impl Kind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Playlist => "playlist",
            Self::Text => "text",
            Self::Segment => "segment",
            Self::Font => "font",
            Self::Image => "image",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [
            Self::Playlist,
            Self::Text,
            Self::Segment,
            Self::Font,
            Self::Image,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == text)
    }

    /// A playlist names upstream addresses, so only the rewriter may serve one.
    pub const fn proxy_may_serve(self) -> bool {
        matches!(self, Self::Segment | Self::Font | Self::Image)
    }
}

pub struct Grant {
    pub path: StreamPath,
    pub key: SigningKey,
    pub kind: Kind,
    pub upstream_path: String,
    renew: bool,
}

const NOT_SIGNED: Error = Error::new(
    StatusCode::UNAUTHORIZED,
    "stream_not_signed",
    "This stream address is not valid.",
);
const EXPIRED: Error = Error::new(
    StatusCode::UNAUTHORIZED,
    "stream_expired",
    "This stream address has expired.",
);
const ENDED: Error = Error::new(
    StatusCode::FORBIDDEN,
    "stream_ended",
    "This stream has ended.",
);

/// 401 when the address itself is no good, 403 when it was good and has ended.
pub fn authorize(db: &Connection, path: &str, at: i64) -> Result<Grant> {
    let path = StreamPath::parse(path).ok_or(NOT_SIGNED)?;
    let key = find_key(db, &path.kid)?.ok_or(NOT_SIGNED)?;
    if !key.verifies(&path) {
        return Err(NOT_SIGNED);
    }
    if path.expires_at <= at {
        return Err(EXPIRED);
    }
    let found: Option<(String, String, bool)> = db
        .prepare_cached(
            "SELECT r.kind, r.upstream_path, l.live_until < ?4 + 60 AND l.live_until < l.expires_at
             FROM watch_leases l
             JOIN sessions s ON s.id = l.session_id
             JOIN users u ON u.id = l.user_id
             JOIN lease_resources r
               ON r.lease_id = l.lease_id AND r.generation = l.generation
             WHERE l.lease_id = ?1 AND l.generation = ?2 AND r.handle = ?3
               AND l.revoked_at IS NULL AND l.live_until > ?4 AND l.expires_at > ?4
               AND s.revoked_at IS NULL AND s.expires_at > ?4
               AND s.revocation_epoch = l.session_epoch
               AND u.revocation_epoch = l.user_epoch AND u.revoked_at IS NULL",
        )?
        .query_row(
            params![path.lease_id, path.generation, path.handle, at],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let (kind, upstream_path, renew) = found.ok_or(ENDED)?;
    let kind = Kind::parse(&kind).ok_or(ENDED)?;
    Ok(Grant {
        path,
        key,
        kind,
        upstream_path,
        renew,
    })
}

/// Most reads need no writer. Recheck all fences inside the write transaction
/// if this request is about to extend a sitting.
pub async fn grant_for(app: &App, path: String, proxy: bool) -> Result<Grant> {
    let (grant, path) = app
        .db
        .read(move |db| Ok((authorize(db, &path, now())?, path)))
        .await?;
    if proxy && !grant.kind.proxy_may_serve() {
        return Err(REFUSED);
    }
    if !grant.renew || !matches!(grant.kind, Kind::Playlist | Kind::Segment) {
        return Ok(grant);
    }
    app.db
        .write(move |db| {
            let at = now();
            let grant = authorize(db, &path, at)?;
            if grant.renew {
                db.execute(
                    "UPDATE watch_leases SET live_until = MIN(expires_at, ?2)
                WHERE lease_id = ?1 AND generation = ?3 AND revoked_at IS NULL
                AND live_until > ?4 AND expires_at > ?4 AND live_until < ?4 + 60",
                    params![
                        grant.path.lease_id,
                        at + crate::leases::LIVE_SECONDS,
                        grant.path.generation,
                        at
                    ],
                )?;
            }
            Ok(grant)
        })
        .await
}

const REFUSED: Error = Error::new(
    StatusCode::FORBIDDEN,
    "gate_refused",
    "This address is not for browsers.",
);

impl App {
    /// Passes only for the reverse proxy and other programs of the same owner.
    pub fn require_gate_secret(&self, headers: &HeaderMap) -> Result<()> {
        let expected = self.config.gate_secret.as_deref();
        require_secret(expected, headers, "x-strimi-gate-secret")
    }

    /// Passes only for the plugin on the media server.
    pub fn require_playback_secret(&self, headers: &HeaderMap) -> Result<()> {
        let expected = self.config.playback_secret.as_deref();
        require_secret(expected, headers, "x-strimi-playback-secret")
    }
}

/// A secret that was never set lets nobody in.
fn require_secret(expected: Option<&str>, headers: &HeaderMap, name: &str) -> Result<()> {
    let expected = expected.ok_or(REFUSED)?;
    let given = headers.get(name).ok_or(REFUSED)?;
    if !bool::from(expected.as_bytes().ct_eq(given.as_bytes())) {
        return Err(REFUSED);
    }
    Ok(())
}

pub async fn stream_gate(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response> {
    app.require_gate_secret(&headers)?;
    let text = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let upstream = app.upstream.as_ref().ok_or(REFUSED)?;
    if !matches!(text("x-forwarded-method"), Some("GET" | "HEAD")) {
        return Err(REFUSED);
    }
    let path = text("x-forwarded-uri").ok_or(NOT_SIGNED)?.to_owned();
    let grant = grant_for(&app, path, true).await?;

    let invalid = |_| Error::Internal("a stored path cannot be a header".into());
    let mut response = StatusCode::OK.into_response();
    let out = response.headers_mut();
    // Path and query travel together. Splitting them would let the proxy
    // encode the question mark a second time.
    out.insert(
        "x-gate-path",
        HeaderValue::from_str(&grant.upstream_path).map_err(invalid)?,
    );
    let mut auth = HeaderValue::from_str(&upstream.authorization()).map_err(invalid)?;
    auth.set_sensitive(true);
    out.insert("x-gate-upstream-auth", auth);
    // The proxy sends this in place of whatever type the media server names.
    out.insert(
        "x-gate-content-type",
        HeaderValue::from_static(content_type(grant.path.extension())),
    );
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}
