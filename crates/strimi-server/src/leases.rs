//! Watch leases: who is watching what, and the signed addresses they may use.

use std::sync::Arc;

use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use url::form_urlencoded;

use crate::{
    app::App,
    auth::Session,
    error::{Error, Result},
    gate::Kind,
    library::{Progress, find_place, require_item_id, save_progress},
    reports::{self, Step},
    signing::{SigningKey, active_key},
    upstream::{MediaAttachment, MediaSource, Trickplay, Upstream},
    util::{is_url_safe, now, random_id},
};

/// Longer than any film with its pauses. The address in a lease cannot be
/// extended, so this is also how long one sitting can last.
pub const LEASE_SECONDS: i64 = 60 * 60 * 12;
/// How long a stream stays open without a word from its player. A page in the
/// background may only run once a minute, so this has to be longer than that.
pub const LIVE_SECONDS: i64 = 90;
const TICKS_PER_MS: i64 = 10_000;
const AUDIO_BITRATE: u32 = 192_000;
const MAX_FONTS: usize = 64;
const MAX_TILES: u32 = 1_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LeaseRequest {
    item_id: String,
    /// Bits per second for the whole stream. Left out for the original file.
    max_bitrate: Option<u32>,
    audio_index: Option<i32>,
    /// Draws this subtitle into the picture.
    burn_in_index: Option<i32>,
    #[serde(default)]
    hevc: bool,
    /// Moves an open lease to its next generation. Its old addresses stop.
    replaces: Option<LeaseRef>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaseRef {
    lease_id: String,
    generation: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Lease {
    lease_id: String,
    generation: i64,
    expires_at: i64,
    item_id: String,
    title: String,
    duration_ms: i64,
    /// Where this person left off, in any app. Zero to start from the top.
    resume_ms: i64,
    max_bitrate: Option<u32>,
    burn_in_index: Option<i32>,
    master_url: String,
    audio: Vec<AudioTrack>,
    subtitles: Vec<SubtitleTrack>,
    fonts: Vec<Font>,
    trickplay: Option<Tiles>,
    segments: Vec<Marker>,
}

#[derive(Serialize)]
struct AudioTrack {
    index: i32,
    label: String,
    language: Option<String>,
    selected: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SubtitleTrack {
    index: i32,
    label: String,
    language: Option<String>,
    kind: SubtitleKind,
    is_default: bool,
    /// The file to draw. Pictures have none and are burned in.
    url: Option<String>,
    /// Plain captions for players that draw their own, such as full screen on a phone.
    captions_url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum SubtitleKind {
    Text,
    Styled,
    Image,
}

#[derive(Serialize)]
struct Font {
    name: String,
    url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Tiles {
    width: u32,
    height: u32,
    columns: u32,
    rows: u32,
    count: u32,
    interval_ms: u32,
    urls: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Marker {
    kind: String,
    start_ms: i64,
    end_ms: i64,
}

/// Hands out signed addresses and remembers what each one stands for.
pub struct Minter<'a> {
    pub upstream: &'a Upstream,
    pub key: &'a SigningKey,
    pub lease_id: &'a str,
    pub generation: i64,
    pub expires_at: i64,
    pub rows: Vec<Resource>,
}

pub struct Resource {
    handle: String,
    kind: Kind,
    upstream_path: String,
}

impl Minter<'_> {
    pub fn mint(&mut self, kind: Kind, from: &str, uri: &str, leaf: &str) -> Result<String> {
        let upstream_path = self.upstream.resolve(from, uri)?;
        let handle = self
            .key
            .handle(self.lease_id, self.generation, &upstream_path);
        let url = self.key.url(
            self.lease_id,
            self.generation,
            &handle,
            self.expires_at,
            leaf,
        );
        self.rows.push(Resource {
            handle,
            kind,
            upstream_path,
        });
        Ok(url)
    }
}

pub fn save_resources(
    db: &Connection,
    lease_id: &str,
    generation: i64,
    rows: &[Resource],
) -> Result<()> {
    let mut insert = db.prepare_cached(
        "INSERT OR IGNORE INTO lease_resources (lease_id, generation, handle, kind, upstream_path)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for row in rows {
        insert.execute(params![
            lease_id,
            generation,
            row.handle,
            row.kind.as_str(),
            row.upstream_path
        ])?;
    }
    Ok(())
}

fn subtitle_kind(codec: &str) -> Option<SubtitleKind> {
    match codec.to_ascii_lowercase().as_str() {
        "srt" | "subrip" | "vtt" | "webvtt" | "mov_text" | "text" => Some(SubtitleKind::Text),
        "ass" | "ssa" => Some(SubtitleKind::Styled),
        "pgssub" | "hdmv_pgs_subtitle" | "sup" | "dvdsub" | "dvd_subtitle" | "vobsub"
        | "dvbsub" | "dvb_subtitle" => Some(SubtitleKind::Image),
        _ => None,
    }
}

/// Every type a font inside a video is known by. The whole name has to match:
/// `text/html; x=font` also has the word in it. Files made by older tools say
/// `x-truetype-font` or `x-font`.
const FONT_TYPES: &[&str] = &[
    "font/ttf",
    "font/otf",
    "font/woff",
    "font/woff2",
    "font/collection",
    "application/x-font-ttf",
    "application/x-font-opentype",
    "application/x-truetype-font",
    "application/x-font",
    "application/font-woff",
    "application/font-woff2",
    "application/vnd.ms-opentype",
];

/// Only real font files are offered to the browser, whatever the video carries.
fn font_extension(attachment: &MediaAttachment) -> Option<&'static str> {
    let name = attachment.file_name.as_deref()?.to_ascii_lowercase();
    let extension = ["ttf", "otf", "ttc", "woff", "woff2"]
        .into_iter()
        .find(|extension| name.rsplit('.').next() == Some(*extension) && name.contains('.'))?;
    let mime = attachment.mime_type.as_deref().unwrap_or_default();
    let mime = mime.to_ascii_lowercase();
    // Some files say nothing about their type, or only that it is some file.
    let unnamed = mime.is_empty() || mime == "application/octet-stream";
    (unnamed || FONT_TYPES.contains(&mime.as_str())).then_some(extension)
}

struct Plan<'a> {
    request: &'a LeaseRequest,
    source: &'a MediaSource,
    audio_index: Option<i32>,
    device_id: String,
    play_session_id: String,
}

impl Plan<'_> {
    fn master_query(&self) -> String {
        let mut query = form_urlencoded::Serializer::new(String::new());
        query
            .append_pair("MediaSourceId", &self.source.id)
            .append_pair("DeviceId", &self.device_id)
            .append_pair("PlaySessionId", &self.play_session_id)
            // Always the whole film from its start. Starting later would shift
            // subtitles, previews and skip markers against the picture.
            .append_pair("StartTimeTicks", "0")
            .append_pair("EnableAdaptiveBitrateStreaming", "false")
            .append_pair("AudioCodec", "aac")
            .append_pair("TranscodingMaxAudioChannels", "2")
            .append_pair("AudioBitrate", &AUDIO_BITRATE.to_string())
            .append_pair("BreakOnNonKeyFrames", "true");
        let hevc = self.request.hevc;
        query
            .append_pair("VideoCodec", if hevc { "hevc,h264" } else { "h264" })
            .append_pair("SegmentContainer", if hevc { "mp4" } else { "ts" });
        if let Some(bitrate) = self.request.max_bitrate {
            let video = bitrate.saturating_sub(AUDIO_BITRATE).max(200_000);
            query.append_pair("VideoBitrate", &video.to_string());
        }
        if let Some(index) = self.audio_index {
            query.append_pair("AudioStreamIndex", &index.to_string());
        }
        let burn_in = self.request.burn_in_index;
        query.append_pair("SubtitleStreamIndex", &burn_in.unwrap_or(-1).to_string());
        if burn_in.is_some() {
            query
                .append_pair("SubtitleMethod", "Encode")
                .append_pair("AlwaysBurnInSubtitleWhenTranscoding", "true")
                .append_pair("AllowVideoStreamCopy", "false");
        }
        query.finish()
    }
}

pub async fn create(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(request): Json<LeaseRequest>,
) -> Result<(StatusCode, Json<Lease>)> {
    let session = app.require_session(&headers).await?;
    let upstream = app.require_upstream()?;
    let viewer = app.viewer(&session)?;
    require_item_id(&request.item_id)?;
    if request
        .max_bitrate
        .is_some_and(|rate| !(300_000..=200_000_000).contains(&rate))
    {
        return Err(Error::bad_request(
            "bad_bitrate",
            "That quality is out of range.",
        ));
    }
    let item_id = request.item_id.as_str();
    let (item, info, markers) = tokio::try_join!(
        upstream.item(&viewer, item_id),
        upstream.playback_info(&viewer, item_id, request.max_bitrate),
        async {
            // A missing Skip Intro is no reason not to play the film.
            let markers = upstream.media_segments(&viewer, item_id).await;
            Ok(markers.unwrap_or_default())
        },
    )?;
    let source = info
        .media_sources
        .first()
        .ok_or_else(|| Error::Upstream("the title has no playable file".into()))?;

    let streams = &source.media_streams;
    let audio_index = request.audio_index.or(source.default_audio_stream_index);
    let has = |index: i32, kind: &str| {
        streams
            .iter()
            .any(|stream| stream.index == index && stream.kind == kind)
    };
    if request
        .audio_index
        .is_some_and(|index| !has(index, "Audio"))
        || request
            .burn_in_index
            .is_some_and(|index| !has(index, "Subtitle"))
    {
        return Err(Error::bad_request(
            "bad_track",
            "That track is not in this title.",
        ));
    }

    let lease_id = match &request.replaces {
        Some(old) if is_url_safe(&old.lease_id, 32) => old.lease_id.clone(),
        Some(_) => return Err(LEASE_GONE),
        None => random_id(),
    };
    let generation = request
        .replaces
        .as_ref()
        .map_or(1, |old| old.generation + 1);
    let expires_at = now() + LEASE_SECONDS;
    let key = app.db.write(|db| active_key(db)).await?;
    let plan = Plan {
        request: &request,
        source,
        audio_index,
        device_id: viewer.device_id,
        play_session_id: info
            .play_session_id
            .clone()
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(random_id),
    };
    let mut minter = Minter {
        upstream,
        key: &key,
        lease_id: &lease_id,
        generation,
        expires_at,
        rows: Vec::new(),
    };
    let base = upstream.video_base(item_id);
    let master_url = minter.mint(
        Kind::Playlist,
        &base,
        &format!("master.m3u8?{}", plan.master_query()),
        "master.m3u8",
    )?;
    let subtitles = subtitle_tracks(&mut minter, &base, source)?;
    let fonts = fonts(&mut minter, &base, source)?;
    let trickplay = item
        .trickplay
        .as_ref()
        .and_then(|sources| sources.get(&source.id))
        .and_then(|widths| best_tiles(widths.values()))
        .map(|tiles| trickplay(&mut minter, &base, &source.id, tiles))
        .transpose()?;
    let rows = std::mem::take(&mut minter.rows);

    let audio = streams
        .iter()
        .filter(|stream| stream.kind == "Audio")
        .map(|stream| AudioTrack {
            index: stream.index,
            label: label(stream, "Audio"),
            language: stream.language.clone(),
            selected: Some(stream.index) == audio_index,
        })
        .collect();
    let segments = markers
        .into_iter()
        .filter(|marker| marker.end_ticks > marker.start_ticks)
        .map(|marker| Marker {
            kind: marker.kind.to_ascii_lowercase(),
            start_ms: marker.start_ticks / TICKS_PER_MS,
            end_ms: marker.end_ticks / TICKS_PER_MS,
        })
        .collect();
    let duration_ms = source.run_time_ticks.or(item.run_time_ticks).unwrap_or(0) / TICKS_PER_MS;
    let title = crate::library::title(&item);
    let (session, item_id, place) = app
        .db
        .read(move |db| {
            let place = find_place(db, &session, &item)?;
            Ok((session, item.id, place))
        })
        .await?;
    let lease = Lease {
        lease_id: lease_id.clone(),
        generation,
        expires_at,
        item_id: item_id.clone(),
        title,
        duration_ms,
        resume_ms: place.resume_ms,
        max_bitrate: request.max_bitrate,
        burn_in_index: request.burn_in_index,
        master_url,
        audio,
        subtitles,
        fonts,
        trickplay,
        segments,
    };
    let row = LeaseRow {
        session,
        lease_id,
        generation,
        item_id,
        media_source_id: source.id.clone(),
        position_ms: place.resume_ms,
        resource_map: resource_map(&lease),
        device_id: plan.device_id.clone(),
        play_session_id: plan.play_session_id.clone(),
        expires_at,
        replaces: request.replaces.is_some(),
        rows,
    };
    app.db.write(move |db| row.save(db)).await?;
    app.stops.notify_one();
    app.reports.notify_one();
    Ok((StatusCode::CREATED, Json(lease)))
}

const LEASE_GONE: Error = Error::new(
    StatusCode::CONFLICT,
    "lease_replaced",
    "This was stopped or is playing somewhere newer.",
);

/// Somebody ended the very stream that was to be replaced. Unlike a stream that
/// was only overtaken, this must not be answered by opening another.
const LEASE_ENDED: Error = Error::new(
    StatusCode::CONFLICT,
    "lease_ended",
    "This was stopped, or signed out somewhere else.",
);

struct LeaseRow {
    session: Session,
    lease_id: String,
    generation: i64,
    item_id: String,
    media_source_id: String,
    position_ms: i64,
    resource_map: String,
    device_id: String,
    play_session_id: String,
    expires_at: i64,
    replaces: bool,
    rows: Vec<Resource>,
}

impl LeaseRow {
    fn save(self, db: &Connection) -> Result<()> {
        // The session was read before the media server answered. If it ended
        // meanwhile, this must not open a stream for it.
        let live: bool = db.query_row(
            "SELECT EXISTS (
               SELECT 1 FROM sessions s JOIN users u ON u.id = s.user_id
               WHERE s.id = ?1 AND s.revoked_at IS NULL AND s.revocation_epoch = ?2
                 AND u.revocation_epoch = ?3)",
            params![self.session.id, self.session.epoch, self.session.user_epoch],
            |row| row.get(0),
        )?;
        if !live {
            return Err(Error::sign_in_required());
        }
        if self.replaces {
            self.replace(db)?;
        } else {
            db.execute(
                "INSERT INTO watch_leases (lease_id, user_id, session_id, user_epoch,
                   session_epoch, item_id, generation, resource_map_json, device_id,
                   play_session_id, created_at, expires_at, live_until, upstream_user_id,
                   media_source_id, position_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, MIN(?12, ?11 + ?13),
                   ?14, ?15, ?16)",
                params![
                    self.lease_id,
                    self.session.user_id,
                    self.session.id,
                    self.session.user_epoch,
                    self.session.epoch,
                    self.item_id,
                    self.generation,
                    self.resource_map,
                    self.device_id,
                    self.play_session_id,
                    now(),
                    self.expires_at,
                    LIVE_SECONDS,
                    self.session.upstream_user_id,
                    self.media_source_id,
                    self.position_ms,
                ],
            )?;
            reports::queue(db, &self.lease_id, Step::Start, now())?;
        }
        save_resources(db, &self.lease_id, self.generation, &self.rows)
    }

    fn replace(&self, db: &Connection) -> Result<()> {
        let old = self.generation - 1;
        let at = now();
        let (old_play, live, ended): (String, bool, bool) = db
            .query_row(
                "SELECT play_session_id, revoked_at IS NULL AND live_until > ?5,
                   COALESCE(revoked_at < live_until, 0)
                 FROM watch_leases
                 WHERE lease_id = ?1 AND generation = ?2 AND session_id = ?3 AND item_id = ?4",
                params![self.lease_id, old, self.session.id, self.item_id, at],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or(LEASE_GONE)?;
        if !live {
            return Err(if ended { LEASE_ENDED } else { LEASE_GONE });
        }
        if old_play != self.play_session_id {
            queue_stop(db, &self.lease_id)?;
        }
        db.execute(
            "DELETE FROM lease_resources WHERE lease_id = ?1",
            [&self.lease_id],
        )?;
        db.execute(
            "UPDATE watch_leases
             SET generation = ?2, resource_map_json = ?3, play_session_id = ?4, expires_at = ?5,
               live_until = MIN(?5, ?6 + ?7), media_source_id = ?8
             WHERE lease_id = ?1",
            params![
                self.lease_id,
                self.generation,
                self.resource_map,
                self.play_session_id,
                self.expires_at,
                at,
                LIVE_SECONDS,
                self.media_source_id,
            ],
        )?;
        Ok(())
    }
}

