-- Films from an imported table that the catalog did not know. A long table takes
-- more than one go, and the next go must not spend its lookups on these again.
CREATE TABLE catalog_import_misses (
  -- The name in small letters.
  title_key  TEXT NOT NULL,
  -- Empty when the table gave none.
  year       TEXT NOT NULL,
  expires_at INTEGER NOT NULL,
  PRIMARY KEY (title_key, year)
) STRICT, WITHOUT ROWID;
