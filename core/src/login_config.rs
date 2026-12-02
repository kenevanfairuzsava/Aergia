//! Login workflow configuration against T02's `login_configs` table
//! (`contracts/db-schema/v2.sql`): which stored account (credential) a
//! site's automated login uses. Stores only a reference to `accounts.id`,
//! never a credential value -- see `contracts/login-config/v1.md`.

use rusqlite::{Connection, OptionalExtension, params};

use crate::accounts;
use crate::ipc::{LoginConfigView, LoginReadinessView};
use crate::selectors;

/// The selector kinds (T12) that login itself needs confirmed.
/// `checkin_status` is deliberately excluded: it's read for the check-in
/// action/result, not part of logging in.
const LOGIN_SELECTOR_KINDS: &[&str] = &["login_username", "login_password", "login_submit"];

#[derive(Debug)]
pub enum LoginConfigError {
    Db(String),
}

impl std::fmt::Display for LoginConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoginConfigError::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for LoginConfigError {}

impl From<rusqlite::Error> for LoginConfigError {
    fn from(e: rusqlite::Error) -> Self {
        LoginConfigError::Db(e.to_string())
    }
}

impl From<accounts::AccountsError> for LoginConfigError {
    fn from(e: accounts::AccountsError) -> Self {
        LoginConfigError::Db(e.to_string())
    }
}

impl From<selectors::SelectorsError> for LoginConfigError {
    fn from(e: selectors::SelectorsError) -> Self {
        LoginConfigError::Db(e.to_string())
    }
}

/// Saves (inserting or replacing) which account `site_id` logs in with.
pub fn save_login_config(
    conn: &Connection,
    site_id: i32,
    account_id: i32,
) -> Result<LoginConfigView, LoginConfigError> {
    conn.execute(
        "INSERT INTO login_configs (site_id, account_id) VALUES (?1, ?2)
         ON CONFLICT(site_id) DO UPDATE SET account_id = excluded.account_id",
        params![site_id, account_id],
    )?;
    Ok(LoginConfigView { site_id, account_id })
}

/// The account configured for `site_id`'s login, if any.
pub fn get_login_config(conn: &Connection, site_id: i32) -> Result<Option<LoginConfigView>, LoginConfigError> {
    conn.query_row(
        "SELECT site_id, account_id FROM login_configs WHERE site_id = ?1",
        params![site_id],
        |row| {
            Ok(LoginConfigView {
                site_id: row.get(0)?,
                account_id: row.get(1)?,
            })
        },
    )
    .optional()
    .map_err(LoginConfigError::from)
}

/// Checks whether `site_id` is ready to run a login (AC-3): a configured
/// account that still exists, and every login selector (T12) confirmed.
/// Never fails just because the site isn't ready -- that's reported in
/// `missing`, not as an `Err`.
pub fn check_readiness(conn: &Connection, site_id: i32) -> Result<LoginReadinessView, LoginConfigError> {
    let mut missing = Vec::new();

    match get_login_config(conn, site_id)? {
        None => missing.push("no login account configured for this site".to_string()),
        Some(config) => {
            if accounts::get_account(conn, config.account_id)?.is_none() {
                missing.push("the configured login account no longer exists".to_string());
            }
        }
    }

    let confirmed_kinds: Vec<String> = selectors::list_selectors(conn, site_id)?
        .into_iter()
        .map(|s| s.kind)
        .collect();
    for kind in LOGIN_SELECTOR_KINDS {
        if !confirmed_kinds.iter().any(|k| k == kind) {
            missing.push(format!("selector '{kind}' not confirmed"));
        }
    }

    Ok(LoginReadinessView {
        site_id,
        ready: missing.is_empty(),
        missing,
    })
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

    fn an_account(conn: &Connection, site_id: i32) -> i32 {
        accounts::create_account(conn, site_id, "Utama", "alice", "hunter2-correct").unwrap().id
    }

    fn confirm_all_login_selectors(conn: &Connection, site_id: i32) {
        for kind in LOGIN_SELECTOR_KINDS {
            selectors::save_selector(conn, site_id, kind, &format!("#{kind}")).unwrap();
        }
    }

    #[test]
    fn saving_then_getting_login_config_returns_it() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        let account_id = an_account(&conn, site_id);

        save_login_config(&conn, site_id, account_id).unwrap();

        let found = get_login_config(&conn, site_id).unwrap().expect("config should exist");
        assert_eq!(found.site_id, site_id);
        assert_eq!(found.account_id, account_id);
    }

    #[test]
    fn get_login_config_returns_none_when_unconfigured() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        assert!(get_login_config(&conn, site_id).unwrap().is_none());
    }

    #[test]
    fn saving_again_updates_in_place_rather_than_duplicating() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        let first_account = an_account(&conn, site_id);
        let second_account = an_account(&conn, site_id);

        save_login_config(&conn, site_id, first_account).unwrap();
        save_login_config(&conn, site_id, second_account).unwrap();

        let found = get_login_config(&conn, site_id).unwrap().unwrap();
        assert_eq!(found.account_id, second_account);

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM login_configs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn readiness_flags_an_unconfigured_site_and_missing_selectors() {
        let conn = test_conn();
        let site_id = a_site(&conn);

        let readiness = check_readiness(&conn, site_id).unwrap();

        assert!(!readiness.ready);
        assert!(readiness.missing.iter().any(|m| m.contains("no login account configured")));
        for kind in LOGIN_SELECTOR_KINDS {
            assert!(readiness.missing.iter().any(|m| m.contains(kind)));
        }
    }

    #[test]
    fn readiness_is_true_once_fully_configured() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        let account_id = an_account(&conn, site_id);
        save_login_config(&conn, site_id, account_id).unwrap();
        confirm_all_login_selectors(&conn, site_id);

        let readiness = check_readiness(&conn, site_id).unwrap();

        assert!(readiness.ready, "missing: {:?}", readiness.missing);
        assert!(readiness.missing.is_empty());
    }

    #[test]
    fn deleting_the_configured_account_un_configures_login() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        let account_id = an_account(&conn, site_id);
        save_login_config(&conn, site_id, account_id).unwrap();
        confirm_all_login_selectors(&conn, site_id);

        conn.execute("DELETE FROM accounts WHERE id = ?1", params![account_id]).unwrap();

        assert!(get_login_config(&conn, site_id).unwrap().is_none());
        let readiness = check_readiness(&conn, site_id).unwrap();
        assert!(!readiness.ready);
        assert!(readiness.missing.iter().any(|m| m.contains("no login account configured")));
    }

    #[test]
    fn no_credential_value_is_stored_in_the_login_config_row() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        let account_id = an_account(&conn, site_id);
        save_login_config(&conn, site_id, account_id).unwrap();

        // The row carries only ids -- a compile-time guarantee too, since
        // LoginConfigView has no secret/username field at all.
        let columns: Vec<String> = conn
            .prepare("SELECT * FROM login_configs")
            .unwrap()
            .column_names()
            .into_iter()
            .map(str::to_string)
            .collect();
        assert_eq!(columns, vec!["site_id", "account_id"]);
    }
}
