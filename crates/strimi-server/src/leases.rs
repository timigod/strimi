//! Watch leases: who is watching what, and the signed addresses they may use.

use std::{collections::HashMap, sync::Arc};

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
    library::{Progress, find_place, require_item_id, save_progress_at},
    next_episode::{Next, Series},
    reports::{self, Step},
    signing::{SigningKey, active_key},
    tracks::{self, SubtitleKind},
    upstream::{MediaAttachment, MediaSource, Trickplay, Upstream},
    util::{is_url_safe, now, now_ms, random_id},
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
    #[serde(default)]
    direct_play: bool,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    direct_url: Option<String>,
    audio: Vec<AudioTrack>,
    subtitles: Vec<SubtitleTrack>,
    fonts: Vec<Font>,
    trickplay: Option<Tiles>,
    segments: Vec<Marker>,
    #[serde(flatten)]
    next_episode: Option<Next>,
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
    pub rows: HashMap<String, Resource>,
}

pub struct Resource {
    kind: Kind,
    upstream_path: String,
}

impl Minter<'_> {
    pub fn mint(&mut self, kind: Kind, from: &str, uri: &str, leaf: &str) -> Result<String> {
        let upstream_path = self.upstream.resolve(from, uri)?;
        Ok(self.register(kind, upstream_path, leaf))
    }

    pub fn register(&mut self, kind: Kind, upstream_path: String, leaf: &str) -> String {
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
        self.rows.entry(handle).or_insert(Resource {
            kind,
            upstream_path,
        });
        url
    }
}

pub fn save_resources(
    db: &Connection,
    lease_id: &str,
    generation: i64,
    rows: &HashMap<String, Resource>,
) -> Result<()> {
    // The playlist may have been fetched before a replacement or stop.
    let current: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM watch_leases
        WHERE lease_id = ?1 AND generation = ?2 AND revoked_at IS NULL AND live_until > ?3)",
        params![lease_id, generation, now()],
        |row| row.get(0),
    )?;
    if !current {
        return Err(LEASE_GONE);
    }
    let mut insert = db.prepare_cached(
        "INSERT OR IGNORE INTO lease_resources (lease_id, generation, handle, kind, upstream_path)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for (handle, row) in rows {
        insert.execute(params![
            lease_id,
            generation,
            handle,
            row.kind.as_str(),
            row.upstream_path
        ])?;
    }
    Ok(())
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Video {
    Avc,
    Hevc,
    Encode,
    ToneMap,
}

fn video(source: &MediaSource, hevc: bool) -> Video {
    let Some(v) = source.media_streams.iter().find(|s| s.kind == "Video") else {
        return Video::Encode;
    };
    let codec = v.codec.as_deref().unwrap_or_default().to_ascii_lowercase();
    let profile = v
        .profile
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let hdr = [&v.video_range, &v.video_range_type]
        .into_iter()
        .flatten()
        .any(|range| !matches!(range.to_ascii_lowercase().as_str(), "" | "sdr" | "unknown"));
    if hdr
        || v.dv_profile_number.is_some_and(|n| n > 0)
        || [
            &v.codec_tag,
            &v.codec,
            &v.profile,
            &v.display_title,
            &v.title,
        ]
        .into_iter()
        .flatten()
        .any(|name| {
            let tag = name.to_ascii_lowercase();
            ["dvh1", "dvhe", "dolby vision", "dovi"]
                .iter()
                .any(|key| tag.contains(key))
        })
    {
        return Video::ToneMap;
    }
    let depth = v.bit_depth.unwrap_or(8);
    match codec.as_str() {
        "h264" | "avc"
            if depth <= 8
                && matches!(
                    profile.as_str(),
                    "" | "baseline" | "constrained baseline" | "main" | "high"
                ) =>
        {
            Video::Avc
        }
        "hevc" | "h265"
            if hevc
                && depth <= 10
                && matches!(profile.as_str(), "" | "main" | "main 10" | "main10") =>
        {
            Video::Hevc
        }
        _ => Video::Encode,
    }
}

