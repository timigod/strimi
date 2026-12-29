use std::{
    fs::{self, OpenOptions},
    io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};

use crate::error::{Error, Result};

/// 3.51.3 fixed a bug where resetting the write-ahead log could corrupt it.
pub const MINIMUM_SQLITE: i32 = 3_051_003;

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_foundation.sql"),
    include_str!("../migrations/0002_live_until.sql"),
    include_str!("../migrations/0003_upstream_user.sql"),
    include_str!("../migrations/0004_report_mark_played.sql"),
    include_str!("../migrations/0005_saved_place.sql"),
    include_str!("../migrations/0006_lease_has_progress.sql"),
    include_str!("../migrations/0007_report_at_ms.sql"),
    include_str!("../migrations/0008_stage3_identity_and_ops.sql"),
    include_str!("../migrations/0009_stage3_media_diary_requests.sql"),
    include_str!("../migrations/0010_csv_import_cache.sql"),
    include_str!("../migrations/0011_owner_device_limit.sql"),
    include_str!("../migrations/0012_migrate_v1_invites.sql"),
    include_str!("../migrations/0013_other_players.sql"),
    include_str!("../migrations/0014_delivery.sql"),
    include_str!("../migrations/0015_chaos_hardening.sql"),
    include_str!("../migrations/0016_restore_session_id.sql"),
];
const READERS: usize = 4;

#[derive(Clone)]
pub struct Db(Arc<Inner>);

struct Inner {
    path: PathBuf,
    writer: Mutex<Connection>,
    readers: Vec<Mutex<Connection>>,
    next_reader: AtomicUsize,
}

impl Db {
    pub fn open(data_dir: &Path) -> Result<Self> {
        if rusqlite::version_number() < MINIMUM_SQLITE {
            return Err(Error::Internal(format!(
                "SQLite {} is too old",
                rusqlite::version()
            )));
        }
        prepare_data_dir(data_dir).map_err(|error| {
            Error::Internal(format!("data directory {}: {error}", data_dir.display()))
        })?;
        let path = data_dir.join("strimi.db");
        create_private_file(&path)
            .map_err(|error| Error::Internal(format!("{}: {error}", path.display())))?;

        let mut writer = Connection::open(&path)?;
        writer.busy_timeout(Duration::from_secs(5))?;
        writer.pragma_update(None, "journal_mode", "WAL")?;
        writer.pragma_update(None, "synchronous", "NORMAL")?;
        prepare(&mut writer)?;

        let readers = (0..READERS)
            .map(|_| {
                let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
                let reader = Connection::open_with_flags(&path, flags)?;
                reader.busy_timeout(Duration::from_secs(5))?;
                Ok(Mutex::new(reader))
            })
            .collect::<Result<_>>()?;

        Ok(Self(Arc::new(Inner {
            path,
            writer: Mutex::new(writer),
            readers,
            next_reader: AtomicUsize::new(0),
        })))
    }

    pub fn path(&self) -> &Path {
        &self.0.path
    }

    /// Every read opens a new snapshot, so it sees the latest committed write.
    pub async fn read<T: Send + 'static>(
        &self,
        run: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let inner = Arc::clone(&self.0);
        blocking(move || {
            let index = inner.next_reader.fetch_add(1, Ordering::Relaxed) % inner.readers.len();
            let connection = inner.readers[index]
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            run(&connection)
        })
        .await
    }

    /// Runs in one transaction that is rolled back when `run` returns an error.
    pub async fn write<T: Send + 'static>(
        &self,
        run: impl FnOnce(&Transaction) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let inner = Arc::clone(&self.0);
        blocking(move || {
            let mut connection = inner.writer.lock().unwrap_or_else(PoisonError::into_inner);
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let value = run(&transaction)?;
            transaction.commit()?;
            Ok(value)
        })
        .await
    }
}

async fn blocking<T: Send + 'static>(
    run: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(run)
        .await
        .map_err(|error| Error::Internal(error.to_string()))?
}

/// Turns any older database into one of this version.
pub fn prepare(connection: &mut Connection) -> Result<()> {
    connection.pragma_update(None, "foreign_keys", true)?;
    migrate(connection)
}

fn migrate(connection: &mut Connection) -> Result<()> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let applied: i64 = transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let applied = usize::try_from(applied).unwrap_or(usize::MAX);
    if applied > MIGRATIONS.len() {
        return Err(Error::Internal(
            "this data was written by a newer version of Strimi".into(),
        ));
    }
    for migration in &MIGRATIONS[applied..] {
        transaction.execute_batch(migration)?;
    }
    transaction.pragma_update(None, "user_version", MIGRATIONS.len().cast_signed() as i64)?;
    transaction.commit()?;
    Ok(())
}

pub(crate) fn prepare_data_dir(dir: &Path) -> io::Result<()> {
    if !dir.exists() {
        return fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir);
    }
    let mode = fs::metadata(dir)?.permissions().mode();
    if mode & 0o077 == 0 {
        return Ok(());
    }
    // Only tighten a directory that is Strimi's own. Somebody could pass /tmp.
    let ours = dir.join("strimi.db").exists() || fs::read_dir(dir)?.next().is_none();
    if !ours {
        return Err(io::Error::other(
            "other people can read it and it holds other files; use an empty directory or chmod 700",
        ));
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// SQLite gives its journal files the mode of the database, so set that first.
pub(crate) fn create_private_file(path: &Path) -> io::Result<()> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}
