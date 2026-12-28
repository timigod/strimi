-- Marks whether a lease has recorded real playback movement after opening, so
-- closing an unmoved resumed tab never overwrites a newer place from another app.
ALTER TABLE watch_leases ADD COLUMN has_progress INTEGER NOT NULL DEFAULT 0;
