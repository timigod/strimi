//! The media server behind Strimi. Its address and token never leave this side.

use std::time::Duration;

use axum::http::{HeaderMap, HeaderName, Method, header};
use reqwest::{Client, Response, redirect::Policy};
use serde::Deserialize;
use serde_json::json;
use url::{Url, form_urlencoded};

use crate::{
    config::UpstreamConfig,
    error::{Error, Result},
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

pub struct Upstream {
    client: Client,
    config: UpstreamConfig,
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
        Ok(Self { client, config })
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

    async fn api<T: for<'de> Deserialize<'de>>(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<serde_json::Value>,
    ) -> Result<T> {
        let mut url = self.url(&format!("{}{path}", self.config.base.path()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.extend_pairs(query);
            if let Some(user) = &self.config.user_id {
                pairs.append_pair("userId", user);
            }
        }
        let mut request = self
            .client
            .request(method, url)
            .timeout(API_TIMEOUT)
            .header(header::AUTHORIZATION, self.authorization());
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(Error::new(
                axum::http::StatusCode::NOT_FOUND,
                "title_not_found",
                "That title is not here any more.",
            ));
        }
        Ok(response.error_for_status()?.json().await?)
    }

    pub async fn items(&self) -> Result<Vec<Item>> {
        let page: Page<Item> = self
            .api(
                Method::GET,
                "Items",
                &[
                    ("recursive", "true"),
                    ("includeItemTypes", "Movie,Episode"),
                    ("fields", "Overview"),
                    ("sortBy", "SortName"),
                    ("limit", "500"),
                ],
                None,
            )
            .await?;
        Ok(page.items)
    }

    pub async fn item(&self, id: &str) -> Result<Item> {
        let page: Page<Item> = self
            .api(
                Method::GET,
                "Items",
                &[("ids", id), ("fields", "Trickplay")],
                None,
            )
            .await?;
        page.items
            .into_iter()
            .find(|item| item.id == id)
            .ok_or(Error::new(
                axum::http::StatusCode::NOT_FOUND,
                "title_not_found",
                "That title is not here any more.",
            ))
    }

    pub async fn playback_info(&self, id: &str, max_bitrate: Option<u32>) -> Result<PlaybackInfo> {
        self.api(
            Method::POST,
            &format!("Items/{id}/PlaybackInfo"),
            &[],
            Some(json!({
                "MaxStreamingBitrate": max_bitrate,
                "StartTimeTicks": 0,
                "AlwaysBurnInSubtitleWhenTranscoding": true,
                "AutoOpenLiveStream": false,
            })),
        )
        .await
    }

    pub async fn media_segments(&self, id: &str) -> Result<Vec<MediaSegment>> {
        let page: Page<MediaSegment> = self
            .api(Method::GET, &format!("MediaSegments/{id}"), &[], None)
            .await?;
        Ok(page.items)
    }

    /// Stops one encoding. A blank play session would stop somebody else's.
    pub async fn stop_encoding(&self, device_id: &str, play_session_id: &str) -> Result<()> {
        if device_id.is_empty() || play_session_id.is_empty() {
            return Err(Error::Internal(
                "refusing to stop an unnamed encoding".into(),
            ));
        }
        let mut url = self.url(&format!(
            "{}Videos/ActiveEncodings",
            self.config.base.path()
        ))?;
        url.query_pairs_mut()
            .append_pair("deviceId", device_id)
            .append_pair("playSessionId", play_session_id);
        let response = self
            .client
            .delete(url)
            .timeout(API_TIMEOUT)
            .header(header::AUTHORIZATION, self.authorization())
            .send()
            .await?;
        // Not found means it already ended.
        if response.status() != reqwest::StatusCode::NOT_FOUND {
            response.error_for_status()?;
        }
        Ok(())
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MediaSource {
    pub id: String,
    pub run_time_ticks: Option<i64>,
    #[serde(default)]
    pub media_streams: Vec<MediaStream>,
    #[serde(default)]
    pub media_attachments: Option<Vec<MediaAttachment>>,
    pub default_audio_stream_index: Option<i32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MediaStream {
    pub index: i32,
    #[serde(rename = "Type")]
    pub kind: String,
    pub codec: Option<String>,
    pub language: Option<String>,
    pub display_title: Option<String>,
    #[serde(default)]
    pub is_default: bool,
}

#[derive(Debug, Deserialize)]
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
