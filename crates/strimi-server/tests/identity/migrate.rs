use std::{fs, path::Path, process::Command};

use rusqlite::{Connection, params};
use serde_json::{Value, json};
use strimi_server::{
    db::Db,
    util::{encode, hex, now, now_ms, sha256},
};
use tempfile::TempDir;

use crate::{
    authenticator::Authenticator,
    world::{World, config},
};

const ACCOUNT: &str = "eefd153e8d774a98945ea6cff3379038";

/// The tables of the first Strimi that people come over from.
const OLD: &str = "
  PRAGMA journal_mode = WAL;
  CREATE TABLE invites (hash TEXT PRIMARY KEY, label TEXT, expires INTEGER NOT NULL, claim TEXT,
    claimed_at INTEGER, redeemed_at INTEGER, is_owner INTEGER NOT NULL DEFAULT 0,
    unlimited INTEGER NOT NULL DEFAULT 0, created_by TEXT);
  CREATE TABLE friends (id TEXT PRIMARY KEY, name TEXT NOT NULL, jellyfin_user_id TEXT UNIQUE,
    credential_id TEXT UNIQUE, public_key BLOB, counter INTEGER, revoked_at INTEGER,
    invite TEXT UNIQUE REFERENCES invites(hash), timezone TEXT DEFAULT 'UTC',
    connection_generation INTEGER DEFAULT 0, device_limit INTEGER DEFAULT 5,
    is_owner INTEGER NOT NULL DEFAULT 0, is_admin INTEGER NOT NULL DEFAULT 0, invited_by TEXT);
  CREATE TABLE subtitle_prefs (friend TEXT PRIMARY KEY, size TEXT, revision INTEGER NOT NULL
    DEFAULT 0, updated_at INTEGER NOT NULL);
  CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
  CREATE TABLE push_subscriptions (endpoint TEXT PRIMARY KEY, friend TEXT NOT NULL,
    session TEXT NOT NULL, p256dh TEXT NOT NULL, auth TEXT NOT NULL,
    notify_new_releases INTEGER NOT NULL, created INTEGER NOT NULL);";

struct Old {
    owner: Authenticator,
    ada: Authenticator,
    vapid_public: String,
}

fn user_id(name: &str) -> String {
    encode(&sha256(name.as_bytes()))
}

fn write_old(file: &Path) -> Old {
    let db = Connection::open(file).unwrap();
    db.execute_batch(OLD).unwrap();
    let day = 86_400_000;
    let invite = |token: &str, expires: i64, redeemed: Option<i64>| {
        let hash = hex(&sha256(token.as_bytes()));
        db.execute(
            "INSERT INTO invites (hash, label, expires, redeemed_at, created_by)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![hash, token, expires, redeemed, user_id("Timi")],
        )
        .unwrap();
        hash
    };
    let used = invite("used", now_ms() + day, Some(1_760_000_000_123));
    invite("open", now_ms() + day, None);
    invite("late", now_ms() - day, None);

    let mut keys = [(); 3].map(|()| Authenticator::new());
    let people = [
        ("Timi", 1, 0, None, Some(ACCOUNT), None, None),
        ("Ada", 0, 1, Some(3), Some("jf-ada"), Some(&used), None),
        ("Gone", 0, 0, Some(5), None, None, Some(1)),
    ];
    for (key, person) in keys.iter_mut().zip(people) {
        let (name, owner, admin, limit, account, invite, revoked) = person;
        let id = user_id(name);
        key.user_handle = Some(id.clone());
        let inviter = (name == "Ada").then(|| user_id("Timi"));
        db.execute(
            "INSERT INTO friends (id, name, jellyfin_user_id, credential_id, public_key, counter,
               revoked_at, invite, timezone, device_limit, is_owner, is_admin, invited_by)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, 'Europe/London', ?8, ?9, ?10, ?11)",
            params![
                id,
                name,
                account,
                key.id,
                key.cose_key(),
                revoked,
                invite,
                limit,
                owner,
                admin,
                inviter
            ],
        )
        .unwrap();
    }
    let [owner, ada, _] = keys;

    let secret = p256::SecretKey::from_slice(&[9; 32]).unwrap();
    let vapid_public = encode(secret.public_key().to_sec1_point_bytes().as_slice());
    let pair = json!({ "publicKey": vapid_public, "privateKey": encode(&secret.to_bytes()) });
    db.execute("INSERT INTO meta VALUES ('vapid', ?1)", [pair.to_string()])
        .unwrap();
    for (name, everything) in [("Timi", 0), ("Timi", 1), ("Ada", 0), ("Gone", 1)] {
        db.execute(
            "INSERT INTO push_subscriptions VALUES (?1, ?2, 'old-session', ?3, ?4, ?5, ?6)",
            params![
                format!("https://fcm.googleapis.com/fcm/send/{name}{everything}"),
                user_id(name),
                vapid_public,
                encode(&[1; 16]),
                everything,
                now_ms()
            ],
        )
        .unwrap();
    }
    for (name, size) in [("Ada", "XL"), ("Gone", "S")] {
        db.execute(
            "INSERT INTO subtitle_prefs VALUES (?1, ?2, 1, 1)",
            [&user_id(name), size],
        )
        .unwrap();
    }
    Old {
        owner,
        ada,
        vapid_public,
    }
}

