//! Browser Automation Driver core (documented at
//! `contracts/browser-driver/v1.md`): given an account, drives the
//! installed browser (T07) through the login + check-in flow using that
//! account's site's confirmed selectors (T12) and decrypted credentials
//! (T10), after first checking the allowlist (T09). No UI or Tauri
//! concerns here -- callable identically from a manual or scheduled
//! trigger, which only ever need an `account_id`.

use rusqlite::Connection;

use crate::accounts::{self, AccountsError};
use crate::allowlist::{self, AllowlistError};
use crate::automation::{AutomationDriver, AutomationError};
use crate::selectors::{self, SelectorsError};
use crate::sites::{self, SitesError};

/// The outcome of one check-in attempt. Always returned on a run that got
/// past setup (allowlist/selectors/credentials all resolved); setup
/// failures are reported as [`DriverError`] instead, since nothing in the
/// browser was attempted for those.
#[derive(Debug, Clone, PartialEq)]
pub struct RunResult {
    pub succeeded: bool,
    pub message: String,
    /// The text read from the `checkin_status` element after the run, if
    /// any -- the primitive later tasks (T16) build result verification on.
    pub checkin_status_text: Option<String>,
}

#[derive(Debug)]
pub enum DriverError {
    /// `ensure_allowed` rejected the site: no browser action was attempted.
    NotAllowlisted,
    /// The account (and therefore its site) doesn't exist.
    AccountNotFound,
    /// The site has no row at all (shouldn't happen if the FK held, but
    /// checked explicitly rather than assumed).
    SiteNotFound,
    /// One of the 4 required selector kinds was never confirmed (T12).
    MissingSelector(&'static str),
    Db(String),
    Credential(String),
    Automation(AutomationError),
}

impl std::fmt::Display for DriverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DriverError::NotAllowlisted => write!(f, "this site is not on the allowlist; automation is blocked"),
            DriverError::AccountNotFound => write!(f, "account not found"),
            DriverError::SiteNotFound => write!(f, "site not found"),
            DriverError::MissingSelector(kind) => write!(f, "no confirmed selector for '{kind}'; run selector setup first"),
            DriverError::Db(e) => write!(f, "database error: {e}"),
            DriverError::Credential(e) => write!(f, "credential error: {e}"),
            DriverError::Automation(e) => write!(f, "browser automation error: {e}"),
        }
    }
}

impl std::error::Error for DriverError {}

impl From<AllowlistError> for DriverError {
    fn from(e: AllowlistError) -> Self {
        match e {
            AllowlistError::NotAllowlisted => DriverError::NotAllowlisted,
            AllowlistError::Db(e) => DriverError::Db(e.to_string()),
        }
    }
}

impl From<AccountsError> for DriverError {
    fn from(e: AccountsError) -> Self {
        match e {
            AccountsError::NotFound => DriverError::AccountNotFound,
            AccountsError::Db(e) => DriverError::Db(e.to_string()),
            AccountsError::Credential(e) => DriverError::Credential(e.to_string()),
        }
    }
}

impl From<SitesError> for DriverError {
    fn from(e: SitesError) -> Self {
        DriverError::Db(e.to_string())
    }
}

impl From<SelectorsError> for DriverError {
    fn from(e: SelectorsError) -> Self {
        match e {
            SelectorsError::Db(e) => DriverError::Db(e.to_string()),
        }
    }
}

impl From<AutomationError> for DriverError {
    fn from(e: AutomationError) -> Self {
        DriverError::Automation(e)
    }
}

fn find_selector(all: &[crate::ipc::SelectorView], kind: &'static str) -> Result<String, DriverError> {
    all.iter()
        .find(|s| s.kind == kind)
        .map(|s| s.selector_value.clone())
        .ok_or(DriverError::MissingSelector(kind))
}

