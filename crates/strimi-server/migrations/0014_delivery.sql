ALTER TABLE diary_entries ADD COLUMN review_intent TEXT NOT NULL DEFAULT 'keep'
  CHECK (review_intent IN ('keep', 'publish', 'withdraw'));
UPDATE diary_entries SET review_intent = 'publish'
  WHERE review_published AND review_text IS NOT NULL AND remote_status <> 'synced';
ALTER TABLE diary_entries ADD COLUMN restore_exhausted INTEGER NOT NULL DEFAULT 0;
UPDATE diary_entries SET restore_exhausted = 1
  WHERE undone_at IS NOT NULL AND NOT restore_pending AND restore_attempts >= 5 AND restore_after > 0;

ALTER TABLE watch_leases ADD COLUMN play_method TEXT;
-- One watch can have several distinct encoding sessions. Preserve the delivery
-- sequence, including any unfinished reports from before the upgrade.
CREATE TABLE playback_reports_next (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  lease_id TEXT NOT NULL,
  step TEXT NOT NULL CHECK (step IN ('start', 'progress', 'stop')),
  upstream_user_id TEXT,
  device_id TEXT NOT NULL,
  item_id TEXT NOT NULL,
  media_source_id TEXT NOT NULL,
  play_session_id TEXT NOT NULL,
  position_ms INTEGER NOT NULL,
  paused INTEGER NOT NULL,
  event TEXT NOT NULL CHECK (event IN ('timeupdate', 'pause', 'unpause')),
  watched INTEGER NOT NULL,
  saves_place INTEGER NOT NULL,
  at INTEGER NOT NULL,
  revision INTEGER NOT NULL DEFAULT 0,
  attempts INTEGER NOT NULL DEFAULT 0,
  next_attempt_at INTEGER NOT NULL,
  mark_played INTEGER NOT NULL DEFAULT 0,
  at_ms INTEGER NOT NULL DEFAULT 0,
  generation INTEGER NOT NULL,
  play_method TEXT,
  UNIQUE (lease_id, generation, step)
) STRICT;
INSERT INTO playback_reports_next SELECT r.*, COALESCE(l.generation, 1), NULL
  FROM playback_reports r LEFT JOIN watch_leases l USING (lease_id);
DROP TABLE playback_reports;
ALTER TABLE playback_reports_next RENAME TO playback_reports;
CREATE INDEX reports_in_order ON playback_reports (lease_id, seq);

CREATE TABLE pending_requests (
  user_id TEXT NOT NULL,
  media_type TEXT NOT NULL,
  tmdb_id INTEGER NOT NULL,
  seasons TEXT NOT NULL,
  expected TEXT NOT NULL,
  next_attempt_at INTEGER NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (user_id, media_type, tmdb_id, seasons),
  FOREIGN KEY (user_id, media_type, tmdb_id)
    REFERENCES external_requesters (user_id, media_type, tmdb_id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;
CREATE INDEX pending_by_time ON pending_requests (next_attempt_at);
CREATE INDEX wishes_unresolved ON wishes (user_id, media_type, tmdb_id) WHERE done_at IS NULL;
CREATE TABLE arrival_alerts (
  delivery_id INTEGER PRIMARY KEY AUTOINCREMENT,
  user_id TEXT NOT NULL,
  media_type TEXT NOT NULL,
  tmdb_id INTEGER NOT NULL,
  title TEXT NOT NULL,
  endpoint TEXT NOT NULL REFERENCES push_subscriptions (endpoint) ON DELETE CASCADE,
  attempts INTEGER NOT NULL DEFAULT 0,
  next_attempt_at INTEGER NOT NULL,
  UNIQUE (user_id, media_type, tmdb_id, endpoint),
  FOREIGN KEY (user_id, media_type, tmdb_id)
    REFERENCES wishes (user_id, media_type, tmdb_id) ON DELETE CASCADE
) STRICT;
CREATE INDEX alerts_by_time ON arrival_alerts (next_attempt_at);
