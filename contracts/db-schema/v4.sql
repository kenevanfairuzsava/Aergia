-- Aergia local SQLite schema, contract version 4.
-- Additive to v3.sql, for T26 (Site Compliance Guard): one new table,
-- deliberately separate from allowlist_entries (T09) rather than a second
-- column on it, so the two flags are genuinely independent (AC-3). This
-- is the canonical copy of the change; it is mirrored verbatim into
-- core/migrations/0004_compliance_flags.sql, which rusqlite_migration
-- applies at runtime on top of v3's tables. If the schema changes, update
-- both files and record a new contract version.

-- A site with no row here is not prohibited -- the opposite default from
-- allowlist_entries, since most sites are never flagged at all.
CREATE TABLE compliance_flags (
    site_id INTEGER PRIMARY KEY REFERENCES sites(id) ON DELETE CASCADE,
    prohibited INTEGER NOT NULL DEFAULT 0 CHECK (prohibited IN (0, 1))
);