/// Logs in and performs the check-in action for `account_id`, driving
/// `driver` (a real [`crate::automation::ChromiumoxideDriver`] or, in
/// tests, [`crate::automation::FakeDriver`]).
///
/// Checks the allowlist **first**: if the account's site isn't allowed,
/// this returns `Err(DriverError::NotAllowlisted)` before `driver` is asked
/// to do anything at all.
///
/// `checkin_status`'s selector is used two ways, since T12's selector set
/// has no separate action/status pair: it is clicked (performing the
/// check-in action) and then read (producing [`RunResult::checkin_status_text`]).
/// See `contracts/browser-driver/v1.md`.
pub async fn run_checkin<D: AutomationDriver>(
    conn: &Connection,
    driver: &mut D,
    account_id: i32,
) -> Result<RunResult, DriverError> {
    let account = accounts::get_account(conn, account_id)?.ok_or(DriverError::AccountNotFound)?;

    allowlist::ensure_allowed(conn, account.site_id)?;

    let site = sites::get_site(conn, account.site_id)?.ok_or(DriverError::SiteNotFound)?;
    let all_selectors = selectors::list_selectors(conn, account.site_id)?;
    let username_selector = find_selector(&all_selectors, "login_username")?;
    let password_selector = find_selector(&all_selectors, "login_password")?;
    let submit_selector = find_selector(&all_selectors, "login_submit")?;
    let status_selector = find_selector(&all_selectors, "checkin_status")?;

    let (username, secret) = accounts::get_account_credentials(conn, account_id)
        .map_err(DriverError::from)?;

    driver.navigate(&site.base_url).await?;
    driver.fill(&username_selector, &username).await?;
    driver.fill(&password_selector, &secret).await?;
    // `secret` is never used again after this point and is dropped at the
    // end of this function's scope -- it is not cached or logged anywhere.
    driver.click(&submit_selector).await?;
    driver.click(&status_selector).await?;
    let checkin_status_text = driver.read_text(&status_selector).await?;

    Ok(RunResult {
        succeeded: true,
        message: "login and check-in action completed".to_string(),
        checkin_status_text: Some(checkin_status_text),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::FakeDriver;
    use crate::db::open_and_migrate;

    fn fully_configured_site(conn: &Connection) -> (i32, i32) {
        let site = crate::sites::insert_site(conn, "Contoh", "https://example.com").unwrap();
        allowlist::set_allowlist_entry(conn, site.id, true).unwrap();
        for (kind, value) in [
            ("login_username", "#username"),
            ("login_password", "#password"),
            ("login_submit", "#submit"),
            ("checkin_status", "#status"),
        ] {
            selectors::save_selector(conn, site.id, kind, value).unwrap();
        }
        let account = accounts::create_account(conn, site.id, "Utama", "alice", "hunter2-correct").unwrap();
        (site.id, account.id)
    }

    #[tokio::test]
    async fn runs_the_full_flow_against_the_fake_driver() {
        let conn = open_and_migrate(":memory:").unwrap();
        let (_site_id, account_id) = fully_configured_site(&conn);

        let mut driver = FakeDriver::default();
        driver.texts.insert("#status".to_string(), "Checked in at 08:01".to_string());

        let result = run_checkin(&conn, &mut driver, account_id).await.unwrap();

        assert!(result.succeeded);
        assert_eq!(result.checkin_status_text.as_deref(), Some("Checked in at 08:01"));
        assert_eq!(
            driver.calls,
            vec![
                "navigate:https://example.com",
                "fill:#username=alice",
                "fill:#password=hunter2-correct",
                "click:#submit",
                "click:#status",
            ]
        );
    }

    #[tokio::test]
    async fn refuses_a_non_allowlisted_site_before_any_browser_action() {
        let conn = open_and_migrate(":memory:").unwrap();
        let site = crate::sites::insert_site(&conn, "Contoh", "https://example.com").unwrap();
        // Deliberately not allowlisted, and selectors/account still set up
        // so the only thing that could block this is the allowlist check.
        for (kind, value) in [
            ("login_username", "#username"),
            ("login_password", "#password"),
            ("login_submit", "#submit"),
            ("checkin_status", "#status"),
        ] {
            selectors::save_selector(&conn, site.id, kind, value).unwrap();
        }
        let account = accounts::create_account(&conn, site.id, "Utama", "alice", "hunter2-correct").unwrap();

        let mut driver = FakeDriver::default();
        let err = run_checkin(&conn, &mut driver, account.id).await.unwrap_err();

        assert!(matches!(err, DriverError::NotAllowlisted));
        assert!(
            driver.calls.is_empty(),
            "no browser action should have been attempted, got {:?}",
            driver.calls
        );
    }

    #[tokio::test]
    async fn reports_a_missing_selector_instead_of_a_raw_error() {
        let conn = open_and_migrate(":memory:").unwrap();
        let site = crate::sites::insert_site(&conn, "Contoh", "https://example.com").unwrap();
        allowlist::set_allowlist_entry(&conn, site.id, true).unwrap();
        // Only 3 of the 4 required selectors confirmed.
        for (kind, value) in [
            ("login_username", "#username"),
            ("login_password", "#password"),
            ("login_submit", "#submit"),
        ] {
            selectors::save_selector(&conn, site.id, kind, value).unwrap();
        }
        let account = accounts::create_account(&conn, site.id, "Utama", "alice", "hunter2-correct").unwrap();

        let mut driver = FakeDriver::default();
        let err = run_checkin(&conn, &mut driver, account.id).await.unwrap_err();

        assert!(matches!(err, DriverError::MissingSelector("checkin_status")));
    }

    /// Real end-to-end check (AC-1): drives a real chromiumoxide-launched
    /// browser through the whole flow against an inline test page with
    /// genuine form fields, not just the fake.
    #[tokio::test]
    async fn runs_the_full_flow_against_a_real_browser_and_test_page() {
        use crate::automation::{ChromiumoxideDriver, find_installed_browser};

        if find_installed_browser().is_none() {
            eprintln!("no installed Chrome/Edge found, skipping live browser test");
            return;
        }
        let _guard = crate::automation::BROWSER_TEST_LOCK.lock().await;

        const TEST_PAGE: &str = "data:text/html,\
            <html><body>\
            <input id=\"user\" />\
            <input id=\"pass\" type=\"password\" />\
            <button id=\"go\" onclick=\"document.getElementById('status').textContent='done'\">Login</button>\
            <span id=\"status\">pending</span>\
            </body></html>";

        let conn = open_and_migrate(":memory:").unwrap();
        let site = crate::sites::insert_site(&conn, "Test Page", TEST_PAGE).unwrap();
        allowlist::set_allowlist_entry(&conn, site.id, true).unwrap();
        for (kind, value) in [
            ("login_username", "#user"),
            ("login_password", "#pass"),
            ("login_submit", "#go"),
            ("checkin_status", "#status"),
        ] {
            selectors::save_selector(&conn, site.id, kind, value).unwrap();
        }
        let account = accounts::create_account(&conn, site.id, "Utama", "alice", "hunter2-correct").unwrap();

        let mut driver = ChromiumoxideDriver::launch()
            .await
            .expect("should launch and connect to the installed browser");

        let result = run_checkin(&conn, &mut driver, account.id)
            .await
            .expect("the real-browser run should succeed");

        assert!(result.succeeded);
        assert_eq!(result.checkin_status_text.as_deref(), Some("done"));
    }
}
