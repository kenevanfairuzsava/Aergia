//! Site Compliance Guard (T26): a per-site flag, independent of T09's
//! allowlist, indicating the site's own terms prohibit automation
//! entirely. Checked at the very top of the run state machine
//! (`driver::prepare_run`), before the allowlist check even runs, and
//! also pre-checked directly by the Tauri commands that would otherwise
//! launch a browser (`trigger_run`, the scheduler's tick) before they do
//! so -- `prepare_run` is `pub(crate)` and only runs *after* a driver
//! already exists, which is too late to satisfy "never triggers the
//! browser driver" (AC-1) on its own.
//!
//! Defaults to **not** prohibited: unlike `allowlist_entries` (blocked by
//! default), a site with no `compliance_flags` row is assumed fine to
//! automate, since most sites never need flagging at all. See
//! `contracts/compliance/v1.md`.

use rusqlite::{Connection, OptionalExtension, params};

use crate::ipc::ComplianceFlagView;

#[derive(Debug)]
pub enum ComplianceError {
    /// `is_prohibited` was true for the site automation was attempted on.
    Prohibited,
    Db(rusqlite::Error),
}

impl std::fmt::Display for ComplianceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ComplianceError::Prohibited => {
                write!(f, "this site prohibits automation; please check in manually")
            }
            ComplianceError::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for ComplianceError {}

impl From<rusqlite::Error> for ComplianceError {
    fn from(e: rusqlite::Error) -> Self {
        ComplianceError::Db(e)
    }
}

/// Sets (inserting or updating) whether `site_id` prohibits automation.
pub fn set_compliance_flag(
    conn: &Connection,
    site_id: i32,
    prohibited: bool,
) -> Result<ComplianceFlagView, ComplianceError> {
    conn.execute(
        "INSERT INTO compliance_flags (site_id, prohibited) VALUES (?1, ?2)
         ON CONFLICT(site_id) DO UPDATE SET prohibited = excluded.prohibited",
        params![site_id, prohibited],
    )?;
    Ok(ComplianceFlagView { site_id, prohibited })
}

/// Lists every site that has a compliance flag row (flagged or explicitly
/// cleared). A site with no row at all is not included here, but is still
/// correctly "not prohibited" per [`is_prohibited`].
pub fn list_compliance_flags(conn: &Connection) -> Result<Vec<ComplianceFlagView>, ComplianceError> {
    let mut stmt = conn.prepare("SELECT site_id, prohibited FROM compliance_flags ORDER BY site_id")?;
    let rows = stmt.query_map([], |row| {
        Ok(ComplianceFlagView {
            site_id: row.get(0)?,
            prohibited: row.get(1)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(ComplianceError::from)
}

/// Whether `site_id` is flagged as prohibiting automation right now. A
/// site with no row at all is **not** prohibited -- the opposite default
/// from `allowlist::is_allowed`, since most sites are never flagged.
pub fn is_prohibited(conn: &Connection, site_id: i32) -> Result<bool, ComplianceError> {
    let prohibited: Option<bool> = conn
        .query_row(
            "SELECT prohibited FROM compliance_flags WHERE site_id = ?1",
            params![site_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(prohibited.unwrap_or(false))
}

/// The small API-layer guard: `driver::prepare_run` calls this first, even
/// before `allowlist::ensure_allowed` (see that module's doc comment).
pub fn ensure_not_prohibited(conn: &Connection, site_id: i32) -> Result<(), ComplianceError> {
    if is_prohibited(conn, site_id)? {
        Err(ComplianceError::Prohibited)
    } else {
        Ok(())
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
    fn a_newly_added_site_is_not_prohibited_by_default() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        assert!(!is_prohibited(&conn, site_id).unwrap());
    }

    #[test]
    fn flagging_a_site_persists_across_connections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("aergia.sqlite3");
        let path_str = path.to_str().unwrap();

        let site_id;
        {
            let conn = open_and_migrate(path_str).unwrap();
            site_id = a_site(&conn);
            set_compliance_flag(&conn, site_id, true).unwrap();
        } // connection dropped, simulating an app restart

        let conn = open_and_migrate(path_str).unwrap();
        assert!(is_prohibited(&conn, site_id).unwrap());

        let flags = list_compliance_flags(&conn).unwrap();
        assert_eq!(flags, vec![ComplianceFlagView { site_id, prohibited: true }]);
    }

    #[test]
    fn clearing_the_flag_again_is_respected() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        set_compliance_flag(&conn, site_id, true).unwrap();
        assert!(is_prohibited(&conn, site_id).unwrap());

        set_compliance_flag(&conn, site_id, false).unwrap();
        assert!(!is_prohibited(&conn, site_id).unwrap());
    }

    #[test]
    fn ensure_not_prohibited_rejects_a_flagged_site_at_the_api_layer() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        assert!(ensure_not_prohibited(&conn, site_id).is_ok());

        set_compliance_flag(&conn, site_id, true).unwrap();
        let err = ensure_not_prohibited(&conn, site_id).unwrap_err();
        assert!(matches!(err, ComplianceError::Prohibited));
        assert_eq!(err.to_string(), "this site prohibits automation; please check in manually");
    }

    #[test]
    fn independent_of_the_allowlist() {
        // T26, AC-3: a site can be allowlisted (T09) and compliance-
        // prohibited at the same time, or either alone -- the two flags
        // never read each other.
        let conn = test_conn();
        let site_id = a_site(&conn);
        crate::allowlist::set_allowlist_entry(&conn, site_id, true).unwrap();
        set_compliance_flag(&conn, site_id, true).unwrap();

        assert!(crate::allowlist::is_allowed(&conn, site_id).unwrap());
        assert!(is_prohibited(&conn, site_id).unwrap());
    }
}
