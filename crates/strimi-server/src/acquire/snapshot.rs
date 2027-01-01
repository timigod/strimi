use crate::{
    downloads::{Film, Show, ShowSeason},
    error::Result,
    media::Title,
    progress::{State, Transfer},
    requests::{Board, Order},
    util::now,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use strimi_acquire::{AcquireConfig, retention::filesystem_usage};

const HEALTH_FIELDS: [&str; 7] = [
    "ok",
    "lastSuccessAt",
    "consecutiveFailures",
    "lastTick",
    "feedHealth",
    "retentionPlan",
    "unmatchedFiles",
];

pub(super) fn disk(cfg: &AcquireConfig) -> Result<Value> {
    // Before the first run the staging directory may not exist yet.
    let mut path = cfg.roots.staging_dir.as_path();
    while !path.try_exists().map_err(super::internal)? {
        path = path
            .parent()
            .ok_or_else(|| super::internal("missing staging volume"))?;
    }
    let usage = filesystem_usage(path).map_err(super::internal)?;
    let usable = usage.used_bytes.saturating_add(usage.avail_bytes);
    let used_pct = (u128::from(usage.used_bytes) * 100).div_ceil(u128::from(usable.max(1))) as u64;
    Ok(
        json!({"totalBytes":usage.total_bytes,"usedBytes":usage.used_bytes,
        "availBytes":usage.avail_bytes,"usedPct":used_pct}),
    )
}

fn initial_health(cfg: &AcquireConfig) -> Value {
    let feeds: Vec<_> = cfg
        .feeds
        .iter()
        .filter(|f| f.enabled)
        .map(|f| json!({"id":f.id,"failures":0,"resting":false,"retryAt":0}))
        .collect();
    json!({"ok":false,"lastSuccessAt":null,"consecutiveFailures":0,"lastTick":null,
        "feedHealth":feeds,"retentionPlan":null,"unmatchedFiles":0})
}

fn saved_health(db: &Connection, cfg: &AcquireConfig) -> Result<Value> {
    let meta = |key: &str| {
        db.query_row("SELECT value FROM acquire_meta WHERE key=?", [key], |r| {
            r.get::<_, String>(0)
        })
        .optional()
    };
    let mut health = initial_health(cfg);
    if let Some(saved) = meta("worker_status_json")?
        && let Ok(summary) = serde_json::from_str::<Value>(&saved)
        && HEALTH_FIELDS.iter().all(|key| summary.get(key).is_some())
    {
        for key in HEALTH_FIELDS {
            health[key] = summary[key].clone();
        }
    } else {
        // Databases from before the worker published its full summary.
        let last = meta("last_success_at")?
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|&at| at > 0);
        let failures = meta("consecutive_errors")?
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        health["ok"] = json!(last.is_some() && failures == 0);
        health["lastSuccessAt"] = json!(last);
        health["consecutiveFailures"] = json!(failures);
    }
    Ok(health)
}

pub(super) struct Snapshot {
    pub board: Arc<Board>,
    pub status: Value,
    pub busy: bool,
}
impl Snapshot {
    pub fn empty(cfg: &AcquireConfig) -> Result<Value> {
        Self::status(cfg, initial_health(cfg), 0, vec![], vec![], vec![])
    }

    pub fn persist_health(&self, db: &Connection) -> Result<()> {
        let summary: serde_json::Map<_, _> = HEALTH_FIELDS
            .into_iter()
            .map(|key| (key.to_owned(), self.status[key].clone()))
            .collect();
        db.execute("INSERT OR REPLACE INTO acquire_meta(key,value,updated_at) VALUES('worker_status_json',?,?)",
            params![Value::Object(summary).to_string(), now()])?;
        Ok(())
    }

