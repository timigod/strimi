use std::{fs, path::Path, process::Command};

use rusqlite::{Connection, params};
use serde_json::{Value, json};
use strimi_server::{
    config::Secret,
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
    notify_new_releases INTEGER NOT NULL, created INTEGER NOT NULL);
  CREATE TABLE continue_dismissals (id TEXT PRIMARY KEY, friend TEXT NOT NULL,
    media_type TEXT NOT NULL, tmdb_id INTEGER, item_id TEXT NOT NULL, series_id TEXT,
    previous_ticks INTEGER NOT NULL, previous_played_at INTEGER NOT NULL DEFAULT 0,
    dismissed_at INTEGER NOT NULL, operation_id TEXT NOT NULL, undone_at INTEGER,
    confirmed INTEGER NOT NULL DEFAULT 1);
  CREATE TABLE diary_entries (id TEXT PRIMARY KEY, friend TEXT NOT NULL, tmdb_id INTEGER NOT NULL,
    media_type TEXT NOT NULL DEFAULT 'movie', title TEXT NOT NULL, year TEXT, poster TEXT,
    jellyfin_item_id TEXT, play_session_id TEXT, device_name TEXT, watched_date TEXT NOT NULL,
    rating REAL, liked INTEGER NOT NULL DEFAULT 0, rewatch INTEGER NOT NULL DEFAULT 0,
    review_ciphertext BLOB, review_iv BLOB, review_tag BLOB,
    contains_spoilers INTEGER NOT NULL DEFAULT 0, review_published INTEGER NOT NULL DEFAULT 0,
    remote_entry_id TEXT, remote_status TEXT NOT NULL DEFAULT 'local', remote_error TEXT,
    undone_at INTEGER, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
    dismissed_at INTEGER);
  CREATE TABLE wishes (friend TEXT NOT NULL, media_type TEXT NOT NULL, tmdb_id INTEGER NOT NULL,
    done_at INTEGER, created_at INTEGER NOT NULL DEFAULT 0, active INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (friend, media_type, tmdb_id));
  CREATE TABLE retired_orders (media_type TEXT NOT NULL, tmdb_id INTEGER NOT NULL,
    retired_at INTEGER NOT NULL, PRIMARY KEY (media_type, tmdb_id));
  CREATE TABLE external_requesters (friend TEXT NOT NULL, media_type TEXT NOT NULL,
    tmdb_id INTEGER NOT NULL, added_at INTEGER NOT NULL DEFAULT 0,
    retired_at INTEGER NOT NULL DEFAULT -1, PRIMARY KEY (friend, media_type, tmdb_id));";

/// What sealed the reviews over there.
const REVIEW_KEY: [u8; 32] = [5; 32];

fn write_media(db: &Connection) {
    use aes_gcm::{
        Aes256Gcm, KeyInit,
        aead::{Aead, Nonce, Payload},
    };
    let (ada, gone) = (user_id("Ada"), user_id("Gone"));
    let aad = json!(["diary", ada, "reviewed", 1, 1]).to_string();
    let payload = Payload {
        msg: "Loved the harbour.".as_bytes(),
        aad: aad.as_bytes(),
    };
    let nonce = Nonce::<Aes256Gcm>::from([3; 12]);
    let sealed = Aes256Gcm::new(&REVIEW_KEY.into())
        .encrypt(&nonce, payload)
        .unwrap();
    let (text, tag) = sealed.split_at(sealed.len() - 16);
    db.execute(
        "INSERT INTO diary_entries (id, friend, tmdb_id, title, year, poster, jellyfin_item_id,
           play_session_id, watched_date, rating, liked, review_ciphertext, review_iv, review_tag,
           review_published, remote_entry_id, remote_status, created_at, updated_at)
         VALUES ('reviewed', ?1, 603, 'Harbour Lights', '1999',
           'https://image.tmdb.org/t/p/w342/abc.jpg', 'item', 'play', '2026-12-01', 4.5, 1, ?2, ?3,
           ?4, 1, 'far', 'published', 1764547200123, 1764547200123)",
        params![ada, text, &nonce[..], tag],
    )
    .unwrap();
    db.execute_batch(&format!(
        "INSERT INTO diary_entries (id, friend, tmdb_id, title, watched_date, remote_status,
           created_at, updated_at, undone_at) VALUES
           ('plain', '{ada}', 604, 'Slow River', '2026-12-02', 'retry', 5000, 5000, NULL),
           ('undone', '{ada}', 605, 'Not This', '2026-12-02', 'local', 5000, 5000, 6000),
           ('theirs', '{gone}', 606, 'Nor This', '2026-12-02', 'local', 5000, 5000, NULL);
         INSERT INTO wishes VALUES ('{ada}', 'movie', 700, NULL, 7000, 1),
           ('{ada}', 'movie', 701, NULL, 7000, 0), ('{gone}', 'movie', 700, NULL, 7000, 1);
         INSERT INTO external_requesters VALUES ('{ada}', 'tv', 800, 8000, -1),
           ('{ada}', 'tv', 801, 8000, 9000), ('{ada}', 'tv', 802, 8000, -1);
         INSERT INTO retired_orders VALUES ('tv', 802, 8500);
         INSERT INTO continue_dismissals VALUES
           ('off', '{ada}', 'tv', 800, 'episode', 'series', 77, 1111, 2222, 'op', NULL, 1),
           ('back', '{ada}', 'movie', 603, 'item', NULL, 77, 1111, 2222, 'op2', 3333, 1);"
    ))
    .unwrap();
}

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
    write_media(&db);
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

