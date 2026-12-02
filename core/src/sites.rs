//! Site persistence against the T02 schema (`sites` table). This is the
//! backend half of the Add Attendance Website flow: it only registers a
//! site's name and URL, nothing about login or selectors yet.

use rusqlite::{Connection, OptionalExtension, params};

use crate::ipc::SiteSummary;

#[derive(Debug)]
pub enum SitesError {
    /// `base_url` is already registered (the schema's UNIQUE constraint).
    DuplicateUrl,
    Db(rusqlite::Error),
}

impl std::fmt::Display for SitesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SitesError::DuplicateUrl => write!(f, "a site with that URL is already registered"),
            SitesError::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for SitesError {}

impl From<rusqlite::Error> for SitesError {
    fn from(e: rusqlite::Error) -> Self {
        match &e {
            rusqlite::Error::SqliteFailure(err, _)
                if err.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                SitesError::DuplicateUrl
            }
            _ => SitesError::Db(e),
        }
    }
}

/// Inserts a new site. Fails with [`SitesError::DuplicateUrl`] if `base_url`
/// is already registered.
pub fn insert_site(conn: &Connection, name: &str, base_url: &str) -> Result<SiteSummary, SitesError> {
    conn.execute(
        "INSERT INTO sites (name, base_url) VALUES (?1, ?2)",
        params![name, base_url],
    )?;
    let id = conn.last_insert_rowid() as i32;
    Ok(SiteSummary {
        id,
        name: name.to_string(),
        base_url: base_url.to_string(),
    })
}

/// Deletes a site. With `PRAGMA foreign_keys = ON` (see `db::open_and_migrate`),
/// this cascades to the site's accounts (and their encrypted credentials),
/// selectors, allowlist entry, and schedules/runs, per the T02 schema.
pub fn delete_site(conn: &Connection, site_id: i32) -> Result<(), SitesError> {
    conn.execute("DELETE FROM sites WHERE id = ?1", params![site_id])?;
    Ok(())
}

/// Lists every registered site, oldest first.
pub fn list_sites(conn: &Connection) -> Result<Vec<SiteSummary>, SitesError> {
    let mut stmt = conn.prepare("SELECT id, name, base_url FROM sites ORDER BY id")?;
    let rows = stmt.query_map([], |row| {
        Ok(SiteSummary {
            id: row.get(0)?,
            name: row.get(1)?,
            base_url: row.get(2)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(SitesError::from)
}

/// Looks up a site by id, if registered.
pub fn get_site(conn: &Connection, site_id: i32) -> Result<Option<SiteSummary>, SitesError> {
    conn.query_row(
        "SELECT id, name, base_url FROM sites WHERE id = ?1",
        params![site_id],
        |row| {
            Ok(SiteSummary {
                id: row.get(0)?,
                name: row.get(1)?,
                base_url: row.get(2)?,
            })
        },
    )
    .optional()
    .map_err(SitesError::from)
}

/// Looks up a site by its exact `base_url`, if registered.
pub fn find_site_by_url(conn: &Connection, base_url: &str) -> Result<Option<SiteSummary>, SitesError> {
    conn.query_row(
        "SELECT id, name, base_url FROM sites WHERE base_url = ?1",
        params![base_url],
        |row| {
            Ok(SiteSummary {
                id: row.get(0)?,
                name: row.get(1)?,
                base_url: row.get(2)?,
            })
        },
    )
    .optional()
    .map_err(SitesError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_and_migrate;

    fn test_conn() -> Connection {
        open_and_migrate(":memory:").expect("migration should succeed")
    }

    #[test]
    fn insert_then_list_returns_the_site() {
        let conn = test_conn();
        let site = insert_site(&conn, "Contoh Portal", "https://example.com").unwrap();
        assert_eq!(site.name, "Contoh Portal");

        let sites = list_sites(&conn).unwrap();
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].base_url, "https://example.com");
    }

    #[test]
    fn duplicate_url_is_rejected_with_a_clear_error() {
        let conn = test_conn();
        insert_site(&conn, "First", "https://example.com").unwrap();
        let err = insert_site(&conn, "Second", "https://example.com").unwrap_err();
        assert!(matches!(err, SitesError::DuplicateUrl));
        assert_eq!(err.to_string(), "a site with that URL is already registered");
    }

    #[test]
    fn get_site_distinguishes_present_from_absent() {
        let conn = test_conn();
        let site = insert_site(&conn, "Contoh", "https://example.com").unwrap();

        assert_eq!(get_site(&conn, site.id).unwrap().map(|s| s.id), Some(site.id));
        assert!(get_site(&conn, site.id + 999).unwrap().is_none());
    }

    #[test]
    fn find_site_by_url_distinguishes_present_from_absent() {
        let conn = test_conn();
        insert_site(&conn, "Contoh", "https://example.com").unwrap();

        assert!(find_site_by_url(&conn, "https://example.com").unwrap().is_some());
        assert!(find_site_by_url(&conn, "https://other.example.com").unwrap().is_none());
    }

    #[test]
    fn sites_persist_across_separate_connections_to_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("aergia.sqlite3");
        let path_str = path.to_str().unwrap();

        {
            let conn = open_and_migrate(path_str).unwrap();
            insert_site(&conn, "Contoh", "https://example.com").unwrap();
        } // connection dropped, simulating an app restart

        let conn = open_and_migrate(path_str).unwrap();
        let sites = list_sites(&conn).unwrap();
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].base_url, "https://example.com");
    }
}
