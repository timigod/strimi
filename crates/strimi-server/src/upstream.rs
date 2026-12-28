//! The media server behind Strimi. Its address and token never leave this side.

use std::time::Duration;

use axum::http::{HeaderMap, HeaderName, Method, StatusCode, header};
use reqwest::{Client, RequestBuilder, Response, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::OnceCell;
use url::{Url, form_urlencoded};

use crate::{
    config::UpstreamConfig,
    error::{Error, Result},
    reports::{Report, Step},
    util::upstream_id,
};

const TOKEN_PARAMETERS: &[&str] = &[
    "api_key",
    "apikey",
    "token",
    "access_token",
    "accesstoken",
    "authorization",
    "x-emby-token",
    "x-mediabrowser-token",
];
/// What a byte range request needs. Cookies are deliberately not here.
const FORWARDED: &[HeaderName] = &[header::RANGE, header::IF_RANGE];
const API_TIMEOUT: Duration = Duration::from_secs(20);
const TICKS_PER_MS: i64 = 10_000;
const NOT_HERE: Error = Error::new(
    StatusCode::NOT_FOUND,
    "title_not_found",
    "That title is not here any more.",
);

/// Who a request is made for, and from which browser. Every call that answers
/// for somebody, or changes something of theirs, has to name one.
#[derive(Clone, Debug)]
pub struct Viewer {
    pub user_id: Option<String>,
    pub device_id: String,
}

pub struct Upstream {
    client: Client,
    config: UpstreamConfig,
    /// The user the token belongs to. An API key belongs to nobody.
    token_owner: OnceCell<Option<String>>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("the media server named an address Strimi will not serve")]
pub struct UnsafeAddress;

impl From<UnsafeAddress> for Error {
    fn from(error: UnsafeAddress) -> Self {
        Self::Upstream(error.to_string())
    }
}

impl Upstream {
    pub fn new(config: UpstreamConfig) -> Result<Self> {
        let client = Client::builder()
            // A redirect could lead anywhere, and would carry the token there.
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self {
            client,
            config,
            token_owner: OnceCell::new(),
        })
    }

    pub fn authorization(&self) -> String {
        format!("MediaBrowser Token=\"{}\"", self.config.token)
    }

    pub fn token(&self) -> &str {
        &self.config.token
    }

    /// `scheme://host`, which must never appear in anything sent to a browser.
    pub fn origin(&self) -> String {
        self.config.base.origin().ascii_serialization()
    }

    /// Turns an address found upstream into a path and query on that server,
    /// without tokens. Anything outside its video routes is refused.
    pub fn resolve(&self, from: &str, uri: &str) -> Result<String, UnsafeAddress> {
        let base = &self.config.base;
        let url = base
            .join(from)
            .and_then(|from| from.join(uri))
            .map_err(|_| UnsafeAddress)?;
        if url.origin() != base.origin() {
            return Err(UnsafeAddress);
        }
        let path = url.path();
        let lower = path.to_ascii_lowercase();
        let relative = lower
            .strip_prefix(&base.path().to_ascii_lowercase())
            .ok_or(UnsafeAddress)?;
        let encoded_separator = ["%2f", "%5c", "%00", "%25", "//"]
            .iter()
            .any(|part| lower.contains(part));
        if encoded_separator
            || !relative.starts_with("videos/")
            || relative.starts_with("videos/activeencodings")
        {
            return Err(UnsafeAddress);
        }
        let query: Vec<&str> = url
            .query()
            .unwrap_or_default()
            .split('&')
            .filter(|pair| !pair.is_empty() && !names_token(pair))
            .collect();
        let clean = if query.is_empty() {
            path.to_owned()
        } else {
            format!("{path}?{}", query.join("&"))
        };
        if clean.contains(self.token()) {
            return Err(UnsafeAddress);
        }
        Ok(clean)
    }

    /// Where one title's video routes start, for resolving its files.
    pub fn video_base(&self, item_id: &str) -> String {
        format!("{}Videos/{item_id}/", self.config.base.path())
    }

    fn url(&self, path_and_query: &str) -> Result<Url> {
        self.config
            .base
            .join(path_and_query)
            .map_err(|error| Error::Internal(error.to_string()))
    }

    /// Fetches a path that `resolve` returned.
    pub async fn fetch(
        &self,
        method: Method,
        path_and_query: &str,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let mut request = self
            .client
            .request(method, self.url(path_and_query)?)
            .header(header::AUTHORIZATION, self.authorization());
        for name in FORWARDED {
            if let Some(value) = headers.get(name) {
                request = request.header(name, value);
            }
        }
        Ok(request.send().await?)
    }

    /// One call for one viewer. The media server knows the browser by the
    /// device named here, and the person by the user in the query.
    fn request(
        &self,
        viewer: &Viewer,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<RequestBuilder> {
        let mut url = self.url(&format!("{}{path}", self.config.base.path()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.extend_pairs(query);
            if let Some(user) = &viewer.user_id {
                pairs.append_pair("userId", user);
            }
        }
        let identity = format!(
            "{}, Client=\"Strimi\", Device=\"Strimi Web\", DeviceId=\"{}\", Version=\"{}\"",
            self.authorization(),
            viewer.device_id,
            env!("CARGO_PKG_VERSION")
        );
        Ok(self
            .client
            .request(method, url)
            .timeout(API_TIMEOUT)
            .header(header::AUTHORIZATION, identity))
    }

    async fn send(request: RequestBuilder) -> Result<Response> {
        let response = request.send().await?;
        // It answers 400 to an id that it could not have made itself.
        if matches!(
            response.status(),
            StatusCode::NOT_FOUND | StatusCode::BAD_REQUEST
        ) {
            return Err(NOT_HERE);
        }
        Ok(response.error_for_status()?)
    }

    pub async fn items(&self, viewer: &Viewer) -> Result<Vec<Item>> {
        let query = [
            ("recursive", "true"),
            ("includeItemTypes", "Movie,Episode"),
            ("fields", "Overview"),
            ("sortBy", "SortName"),
            ("limit", "500"),
        ];
        let request = self.request(viewer, Method::GET, "Items", &query)?;
        let page: Page<Item> = Self::send(request).await?.json().await?;
        Ok(page.items)
    }

    /// One title, with this viewer's own place in it.
    pub async fn item(&self, viewer: &Viewer, id: &str) -> Result<Item> {
        if let Some(user) = &viewer.user_id {
            let path = format!("Users/{user}/Items/{id}");
            let request = self.request(viewer, Method::GET, &path, &[])?;
            return Ok(Self::send(request).await?.json().await?);
        }
        // With a key and no user, only the list can be asked.
        let query = [("ids", id), ("fields", "Trickplay,MediaSources")];
        let request = self.request(viewer, Method::GET, "Items", &query)?;
        let page: Page<Item> = Self::send(request).await?.json().await?;
        page.items.into_iter().next().ok_or(NOT_HERE)
    }

    pub async fn playback_info(
        &self,
        viewer: &Viewer,
        id: &str,
        max_bitrate: Option<u32>,
    ) -> Result<PlaybackInfo> {
        let path = format!("Items/{id}/PlaybackInfo");
        let request = self
            .request(viewer, Method::POST, &path, &[])?
            .json(&json!({
                "UserId": viewer.user_id,
                "MaxStreamingBitrate": max_bitrate,
                "StartTimeTicks": 0,
                "AlwaysBurnInSubtitleWhenTranscoding": true,
                "AutoOpenLiveStream": false,
            }));
        Ok(Self::send(request).await?.json().await?)
    }

    pub async fn media_segments(&self, viewer: &Viewer, id: &str) -> Result<Vec<MediaSegment>> {
        let path = format!("MediaSegments/{id}");
        let request = self.request(viewer, Method::GET, &path, &[])?;
        let page: Page<MediaSegment> = Self::send(request).await?.json().await?;
        Ok(page.items)
    }

    pub async fn image(
        &self,
        viewer: &Viewer,
        id: &str,
        image: &str,
        max_width: &str,
    ) -> Result<Response> {
        let path = format!("Items/{id}/Images/{image}");
        let query = [("maxWidth", max_width), ("quality", "90")];
        Self::send(self.request(viewer, Method::GET, &path, &query)?).await
    }

    /// Fails when the media server has no such user.
    pub async fn require_user(&self, user_id: &str) -> Result<()> {
        let nobody = Viewer {
            user_id: None,
            device_id: "strimi".into(),
        };
        let request = self.request(&nobody, Method::GET, &format!("Users/{user_id}"), &[])?;
        match Self::send(request).await {
            Err(Error::Refused { .. }) => Err(Error::new(
                StatusCode::NOT_FOUND,
                "viewer_not_found",
                "The media server has no such user.",
            )),
            answer => answer.map(drop),
        }
    }

    /// Stops one encoding. A blank play session would stop somebody else's.
    pub async fn stop_encoding(&self, viewer: &Viewer, play_session_id: &str) -> Result<()> {
        if viewer.device_id.is_empty() || play_session_id.is_empty() {
            return Err(Error::Internal(
                "refusing to stop an unnamed encoding".into(),
            ));
        }
        let query = [
            ("deviceId", viewer.device_id.as_str()),
            ("playSessionId", play_session_id),
        ];
        let request = self.request(viewer, Method::DELETE, "Videos/ActiveEncodings", &query)?;
        let response = request.send().await?;
        // Not found means it already ended.
        if response.status() != StatusCode::NOT_FOUND {
            response.error_for_status()?;
        }
        Ok(())
    }

    /// Says what is playing now. The media server takes this to be about the
    /// user its token belongs to, so with somebody's own token it is only sent
    /// for them. Anybody else's place would land on the wrong person.
    pub async fn report_session(&self, report: &Report) -> Result<()> {
        let owner = self
            .token_owner
            .get_or_try_init(|| self.find_token_owner(&report.viewer))
            .await?;
        if owner.is_some() && *owner != report.viewer.user_id {
            return Ok(());
        }
        let mut body = json!({
            "ItemId": report.item_id,
            "MediaSourceId": report.media_source_id,
            "PlaySessionId": report.play_session_id,
            "PositionTicks": report.position_ms * TICKS_PER_MS,
        });
        if report.step != Step::Stop {
            body["IsPaused"] = json!(report.paused);
            body["CanSeek"] = json!(true);
            body["PlayMethod"] = json!("Transcode");
        }
        let path = match report.step {
            Step::Start => "Sessions/Playing",
            Step::Progress => {
                body["EventName"] = json!(report.event);
                "Sessions/Playing/Progress"
            }
            Step::Stop => "Sessions/Playing/Stopped",
        };
        self.post(&report.viewer, path, &body).await
    }

    /// Writes somebody's place to their own record. This names the person, so
    /// it is right whoever the token belongs to.
    pub async fn save_place(&self, report: &Report) -> Result<()> {
        let mut body = json!({
            "PlaybackPositionTicks": report.position_ms * TICKS_PER_MS,
            "LastPlayedDate": report.at,
        });
        if report.watched {
            // Left at the credits, it would stay in Continue Watching.
            body["PlaybackPositionTicks"] = json!(0);
        }
        if report.watched || report.mark_played {
            body["Played"] = json!(true);
        }
        let path = format!("UserItems/{}/UserData", report.item_id);
        self.post(&report.viewer, &path, &body).await
    }

    /// Marks a title as watched without touching a newer place or date on it.
    pub async fn mark_played(&self, report: &Report) -> Result<()> {
        let path = format!("UserItems/{}/UserData", report.item_id);
        self.post(&report.viewer, &path, &json!({ "Played": true }))
            .await
    }

    async fn post(&self, viewer: &Viewer, path: &str, body: &Value) -> Result<()> {
        let request = self.request(viewer, Method::POST, path, &[])?.json(body);
        Self::send(request).await.map(drop)
    }

    async fn find_token_owner(&self, viewer: &Viewer) -> Result<Option<String>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct User {
            id: String,
        }
        let anybody = Viewer {
            user_id: None,
            ..viewer.clone()
        };
        match Self::send(self.request(&anybody, Method::GET, "Users/Me", &[])?).await {
            Ok(response) => Ok(upstream_id(&response.json::<User>().await?.id)),
            Err(Error::Refused { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn names_token(pair: &str) -> bool {
    form_urlencoded::parse(pair.as_bytes())
        .any(|(name, _)| TOKEN_PARAMETERS.contains(&name.to_ascii_lowercase().as_str()))
}

#[derive(Deserialize)]
struct Page<T> {
    #[serde(rename = "Items", default = "Vec::new")]
    items: Vec<T>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Item {
    pub id: String,
    pub name: String,
    #[serde(rename = "Type", default)]
    pub kind: String,
    pub series_name: Option<String>,
    #[serde(rename = "ParentIndexNumber")]
    pub season: Option<i32>,
    #[serde(rename = "IndexNumber")]
    pub episode: Option<i32>,
    pub production_year: Option<i32>,
    pub overview: Option<String>,
    pub run_time_ticks: Option<i64>,
    /// Media source, then tile width, then the tile sheet's shape.
    #[serde(default)]
    pub trickplay:
        Option<std::collections::HashMap<String, std::collections::HashMap<String, Trickplay>>>,
    #[serde(default)]
    pub media_sources: Vec<MediaSource>,
    #[serde(default)]
    pub image_tags: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub backdrop_image_tags: Vec<String>,
    pub user_data: Option<UserData>,
}

/// What the user who was asked for has seen of a title.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UserData {
    #[serde(default)]
    pub playback_position_ticks: i64,
    #[serde(default)]
    pub played: bool,
    pub last_played_date: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Trickplay {
    pub width: u32,
    pub height: u32,
    pub tile_width: u32,
    pub tile_height: u32,
    pub thumbnail_count: u32,
    pub interval: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PlaybackInfo {
    #[serde(default)]
    pub media_sources: Vec<MediaSource>,
    pub play_session_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MediaSource {
    pub id: String,
    pub name: Option<String>,
    pub container: Option<String>,
    pub bitrate: Option<i64>,
    pub size: Option<i64>,
    pub run_time_ticks: Option<i64>,
    #[serde(default)]
    pub media_streams: Vec<MediaStream>,
    #[serde(default)]
    pub media_attachments: Option<Vec<MediaAttachment>>,
    pub default_audio_stream_index: Option<i32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MediaStream {
    pub index: i32,
    #[serde(rename = "Type")]
    pub kind: String,
    pub codec: Option<String>,
    pub language: Option<String>,
    /// What the file calls the track. Often a note between the people who made it.
    pub title: Option<String>,
    pub display_title: Option<String>,
    pub channels: Option<i32>,
    pub channel_layout: Option<String>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub is_forced: bool,
    #[serde(default)]
    pub is_hearing_impaired: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MediaAttachment {
    pub index: i32,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MediaSegment {
    #[serde(rename = "Type")]
    pub kind: String,
    pub start_ticks: i64,
    pub end_ticks: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upstream(base: &str) -> Upstream {
        Upstream::new(UpstreamConfig {
            base: Url::parse(base).unwrap(),
            token: "s3cret".into(),
            user_id: None,
        })
        .unwrap()
    }

    #[test]
    fn tokens_are_dropped_and_the_rest_is_kept_exactly() {
        let upstream = upstream("http://media:8096/jf/");
        let from = "/jf/Videos/abc/master.m3u8?x=1";
        assert_eq!(
            upstream
                .resolve(from, "main.m3u8?A=b%20c&ApiKey=s3cret&api%5Fkey=q&Z=1")
                .unwrap(),
            "/jf/Videos/abc/main.m3u8?A=b%20c&Z=1"
        );
        assert_eq!(
            upstream
                .resolve(from, "http://media:8096/jf/videos/abc/0.ts?api_key=s3cret")
                .unwrap(),
            "/jf/videos/abc/0.ts"
        );
    }

    #[test]
    fn addresses_outside_the_video_routes_are_refused() {
        let upstream = upstream("http://media:8096/jf/");
        for uri in [
            "http://elsewhere/jf/Videos/abc/0.ts",
            "//elsewhere/jf/Videos/abc/0.ts",
            "https://media:8096/jf/Videos/abc/0.ts",
            "/Videos/abc/0.ts",
            "../../Users",
            "%2e%2e/%2e%2e/Users",
            "/jf/Videos/..%2fUsers",
            "/jf/Videos/%252e%252e/Users",
            "/jf/Videos/ActiveEncodings?deviceId=x",
            "/jf/Videos//Users",
            "/jf/Videos/s3cret/0.ts",
            "data:text/plain,hi",
            "file:///etc/passwd",
        ] {
            assert_eq!(
                upstream.resolve("/jf/Videos/abc/master.m3u8", uri),
                Err(UnsafeAddress),
                "{uri}"
            );
        }
    }
}
