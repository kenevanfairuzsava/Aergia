-- Aergia local SQLite schema, migration 0003 (Define Check-in Steps, T21).
-- This mirrors contracts/db-schema/v3.sql verbatim; keep both in sync.
ALTER TABLE sites ADD COLUMN checkin_steps TEXT;
