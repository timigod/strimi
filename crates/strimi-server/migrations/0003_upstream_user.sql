-- Who somebody is on the media server. Empty for people who exist only here,
-- such as guests in a demo. One account there is never two people here.
ALTER TABLE users ADD COLUMN upstream_user_id TEXT;
CREATE UNIQUE INDEX users_by_upstream_user ON users (upstream_user_id);

-- The name the media server knows this browser by.
ALTER TABLE sessions ADD COLUMN upstream_device_id TEXT;
UPDATE sessions SET upstream_device_id = 'strimi-' || id;

-- What the media server is told about a lease, as it was when it opened.
ALTER TABLE watch_leases ADD COLUMN upstream_user_id TEXT;
ALTER TABLE watch_leases ADD COLUMN media_source_id TEXT NOT NULL DEFAULT '';
-- And where its player last said it was.
ALTER TABLE watch_leases ADD COLUMN position_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE watch_leases ADD COLUMN paused INTEGER NOT NULL DEFAULT 0;
ALTER TABLE watch_leases ADD COLUMN watched INTEGER NOT NULL DEFAULT 0;

ALTER TABLE encoding_stops ADD COLUMN upstream_user_id TEXT;

-- What the media server still has to hear, oldest first. A lease starts once
-- and stops once, and only its latest place is worth sending.
CREATE TABLE playback_reports (
  seq              INTEGER PRIMARY KEY AUTOINCREMENT,
  lease_id         TEXT NOT NULL,
  step             TEXT NOT NULL CHECK (step IN ('start', 'progress', 'stop')),
  upstream_user_id TEXT,
  device_id        TEXT NOT NULL,
  item_id          TEXT NOT NULL,
  media_source_id  TEXT NOT NULL,
  play_session_id  TEXT NOT NULL,
  position_ms      INTEGER NOT NULL,
  paused           INTEGER NOT NULL,
  event            TEXT NOT NULL CHECK (event IN ('timeupdate', 'pause', 'unpause')),
  watched          INTEGER NOT NULL,
  -- Whether this person's own place has to be written as well.
  saves_place      INTEGER NOT NULL,
  at               INTEGER NOT NULL,
  -- Goes up when a newer place takes over a row that is just being sent.
  revision         INTEGER NOT NULL DEFAULT 0,
  attempts         INTEGER NOT NULL DEFAULT 0,
  next_attempt_at  INTEGER NOT NULL,
  UNIQUE (lease_id, step)
) STRICT;
