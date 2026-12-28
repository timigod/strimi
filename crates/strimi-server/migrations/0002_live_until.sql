-- When a lease lapses unless its player is heard from again. A page that was
-- killed never says that it stopped, so silence has to end its stream.
ALTER TABLE watch_leases ADD COLUMN live_until INTEGER NOT NULL DEFAULT 0;