fn select_source<'a>(
    request: &LeaseRequest,
    sources: &'a [MediaSource],
) -> Option<&'a MediaSource> {
    sources
        .iter()
        .filter(|source| {
            let has = |index: Option<i32>, kind: &str| {
                index.is_none_or(|i| {
                    source
                        .media_streams
                        .iter()
                        .any(|s| s.index == i && s.kind == kind)
                })
            };
            has(request.audio_index, "Audio") && has(request.burn_in_index, "Subtitle")
        })
        .min_by_key(|source| {
            let mode = video(source, request.hevc);
            let must_encode = mode >= Video::Encode
                || request.burn_in_index.is_some()
                || source.supports_direct_stream == Some(false)
                || request.max_bitrate.is_some();
            (
                must_encode && source.supports_transcoding == Some(false),
                mode == Video::ToneMap,
                mode == Video::Encode,
                source.supports_direct_stream == Some(false),
            )
        })
}

fn replacement<'a>(
    request: &mut LeaseRequest,
    sources: &'a [MediaSource],
    id: &str,
    map: &serde_json::Value,
) -> Option<&'a MediaSource> {
    let audio = request
        .audio_index
        .or_else(|| i32::try_from(map["selectedAudio"].as_i64()?).ok());
    for same in [true, false] {
        for source in sources.iter().filter(|s| (s.id == id) == same) {
            let must_encode = request.max_bitrate.is_some()
                || request.burn_in_index.is_some()
                || video(source, request.hevc) >= Video::Encode
                || source.supports_direct_stream == Some(false);
            if must_encode && source.supports_transcoding == Some(false) {
                continue;
            }
            let remap = |index: Option<i32>, kind: &str| {
                let Some(index) = index else {
                    return Some(None);
                };
                let key = map["tracks"][index.to_string()].as_str();
                source
                    .media_streams
                    .iter()
                    .find(|s| {
                        s.kind == kind
                            && if same {
                                s.index == index
                            } else {
                                key.is_some() && tracks::identity(s).as_deref() == key
                            }
                    })
                    .map(|s| Some(s.index))
            };
            if let (Some(sound), Some(sub)) = (
                remap(audio, "Audio"),
                remap(request.burn_in_index, "Subtitle"),
            ) {
                request.audio_index = sound;
                request.burn_in_index = sub;
                return Some(source);
            }
        }
    }
    None
}

const VIDEO_FLOOR: u32 = 200_000;
const AUDIO_FLOOR: u32 = 100_000;

struct Plan<'a> {
    request: &'a LeaseRequest,
    source: &'a MediaSource,
    audio_index: Option<i32>,
    device_id: String,
    play_session_id: String,
}

impl Plan<'_> {
    fn copy_video(&self) -> bool {
        self.request.burn_in_index.is_none()
            && video(self.source, self.request.hevc) < Video::Encode
            && self.source.supports_direct_stream != Some(false)
            && self.request.max_bitrate.is_none_or(|max| {
                self.source
                    .bitrate
                    .is_some_and(|b| b > 0 && b <= i64::from(max))
            })
    }

    fn play_method(&self) -> Option<&'static str> {
        if self.request.direct_play {
            return Some("DirectPlay");
        }
        if !self.copy_video() || self.request.max_bitrate.is_some() {
            return Some("Transcode");
        }
        let audio = self
            .source
            .media_streams
            .iter()
            .find(|s| s.kind == "Audio" && Some(s.index) == self.audio_index);
        if audio.is_some_and(|s| {
            !s.codec
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case("aac"))
        }) {
            return Some("Transcode");
        }
        if self.source.transcoding_url.is_some() && self.source.supports_direct_stream != Some(true)
        {
            return None;
        }
        Some("DirectStream")
    }

    fn master_query(&self) -> String {
        let audio = self
            .request
            .max_bitrate
            .map_or(AUDIO_BITRATE, |max| AUDIO_BITRATE.min(max - VIDEO_FLOOR));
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
            .append_pair("AudioBitrate", &audio.to_string())
            .append_pair("BreakOnNonKeyFrames", "true");
        let hevc = self.copy_video() && video(self.source, true) == Video::Hevc;
        query
            .append_pair("VideoCodec", if hevc { "hevc,h264" } else { "h264" })
            .append_pair("SegmentContainer", if hevc { "mp4" } else { "ts" });
        if let Some(bitrate) = self.request.max_bitrate {
            let video = bitrate - audio;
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
                .append_pair("AlwaysBurnInSubtitleWhenTranscoding", "true");
        }
        if !self.copy_video() {
            query.append_pair("AllowVideoStreamCopy", "false");
        }
        if self.request.max_bitrate.is_some() {
            query.append_pair("AllowAudioStreamCopy", "false");
        }
        query.finish()
    }
}

