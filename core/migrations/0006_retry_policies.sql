-- Migration 0006: per-site retry policy for scheduled runs (T25).

-- A site with no row here gets the default below (0 retries): adding
-- this feature never changes the behavior of a site nobody has
-- configured a policy for.
CREATE TABLE retry_policies (
    site_id INTEGER PRIMARY KEY REFERENCES sites(id) ON DELETE CASCADE,
    max_retries INTEGER NOT NULL DEFAULT 0 CHECK (max_retries >= 0),
    retry_delay_seconds INTEGER NOT NULL DEFAULT 60 CHECK (retry_delay_seconds >= 0)
);
