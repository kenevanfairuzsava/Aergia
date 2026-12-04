-- Migration 0004: Site Compliance Guard (T26).

-- A site with no row here is not prohibited -- the opposite default from
-- allowlist_entries, since most sites are never flagged at all.
CREATE TABLE compliance_flags (
    site_id INTEGER PRIMARY KEY REFERENCES sites(id) ON DELETE CASCADE,
    prohibited INTEGER NOT NULL DEFAULT 0 CHECK (prohibited IN (0, 1))
);
