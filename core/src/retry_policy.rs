//! Per-site retry policy for scheduled runs (T25): persistence against
//! `retry_policies` (`contracts/db-schema/v6.sql`), mirroring
//! `compliance.rs`'s per-site-table shape. A site with no row gets
//! [`DEFAULT_MAX_RETRIES`]/[`DEFAULT_RETRY_DELAY_SECONDS`] -- adding this
//! feature never changes the behavior of a site nobody has configured a
//! policy for. See `contracts/retry-policy/v1.md`.

use rusqlite::{Connection, OptionalExtension, params};

use crate::ipc::RetryPolicyView;

pub const DEFAULT_MAX_RETRIES: i32 = 0;
pub const DEFAULT_RETRY_DELAY_SECONDS: i32 = 60;

#[derive(Debug)]
pub enum RetryPolicyError {
    Db(rusqlite::Error),
}

impl std::fmt::Display for RetryPolicyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RetryPolicyError::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for RetryPolicyError {}

impl From<rusqlite::Error> for RetryPolicyError {
    fn from(e: rusqlite::Error) -> Self {
        RetryPolicyError::Db(e)
    }
}

/// Sets (inserting or updating) `site_id`'s retry policy.
pub fn set_retry_policy(
    conn: &Connection,
    site_id: i32,
    max_retries: i32,
    retry_delay_seconds: i32,
) -> Result<RetryPolicyView, RetryPolicyError> {
    conn.execute(
        "INSERT INTO retry_policies (site_id, max_retries, retry_delay_seconds) VALUES (?1, ?2, ?3)
         ON CONFLICT(site_id) DO UPDATE SET max_retries = excluded.max_retries,
            retry_delay_seconds = excluded.retry_delay_seconds",
        params![site_id, max_retries, retry_delay_seconds],
    )?;
    Ok(RetryPolicyView { site_id, max_retries, retry_delay_seconds })
}

/// `site_id`'s retry policy, or the default if it has no row.
pub fn get_retry_policy(conn: &Connection, site_id: i32) -> Result<RetryPolicyView, RetryPolicyError> {
    let row: Option<(i32, i32)> = conn
        .query_row(
            "SELECT max_retries, retry_delay_seconds FROM retry_policies WHERE site_id = ?1",
            params![site_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (max_retries, retry_delay_seconds) = row.unwrap_or((DEFAULT_MAX_RETRIES, DEFAULT_RETRY_DELAY_SECONDS));
    Ok(RetryPolicyView { site_id, max_retries, retry_delay_seconds })
}

/// Every site that has an explicit retry policy row (a site with none is
/// not included here, but is still correctly the default per
/// [`get_retry_policy`]).
pub fn list_retry_policies(conn: &Connection) -> Result<Vec<RetryPolicyView>, RetryPolicyError> {
    let mut stmt = conn.prepare("SELECT site_id, max_retries, retry_delay_seconds FROM retry_policies ORDER BY site_id")?;
    let rows = stmt.query_map([], |row| {
        Ok(RetryPolicyView {
            site_id: row.get(0)?,
            max_retries: row.get(1)?,
            retry_delay_seconds: row.get(2)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(RetryPolicyError::from)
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
    fn a_newly_added_site_defaults_to_no_retries() {
        let conn = test_conn();
        let site_id = a_site(&conn);

        let policy = get_retry_policy(&conn, site_id).unwrap();
        assert_eq!(policy.max_retries, 0);
        assert_eq!(policy.retry_delay_seconds, 60);
    }

    #[test]
    fn setting_a_policy_persists_and_round_trips() {
        let conn = test_conn();
        let site_id = a_site(&conn);

        set_retry_policy(&conn, site_id, 3, 30).unwrap();
        let policy = get_retry_policy(&conn, site_id).unwrap();
        assert_eq!(policy.max_retries, 3);
        assert_eq!(policy.retry_delay_seconds, 30);

        let listed = list_retry_policies(&conn).unwrap();
        assert_eq!(listed, vec![RetryPolicyView { site_id, max_retries: 3, retry_delay_seconds: 30 }]);
    }

    #[test]
    fn setting_a_policy_twice_updates_rather_than_duplicates() {
        let conn = test_conn();
        let site_id = a_site(&conn);

        set_retry_policy(&conn, site_id, 3, 30).unwrap();
        set_retry_policy(&conn, site_id, 1, 10).unwrap();

        let policy = get_retry_policy(&conn, site_id).unwrap();
        assert_eq!(policy.max_retries, 1);
        assert_eq!(policy.retry_delay_seconds, 10);
        assert_eq!(list_retry_policies(&conn).unwrap().len(), 1);
    }
}
