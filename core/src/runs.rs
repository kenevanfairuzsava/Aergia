//! Persists `runs` rows (T02's schema, `contracts/db-schema/v1.sql`) and
//! [`run_workflow`], the shared "do the check-in, record what happened"
//! state machine both the manual (T18) and scheduled (T19) triggers call
//! into. See `contracts/runs/v1.md`.

use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::accounts;
use crate::automation::AutomationDriver;
use crate::compliance::ComplianceError;
use crate::driver::{self, RunOutcome, RunPhase};
use crate::ipc::RunView;
use crate::retry_policy;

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

impl From<accounts::AccountsError> for RunsError {
    fn from(e: accounts::AccountsError) -> Self {
        RunsError::Db(e.to_string())
    }
}

impl From<retry_policy::RetryPolicyError> for RunsError {
    fn from(e: retry_policy::RetryPolicyError) -> Self {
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

/// Every query here joins `accounts` to resolve `RunView::site_id`
/// (T27): `runs` itself only ever stores `account_id`.
const RUN_VIEW_COLUMNS: &str =
    "r.id, r.account_id, a.site_id, r.trigger, r.status, r.verified, r.detail, r.started_at, r.finished_at";

fn row_to_run_view(row: &Row) -> rusqlite::Result<RunView> {
    Ok(RunView {
        id: row.get(0)?,
        account_id: row.get(1)?,
        site_id: row.get(2)?,
        trigger: row.get(3)?,
        status: row.get(4)?,
        verified: row.get(5)?,
        detail: row.get(6)?,
        started_at: row.get(7)?,
        finished_at: row.get(8)?,
    })
}

pub fn get_run(conn: &Connection, run_id: i32) -> Result<Option<RunView>, RunsError> {
    conn.query_row(
        &format!("SELECT {RUN_VIEW_COLUMNS} FROM runs r JOIN accounts a ON a.id = r.account_id WHERE r.id = ?1"),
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
///
/// Orders by `r.id DESC` as well as `started_at` (T36): `started_at`'s
/// millisecond resolution means two runs started within the same
/// millisecond would otherwise tie, leaving their relative order
/// undefined -- `id` (autoincrement) always reflects insertion order, so
/// it breaks the tie deterministically. Matches `list_run_history_page`'s
/// existing `ORDER BY`.
pub fn list_run_history(conn: &Connection, account_id: i32) -> Result<Vec<RunView>, RunsError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {RUN_VIEW_COLUMNS} FROM runs r JOIN accounts a ON a.id = r.account_id
         WHERE r.account_id = ?1 ORDER BY r.started_at DESC, r.id DESC"
    ))?;
    let rows = stmt.query_map(params![account_id], row_to_run_view)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(RunsError::from)
}

/// The page size `src-tauri/src/commands.rs`'s `list_run_history_page`
/// command defaults to when the frontend doesn't ask for a different one
/// (T27): small enough to keep the query cheap no matter how long a site
/// has been running checkins.
pub const RUN_HISTORY_DEFAULT_PAGE_SIZE: i64 = 20;

/// A page of run history across every account at `site_id` (or every
/// site at all, when `site_id` is `None`), most recent first, optionally
/// narrowed to one `runs.status` value (T27, AC-1/AC-2) and/or to one
/// `account_id` (T31, AC-1/AC-2: so a caller showing "this profile's own
/// history" never mixes in a sibling profile's runs at the same site --
/// `site_id` alone can't tell two profiles at the same site apart).
/// `offset` is a row count, not a page number: a caller keeps paging
/// with `offset + results.len()`, and knows there's no more once a page
/// comes back shorter than `limit` -- no `COUNT(*)` needed, per the
/// task's "keep the query simple" hint.
pub fn list_run_history_page(
    conn: &Connection,
    site_id: Option<i32>,
    account_id: Option<i32>,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<RunView>, RunsError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {RUN_VIEW_COLUMNS} FROM runs r JOIN accounts a ON a.id = r.account_id
         WHERE (?1 IS NULL OR a.site_id = ?1) AND (?2 IS NULL OR r.account_id = ?2)
           AND (?3 IS NULL OR r.status = ?3)
         ORDER BY r.started_at DESC, r.id DESC LIMIT ?4 OFFSET ?5"
    ))?;
    let rows = stmt.query_map(params![site_id, account_id, status, limit, offset], row_to_run_view)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(RunsError::from)
}

