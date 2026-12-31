//! Transfer adapters. Only the cloud service handles torrent traffic.
//! Keys are confined to API requests. File requests use a separate client.
use crate::{
    Error, Result,
    config::{DebridConfig, SabnzbdConfig},
    http,
    types::{GIB, Link, ServiceUrl},
};
use reqwest::{
    Client, RequestBuilder,
    multipart::{Form, Part},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use tokio::io::AsyncWriteExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    High = 1,
    Normal = 0,
    Low = -1,
}
pub fn choose_priority(is_lead_episode: bool, size_bytes: u64) -> Priority {
    if is_lead_episode || size_bytes <= 4 * GIB {
        Priority::High
    } else if size_bytes > 15 * GIB {
        Priority::Low
    } else {
        Priority::Normal
    }
}
pub fn bulk_pack_allowed(free_bytes: u64, min_free_gib: u64) -> bool {
    free_bytes >= min_free_gib.saturating_mul(GIB)
}
/// Once paused, require another 25 GiB before resuming.
pub fn disk_paused(free: u64, min: u64, paused: bool) -> bool {
    if paused {
        free <= min.saturating_add(25).saturating_mul(GIB)
    } else {
        !bulk_pack_allowed(free, min)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TransferStatus {
    #[default]
    Queued,
    Downloading,
    Extracting,
    Completed {
        path: PathBuf,
    },
    Failed {
        reason: String,
        encrypted: bool,
        incomplete: bool,
    },
}
#[derive(Debug, Clone, Default)]
pub struct Transfer {
    pub name: String,
    pub id: String,
    pub status: TransferStatus,
    pub fraction: Option<f64>,
    pub eta_seconds: Option<i64>,
    /// Remote files for a completed cloud job. Its path is the staging destination.
    pub files: Vec<CloudFile>,
}
#[derive(Debug, Clone, serde::Deserialize)]
pub struct CloudFile {
    pub id: u64,
    pub name: String,
    pub size: u64,
}

const SAB: &str = "SABnzbd";
const CLOUD: &str = "TorBox";
pub struct SabnzbdClient {
    cfg: SabnzbdConfig,
    http: Client,
}
impl SabnzbdClient {
    pub fn new(cfg: SabnzbdConfig) -> Result<Self> {
        Ok(Self {
            cfg,
            http: http::client()?,
        })
    }
    async fn request(&self, mode: &str, args: &[(&str, &str)]) -> Result<Value> {
        let mut url = self.cfg.url.url().clone();
        if !url.path().trim_end_matches('/').ends_with("/api") {
            url = self.cfg.url.join(&["api"])
        }
        let req = self
            .http
            .get(url)
            .query(&[
                ("mode", mode),
                ("output", "json"),
                ("apikey", self.cfg.api_key.expose()),
            ])
            .query(args);
        let v: Value = http::json(SAB, req).await?;
        if v["status"] == false || !v["error"].is_null() {
            return Err(Error::refused(SAB, "command failed"));
        }
        Ok(v)
    }
    pub async fn add_url(
        &self,
        url: &str,
        name: &str,
        category: &str,
        priority: Priority,
    ) -> Result<String> {
        let v = self
            .request(
                "addurl",
                &[
                    ("name", url),
                    ("nzbname", name),
                    ("cat", category),
                    ("priority", &(priority as i8).to_string()),
                ],
            )
            .await?;
        v["nzo_ids"][0]
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| Error::unexpected(SAB, "missing job id"))
    }
    async fn slots(&self, mode: &str, owned: &BTreeSet<String>) -> Result<Vec<Transfer>> {
        const PAGE_LIMIT: usize = 500;
        const MAX_SLOTS: usize = 100_000;
        let incomplete = || Error::unexpected(SAB, "incomplete listing");
        let mut transfers = Vec::new();
        let mut seen = BTreeSet::new();
        let mut total = None;
        let mut start: usize = 0;
        loop {
            let v = self
                .request(
                    mode,
                    &[
                        ("start", &start.to_string()),
                        ("limit", &PAGE_LIMIT.to_string()),
                    ],
                )
                .await?;
            let listing = &v[mode];
            let page = listing["slots"]
                .as_array()
                .ok_or_else(|| Error::unexpected(SAB, "missing slots"))?;
            let count = listing_total(mode, listing, page.len()).ok_or_else(incomplete)?;
            if total.is_some_and(|n| n != count)
                || count > MAX_SLOTS
                || start + page.len() > count
                || listing
                    .get("start")
                    .is_some_and(|n| slot_count(n) != Some(start))
                || (page.is_empty() && start < count)
            {
                return Err(incomplete());
            }
            total = Some(count);
            for entry in page {
                let id = sab_id(entry)?;
                if !seen.insert(id.to_owned()) {
                    return Err(incomplete());
                }
                match sab_slot(entry, id) {
                    Ok(slot) => transfers.push(slot),
                    // The row still counts towards coverage. A renamed job can
                    // belong to us by remote id even without its original label.
                    Err(_)
                        if mode == "history"
                            && !owned.contains(id)
                            && sab_name(entry).is_some_and(|name| !name.trim().is_empty())
                            && ["name", "filename"].iter().all(|key| {
                                !entry[key]
                                    .as_str()
                                    .is_some_and(|name| name.trim_start().starts_with("strimi-"))
                            }) => {}
                    Err(e) => return Err(e),
                }
            }
            start += page.len();
            if seen.len() == count {
                return Ok(transfers);
            }
            if start == MAX_SLOTS {
                return Err(incomplete());
            }
        }
    }
    pub async fn queue(&self) -> Result<Vec<Transfer>> {
        self.slots("queue", &BTreeSet::new()).await
    }
    pub async fn history(&self) -> Result<Vec<Transfer>> {
        self.history_for(&BTreeSet::new()).await
    }
    pub async fn history_for(&self, owned: &BTreeSet<String>) -> Result<Vec<Transfer>> {
        self.slots("history", owned).await
    }
    pub async fn delete_job(&self, id: &str, delete_files: bool) -> Result<()> {
        self.delete_from("queue", id, delete_files).await
    }
    pub async fn delete_history(&self, id: &str, delete_files: bool) -> Result<()> {
        self.delete_from("history", id, delete_files).await
    }
    async fn delete_from(&self, mode: &str, id: &str, files: bool) -> Result<()> {
        if id.is_empty() || id.contains(',') || id.eq_ignore_ascii_case("all") {
            return Err(Error::unexpected(SAB, "invalid job id"));
        }
        self.request(
            mode,
            &[
                ("name", "delete"),
                ("value", id),
                ("del_files", if files { "1" } else { "0" }),
            ],
        )
        .await?;
        Ok(())
    }
    pub async fn set_speed_limit_mbps(&self, mbps: u32) -> Result<()> {
        self.request(
            "config",
            &[("name", "speedlimit"), ("value", &format!("{mbps}M"))],
        )
        .await?;
        Ok(())
    }
}
fn number(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|n| n.is_finite())
}
fn slot_count(v: &Value) -> Option<usize> {
    number(v)
        .filter(|n| *n >= 0.0 && n.fract() == 0.0)
        .map(|n| n as usize)
}
// History can report the page length in noofslots. Queue uses it for
// the whole queue, including paused jobs omitted from the active count.
fn listing_total(mode: &str, listing: &Value, page_len: usize) -> Option<usize> {
    if mode == "queue" {
        return slot_count(&listing["noofslots"]);
    }
    let mut declared = None;
    for key in ["total", "noofslots_total"] {
        if let Some(value) = listing.get(key) {
            let n = slot_count(value)?;
            if declared.is_some_and(|previous| previous != n) {
                return None;
            }
            declared = Some(n);
        }
    }
    if let Some(value) = listing.get("noofslots") {
        let n = slot_count(value)?;
        if declared.is_some_and(|total| n != total && n != page_len) {
            return None;
        }
        return declared.or(Some(n));
    }
    declared
}
fn clock_seconds(value: &str) -> Option<i64> {
    let mut parts = value.split(':');
    let mut seconds = 0i64;
    for _ in 0..3 {
        seconds = seconds
            .checked_mul(60)?
            .checked_add(parts.next()?.parse::<i64>().ok()?.max(0))?;
    }
    parts.next().is_none().then_some(seconds)
}
fn sab_id(v: &Value) -> Result<&str> {
    v["nzo_id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| Error::unexpected(SAB, "missing id"))
}
fn sab_name(v: &Value) -> Option<&str> {
    v["filename"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| v["name"].as_str())
}
fn sab_slot(v: &Value, id: &str) -> Result<Transfer> {
    let state = v["status"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| Error::unexpected(SAB, "missing status"))?
        .to_ascii_lowercase();
    let labels = &v["labels"];
    let has = |token: &str| {
        labels
            .as_array()
            .into_iter()
            .flatten()
            .chain(std::iter::once(labels))
            .filter_map(Value::as_str)
            .flat_map(|s| s.split(','))
            .any(|s| s.trim().eq_ignore_ascii_case(token))
    };
    let flag = |value: &Value| value == true || value == 1 || value == "1" || value == "true";
    let encrypted =
        flag(&v["encrypted"]) || state == "encrypted" || has("encrypted") || has("password");
    let incomplete = flag(&v["incomplete"])
        || matches!(state.as_str(), "incomplete" | "not-complete")
        || has("not-complete")
        || has("incomplete");
    let status = if encrypted || incomplete || state == "failed" {
        let reason = if encrypted {
            "encrypted"
        } else if incomplete {
            "incomplete"
        } else {
            "failed"
        };
        TransferStatus::Failed {
            reason: reason.into(),
            encrypted,
            incomplete,
        }
    } else {
        match state.as_str() {
            "downloading" | "fetching" => TransferStatus::Downloading,
            "extracting" | "unpacking" | "verifying" | "repairing" | "moving" | "running" => {
                TransferStatus::Extracting
            }
            "completed" => TransferStatus::Completed {
                path: v["storage"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| Error::unexpected(SAB, "missing storage"))?
                    .into(),
            },
            _ => TransferStatus::Queued,
        }
    };
    Ok(Transfer {
        name: sab_name(v).unwrap_or_default().to_owned(),
        id: id.to_owned(),
        status,
        fraction: number(&v["percentage"]).map(|n| n / 100.0),
        eta_seconds: v["timeleft"].as_str().and_then(clock_seconds),
        files: vec![],
    })
}

pub enum Torrent<'a> {
    Magnet(&'a str),
    Bytes(&'a [u8]),
}
#[derive(Clone)]
pub struct TorBoxClient {
    cfg: DebridConfig,
    http: Client,
    files: Client,
}
impl TorBoxClient {
    pub fn new(cfg: DebridConfig) -> Result<Self> {
        if !cfg.url.is_private() {
            return Err(Error::Config("cloud service requires HTTPS".into()));
        }
        Ok(Self {
            cfg,
            http: http::client()?,
            files: http::download_client()?,
        })
    }
    fn endpoint(&self, action: &str) -> url::Url {
        self.cfg.url.join(&["torrents", action])
    }
    async fn data(&self, req: RequestBuilder) -> Result<Value> {
        let mut v: Value = http::json(CLOUD, req.bearer_auth(self.cfg.api_key.expose())).await?;
        if v["success"] != true {
            if matches!(
                v["error"].as_str(),
                Some("INVALID_MAGNET" | "INVALID_TORRENT" | "INVALID_TORRENT_FILE")
            ) {
                return Err(Error::NotImportable("invalid torrent".into()));
            }
            return Err(Error::refused(CLOUD, "command failed"));
        }
        Ok(v["data"].take())
    }
    pub async fn check_cached(&self, hashes: &[String]) -> Result<BTreeSet<String>> {
        let mut cached = BTreeSet::new();
        for chunk in hashes.chunks(100) {
            let data = self
                .data(
                    self.http
                        .get(self.endpoint("checkcached"))
                        .query(&[("hash", chunk.join(",").as_str()), ("format", "object")]),
                )
                .await?;
            if let Some(map) = data.as_object() {
                cached.extend(map.keys().map(|s| s.to_ascii_lowercase()))
            } else if let Some(rows) = data.as_array() {
                cached.extend(
                    rows.iter()
                        .filter_map(|v| v["hash"].as_str())
                        .map(str::to_ascii_lowercase),
                )
            } else {
                return Err(Error::unexpected(CLOUD, "missing cache entries"));
            }
        }
        Ok(cached)
    }
    pub async fn add_magnet_or_torrent(&self, input: Torrent<'_>, name: &str) -> Result<u64> {
        self.submit(input, name, false).await
    }
    pub(crate) async fn submit(&self, input: Torrent<'_>, name: &str, cached: bool) -> Result<u64> {
        let mut form = Form::new().text("name", name.to_owned());
        if cached {
            form = form.text("add_only_if_cached", "true");
        }
        let form = match input {
            Torrent::Magnet(m) if m.starts_with("magnet:") => form.text("magnet", m.to_owned()),
            Torrent::Bytes(bytes) if !bytes.is_empty() => form.part(
                "file",
                Part::bytes(bytes.to_vec()).file_name("release.torrent"),
            ),
            _ => return Err(Error::NotImportable("invalid torrent".into())),
        };
        let data = self
            .data(
                self.http
                    .post(self.endpoint("createtorrent"))
                    .multipart(form),
            )
            .await?;
        data["torrent_id"]
            .as_u64()
            .ok_or_else(|| Error::unexpected(CLOUD, "missing transfer id"))
    }
    pub async fn list_transfers(&self) -> Result<Vec<Transfer>> {
        // A full page alone cannot prove that a transfer is missing.
        let mut rows = Vec::new();
        let mut ids = BTreeSet::new();
        loop {
            let data = self
                .data(self.http.get(self.endpoint("mylist")).query(&[
                    ("bypass_cache", "true"),
                    ("limit", "100"),
                    ("offset", &rows.len().to_string()),
                ]))
                .await?;
            let page = data
                .as_array()
                .ok_or_else(|| Error::unexpected(CLOUD, "missing list"))?;
            if rows.len() >= 10_000 || page.iter().any(|v| !ids.insert(v["id"].as_u64())) {
                return Err(Error::unexpected(CLOUD, "incomplete transfer listing"));
            }
            rows.extend(page.iter().cloned());
            if page.len() < 100 {
                break;
            }
        }
        rows.iter()
            .map(|v| {
                let id = v["id"]
                    .as_u64()
                    .ok_or_else(|| Error::unexpected(CLOUD, "missing id"))?
                    .to_string();
                let state = v["download_state"]
                    .as_str()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let mut files = vec![];
                let status = if matches!(
                    state.as_str(),
                    "error" | "failed" | "dead" | "stalled (no seeds)" | "missingfiles"
                ) {
                    TransferStatus::Failed {
                        reason: "transfer failed".into(),
                        encrypted: false,
                        incomplete: true,
                    }
                } else if v["download_finished"] == true && v["download_present"] != false {
                    files = serde_json::from_value(v["files"].clone())
                        .map_err(|_| Error::unexpected(CLOUD, "missing files"))?;
                    TransferStatus::Completed {
                        path: self.cfg.download_dir.join(&id),
                    }
                } else if state == "downloading" {
                    TransferStatus::Downloading
                } else {
                    TransferStatus::Queued
                };
                Ok(Transfer {
                    name: v["name"].as_str().unwrap_or_default().to_owned(),
                    id,
                    status,
                    files,
                    fraction: number(&v["progress"]),
                    eta_seconds: v["eta"].as_i64(),
                })
            })
            .collect()
    }
    pub async fn request_download_link(&self, torrent_id: u64, file_id: u64) -> Result<Link> {
        let data = self
            .data(self.http.get(self.endpoint("requestdl")).query(&[
                ("token", self.cfg.api_key.expose()),
                ("torrent_id", &torrent_id.to_string()),
                ("file_id", &file_id.to_string()),
            ]))
            .await?;
        let s = data
            .as_str()
            .ok_or_else(|| Error::unexpected(CLOUD, "missing link"))?;
        self.check_url(s)?;
        Ok(Link::new(s))
    }
    fn check_url(&self, s: &str) -> Result<()> {
        let url: ServiceUrl = s.parse()?;
        if url.url().scheme() == "https"
            || (self.cfg.url.url().scheme() == "http"
                && self.cfg.url.url().origin() == url.url().origin())
        {
            Ok(())
        } else {
            Err(Error::refused(CLOUD, "download requires HTTPS"))
        }
    }
    /// Write to a private file on the same volume. Dropping it on cancellation
    /// removes incomplete bytes. Do not forward API headers to the file host.
    pub async fn download_file_to(&self, url: &Link, dest: &Path) -> Result<u64> {
        self.download_bounded(url, dest, 100 * GIB, None).await
    }
    pub(crate) async fn download_bounded(
        &self,
        url: &Link,
        dest: &Path,
        limit: u64,
        expected: Option<u64>,
    ) -> Result<u64> {
        self.check_url(url.expose())?;
        let mut response = http::send(CLOUD, self.files.get(url.expose())).await?;
        if response
            .content_length()
            .is_some_and(|n| n > limit || expected.is_some_and(|size| size != n))
        {
            return Err(Error::NotImportable("invalid download length".into()));
        }
        let parent = dest
            .parent()
            .ok_or_else(|| Error::UnsafePath("no parent".into()))?;
        if !parent.starts_with(&self.cfg.download_dir)
            || parent.canonicalize()? != parent
            || self.cfg.download_dir.canonicalize()? != self.cfg.download_dir
        {
            return Err(Error::UnsafePath("outside download directory".into()));
        }
        let (file, tmp) = tempfile::NamedTempFile::new_in(parent)?.into_parts();
        let mut file = tokio::fs::File::from_std(file);
        let mut count = 0;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| Error::unreachable(CLOUD, e))?
        {
            if chunk.len() as u64 > limit - count {
                return Err(Error::NotImportable("download exceeds reservation".into()));
            }
            count += chunk.len() as u64;
            file.write_all(&chunk).await?;
        }
        if count == 0 || expected.is_some_and(|size| size != count) {
            return Err(Error::unexpected(CLOUD, "empty download"));
        }
        file.flush().await?;
        file.sync_all().await?;
        tmp.persist_noclobber(dest).map_err(|e| e.error)?;
        Ok(count)
    }
    pub async fn delete_transfer(&self, id: u64) -> Result<()> {
        self.data(
            self.http
                .post(self.endpoint("controltorrent"))
                .json(&json!({"torrent_id":id,"operation":"delete"})),
        )
        .await?;
        Ok(())
    }
}

#[test]
fn sab_diagnostics_never_decide_transfer_state() {
    for status in [
        "Downloading",
        "Queued",
        "Paused",
        "Grabbing",
        "Fetching",
        "Propagating",
        "Verifying",
        "Repairing",
        "Extracting",
        "Moving",
        "Running",
        "Completed",
        "Failed",
    ] {
        let expected = match status {
            "Downloading" | "Fetching" => TransferStatus::Downloading,
            "Verifying" | "Repairing" | "Extracting" | "Moving" | "Running" => {
                TransferStatus::Extracting
            }
            "Completed" => TransferStatus::Completed {
                path: "file".into(),
            },
            "Failed" => TransferStatus::Failed {
                reason: "failed".into(),
                encrypted: false,
                incomplete: false,
            },
            _ => TransferStatus::Queued,
        };
        for message in [
            "",
            "Abgebrochen",
            "Aborted, cannot be completed was the old warning. Retry succeeded",
            "Aborted, cannot be completed",
            "Not encrypted",
            "https://sabnzbd.org/not-complete",
        ] {
            let row = json!({"status":status, "storage":"file", "incomplete":false, "fail_message":message});
            assert_eq!(
                sab_slot(&row, "a").unwrap().status,
                expected,
                "{status}: {message}"
            );
        }
    }
    for flag in [json!(true), json!(1), json!("1"), json!("true")] {
        for key in ["incomplete", "encrypted"] {
            let row = json!({"status":"Downloading", (key):flag});
            assert_eq!(
                sab_slot(&row, "a").unwrap().status,
                TransferStatus::Failed {
                    reason: key.into(),
                    encrypted: key == "encrypted",
                    incomplete: key == "incomplete"
                }
            );
        }
    }
}

#[test]
fn only_structured_labels_are_terminal() {
    for (label, failed) in [
        ("ENCRYPTED", true),
        ("not-complete", true),
        ("unencrypted", false),
        ("password-free", false),
        ("not encrypted", false),
    ] {
        let slot=sab_slot(&json!({"nzo_id":"a","status":"Completed","storage":"file","labels":[label],"fail_message":"check password"}), "a").unwrap();
        assert_eq!(matches!(slot.status, TransferStatus::Failed { .. }), failed);
    }
}

#[tokio::test]
async fn streaming_limit_rejects_chunked_overrun_without_publishing() {
    use tokio::io::AsyncReadExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 1024];
        assert!(socket.read(&mut request).await.unwrap() > 0);
        // Deliberately omit the terminator. The byte limit must fire before EOF.
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\ntest\r\n4\r\nmore\r\n",
            )
            .await
            .unwrap();
        let _ = socket.read(&mut request).await;
    });
    let dir = tempfile::tempdir().unwrap();
    let cfg = DebridConfig {
        url: url.parse().unwrap(),
        api_key: crate::types::Secret::default(),
        provider: crate::config::DebridProvider::TorBox,
        download_dir: dir.path().into(),
    };
    let client = TorBoxClient::new(cfg).unwrap();
    let dest = dir.path().join("video");
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        client.download_bounded(&Link::new(url), &dest, 5, Some(5)),
    )
    .await
    .unwrap();
    assert!(matches!(result, Err(Error::NotImportable(_))));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    server.abort();
}

