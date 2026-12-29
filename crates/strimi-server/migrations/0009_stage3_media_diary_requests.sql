-- What somebody cleared from Continue Watching. The row stays after an undo and
-- after the title is played again, because it also says they once started it.
-- The three times here are in milliseconds, as the media server's own dates are.
CREATE TABLE continue_dismissals (
  id                 TEXT PRIMARY KEY,
  user_id            TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  media_type         TEXT NOT NULL CHECK (media_type IN ('movie', 'tv')),
  tmdb_id            INTEGER,
  item_id            TEXT NOT NULL,
  series_id          TEXT,
  previous_ticks     INTEGER NOT NULL,
  previous_played_at INTEGER NOT NULL DEFAULT 0,
  dismissed_at       INTEGER NOT NULL,
  -- Everything cleared in one go shares this, and is undone together.
  operation_id       TEXT NOT NULL,
  undone_at          INTEGER,
  -- Zero until the media server has taken the change.
  confirmed          INTEGER NOT NULL DEFAULT 1 CHECK (confirmed IN (0, 1))
) STRICT;
CREATE INDEX continue_dismissals_by_item ON continue_dismissals (user_id, item_id);
CREATE INDEX continue_dismissals_by_operation ON continue_dismissals (user_id, operation_id);

CREATE TABLE diary_entries (
  id                TEXT PRIMARY KEY,
  user_id           TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  tmdb_id           INTEGER NOT NULL,
  media_type        TEXT NOT NULL DEFAULT 'movie' CHECK (media_type IN ('movie', 'tv')),
  title             TEXT NOT NULL,
  year              TEXT,
  poster            TEXT,
  -- Set when Strimi wrote the entry itself, after somebody finished a film.
  item_id           TEXT,
  play_session_id   TEXT,
  device_name       TEXT,
  -- The day where they live, such as 2026-12-29.
  watched_date      TEXT NOT NULL,
  rating            REAL CHECK (rating BETWEEN 0.5 AND 5),
  liked             INTEGER NOT NULL DEFAULT 0 CHECK (liked IN (0, 1)),
  rewatch           INTEGER NOT NULL DEFAULT 0 CHECK (rewatch IN (0, 1)),
  review_text       TEXT,
  contains_spoilers INTEGER NOT NULL DEFAULT 0 CHECK (contains_spoilers IN (0, 1)),
  -- Whether other people here can read the review.
  review_published  INTEGER NOT NULL DEFAULT 0 CHECK (review_published IN (0, 1)),
  remote_entry_id   TEXT,
  remote_status     TEXT NOT NULL DEFAULT 'local'
    CHECK (remote_status IN ('local', 'pending', 'synced', 'failed')),
  remote_error      TEXT,
  undone_at         INTEGER,
  -- They closed the question about this entry without answering it.
  dismissed_at      INTEGER,
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX diary_entries_by_play ON diary_entries (user_id, item_id, play_session_id)
  WHERE item_id IS NOT NULL AND play_session_id IS NOT NULL;
CREATE INDEX diary_entries_by_day ON diary_entries (user_id, watched_date, created_at);
CREATE INDEX diary_entries_by_title ON diary_entries (media_type, tmdb_id);

-- Films somebody just finished. Which film it is has to be asked of the media
-- server, so each one waits here until that worked.
CREATE TABLE diary_finishes (
  user_id         TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  item_id         TEXT NOT NULL,
  play_session_id TEXT NOT NULL,
  finished_at     INTEGER NOT NULL,
  attempts        INTEGER NOT NULL DEFAULT 0,
  next_attempt_at INTEGER NOT NULL,
  PRIMARY KEY (user_id, item_id, play_session_id)
) STRICT, WITHOUT ROWID;

-- Entries whose copy in another diary has to be brought up to date.
CREATE TABLE diary_syncs (
  entry_id        TEXT PRIMARY KEY REFERENCES diary_entries (id) ON DELETE CASCADE,
  -- Goes up with every change, so that one made during a sync is sent as well.
  revision        INTEGER NOT NULL DEFAULT 0,
  attempts        INTEGER NOT NULL DEFAULT 0,
  next_attempt_at INTEGER NOT NULL
) STRICT;

-- Who wants to hear when a title is ready. Asking for one says so too.
CREATE TABLE wishes (
  user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  media_type TEXT NOT NULL CHECK (media_type IN ('movie', 'tv')),
  tmdb_id    INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  -- When it was ready, and they were told.
  done_at    INTEGER,
  PRIMARY KEY (user_id, media_type, tmdb_id)
) STRICT, WITHOUT ROWID;

-- Who asked for a title. Only the owner is ever shown this.
CREATE TABLE external_requesters (
  user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  media_type TEXT NOT NULL CHECK (media_type IN ('movie', 'tv')),
  tmdb_id    INTEGER NOT NULL,
  added_at   INTEGER NOT NULL,
  PRIMARY KEY (user_id, media_type, tmdb_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX external_requesters_by_title ON external_requesters (media_type, tmdb_id, added_at);

-- Sign-ins for apps that want a name and a password, sealed with AES-256-GCM.
CREATE TABLE app_logins (
  user_id             TEXT PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
  username            TEXT NOT NULL,
  password_ciphertext BLOB NOT NULL,
  password_nonce      BLOB NOT NULL,
  generation          INTEGER NOT NULL DEFAULT 1,
  created_at          INTEGER NOT NULL,
  updated_at          INTEGER NOT NULL
) STRICT;

-- A TV let in with its six digits belongs in the list of sign-ins too. What a
-- column may say cannot be changed in place, so the table is made again.
CREATE TABLE access_events_next (
  id        INTEGER PRIMARY KEY AUTOINCREMENT,
  user_id   TEXT NOT NULL,
  user_name TEXT NOT NULL,
  at        INTEGER NOT NULL,
  event     TEXT NOT NULL
    CHECK (event IN ('sign_in', 'register', 'passkey_added', 'device_removed', 'revoked',
      'tv_connected')),
  ip        TEXT,
  country   TEXT,
  region    TEXT,
  city      TEXT,
  isp       TEXT
) STRICT;
INSERT INTO access_events_next SELECT * FROM access_events;
DROP TABLE access_events;
ALTER TABLE access_events_next RENAME TO access_events;
CREATE INDEX access_events_by_user ON access_events (user_id, id);