/// The handles behind a lease by role, without their signatures.
fn resource_map(lease: &Lease) -> String {
    let handle = |url: &str| url.split('/').nth(6).unwrap_or_default().to_owned();
    serde_json::json!({
        "master": handle(&lease.master_url),
        "subtitles": lease.subtitles.iter()
            .filter_map(|track| Some((track.index.to_string(), handle(track.url.as_deref()?))))
            .collect::<std::collections::BTreeMap<_, _>>(),
        "fonts": lease.fonts.iter().map(|font| handle(&font.url)).collect::<Vec<_>>(),
        "tiles": lease.trickplay.iter()
            .flat_map(|tiles| tiles.urls.iter().map(|url| handle(url)))
            .collect::<Vec<_>>(),
    })
    .to_string()
}

fn label(stream: &crate::upstream::MediaStream, fallback: &str) -> String {
    stream
        .display_title
        .clone()
        .or_else(|| stream.language.clone())
        .unwrap_or_else(|| format!("{fallback} {}", stream.index))
}

fn subtitle_tracks(
    minter: &mut Minter,
    base: &str,
    source: &MediaSource,
) -> Result<Vec<SubtitleTrack>> {
    let mut tracks = Vec::new();
    for stream in &source.media_streams {
        let codec = stream.codec.as_deref().unwrap_or_default();
        let Some(kind) = subtitle_kind(codec).filter(|_| stream.kind == "Subtitle") else {
            continue;
        };
        let mut file = |extension: &str| {
            let path = format!(
                "{}/Subtitles/{}/0/Stream.{extension}",
                source.id, stream.index
            );
            minter.mint(Kind::Text, base, &path, &format!("subtitles.{extension}"))
        };
        let captions_url = match kind {
            SubtitleKind::Image => None,
            _ => Some(file("vtt")?),
        };
        let url = match kind {
            SubtitleKind::Styled => Some(file("ass")?),
            _ => captions_url.clone(),
        };
        tracks.push(SubtitleTrack {
            index: stream.index,
            label: label(stream, "Subtitles"),
            language: stream.language.clone(),
            kind,
            is_default: stream.is_default,
            url,
            captions_url,
        });
    }
    Ok(tracks)
}

