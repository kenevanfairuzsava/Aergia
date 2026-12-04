//! Persists `runs` rows (T02's schema, `contracts/db-schema/v1.sql`) and
//! [`run_workflow`], the shared "do the check-in, record what happened"
//! state machine both the manual (T18) and scheduled (T19) triggers call
//! into. See `contracts/runs/v1.md`.

use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::automation::AutomationDriver;
use crate::compliance::ComplianceError;
use crate::driver::{self, RunOutcome, RunPhase};
use crate::ipc::RunView;

#[derive(Debug)]
pub enum RunsError {
    Db(String),
}

impl std::fmt::Display for RunsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunsError::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for RunsError {}

impl From<rusqlite::Error> for RunsError {
    fn from(e: rusqlite::Error) -> Self {
        RunsError::Db(e.to_string())
    }
}

/// `runs.status` for a [`RunOutcome`], per `contracts/browser-driver/v3.md`'s
/// handover note: `Unverified` has no distinct status of its own in T02's
/// schema, so it's recorded the same as a setup/automation failure --
/// `'failed'`, with `verified` left `false` either way.
fn outcome_status(outcome: RunOutcome) -> &'static str {
    match outcome {
        RunOutcome::Succeeded => "succeeded",
        RunOutcome::Unverified => "failed",
        RunOutcome::SkippedDuplicate => "skipped_duplicate",
        RunOutcome::AwaitingHuman => "awaiting_human",
    }
}

fn insert_run(conn: &Connection, account_id: i32, trigger: &str) -> Result<i32, RunsError> {
    conn.execute(
        "INSERT INTO runs (account_id, trigger, status) VALUES (?1, ?2, 'running')",
        params![account_id, trigger],
    )?;
    Ok(conn.last_insert_rowid() as i32)
}

fn finalize_run(conn: &Connection, run_id: i32, status: &str, verified: bool, detail: &str) -> Result<(), RunsError> {
    conn.execute(
        "UPDATE runs SET status = ?1, verified = ?2, detail = ?3,
            finished_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
         WHERE id = ?4",
        params![status, verified, detail, run_id],
    )?;
    Ok(())
}

fn row_to_run_view(row: &Row) -> rusqlite::Result<RunView> {
    Ok(RunView {
        id: row.get(0)?,
        account_id: row.get(1)?,
        trigger: row.get(2)?,
        status: row.get(3)?,
        verified: row.get(4)?,
        detail: row.get(5)?,
    })
}

pub fn get_run(conn: &Connection, run_id: i32) -> Result<Option<RunView>, RunsError> {
    conn.query_row(
        "SELECT id, account_id, trigger, status, verified, detail FROM runs WHERE id = ?1",
        params![run_id],
        row_to_run_view,
    )
    .map(Some)
    .or_else(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        e => Err(e.into()),
    })
}

/// Every run recorded for `account_id`, most recent first.
pub fn list_run_history(conn: &Connection, account_id: i32) -> Result<Vec<RunView>, RunsError> {
    let mut stmt = conn.prepare(
        "SELECT id, account_id, trigger, status, verified, detail FROM runs
         WHERE account_id = ?1 ORDER BY started_at DESC",
    )?;
    let rows = stmt.query_map(params![account_id], row_to_run_view)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(RunsError::from)
}

