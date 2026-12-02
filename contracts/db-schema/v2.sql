-- Aergia local SQLite schema, contract version 2.
-- Additive to v1.sql, for T11 (Login Workflow Configuration): one new table.
-- This is the canonical copy of the new table; it is mirrored verbatim into
-- core/migrations/0002_login_config.sql, which rusqlite_migration applies at
-- runtime on top of v1's tables. If the schema changes, update both files
-- and record a new contract version.

-- Which stored account (credential) a site's automated login uses. Holds
-- only a reference to accounts.id, never a credential value itself -- the
-- secret stays exactly where T04/T10 put it. ON DELETE CASCADE on both FKs:
-- deleting the site or the chosen account un-configures login for that site
-- rather than leaving a dangling reference.
CREATE TABLE login_configs (
    site_id INTEGER PRIMARY KEY REFERENCES sites(id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE
);