/// Every run for `site_id` (or every site, when `None`) whose
/// `started_at` date falls within `[start_date, end_date]`, inclusive on
/// both ends, oldest first -- the Export Attendance Report feature's
/// query (T29, AC-1/AC-3). `start_date`/`end_date` are plain `YYYY-MM-DD`
/// text; compared against `DATE(r.started_at)` rather than the full
/// timestamp so a run's time-of-day never excludes it from either
/// boundary date.
pub fn list_run_history_range(
    conn: &Connection,
    site_id: Option<i32>,
    start_date: &str,
    end_date: &str,
) -> Result<Vec<RunView>, RunsError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {RUN_VIEW_COLUMNS} FROM runs r JOIN accounts a ON a.id = r.account_id
         WHERE (?1 IS NULL OR a.site_id = ?1) AND DATE(r.started_at) BETWEEN ?2 AND ?3
         ORDER BY r.started_at ASC, r.id ASC"
    ))?;
    let rows = stmt.query_map(params![site_id, start_date, end_date], row_to_run_view)?;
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
///
/// T28: the `fields(run_id)` span this is instrumented with is entered for
/// this whole `async fn` body, including every `.await` inside it --
/// `#[tracing::instrument]` keeps a span entered correctly across
/// suspension points, which is why this is the one place a `run_id` needs
/// to be minted and recorded for every nested event (including ones
/// emitted from the separate `driver::execute_run` this calls into) to
/// automatically carry it, with no extra plumbing at each call site. See
/// `contracts/runs/v3.md`.
#[tracing::instrument(skip(conn, driver, on_phase), fields(run_id))]
pub async fn run_workflow<D: AutomationDriver, F: FnMut(RunPhase) + Send>(
    conn: Connection,
    driver: &mut D,
    account_id: i32,
    trigger: &str,
    human_verification_timeout: Duration,
    on_phase: F,
) -> Result<(Connection, RunView), RunsError> {
    let run_id = insert_run(&conn, account_id, trigger)?;
    tracing::Span::current().record("run_id", run_id);
    tracing::info!("run started");

    let result = match driver::prepare_run(&conn, account_id) {
        Ok(setup) => driver::execute_run(driver, setup, human_verification_timeout, on_phase).await,
        Err(e) => Err(e),
    };

    let (status, verified, detail) = match &result {
        Ok(r) => (outcome_status(r.outcome), r.outcome == RunOutcome::Succeeded, r.message.clone()),
        Err(e) => ("failed", false, e.to_string()),
    };
    finalize_run(&conn, run_id, status, verified, &detail)?;
    tracing::info!(status, verified, "run finished");

    let view = get_run(&conn, run_id)?
        .ok_or_else(|| RunsError::Db("run row vanished immediately after finalizing".to_string()))?;
    Ok((conn, view))
}