#[cfg(test)]
mod sab_tests {
    use super::*;
    use axum::{Router, http::Uri};

    async fn client(page: fn(&str, usize) -> Value) -> SabnzbdClient {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cfg = serde_json::from_value(json!({
            "url":format!("http://{}", listener.local_addr().unwrap()),
            "api_key":"test", "complete_dir":"/done"
        }))
        .unwrap();
        let app = Router::new().fallback(move |uri: Uri| async move {
            let q = url::form_urlencoded::parse(uri.query().unwrap().as_bytes())
                .into_owned()
                .collect::<std::collections::BTreeMap<_, _>>();
            assert_eq!(q["limit"], "500");
            let mode = &q["mode"];
            json!({(mode):page(mode, q["start"].parse().unwrap())}).to_string()
        });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        SabnzbdClient::new(cfg).unwrap()
    }

    #[tokio::test]
    async fn unstable_or_unverifiable_listing_cannot_prove_absence() {
        for sab in [
            client(|_,start| match start {
                0 => json!({"noofslots":4,"slots":[{"nzo_id":"a","status":"Queued"},{"nzo_id":"b","status":"Queued"}]}),
                _ => json!({"noofslots":5,"slots":[{"nzo_id":"b","status":"Queued"},{"nzo_id":"c","status":"Queued"}]}),
            }).await,
            client(|_,_| json!({"noofslots":1.5,"slots":[]})).await,
            client(|_,_| json!({"slots":[]})).await,
            client(|_,_| json!({"noofslots":2,"slots":[{"nzo_id":"a","status":"Queued"},{"nzo_id":"a","status":"Queued"}]})).await,
        ] {
            assert!(sab.history().await.is_err());
        }
    }