fn fonts(minter: &mut Minter, base: &str, source: &MediaSource) -> Result<Vec<Font>> {
    let mut fonts = Vec::new();
    for attachment in source.media_attachments.iter().flatten() {
        let Some(extension) = font_extension(attachment) else {
            continue;
        };
        let path = format!("{}/Attachments/{}", source.id, attachment.index);
        fonts.push(Font {
            name: attachment.file_name.clone().unwrap_or_default(),
            url: minter.mint(Kind::Font, base, &path, &format!("font.{extension}"))?,
        });
        if fonts.len() == MAX_FONTS {
            break;
        }
    }
    Ok(fonts)
}

/// The sharpest sheet that is no wider than the preview, else the smallest.
fn best_tiles<'a>(all: impl Iterator<Item = &'a Trickplay> + Clone) -> Option<&'a Trickplay> {
    let usable = all.filter(|tiles| {
        tiles.width > 0
            && tiles.height > 0
            && tiles.tile_width > 0
            && tiles.tile_height > 0
            && tiles.interval > 0
            && tiles.thumbnail_count > 0
    });
    usable
        .clone()
        .filter(|tiles| tiles.width <= 320)
        .max_by_key(|tiles| tiles.width)
        .or_else(|| usable.min_by_key(|tiles| tiles.width))
}