trait PointBytes {
    fn to_sec1_point_bytes(&self) -> Vec<u8>;
}

impl PointBytes for p256::PublicKey {
    fn to_sec1_point_bytes(&self) -> Vec<u8> {
        use p256::elliptic_curve::sec1::ToSec1Point;
        self.to_sec1_point(false).as_bytes().to_vec()
    }
}

/// Runs the program itself, as somebody would on the day.
fn migrate(source: &Path, data: &Path, extra: &[&str]) -> Value {
    let run = Command::new(env!("CARGO_BIN_EXE_strimi-server"))
        .arg("migrate-v1")
        .args([Path::new("--source"), source, Path::new("--data-dir"), data])
        .args(extra)
        .env_clear()
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{errors}");
    serde_json::from_slice(&run.stdout).unwrap()
}

fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .map(|path| (path.display().to_string(), fs::read(&path).unwrap()))
        .collect();
    files.sort();
    files
}

fn expected(dry_run: bool) -> Value {
    json!({ "dryRun": dry_run, "sourceFriends": 2, "migratedUsers": 2, "migratedPasskeys": 2,
        "migratedInvites": 1, "migratedPushSubscriptions": 3, "migratedSubtitlePrefs": 1 })
}

fn dump(db: &Connection) -> String {
    let one = |sql: &str| -> String { db.query_row(sql, [], |row| row.get(0)).unwrap() };
    [
        "SELECT json_group_array(json_array(id, name, role, created_at, is_admin, invited_by,
           device_limit, timezone, upstream_user_id, alert_mode)) FROM users",
        "SELECT json_group_array(json_array(id, user_id, credential_id, hex(public_key_cose),
           sign_count, label)) FROM passkeys",
        "SELECT json_group_array(json_array(hex(hash), label, created_by, expires_at)) FROM invites",
        "SELECT json_group_array(json_array(endpoint, user_id, session_id, created_at))
           FROM push_subscriptions",
        "SELECT json_group_array(json_array(user_id, preferences_json)) FROM user_preferences",
    ]
    .map(one)
    .join("\n")
}