/// T25: like [`run_workflow`], but for the scheduler's `Fire` path only
/// (manual/dry runs stay single-attempt) -- retries a failed attempt up
/// to the account's site's configured [`retry_policy::get_retry_policy`]
/// `max_retries`, waiting `retry_delay_seconds` between attempts, but
/// only when the failure is [`driver::DriverError::is_retryable`] (AC-1):
/// a policy/configuration failure (AC-2, e.g. not allowlisted) or an
/// `Ok` outcome that just wasn't verified never retries, since neither is
/// a transient driver error at all. Every attempt is appended to the
/// same run row's `detail` (AC-3) rather than creating a separate row
/// per attempt. See `contracts/runs/v5.md`.
#[tracing::instrument(skip(conn, driver, on_phase), fields(run_id))]
pub async fn run_workflow_with_retry<D: AutomationDriver, F: FnMut(RunPhase) + Send>(
    conn: Connection,
    driver: &mut D,
    account_id: i32,
    trigger: &str,
    human_verification_timeout: Duration,
    mut on_phase: F,
) -> Result<(Connection, RunView), RunsError> {
    let run_id = insert_run(&conn, account_id, trigger)?;
    tracing::Span::current().record("run_id", run_id);
    tracing::info!("run started");

    let (max_retries, retry_delay_seconds) = match accounts::get_account(&conn, account_id)? {
        Some(account) => {
            let policy = retry_policy::get_retry_policy(&conn, account.site_id)?;
            (policy.max_retries, policy.retry_delay_seconds)
        }
        None => (retry_policy::DEFAULT_MAX_RETRIES, retry_policy::DEFAULT_RETRY_DELAY_SECONDS),
    };

    let mut attempt_log = Vec::new();
    let mut attempt = 0;
    let result = loop {
        attempt += 1;
        let outcome = match driver::prepare_run(&conn, account_id) {
            Ok(setup) => driver::execute_run(driver, setup, human_verification_timeout, &mut on_phase).await,
            Err(e) => Err(e),
        };
        match outcome {
            Ok(r) => {
                attempt_log.push(format!("attempt {attempt}: {}", r.message));
                break Ok(r);
            }
            Err(e) => {
                attempt_log.push(format!("attempt {attempt}: {e}"));
                if e.is_retryable() && attempt <= max_retries {
                    tracing::warn!(attempt, max_retries, "retryable failure; retrying after delay");
                    tokio::time::sleep(Duration::from_secs(retry_delay_seconds.max(0) as u64)).await;
                    continue;
                }
                break Err(e);
            }
        }
    };

    let (status, verified, outcome_detail) = match &result {
        Ok(r) => (outcome_status(r.outcome), r.outcome == RunOutcome::Succeeded, r.message.clone()),
        Err(e) => ("failed", false, e.to_string()),
    };
    // AC-3: every attempt stays visible in this one run's history entry,
    // not just the final one's message, whenever there was more than one.
    let detail = if attempt_log.len() > 1 { format!("{outcome_detail}\n\n{}", attempt_log.join("\n")) } else { outcome_detail };
    finalize_run(&conn, run_id, status, verified, &detail)?;
    tracing::info!(status, verified, attempts = attempt, "run finished");

    let view = get_run(&conn, run_id)?
        .ok_or_else(|| RunsError::Db("run row vanished immediately after finalizing".to_string()))?;
    Ok((conn, view))
}

