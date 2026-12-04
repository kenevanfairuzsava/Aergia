-- Migration 0005: active profile selection (T30).

-- A single row holding which account the UI currently treats as "the
-- active profile" -- not a second source of truth for site/account data
-- itself (that stays in sites/accounts), just which one the Schedules
-- and History views should scope their default to. NULL means no
-- profile is active (the pre-T30 behavior: show everything).
CREATE TABLE app_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    active_account_id INTEGER REFERENCES accounts(id) ON DELETE SET NULL
);
INSERT INTO app_state (id, active_account_id) VALUES (1, NULL);