fn trickplay(minter: &mut Minter, base: &str, source_id: &str, tiles: &Trickplay) -> Result<Tiles> {
    let per_sheet = tiles.tile_width.saturating_mul(tiles.tile_height);
    let sheets = tiles.thumbnail_count.div_ceil(per_sheet).min(MAX_TILES);
    let urls = (0..sheets)
        .map(|sheet| {
            let path = format!(
                "Trickplay/{}/{sheet}.jpg?MediaSourceId={source_id}",
                tiles.width
            );
            minter.mint(Kind::Image, base, &path, "tiles.jpg")
        })
        .collect::<Result<_>>()?;
    Ok(Tiles {
        width: tiles.width,
        height: tiles.height,
        columns: tiles.tile_width,
        rows: tiles.tile_height,
        count: tiles.thumbnail_count,
        interval_ms: tiles.interval,
        urls,
    })
}

/// Has the encoding stopped that a lease is showing now.
fn queue_stop(db: &Connection, lease_id: &str) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO encoding_stops
           (upstream_user_id, device_id, play_session_id, next_attempt_at)
         SELECT upstream_user_id, device_id, play_session_id, ?2
         FROM watch_leases WHERE lease_id = ?1",
        params![lease_id, now()],
    )?;
    Ok(())
}

/// Ends every open lease whose `column` is `id`. `column` is never user input.
pub fn revoke_where(db: &Connection, column: &'static str, id: &str) -> Result<()> {
    let at = now();
    let ended: Vec<String> = db
        .prepare(&format!(
            "UPDATE watch_leases SET revoked_at = ?2 WHERE {column} = ?1 AND revoked_at IS NULL
             RETURNING lease_id"
        ))?
        .query_map(params![id, at], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for lease_id in ended {
        queue_stop(db, &lease_id)?;
        reports::queue(db, &lease_id, Step::Stop, at)?;
        db.execute(
            "DELETE FROM lease_resources WHERE lease_id = ?1",
            [lease_id],
        )?;
    }
    Ok(())
}

/// The leases that ran out because their player went quiet.
pub fn lapsed(db: &Connection, at: i64) -> Result<Vec<String>> {
    Ok(db
        .prepare_cached(
            "SELECT lease_id FROM watch_leases WHERE revoked_at IS NULL AND live_until <= ?1",
        )?
        .query_map([at], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Moves the deadline of a stream that is still open. Nothing brings back one
/// that lapsed, was ended or was replaced, however late its player speaks up.
pub fn renew(
    db: &Connection,
    user_id: &str,
    lease_id: &str,
    generation: i64,
    at: i64,
) -> Result<()> {
    let renewed = db.execute(
        "UPDATE watch_leases SET live_until = MIN(expires_at, ?4 + ?5)
         WHERE lease_id = ?1 AND generation = ?2 AND user_id = ?3
           AND revoked_at IS NULL AND live_until > ?4",
        params![lease_id, generation, user_id, at, LIVE_SECONDS],
    )?;
    if renewed == 1 {
        return Ok(());
    }
    let ended: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM watch_leases
         WHERE lease_id = ?1 AND user_id = ?3
           AND (generation <> ?2 OR revoked_at < live_until))",
        params![lease_id, generation, user_id],
        |row| row.get(0),
    )?;
    let (code, message) = if ended {
        ("stream_ended", "This stream has ended.")
    } else {
        // Nobody ended it, so its player may ask for another.
        ("stream_lapsed", "This stream was left alone for too long.")
    };
    Err(Error::new(StatusCode::CONFLICT, code, message))
}

/// Sent now and then by a player that has nothing else to say.
pub async fn heartbeat(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(lease): Json<LeaseRef>,
) -> Result<StatusCode> {
    let session = app.require_session(&headers).await?;
    app.db
        .write(move |db| {
            renew(
                db,
                &session.user_id,
                &lease.lease_id,
                lease.generation,
                now(),
            )
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Ends a stream from any of the same person's devices.
pub async fn revoke(
    State(app): State<Arc<App>>,
    Path(lease_id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode> {
    let session = app.require_session(&headers).await?;
    app.db
        .write(move |db| {
            let theirs: bool = db.query_row(
                "SELECT EXISTS (SELECT 1 FROM watch_leases WHERE lease_id = ?1 AND user_id = ?2)",
                params![lease_id, session.user_id],
                |row| row.get(0),
            )?;
            if !theirs {
                return Err(Error::new(
                    StatusCode::NOT_FOUND,
                    "no_such_lease",
                    "There is nothing playing under that name.",
                ));
            }
            revoke_where(db, "lease_id", &lease_id)
        })
        .await?;
    app.stops.notify_one();
    app.reports.notify_one();
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stop {
    lease_id: String,
    generation: i64,
    /// Where the player was, from a page that has no time to say so first.
    progress: Option<Progress>,
}

/// Stops playback when a page closes. A closing page sends this as plain text
/// and cannot read an answer, so a late or repeated call is not an error.
pub async fn stop(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode> {
    let session = app.require_session(&headers).await?;
    let lease: Stop = serde_json::from_slice(&body)
        .map_err(|_| Error::bad_request("bad_stop", "Name the stream to stop."))?;
    if let Some(progress) = &lease.progress {
        progress.check()?;
    }
    app.db
        .write(move |db| {
            // A page that closed late must not end the generation after its own.
            let current: bool = db.query_row(
                "SELECT EXISTS (SELECT 1 FROM watch_leases
                 WHERE lease_id = ?1 AND generation = ?2 AND user_id = ?3)",
                params![lease.lease_id, lease.generation, session.user_id],
                |row| row.get(0),
            )?;
            if current {
                if let Some(progress) = &lease.progress {
                    // Too late to keep the place is no reason not to stop.
                    match save_progress(db, &session.user_id, progress, now()) {
                        Ok(()) | Err(Error::Refused { .. }) => {}
                        Err(error) => return Err(error),
                    }
                }
                revoke_where(db, "lease_id", &lease.lease_id)?;
            }
            Ok(())
        })
        .await?;
    app.stops.notify_one();
    app.reports.notify_one();
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_font_files_pass() {
        let attachment = |name: &str, mime: &str| MediaAttachment {
            index: 0,
            file_name: Some(name.into()),
            mime_type: Some(mime.into()),
        };
        for (name, mime, expected) in [
            ("A.TTF", "application/x-truetype-font", Some("ttf")),
            ("a.b.otf", "application/vnd.ms-opentype", Some("otf")),
            ("a.woff2", "", Some("woff2")),
            ("cover.jpg", "image/jpeg", None),
            ("a.woff", "application/font-woff", Some("woff")),
            ("a.ttc", "Font/Collection", Some("ttc")),
            ("a.ttf", "text/html", None),
            ("a.ttf", "text/html; x=font", None),
            ("a.ttf", "font/ttf; x=text/html", None),
            ("a.ttf", "application/x-font-anything", None),
            ("ttf", "font/ttf", None),
            ("a.ttf.exe", "font/ttf", None),
        ] {
            assert_eq!(font_extension(&attachment(name, mime)), expected, "{name}");
        }
    }

    #[test]
    fn tiles_prefer_the_widest_that_fits() {
        let tiles = |width| Trickplay {
            width,
            height: 90,
            tile_width: 4,
            tile_height: 3,
            thumbnail_count: 12,
            interval: 1000,
        };
        let pick = |widths: &[u32]| {
            let all: Vec<_> = widths.iter().map(|width| tiles(*width)).collect();
            best_tiles(all.iter()).map(|tiles| tiles.width)
        };
        assert_eq!(pick(&[160, 320, 640]), Some(320));
        assert_eq!(pick(&[640, 480]), Some(480));
        assert_eq!(pick(&[0]), None);
    }
}