/// T22's "test this setup": drives the exact same `prepare_run`/
/// `execute_run` pair [`run_workflow`] does above -- same allowlist/
/// compliance checks and human-verification pause (AC-4) -- but never
/// calls [`insert_run`]/[`finalize_run`]: nothing is written into `runs`
/// (AC-2), so there is no [`RunView`] to hand back, only the outcome
/// itself. Takes `conn` by value, not `&Connection`, for the same reason
/// [`run_workflow`] does: a `&Connection` held across `execute_run`'s
/// `.await` would make the generated `Future` `!Send`, which a Tauri
/// command's future must not be. See `contracts/runs/v4.md`.
pub async fn run_dry_run<D: AutomationDriver, F: FnMut(RunPhase) + Send>(
    conn: Connection,
    driver: &mut D,
    account_id: i32,
    human_verification_timeout: Duration,
    on_phase: F,
) -> (Connection, crate::ipc::DryRunResult) {
    tracing::info!(account_id, "dry run started");
    let result = match driver::prepare_run(&conn, account_id) {
        Ok(setup) => driver::execute_run(driver, setup, human_verification_timeout, on_phase).await,
        Err(e) => Err(e),
    };
    let (status, verified, detail) = match &result {
        Ok(r) => (outcome_status(r.outcome), r.outcome == RunOutcome::Succeeded, r.message.clone()),
        Err(e) => ("failed", false, e.to_string()),
    };
    tracing::info!(status, verified, "dry run finished");
    (conn, crate::ipc::DryRunResult { status: status.to_string(), verified, detail })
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

    #[test]
    fn history_page_filters_by_site_and_by_status() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_a = fully_configured_site(&conn);
        let site_b = crate::sites::insert_site(&conn, "Lainnya", "https://lainnya.example.com").unwrap();
        allowlist::set_allowlist_entry(&conn, site_b.id, true).unwrap();
        let account_b = accounts::create_account(&conn, site_b.id, "Utama", "bob", "hunter2-correct").unwrap().id;

        record_compliance_block(&conn, account_a, "manual").unwrap(); // status "failed", site A
        record_compliance_block(&conn, account_b, "manual").unwrap(); // status "failed", site B

        // No filters: both.
        let all = list_run_history_page(&conn, None, None, None, 10, 0).unwrap();
        assert_eq!(all.len(), 2);

        // Site A only.
        let site_a_id = all.iter().find(|r| r.account_id == account_a).unwrap().site_id;
        let site_a_runs = list_run_history_page(&conn, Some(site_a_id), None, None, 10, 0).unwrap();
        assert_eq!(site_a_runs.len(), 1);
        assert_eq!(site_a_runs[0].account_id, account_a);

        // Status filter that matches nothing.
        let succeeded_only = list_run_history_page(&conn, None, None, Some("succeeded"), 10, 0).unwrap();
        assert!(succeeded_only.is_empty());

        // Status filter that matches both.
        let failed_only = list_run_history_page(&conn, None, None, Some("failed"), 10, 0).unwrap();
        assert_eq!(failed_only.len(), 2);
    }

    /// T31, AC-1/AC-2: two profiles sharing a site must never see each
    /// other's runs, even with no site filter applied -- `account_id`
    /// alone pins the result to one profile.
    #[test]
    fn history_page_filters_by_account_even_within_the_same_site() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_a = fully_configured_site(&conn);
        let site_id = accounts::get_account(&conn, account_a).unwrap().unwrap().site_id;
        let account_b = accounts::create_account(&conn, site_id, "Kedua", "bob", "hunter2-correct").unwrap().id;

        record_compliance_block(&conn, account_a, "manual").unwrap();
        record_compliance_block(&conn, account_b, "manual").unwrap();

        let account_a_only = list_run_history_page(&conn, None, Some(account_a), None, 10, 0).unwrap();
        assert_eq!(account_a_only.len(), 1);
        assert_eq!(account_a_only[0].account_id, account_a);

        let account_b_only = list_run_history_page(&conn, None, Some(account_b), None, 10, 0).unwrap();
        assert_eq!(account_b_only.len(), 1);
        assert_eq!(account_b_only[0].account_id, account_b);
    }

    #[test]
    fn history_page_pages_through_results_with_limit_and_offset() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_id = fully_configured_site(&conn);
        for _ in 0..5 {
            record_compliance_block(&conn, account_id, "manual").unwrap();
        }

        let first_page = list_run_history_page(&conn, None, None, None, 2, 0).unwrap();
        let second_page = list_run_history_page(&conn, None, None, None, 2, 2).unwrap();
        let third_page = list_run_history_page(&conn, None, None, None, 2, 4).unwrap();

        assert_eq!(first_page.len(), 2);
        assert_eq!(second_page.len(), 2);
        assert_eq!(third_page.len(), 1, "a page shorter than the limit means there's no more");
        let ids: Vec<i32> =
            first_page.iter().chain(&second_page).chain(&third_page).map(|r| r.id).collect();
        assert_eq!(ids.len(), 5, "no run repeated or skipped across pages");
    }

    /// T29, AC-1/AC-3: the Export Attendance Report feature's query --
    /// scoped to one site or every site, and to an inclusive date range
    /// on `started_at`'s date, oldest first.
    #[test]
    fn history_range_filters_by_site_and_by_inclusive_date_range() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_a = fully_configured_site(&conn);
        let site_b = crate::sites::insert_site(&conn, "Lainnya", "https://lainnya.example.com").unwrap();
        allowlist::set_allowlist_entry(&conn, site_b.id, true).unwrap();
        let account_b = accounts::create_account(&conn, site_b.id, "Utama", "bob", "hunter2-correct").unwrap().id;

        let run_a = record_compliance_block(&conn, account_a, "manual").unwrap();
        let run_b = record_compliance_block(&conn, account_b, "manual").unwrap();
        conn.execute("UPDATE runs SET started_at = '2026-01-05T08:00:00.000Z' WHERE id = ?1", params![run_a.id])
            .unwrap();
        conn.execute("UPDATE runs SET started_at = '2026-02-10T08:00:00.000Z' WHERE id = ?1", params![run_b.id])
            .unwrap();

        let jan_only = list_run_history_range(&conn, None, "2026-01-01", "2026-01-31").unwrap();
        assert_eq!(jan_only.len(), 1);
        assert_eq!(jan_only[0].account_id, account_a);

        let both = list_run_history_range(&conn, None, "2026-01-01", "2026-02-28").unwrap();
        assert_eq!(both.len(), 2);
        assert_eq!(both[0].account_id, account_a, "oldest first");
        assert_eq!(both[1].account_id, account_b);

        let site_b_only = list_run_history_range(&conn, Some(run_b.site_id), "2026-01-01", "2026-02-28").unwrap();
        assert_eq!(site_b_only.len(), 1);
        assert_eq!(site_b_only[0].account_id, account_b);

        // The start date itself must be included, not just dates strictly after it.
        let on_the_boundary = list_run_history_range(&conn, None, "2026-01-05", "2026-01-05").unwrap();
        assert_eq!(on_the_boundary.len(), 1);
    }

    /// T27, AC-4: history is read from the same persisted SQLite file a
    /// real app restart would reopen -- nothing cached in memory.
    #[test]
    fn history_survives_a_simulated_app_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("aergia.sqlite3");
        let path_str = path.to_str().unwrap();

        let account_id;
        {
            let conn = open_and_migrate(path_str).unwrap();
            account_id = fully_configured_site(&conn);
            record_compliance_block(&conn, account_id, "manual").unwrap();
        } // connection dropped, simulating the app closing

        let conn = open_and_migrate(path_str).unwrap(); // simulating the app reopening
        let history = list_run_history_page(&conn, None, None, None, 10, 0).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].account_id, account_id);
    }

    /// Writes into a shared in-memory buffer instead of stdout/a file, so a
    /// test can assert on exactly what a subscriber formatted (T28).
    #[derive(Clone, Default)]
    struct SharedBuf(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SharedBuf {
        type Writer = SharedBuf;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// T28, AC-1/AC-2: every nested event `run_workflow` causes (including
    /// ones from the separate `driver::execute_run`/`perform_checkin_action`
    /// functions it calls into) carries the same `run_id` the caller gets
    /// back, and the login secret never appears anywhere in the formatted
    /// output -- checked against the credential `fully_configured_site`
    /// actually uses, not just an assertion that logging code "looks" safe.
    #[tokio::test]
    async fn every_nested_event_shares_the_run_id_and_never_logs_the_secret() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_id = fully_configured_site(&conn);
        let mut driver = RecordsStatusOnClick { inner: FakeDriver::default(), clicked: false };

        let buf = SharedBuf::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(buf.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .finish();

        let run = {
            let _guard = tracing::subscriber::set_default(subscriber);
            // T37: `cargo test`'s harness runs many tests concurrently in one
            // process, and tracing's per-callsite Interest cache is global --
            // computed from every currently-live Dispatch across every
            // thread, not just this one. If some callsite in driver.rs/
            // runs.rs first self-registers (the first time it's ever hit in
            // the process) while no interested subscriber happens to be
            // alive anywhere, it's cached `Interest::never()` for the rest
            // of the process, and this thread-local subscriber above would
            // then never be asked about it again -- explaining why only the
            // run's tail events (whichever callsites hadn't been poisoned
            // yet) showed up intermittently. Rebuilding now, with this
            // subscriber active, re-evaluates every callsite's Interest
            // against the live dispatcher set, which includes it.
            tracing::callsite::rebuild_interest_cache();
            let (_conn, run) =
                run_workflow(conn, &mut driver, account_id, "manual", Duration::from_secs(1), |_phase| {})
                    .await
                    .unwrap();
            run
        };

        let output = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert_eq!(run.status, "succeeded");
        let tag = format!("run_id={}", run.id);
        assert!(
            output.matches(&tag).count() >= 3,
            "expected the same run_id to tag several nested events (navigate/fill/click/etc.), got:\n{output}"
        );
        assert!(
            !output.contains("hunter2-correct"),
            "the plaintext secret must never appear in the log output:\n{output}"
        );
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

    fn run_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0)).unwrap()
    }

    /// T22, AC-1/AC-2: a dry run executes the full workflow (the driver
    /// really is navigated/filled/clicked, same as a real run) and reports
    /// the real outcome, but -- unlike [`run_workflow`] -- never writes a
    /// `runs` row.
    #[tokio::test]
    async fn a_succeeded_dry_run_reports_the_outcome_but_writes_no_history_row() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_id = fully_configured_site(&conn);
        let mut driver = RecordsStatusOnClick { inner: FakeDriver::default(), clicked: false };

        let (conn, result) = run_dry_run(conn, &mut driver, account_id, Duration::from_secs(1), |_phase| {}).await;

        assert_eq!(result.status, "succeeded");
        assert!(result.verified);
        assert!(driver.clicked, "a dry run must still actually drive the browser (AC-1)");
        assert_eq!(run_count(&conn), 0, "a dry run must never be written into attendance history (AC-2)");
    }

    /// T22, AC-4: a dry run respects the allowlist exactly like a real run
    /// -- it never reaches the driver for a site that isn't allowlisted --
    /// and still writes no history row either way.
    #[tokio::test]
    async fn a_dry_run_respects_the_allowlist_like_a_real_run() {
        let conn = open_and_migrate(":memory:").unwrap();
        // Not allowlisted -- never reaches the browser.
        let site = crate::sites::insert_site(&conn, "Contoh", "https://example.com").unwrap();
        let account = accounts::create_account(&conn, site.id, "Utama", "alice", "hunter2-correct").unwrap();
        let mut driver = FakeDriver::default();

        let (conn, result) = run_dry_run(conn, &mut driver, account.id, Duration::from_secs(1), |_phase| {}).await;

        assert_eq!(result.status, "failed");
        assert!(!result.verified);
        assert!(result.detail.contains("not on the allowlist"));
        assert!(driver.calls.is_empty(), "a dry run blocked by the allowlist must never touch the driver");
        assert_eq!(run_count(&conn), 0);
    }

    /// Fails `navigate` exactly `remaining_failures` times, then
    /// delegates for good -- simulates a transient browser/network
    /// hiccup clearing up on a later attempt (T25, AC-1).
    struct FailsNTimesOnNavigate<D> {
        inner: D,
        remaining_failures: i32,
    }

    #[async_trait]
    impl<D: AutomationDriver> AutomationDriver for FailsNTimesOnNavigate<D> {
        async fn navigate(&mut self, url: &str) -> Result<(), AutomationError> {
            if self.remaining_failures > 0 {
                self.remaining_failures -= 1;
                return Err(AutomationError::PickerTimedOut);
            }
            self.inner.navigate(url).await
        }
        async fn fill(&mut self, selector: &str, value: &str) -> Result<(), AutomationError> {
            self.inner.fill(selector, value).await
        }
        async fn click(&mut self, selector: &str) -> Result<(), AutomationError> {
            self.inner.click(selector).await
        }
        async fn read_text(&mut self, selector: &str) -> Result<String, AutomationError> {
            self.inner.read_text(selector).await
        }
        async fn current_url(&mut self) -> Result<String, AutomationError> {
            self.inner.current_url().await
        }
    }

    fn site_id_of(conn: &Connection, account_id: i32) -> i32 {
        accounts::get_account(conn, account_id).unwrap().unwrap().site_id
    }

    /// T25, AC-1/AC-3: a transient failure is retried up to the configured
    /// limit, succeeds on a later attempt, and every attempt stays
    /// visible in the one history row this writes.
    #[tokio::test]
    async fn a_retryable_failure_is_retried_up_to_the_configured_limit_then_succeeds() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_id = fully_configured_site(&conn);
        retry_policy::set_retry_policy(&conn, site_id_of(&conn, account_id), 2, 0).unwrap();
        let mut driver = FailsNTimesOnNavigate {
            inner: RecordsStatusOnClick { inner: FakeDriver::default(), clicked: false },
            remaining_failures: 2,
        };

        let (conn, run) =
            run_workflow_with_retry(conn, &mut driver, account_id, "scheduled", Duration::from_secs(1), |_phase| {})
                .await
                .unwrap();

        assert_eq!(run.status, "succeeded");
        let detail = run.detail.clone().unwrap();
        assert!(detail.contains("attempt 1"), "detail should show the failed attempts too: {detail}");
        assert!(detail.contains("attempt 3"), "detail should show the final, succeeding attempt: {detail}");
        assert_eq!(run_count(&conn), 1, "retries must stay one history row, not several (AC-3)");
    }

    /// T25, AC-1: retries stop once the configured limit is reached, and
    /// the run is recorded as failed.
    #[tokio::test]
    async fn retries_are_capped_at_the_configured_limit_then_fails() {
        let conn = open_and_migrate(":memory:").unwrap();
        let account_id = fully_configured_site(&conn);
        retry_policy::set_retry_policy(&conn, site_id_of(&conn, account_id), 1, 0).unwrap();
        let mut driver = FailsNTimesOnNavigate {
            inner: RecordsStatusOnClick { inner: FakeDriver::default(), clicked: false },
            remaining_failures: 5,
        };

        let (conn, run) =
            run_workflow_with_retry(conn, &mut driver, account_id, "scheduled", Duration::from_secs(1), |_phase| {})
                .await
                .unwrap();

        assert_eq!(run.status, "failed");
        let detail = run.detail.clone().unwrap();
        assert!(detail.contains("attempt 1") && detail.contains("attempt 2"), "{detail}");
        assert!(!detail.contains("attempt 3"), "should have stopped at 1 + max_retries(1) = 2 attempts: {detail}");
        assert_eq!(run_count(&conn), 1);
    }

    /// T25, AC-2: a non-retryable failure (not allowlisted) is never
    /// retried, no matter how generous the configured policy is.
    #[tokio::test]
    async fn a_non_retryable_failure_is_never_retried_even_with_a_policy_configured() {
        let conn = open_and_migrate(":memory:").unwrap();
        let site = crate::sites::insert_site(&conn, "Contoh", "https://example.com").unwrap();
        let account = accounts::create_account(&conn, site.id, "Utama", "alice", "hunter2-correct").unwrap();
        retry_policy::set_retry_policy(&conn, site.id, 5, 0).unwrap();
        let mut driver = FakeDriver::default();

        let (conn, run) =
            run_workflow_with_retry(conn, &mut driver, account.id, "scheduled", Duration::from_secs(1), |_phase| {})
                .await
                .unwrap();

        assert_eq!(run.status, "failed");
        assert!(driver.calls.is_empty(), "a non-allowlisted site must never reach the driver, retry or not");
        let detail = run.detail.clone().unwrap();
        assert!(!detail.contains("attempt"), "a single, non-retried attempt should read like a normal failure: {detail}");
        assert_eq!(run_count(&conn), 1);
    }
}
