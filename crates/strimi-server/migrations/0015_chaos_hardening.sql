CREATE TABLE media_reports (
  id TEXT PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  media_type TEXT NOT NULL CHECK (media_type IN ('movie','tv')),
  tmdb_id INTEGER NOT NULL,
  season_number INTEGER,
  episode_number INTEGER,
  reason TEXT NOT NULL,
  note TEXT,
  position_ms INTEGER,
  created_at INTEGER NOT NULL,
  resolved_at INTEGER
) STRICT;
CREATE INDEX open_reports ON media_reports(media_type, tmdb_id) WHERE resolved_at IS NULL;

ALTER TABLE watch_leases ADD COLUMN played_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE watch_leases ADD COLUMN sampled_at_ms INTEGER;
ALTER TABLE watch_leases ADD COLUMN runtime_ms INTEGER;
ALTER TABLE watch_leases ADD COLUMN movie_tmdb_id INTEGER;
ALTER TABLE watch_leases ADD COLUMN pre_state_json TEXT;
ALTER TABLE watch_leases ADD COLUMN series_id TEXT;
ALTER TABLE watch_leases ADD COLUMN item_kind TEXT;
ALTER TABLE watch_progress ADD COLUMN played_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE watch_progress ADD COLUMN finished INTEGER;
ALTER TABLE watch_progress ADD COLUMN lease_id TEXT;
ALTER TABLE diary_finishes ADD COLUMN movie_tmdb_id INTEGER;
ALTER TABLE diary_finishes ADD COLUMN pre_state_json TEXT;

-- An upstream request may still name someone who withdrew their share here.
CREATE TABLE request_withdrawals (
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  media_type TEXT NOT NULL,
  tmdb_id INTEGER NOT NULL,
  withdrawn_at INTEGER NOT NULL,
  PRIMARY KEY (user_id, media_type, tmdb_id)
) STRICT, WITHOUT ROWID;
