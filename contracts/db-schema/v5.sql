-- Aergia local SQLite schema, contract version 5.
-- Additive to v4.sql, for T30 (Multiple Site/Account Profiles): one new
-- single-row table. This is the canonical copy of the change; it is
-- mirrored verbatim into core/migrations/0005_app_state.sql, which
-- rusqlite_migration applies at runtime on top of v4's tables. If the
-- schema changes, update both files and record a new contract version.

-- A single row holding which account the UI currently treats as "the
-- active profile" -- not a second source of truth for site/account data
-- itself (that stays in sites/accounts), just which one the Schedules
-- and History views should scope their default to. NULL means no
-- profile is active (show everything, the pre-T30 behavior).
CREATE TABLE app_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    active_account_id INTEGER REFERENCES accounts(id) ON DELETE SET NULL
);
INSERT INTO app_state (id, active_account_id) VALUES (1, NULL);
