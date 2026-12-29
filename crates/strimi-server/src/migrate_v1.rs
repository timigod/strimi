//! Brings people over from the database of the first Strimi, passkeys and all.
//!
//! The old database is only ever read. Everything written to the new one is
//! one step that either happens whole or not at all, and doing it twice comes
//! to the same as doing it once.

use std::{collections::HashSet, path::Path, time::Duration};

use rusqlite::{Connection, OpenFlags, OptionalExtension, backup::Backup, params};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::{
    config::{Secret, VapidConfig},
    connect::rename_login,
    db::Db,
    error::{Error, Result},
    migrate_v1_media::{Media, ReviewKey},
    preferences::{Preferences, Size},
    push::{self, Vapid},
    util::{now, random_id, unhex, upstream_id},
    webauthn::is_usable_key,
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub dry_run: bool,
    pub source_friends: usize,
    pub migrated_users: usize,
    pub migrated_passkeys: usize,
    pub migrated_invites: usize,
    pub migrated_push_subscriptions: usize,
    pub migrated_subtitle_prefs: usize,
    pub migrated_diary_entries: usize,
    /// Reviews that stayed behind because the key to them was not given.
    pub reviews_left_out: usize,
    pub migrated_wishes: usize,
    pub migrated_requesters: usize,
    pub migrated_continue_dismissals: usize,
}

struct Friend {
    id: String,
    name: String,
    account: Option<String>,
    credential_id: Option<String>,
    public_key: Option<Vec<u8>>,
    sign_count: i64,
    is_owner: bool,
    is_admin: bool,
    invited_by: Option<String>,
    device_limit: Option<i64>,
    timezone: String,
    joined_at: Option<i64>,
}

/// Every invite there ever was, since one that is spent has to close here too.
struct Invite {
    hash: Vec<u8>,
    label: Option<String>,
    created_by: Option<String>,
    is_owner: bool,
    unlimited: bool,
    expires_at: i64,
    redeemed_at: Option<i64>,
}

struct Subscription {
    endpoint: String,
    friend: String,
    session: String,
    p256dh: String,
    auth: String,
    everything: bool,
    created_at: i64,
}

struct Source {
    friends: Vec<Friend>,
    invites: Vec<Invite>,
    subscriptions: Vec<Subscription>,
    sizes: Vec<(String, String)>,
    vapid: Option<VapidConfig>,
    media: Media,
}

fn failed(message: impl Into<String>) -> Error {
    Error::Internal(message.into())
}

/// `review_key` opens the reviews in the old diaries. Without it everything
/// else in them still comes over. `login_key` is the one from the settings that
/// seals the sign-ins for apps, if there is one.
pub async fn run(
    source: &Path,
    data_dir: &Path,
    dry_run: bool,
    review_key: Option<ReviewKey>,
    login_key: Option<Secret<[u8; 32]>>,
) -> Result<Summary> {
    let old = Source::read(&mut open_source(source)?, now(), review_key.as_ref())?;
    if dry_run {
        let mut copy = rehearsal(data_dir)?;
        let transaction = copy.transaction()?;
        let summary = old.write(&transaction, now(), login_key.as_ref())?;
        // Committed in memory only, so that every last check is made as well.
        transaction.commit()?;
        return Ok(Summary { dry_run, ..summary });
    }
    Db::open(data_dir)?
        .write(move |db| old.write(db, now(), login_key.as_ref()))
        .await
}

