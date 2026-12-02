-- Aergia local SQLite schema, migration 0002 (Login Workflow Configuration, T11).
-- This mirrors contracts/db-schema/v2.sql verbatim; keep both in sync.
CREATE TABLE login_configs (
    site_id INTEGER PRIMARY KEY REFERENCES sites(id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE
);
