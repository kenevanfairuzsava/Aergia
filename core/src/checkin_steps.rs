//! Custom check-in step sequence persistence (T21), documented at
//! `contracts/checkin-steps/v1.md`. Stored as a JSON array in the
//! `sites.checkin_steps` column (`contracts/db-schema/v3.sql`) rather than
//! a separate ordered table -- the task's own instruction is to keep the
//! step model small and serializable, and a JSON array's own order *is*
//! the step order, so "reorder" and "add/remove" are just "save a
//! different array," with no separate position column to keep in sync.
//!
//! `NULL` (never saved, or a site created before this migration) and `[]`
//! (saved as an explicitly empty sequence) are treated the same by
//! [`get_checkin_steps`]: both come back as an empty `Vec`, which
//! `crate::driver::execute_run` reads as "no custom sequence -- use the
//! default single click" (AC-3).

use rusqlite::{Connection, OptionalExtension, params};

use crate::ipc::CheckinStep;

#[derive(Debug)]
pub enum CheckinStepsError {
    Db(rusqlite::Error),
    /// The stored JSON didn't parse. [`save_checkin_steps`] is the only
    /// writer and always produces valid JSON, so this should only happen
    /// if the column were ever hand-edited outside the app -- surfaced
    /// rather than panicking.
    InvalidJson(serde_json::Error),
}

impl std::fmt::Display for CheckinStepsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CheckinStepsError::Db(e) => write!(f, "database error: {e}"),
            CheckinStepsError::InvalidJson(e) => write!(f, "stored check-in steps are not valid JSON: {e}"),
        }
    }
}

impl std::error::Error for CheckinStepsError {}

impl From<rusqlite::Error> for CheckinStepsError {
    fn from(e: rusqlite::Error) -> Self {
        CheckinStepsError::Db(e)
    }
}

impl From<serde_json::Error> for CheckinStepsError {
    fn from(e: serde_json::Error) -> Self {
        CheckinStepsError::InvalidJson(e)
    }
}

/// Replaces `site_id`'s whole check-in step sequence with `steps`, in the
/// given order. An empty slice clears any custom sequence (back to the
/// default behavior, AC-3) without deleting the site.
pub fn save_checkin_steps(conn: &Connection, site_id: i32, steps: &[CheckinStep]) -> Result<Vec<CheckinStep>, CheckinStepsError> {
    let json = serde_json::to_string(steps)?;
    conn.execute("UPDATE sites SET checkin_steps = ?1 WHERE id = ?2", params![json, site_id])?;
    Ok(steps.to_vec())
}

/// `site_id`'s saved check-in step sequence, in order -- empty if none was
/// ever saved (or the site doesn't exist; callers needing to distinguish
/// that already check via `crate::sites::get_site`).
pub fn get_checkin_steps(conn: &Connection, site_id: i32) -> Result<Vec<CheckinStep>, CheckinStepsError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT checkin_steps FROM sites WHERE id = ?1",
            params![site_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();

    match raw {
        Some(json) => Ok(serde_json::from_str(&json)?),
        None => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_and_migrate;
    use crate::ipc::CheckinStepAction;
    use crate::sites::insert_site;

    fn test_conn() -> Connection {
        open_and_migrate(":memory:").expect("migration should succeed")
    }

    fn a_site(conn: &Connection) -> i32 {
        insert_site(conn, "Contoh", "https://example.com").unwrap().id
    }

    #[test]
    fn a_site_with_nothing_saved_has_an_empty_step_list() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        assert_eq!(get_checkin_steps(&conn, site_id).unwrap(), Vec::new());
    }

    #[test]
    fn saving_then_getting_returns_the_same_ordered_sequence() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        let steps = vec![
            CheckinStep { action: CheckinStepAction::Click, selector: "#open-dropdown".into(), value: None },
            CheckinStep { action: CheckinStepAction::Fill, selector: "#note".into(), value: Some("Hadir".into()) },
            CheckinStep { action: CheckinStepAction::Click, selector: "#confirm".into(), value: None },
        ];

        save_checkin_steps(&conn, site_id, &steps).unwrap();

        assert_eq!(get_checkin_steps(&conn, site_id).unwrap(), steps);
    }

    #[test]
    fn saving_again_replaces_the_whole_sequence_rather_than_appending() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        save_checkin_steps(
            &conn,
            site_id,
            &[CheckinStep { action: CheckinStepAction::Click, selector: "#a".into(), value: None }],
        )
        .unwrap();

        let replacement = vec![
            CheckinStep { action: CheckinStepAction::Click, selector: "#b".into(), value: None },
            CheckinStep { action: CheckinStepAction::Click, selector: "#c".into(), value: None },
        ];
        save_checkin_steps(&conn, site_id, &replacement).unwrap();

        assert_eq!(get_checkin_steps(&conn, site_id).unwrap(), replacement);
    }

    #[test]
    fn saving_an_empty_list_clears_a_previously_saved_sequence() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        save_checkin_steps(
            &conn,
            site_id,
            &[CheckinStep { action: CheckinStepAction::Click, selector: "#a".into(), value: None }],
        )
        .unwrap();

        save_checkin_steps(&conn, site_id, &[]).unwrap();

        assert_eq!(get_checkin_steps(&conn, site_id).unwrap(), Vec::new());
    }

    #[test]
    fn steps_persist_across_separate_connections_to_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("aergia.sqlite3");
        let path_str = path.to_str().unwrap();
        let steps = vec![CheckinStep { action: CheckinStepAction::Click, selector: "#confirm".into(), value: None }];

        {
            let conn = open_and_migrate(path_str).unwrap();
            let site_id = a_site(&conn);
            save_checkin_steps(&conn, site_id, &steps).unwrap();
        } // connection dropped, simulating an app restart

        let conn = open_and_migrate(path_str).unwrap();
        let site_id = crate::sites::list_sites(&conn).unwrap()[0].id;
        assert_eq!(get_checkin_steps(&conn, site_id).unwrap(), steps);
    }
}
