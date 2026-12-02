//! Schedule persistence against T02's `schedules` table
//! (`contracts/db-schema/v1.sql`). See `contracts/schedules/v1.md`.

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::ipc::ScheduleView;

#[derive(Debug)]
pub enum SchedulesError {
    Db(rusqlite::Error),
}

impl std::fmt::Display for SchedulesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SchedulesError::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for SchedulesError {}

impl From<rusqlite::Error> for SchedulesError {
    fn from(e: rusqlite::Error) -> Self {
        SchedulesError::Db(e)
    }
}

fn row_to_schedule_view(row: &Row) -> rusqlite::Result<ScheduleView> {
    Ok(ScheduleView {
        id: row.get(0)?,
        account_id: row.get(1)?,
        time_of_day: row.get(2)?,
        timezone: row.get(3)?,
        days_of_week: row.get(4)?,
        enabled: row.get(5)?,
    })
}

const SELECT_COLUMNS: &str = "id, account_id, time_of_day, timezone, days_of_week, enabled";

pub fn create_schedule(
    conn: &Connection,
    account_id: i32,
    time_of_day: &str,
    timezone: &str,
    days_of_week: &str,
) -> Result<ScheduleView, SchedulesError> {
    conn.execute(
        "INSERT INTO schedules (account_id, time_of_day, timezone, days_of_week) VALUES (?1, ?2, ?3, ?4)",
        params![account_id, time_of_day, timezone, days_of_week],
    )?;
    let id = conn.last_insert_rowid() as i32;
    conn.query_row(
        &format!("SELECT {SELECT_COLUMNS} FROM schedules WHERE id = ?1"),
        params![id],
        row_to_schedule_view,
    )
    .map_err(SchedulesError::from)
}

pub fn get_schedule(conn: &Connection, schedule_id: i32) -> Result<Option<ScheduleView>, SchedulesError> {
    conn.query_row(
        &format!("SELECT {SELECT_COLUMNS} FROM schedules WHERE id = ?1"),
        params![schedule_id],
        row_to_schedule_view,
    )
    .optional()
    .map_err(SchedulesError::from)
}

/// Every schedule saved for `account_id`, enabled or not -- the UI shows
/// both so the user can re-enable one.
pub fn list_schedules(conn: &Connection, account_id: i32) -> Result<Vec<ScheduleView>, SchedulesError> {
    let mut stmt = conn.prepare(&format!("SELECT {SELECT_COLUMNS} FROM schedules WHERE account_id = ?1 ORDER BY id"))?;
    let rows = stmt.query_map(params![account_id], row_to_schedule_view)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(SchedulesError::from)
}

/// Every *enabled* schedule across every account -- what the background
/// scheduler (T19, `crate::scheduler`) checks each tick. Schedules persist
/// in SQLite (AC-3), so this reflects the same set after an app restart as
/// before it, with no separate reload step needed.
pub fn list_enabled_schedules(conn: &Connection) -> Result<Vec<ScheduleView>, SchedulesError> {
    let mut stmt = conn.prepare(&format!("SELECT {SELECT_COLUMNS} FROM schedules WHERE enabled = 1 ORDER BY id"))?;
    let rows = stmt.query_map(params![], row_to_schedule_view)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(SchedulesError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts;
    use crate::db::open_and_migrate;

    fn an_account(conn: &Connection, unique_suffix: &str) -> i32 {
        let site = crate::sites::insert_site(conn, "Contoh", &format!("https://example.com/{unique_suffix}")).unwrap();
        accounts::create_account(conn, site.id, "Utama", "alice", "hunter2").unwrap().id
    }

    #[test]
    fn creating_then_listing_returns_it() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_id = an_account(&conn, "a");

        let created = create_schedule(&conn, account_id, "08:00", "Asia/Jakarta", "mon,tue,wed,thu,fri").unwrap();
        assert!(created.enabled, "a new schedule should default to enabled");

        let schedules = list_schedules(&conn, account_id).unwrap();
        assert_eq!(schedules, vec![created]);
    }

    #[test]
    fn get_schedule_distinguishes_present_from_absent() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_id = an_account(&conn, "b");
        let created = create_schedule(&conn, account_id, "08:00", "Asia/Jakarta", "mon").unwrap();

        assert_eq!(get_schedule(&conn, created.id).unwrap(), Some(created));
        assert_eq!(get_schedule(&conn, 9999).unwrap(), None);
    }

    #[test]
    fn list_enabled_schedules_excludes_disabled_ones_across_accounts() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_a = an_account(&conn, "a");
        let account_b = an_account(&conn, "b");
        let enabled = create_schedule(&conn, account_a, "08:00", "Asia/Jakarta", "mon").unwrap();
        let disabled = create_schedule(&conn, account_b, "09:00", "Asia/Jakarta", "tue").unwrap();
        conn.execute("UPDATE schedules SET enabled = 0 WHERE id = ?1", params![disabled.id]).unwrap();

        let all_enabled = list_enabled_schedules(&conn).unwrap();
        assert_eq!(all_enabled.len(), 1);
        assert_eq!(all_enabled[0].id, enabled.id);
    }
}
