CREATE TABLE users (
  id               TEXT PRIMARY KEY,
  name             TEXT NOT NULL,
  role             TEXT NOT NULL CHECK (role IN ('owner', 'friend', 'guest')),
  revocation_epoch INTEGER NOT NULL DEFAULT 0,
  created_at       INTEGER NOT NULL
) STRICT;

CREATE TABLE sign_in_codes (
  code_hash  BLOB PRIMARY KEY,
  user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  expires_at INTEGER NOT NULL,
  used_at    INTEGER
) STRICT;

CREATE TABLE sessions (
  id               TEXT PRIMARY KEY,
  token_hash       BLOB NOT NULL UNIQUE,
  user_id          TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  -- The user epoch this session was opened under. A later epoch ends it.
  user_epoch       INTEGER NOT NULL,
  revocation_epoch INTEGER NOT NULL DEFAULT 0,
  created_at       INTEGER NOT NULL,
  expires_at       INTEGER NOT NULL,
  revoked_at       INTEGER
) STRICT;
CREATE INDEX sessions_by_user ON sessions (user_id);

CREATE TABLE signing_keys (
  kid        TEXT PRIMARY KEY,
  secret     BLOB NOT NULL,
  created_at INTEGER NOT NULL,
  -- A retired key signs nothing new, and still verifies until it is deleted.
  retired_at INTEGER
) STRICT;

CREATE TABLE watch_leases (
  lease_id          TEXT PRIMARY KEY,
  user_id           TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  session_id        TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
  user_epoch        INTEGER NOT NULL,
  session_epoch     INTEGER NOT NULL,
  item_id           TEXT NOT NULL,
  generation        INTEGER NOT NULL,
  -- Which opaque handles stand for the master playlist, tracks, fonts and tiles.
  resource_map_json TEXT NOT NULL,
  device_id         TEXT NOT NULL,
  play_session_id   TEXT NOT NULL CHECK (play_session_id <> ''),
  created_at        INTEGER NOT NULL,
  expires_at        INTEGER NOT NULL,
  revoked_at        INTEGER
) STRICT;
CREATE INDEX watch_leases_by_user ON watch_leases (user_id, item_id);

-- What each opaque handle resolves to. A long film has thousands of segments,
-- so they are indexed rows here and not one JSON value parsed on every request.
CREATE TABLE lease_resources (
  lease_id      TEXT NOT NULL REFERENCES watch_leases (lease_id) ON DELETE CASCADE,
  generation    INTEGER NOT NULL,
  handle        TEXT NOT NULL,
  kind          TEXT NOT NULL CHECK (kind IN ('playlist', 'text', 'segment', 'font', 'image')),
  upstream_path TEXT NOT NULL,
  PRIMARY KEY (lease_id, generation, handle)
) STRICT, WITHOUT ROWID;

-- Encodings that still have to be stopped upstream. Kept until it succeeds.
CREATE TABLE encoding_stops (
  device_id       TEXT NOT NULL CHECK (device_id <> ''),
  play_session_id TEXT NOT NULL CHECK (play_session_id <> ''),
  attempts        INTEGER NOT NULL DEFAULT 0,
  next_attempt_at INTEGER NOT NULL,
  PRIMARY KEY (device_id, play_session_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE user_preferences (
  user_id          TEXT PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
  preferences_json TEXT NOT NULL,
  updated_at       INTEGER NOT NULL
) STRICT;

CREATE TABLE watch_progress (
  user_id     TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  item_id     TEXT NOT NULL,
  title       TEXT NOT NULL,
  position_ms INTEGER NOT NULL CHECK (position_ms >= 0),
  duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
  updated_at  INTEGER NOT NULL,
  PRIMARY KEY (user_id, item_id)
) STRICT, WITHOUT ROWID;