pub async fn create(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(mut request): Json<LeaseRequest>,
) -> Result<(StatusCode, Json<Lease>)> {
    let session = app.require_session(&headers).await?;
    let upstream = app.require_upstream()?;
    let viewer = app.viewer(&session)?;
    require_item_id(&request.item_id)?;
    if request.direct_play && (request.max_bitrate.is_some() || request.burn_in_index.is_some()) {
        return Err(Error::bad_request(
            "bad_direct_play",
            "Play the original without a quality limit or burned subtitles.",
        ));
    }
    if request
        .max_bitrate
        .is_some_and(|rate| !(VIDEO_FLOOR + AUDIO_FLOOR..=200_000_000).contains(&rate))
    {
        return Err(Error::bad_request(
            "bad_bitrate",
            "That quality is out of range.",
        ));
    }
    let _playing = app.playback.read().await;
    let item_id = request.item_id.as_str();
    let (item, mut info, markers) = tokio::try_join!(
        upstream.item(&viewer, item_id),
        upstream.playback_info(&viewer, item_id, request.max_bitrate),
        async {
            // A missing Skip Intro is no reason not to play the film.
            let markers = upstream.media_segments(&viewer, item_id).await;
            Ok(markers.unwrap_or_default())
        },
    )?;
    if info.media_sources.is_empty() {
        return Err(Error::Upstream("the title has no playable file".into()));
    }
    for source in &mut info.media_sources {
        tracks::infer_languages(source, item.original_language.as_deref());
    }
    let previous =
        if let Some(old) = request.replaces.clone() {
            let sid = session.id.clone();
            let id = item.id.clone();
            app.db
                .read(move |db| {
                    Ok(db.query_row(
            "SELECT media_source_id, resource_map_json, expires_at FROM watch_leases
             WHERE lease_id=? AND generation=? AND session_id=? AND item_id=?",
            params![old.lease_id,old.generation,sid,id],
            |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?, r.get::<_,i64>(2)?))
        ).optional()?)
                })
                .await?
        } else {
            None
        };
    let bad_track = || Error::bad_request("bad_track", "That track is not in this title.");
    let source = if let Some((id, map, _)) = &previous {
        let map: serde_json::Value = serde_json::from_str(map).map_err(|_| bad_track())?;
        replacement(&mut request, &info.media_sources, id, &map).ok_or_else(bad_track)?
    } else {
        select_source(&request, &info.media_sources).ok_or_else(bad_track)?
    };
    let streams = &source.media_streams;
    let audio_index = request
        .audio_index
        .or_else(|| tracks::default_audio(source));
    let next_episode = if item.kind == "Episode"
        && let Some(series) = item.series_id.as_deref().filter(|id| is_url_safe(id, 64))
    {
        // An optional suggestion must never hold playback for a full remote timeout.
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let (shelf, desk) = tokio::try_join!(app.shelf(&viewer, false), app.desk(false))?;
            Series {
                app: &app,
                session: &session,
                viewer: &viewer,
                shelf: &shelf,
                desk: &desk,
            }
            .next(series, Some(&item))
            .await
        })
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(Next::known)
    } else {
        None
    };

    let lease_id = match &request.replaces {
        Some(old) if is_url_safe(&old.lease_id, 32) => old.lease_id.clone(),
        Some(_) => return Err(LEASE_GONE),
        None => random_id(),
    };
    let generation = match &request.replaces {
        Some(old) => old.generation.checked_add(1).ok_or(LEASE_GONE)?,
        None => 1,
    };
    let expires_at = previous.map_or_else(|| now() + LEASE_SECONDS, |old| old.2);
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
        rows: HashMap::new(),
    };
    let base = upstream.video_base(&request.item_id);
    let master_url = minter.mint(
        Kind::Playlist,
        &base,
        &format!("master.m3u8?{}", plan.master_query()),
        "master.m3u8",
    )?;
    // A whole original is one seekable resource under the same gate as a segment.
    let direct_url = if request.direct_play {
        let query = form_urlencoded::Serializer::new(String::new())
            .append_pair("static", "true")
            .append_pair("MediaSourceId", &source.id)
            .finish();
        Some(minter.mint(
            Kind::Segment,
            &base,
            &format!("stream?{query}"),
            "original.bin",
        )?)
    } else {
        None
    };
    let subtitles = subtitle_tracks(&mut minter, &base, source, audio_index)?;
    let fonts = fonts(&mut minter, &base, source)?;
    let trickplay = item
        .trickplay
        .as_ref()
        .and_then(|sources| sources.get(&source.id))
        .and_then(|widths| best_tiles(widths.values()))
        .map(|tiles| trickplay(&mut minter, &base, &source.id, tiles))
        .transpose()?;
    let rows = std::mem::take(&mut minter.rows);

    let audio = tracks::audio_tracks(streams)
        .into_iter()
        .map(|(stream, label)| AudioTrack {
            index: stream.index,
            label,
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
    let movie_tmdb_id = item
        .provider_ids
        .as_ref()
        .and_then(|ids| {
            ids["Tmdb"]
                .as_i64()
                .or_else(|| ids["Tmdb"].as_str()?.parse().ok())
        })
        .filter(|n| item.kind == "Movie" && crate::media::is_tmdb_id(*n));
    let item_kind = item.kind.clone();
    let series_id = item.series_id.clone();
    let pre_state = item.user_data.as_ref().filter(|_| session.upstream_user_id.is_some()).map(|before| serde_json::json!({
        "played":before.played, "playCount":before.play_count,
        "lastPlayedDate":before.last_played_date, "playbackPositionTicks":before.playback_position_ticks
    }).to_string());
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
        direct_url,
        audio,
        subtitles,
        fonts,
        trickplay,
        segments,
        next_episode,
    };
    let row = LeaseRow {
        session,
        lease_id,
        generation,
        item_id,
        media_source_id: source.id.clone(),
        play_method: plan.play_method(),
        position_ms: place.resume_ms,
        resource_map: resource_map(&lease, source),
        movie_tmdb_id,
        pre_state,
        duration_ms,
        series_id,
        item_kind,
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

pub(crate) const LEASE_GONE: Error = Error::new(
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
    play_method: Option<&'static str>,
    position_ms: i64,
    resource_map: String,
    movie_tmdb_id: Option<i64>,
    pre_state: Option<String>,
    duration_ms: i64,
    series_id: Option<String>,
    item_kind: String,
    device_id: String,
    play_session_id: String,
    expires_at: i64,
    replaces: bool,
    rows: HashMap<String, Resource>,
}

impl LeaseRow {
    fn save(self, db: &Connection) -> Result<()> {
        // The session was read before the media server answered. If it ended
        // meanwhile, this must not open a stream for it.
        let live: bool = db.query_row(
            "SELECT EXISTS (
               SELECT 1 FROM sessions s JOIN users u ON u.id = s.user_id
               WHERE s.id = ?1 AND s.revoked_at IS NULL AND s.revocation_epoch = ?2
                 AND u.revocation_epoch = ?3 AND u.revoked_at IS NULL)",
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
                   media_source_id, position_ms, play_method)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, MIN(?12, ?11 + ?13),
                   ?14, ?15, ?16, ?17)",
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
                    self.play_method,
                ],
            )?;
            db.execute("UPDATE watch_leases SET movie_tmdb_id=?2, pre_state_json=?3,
                runtime_ms=?4, series_id=?5, item_kind=?6, sampled_at_ms=?7,
                played_ms=coalesce((SELECT p.played_ms FROM watch_progress p WHERE
                  p.user_id=watch_leases.user_id AND p.item_id=watch_leases.item_id AND NOT p.finished),0)
                WHERE lease_id=?1", params![self.lease_id,self.movie_tmdb_id,self.pre_state,
                    self.duration_ms,self.series_id,self.item_kind,now_ms()])?;
            reports::queue(db, &self.lease_id, Step::Start, now())?;
        }
        save_resources(db, &self.lease_id, self.generation, &self.rows)
    }

    fn replace(&self, db: &Connection) -> Result<()> {
        let old = self.generation - 1;
        let at = now();
        let (old_play, live, ended): (String, bool, bool) = db
            .query_row(
                "SELECT play_session_id, revoked_at IS NULL AND live_until > ?5 AND expires_at > ?5,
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
        reports::queue(db, &self.lease_id, Step::Stop, at)?;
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
               live_until = MIN(?5, ?6 + ?7), media_source_id = ?8, play_method = ?9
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
                self.play_method,
            ],
        )?;
        reports::queue(db, &self.lease_id, Step::Start, at)
    }
}

