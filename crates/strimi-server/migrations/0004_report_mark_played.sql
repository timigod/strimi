-- Whether a place also has to say that the title was watched. A newer place
-- takes this over from an older one that never arrived.
ALTER TABLE playback_reports ADD COLUMN mark_played INTEGER NOT NULL DEFAULT 0;
UPDATE playback_reports SET mark_played = watched;
