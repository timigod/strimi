-- Millisecond timestamps keep same-second comparisons accurate against fractional media server dates.
ALTER TABLE playback_reports ADD COLUMN at_ms INTEGER NOT NULL DEFAULT 0;
UPDATE playback_reports SET at_ms = at * 1000 WHERE at_ms = 0;
ALTER TABLE watch_progress ADD COLUMN updated_at_ms INTEGER NOT NULL DEFAULT 0;
UPDATE watch_progress SET updated_at_ms = updated_at * 1000 WHERE updated_at_ms = 0;
