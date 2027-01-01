//! A single long-lived writer. Only its immutable snapshots reach page reads.
mod library;
pub(crate) use library::tagged;
mod metadata;
mod snapshot;
use crate::{
    app::App,
    catalog::Catalog,
    config::Config,
    db,
    error::{Error, Result},
    media::Title,
    requests::{self, Board},
    upstream::Upstream,
    util::now,
};
use axum::http::StatusCode;
use library::ServerLibrary;
use metadata::ServerMetadata;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use snapshot::Snapshot;
use std::{
    fs::{self, File},
    path::Path,
    sync::{Arc, Weak},
    time::Duration,
};
use strimi_acquire::{AcquireConfig, AcquireEngine, engine::TickReport, types::MediaType};
use tokio::sync::{mpsc, oneshot, watch};

type Engine = AcquireEngine<ServerMetadata, ServerLibrary>;
enum Command {
    RequestMovie(i64, String),
    RequestTv(i64, Vec<u32>, String),
    Retry(Title),
    Cancel(Title),
    RemoveTitle(Title, Vec<std::path::PathBuf>),
    ReplaceCopy(Title, u32, u32),
    PinKeep(Title),
    UnpinKeep(Title),
    TickNow,
    RetentionPlan,
    RetentionRun(bool),
}
type Message = (Command, oneshot::Sender<Result<Value>>);
#[derive(Clone)]
pub struct AcquireHandle {
    tx: mpsc::Sender<Message>,
    snapshots: watch::Receiver<Snapshot>,
}
pub(crate) struct Worker {
    _lock: File,
    engine: Engine,
    library: ServerLibrary,
    cfg: AcquireConfig,
    rx: mpsc::Receiver<Message>,
    snapshots: watch::Sender<Snapshot>,
    last_tick: Value,
    last_success: Option<i64>,
    failures: u64,
    plan: Value,
}
fn stopped() -> Error {
    Error::Internal("acquisition worker unavailable".into())
}
fn internal(e: impl std::fmt::Display) -> Error {
    Error::Internal(e.to_string())
}
fn kind(title: Title) -> MediaType {
    if title.is_movie() {
        MediaType::Movie
    } else {
        MediaType::Tv
    }
}
fn allowed(cfg: &AcquireConfig, execute: bool) -> Result<()> {
    if execute && !cfg.retention.execute {
        return Err(Error::new(
            StatusCode::FORBIDDEN,
            "dry_run_only",
            "Deleting files is turned off.",
        ));
    }
    Ok(())
}
fn diagnostic(error: &strimi_acquire::Error) -> String {
    use strimi_acquire::Error as AcquireError;
    // The service adapters strip request URLs and never quote response bodies.
    // Local paths and database errors can include untrusted text.
    match error {
        AcquireError::UnsafePath(_) => "unsafe path".into(),
        AcquireError::Database(e) => format!("database error: {:?}", e.sqlite_error_code()),
        AcquireError::Io(e) => format!("files: {}", e.kind()),
        AcquireError::Config(_) => "invalid acquisition configuration".into(),
        _ => error.to_string(),
    }
}
fn report(r: &TickReport) -> Value {
    let mut errors = Vec::new();
    for (index, error) in r.errors.iter().enumerate() {
        let message = diagnostic(error);
        eprintln!("acquisition error: {message}");
        if r.errors.len() - index <= 10 {
            errors.push(message);
        }
    }
    json!({
        "wake":r.wake,"submitted":r.submitted,"failed":r.failed,"imported":r.imported,"upgraded":r.upgraded,
        "prefetched":r.prefetched,"freedBytes":r.freed_bytes,
        "budgetExhausted":r.feeds.budget_exhausted,
        "errors":r.errors.len(),"lastErrors":errors
    })
}
fn retain_stall_errors(status: &mut Value, previous: &Value) {
    if status["stalledJobs"].as_u64().is_some_and(|n| n > 0)
        && status["lastTick"]["errors"] == 0
        && let Some(errors) = previous["lastTick"]["lastErrors"].as_array()
    {
        status["lastTick"]["lastErrors"] = json!(errors);
    }
}
fn plan(r: &TickReport) -> Value {
    r.retention
        .clone()
        .unwrap_or_else(|| json!({"complete":false,"evictions":[],"prefetch":[],"freedBytes":0}))
}
impl Worker {
    pub(crate) fn open(
        dir: &Path,
        db: db::Db,
        playback: Arc<tokio::sync::RwLock<()>>,
        cfg: &AcquireConfig,
        catalog: Option<Catalog>,
        upstream: Option<Upstream>,
    ) -> Result<(Self, AcquireHandle)> {
        db::prepare_data_dir(dir).map_err(internal)?;
        let path = dir.join("acquire.db");
        db::create_private_file(&path).map_err(internal)?;
        let lock = File::open(&path).map_err(internal)?;
        lock.try_lock().map_err(|_| {
            Error::Internal("acquisition already running. Use the private admin routes.".into())
        })?;
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        let metadata = ServerMetadata::new(catalog);
        let library = ServerLibrary {
            upstream: upstream.map(Arc::new),
            db,
            playback,
            roots: cfg.roots.clone(),
            metadata: metadata.clone(),
            refresh_pending: Default::default(),
            unmatched_count: Default::default(),
        };
        let engine =
            AcquireEngine::new(conn, cfg.clone(), metadata, library.clone()).map_err(internal)?;
        // Record provenance while the import manifest is still available.
        // Completed jobs discard their manifest during staging cleanup.
        engine.connection().execute_batch("
          CREATE TABLE IF NOT EXISTS server_file_releases(path TEXT PRIMARY KEY,guid TEXT NOT NULL);
          CREATE TRIGGER IF NOT EXISTS server_completed_release AFTER UPDATE OF status ON acquire_transfers
          WHEN NEW.status='completed' BEGIN
            INSERT OR REPLACE INTO server_file_releases
            SELECT json_extract(f.value,'$.path'),NEW.release_guid FROM acquire_imports i,
              json_each(i.manifest,'$.result.files') f WHERE i.job=NEW.id
              AND EXISTS (SELECT 1 FROM acquire_files a WHERE a.path=json_extract(f.value,'$.path')
                AND a.media_type=NEW.media_type AND a.tmdb_id=NEW.tmdb_id);
          END;
          CREATE TRIGGER IF NOT EXISTS server_release_removed AFTER DELETE ON acquire_files BEGIN
            DELETE FROM server_file_releases WHERE path=OLD.path;
          END;")?;
        let (tx, rx) = mpsc::channel(64);
        let mut initial = Snapshot::read(engine.connection(), cfg, None)?;
        let last_success = initial.status["lastSuccessAt"].as_i64();
        let failures = initial.status["consecutiveFailures"].as_u64().unwrap_or(0);
        initial.status["ok"] = json!(false);
        let (snapshots, read) = watch::channel(initial);
        Ok((
            Self {
                _lock: lock,
                engine,
                library,
                cfg: cfg.clone(),
                rx,
                snapshots,
                last_tick: Value::Null,
                last_success,
                failures,
                plan: Value::Null,
            },
            AcquireHandle {
                tx,
                snapshots: read,
            },
        ))
    }
    pub(crate) fn start(self, app: Weak<App>) -> Result<()> {
        // The connection can move to its own thread but cannot be shared
        // between executor threads across await points.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(internal)?;
        std::thread::Builder::new()
            .name("acquisition".into())
            .spawn(move || runtime.block_on(self.run(app)))
            .map_err(internal)?;
        Ok(())
    }
    fn publish(&mut self, tick: bool) -> Result<()> {
        let mut snapshot = Snapshot::read(
            self.engine.connection(),
            &self.cfg,
            Some((self.engine.feed_health(), &self.last_tick, &self.plan)),
        )?;
        retain_stall_errors(&mut snapshot.status, &self.snapshots.borrow().status);
        let ok = snapshot.status["stalledJobs"] == 0 && self.last_tick["errors"] == 0;
        if tick {
            if ok {
                self.last_success = Some(now());
                self.failures = 0;
            } else {
                self.failures = self.failures.saturating_add(1);
            }
        }
        snapshot.status["ok"] = json!(ok && self.failures == 0);
        snapshot.status["lastSuccessAt"] = json!(self.last_success);
        snapshot.status["consecutiveFailures"] = json!(self.failures);
        snapshot.status["unmatchedFiles"] = json!(
            self.library
                .unmatched_count
                .load(std::sync::atomic::Ordering::Acquire)
        );
        snapshot.persist_health(self.engine.connection())?;
        self.snapshots.send_replace(snapshot);
        Ok(())
    }
    async fn run(mut self, app: Weak<App>) {
        let mut due = tokio::time::Instant::now();
        loop {
            if self.rx.is_closed() {
                break;
            }
            let message = if due <= tokio::time::Instant::now() {
                None
            } else {
                tokio::select! {
                    _ = tokio::time::sleep_until(due) => None,
                    message = self.rx.recv() => match message {
                        Some(message) => Some(message),
                        None => break,
                    },
                }
            };
            let (cmd, reply) = match message {
                Some((cmd, reply)) => (cmd, Some(reply)),
                None => (Command::TickNow, None),
            };
            let wake = matches!(
                cmd,
                Command::RequestMovie(..)
                    | Command::RequestTv(..)
                    | Command::Retry(_)
                    | Command::Cancel(_)
                    | Command::RemoveTitle(..)
                    | Command::ReplaceCopy(..)
            );
            let tick = matches!(cmd, Command::TickNow);
            let mut answer = self.apply(cmd).await;
            let mut tell_arrivals = None;
            if self
                .library
                .refresh_pending
                .load(std::sync::atomic::Ordering::Acquire)
            {
                let refreshed = self.library.flush().await;
                if let Some(app) = app.upgrade() {
                    app.caches.shelves.clear();
                    if matches!(refreshed, Ok(true))
                        && tick
                        && self.last_tick["imported"].as_u64().is_some_and(|n| n > 0)
                    {
                        tell_arrivals = Some(app);
                    }
                }
                if refreshed.is_err() {
                    let message = "Jellyfin library refresh failed";
                    eprintln!("acquisition error: {message}");
                    self.last_tick["errors"] =
                        json!(self.last_tick["errors"].as_u64().unwrap_or(0) + 1);
                    if let Some(errors) = self.last_tick["lastErrors"].as_array_mut() {
                        errors.push(json!(message));
                        if errors.len() > 10 {
                            errors.remove(0);
                        }
                    }
                    if tick && answer.is_ok() {
                        answer = Ok(self.last_tick.clone());
                    }
                }
            }
            if let Err(error) = self.publish(tick) {
                eprintln!("acquisition error: snapshot failed");
                answer = Err(error);
            } else if let Some(app) = tell_arrivals {
                tokio::spawn(async move {
                    if requests::tell_arrivals(&app).await.is_err() {
                        eprintln!("arrival check failed")
                    }
                });
            }
            if tick {
                due = if answer.is_ok() && self.last_tick["wake"] == true {
                    tokio::time::Instant::now()
                } else {
                    self.deadline()
                };
            } else if wake && answer.is_ok() {
                due = tokio::time::Instant::now();
            }
            if let Some(reply) = reply {
                let _ = reply.send(answer);
            } else if answer.is_err() {
                eprintln!("acquisition tick failed")
            }
        }
    }
    fn deadline(&self) -> tokio::time::Instant {
        let interval = if self.snapshots.borrow().busy { 15 } else { 60 };
        let release = self
            .engine
            .connection()
            .query_row(
                "SELECT min(hold_started_at) FROM acquire_transfers WHERE status='holding' AND upgrade=0",
                [],
                |r| r.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten();
        let delay = release.map_or(interval, |at| (at + 900 - now()).clamp(1, interval));
        tokio::time::Instant::now() + Duration::from_secs(delay as u64)
    }
    async fn apply(&mut self, cmd: Command) -> Result<Value> {
        match cmd {
            Command::RequestMovie(id, by) => {
                self.engine.request_movie(id, &by).await.map_err(internal)?
            }
            Command::RequestTv(id, seasons, by) => self
                .engine
                .request_tv(id, &seasons, &by)
                .await
                .map_err(internal)?,
            Command::Retry(t) => {
                self.engine
                    .retry(kind(t), t.tmdb_id)
                    .map_err(|err| match err {
                        strimi_acquire::Error::NotFound(_) => requests::NOT_ASKED,
                        other => internal(other),
                    })?
            }
            Command::Cancel(t) => {
                let files = library::scan_files(
                    &self.cfg.roots,
                    Some((kind(t), t.tmdb_id)),
                    library::Scan::Videos,
                )
                .map_err(internal)?;
                let db = self.engine.connection();
                let cancelled = if t.is_movie() {
                    let exists: bool = db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM acquire_files WHERE media_type='movie' AND tmdb_id=?)",
                        [t.tmdb_id], |r| r.get(0),
                    )?;
                    if exists || !files.is_empty() {
                        return Err(requests::ALREADY_HERE);
                    }
                    self.engine.cancel(kind(t), t.tmdb_id)
                } else {
                    // A new import in the middle of publication must finish indexing.
                    let publishing: bool = db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM acquire_imports i JOIN acquire_transfers t ON i.job=t.id
                         WHERE t.media_type='tv' AND t.tmdb_id=? AND t.status='verifying')",
                        [t.tmdb_id], |r| r.get(0),
                    )?;
                    if publishing {
                        return Err(requests::ALREADY_HERE);
                    }
                    let occupied = files.values().map(|((_, _, sn), _)| *sn).collect();
                    self.engine.cancel_refill(t.tmdb_id, &occupied)
                };
                // The order may have disappeared since the request snapshot.
                match cancelled {
                    Ok(()) => {}
                    Err(strimi_acquire::Error::NotFound(_)) if files.is_empty() => {}
                    Err(strimi_acquire::Error::NotFound(_)) => return Err(requests::ALREADY_HERE),
                    Err(other) => return Err(internal(other)),
                }
            }
            Command::RemoveTitle(t, paths) => return self.remove(t, paths),
            Command::ReplaceCopy(t, sn, ep) => self.replace_copy(t, sn, ep)?,
            Command::PinKeep(t) | Command::UnpinKeep(t) => {
                let db = self.engine.connection();
                if matches!(cmd, Command::PinKeep(_)) {
                    db.execute(
                        "INSERT OR REPLACE INTO acquire_keep VALUES(?,?,'owner',?)",
                        params![t.media_type.as_str(), t.tmdb_id, now()],
                    )?;
                } else {
                    db.execute(
                        "DELETE FROM acquire_keep WHERE media_type=? AND tmdb_id=?",
                        params![t.media_type.as_str(), t.tmdb_id],
                    )?;
                }
                self.plan = Value::Null;
            }
            Command::TickNow => {
                let r = match self.engine.tick().await {
                    Ok(r) => r,
                    Err(error) => {
                        self.last_tick = report(&TickReport {
                            errors: vec![error],
                            ..Default::default()
                        });
                        return Err(Error::Internal("acquisition tick failed".into()));
                    }
                };
                self.last_tick = report(&r);
                self.plan = plan(&r);
                return Ok(self.last_tick.clone());
            }
            Command::RetentionPlan | Command::RetentionRun(_) => {
                let execute = matches!(cmd, Command::RetentionRun(true));
                allowed(&self.cfg, execute)?;
                let r = self.engine.retention(execute).await.map_err(internal)?;
                self.plan = plan(&r);
                return Ok(self.plan.clone());
            }
        }
        Ok(json!({"ok":true}))
    }
    fn replace_copy(&mut self, title: Title, sn: u32, ep: u32) -> Result<()> {
        use crate::removal::NO_COPY;
        use rusqlite::OptionalExtension;
        let k = kind(title);
        let id = title.tmdb_id;
        let files = library::scan_files(&self.cfg.roots, Some((k, id)), library::Scan::Imported)
            .map_err(internal)?;
        let db = self.engine.connection().unchecked_transaction()?;
        let (path, size): (String, i64) = db
            .query_row(
                "SELECT path,size_bytes FROM acquire_files WHERE media_type=?1 AND tmdb_id=?2
             AND season_number=?3 AND episode_number=?4",
                params![k.as_str(), id, sn, ep],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(NO_COPY)?;
        let target = Path::new(&path);
        let (key, file) = files.get(target).ok_or(NO_COPY)?;
        if *key != (k, id, sn)
            || !strimi_acquire::parser::VIDEO_EXTENSIONS
                .contains(&target.extension().and_then(|s| s.to_str()).unwrap_or(""))
            || Some(target.metadata().map_err(internal)?.len()) != u64::try_from(size).ok()
            || !title.is_movie()
                && !target
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.ends_with(&format!(" - S{sn:02}E{ep:02}")))
            || db.query_row(
                "SELECT count(*) FROM acquire_files WHERE path=?1",
                [&path],
                |r| r.get::<_, i64>(0),
            )? != 1
        {
            return Err(NO_COPY);
        }
        // Old libraries predate the manifest receipt. Only use an unambiguous
        // completed transfer for the exact movie or episode in that case.
        let guid: Option<String> = db
            .query_row(
                "SELECT guid FROM server_file_releases WHERE path=?1",
                [&path],
                |r| r.get(0),
            )
            .optional()?;
        let guid=match guid {
            Some(g)=>g,
            None=>db.query_row("SELECT min(release_guid) FROM acquire_transfers
                WHERE media_type=?1 AND tmdb_id=?2 AND season_number=?3 AND status='completed'
                  AND (?3=0 OR episode_number=?4 OR EXISTS(SELECT 1 FROM json_each(episodes) WHERE value=?4))
                  HAVING count(DISTINCT release_guid)=1",params![k.as_str(),id,sn,ep],|r|r.get(0)).optional()?.ok_or(NO_COPY)?
        };
        if guid.is_empty() {
            return Err(NO_COPY);
        }
        db.execute(
            "INSERT OR REPLACE INTO acquire_blocklist VALUES(?,?,?,'bad copy',?)",
            params![guid, k.as_str(), id, now()],
        )?;
        db.execute("DELETE FROM acquire_files WHERE path=?", [&path])?;
        db.execute("DELETE FROM acquire_subtitles WHERE path=?", [&path])?;
        if db.execute(
            "UPDATE acquire_titles SET status='pending',next_search=0,next_check_at=0,updated_at=?
            WHERE media_type=? AND tmdb_id=?",
            params![now(), k.as_str(), id],
        )? != 1
        {
            return Err(NO_COPY);
        }
        if !title.is_movie() && db.execute("UPDATE acquire_seasons SET status='pending',next_search=0,next_check_at=0,
            active_job_id=NULL,updated_at=?1,ready_episodes=(SELECT count(*) FROM acquire_files WHERE media_type='tv'
                AND tmdb_id=?2 AND season_number=?3) WHERE tmdb_id=?2 AND season_number=?3",params![now(),id,sn])?!=1 {
            return Err(NO_COPY);
        }
        if !title.is_movie() {
            db.execute(
                "DELETE FROM acquire_meta WHERE key IN (?1,?2) OR key GLOB ?3",
                params![
                    format!("evicted:{id}:{sn}"),
                    format!("prefetch:{id}:{sn}"),
                    format!("miss:{id}:{sn}:*"),
                ],
            )?;
        }
        db.execute(
            "DELETE FROM acquire_evictions WHERE kind=?1 AND title=?2 AND season=?3",
            params![k.as_str(), id, sn],
        )?;
        if target.canonicalize().map_err(internal)? != target
            || &strimi_acquire::retention::MediaFile::inspect(target.to_owned())
                .map_err(internal)?
                != file
        {
            return Err(NO_COPY);
        }
        // Keep the original inode recoverable until the blocklist and pending
        // request have committed. A failed transaction must not lose the copy.
        let held = target.with_file_name(format!(".replacing-{}", crate::util::random_id()));
        fs::rename(target, &held).map_err(internal)?;
        if let Err(error) = db.commit() {
            fs::rename(&held, target).map_err(internal)?;
            return Err(error.into());
        }
        fs::remove_file(held).map_err(internal)?;
        self.library
            .refresh_pending
            .store(true, std::sync::atomic::Ordering::Release);
        self.plan = Value::Null;
        Ok(())
    }

    fn remove(&mut self, t: Title, indexed: Vec<std::path::PathBuf>) -> Result<Value> {
        let k = kind(t);
        let id = t.tmdb_id;
        let files =
            library::removal_inventory(self.engine.connection(), &self.cfg.roots, k, id, indexed)?;
        let known: bool = self.engine.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM acquire_titles WHERE media_type=? AND tmdb_id=?)",
            params![k.as_str(), id],
            |r| r.get(0),
        )?;
        if !known && files.is_empty() {
            return Ok(json!(false));
        }
        if known {
            self.engine.remove_title(k, id).map_err(internal)?;
        }
        let base = library::root(&self.cfg.roots, k);
        for (path, (_, file)) in files {
            if path.canonicalize().map_err(internal)? != path
                || !path.starts_with(base)
                || strimi_acquire::retention::MediaFile::inspect(&path).map_err(internal)? != file
            {
                return Err(Error::Internal("library file changed".into()));
            }
            fs::remove_file(&path).map_err(internal)?;
            for dir in path.ancestors().skip(1) {
                if dir == base || fs::remove_dir(dir).is_err() {
                    break;
                }
            }
        }
        let tx = self.engine.connection().unchecked_transaction()?;
        for table in ["acquire_files", "acquire_titles", "acquire_keep"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE media_type=? AND tmdb_id=?"),
                params![k.as_str(), id],
            )?;
        }
        if !t.is_movie() {
            tx.execute("DELETE FROM acquire_seasons WHERE tmdb_id=?", [id])?;
        }
        tx.commit()?;
        self.library
            .refresh_pending
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(json!(true))
    }
}
impl AcquireHandle {
    async fn call(&self, cmd: Command) -> Result<Value> {
        let (tx, rx) = oneshot::channel();
        self.tx.send((cmd, tx)).await.map_err(|_| stopped())?;
        rx.await.map_err(|_| stopped())?
    }
    pub(crate) fn alive(&self) -> bool {
        !self.tx.is_closed()
    }
    pub fn status_snapshot(&self) -> Value {
        let mut status = self.snapshots.borrow().status.clone();
        if !self.alive() {
            status["ok"] = json!(false);
        }
        status
    }
    pub fn board_state(&self) -> Arc<Board> {
        self.snapshots.borrow().board.clone()
    }
    pub async fn request_movie(&self, id: i64, by: &str) -> Result<Value> {
        self.call(Command::RequestMovie(id, by.into())).await
    }
    pub async fn request_tv(&self, id: i64, seasons: Vec<u32>, by: &str) -> Result<Value> {
        self.call(Command::RequestTv(id, seasons, by.into())).await
    }
    pub async fn retry(&self, t: Title) -> Result<Value> {
        self.call(Command::Retry(t)).await
    }
    pub async fn cancel(&self, t: Title) -> Result<Value> {
        self.call(Command::Cancel(t)).await
    }
    pub async fn replace_copy(&self, t: Title, sn: u32, ep: u32) -> Result<()> {
        self.call(Command::ReplaceCopy(t, sn, ep)).await.map(drop)
    }
    pub(crate) async fn remove(&self, t: Title, indexed: Vec<std::path::PathBuf>) -> Result<bool> {
        Ok(self.call(Command::RemoveTitle(t, indexed)).await? == true)
    }
    pub async fn tick(&self) -> Result<Value> {
        self.call(Command::TickNow).await
    }
    pub async fn retention(&self, execute: Option<bool>) -> Result<Value> {
        self.call(execute.map_or(Command::RetentionPlan, Command::RetentionRun))
            .await
    }
    pub async fn keep(&self, t: Title, pin: bool) -> Result<Value> {
        self.call(if pin {
            Command::PinKeep(t)
        } else {
            Command::UnpinKeep(t)
        })
        .await
    }
}
/// Only GET adapters are used here. No application, worker, database or media
/// directories are opened. Check names are fixed, never taken from configuration.
pub async fn probe(config: Config) -> Value {
    use strimi_acquire::{
        feeds::FeedSet,
        transfers::{SabnzbdClient, TorBoxClient},
        types::system_clock,
    };
    fn http(status: u16) -> String {
        match status {
            401 | 403 => "auth_failed".into(),
            _ => format!("http_{status}"),
        }
    }
    fn service(error: strimi_acquire::Error) -> String {
        use strimi_acquire::Error::*;
        match error {
            Status { status, .. } => http(status),
            Unreachable { detail, .. } if detail == "timeout" => "timeout".into(),
            Unreachable { .. } => "connect_failed".into(),
            Refused { .. } => "request_refused".into(),
            Unexpected { detail, .. }
                if matches!(
                    detail.as_str(),
                    "incomplete listing" | "incomplete transfer listing"
                ) =>
            {
                "incomplete_listing".into()
            }
            _ => "invalid_response".into(),
        }
    }
    fn upstream(error: Error) -> String {
        match error {
            Error::Http(code) => http(code.as_u16()),
            Error::Timeout => "timeout".into(),
            Error::Connect => "connect_failed".into(),
            Error::Upstream(_) => "incomplete_listing".into(),
            _ => "invalid_response".into(),
        }
    }
    let native = config.acquire.is_some();
    let mut checks = vec![];
    let mut record = |name: &str, result: Result<(), String>| {
        let mut check = json!({"name":name,"ok":result.is_ok()});
        if let Err(reason) = result {
            eprintln!("probe failed: {name}: {reason}");
            check["reason"] = json!(reason);
        }
        checks.push(check);
    };
    if let Some(cfg) = config.acquire {
        // SABnzbd actions are GETs too. Never inherit commands from a base URL.
        let has_query = |url: &strimi_acquire::types::ServiceUrl| url.url().query().is_some();
        if cfg.sabnzbd.as_ref().is_some_and(|s| has_query(&s.url))
            || cfg.debrid.as_ref().is_some_and(|s| has_query(&s.url))
            || cfg.feeds.iter().any(|f| f.enabled && has_query(&f.url))
        {
            record(
                "service base URL contains a query",
                Err("invalid_config".into()),
            );
            return json!({"ok":false,"checks":checks});
        }
        if let Some(sab) = cfg.sabnzbd {
            match SabnzbdClient::new(sab) {
                Ok(client) => {
                    record(
                        "SABnzbd queue",
                        client.queue().await.map(drop).map_err(service),
                    );
                    record(
                        "SABnzbd history",
                        client.history().await.map(drop).map_err(service),
                    );
                }
                Err(_) => record("SABnzbd", Err("invalid_config".into())),
            }
        }
        if let Some(cloud) = cfg.debrid {
            let ok = match TorBoxClient::new(cloud) {
                Ok(client) => client.list_transfers().await.map(drop).map_err(service),
                Err(_) => Err("invalid_config".into()),
            };
            record("TorBox mylist", ok);
        }
        match FeedSet::new(&cfg.feeds, system_clock()) {
            Ok(feeds) => {
                for (i, ok) in feeds.probe().await.into_iter().enumerate() {
                    record(&format!("feed {} caps", i + 1), ok.map_err(service));
                }
            }
            Err(_) => record("feeds", Err("invalid_config".into())),
        }
    }
    if let Some(cfg) = config.upstream {
        let viewer = crate::upstream::Viewer {
            user_id: cfg.user_id.clone(),
            device_id: "strimi-probe".into(),
        };
        match Upstream::new(cfg) {
            Ok(up) => {
                record(
                    "Jellyfin Users",
                    library::viewers(&up).await.map(drop).map_err(upstream),
                );
                record(
                    "Jellyfin Items",
                    up.items(&viewer).await.map(drop).map_err(upstream),
                );
            }
            Err(_) => record("Jellyfin", Err("invalid_config".into())),
        }
    }
    match crate::remote::client() {
        Ok(client) => {
            let bridges = crate::bridges::Bridges::new(&config.services, &client);
            if let Some(result) = bridges.probe_ratings().await {
                record("Ratings bridge", result);
            }
            if let Some(catalog) = crate::app::find_catalog(&config.services, &client, native) {
                let name = if catalog.is_direct() {
                    "TMDB search"
                } else {
                    "Seerr search"
                };
                let result = catalog
                    .search_listing("The Matrix", None, 1)
                    .await
                    .map_err(upstream)
                    .and_then(|listing| {
                        if listing.items.is_empty() {
                            Err("empty_results".into())
                        } else {
                            Ok(())
                        }
                    });
                record(name, result);
            }
        }
        Err(_) => record("catalog", Err("invalid_config".into())),
    }
    json!({"ok": !checks.is_empty() && checks.iter().all(|c| c["ok"]==true), "checks":checks})
}

