//! Active profile selection (T30): a profile *is* an account (T08/T10
//! already let one installation hold many independent site+account
//! combinations; this doesn't duplicate that data into a second table),
//! this module only tracks which one the UI currently treats as "the
//! active profile" for Schedules/History to default their scope to. See
//! `contracts/profile/v1.md`.

use rusqlite::{Connection, OptionalExtension};

#[derive(Debug)]
pub enum ProfileError {
    Db(rusqlite::Error),
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProfileError::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for ProfileError {}

impl From<rusqlite::Error> for ProfileError {
    fn from(e: rusqlite::Error) -> Self {
        ProfileError::Db(e)
    }
}

/// The account id the UI currently treats as active, if any. `None`
/// means no profile is selected -- Schedules/History show every profile,
/// the same as before T30.
pub fn get_active_profile(conn: &Connection) -> Result<Option<i32>, ProfileError> {
    let active: Option<i32> = conn
        .query_row("SELECT active_account_id FROM app_state WHERE id = 1", [], |row| {
            row.get::<_, Option<i32>>(0)
        })
        .optional()?
        .flatten();
    Ok(active)
}

/// Sets (or clears, with `None`) the active profile. Doesn't validate
/// that `account_id` exists: the `accounts(id) ON DELETE SET NULL`
/// foreign key already keeps this from ever pointing at a deleted
/// account, and setting it to an id that was never valid would just make
/// `get_active_profile` return a value nothing resolves against --
/// harmless, not a correctness issue this function needs to police.
pub fn set_active_profile(conn: &Connection, account_id: Option<i32>) -> Result<(), ProfileError> {
    conn.execute(
        "UPDATE app_state SET active_account_id = ?1 WHERE id = 1",
        rusqlite::params![account_id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_and_migrate;
    use crate::sites::insert_site;

    fn test_conn() -> Connection {
        open_and_migrate(":memory:").expect("migration should succeed")
    }

    fn an_account(conn: &Connection) -> i32 {
        let site = insert_site(conn, "Contoh", "https://example.com").unwrap();
        crate::accounts::create_account(conn, site.id, "Utama", "alice", "hunter2-correct").unwrap().id
    }

    #[test]
    fn no_profile_is_active_by_default() {
        let conn = test_conn();
        assert_eq!(get_active_profile(&conn).unwrap(), None);
    }

    #[test]
    fn setting_and_clearing_the_active_profile_round_trips() {
        let conn = test_conn();
        let account_id = an_account(&conn);

        set_active_profile(&conn, Some(account_id)).unwrap();
        assert_eq!(get_active_profile(&conn).unwrap(), Some(account_id));

        set_active_profile(&conn, None).unwrap();
        assert_eq!(get_active_profile(&conn).unwrap(), None);
    }

    /// T30, AC-1/AC-3/AC-4: proves two independent site/account profiles
    /// coexist on one installation, and that each MVP feature keyed by
    /// site_id or account_id (allowlist, scheduling, history) stays scoped
    /// to its own profile -- adding and configuring the second profile
    /// never touches the first's allowlist entry, schedule, or run
    /// history.
    #[test]
    fn two_independent_profiles_do_not_interfere_with_each_others_data() {
        let conn = test_conn();

        let site_a = insert_site(&conn, "Situs A", "https://a.example.com").unwrap();
        let account_a =
            crate::accounts::create_account(&conn, site_a.id, "Utama", "alice", "hunter2-correct").unwrap();
        crate::allowlist::set_allowlist_entry(&conn, site_a.id, true).unwrap();
        crate::schedules::create_schedule(&conn, account_a.id, "08:00", "Asia/Jakarta", "mon,tue,wed,thu,fri")
            .unwrap();
        crate::runs::record_compliance_block(&conn, account_a.id, "manual").unwrap();

        // A second profile, added afterward, deliberately left unconfigured
        // (no allowlist entry, no schedule, no run) -- AC-3 requires that
        // just creating it doesn't disturb site A's configuration above.
        let site_b = insert_site(&conn, "Situs B", "https://b.example.com").unwrap();
        let account_b = crate::accounts::create_account(&conn, site_b.id, "Utama", "bob", "hunter2-correct").unwrap();

        // AC-1: both profiles genuinely coexist on this one installation.
        assert_eq!(crate::accounts::list_all_accounts(&conn).unwrap().len(), 2);

        // AC-3/AC-4: site A's state is exactly as configured, unaffected by
        // site B's existence; site B stays at its own (unconfigured)
        // defaults rather than inheriting anything from site A.
        assert!(crate::allowlist::is_allowed(&conn, site_a.id).unwrap());
        assert!(!crate::allowlist::is_allowed(&conn, site_b.id).unwrap());
        assert_eq!(crate::schedules::list_schedules(&conn, account_a.id).unwrap().len(), 1);
        assert_eq!(crate::schedules::list_schedules(&conn, account_b.id).unwrap().len(), 0);
        let history_a = crate::runs::list_run_history_page(&conn, Some(site_a.id), None, None, 10, 0).unwrap();
        let history_b = crate::runs::list_run_history_page(&conn, Some(site_b.id), None, None, 10, 0).unwrap();
        assert_eq!(history_a.len(), 1);
        assert_eq!(history_b.len(), 0);
    }

    #[test]
    fn deleting_the_active_profiles_site_clears_it_rather_than_dangling() {
        let conn = test_conn();
        let site = insert_site(&conn, "Contoh", "https://example.com").unwrap();
        let account = crate::accounts::create_account(&conn, site.id, "Utama", "alice", "hunter2-correct").unwrap();
        set_active_profile(&conn, Some(account.id)).unwrap();

        crate::sites::delete_site(&conn, site.id).unwrap();

        assert_eq!(
            get_active_profile(&conn).unwrap(),
            None,
            "ON DELETE SET NULL should clear the active profile, not leave a dangling account id"
        );
    }
}
