-- Films somebody watched on a TV or in another app. What the media server knew
-- about the film before they began, so that "Not me" can put it back.
ALTER TABLE diary_entries ADD COLUMN pre_state_json TEXT;
ALTER TABLE diary_entries ADD COLUMN restore_pending INTEGER NOT NULL DEFAULT 0
  CHECK (restore_pending IN (0, 1));
ALTER TABLE diary_entries ADD COLUMN restore_attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE diary_entries ADD COLUMN restore_after INTEGER NOT NULL DEFAULT 0;
CREATE INDEX diary_entries_to_restore ON diary_entries (restore_after)
  WHERE restore_pending = 1;

-- Viewings somebody said were not theirs. None of them is ever written down again.
CREATE TABLE suppressed_sessions (
  user_id          TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  upstream_item_id TEXT NOT NULL,
  play_session_id  TEXT NOT NULL,
  created_at       INTEGER NOT NULL,
  PRIMARY KEY (user_id, upstream_item_id, play_session_id)
) STRICT, WITHOUT ROWID;
