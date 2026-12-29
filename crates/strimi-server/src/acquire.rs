//! A single long-lived writer. Only its immutable snapshots reach page reads.
mod library;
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
    RemoveTitle(Title),
    PinKeep(Title),
    UnpinKeep(Title),
    TickNow,
    RetentionPlan,
    RetentionRun(bool),
    StatusSnapshot,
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
fn report(r: &TickReport) -> Value {
    json!({"wake":r.wake,"submitted":r.submitted,"failed":r.failed,"imported":r.imported,"prefetched":r.prefetched,"freedBytes":r.freed_bytes,"errors":r.errors.len()})
}
fn plan(r: &TickReport) -> Value {
    r.retention
        .clone()
        .unwrap_or_else(|| json!({"complete":false,"evictions":[],"prefetch":[],"freedBytes":0}))
}
impl Worker {
    pub(crate) fn open(
        dir: &Path,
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
            roots: cfg.roots.clone(),
            metadata: metadata.clone(),
            refresh_pending: Default::default(),
        };
        let engine =
            AcquireEngine::new(conn, cfg.clone(), metadata, library.clone()).map_err(internal)?;
        let (tx, rx) = mpsc::channel(64);
        let initial = Snapshot::read(
            engine.connection(),
            cfg,
            engine.feed_health(),
            &Value::Null,
            &Value::Null,
        )?;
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
    fn publish(&self) -> Result<()> {
        self.snapshots.send_replace(Snapshot::read(
            self.engine.connection(),
            &self.cfg,
            self.engine.feed_health(),
            &self.last_tick,
            &self.plan,
        )?);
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
                    | Command::RemoveTitle(_)
            );
            let tick = matches!(cmd, Command::TickNow);
            let mut answer = self.apply(cmd).await;
            if let Err(error) = self.publish() {
                answer = Err(error);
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
                        tokio::spawn(async move {
                            if requests::tell_arrivals(&app).await.is_err() {
                                eprintln!("arrival check failed")
                            }
                        });
                    }
                }
                if refreshed.is_err() {
                    eprintln!("the library refresh will be retried")
                }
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
                "SELECT min(hold_started_at) FROM acquire_transfers WHERE status='holding'",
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
            Command::Retry(t) => self.engine.retry(kind(t), t.tmdb_id).map_err(internal)?,
            Command::Cancel(t) => {
                let exists: bool = self.engine.connection().query_row(
                    "SELECT EXISTS(SELECT 1 FROM acquire_files WHERE media_type=? AND tmdb_id=?)",
                    params![t.media_type.as_str(), t.tmdb_id],
                    |r| r.get(0),
                )?;
                if exists
                    || !library::scan_files(&self.cfg.roots, Some((kind(t), t.tmdb_id)), false)
                        .map_err(internal)?
                        .is_empty()
                {
                    return Err(requests::ALREADY_HERE);
                }
                self.engine.cancel(kind(t), t.tmdb_id).map_err(internal)?;
            }
            Command::RemoveTitle(t) => return self.remove(t),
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
                let r = self.engine.tick().await.map_err(internal)?;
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
            Command::StatusSnapshot => {
                self.publish()?;
                return Ok(self.snapshots.borrow().status.clone());
            }
        }
        Ok(json!({"ok":true}))
    }
    fn remove(&mut self, t: Title) -> Result<Value> {
        let k = kind(t);
        let id = t.tmdb_id;
        let files = library::scan_files(&self.cfg.roots, Some((k, id)), true).map_err(internal)?;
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
    pub fn status_snapshot(&self) -> Value {
        self.snapshots.borrow().status.clone()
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
    pub async fn remove(&self, t: Title) -> Result<bool> {
        Ok(self.call(Command::RemoveTitle(t)).await? == true)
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
pub async fn cli(config: Config, execute: Option<bool>) -> Result<Value> {
    let cfg = config
        .acquire
        .as_ref()
        .ok_or_else(|| Error::Internal("set STRIMI_ACQUIRE_CONFIG first".into()))?;
    let Some(execute) = execute else {
        let db = Connection::open_with_flags(
            config.data_dir.join("acquire.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        return Ok(Snapshot::read(&db, cfg, vec![], &Value::Null, &Value::Null)?.status);
    };
    allowed(cfg, execute)?;
    let catalog = crate::app::find_catalog(&config.services, &crate::remote::client()?, true);
    let up = config.upstream.map(Upstream::new).transpose()?;
    let (mut worker, _) = Worker::open(&config.data_dir, cfg, catalog, up)?;
    let mut result = worker.apply(Command::RetentionRun(execute)).await?;
    result["disk"] = worker.apply(Command::StatusSnapshot).await?["disk"].clone();
    worker.library.flush().await.map_err(internal)?;
    Ok(result)
}