fn read_status(path: &Path, cfg: &AcquireConfig) -> Result<Value> {
    if !path.try_exists().map_err(internal)? {
        return Snapshot::empty(cfg);
    }

    let read = |mut db: Connection| {
        let tx = db.transaction()?;
        Ok(Snapshot::read(&tx, cfg, None)?.status)
    };
    let ro = OpenFlags::SQLITE_OPEN_READ_ONLY;
    // SQLite opens WAL sidecars lazily on the first query, even on a
    // read-only connection. Only enter WAL mode if both already exist.
    if let Ok(db) = Connection::open_with_flags(path, ro | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        && path.with_extension("db-wal").is_file()
        && path.with_extension("db-shm").is_file()
    {
        match read(db) {
            Err(Error::Database(err))
                if matches!(
                    err.sqlite_error_code(),
                    Some(
                        rusqlite::ErrorCode::CannotOpen
                            | rusqlite::ErrorCode::ReadOnly
                            | rusqlite::ErrorCode::SystemIoFailure
                    )
                ) => {}
            result => return result,
        }
    }
    let absolute = std::path::absolute(path).map_err(internal)?;
    let mut uri =
        url::Url::from_file_path(absolute).map_err(|_| internal("invalid database path"))?;
    uri.set_query(Some("mode=ro&immutable=1"));
    read(Connection::open_with_flags(
        uri.as_str(),
        ro | OpenFlags::SQLITE_OPEN_URI,
    )?)
}

pub async fn cli(config: Config, execute: Option<bool>) -> Result<Value> {
    let cfg = config
        .acquire
        .as_ref()
        .ok_or(Error::bad_request("acquire_disabled",
            "Acquisition is off. Set STRIMI_ACQUIRE_CONFIG to a JSON file path or STRIMI_ACQUIRE_CONFIG_JSON to the settings. See strimi-server acquire --help."))?;
    let Some(execute) = execute else {
        return read_status(&config.data_dir.join("acquire.db"), cfg);
    };
    allowed(cfg, execute)?;
    let catalog = crate::app::find_catalog(&config.services, &crate::remote::client()?, true);
    let up = config.upstream.map(Upstream::new).transpose()?;
    let db = crate::db::Db::open(&config.data_dir)?;
    let (mut worker, _) = Worker::open(&config.data_dir, db, Default::default(), cfg, catalog, up)?;
    let mut result = worker.apply(Command::RetentionRun(execute)).await?;
    result["disk"] = snapshot::disk(cfg)?;
    worker.library.flush().await.map_err(internal)?;
    Ok(result)
}

#[test]
fn import_rejections_reach_private_tick_status() {
    let mut tick = TickReport::default();
    for (service, detail) in [
        ("import", "invalid video container"),
        ("import", "unsafe path"),
        ("held import", "unverified files"),
    ] {
        tick.errors.push(strimi_acquire::Error::Refused {
            service,
            detail: detail.into(),
        });
    }
    assert_eq!(
        report(&tick)["lastErrors"],
        json!([
            "import refused: invalid video container",
            "import refused: unsafe path",
            "held import refused: unverified files",
        ])
    );
}

#[test]
fn tick_errors_are_bounded_and_survive_idle_ticks_only_while_stalled() {
    use strimi_acquire::Error as AcquireError;
    let mut tick = TickReport::default();
    for status in 500..510 {
        tick.errors.push(AcquireError::Status {
            service: "feed",
            status,
        });
    }
    tick.errors
        .push(AcquireError::UnsafePath("private filename".into()));
    tick.errors.push(AcquireError::Unexpected {
        service: "SABnzbd",
        detail: "incomplete listing".into(),
    });
    let last = report(&tick);
    assert_eq!(last["errors"], 12);
    assert_eq!(last["lastErrors"].as_array().unwrap().len(), 10);
    assert_eq!(last["lastErrors"][8], "unsafe path");
    assert_eq!(
        last["lastErrors"][9],
        "SABnzbd sent something unexpected: incomplete listing"
    );
    let mut previous = json!({"lastTick":last});
    for stalled in [1, 1, 0] {
        let mut status = json!({"stalledJobs":stalled, "lastTick": report(&TickReport::default())});
        retain_stall_errors(&mut status, &previous);
        assert_eq!(status["lastTick"]["errors"], 0);
        assert_eq!(
            status["lastTick"]["lastErrors"],
            if stalled > 0 {
                last["lastErrors"].clone()
            } else {
                json!([])
            }
        );
        previous = status;
    }
}

#[tokio::test]
async fn worker_liveness_needs_no_network_and_ends_when_its_receiver_drops() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cfg = serde_json::from_value(json!({"roots":{
        "movies_dir":root.join("movies"),"tv_dir":root.join("tv"),
        "staging_dir":root.join("stage")
    }}))
    .unwrap();
    let db = db::Db::open(root).unwrap();
    let (worker, handle) = Worker::open(root, db, Default::default(), &cfg, None, None).unwrap();
    assert!(handle.alive());
    drop(worker);
    assert!(!handle.alive());
    assert_eq!(handle.status_snapshot()["ok"], false);
}