/// The handles behind a lease by role, without their signatures.
fn resource_map(lease: &Lease, source: &MediaSource) -> String {
    let handle = |url: &str| url.split('/').nth(6).unwrap_or_default().to_owned();
    serde_json::json!({
        "master": handle(&lease.master_url),
        "tracks": source.media_streams.iter().filter_map(|s| Some((s.index.to_string(), tracks::identity(s)?)))
            .collect::<HashMap<_,_>>(),
        "selectedAudio": lease.audio.iter().find(|a| a.selected).map(|a| a.index),
        "captions": lease.subtitles.iter().filter_map(|t| Some(serde_json::json!({
            "handle":handle(t.captions_url.as_deref()?), "label":t.label,
            "language":t.language, "default":t.is_default && lease.burn_in_index.is_none()
        }))).collect::<Vec<_>>(),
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

fn subtitle_tracks(
    minter: &mut Minter,
    base: &str,
    source: &MediaSource,
    audio_index: Option<i32>,
) -> Result<Vec<SubtitleTrack>> {
    tracks::subtitle_tracks(&source.media_streams, audio_index)
        .into_iter()
        .map(|track| {
            let index = track.stream.index;
            let mut file = |extension: &str| {
                let path = format!("{}/Subtitles/{index}/0/Stream.{extension}", source.id);
                minter.mint(Kind::Text, base, &path, &format!("subtitles.{extension}"))
            };
            let captions_url = match track.kind {
                SubtitleKind::Image => None,
                _ => Some(file("vtt")?),
            };
            let url = match track.kind {
                SubtitleKind::Styled => Some(file("ass")?),
                _ => captions_url.clone(),
            };
            Ok(SubtitleTrack {
                index,
                label: track.label,
                language: track.stream.language.clone(),
                kind: track.kind,
                is_default: track.is_default,
                url,
                captions_url,
            })
        })
        .collect()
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
        count: tiles.thumbnail_count.min(sheets.saturating_mul(per_sheet)),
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
           AND revoked_at IS NULL AND live_until > ?4 AND expires_at > ?4",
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
                    let at_ms = now_ms();
                    match save_progress_at(db, &session.user_id, progress, at_ms / 1000, at_ms) {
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
    app.finishes.notify_waiters();
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hevc_decoder_is_not_a_dolby_vision_decoder() {
        use serde_json::json;
        let mut request: LeaseRequest =
            serde_json::from_value(json!({"itemId":"one","hevc":true})).unwrap();
        let sources: Vec<MediaSource> = serde_json::from_value(json!([
            {"Id":"dv","MediaStreams":[{"Type":"Video","Index":0,"Codec":"hevc","CodecTag":"dvh1.05"}]},
            {"Id":"hdr","MediaStreams":[{"Type":"Video","Index":0,"Codec":"hevc","VideoRangeType":"HDR10"}]},
            {"Id":"sdr","Bitrate":250000,"MediaStreams":[
                {"Type":"Video","Index":0,"Codec":"hevc","Profile":"Main 10","VideoRange":"SDR"},
                {"Type":"Audio","Index":1,"Codec":"aac","Channels":6}]}
        ])).unwrap();
        let plan = |req: &LeaseRequest, sources: &[MediaSource]| {
            let source = select_source(req, sources).unwrap();
            let plan = Plan {
                request: req,
                source,
                audio_index: Some(1),
                device_id: "tv".into(),
                play_session_id: "play".into(),
            };
            let query: HashMap<String, String> =
                form_urlencoded::parse(plan.master_query().as_bytes())
                    .into_owned()
                    .collect();
            (plan.play_method(), query)
        };
        let (method, query) = plan(&request, &sources);
        assert_eq!(query["MediaSourceId"], "sdr");
        assert_eq!(query["TranscodingMaxAudioChannels"], "2");
        assert_eq!(query["SegmentContainer"], "mp4");
        assert_eq!(method, Some("DirectStream"));
        for source in &sources[..2] {
            let (method, query) = plan(&request, std::slice::from_ref(source));
            assert_eq!(method, Some("Transcode"));
            assert_eq!(query["AllowVideoStreamCopy"], "false");
            assert_eq!(query["VideoCodec"], "h264");
        }
        request.max_bitrate = Some(300_000);
        let (method, query) = plan(&request, &sources);
        assert_eq!(method, Some("Transcode"));
        assert_eq!(query["AudioBitrate"], "100000");
        assert_eq!(query["VideoBitrate"], "200000");
    }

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
