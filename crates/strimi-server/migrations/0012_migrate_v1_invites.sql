-- Invites that came over from the first Strimi. One that is spent over there
-- has to close here too, and one made here must never be touched by that.
ALTER TABLE invites ADD COLUMN migrated_from_v1 INTEGER NOT NULL DEFAULT 0
  CHECK (migrated_from_v1 IN (0, 1));