/// The same with the key that seals sign-ins for apps.
fn migrate_logins(source: &Path, data: &Path, key: &[u8; 32]) {
    let run = Command::new(env!("CARGO_BIN_EXE_strimi-server"))
        .arg("migrate-v1")
        .args([Path::new("--source"), source, Path::new("--data-dir"), data])
        .env_clear()
        .env("STRIMI_CREDENTIAL_KEY", hex(key))
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{errors}");
}

/// The same with the key to the reviews.
fn migrate_reviews(source: &Path, data: &Path) -> Value {
    let run = Command::new(env!("CARGO_BIN_EXE_strimi-server"))
        .arg("migrate-v1")
        .args([Path::new("--source"), source, Path::new("--data-dir"), data])
        .env_clear()
        .env("STRIMI_V1_CREDENTIAL_KEY", hex(&REVIEW_KEY))
        .output()
        .unwrap();
    assert!(run.status.success());
    serde_json::from_slice(&run.stdout).unwrap()
}

#[test]
fn diaries_wishes_and_what_was_taken_off_come_over() {
    let old_dir = tempfile::tempdir().unwrap();
    let source = old_dir.path().join("strimi.db");
    write_old(&source);
    let data = tempfile::tempdir().unwrap();
    assert_eq!(migrate(&source, data.path(), &[]), expected(false));
    let db = Connection::open(data.path().join("strimi.db")).unwrap();
    let one = |sql: &str| -> String { db.query_row(sql, [], |row| row.get(0)).unwrap() };
    let entries = "SELECT group_concat(id || ':' || remote_status || ':' || created_at || ':'
        || ifnull(poster, '') || ':' || ifnull(review_text, '-') || ':' || review_published, ' ')
        FROM (SELECT * FROM diary_entries ORDER BY id)";
    assert_eq!(
        one(entries),
        "plain:local:5::-:0 reviewed:synced:1764547200:/api/catalog/image/w342/abc.jpg:-:0"
    );
    assert_eq!(
        one("SELECT group_concat(tmdb_id || ':' || created_at) FROM wishes"),
        "700:7"
    );
    let asked = "SELECT group_concat(tmdb_id || ':' || added_at) FROM external_requesters";
    assert_eq!(one(asked), "800:8");
    let off = "SELECT group_concat(id || ':' || dismissed_at || ':' || confirmed)
        FROM continue_dismissals";
    assert_eq!(one(off), "off:2222:1", "in milliseconds, as before");

    // With the key the review comes along too, even afterwards.
    let summary = migrate_reviews(&source, data.path());
    assert_eq!(summary["reviewsLeftOut"], 0);
    let review = "SELECT review_text || ':' || review_published FROM diary_entries
        WHERE id = 'reviewed'";
    assert_eq!(one(review), "Loved the harbour.:1");
    // And going over it once more without the key does not lose it, nor what
    // somebody changed here since.
    db.execute(
        "UPDATE diary_entries SET rating = 1, updated_at = ?1 WHERE id = 'plain'",
        [now()],
    )
    .unwrap();
    migrate(&source, data.path(), &[]);
    assert_eq!(one(review), "Loved the harbour.:1");
    assert_eq!(
        one("SELECT CAST(rating AS TEXT) FROM diary_entries WHERE id = 'plain'"),
        "1.0"
    );
}