    pub fn read(
        db: &Connection,
        cfg: &AcquireConfig,
        live: Option<(Vec<Value>, &Value, &Value)>,
    ) -> Result<Self> {
        let mut transfers = HashMap::<Title, Vec<Transfer>>::new();
        let mut publishing = HashSet::new();
        let mut active = vec![];
        let mut stalled = 0;
        let mut details = vec![];
        let upgrade = if db.column_exists(None, "acquire_transfers", "upgrade")? {
            "upgrade"
        } else {
            "0"
        };
        let mut stmt=db.prepare(&format!("SELECT media_type,tmdb_id,season_number,episode_number,status,size_bytes,updated_at,value,{upgrade}
            FROM acquire_transfers LEFT JOIN (SELECT key,value FROM acquire_meta) ON key='progress:'||id
            WHERE status IN ('queued','downloading','extracting','stopping','submitting','verifying','holding','reconciling','stalled','mismatch') ORDER BY id"))?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let t = Title::parse(&r.get::<_, String>(0)?, &r.get::<_, i64>(1)?.to_string())?;
            let season = r.get::<_, i64>(2)?;
            let episode = r.get::<_, Option<i64>>(3)?;
            let status = r.get::<_, String>(4)?;
            let size = r.get::<_, Option<i64>>(5)?.unwrap_or(1).max(1) as f64;
            let at = r.get::<_, i64>(6)?;
            let (fraction, ends_at): (Option<f64>, Option<i64>) = r
                .get::<_, Option<String>>(7)?
                .and_then(|v| serde_json::from_str(&v).ok())
                .unwrap_or_default();
            active.push(json!({"mediaType":t.media_type,"tmdbId":t.tmdb_id,"seasonNumber":season,"episodeNumber":episode,"status":status,"percent":fraction.map(|f|f*100.0),"etaSeconds":ends_at.map(|v|(v-now()).max(0))}));
            if status == "stopping" {
                continue;
            }
            if r.get::<_, bool>(8)? {
                // Keep the private worker status visible without changing
                // playback, progress or cancellation on the viewer board.
                stalled += usize::from(matches!(status.as_str(), "stalled" | "mismatch"));
                continue;
            }
            if status == "verifying" {
                publishing.insert(t);
            }
            let state = match status.as_str() {
                _ if now() - at > 900 || matches!(status.as_str(), "stalled" | "mismatch") => {
                    stalled += 1;
                    State::Stuck
                }
                "extracting" | "verifying" | "holding" => State::Finishing,
                "downloading" => State::Downloading,
                _ => State::Queued,
            };
            transfers.entry(t).or_default().push(Transfer {
                episode,
                season: (season > 0).then_some(season),
                size,
                left: size * (1.0 - fraction.unwrap_or_default()),
                ends_at,
                state,
            });
        }
        let mut refills = HashSet::new();
        let mut seasons = HashMap::<i64, Vec<ShowSeason>>::new();
        // Read-only status can run before the worker adds refill with DEFAULT 1.
        let refill = if db.column_exists(None, "acquire_seasons", "refill")? {
            "refill"
        } else {
            "1"
        };
        let mut stmt = db.prepare(&format!(
            "SELECT tmdb_id,season_number,ready_episodes,aired_episodes,total_episodes,status,{refill}
             FROM acquire_seasons WHERE status IN ('pending','active','ready','partial')
             ORDER BY season_number"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            details.push(json!({"tmdbId":r.get::<_,i64>(0)?,"seasonNumber":r.get::<_,i64>(1)?,
                "readyEpisodes":r.get::<_,i64>(2)?,"airedEpisodes":r.get::<_,i64>(3)?,"status":r.get::<_,String>(5)?}));
            if r.get::<_, bool>(6)?
                && matches!(r.get::<_, String>(5)?.as_str(), "pending" | "active")
                && r.get::<_, i64>(2)? < r.get::<_, i64>(3)?
            {
                refills.insert(r.get::<_, i64>(0)?);
            }
            seasons.entry(r.get(0)?).or_default().push(ShowSeason {
                number: r.get(1)?,
                monitored: r.get::<_, String>(5)? != "partial",
                done: r.get(2)?,
                out: r.get(3)?,
                planned: r.get(4)?,
            });
        }
        let mut orders = HashMap::new();
        let mut films = HashMap::new();
        let mut shows = HashMap::new();
        let mut titles = vec![];
        let mut busy = !active.is_empty();
        let mut stmt=db.prepare("SELECT media_type,tmdb_id,title,status,created_at,next_search FROM acquire_titles WHERE status IN ('pending','ready','active') ORDER BY created_at DESC")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let id = r.get::<_, i64>(1)?;
            let t = Title::parse(&r.get::<_, String>(0)?, &id.to_string())?;
            let name = r.get::<_, Option<String>>(2)?;
            let status = r.get::<_, String>(3)?;
            let ready = status == "ready";
            busy |= !ready;
            let transfers = transfers.remove(&t).unwrap_or_default();
            titles.push(json!({"mediaType":t.media_type,"tmdbId":id,"title":name,"status":status}));
            let mut order = Order::native(r.get(4)?, ready);
            order.publishing = publishing.contains(&t);
            if t.is_movie() {
                // Only dispatch writes a future next_search after an unanswered
                // movie search. A pending first attempt can wait behind bulk work.
                order.queued = !ready && transfers.is_empty() && r.get::<_, i64>(5)? == 0;
                films.insert(
                    id,
                    Film {
                        id,
                        name,
                        has_file: ready,
                        is_out: true,
                        transfers,
                    },
                );
            } else {
                order.refilling = refills.contains(&id);
                let seasons = seasons.remove(&id).unwrap_or_default();
                busy |= seasons.iter().any(|s| s.monitored && s.out > s.done);
                order
                    .seasons
                    .extend(seasons.iter().filter(|s| s.monitored).map(|s| s.number));
                shows.insert(
                    id,
                    Show {
                        id,
                        name,
                        seasons,
                        transfers,
                    },
                );
            }
            orders.insert(t, order);
        }
        let board = Arc::new(Board::native(orders, films, shows));
        let status = match live {
            None => saved_health(db, cfg)?,
            Some((feeds, last, plan)) => {
                json!({"feedHealth":feeds,"lastTick":last,"retentionPlan":plan})
            }
        };
        let status = Self::status(cfg, status, stalled, details, titles, active)?;
        Ok(Self {
            board,
            status,
            busy,
        })
    }

    fn status(
        cfg: &AcquireConfig,
        mut status: Value,
        stalled: usize,
        details: Vec<Value>,
        titles: Vec<Value>,
        active: Vec<Value>,
    ) -> Result<Value> {
        status["stalledJobs"] = json!(stalled);
        status["seasons"] = Value::Array(details);
        status["activeTitles"] = json!(titles.len());
        status["activeTransfers"] = json!(active.len());
        status["titles"] = Value::Array(titles);
        status["transfers"] = Value::Array(active);
        status["disk"] = disk(cfg)?;
        Ok(status)
    }
}
