-- People: who may run things, who asked them in, and how many devices they have.
ALTER TABLE users ADD COLUMN is_admin INTEGER NOT NULL DEFAULT 0 CHECK (is_admin IN (0, 1));
ALTER TABLE users ADD COLUMN invited_by TEXT;
-- Empty means no limit.
ALTER TABLE users ADD COLUMN device_limit INTEGER DEFAULT 5 CHECK (device_limit BETWEEN 1 AND 5);
ALTER TABLE users ADD COLUMN timezone TEXT NOT NULL DEFAULT 'UTC';
-- Set when somebody lost their place. The row stays, so nobody else becomes them.
ALTER TABLE users ADD COLUMN revoked_at INTEGER;
ALTER TABLE users ADD COLUMN alert_mode TEXT NOT NULL DEFAULT 'mine'
  CHECK (alert_mode IN ('all', 'mine', 'off'));
-- Whether Strimi made their account on the media server, and so may delete it.
ALTER TABLE users ADD COLUMN upstream_managed INTEGER NOT NULL DEFAULT 0
  CHECK (upstream_managed IN (0, 1));
UPDATE users SET device_limit = NULL WHERE role = 'owner';

ALTER TABLE sessions ADD COLUMN label TEXT NOT NULL DEFAULT 'Browser';
ALTER TABLE sessions ADD COLUMN last_seen_at INTEGER NOT NULL DEFAULT 0;
UPDATE sessions SET last_seen_at = created_at;

-- One person can have many.
CREATE TABLE passkeys (
  id              TEXT PRIMARY KEY,
  user_id         TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  -- In base64url, exactly as a browser names it.
  credential_id   TEXT NOT NULL UNIQUE,
  -- The COSE key as the authenticator wrote it.
  public_key_cose BLOB NOT NULL,
  sign_count      INTEGER NOT NULL DEFAULT 0,
  label           TEXT NOT NULL DEFAULT 'Passkey',
  created_at      INTEGER NOT NULL,
  last_used_at    INTEGER
) STRICT;
CREATE INDEX passkeys_by_user ON passkeys (user_id);

CREATE TABLE invites (
  hash         BLOB PRIMARY KEY,
  label        TEXT,
  created_by   TEXT REFERENCES users (id) ON DELETE SET NULL,
  is_owner     INTEGER NOT NULL DEFAULT 0 CHECK (is_owner IN (0, 1)),
  unlimited    INTEGER NOT NULL DEFAULT 0 CHECK (unlimited IN (0, 1)),
  expires_at   INTEGER NOT NULL,
  -- Held for a moment while an account is being made on the media server.
  claimed_by   TEXT,
  claimed_at   INTEGER,
  redeemed_at  INTEGER,
  cancelled_at INTEGER
) STRICT;

-- What a sign in that is under way has to answer. Each one is used once.
CREATE TABLE webauthn_challenges (
  id           TEXT PRIMARY KEY,
  kind         TEXT NOT NULL
    CHECK (kind IN ('register_invite', 'login', 'add_passkey', 'replace_device')),
  challenge    TEXT NOT NULL,
  payload_json TEXT NOT NULL,
  expires_at   INTEGER NOT NULL
) STRICT;

CREATE TABLE device_add_codes (
  code_hash  BLOB PRIMARY KEY,
  user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  used_at    INTEGER
) STRICT;

-- Kept by name as well, so it still reads right after somebody has gone.
CREATE TABLE access_events (
  id        INTEGER PRIMARY KEY AUTOINCREMENT,
  user_id   TEXT NOT NULL,
  user_name TEXT NOT NULL,
  at        INTEGER NOT NULL,
  event     TEXT NOT NULL
    CHECK (event IN ('sign_in', 'register', 'passkey_added', 'device_removed', 'revoked')),
  ip        TEXT,
  country   TEXT,
  region    TEXT,
  city      TEXT,
  isp       TEXT
) STRICT;
CREATE INDEX access_events_by_user ON access_events (user_id, id);

-- The session is only a name here. One that ran out by itself keeps its alerts.
CREATE TABLE push_subscriptions (
  endpoint   TEXT PRIMARY KEY,
  user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  session_id TEXT NOT NULL,
  p256dh     TEXT NOT NULL,
  auth       TEXT NOT NULL,
  created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX push_subscriptions_by_user ON push_subscriptions (user_id, created_at);

CREATE TABLE share_links (
  token       TEXT PRIMARY KEY,
  created_by  TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  media_type  TEXT NOT NULL CHECK (media_type IN ('movie', 'tv')),
  tmdb_id     INTEGER NOT NULL,
  title       TEXT NOT NULL,
  year        TEXT,
  overview    TEXT,
  poster_path TEXT,
  created_at  INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX share_links_by_title ON share_links (media_type, tmdb_id);

CREATE TABLE server_meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;

-- Accounts on the media server that have to go, because nobody has them any
-- more or because signing up failed halfway. Kept until it succeeds.
CREATE TABLE upstream_removals (
  upstream_user_id TEXT PRIMARY KEY,
  attempts         INTEGER NOT NULL DEFAULT 0,
  next_attempt_at  INTEGER NOT NULL
) STRICT;