    #[tokio::test]
    async fn history_totals_must_agree_with_each_other_and_the_page() {
        let sab = client(|_, start| json!({"noofslots":1,"noofslots_total":"2","slots":[{"nzo_id":start.to_string(),"status":"Failed"}]})).await;
        assert_eq!(sab.history().await.unwrap().len(), 2);
        for listing in [
            json!({"noofslots":10,"total":20,"noofslots_total":21}),
            json!({"noofslots":20,"total":10}),
            json!({"noofslots":10,"total":"bad"}),
            json!({"noofslots":9,"total":20}),
        ] {
            assert_eq!(listing_total("history", &listing, 10), None);
        }
    }

    #[tokio::test]
    async fn paused_jobs_count_even_when_the_active_queue_is_smaller() {
        let sab = client(|_,start| json!({"noofslots":"2","noofslots_total":1,"slots":[{"nzo_id":start.to_string(),"status":"Paused"}]})).await;
        assert_eq!(sab.queue().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn premature_end_repeated_pages_and_excessive_totals_are_incomplete() {
        for sab in [
            client(|_, start| match start {
                0 => json!({"noofslots":2,"slots":[{"nzo_id":"a","status":"Queued"}]}),
                _ => json!({"slots":[]}),
            })
            .await,
            client(|_, _| json!({"noofslots":2,"slots":[{"nzo_id":"a","status":"Queued"}]})).await,
            client(|_, start| {
                assert_eq!(start, 0);
                json!({"noofslots":100001,"slots":[{"nzo_id":"a","status":"Queued"}]})
            })
            .await,
        ] {
            assert!(
                matches!(sab.history().await, Err(Error::Unexpected { service: SAB, detail }) if detail == "incomplete listing")
            );
        }
    }
}