#[test]
fn an_old_database_without_diaries_comes_over_as_well() {
    let old_dir = tempfile::tempdir().unwrap();
    let source = old_dir.path().join("strimi.db");
    write_old(&source);
    Connection::open(&source)
        .unwrap()
        .execute_batch(
            "DROP TABLE diary_entries; DROP TABLE wishes; DROP TABLE external_requesters;
             DROP TABLE retired_orders; DROP TABLE continue_dismissals;",
        )
        .unwrap();
    let data = tempfile::tempdir().unwrap();
    let summary = migrate(&source, data.path(), &[]);
    assert_eq!(summary["migratedUsers"], 2);
    assert_eq!(summary["migratedDiaryEntries"], 0);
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
        "migratedInvites": 1, "migratedPushSubscriptions": 3, "migratedSubtitlePrefs": 1,
        "migratedDiaryEntries": 2, "reviewsLeftOut": 1, "migratedWishes": 1,
        "migratedRequesters": 1, "migratedContinueDismissals": 1 })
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
        "SELECT json_group_array(json_array(id, user_id, tmdb_id, title, poster, watched_date,
           rating, review_text, review_published, remote_entry_id, remote_status, created_at,
           updated_at)) FROM diary_entries",
        "SELECT json_group_array(json_array(user_id, media_type, tmdb_id, created_at, done_at))
           FROM wishes",
        "SELECT json_group_array(json_array(user_id, media_type, tmdb_id, added_at))
           FROM external_requesters",
        "SELECT json_group_array(json_array(id, user_id, item_id, series_id, previous_ticks,
           previous_played_at, dismissed_at, operation_id, confirmed)) FROM continue_dismissals",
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

#[tokio::test]
async fn an_app_sign_in_made_here_still_opens_under_the_old_id() {
    const OWN: [u8; 32] = [7; 32];
    let login = "/api/connect/app-login";
    for (sealed, given, opens) in [
        (None, None, true),
        (Some(OWN), Some(OWN), true),
        // Nobody can read it without the right key, so it is as if there were none.
        (Some(OWN), None, false),
        (Some(OWN), Some([8; 32]), false),
    ] {
        let old_dir = tempfile::tempdir().unwrap();
        let source = old_dir.path().join("strimi.db");
        write_old(&source);
        let world = World::with(|config| {
            config.services.credential_key = sealed.map(Secret);
        })
        .await;
        let mut timi = world.browser();
        let signed_in = world.code_for("Timi", Some(ACCOUNT), &mut timi).await;
        assert_eq!(signed_in.0, 204);
        let (status, made) = timi.post(login, json!({})).await;
        assert_eq!((status, &made["configured"]), (200, &json!(true)));

        let data = world.app.config.data_dir.clone();
        match given {
            Some(key) => migrate_logins(&source, &data, &key),
            None => assert_eq!(migrate(&source, &data, &[]), expected(false)),
        }
        // Still signed in, and known by the old id.
        assert_eq!(timi.id().await, user_id("Timi"));
        let (status, kept) = timi.get(login).await;
        assert_eq!(status, 200, "{kept}");
        if opens {
            assert_eq!(kept, made);
        } else {
            assert_eq!(kept["configured"], false);
            assert_eq!(timi.post(login, json!({})).await.0, 200);
        }
    }
}

