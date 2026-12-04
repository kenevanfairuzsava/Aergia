-- Aergia local SQLite schema, contract version 6.
-- Additive to v5.sql, for T25 (Failure Retry Policy): one new table.
-- This is the canonical copy of the change; it is mirrored verbatim
-- into core/migrations/0006_retry_policies.sql, which rusqlite_migration
-- applies at runtime on top of v5's tables. If the schema changes,
-- update both files and record a new contract version.

-- A site with no row here gets the default below (0 retries): adding
-- this feature never changes the behavior of a site nobody has
-- configured a policy for.
CREATE TABLE retry_policies (
    site_id INTEGER PRIMARY KEY REFERENCES sites(id) ON DELETE CASCADE,
    max_retries INTEGER NOT NULL DEFAULT 0 CHECK (max_retries >= 0),
    retry_delay_seconds INTEGER NOT NULL DEFAULT 60 CHECK (retry_delay_seconds >= 0)
);
