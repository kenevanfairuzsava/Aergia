-- Aergia local SQLite schema, contract version 3.
-- Additive to v2.sql, for T21 (Define Check-in Steps): one new nullable
-- column. This is the canonical copy of the change; it is mirrored
-- verbatim into core/migrations/0003_checkin_steps.sql, which
-- rusqlite_migration applies at runtime on top of v2's tables. If the
-- schema changes, update both files and record a new contract version.

-- NULL (the default for every site created before or after this
-- migration) means "no custom check-in sequence" -- the driver falls back
-- to its original single-click-on-checkin_status behavior (AC-3 of T21).
-- When set, it is a JSON array of CheckinStep objects (see
-- contracts/checkin-steps/v1.md), in the order they run.
ALTER TABLE sites ADD COLUMN checkin_steps TEXT;
