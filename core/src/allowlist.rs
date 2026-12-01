//! Site Allowlist Manager: persistence against T02's `allowlist_entries`
//! table, plus `is_allowed`/`ensure_allowed`, the small contract every
//! automation entry point must check before running (see T13's browser
//! driver). Sites are blocked by default: no row in `allowlist_entries`
//! means not allowed, never an implicit "yes".

use rusqlite::{Connection, OptionalExtension, params};

use crate::ipc::AllowlistEntryView;

#[derive(Debug)]
pub enum AllowlistError {
    /// `is_allowed` was false for the site automation was attempted on.
    NotAllowlisted,
    Db(rusqlite::Error),
}

impl std::fmt::Display for AllowlistError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AllowlistError::NotAllowlisted => {
                write!(f, "this site is not on the allowlist; automation is blocked")
            }
            AllowlistError::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for AllowlistError {}

impl From<rusqlite::Error> for AllowlistError {
    fn from(e: rusqlite::Error) -> Self {
        AllowlistError::Db(e)
    }
}

/// Sets (inserting or updating) whether `site_id` may be automated.
pub fn set_allowlist_entry(
    conn: &Connection,
    site_id: i32,
    enabled: bool,
) -> Result<AllowlistEntryView, AllowlistError> {
    conn.execute(
        "INSERT INTO allowlist_entries (site_id, enabled) VALUES (?1, ?2)
         ON CONFLICT(site_id) DO UPDATE SET enabled = excluded.enabled",
        params![site_id, enabled],
    )?;
    Ok(AllowlistEntryView { site_id, enabled })
}

/// Lists every site that has an allowlist entry (allowed or explicitly
/// disallowed). A site with no entry at all is not included here, but is
/// still correctly "not allowed" per [`is_allowed`].
pub fn list_allowlist(conn: &Connection) -> Result<Vec<AllowlistEntryView>, AllowlistError> {
    let mut stmt = conn.prepare("SELECT site_id, enabled FROM allowlist_entries ORDER BY site_id")?;
    let rows = stmt.query_map([], |row| {
        Ok(AllowlistEntryView {
            site_id: row.get(0)?,
            enabled: row.get(1)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(AllowlistError::from)
}

/// Whether `site_id` may be automated right now. A site with no allowlist
/// entry at all (e.g. one just added via T08) is **not** allowed -- this is
/// the only function that should decide that question.
pub fn is_allowed(conn: &Connection, site_id: i32) -> Result<bool, AllowlistError> {
    let enabled: Option<bool> = conn
        .query_row(
            "SELECT enabled FROM allowlist_entries WHERE site_id = ?1",
            params![site_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(enabled.unwrap_or(false))
}

/// The small API-layer guard: every automation entry point (T13's browser
/// driver, and any command that triggers a run) must call this first and
/// propagate its error instead of proceeding.
pub fn ensure_allowed(conn: &Connection, site_id: i32) -> Result<(), AllowlistError> {
    if is_allowed(conn, site_id)? {
        Ok(())
    } else {
        Err(AllowlistError::NotAllowlisted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_and_migrate;
    use crate::sites::insert_site;

    fn test_conn() -> Connection {
        open_and_migrate(":memory:").expect("migration should succeed")
    }

    fn a_site(conn: &Connection) -> i32 {
        insert_site(conn, "Contoh", "https://example.com").unwrap().id
    }

    #[test]
    fn a_newly_added_site_is_not_allowlisted_by_default() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        assert!(!is_allowed(&conn, site_id).unwrap());
    }

    #[test]
    fn toggling_the_allowlist_persists_across_connections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("aergia.sqlite3");
        let path_str = path.to_str().unwrap();

        let site_id;
        {
            let conn = open_and_migrate(path_str).unwrap();
            site_id = a_site(&conn);
            set_allowlist_entry(&conn, site_id, true).unwrap();
        } // connection dropped, simulating an app restart

        let conn = open_and_migrate(path_str).unwrap();
        assert!(is_allowed(&conn, site_id).unwrap());

        let entries = list_allowlist(&conn).unwrap();
        assert_eq!(entries, vec![AllowlistEntryView { site_id, enabled: true }]);
    }

    #[test]
    fn toggling_off_again_is_respected() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        set_allowlist_entry(&conn, site_id, true).unwrap();
        assert!(is_allowed(&conn, site_id).unwrap());

        set_allowlist_entry(&conn, site_id, false).unwrap();
        assert!(!is_allowed(&conn, site_id).unwrap());
    }

    #[test]
    fn ensure_allowed_rejects_a_non_allowlisted_site_at_the_api_layer() {
        let conn = test_conn();
        let site_id = a_site(&conn);

        let err = ensure_allowed(&conn, site_id).unwrap_err();
        assert!(matches!(err, AllowlistError::NotAllowlisted));
        assert_eq!(
            err.to_string(),
            "this site is not on the allowlist; automation is blocked"
        );

        set_allowlist_entry(&conn, site_id, true).unwrap();
        assert!(ensure_allowed(&conn, site_id).is_ok());
    }
}