#[tokio::test]
async fn an_owner_from_before_has_no_limit_here() {
    let old_dir = tempfile::tempdir().unwrap();
    let source = old_dir.path().join("strimi.db");
    write_old(&source);
    Connection::open(&source)
        .unwrap()
        .execute("UPDATE friends SET device_limit = 5", [])
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let data = config(&dir).data_dir;
    migrate(&source, &data, &[]);
    let db = Connection::open(data.join("strimi.db")).unwrap();
    let limit = |name: &str| -> Option<i64> {
        db.query_row(
            "SELECT device_limit FROM users WHERE name = ?1",
            [name],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert_eq!((limit("Timi"), limit("Ada")), (None, Some(5)));
}

#[tokio::test]
async fn an_invite_that_is_spent_over_there_closes_here_too() {
    let old_dir = tempfile::tempdir().unwrap();
    let source = old_dir.path().join("strimi.db");
    let mut old = write_old(&source);
    let v1 = Connection::open(&source).unwrap();
    let day = 86_400_000;
    let expires = now_ms() + day;
    for (token, expires) in [
        ("redeemed", expires),
        ("deleted", expires),
        ("used-here", expires),
        ("cut-short", expires),
        ("kept", expires),
    ] {
        v1.execute(
            "INSERT INTO invites (hash, label, expires) VALUES (?1, ?2, ?3)",
            params![hex(&sha256(token.as_bytes())), token, expires],
        )
        .unwrap();
    }
    // Old ones with a strange hash were never a reason to stop.
    v1.execute(
        "INSERT INTO invites (hash, expires, redeemed_at) VALUES ('odd', 1, 1)",
        [],
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let data = config(&dir).data_dir;
    assert_eq!(migrate(&source, &data, &[])["migratedInvites"], 6);

    let world = World::open(dir, |_| {}).await;
    let mut owner = world.browser();
    assert_eq!(owner.login(&mut old.owner).await.0, 200);
    let (status, made) = owner
        .post("/api/manage/invites", json!({ "label": "Made here" }))
        .await;
    assert_eq!(status, 201);
    let mut joined = world.browser();
    let token = json!({ "token": "used-here" });
    let (status, _) = joined
        .register(&token, "Newcomer", &mut Authenticator::new())
        .await;
    assert_eq!(status, 200);
    let row = |label: &str| {
        world.one::<String>(&format!(
            "SELECT COALESCE(redeemed_at, '-') || '/' || (cancelled_at IS NOT NULL)
             FROM invites WHERE label = '{label}'"
        ))
    };
    let used_here = row("used-here");

    let change = |sql: &str, token: &str| {
        let hash = hex(&sha256(token.as_bytes()));
        assert_eq!(v1.execute(sql, [hash]).unwrap(), 1);
    };
    change(
        "UPDATE invites SET redeemed_at = 1760000000123 WHERE hash = ?1",
        "redeemed",
    );
    change("DELETE FROM invites WHERE hash = ?1", "deleted");
    change("DELETE FROM invites WHERE hash = ?1", "used-here");
    change(
        "UPDATE invites SET expires = 1000 WHERE hash = ?1",
        "cut-short",
    );
    let before = [row("redeemed"), row("deleted"), row("cut-short")];
    assert_eq!(before, ["-/0", "-/0", "-/0"]);
    migrate(&source, &data, &["--dry-run"]);
    assert_eq!([row("redeemed"), row("deleted"), row("cut-short")], before);
    for _ in 0..2 {
        migrate(&source, &data, &[]);
        let mut visitor = world.browser();
        for token in ["redeemed", "deleted", "cut-short"] {
            let page = visitor.get(&format!("/api/invites/{token}")).await;
            assert_eq!(page.0, 410, "{token}: {}", page.1);
            let body = json!({ "token": token, "name": "Late" });
            let options = "/api/passkeys/register/options";
            assert_eq!(visitor.post(options, body).await.0, 410, "{token}");
        }
        assert_eq!(row("redeemed"), "1760000000/0");
        assert_eq!(
            (row("deleted"), row("cut-short")),
            ("-/1".into(), "-/1".into())
        );
        assert_eq!(row("used-here"), used_here, "what happened here stands");
        for token in ["kept", "open", made["token"].as_str().unwrap()] {
            let path = format!("/api/invites/{token}");
            assert_eq!(visitor.get(&path).await.0, 200, "{token}");
        }
    }
}
