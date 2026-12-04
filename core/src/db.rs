//! SQLite schema and migrations for Aergia's local storage.
//!
//! The schema is the contract recorded at `contracts/db-schema/v1.sql`;
//! `migrations/0001_init.sql` is the same SQL applied at runtime.

use std::path::PathBuf;

use directories::ProjectDirs;
use rusqlite::Connection;
use rusqlite_migration::{Migrations, M};

fn migrations() -> Migrations<'static> {
    Migrations::new(vec![
        M::up(include_str!("../migrations/0001_init.sql")),
        M::up(include_str!("../migrations/0002_login_config.sql")),
        M::up(include_str!("../migrations/0003_checkin_steps.sql")),
        M::up(include_str!("../migrations/0004_compliance_flags.sql")),
        M::up(include_str!("../migrations/0005_app_state.sql")),
        M::up(include_str!("../migrations/0006_retry_policies.sql")),
    ])
}

#[derive(Debug)]
pub enum DbError {
    Sqlite(rusqlite::Error),
    Migration(rusqlite_migration::Error),
    /// The OS did not report a usable per-user app-data directory.
    NoAppDataDir,
    Io(std::io::Error),
}

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DbError::Sqlite(e) => write!(f, "sqlite error: {e}"),
            DbError::Migration(e) => write!(f, "migration error: {e}"),
            DbError::NoAppDataDir => write!(f, "could not determine a local app-data directory"),
            DbError::Io(e) => write!(f, "I/O error setting up the database: {e}"),
        }
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        DbError::Sqlite(e)
    }
}

impl From<rusqlite_migration::Error> for DbError {
    fn from(e: rusqlite_migration::Error) -> Self {
        DbError::Migration(e)
    }
}

impl From<std::io::Error> for DbError {
    fn from(e: std::io::Error) -> Self {
        DbError::Io(e)
    }
}

/// `%LOCALAPPDATA%/Aergia/data/aergia.sqlite3` on Windows (platform-equivalent
/// elsewhere; the same app-data folder `logging::log_directory` uses).
pub fn default_db_path() -> Result<PathBuf, DbError> {
    let dirs = ProjectDirs::from("com", "", "Aergia").ok_or(DbError::NoAppDataDir)?;
    let dir = dirs.data_local_dir();
    std::fs::create_dir_all(dir)?;
    Ok(dir.join("aergia.sqlite3"))
}

/// Opens the database at `path` (or `:memory:`) and applies every pending
/// migration, bringing it to the latest schema version.
///
/// Enables `PRAGMA foreign_keys`: SQLite does not enforce `REFERENCES`
/// constraints (including `ON DELETE CASCADE`) unless this is turned on for
/// every connection, and the schema relies on cascading deletes (e.g.
/// deleting a site must also delete its accounts and their credentials).
pub fn open_and_migrate(path: &str) -> Result<Connection, DbError> {
    let mut conn = Connection::open(path)?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    migrations().to_latest(&mut conn)?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPECTED_TABLES: &[&str] = &[
        "sites",
        "accounts",
        "selectors",
        "allowlist_entries",
        "schedules",
        "runs",
        "login_configs",
        "compliance_flags",
        "app_state",
        "retry_policies",
    ];

    fn table_names(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        stmt.query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn migrations_are_valid() {
        migrations().validate().expect("migration SQL must parse");
    }

    #[test]
    fn migrating_in_memory_creates_every_table() {
        let conn = open_and_migrate(":memory:").expect("migration should succeed");
        let tables = table_names(&conn);
        for expected in EXPECTED_TABLES {
            assert!(
                tables.iter().any(|t| t == expected),
                "missing table `{expected}`, found {tables:?}"
            );
        }
    }

    #[test]
    fn migrating_a_file_database_twice_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("aergia.sqlite3");
        let path = db_path.to_str().unwrap();

        open_and_migrate(path).expect("first migration should succeed");
        let conn = open_and_migrate(path).expect("second migration should be a no-op");
        assert_eq!(table_names(&conn).len(), EXPECTED_TABLES.len());
    }
}
