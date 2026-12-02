//! Confirmed selector persistence against T02's `selectors` table.
//!
//! The exact `kind` tags are fixed here (see [`SELECTOR_KINDS`]) so this
//! task, T13 (browser driver), T15 (human verification pause), T16
//! (post-run verification), and T17 (pre-run duplicate check) all agree on
//! the same strings -- see `contracts/selectors/v1.md` and
//! `contracts/selectors/v2.md`.

use rusqlite::{Connection, params};

use crate::ipc::SelectorView;

/// The element T15's driver checks for a human-verification step (CAPTCHA,
/// OTP, MFA): unlike the other kinds, it's optional -- most sites never
/// show one, so a site with no `human_verification` selector saved simply
/// skips the check, per `contracts/selectors/v2.md`.
pub const HUMAN_VERIFICATION_KIND: &str = "human_verification";

/// Every selector kind T12's picker UI collects, in display order.
pub const SELECTOR_KINDS: &[&str] = &[
    "login_username",
    "login_password",
    "login_submit",
    "checkin_status",
    HUMAN_VERIFICATION_KIND,
];

#[derive(Debug)]
pub enum SelectorsError {
    Db(rusqlite::Error),
}

impl std::fmt::Display for SelectorsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SelectorsError::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for SelectorsError {}

impl From<rusqlite::Error> for SelectorsError {
    fn from(e: rusqlite::Error) -> Self {
        SelectorsError::Db(e)
    }
}

/// Saves (inserting or updating) a confirmed selector for `site_id`, setting
/// `confirmed_at` to now.
pub fn save_selector(
    conn: &Connection,
    site_id: i32,
    kind: &str,
    selector_value: &str,
) -> Result<SelectorView, SelectorsError> {
    conn.execute(
        "INSERT INTO selectors (site_id, kind, selector_value, confirmed_at)
         VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT(site_id, kind) DO UPDATE SET
            selector_value = excluded.selector_value,
            confirmed_at = excluded.confirmed_at",
        params![site_id, kind, selector_value],
    )?;
    conn.query_row(
        "SELECT site_id, kind, selector_value, confirmed_at FROM selectors WHERE site_id = ?1 AND kind = ?2",
        params![site_id, kind],
        |row| {
            Ok(SelectorView {
                site_id: row.get(0)?,
                kind: row.get(1)?,
                selector_value: row.get(2)?,
                confirmed_at: row.get(3)?,
            })
        },
    )
    .map_err(SelectorsError::from)
}

/// Lists every selector confirmed so far for `site_id` (re-opening setup
/// for an existing site should show these, per T12's AC-4).
pub fn list_selectors(conn: &Connection, site_id: i32) -> Result<Vec<SelectorView>, SelectorsError> {
    let mut stmt = conn
        .prepare("SELECT site_id, kind, selector_value, confirmed_at FROM selectors WHERE site_id = ?1 ORDER BY kind")?;
    let rows = stmt.query_map(params![site_id], |row| {
        Ok(SelectorView {
            site_id: row.get(0)?,
            kind: row.get(1)?,
            selector_value: row.get(2)?,
            confirmed_at: row.get(3)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(SelectorsError::from)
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
    fn saving_a_selector_then_listing_returns_it() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        save_selector(&conn, site_id, "login_username", "#username").unwrap();

        let selectors = list_selectors(&conn, site_id).unwrap();
        assert_eq!(selectors.len(), 1);
        assert_eq!(selectors[0].kind, "login_username");
        assert_eq!(selectors[0].selector_value, "#username");
        assert!(selectors[0].confirmed_at.is_some());
    }

    #[test]
    fn saving_the_same_kind_again_updates_it_in_place() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        save_selector(&conn, site_id, "login_submit", "#old-submit").unwrap();
        save_selector(&conn, site_id, "login_submit", "#new-submit").unwrap();

        let selectors = list_selectors(&conn, site_id).unwrap();
        assert_eq!(selectors.len(), 1, "should update, not duplicate, the row");
        assert_eq!(selectors[0].selector_value, "#new-submit");
    }

    #[test]
    fn reopening_shows_every_previously_saved_kind() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        for kind in SELECTOR_KINDS {
            save_selector(&conn, site_id, kind, &format!("#{kind}")).unwrap();
        }

        let selectors = list_selectors(&conn, site_id).unwrap();
        assert_eq!(selectors.len(), SELECTOR_KINDS.len());
    }
}