/// Opens the old database so that nothing about it can change, not even the
/// files that SQLite keeps next to it.
fn open_source(path: &Path) -> Result<Connection> {
    let path = path
        .canonicalize()
        .map_err(|error| failed(format!("{}: {error}", path.display())))?;
    let mut address =
        Url::from_file_path(&path).map_err(|()| failed("the source needs a plain path"))?;
    address.set_query(Some("mode=ro"));
    let mut log = path.into_os_string();
    log.push("-wal");
    if !Path::new(&log).exists() {
        // Nobody has it open. Without this, reading would create that file.
        address.set_query(Some("mode=ro&immutable=1"));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    let source = Connection::open_with_flags(address.as_str(), flags)?;
    source.busy_timeout(Duration::from_secs(5))?;
    source.pragma_update(None, "query_only", true)?;
    Ok(source)
}

/// A copy in memory of the new database, so that trying it out leaves no mark.
fn rehearsal(data_dir: &Path) -> Result<Connection> {
    let mut copy = Connection::open_in_memory()?;
    let path = data_dir.join("strimi.db");
    if path.exists() {
        let existing = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Backup::new(&existing, &mut copy)?.run_to_completion(1_000, Duration::ZERO, None)?;
    }
    crate::db::prepare(&mut copy)?;
    Ok(copy)
}

impl Source {
    fn read(db: &mut Connection, at: i64, review_key: Option<&ReviewKey>) -> Result<Self> {
        // One snapshot, even while the old server goes on writing.
        let db = db.transaction()?;
        let friends = db
            .prepare(
                "SELECT f.id, f.name, f.jellyfin_user_id, f.credential_id, f.public_key,
                   COALESCE(f.counter, 0), f.is_owner, f.is_admin, f.invited_by, f.device_limit,
                   COALESCE(f.timezone, 'UTC'), i.redeemed_at / 1000
                 FROM friends f LEFT JOIN invites i ON i.hash = f.invite
                 WHERE f.revoked_at IS NULL ORDER BY f.rowid",
            )?
            .query_map([], |row| {
                Ok(Friend {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    account: row.get(2)?,
                    credential_id: row.get(3)?,
                    public_key: row.get(4)?,
                    sign_count: row.get(5)?,
                    is_owner: row.get(6)?,
                    is_admin: row.get(7)?,
                    invited_by: row.get(8)?,
                    device_limit: row.get(9)?,
                    timezone: row.get(10)?,
                    joined_at: row.get(11)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let invites: Vec<(String, Invite)> = db
            .prepare(
                "SELECT hash, label, created_by, is_owner, unlimited, expires / 1000,
                   redeemed_at / 1000
                 FROM invites ORDER BY rowid",
            )?
            .query_map([], |row| {
                let invite = Invite {
                    hash: Vec::new(),
                    label: row.get(1)?,
                    created_by: row.get(2)?,
                    is_owner: row.get(3)?,
                    unlimited: row.get(4)?,
                    expires_at: row.get(5)?,
                    redeemed_at: row.get(6)?,
                };
                Ok((row.get(0)?, invite))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let invites = invites
            .into_iter()
            .filter_map(
                |(hash, invite)| match unhex(&hash).filter(|hash| hash.len() == 32) {
                    Some(hash) => Some(Ok(Invite { hash, ..invite })),
                    None if invite.is_open(at) => {
                        Some(Err(failed("an invite in the source has no proper hash")))
                    }
                    None => None,
                },
            )
            .collect::<Result<_>>()?;
        let subscriptions = db
            .prepare(
                "SELECT p.endpoint, p.friend, p.session, p.p256dh, p.auth, p.notify_new_releases,
                   p.created / 1000
                 FROM push_subscriptions p JOIN friends f ON f.id = p.friend
                 WHERE f.revoked_at IS NULL ORDER BY p.rowid",
            )?
            .query_map([], |row| {
                Ok(Subscription {
                    endpoint: row.get(0)?,
                    friend: row.get(1)?,
                    session: row.get(2)?,
                    p256dh: row.get(3)?,
                    auth: row.get(4)?,
                    everything: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let sizes = db
            .prepare(
                "SELECT s.friend, s.size FROM subtitle_prefs s JOIN friends f ON f.id = s.friend
                 WHERE f.revoked_at IS NULL AND s.size IS NOT NULL ORDER BY s.rowid",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self {
            friends,
            invites,
            subscriptions,
            sizes,
            vapid: read_vapid(&db)?,
            media: Media::read(&db, review_key)?,
        })
    }

    fn write(
        &self,
        db: &Connection,
        at: i64,
        login_key: Option<&Secret<[u8; 32]>>,
    ) -> Result<Summary> {
        let mut summary = Summary {
            source_friends: self.friends.len(),
            ..Summary::default()
        };
        // Moving somebody to their old id touches many tables. They only have
        // to agree again at the end.
        db.pragma_update(None, "defer_foreign_keys", true)?;
        let mut people = HashSet::new();
        for friend in &self.friends {
            if friend.save(db, at, login_key)? {
                summary.migrated_users += 1;
                summary.migrated_passkeys += usize::from(friend.save_passkey(db, at)?);
                people.insert(friend.id.as_str());
            }
        }
        for invite in &self.invites {
            if invite.is_open(at) {
                summary.migrated_invites += invite.save(db)?;
            } else {
                close_invite(db, &invite.hash, invite.redeemed_at, at)?;
            }
        }
        self.close_deleted_invites(db, at)?;
        if self.take_over_keys(db)? {
            for subscription in &self.subscriptions {
                if people.contains(subscription.friend.as_str()) {
                    summary.migrated_push_subscriptions += subscription.save(db)?;
                }
            }
        }
        for id in &people {
            let theirs = || self.subscriptions.iter().filter(|sub| sub.friend == **id);
            if theirs().next().is_some() {
                let mode = if theirs().any(|sub| sub.everything) {
                    "all"
                } else {
                    "mine"
                };
                // Turned off here since, it stays off.
                db.execute(
                    "UPDATE users SET alert_mode = ?2 WHERE id = ?1 AND alert_mode <> 'off'",
                    [id, mode],
                )?;
            }
        }
        for (id, size) in &self.sizes {
            if people.contains(id.as_str()) {
                save_size(db, id, size, at)?;
                summary.migrated_subtitle_prefs += 1;
            }
        }
        self.media.write(db, &people, &mut summary)?;
        Ok(summary)
    }

    /// Closes those that came over before and are not there at all any more.
    fn close_deleted_invites(&self, db: &Connection, at: i64) -> Result<()> {
        let there: HashSet<&[u8]> = self.invites.iter().map(|one| one.hash.as_slice()).collect();
        let came_over: Vec<Vec<u8>> = db
            .prepare("SELECT hash FROM invites WHERE migrated_from_v1 = 1")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for hash in came_over {
            if !there.contains(hash.as_slice()) {
                close_invite(db, &hash, None, at)?;
            }
        }
        Ok(())
    }

    /// Browsers only take alerts signed with the keys they subscribed under.
    /// So the old keys come along, unless somebody here already uses others.
    fn take_over_keys(&self, db: &Connection) -> Result<bool> {
        let Some(old) = self
            .vapid
            .as_ref()
            .filter(|_| !self.subscriptions.is_empty())
        else {
            return Ok(false);
        };
        Vapid::parse(old)?;
        if push::stored_keys(db)?.is_some_and(|keys| keys.public_key != old.public_key) {
            let in_use: bool = db.query_row(
                "SELECT EXISTS (SELECT 1 FROM push_subscriptions)",
                [],
                |row| row.get(0),
            )?;
            if in_use {
                eprintln!("alerts were left out: browsers here already use other keys");
                return Ok(false);
            }
        }
        push::store_keys(db, old)?;
        Ok(true)
    }
}

fn read_vapid(db: &Connection) -> Result<Option<VapidConfig>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Keys {
        public_key: String,
        private_key: String,
    }
    let stored: Option<String> = db
        .query_row("SELECT value FROM meta WHERE key = 'vapid'", [], |row| {
            row.get(0)
        })
        .optional()?;
    stored
        .map(|text| {
            let keys: Keys = serde_json::from_str(&text)
                .map_err(|_| failed("the keys for alerts in the source cannot be read"))?;
            Ok(VapidConfig {
                public_key: keys.public_key,
                private_key: keys.private_key,
            })
        })
        .transpose()
}

impl Friend {
    /// Returns whether this person is here now. Somebody who lost their place
    /// here since does not get it back this way.
    fn save(&self, db: &Connection, at: i64, login_key: Option<&Secret<[u8; 32]>>) -> Result<bool> {
        let account = self
            .account
            .as_deref()
            .map(|account| upstream_id(account).ok_or_else(|| failed("a friend has a bad account")))
            .transpose()?;
        if let Some(account) = &account {
            let known: Option<String> = db
                .query_row(
                    "SELECT id FROM users WHERE upstream_user_id = ?1 AND id <> ?2",
                    [account, &self.id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(known) = known {
                // They were handed over before, under an id made here. Their
                // passkey knows them by the old one.
                rename_user(db, &known, &self.id)?;
                rename_login(db, login_key, &known, &self.id)?;
            }
        }
        let gone: Option<bool> = db
            .query_row(
                "SELECT revoked_at IS NOT NULL FROM users WHERE id = ?1",
                [&self.id],
                |row| row.get(0),
            )
            .optional()?;
        if gone == Some(true) {
            return Ok(false);
        }
        let role = if self.is_owner { "owner" } else { "friend" };
        db.execute(
            "INSERT INTO users (id, name, role, created_at, is_admin, invited_by, device_limit,
               timezone, upstream_user_id, upstream_managed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9 IS NOT NULL)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, role = excluded.role,
               is_admin = excluded.is_admin, invited_by = excluded.invited_by,
               device_limit = excluded.device_limit, timezone = excluded.timezone,
               upstream_user_id = excluded.upstream_user_id,
               upstream_managed = excluded.upstream_managed",
            params![
                self.id,
                self.name,
                role,
                self.joined_at.unwrap_or(at),
                self.is_admin,
                self.invited_by,
                // An owner is never held to a number here.
                self.device_limit.filter(|_| !self.is_owner),
                self.timezone,
                account
            ],
        )?;
        Ok(true)
    }

    fn save_passkey(&self, db: &Connection, at: i64) -> Result<bool> {
        let (Some(credential), Some(key)) = (&self.credential_id, &self.public_key) else {
            return Ok(false);
        };
        if !is_usable_key(key) {
            return Err(failed(format!(
                "the passkey of friend {} cannot be read",
                self.id
            )));
        }
        let saved = db.execute(
            "INSERT INTO passkeys (id, user_id, credential_id, public_key_cose, sign_count, label,
               created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'Passkey', ?6)
             ON CONFLICT (credential_id) DO UPDATE SET
               public_key_cose = excluded.public_key_cose,
               sign_count = MAX(sign_count, excluded.sign_count)
             WHERE user_id = excluded.user_id",
            params![
                random_id(),
                self.id,
                credential,
                key,
                self.sign_count,
                self.joined_at.unwrap_or(at)
            ],
        )?;
        if saved == 0 {
            return Err(failed(format!(
                "the passkey of friend {} belongs to somebody else here",
                self.id
            )));
        }
        Ok(true)
    }
}

/// Every column that says who somebody is, but for `app_logins`. Those are
/// sealed for one person, so [`rename_login`] moves them.
const USER_COLUMNS: &[(&str, &str)] = &[
    ("sign_in_codes", "user_id"),
    ("sessions", "user_id"),
    ("watch_leases", "user_id"),
    ("media_reports", "user_id"),
    ("request_withdrawals", "user_id"),
    ("user_preferences", "user_id"),
    ("watch_progress", "user_id"),
    ("passkeys", "user_id"),
    ("device_add_codes", "user_id"),
    ("access_events", "user_id"),
    ("push_subscriptions", "user_id"),
    ("share_links", "created_by"),
    ("invites", "created_by"),
    ("users", "invited_by"),
    ("continue_dismissals", "user_id"),
    ("diary_entries", "user_id"),
    ("diary_finishes", "user_id"),
    ("suppressed_sessions", "user_id"),
    ("wishes", "user_id"),
    ("external_requesters", "user_id"),
    ("pending_requests", "user_id"),
    ("arrival_alerts", "user_id"),
];

fn rename_user(db: &Connection, from: &str, to: &str) -> Result<()> {
    let taken: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM users WHERE id = ?1)",
        [to],
        |row| row.get(0),
    )?;
    if taken {
        return Err(failed(format!(
            "friend {to} is two people here, and one of them has their account"
        )));
    }
    db.execute("UPDATE users SET id = ?2 WHERE id = ?1", [from, to])?;
    for (table, column) in USER_COLUMNS {
        db.execute(
            &format!("UPDATE {table} SET {column} = ?2 WHERE {column} = ?1"),
            [from, to],
        )?;
    }
    Ok(())
}

/// What happened to an invite here already is left as it is.
fn close_invite(db: &Connection, hash: &[u8], redeemed_at: Option<i64>, at: i64) -> Result<()> {
    db.execute(
        "UPDATE invites SET redeemed_at = ?2, cancelled_at = CASE WHEN ?2 IS NULL THEN ?3 END
         WHERE hash = ?1 AND redeemed_at IS NULL AND cancelled_at IS NULL",
        params![hash, redeemed_at, at],
    )?;
    Ok(())
}

impl Invite {
    fn is_open(&self, at: i64) -> bool {
        self.redeemed_at.is_none() && self.expires_at > at
    }

    fn save(&self, db: &Connection) -> Result<usize> {
        Ok(db.execute(
            "INSERT INTO invites (hash, label, created_by, is_owner, unlimited, expires_at,
               migrated_from_v1)
             VALUES (?1, ?2, (SELECT id FROM users WHERE id = ?3), ?4, ?5, ?6, 1)
             ON CONFLICT (hash) DO UPDATE SET label = excluded.label,
               created_by = excluded.created_by, is_owner = excluded.is_owner,
               unlimited = excluded.unlimited, expires_at = excluded.expires_at,
               migrated_from_v1 = 1
             WHERE redeemed_at IS NULL AND cancelled_at IS NULL",
            params![
                self.hash,
                self.label,
                self.created_by,
                self.is_owner,
                self.unlimited,
                self.expires_at
            ],
        )?)
    }
}

impl Subscription {
    fn save(&self, db: &Connection) -> Result<usize> {
        // One that was renewed here since is newer than the one over there.
        db.execute(
            "INSERT INTO push_subscriptions (endpoint, user_id, session_id, p256dh, auth,
               created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (endpoint) DO UPDATE SET user_id = excluded.user_id,
               session_id = excluded.session_id, p256dh = excluded.p256dh,
               auth = excluded.auth, created_at = excluded.created_at
             WHERE excluded.created_at >= created_at",
            params![
                self.endpoint,
                self.friend,
                self.session,
                self.p256dh,
                self.auth,
                self.created_at
            ],
        )?;
        Ok(1)
    }
}

/// Changes the size and leaves everything else somebody chose as it is.
fn save_size(db: &Connection, id: &str, size: &str, at: i64) -> Result<()> {
    let saved: Option<String> = db
        .query_row(
            "SELECT preferences_json FROM user_preferences WHERE user_id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    let mut preferences: Preferences = saved
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default();
    preferences.subtitles.size = match size {
        "S" => Size::S,
        "L" => Size::L,
        "XL" => Size::Xl,
        _ => Size::M,
    };
    let json = serde_json::to_string(&preferences).map_err(|error| failed(error.to_string()))?;
    db.execute(
        "INSERT INTO user_preferences (user_id, preferences_json, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT (user_id) DO UPDATE SET preferences_json = excluded.preferences_json,
           updated_at = excluded.updated_at",
        params![id, json, at],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table made later must not be forgotten when somebody gets another id.
    #[test]
    fn every_table_about_people_is_known() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::db::prepare(&mut db).unwrap();
        let found: Vec<(String, String)> = db
            .prepare(
                "SELECT t.name, f.\"from\" FROM sqlite_schema t, pragma_foreign_key_list(t.name) f
                 WHERE t.type = 'table' AND f.\"table\" = 'users'
                 UNION
                 SELECT t.name, c.name FROM sqlite_schema t, pragma_table_info(t.name) c
                 WHERE t.type = 'table' AND c.name IN ('user_id', 'invited_by', 'created_by')",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(found.len() > USER_COLUMNS.len());
        for (table, column) in &found {
            let known = USER_COLUMNS.contains(&(table.as_str(), column.as_str()));
            assert!(known || table == "app_logins", "{table}.{column}");
        }
    }
}
