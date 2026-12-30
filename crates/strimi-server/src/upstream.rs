//! The media server behind Strimi. Its address and token never leave this side.

use std::{collections::BTreeMap, time::Duration};

use axum::http::{HeaderMap, HeaderName, Method, StatusCode, header};
use reqwest::{Client, RequestBuilder, Response, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::OnceCell;
use url::{Url, form_urlencoded};

use crate::{
    attribution::Seen,
    config::UpstreamConfig,
    error::{Error, Result},
    media::{MediaType, Title},
    reports::{Report, Step},
    util::{hex, random_bytes, unix_time, unix_time_ms, upstream_id},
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
/// Putting a place back is quick, and others wait behind it.
const RESTORE_TIMEOUT: Duration = Duration::from_secs(8);
const TICKS_PER_MS: i64 = 10_000;
const NOT_HERE: Error = Error::new(
    StatusCode::NOT_FOUND,
    "title_not_found",
    "That title is not here any more.",
);

const NO_ACCOUNT: Error = Error::new(
    StatusCode::BAD_GATEWAY,
    "account_not_made",
    "Your account could not be set up. Try again.",
);
const MAX_DEVICE_NAME: usize = 96;

/// Something somebody is signed in on with another app, such as a TV.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaDevice {
    pub id: String,
    pub name: String,
    pub seen_at: Option<i64>,
    /// Whether other people are signed in on it too. Removing it would sign
    /// them out as well.
    pub shared: bool,
    pub infuse: bool,
}

/// Who a request is made for, and from which browser. Every call that answers
/// for somebody, or changes something of theirs, has to name one.
#[derive(Clone, Debug)]
pub struct Viewer {
    pub user_id: Option<String>,
    pub device_id: String,
}

#[derive(Clone)]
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
            ("enableTotalRecordCount", "true"),
        ];
        let (items, complete) = self
            .snapshot(viewer, "Items", &query, |row: &Item| (&row.id, &row.kind))
            .await?;
        if !complete {
            return Err(Error::Upstream("incomplete title list".into()));
        }
        Ok(items)
    }

    /// One title, with this viewer's own place in it.
    pub async fn item(&self, viewer: &Viewer, id: &str) -> Result<Item> {
        if let Some(user) = &viewer.user_id {
            let path = format!("Users/{user}/Items/{id}");
            let request = self.request(viewer, Method::GET, &path, &[])?;
            return Ok(Self::send(request).await?.json().await?);
        }
        // With a key and no user, only the list can be asked.
        let query = [
            ("ids", id),
            ("fields", "Trickplay,MediaSources,ProviderIds"),
        ];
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

    /// Titles in the library, in the order that was asked for.
    pub async fn library(
        &self,
        viewer: &Viewer,
        query: &[(&str, &str)],
    ) -> Result<Vec<LibraryItem>> {
        self.library_at(viewer, "Items", query).await
    }

    async fn library_at(
        &self,
        viewer: &Viewer,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Vec<LibraryItem>> {
        let request = self.request(viewer, Method::GET, path, query)?;
        let page: Page<LibraryItem> = Self::send(request).await?.json().await?;
        Ok(page.items)
    }

    /// An interrupted or inconsistent listing is usable for display, never for
    /// proving that a title is absent. Follow server-side page caps too.
    pub async fn library_snapshot(
        &self,
        viewer: &Viewer,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<(Vec<LibraryItem>, bool)> {
        self.snapshot(viewer, path, query, |row: &LibraryItem| {
            (&row.id, &row.kind)
        })
        .await
    }

    async fn snapshot<T: serde::de::DeserializeOwned>(
        &self,
        viewer: &Viewer,
        path: &str,
        query: &[(&str, &str)],
        identity: fn(&T) -> (&str, &str),
    ) -> Result<(Vec<T>, bool)> {
        const SIZE: usize = 500;
        let mut items = Vec::new();
        let mut ids = std::collections::HashSet::new();
        let mut total = None;
        loop {
            let start = items.len().to_string();
            let limit = SIZE.to_string();
            let mut params = query.to_vec();
            params.extend([("startIndex", start.as_str()), ("limit", limit.as_str())]);
            let request = self.request(viewer, Method::GET, path, &params)?;
            let page = async {
                let response = Self::send(request).await?;
                if response.status() != StatusCode::OK
                    || response.headers().contains_key(header::CONTENT_RANGE)
                {
                    return Err(Error::Upstream("partial listing".into()));
                }
                Ok::<Page<T>, Error>(response.json().await?)
            }
            .await;
            let page = match page {
                Ok(page) => page,
                Err(e) if items.is_empty() => return Err(e),
                Err(_) => break,
            };
            if (page.total.is_none() && query.contains(&("enableTotalRecordCount", "true")))
                || page.start.is_some_and(|v| v != items.len())
                || (!items.is_empty() && total != page.total)
            {
                break;
            }
            total = page.total;
            let count = page.items.len();
            let before = items.len();
            items.extend(page.items.into_iter().filter(|row| {
                let (id, kind) = identity(row);
                !id.is_empty() && !kind.is_empty() && ids.insert(id.to_owned())
            }));
            if items.len() != before + count || total.is_some_and(|n| items.len() > n) {
                break;
            }
            if total == Some(items.len()) || total.is_none() && count < SIZE {
                return Ok((items, true));
            }
            if count == 0 {
                break;
            }
        }
        Ok((items, false))
    }

    /// AutomaticSeriesGrouping hides secondary Series rows from viewers but
    /// leaves their IDs on episodes. Only use this index to resolve identity.
    pub(crate) async fn series_parents(&self) -> Result<BTreeMap<String, i64>> {
        Ok(self
            .identity_rows("Series")
            .await?
            .into_iter()
            .filter_map(|row| {
                let title = row.title()?;
                Some((row.id, title.tmdb_id))
            })
            .collect())
    }

    /// Unscoped identities are for safety checks only, never viewer listings.
    pub(crate) async fn identity_rows(&self, kind: &str) -> Result<Vec<LibraryItem>> {
        let viewer = Viewer {
            user_id: None,
            device_id: "strimi".into(),
        };
        let query = [
            ("recursive", "true"),
            ("includeItemTypes", kind),
            (
                "fields",
                if kind == "Series" {
                    "ProviderIds,Path"
                } else {
                    "ProviderIds,Path,MediaSources"
                },
            ),
            ("enableImages", "false"),
            ("enableTotalRecordCount", "true"),
        ];
        let (rows, complete) = self.library_snapshot(&viewer, "Items", &query).await?;
        if !complete
            || rows
                .iter()
                .any(|row| row.kind != kind || !crate::util::is_url_safe(&row.id, 64))
        {
            return Err(Error::Upstream("incomplete identity list".into()));
        }
        Ok(rows)
    }

    pub async fn resume_snapshot(&self, viewer: &Viewer) -> Result<(Vec<LibraryItem>, bool)> {
        self.library_snapshot(
            viewer,
            "UserItems/Resume",
            &[
                ("mediaTypes", "Video"),
                ("includeItemTypes", "Movie,Episode"),
                ("fields", "ProviderIds"),
            ],
        )
        .await
    }

    pub async fn resumable(&self, viewer: &Viewer) -> Result<Vec<LibraryItem>> {
        Ok(self.resume_snapshot(viewer).await?.0)
    }

    /// The next episode of each show this person has started.
    pub async fn next_up(&self, viewer: &Viewer) -> Result<Vec<LibraryItem>> {
        let query = [
            ("limit", "24"),
            ("fields", "ProviderIds"),
            ("enableResumable", "false"),
        ];
        self.library_at(viewer, "Shows/NextUp", &query).await
    }

    pub async fn seasons(&self, viewer: &Viewer, series_id: &str) -> Result<Vec<LibraryItem>> {
        let path = format!("Shows/{series_id}/Seasons");
        let query = [("fields", "RecursiveItemCount,ChildCount")];
        self.library_at(viewer, &path, &query).await
    }

    /// The episodes that are here. Ones the media server only knows of are left out.
    pub async fn episodes(
        &self,
        viewer: &Viewer,
        series_id: &str,
        season: Option<&str>,
    ) -> Result<Vec<LibraryItem>> {
        let path = format!("Shows/{series_id}/Episodes");
        let mut query = vec![("fields", "Overview,Path"), ("isMissing", "false")];
        if let Some(season) = season {
            query.push(("season", season));
        }
        let (episodes, complete) = self.library_snapshot(viewer, &path, &query).await?;
        if !complete {
            return Err(Error::Upstream("incomplete episode list".into()));
        }
        Ok(episodes)
    }

    /// What one person is watching right now, in any app: items and their shows.
    pub async fn now_playing(&self, user_id: &str) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Open {
            user_id: Option<String>,
            now_playing_item: Option<Playing>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Playing {
            id: Option<String>,
            series_id: Option<String>,
        }
        let request = self.manage(Method::GET, "Sessions", &[])?;
        let open: Vec<Open> = Self::send(request).await?.json().await?;
        let own = upstream_id(user_id);
        Ok(open
            .into_iter()
            .filter(|open| open.user_id.as_deref().and_then(upstream_id) == own)
            .filter_map(|open| open.now_playing_item)
            .flat_map(|item| [item.id, item.series_id])
            .flatten()
            .collect())
    }

    /// Moves somebody to another place in a title, and leaves the rest of what
    /// is known about it alone.
    pub async fn set_position(&self, viewer: &Viewer, item_id: &str, ticks: i64) -> Result<()> {
        if viewer.user_id.is_none() {
            return Err(Error::Internal("a place has to be somebody's".into()));
        }
        let body = json!({ "PlaybackPositionTicks": ticks });
        self.post(viewer, &format!("UserItems/{item_id}/UserData"), &body)
            .await
    }

    /// Deletes a title and its files. One already gone is no error.
    pub async fn delete_item(&self, item_id: &str) -> Result<()> {
        let request = self.manage(Method::DELETE, &format!("Items/{item_id}"), &[])?;
        let response = request.send().await?;
        if response.status() != StatusCode::NOT_FOUND {
            response.error_for_status()?;
        }
        Ok(())
    }

    pub(crate) async fn inventory_page(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let request = self.manage(Method::GET, path, query)?;
        let response = Self::send(request).await?;
        if response.status() != StatusCode::OK
            || response.headers().contains_key(header::CONTENT_RANGE)
        {
            return Err(Error::Upstream("incomplete library response".into()));
        }
        Ok(response.json().await?)
    }

    /// Has the media server look at its folders again.
    pub async fn refresh_library(&self) -> Result<()> {
        let request = self.manage(Method::POST, "Library/Refresh", &[])?;
        Self::send(request).await.map(drop)
    }

    pub async fn user_name(&self, user_id: &str) -> Result<String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct User {
            name: String,
        }
        let request = self.manage(Method::GET, &format!("Users/{user_id}"), &[])?;
        Ok(Self::send(request).await?.json::<User>().await?.name)
    }

    /// Gives an account another password. The old one stops at once, and so do
    /// the apps that signed in with it.
    pub async fn set_password(&self, user_id: &str, password: &str) -> Result<()> {
        let path = format!("Users/{user_id}/Password");
        // One step, because a reset first would leave the account open to anybody
        // when the second step failed.
        let body = json!({ "NewPw": password });
        Self::send(self.manage(Method::POST, &path, &[])?.json(&body)).await?;
        Ok(())
    }

    /// Lets the TV that shows this code in as one person. False when no TV does.
    pub async fn authorize_code(&self, code: &str, user_id: &str) -> Result<bool> {
        let person = Viewer {
            user_id: Some(user_id.to_owned()),
            device_id: "strimi".into(),
        };
        let query = [("code", code)];
        let request = self.request(&person, Method::POST, "QuickConnect/Authorize", &query)?;
        match Self::send(request).await {
            Ok(response) => Ok(response.json().await.unwrap_or(false)),
            Err(Error::Refused { .. }) => Ok(false),
            Err(error) => Err(error),
        }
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

    /// A request about people or devices, made for nobody in particular.
    fn manage(&self, method: Method, path: &str, query: &[(&str, &str)]) -> Result<RequestBuilder> {
        let nobody = Viewer {
            user_id: None,
            device_id: "strimi".into(),
        };
        self.request(&nobody, method, path, query)
    }

    /// Makes an ordinary account that nobody can sign in to with a password,
    /// and returns its id.
    pub async fn create_user(&self, name: &str) -> Result<String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Made {
            id: String,
            #[serde(default)]
            policy: Value,
            configuration: Option<Value>,
        }
        let kept = |c: &char| c.is_alphanumeric() || " _.-".contains(*c);
        let stem: String = name.chars().filter(kept).take(50).collect();
        let stem = match stem.trim() {
            "" => "Friend",
            stem => stem,
        };
        // Two people can share a name here, and not there.
        let body = json!({
            "Name": format!("{stem}-{}", hex(&random_bytes::<4>())),
            "Password": hex(&random_bytes::<48>()),
        });
        let request = self.manage(Method::POST, "Users/New", &[])?.json(&body);
        let made: Made = match Self::send(request).await {
            Err(Error::Refused { .. }) => return Err(NO_ACCOUNT),
            answer => answer?.json().await?,
        };
        let id = upstream_id(&made.id).ok_or(NO_ACCOUNT)?;
        let mut policy = made.policy;
        if policy["IsAdministrator"] != false {
            self.delete_user(&id).await?;
            return Err(NO_ACCOUNT);
        }
        if let Some(Value::Object(mut configuration)) = made.configuration {
            configuration.insert("EnableNextEpisodeAutoPlay".into(), json!(true));
            configuration.insert("AudioLanguagePreference".into(), json!("eng"));
            configuration.insert("SubtitleLanguagePreference".into(), json!("eng"));
            configuration.insert("PlayDefaultAudioTrack".into(), json!(false));
            let path = format!("Users/{id}/Configuration");
            let request = self.manage(Method::POST, &path, &[])?.json(&configuration);
            // The account works without this. Some versions refuse it.
            let _ = request.send().await;
        }
        policy["IsHidden"] = json!(true);
        policy["IsHiddenRemotely"] = json!(true);
        policy["EnableSharedDeviceControl"] = json!(false);
        let request = self.manage(Method::POST, &format!("Users/{id}/Policy"), &[])?;
        if Self::send(request.json(&policy)).await.is_err() {
            self.delete_user(&id).await?;
            return Err(NO_ACCOUNT);
        }
        Ok(id)
    }

    pub async fn viewer_absent(&self, id: &str) -> Result<bool> {
        let id = upstream_id(id).ok_or(NO_ACCOUNT)?;
        let response = self
            .manage(Method::GET, &format!("Users/{id}"), &[])?
            .send()
            .await?;
        match response.status() {
            StatusCode::NOT_FOUND => Ok(true),
            StatusCode::OK => Ok(false),
            _ => Err(NO_ACCOUNT),
        }
    }

    pub async fn set_auto_play_next(&self, user: &str, enabled: bool) -> Result<()> {
        let id = upstream_id(user).ok_or(NO_ACCOUNT)?;
        let get = self.manage(Method::GET, &format!("Users/{id}"), &[])?;
        let mut account: Value = Self::send(get).await?.json().await?;
        if account
            .get("Id")
            .is_some_and(|v| v.as_str().and_then(upstream_id).as_ref() != Some(&id))
        {
            return Err(NO_ACCOUNT);
        }
        let config = account["Configuration"].as_object_mut().ok_or(NO_ACCOUNT)?;
        config.insert("EnableNextEpisodeAutoPlay".into(), json!(enabled));
        let post = self.manage(Method::POST, "Users/Configuration", &[("userId", &id)])?;
        Self::send(post.json(config)).await?;
        Ok(())
    }

    /// Deletes an account and signs it out everywhere. One that is already
    /// gone is no error.
    pub async fn delete_user(&self, user_id: &str) -> Result<()> {
        let id = upstream_id(user_id)
            .ok_or_else(|| Error::Internal("refusing to delete an unnamed account".into()))?;
        let request = self.manage(Method::DELETE, &format!("Users/{id}"), &[])?;
        let response = request.send().await?;
        if response.status() != StatusCode::NOT_FOUND {
            response.error_for_status()?;
        }
        Ok(())
    }

    /// What one person is signed in on with other apps. Browsers that use
    /// Strimi are left out, because their sessions are counted here.
    pub async fn list_devices(&self, user_id: &str) -> Result<Vec<MediaDevice>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Devices {
            items: Vec<Row>,
            #[serde(default)]
            total_record_count: usize,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Row {
            id: String,
            last_user_id: Option<String>,
            app_name: Option<String>,
            name: Option<String>,
            date_last_activity: Option<String>,
        }
        // Asked for everybody: the filter by user names those who may use a
        // device, not those who do.
        let request = self.manage(Method::GET, "Devices", &[])?;
        let all: Devices = Self::send(request).await?.json().await?;
        if all.total_record_count > all.items.len() {
            return Err(Error::Upstream("the list of devices was cut short".into()));
        }
        let own = upstream_id(user_id);
        let is_own = |row: &Row| row.last_user_id.as_deref().and_then(upstream_id) == own;
        let mut devices: Vec<MediaDevice> = Vec::new();
        for row in all.items.iter().filter(|row| is_own(row)) {
            let browser = ["strimi-", "web-"]
                .iter()
                .any(|mark| row.id.starts_with(mark));
            if browser || devices.iter().any(|known| known.id == row.id) {
                continue;
            }
            let names = [row.app_name.as_deref(), row.name.as_deref()];
            devices.push(MediaDevice {
                id: row.id.clone(),
                name: device_name(&names),
                infuse: row.app_name.as_deref().is_some_and(|name| {
                    matches!(
                        name.trim().to_ascii_lowercase().as_str(),
                        "infuse" | "infuse-direct" | "infuse-library"
                    )
                }),
                seen_at: row.date_last_activity.as_deref().and_then(unix_time),
                shared: all
                    .items
                    .iter()
                    .any(|other| other.id == row.id && !is_own(other)),
            });
        }
        Ok(devices)
    }

    /// Signs one device out.
    pub async fn delete_device(&self, device_id: &str) -> Result<()> {
        if device_id.is_empty() {
            return Err(Error::Internal(
                "refusing to remove an unnamed device".into(),
            ));
        }
        let request = self.manage(Method::DELETE, "Devices", &[("id", device_id)])?;
        let response = request.send().await?;
        if response.status() != StatusCode::NOT_FOUND {
            response.error_for_status()?;
        }
        Ok(())
    }

    /// Whether the media server answers, and accepts the token.
    pub async fn is_well(&self) -> bool {
        let Ok(request) = self.manage(Method::GET, "System/Info", &[]) else {
            return false;
        };
        let answer = request.timeout(Duration::from_secs(5)).send().await;
        answer.is_ok_and(|response| {
            !matches!(
                response.status(),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            ) && !response.status().is_server_error()
        })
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
        if !response.status().is_success() && response.status() != StatusCode::NOT_FOUND {
            return Err(Error::Upstream(format!(
                "stopping encoding: {}",
                response.status()
            )));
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
            if let Some(method) = &report.play_method {
                body["PlayMethod"] = json!(method);
            }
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

    /// Asks the plugin there to undo one viewing. What it answers says whether
    /// it is worth asking again.
    pub async fn restore_watch_state(&self, body: &Value) -> Result<Response> {
        let path = format!("{}Strimi/RestoreWatchState", self.config.base.path());
        let request = self
            .client
            .post(self.url(&path)?)
            .timeout(RESTORE_TIMEOUT)
            .header(header::AUTHORIZATION, self.authorization())
            .json(body);
        Ok(request.send().await?)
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

/// What people call the thing in their living room. The names of the programs
/// behind Strimi mean nothing to them.
pub fn device_name(parts: &[Option<&str>]) -> String {
    const NAMES: &[(&str, &str)] = &[
        ("jellyfin", "Strimi"),
        ("moonfin", "Strimi"),
        ("jellyseerr", "Strimi"),
        ("overseerr", "Strimi"),
        ("seerr", "Strimi"),
        ("emby", "Strimi"),
        ("mdblist", "Strimi"),
        ("radarr", "Strimi"),
        ("sonarr", "Strimi"),
        ("strimi for webos", "LG TV"),
        ("infuse-direct", "Infuse"),
        ("infuse-library", "Infuse"),
    ];
    let mut name = parts
        .iter()
        .flatten()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    name.retain(|c| !c.is_control());
    for (from, to) in NAMES {
        // Only ASCII is folded, so places in both strings stay the same.
        while let Some(at) = name.to_ascii_lowercase().find(from) {
            name.replace_range(at..at + from.len(), to);
        }
    }
    if name.is_empty() {
        return "Media player".into();
    }
    name.chars().take(MAX_DEVICE_NAME).collect()
}

fn names_token(pair: &str) -> bool {
    form_urlencoded::parse(pair.as_bytes())
        .any(|(name, _)| TOKEN_PARAMETERS.contains(&name.to_ascii_lowercase().as_str()))
}

#[derive(Deserialize)]
struct Page<T> {
    #[serde(rename = "Items")]
    items: Vec<T>,
    #[serde(rename = "TotalRecordCount")]
    total: Option<usize>,
    #[serde(rename = "StartIndex")]
    start: Option<usize>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Item {
    pub id: String,
    pub name: String,
    #[serde(rename = "Type", default)]
    pub kind: String,
    pub series_id: Option<String>,
    pub series_name: Option<String>,
    #[serde(rename = "ParentIndexNumber")]
    pub season: Option<i32>,
    #[serde(rename = "IndexNumber")]
    pub episode: Option<i32>,
    #[serde(rename = "IndexNumberEnd")]
    pub episode_end: Option<i32>,
    #[serde(alias = "original_language", alias = "OriginalLanguageCode")]
    pub original_language: Option<String>,
    pub provider_ids: Option<Value>,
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
    #[serde(default)]
    pub play_count: i32,
    pub last_played_date: Option<String>,
    pub played_percentage: Option<f64>,
    /// Only on shows and seasons.
    pub unplayed_item_count: Option<i64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SourcePath {
    pub path: Option<std::path::PathBuf>,
}

/// A film, show, season or episode as the library lists it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LibraryItem {
    pub media_sources: Option<Vec<SourcePath>>,
    pub path: Option<std::path::PathBuf>,
    pub id: String,
    pub name: Option<String>,
    #[serde(rename = "Type")]
    pub kind: String,
    pub series_id: Option<String>,
    pub series_name: Option<String>,
    #[serde(rename = "ParentIndexNumber")]
    pub season: Option<i64>,
    #[serde(rename = "IndexNumber")]
    pub number: Option<i64>,
    #[serde(rename = "IndexNumberEnd")]
    pub number_end: Option<i64>,
    pub is_missing: Option<bool>,
    pub is_virtual_item: Option<bool>,
    pub location_type: Option<String>,
    pub production_year: Option<i64>,
    pub overview: Option<String>,
    pub run_time_ticks: Option<i64>,
    pub premiere_date: Option<String>,
    pub date_created: Option<String>,
    pub date_last_media_added: Option<String>,
    pub provider_ids: Option<std::collections::HashMap<String, Option<String>>>,
    pub recursive_item_count: Option<i64>,
    pub child_count: Option<i64>,
    pub image_tags: Option<std::collections::HashMap<String, String>>,
    pub backdrop_image_tags: Option<Vec<String>>,
    pub parent_backdrop_item_id: Option<String>,
    pub user_data: Option<UserData>,
}

impl LibraryItem {
    pub fn end_number(&self) -> Option<i64> {
        let number = self.number?;
        Some(
            self.number_end
                .filter(|&end| end >= number)
                .unwrap_or(number),
        )
    }

    pub fn playable_in(&self, series: &str) -> bool {
        self.is_episode()
            && crate::util::is_url_safe(&self.id, 64)
            && self.series_id.as_deref().is_none_or(|id| id == series)
            && self.is_missing != Some(true)
            && self.is_virtual_item != Some(true)
            && self.location_type.as_deref() != Some("Virtual")
            && self.run_time_ticks.is_none_or(|ticks| ticks > 0)
    }

    pub fn is_episode(&self) -> bool {
        self.kind == "Episode"
    }

    pub fn has_image(&self, kind: &str) -> bool {
        let tags = self.image_tags.as_ref();
        tags.is_some_and(|tags| tags.contains_key(kind))
    }

    pub fn has_backdrop(&self) -> bool {
        self.backdrop_image_tags
            .as_ref()
            .is_some_and(|tags| !tags.is_empty())
    }

    /// The number the catalog knows it by. For an episode this is not its show's.
    pub fn tmdb_id(&self) -> Option<i64> {
        let ids = self.provider_ids.as_ref()?;
        let named = |(name, id): (&String, &Option<String>)| {
            name.eq_ignore_ascii_case("tmdb").then(|| id.clone())?
        };
        ids.iter().find_map(named)?.parse().ok()
    }

    pub fn title(&self) -> Option<Title> {
        let media_type = match self.kind.as_str() {
            "Movie" => MediaType::Movie,
            "Series" => MediaType::Tv,
            _ => return None,
        };
        Title::new(media_type, self.tmdb_id()?).ok()
    }

    pub fn position_ticks(&self) -> i64 {
        let data = self.user_data.as_ref();
        data.map_or(0, |data| data.playback_position_ticks)
    }

    /// When it was last played, in milliseconds, or zero for never.
    pub fn played_at_ms(&self) -> i64 {
        let data = self.user_data.as_ref();
        let date = data.and_then(|data| data.last_played_date.as_deref());
        date.and_then(unix_time_ms).unwrap_or(0)
    }

    /// When it came, or for a show when its newest episode did.
    pub fn added_at(&self) -> i64 {
        [&self.date_last_media_added, &self.date_created]
            .into_iter()
            .filter_map(|date| unix_time(date.as_deref()?))
            .max()
            .unwrap_or(0)
    }

    pub fn seen(&self) -> Seen {
        let data = self.user_data.clone().unwrap_or_default();
        Seen {
            played: data.played,
            position_ticks: data.playback_position_ticks,
            percent: data.played_percentage.unwrap_or(0.0),
            episodes: self.recursive_item_count.unwrap_or(0),
            unplayed: data.unplayed_item_count,
        }
    }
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
    pub supports_direct_stream: Option<bool>,
    pub supports_transcoding: Option<bool>,
    pub transcoding_url: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MediaStream {
    pub index: i32,
    #[serde(rename = "Type")]
    pub kind: String,
    pub codec: Option<String>,
    pub profile: Option<String>,
    pub video_range: Option<String>,
    pub video_range_type: Option<String>,
    pub codec_tag: Option<String>,
    pub bit_depth: Option<i32>,
    #[serde(alias = "DvProfile", alias = "DolbyVisionProfile")]
    pub dv_profile_number: Option<i32>,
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
    #[serde(default)]
    pub is_original: bool,
    #[serde(default)]
    pub is_commentary: bool,
    #[serde(
        default,
        alias = "IsAudioDescription",
        alias = "IsVisualImpaired",
        alias = "IsVisuallyImpaired"
    )]
    pub is_descriptive: bool,
    #[serde(default, alias = "role")]
    pub role: Option<String>,
    #[serde(default, alias = "disposition")]
    pub disposition: Option<StreamDisposition>,
    #[serde(default, alias = "localizedLanguage", alias = "localized_language")]
    pub localized_language: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default)]
pub struct StreamDisposition {
    #[serde(alias = "Comment", deserialize_with = "flag")]
    pub comment: bool,
    #[serde(
        alias = "VisualImpaired",
        alias = "visualImpaired",
        deserialize_with = "flag"
    )]
    pub visual_impaired: bool,
    #[serde(alias = "Descriptions", deserialize_with = "flag")]
    pub descriptions: bool,
    #[serde(
        alias = "HearingImpaired",
        alias = "hearingImpaired",
        deserialize_with = "flag"
    )]
    pub hearing_impaired: bool,
    #[serde(alias = "Forced", deserialize_with = "flag")]
    pub forced: bool,
    #[serde(alias = "Default", deserialize_with = "flag")]
    pub default: bool,
    #[serde(alias = "Original", deserialize_with = "flag")]
    pub original: bool,
}

// FFprobe writes boolean dispositions as 0 and 1.
fn flag<'de, D: serde::Deserializer<'de>>(de: D) -> std::result::Result<bool, D::Error> {
    match Value::deserialize(de)? {
        Value::Bool(value) => Ok(value),
        Value::Number(n) if matches!(n.as_u64(), Some(0 | 1)) => Ok(n.as_u64() == Some(1)),
        _ => Err(serde::de::Error::custom("expected a boolean or 0/1")),
    }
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
    fn device_names_say_nothing_about_the_media_server() {
        for (app, device, expected) in [
            (Some("Jellyfin for webOS"), Some("TV"), "LG TV · TV"),
            (Some("JELLYFIN Android"), None, "Strimi Android"),
            (Some("Infuse-Direct"), Some("Étagère"), "Infuse · Étagère"),
            (Some("\u{7}"), Some(" "), "Media player"),
            (None, None, "Media player"),
        ] {
            assert_eq!(device_name(&[app, device]), expected);
        }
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