#[tokio::test]
async fn everybody_comes_over_and_signs_in_with_the_passkey_they_have() {
    let old_dir = tempfile::tempdir().unwrap();
    let source = old_dir.path().join("strimi.db");
    let mut old = write_old(&source);
    let before = files(old_dir.path());
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");

    assert_eq!(migrate(&source, &data, &["--dry-run"]), expected(true));
    assert!(!data.exists(), "a rehearsal leaves no mark");
    assert_eq!(migrate(&source, &data, &[]), expected(false));
    let first = dump(&Connection::open(data.join("strimi.db")).unwrap());
    assert_eq!(migrate(&source, &data, &[]), expected(false));
    assert_eq!(
        dump(&Connection::open(data.join("strimi.db")).unwrap()),
        first
    );
    assert_eq!(files(old_dir.path()), before, "the source is only read");

    let world = World::open(dir, |_| {}).await;
    let mut timi = world.browser();
    let (status, answer) = timi.login(&mut old.owner).await;
    assert_eq!(status, 200, "{answer}");
    let expected = json!({ "id": user_id("Timi"), "name": "Timi", "role": "owner", "isOwner": true,
        "isAdmin": false, "deviceLimit": null, "alertMode": "all", "timezone": "Europe/London" });
    assert_eq!(answer["user"], expected);
    let mut ada = world.browser();
    let (_, answer) = ada.login(&mut old.ada).await;
    let me = &answer["user"];
    assert_eq!(
        (&me["isAdmin"], &me["deviceLimit"]),
        (&json!(true), &json!(3))
    );
    assert_eq!(me["alertMode"], "mine");
    let (_, preferences) = ada.get("/api/preferences").await;
    assert_eq!(preferences["subtitles"]["size"], "XL");
    assert_eq!(preferences["subtitles"]["lift"], 4);
    let joined = "SELECT created_at FROM users WHERE name = 'Ada'";
    assert_eq!(world.one::<i64>(joined), 1_760_000_000);

    // Links that were already sent still work, and so do subscriptions.
    let (status, invite) = ada.get("/api/invites/open").await;
    assert_eq!((status, &invite["label"]), (200, &json!("open")));
    let left = invite["expiresAt"].as_i64().unwrap() - now();
    assert!((86_000..=86_400).contains(&left), "{left}");
    let (_, key) = ada.get("/api/push/public-key").await;
    assert_eq!(key["publicKey"], json!(old.vapid_public));
}

#[tokio::test]
async fn somebody_who_was_here_already_keeps_what_they_have() {
    let old_dir = tempfile::tempdir().unwrap();
    let source = old_dir.path().join("strimi.db");
    let mut old = write_old(&source);
    // The old server is still running, and what it just wrote is in its log.
    let live = Connection::open(&source).unwrap();
    live.execute("UPDATE friends SET timezone = 'Africa/Lagos'", [])
        .unwrap();
    let dir: TempDir = tempfile::tempdir().unwrap();
    let data = config(&dir).data_dir;
    let db = Db::open(&data).unwrap();
    db.write(|db| {
        // Handed over earlier, so known here under another id.
        db.execute_batch(&format!(
            "INSERT INTO users (id, name, role, created_at, upstream_user_id)
               VALUES ('made-here', 'Timi', 'friend', 5, '{ACCOUNT}');
             INSERT INTO sessions (id, token_hash, user_id, user_epoch, created_at, expires_at)
               VALUES ('session', x'01', 'made-here', 0, 5, {});
             INSERT INTO watch_progress (user_id, item_id, title, position_ms, duration_ms,
               updated_at) VALUES ('made-here', 'item', 'Harbour Lights', 7, 9, 5);
             INSERT INTO user_preferences VALUES ('made-here', '{{\"theme\":\"light\"}}', 5);",
            now() + 1000
        ))?;
        Ok(())
    })
    .await
    .unwrap();
    drop(db);
    let before = dump(&Connection::open(data.join("strimi.db")).unwrap());
    assert_eq!(migrate(&source, &data, &["--dry-run"]), expected(true));
    assert_eq!(
        dump(&Connection::open(data.join("strimi.db")).unwrap()),
        before
    );
    assert_eq!(migrate(&source, &data, &[]), expected(false));

    let world = World::open(dir, |_| {}).await;
    assert_eq!(world.one::<i64>("SELECT COUNT(*) FROM users"), 2);
    let timi = user_id("Timi");
    for table in ["sessions", "watch_progress", "user_preferences"] {
        assert_eq!(
            world.one::<String>(&format!("SELECT user_id FROM {table} LIMIT 1")),
            timi
        );
    }
    assert_eq!(world.browser().login(&mut old.owner).await.0, 200);
    let zone = "SELECT timezone FROM users WHERE name = 'Timi'";
    assert_eq!(world.one::<String>(zone), "Africa/Lagos");

    // Somebody who lost their place here does not get it back by doing it again.
    let mut owner = world.browser();
    owner.login(&mut old.owner).await;
    let revoke = format!("/api/manage/friends/{}/revoke", user_id("Ada"));
    assert_eq!(owner.post(&revoke, json!({})).await.0, 200);
    let again = migrate(&source, &data, &[]);
    assert_eq!(
        (&again["sourceFriends"], &again["migratedUsers"]),
        (&json!(2), &json!(1))
    );
    assert_eq!(world.browser().login(&mut old.ada).await.0, 401);
}