/// The `started_at` of the most recent `'scheduled'`-trigger run recorded
/// for `account_id`, if any -- what `crate::scheduler::decide` (T19) uses
/// to tell "already ran today" apart from "due, or missed." `started_at`
/// is stored as `strftime('%Y-%m-%dT%H:%M:%fZ', 'now')` text (T02's
/// schema default); parsed with the matching RFC 3339 format.
pub fn last_scheduled_run_started_at(conn: &Connection, account_id: i32) -> Result<Option<DateTime<Utc>>, RunsError> {
    let text: Option<String> = conn
        .query_row(
            "SELECT started_at FROM runs WHERE account_id = ?1 AND trigger = 'scheduled'
             ORDER BY started_at DESC LIMIT 1",
            params![account_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(text.and_then(|t| DateTime::parse_from_rfc3339(&t).ok().map(|dt| dt.with_timezone(&Utc))))
}

/// Records a `'failed'` run explaining that the site is flagged as
/// compliance-prohibited (T26, AC-4), without ever touching a driver.
/// Unlike `run_workflow`, which only discovers this (via
/// `driver::prepare_run`) after a driver already exists, this is meant to
/// be called by a Tauri command (`trigger_run`, the scheduler's tick)
/// *before* launching one at all -- the caller must already have checked
/// `compliance::is_prohibited` itself (AC-1: the browser must never even
/// start for a flagged site).
pub fn record_compliance_block(conn: &Connection, account_id: i32, trigger: &str) -> Result<RunView, RunsError> {
    let run_id = insert_run(conn, account_id, trigger)?;
    finalize_run(conn, run_id, "failed", false, &ComplianceError::Prohibited.to_string())?;
    get_run(conn, run_id)?.ok_or_else(|| RunsError::Db("run row vanished immediately after finalizing".to_string()))
}

/// The state machine shared by the manual (T18) and scheduled (T19)
/// triggers: records a `runs` row, drives [`driver::run_checkin`], and
/// finalizes that row with whatever outcome -- or setup/automation error --
/// came back. Never propagates that error as `Err`: a failed run is
/// recorded as `runs.status = 'failed'`, same as [`RunOutcome::Unverified`]
/// (T18, AC-4 -- a caller gets a readable [`RunView`], not an exception, for
/// every way a run can end). `Err` is reserved for this function's own
/// bookkeeping failing (e.g. the `INSERT`/`UPDATE` itself erroring).
///
/// Takes an **owned** `Connection` rather than `&Connection`: it needs one
/// both before and after `.await`-ing `run_checkin`, and only an owned
/// value -- not a borrow, which would require `Connection: Sync` (it isn't)
/// -- can safely be part of an async fn's state across an `.await` point.
/// Callers should open a connection dedicated to this one run rather than
/// share one guarded by a `std::sync::Mutex` (see `contracts/runs/v1.md`).
/// Returns the `Connection` back alongside the result (rather than dropping
/// it) so a caller that already owns one -- including a caller running
/// several workflows in sequence -- isn't forced to reopen it each time.
///
/// Calls `driver::prepare_run` (sync) and `driver::execute_run` (async, no
/// `Connection` involved) separately rather than the combined
/// `driver::run_checkin` -- seeing the comment on `driver::RunSetup` for
/// why: `conn` (owned here, unlike `run_checkin`'s borrowed parameter)
/// needs to still be around after the one `.await` in this function (to
/// finalize the run row), and that's only safe for this function's own
/// `Future` to be `Send` if nothing borrowed from `conn` is itself part of
/// that `.await`'s state.
pub async fn run_workflow<D: AutomationDriver, F: FnMut(RunPhase) + Send>(
    conn: Connection,
    driver: &mut D,
    account_id: i32,
    trigger: &str,
    human_verification_timeout: Duration,
    on_phase: F,
) -> Result<(Connection, RunView), RunsError> {
    let run_id = insert_run(&conn, account_id, trigger)?;

    let result = match driver::prepare_run(&conn, account_id) {
        Ok(setup) => driver::execute_run(driver, setup, human_verification_timeout, on_phase).await,
        Err(e) => Err(e),
    };

    let (status, verified, detail) = match &result {
        Ok(r) => (outcome_status(r.outcome), r.outcome == RunOutcome::Succeeded, r.message.clone()),
        Err(e) => ("failed", false, e.to_string()),
    };
    finalize_run(&conn, run_id, status, verified, &detail)?;

    let view = get_run(&conn, run_id)?
        .ok_or_else(|| RunsError::Db("run row vanished immediately after finalizing".to_string()))?;
    Ok((conn, view))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts;
    use crate::automation::{AutomationError, FakeDriver};
    use crate::allowlist;
    use crate::db::open_and_migrate;
    use crate::selectors;
    use async_trait::async_trait;

    fn fully_configured_site(conn: &Connection) -> i32 {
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
        account.id
    }

    /// Like T17's test-only wrapper in `driver.rs`: `#status` only gets its
    /// confirmation text once it is *clicked* (the check-in action), so a
    /// test can tell T17's pre-check read apart from T16's post-click read.
    struct RecordsStatusOnClick {
        inner: FakeDriver,
        clicked: bool,
    }

    #[async_trait]
    impl AutomationDriver for RecordsStatusOnClick {
        async fn navigate(&mut self, url: &str) -> Result<(), AutomationError> {
            self.inner.navigate(url).await
        }
        async fn fill(&mut self, selector: &str, value: &str) -> Result<(), AutomationError> {
            self.inner.fill(selector, value).await
        }
        async fn click(&mut self, selector: &str) -> Result<(), AutomationError> {
            if selector == "#status" {
                self.clicked = true;
                self.inner.texts.insert("#status".to_string(), "Checked in at 08:01".to_string());
            }
            self.inner.click(selector).await
        }
        async fn read_text(&mut self, selector: &str) -> Result<String, AutomationError> {
            self.inner.read_text(selector).await
        }
        async fn current_url(&mut self) -> Result<String, AutomationError> {
            self.inner.current_url().await
        }
    }

    #[tokio::test]
    async fn a_succeeded_run_is_recorded_with_verified_true() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_id = fully_configured_site(&conn);
        let mut driver = RecordsStatusOnClick { inner: FakeDriver::default(), clicked: false };

        let (_conn, run) = run_workflow(conn, &mut driver, account_id, "manual", Duration::from_secs(1), |_phase| {})
            .await
            .unwrap();

        assert_eq!(run.status, "succeeded");
        assert!(run.verified);
        assert_eq!(run.trigger, "manual");
        assert_eq!(run.account_id, account_id);
        assert!(driver.clicked);
    }

    #[tokio::test]
    async fn a_duplicate_run_is_recorded_as_skipped_not_failed() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_id = fully_configured_site(&conn);
        let mut driver = FakeDriver::default();
        driver.texts.insert("#status".to_string(), "Checked in at 07:45".to_string());

        let (_conn, run) = run_workflow(conn, &mut driver, account_id, "manual", Duration::from_secs(1), |_phase| {})
            .await
            .unwrap();

        assert_eq!(run.status, "skipped_duplicate");
        assert!(!run.verified);
        assert!(!driver.calls.iter().any(|c| c == "click:#status"));
    }

    #[tokio::test]
    async fn a_setup_failure_is_recorded_as_failed_rather_than_returned_as_err() {
        let conn = open_and_migrate(":memory:").unwrap();
        // Not allowlisted -- a setup failure, never reaching the browser.
        let site = crate::sites::insert_site(&conn, "Contoh", "https://example.com").unwrap();
        let account = accounts::create_account(&conn, site.id, "Utama", "alice", "hunter2-correct").unwrap();
        let mut driver = FakeDriver::default();

        let (_conn, run) = run_workflow(conn, &mut driver, account.id, "manual", Duration::from_secs(1), |_phase| {})
            .await
            .expect("a setup failure should still produce a recorded RunView, not an Err (AC-4)");

        assert_eq!(run.status, "failed");
        assert!(!run.verified);
        assert!(run.detail.as_deref().unwrap_or("").contains("allowlist"));
    }

    #[test]
    fn record_compliance_block_records_a_failed_run_without_a_driver() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_id = fully_configured_site(&conn);

        let run = record_compliance_block(&conn, account_id, "manual").unwrap();

        assert_eq!(run.status, "failed");
        assert!(!run.verified);
        assert_eq!(run.trigger, "manual");
        assert!(run.detail.as_deref().unwrap_or("").contains("prohibits automation"));
    }

    #[tokio::test]
    async fn run_history_lists_most_recent_first() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_id = fully_configured_site(&conn);
        let mut driver = FakeDriver::default();
        driver.texts.insert("#status".to_string(), "Checked in at 07:45".to_string());

        let (conn, first) =
            run_workflow(conn, &mut driver, account_id, "manual", Duration::from_secs(1), |_phase| {})
                .await
                .unwrap();
        let (conn, second) =
            run_workflow(conn, &mut driver, account_id, "manual", Duration::from_secs(1), |_phase| {})
                .await
                .unwrap();

        let history = list_run_history(&conn, account_id).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].id, second.id);
        assert_eq!(history[1].id, first.id);
    }
}
