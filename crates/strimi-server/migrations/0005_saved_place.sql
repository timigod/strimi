-- Remembers the last place this lease confirmed on the media server, so a
-- same-second retry can tell our own earlier save apart from another app's.
ALTER TABLE watch_leases ADD COLUMN saved_at INTEGER;
ALTER TABLE watch_leases ADD COLUMN saved_ticks INTEGER;
