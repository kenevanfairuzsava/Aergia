//! Browser Automation Driver core (documented at
//! `contracts/browser-driver/v9.md`): given an account, drives the
//! installed browser (T07) through the login + check-in flow using that
//! account's site's confirmed selectors (T12) and decrypted credentials
//! (T10), after first checking the site isn't compliance-prohibited (T26)
//! and then checking the allowlist (T09). No UI or Tauri concerns here --
//! callable identically from a manual or scheduled trigger, which only
//! ever need an `account_id`.
//!
//! Also pauses for human verification (T15): if the site has a
//! `human_verification` selector confirmed (T12) and it's showing after
//! login, the run waits for the user to clear it in the (always-visible,
//! T07) browser window, up to a timeout, rather than ever trying to solve
//! or script past it.
//!
//! And verifies the result (T16) rather than assuming success from a
//! successful click: [`verify_checkin`] decides from the `checkin_status`
//! element's own text whether the run is confirmed.
//!
//! And checks for a duplicate before acting at all (T17): the same
//! `checkin_status` element is read -- and judged with the same
//! [`verify_checkin`] -- right before the check-in action, skipping it
//! entirely if today's attendance is already showing.
//!
//! And reports its own progress (T18): [`run_checkin`] takes an `on_phase`
//! callback, called with a [`RunPhase`] every time the run moves to a new
//! coarse stage, so a caller (e.g. the manual/scheduled trigger in
//! `crate::runs`) can show live status without polling anything.
//!
//! And emits a detailed audit trail (T28): [`execute_run`] logs an
//! `info`-level event at each step (navigate, fill a selector, click,
//! pause/resume for human verification, perform the check-in action, the
//! final outcome) and a `debug`-level event for the `checkin_status` text
//! read before/after acting -- every nested event here is automatically
//! tagged with the calling `crate::runs::run_workflow`'s `run_id` span, and
//! a `fill` call never logs its value, whether that's a login secret or a
//! custom check-in step's text.
//!
//! And names where it broke (T22, `contracts/browser-driver/v9.md`): every
//! driver call in [`execute_run`]/[`perform_checkin_action`] is wrapped so
//! a failure becomes [`DriverError::StepFailed`], naming the step (e.g.
//! "fill login username") rather than only the raw automation error --
//! this is what lets [`crate::runs::run_dry_run`]'s "test this setup"
//! report exactly which step broke.

use std::time::Duration;

use rusqlite::Connection;

use crate::accounts::{self, AccountsError};
use crate::allowlist::{self, AllowlistError};
use crate::automation::{AutomationDriver, AutomationError};
use crate::checkin_steps::{self, CheckinStepsError};
use crate::compliance::{self, ComplianceError};
use crate::ipc::{CheckinStep, CheckinStepAction};
use crate::selectors::{self, SelectorsError, HUMAN_VERIFICATION_KIND};
use crate::sites::{self, SitesError};

/// How often [`run_checkin`] re-checks whether a detected human-
/// verification step has cleared.
const HUMAN_VERIFICATION_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// The timeout production callers should pass to [`run_checkin`] for its
/// `human_verification_timeout` parameter; tests use a much shorter one so
/// the timeout path doesn't make the suite slow.
pub const DEFAULT_HUMAN_VERIFICATION_TIMEOUT: Duration = Duration::from_secs(300);

/// What happened on a run that got past setup (allowlist/selectors/
/// credentials all resolved). Setup failures are reported as
/// [`DriverError`] instead, since nothing in the browser was attempted for
/// those.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    /// The check-in action was taken **and** [`verify_checkin`] found real
    /// confirmation evidence on the page afterward (T16) -- never set just
    /// because the click itself didn't error.
    Succeeded,
    /// The check-in action was taken, but the page gave no confirmation
    /// signal afterward (T16, AC-2): not assumed successful, and not
    /// reported as an `Err` either, since nothing about the automation
    /// itself failed.
    Unverified,
    /// The `checkin_status` element already showed confirmation evidence
    /// *before* the check-in action was taken (T17): attendance was
    /// already recorded today, so the action was skipped rather than
    /// repeated. Matches `runs.status`'s existing `skipped_duplicate` value.
    SkippedDuplicate,
    /// A human-verification step (CAPTCHA/OTP/MFA) was detected and had not
    /// cleared by `human_verification_timeout` (T15, AC-4): needs a
    /// person's attention, not silently failed.
    AwaitingHuman,
}

/// A coarse, user-facing stage of an in-progress run (T18, AC-2), reported
/// via `run_checkin`'s `on_phase` callback as the run moves through it --
/// separate from [`RunOutcome`], which is only known once the run ends.
/// Not every run visits every phase (e.g. [`RunPhase::Paused`] only happens
/// if a human-verification step is actually detected).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunPhase {
    /// Logging in, or performing the check-in action itself.
    Running,
    /// Reading `checkin_status` before acting, to decide whether today's
    /// attendance is already recorded (T17).
    Checking,
    /// Waiting on a detected human-verification step to clear (T15).
    Paused,
    /// The check-in action was taken and its result has been read and
    /// judged by [`verify_checkin`] (T16) -- the run is about to return.
    Verified,
}

/// The `on_phase` callback's string for `phase`, used for anything (e.g. a
/// Tauri event payload) that needs `RunPhase` outside this crate.
pub fn phase_label(phase: RunPhase) -> &'static str {
    match phase {
        RunPhase::Running => "running",
        RunPhase::Checking => "checking",
        RunPhase::Paused => "paused",
        RunPhase::Verified => "verified",
    }
}

/// The outcome of one check-in attempt. See [`RunOutcome`].
#[derive(Debug, Clone, PartialEq)]
pub struct RunResult {
    pub outcome: RunOutcome,
    pub message: String,
    /// The text read from the `checkin_status` element after the run, if
    /// any -- the primitive later tasks (T16) build result verification on.
    /// `None` when the run paused for human verification: the check-in
    /// action was never reached.
    pub checkin_status_text: Option<String>,
}

#[derive(Debug)]
pub enum DriverError {
    /// `ensure_not_prohibited` rejected the site (T26): checked before
    /// `NotAllowlisted`, since a compliance-prohibited site is blocked
    /// regardless of its allowlist entry.
    ComplianceProhibited,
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
    /// T22, AC-3: a driver call failed partway through `execute_run` or
    /// `perform_checkin_action` -- names which named step was in progress
    /// (e.g. "fill login username", "custom check-in step 2 (click)"),
    /// not just the raw CDP error on its own, so a dry run (or a real
    /// run) can tell the user exactly where a broken selector or step
    /// broke.
    StepFailed { step: String, source: AutomationError },
}

impl std::fmt::Display for DriverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DriverError::ComplianceProhibited => write!(f, "this site prohibits automation; please check in manually"),
            DriverError::NotAllowlisted => write!(f, "this site is not on the allowlist; automation is blocked"),
            DriverError::AccountNotFound => write!(f, "account not found"),
            DriverError::SiteNotFound => write!(f, "site not found"),
            DriverError::MissingSelector(kind) => write!(f, "no confirmed selector for '{kind}'; run selector setup first"),
            DriverError::Db(e) => write!(f, "database error: {e}"),
            DriverError::Credential(e) => write!(f, "credential error: {e}"),
            DriverError::Automation(e) => write!(f, "browser automation error: {e}"),
            DriverError::StepFailed { step, source } => write!(f, "step '{step}' failed: {source}"),
        }
    }
}

impl std::error::Error for DriverError {}

impl DriverError {
    /// T25, AC-1/AC-2: explicit classification, matched by variant --
    /// never guessed from `to_string()`. Only a driver-level browser/
    /// network hiccup is retryable; a policy decision (compliance/
    /// allowlist), a configuration problem (missing selector/account/
    /// site/credential), or a database error is not -- retrying any of
    /// those would just fail the same way again.
    pub fn is_retryable(&self) -> bool {
        matches!(self, DriverError::Automation(_) | DriverError::StepFailed { .. })
    }
}

impl From<ComplianceError> for DriverError {
    fn from(e: ComplianceError) -> Self {
        match e {
            ComplianceError::Prohibited => DriverError::ComplianceProhibited,
            ComplianceError::Db(e) => DriverError::Db(e.to_string()),
        }
    }
}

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

impl From<CheckinStepsError> for DriverError {
    fn from(e: CheckinStepsError) -> Self {
        DriverError::Db(e.to_string())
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

/// Like [`find_selector`], but for a kind that's allowed to be absent
/// (`human_verification`, T15): no selector saved just means this site
/// never shows one, not a setup error.
fn find_selector_opt(all: &[crate::ipc::SelectorView], kind: &str) -> Option<String> {
    all.iter().find(|s| s.kind == kind).map(|s| s.selector_value.clone())
}

/// Whether `selector` currently matches a visibly non-empty element on the
/// page -- the per-site heuristic T15 calls for, since there's no
/// universal CAPTCHA/OTP signature. A selector that matches nothing (the
/// expected case on every normal run) reads the same as one with no text,
/// not as a [`DriverError`]: absence is never treated as a setup failure.
async fn human_verification_showing<D: AutomationDriver>(driver: &mut D, selector: &str) -> bool {
    matches!(driver.read_text(selector).await, Ok(text) if !text.trim().is_empty())
}

/// Whether `status_text` (read from the `checkin_status` element right
/// after the check-in click) counts as real confirmation evidence (T16).
///
/// There's no universal "success" string across sites, the same problem
/// T15 has with CAPTCHA signatures, and the task scopes this to reusing
/// the existing `checkin_status` selector rather than a second
/// configurable pattern -- so this is deliberately the simplest rule that
/// still refuses to assume success: the element must have had *some*
/// visible text. A blank read means the click didn't produce anything the
/// page itself confirmed, so it is never reported as [`RunOutcome::Succeeded`].
/// Isolated as a pure function (no `Connection`/driver involved) so it's
/// unit-testable against recorded/fake page states on its own (T16, AC-3).
pub fn verify_checkin(status_text: &str) -> bool {
    !status_text.trim().is_empty()
}

/// Performs the check-in action itself (T21): `setup`'s saved custom step
/// sequence, run in order, or -- when none was ever saved for this site
/// (AC-3) -- the original behavior of a single click on `status_selector`
/// (reusing it as the action trigger, same as before T21: T12's selector
/// set has no separate action/status pair). Either way, the caller still
/// reads `status_selector` afterward for T16's verification; this function
/// only performs the action, never reads the result.
/// T22, AC-3: names which step [`execute_run`]/[`perform_checkin_action`]
/// was on when `source` failed, so the message says where it broke, not
/// just what the raw driver error was.
fn step_failed(step: &str, source: AutomationError) -> DriverError {
    DriverError::StepFailed { step: step.to_string(), source }
}

async fn perform_checkin_action<D: AutomationDriver>(driver: &mut D, setup: &RunSetup) -> Result<(), DriverError> {
    if setup.checkin_steps.is_empty() {
        tracing::info!(selector = %setup.status_selector, "performing check-in action: default click (no custom steps saved)");
        driver
            .click(&setup.status_selector)
            .await
            .map_err(|e| step_failed("perform check-in action (default click)", e))?;
        return Ok(());
    }
    // T28, AC-2: logs the selector and action kind only, never a Fill
    // step's value -- that value is user-authored page content, not a
    // credential, but there's no reason to treat it differently from one.
    for (index, step) in setup.checkin_steps.iter().enumerate() {
        match step.action {
            CheckinStepAction::Click => {
                tracing::info!(step = index, selector = %step.selector, action = "click", "performing check-in action: custom step");
                driver
                    .click(&step.selector)
                    .await
                    .map_err(|e| step_failed(&format!("custom check-in step {index} (click)"), e))?
            }
            CheckinStepAction::Fill => {
                tracing::info!(step = index, selector = %step.selector, action = "fill", "performing check-in action: custom step");
                driver
                    .fill(&step.selector, step.value.as_deref().unwrap_or(""))
                    .await
                    .map_err(|e| step_failed(&format!("custom check-in step {index} (fill)"), e))?
            }
        }
    }
    Ok(())
}

/// Polls `selector` until it stops showing (returns `true`) or `timeout`
/// elapses (returns `false`). Never clicks, fills, or otherwise acts on
/// the verification element itself (T15, AC-3) -- only reads it.
async fn wait_for_human_verification_to_clear<D: AutomationDriver>(
    driver: &mut D,
    selector: &str,
    timeout: Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if !human_verification_showing(driver, selector).await {
            return true;
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return false;
        }
        tokio::time::sleep(HUMAN_VERIFICATION_POLL_INTERVAL.min(remaining)).await;
    }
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
/// check-in action) and then read (producing [`RunResult::checkin_status_text`]
/// and, via [`verify_checkin`], [`RunResult::outcome`] -- T16: a run is only
/// [`RunOutcome::Succeeded`] once that read text is real confirmation
/// evidence, never just because the click didn't error).
///
/// `human_verification_timeout` bounds how long a detected CAPTCHA/OTP/MFA
/// step (T15) is waited out before giving up as [`RunOutcome::AwaitingHuman`]
/// rather than hanging forever; production callers should pass
/// [`DEFAULT_HUMAN_VERIFICATION_TIMEOUT`]. See `contracts/browser-driver/v2.md`.
pub async fn run_checkin<D: AutomationDriver, F: FnMut(RunPhase) + Send>(
    conn: &Connection,
    driver: &mut D,
    account_id: i32,
    human_verification_timeout: Duration,
    on_phase: F,
) -> Result<RunResult, DriverError> {
    let setup = prepare_run(conn, account_id)?;
    execute_run(driver, setup, human_verification_timeout, on_phase).await
}

/// Everything [`execute_run`] needs from the database, read once up front --
/// an owned snapshot so the rest of the run (all of it `.await`s on
/// `driver`, never on a `Connection` again) can be driven from an async
/// context whose `Future` must itself be `Send` (e.g. a Tauri command,
/// T18), without that `Future` ever holding a database connection -- or a
/// borrow of one -- live across an `.await` point.
///
/// This matters because `rusqlite::Connection` is `Send` but not `Sync`, so
/// `&Connection` is not `Send`, and (empirically verified against this
/// `rustc`) an async fn's borrowed parameter counts against its generated
/// `Future`'s `Send`-ness for the *whole* function, not just up to its last
/// actual use -- so [`run_checkin`] itself (which takes `conn: &Connection`
/// as a parameter spanning its one `.await`) can never be `Send`-safe to
/// call from such a context, no matter where `conn` stops being read
/// inside it. Splitting the `&Connection`-dependent setup into its own
/// plain (non-`async`) function sidesteps the problem entirely: a sync
/// function call has no generator/`Future` of its own for `Send` to be
/// asked about.
pub(crate) struct RunSetup {
    site_id: i32,
    site_base_url: String,
    username_selector: String,
    password_selector: String,
    submit_selector: String,
    status_selector: String,
    human_verification_selector: Option<String>,
    /// The site's custom check-in action sequence (T21), in order. Empty
    /// means no custom sequence was ever saved for this site: `execute_run`
    /// then falls back to its original single click on `status_selector`
    /// (AC-3).
    checkin_steps: Vec<CheckinStep>,
    username: String,
    secret: String,
}

pub(crate) fn prepare_run(conn: &Connection, account_id: i32) -> Result<RunSetup, DriverError> {
    let account = accounts::get_account(conn, account_id)?.ok_or(DriverError::AccountNotFound)?;

    // T26: checked before the allowlist, per the task's own hint -- a
    // compliance-prohibited site is blocked regardless of its allowlist
    // entry.
    compliance::ensure_not_prohibited(conn, account.site_id)?;
    allowlist::ensure_allowed(conn, account.site_id)?;

    let site = sites::get_site(conn, account.site_id)?.ok_or(DriverError::SiteNotFound)?;
    let all_selectors = selectors::list_selectors(conn, account.site_id)?;
    let username_selector = find_selector(&all_selectors, "login_username")?;
    let password_selector = find_selector(&all_selectors, "login_password")?;
    let submit_selector = find_selector(&all_selectors, "login_submit")?;
    let status_selector = find_selector(&all_selectors, "checkin_status")?;
    let human_verification_selector = find_selector_opt(&all_selectors, HUMAN_VERIFICATION_KIND);
    let checkin_steps = checkin_steps::get_checkin_steps(conn, account.site_id)?;

    let (username, secret) = accounts::get_account_credentials(conn, account_id).map_err(DriverError::from)?;

    Ok(RunSetup {
        site_id: account.site_id,
        site_base_url: site.base_url,
        username_selector,
        password_selector,
        submit_selector,
        status_selector,
        human_verification_selector,
        checkin_steps,
        username,
        secret,
    })
}

/// The `conn`-free, `.await`-heavy rest of a run: everything [`run_checkin`]
/// does once setup (see [`prepare_run`]) has resolved. See [`run_checkin`]
/// for what each step means; this only exists separately so callers whose
/// own `Future` must be `Send` (T18's `crate::runs::run_workflow`) can call
/// [`prepare_run`] and this directly instead, without ever letting a
/// `Connection` borrow span an `.await`.
pub(crate) async fn execute_run<D: AutomationDriver, F: FnMut(RunPhase) + Send>(
    driver: &mut D,
    setup: RunSetup,
    human_verification_timeout: Duration,
    mut on_phase: F,
) -> Result<RunResult, DriverError> {
    on_phase(RunPhase::Running);
    tracing::info!(url = %setup.site_base_url, "navigating to site");
    driver
        .navigate(&setup.site_base_url)
        .await
        .map_err(|e| step_failed("navigate to site", e))?;
    // T28, AC-2: every `fill` call below logs only the selector it's
    // filling, never the value -- true for the login secret here and for
    // every custom check-in step's `Fill` value in `perform_checkin_action`,
    // uniformly, rather than special-casing which values count as
    // "credentials."
    tracing::info!(selector = %setup.username_selector, "filling login username");
    driver
        .fill(&setup.username_selector, &setup.username)
        .await
        .map_err(|e| step_failed("fill login username", e))?;
    tracing::info!(selector = %setup.password_selector, "filling login password");
    driver
        .fill(&setup.password_selector, &setup.secret)
        .await
        .map_err(|e| step_failed("fill login password", e))?;
    // `setup.secret` is never used again after this point and is dropped at
    // the end of this function's scope -- it is not cached or logged
    // anywhere.
    tracing::info!(selector = %setup.submit_selector, "submitting login form");
    driver
        .click(&setup.submit_selector)
        .await
        .map_err(|e| step_failed("submit login form", e))?;

    if let Some(selector) = &setup.human_verification_selector {
        if human_verification_showing(driver, selector).await {
            tracing::warn!(
                site_id = setup.site_id,
                "human verification detected after login; pausing for the user to clear it"
            );
            on_phase(RunPhase::Paused);
            let cleared = wait_for_human_verification_to_clear(driver, selector, human_verification_timeout).await;
            if !cleared {
                tracing::warn!("human verification did not clear before the timeout; giving up as AwaitingHuman");
                return Ok(RunResult {
                    outcome: RunOutcome::AwaitingHuman,
                    message: "paused for human verification (CAPTCHA/OTP/MFA); timed out waiting for it to clear"
                        .to_string(),
                    checkin_status_text: None,
                });
            }
            tracing::info!("human verification cleared; resuming");
            on_phase(RunPhase::Running);
        }
    }

    // T17: read the live page state before taking the check-in action --
    // never from local history -- and skip the action if it already shows
    // confirmation evidence for today. Reuses verify_checkin (T16) so
    // "evidence of completion" means the same thing whether read before or
    // after the check-in click, against the same selector.
    on_phase(RunPhase::Checking);
    let pre_check_status_text = driver
        .read_text(&setup.status_selector)
        .await
        .map_err(|e| step_failed("read checkin_status before acting", e))?;
    // debug, not info: this is the live checkin_status element's own short
    // text (never a full page dump, AC-2), but still finer-grained page
    // state than the step narrative above -- visible once AERGIA_LOG=debug
    // is set, without any code change (AC-4).
    tracing::debug!(status_text = %pre_check_status_text, "read checkin_status before acting");
    if verify_checkin(&pre_check_status_text) {
        tracing::info!("attendance already recorded for today; skipping the check-in action");
        return Ok(RunResult {
            outcome: RunOutcome::SkippedDuplicate,
            message: format!(
                "already recorded for today (status: \"{pre_check_status_text}\"); skipping the check-in action"
            ),
            checkin_status_text: Some(pre_check_status_text),
        });
    }

    on_phase(RunPhase::Running);
    perform_checkin_action(driver, &setup).await?;
    let checkin_status_text = driver
        .read_text(&setup.status_selector)
        .await
        .map_err(|e| step_failed("read checkin_status after acting", e))?;
    tracing::debug!(status_text = %checkin_status_text, "read checkin_status after acting");
    on_phase(RunPhase::Verified);

    if verify_checkin(&checkin_status_text) {
        tracing::info!("check-in verified as succeeded");
        Ok(RunResult {
            outcome: RunOutcome::Succeeded,
            message: "login and check-in action completed".to_string(),
            checkin_status_text: Some(checkin_status_text),
        })
    } else {
        tracing::warn!("check-in was attempted, but the page gave no confirmation signal");
        Ok(RunResult {
            outcome: RunOutcome::Unverified,
            message: "check-in was attempted, but the page gave no confirmation signal; not reporting this as a success"
                .to_string(),
            checkin_status_text: Some(checkin_status_text),
        })
    }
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

    /// Also covers T21, AC-3: `fully_configured_site` never saves a custom
    /// check-in step sequence, so this exercises the fallback path --
    /// `perform_checkin_action` must still reduce to the original single
    /// click on `status_selector`.
    #[tokio::test]
    async fn runs_the_full_flow_against_the_fake_driver() {
        let conn = open_and_migrate(":memory:").unwrap();
        let (_site_id, account_id) = fully_configured_site(&conn);

        // #status starts blank (no attendance yet, AC-2 of T17) and only
        // gets its confirmation text once the check-in action itself is
        // clicked -- the way a real page's status element works, and the
        // only way a FakeDriver can tell apart T17's pre-check read from
        // T16's post-click read.
        let mut driver = RecordsStatusOnClick {
            inner: FakeDriver::default(),
            status_selector: "#status".to_string(),
            confirmation_text: "Checked in at 08:01".to_string(),
            clicked: false,
        };

        let result = run_checkin(&conn, &mut driver, account_id, Duration::from_secs(1), |_phase| {})
            .await
            .unwrap();

        assert_eq!(result.outcome, RunOutcome::Succeeded);
        assert_eq!(result.checkin_status_text.as_deref(), Some("Checked in at 08:01"));
        assert_eq!(
            driver.inner.calls,
            vec![
                "navigate:https://example.com",
                "fill:#username=alice",
                "fill:#password=hunter2-correct",
                "click:#submit",
                "click:#status",
            ]
        );
    }

    /// T18, AC-2: a normal run (no human verification needed) reports
    /// Running (login) -> Checking (T17's pre-check) -> Running (the
    /// check-in click) -> Verified (T16's post-click judgement), in order.
    /// Paused never fires since this site has no `human_verification`
    /// selector configured.
    #[tokio::test]
    async fn reports_running_checking_and_verified_phases_for_a_normal_run() {
        let conn = open_and_migrate(":memory:").unwrap();
        let (_site_id, account_id) = fully_configured_site(&conn);
        let mut driver = RecordsStatusOnClick {
            inner: FakeDriver::default(),
            status_selector: "#status".to_string(),
            confirmation_text: "Checked in at 08:01".to_string(),
            clicked: false,
        };

        let phases = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let phases_clone = phases.clone();
        let result = run_checkin(&conn, &mut driver, account_id, Duration::from_secs(1), move |phase| {
            phases_clone.lock().unwrap().push(phase);
        })
        .await
        .unwrap();

        assert_eq!(result.outcome, RunOutcome::Succeeded);
        assert_eq!(
            *phases.lock().unwrap(),
            vec![RunPhase::Running, RunPhase::Checking, RunPhase::Running, RunPhase::Verified]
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
        let err = run_checkin(&conn, &mut driver, account.id, Duration::from_secs(1), |_phase| {})
            .await
            .unwrap_err();

        assert!(matches!(err, DriverError::NotAllowlisted));
        assert!(
            driver.calls.is_empty(),
            "no browser action should have been attempted, got {:?}",
            driver.calls
        );
    }

    /// T26, AC-1: a compliance-prohibited site never triggers the driver,
    /// even if it's also allowlisted and fully configured -- the flag
    /// wins regardless.
    #[tokio::test]
    async fn refuses_a_compliance_prohibited_site_before_any_browser_action() {
        let conn = open_and_migrate(":memory:").unwrap();
        let (site_id, account_id) = fully_configured_site(&conn);
        crate::compliance::set_compliance_flag(&conn, site_id, true).unwrap();

        let mut driver = FakeDriver::default();
        let err = run_checkin(&conn, &mut driver, account_id, Duration::from_secs(1), |_phase| {})
            .await
            .unwrap_err();

        assert!(matches!(err, DriverError::ComplianceProhibited));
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
        let err = run_checkin(&conn, &mut driver, account.id, Duration::from_secs(1), |_phase| {})
            .await
            .unwrap_err();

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
            <button id=\"go\">Login</button>\
            <span id=\"status\" style=\"display:inline-block;width:10px;height:10px;\" \
            onclick=\"this.textContent='done'\"></span>\
            </body></html>";
        // #status's own click (the check-in action, per run_checkin) is
        // what sets its text, separately from #go's login submit -- not
        // the submit button itself. If #go set #status too, T17's
        // pre-check (reading #status right after login, before the
        // check-in action) would see it already "done" and skip the
        // action as a false duplicate.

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

        let result = run_checkin(&conn, &mut driver, account.id, Duration::from_secs(1), |_phase| {})
            .await
            .expect("the real-browser run should succeed");

        assert_eq!(result.outcome, RunOutcome::Succeeded);
        assert_eq!(result.checkin_status_text.as_deref(), Some("done"));
    }

    /// Real end-to-end check (T15, AC-1/AC-2): a simulated CAPTCHA page that
    /// clears itself after a short delay, the way a real one clears once the
    /// user completes it in the (always-visible, T07) browser window.
    #[tokio::test]
    async fn pauses_then_resumes_for_a_real_simulated_verification_page() {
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
            <button id=\"go\" onclick=\"document.getElementById('verify').textContent='Verifying...';\
            setTimeout(function(){document.getElementById('verify').textContent='';},300);\">Login</button>\
            <span id=\"verify\"></span>\
            <span id=\"status\" style=\"display:inline-block;width:10px;height:10px;\" \
            onclick=\"this.textContent='done'\"></span>\
            </body></html>";
        // As in the T16/T17 test page above, #status's own click is what
        // sets its text -- the simulated verification clearing (#go's
        // onclick/setTimeout) only ever touches #verify, never #status,
        // so T17's pre-check still sees #status blank once verification
        // clears and the check-in action genuinely still has to run.

        let conn = open_and_migrate(":memory:").unwrap();
        let site = crate::sites::insert_site(&conn, "Test Page With Verification", TEST_PAGE).unwrap();
        allowlist::set_allowlist_entry(&conn, site.id, true).unwrap();
        for (kind, value) in [
            ("login_username", "#user"),
            ("login_password", "#pass"),
            ("login_submit", "#go"),
            ("checkin_status", "#status"),
            (HUMAN_VERIFICATION_KIND, "#verify"),
        ] {
            selectors::save_selector(&conn, site.id, kind, value).unwrap();
        }
        let account = accounts::create_account(&conn, site.id, "Utama", "alice", "hunter2-correct").unwrap();

        let mut driver = ChromiumoxideDriver::launch()
            .await
            .expect("should launch and connect to the installed browser");

        let result = run_checkin(&conn, &mut driver, account.id, Duration::from_secs(5), |_phase| {})
            .await
            .expect("the run should pause then resume once the simulated verification clears");

        assert_eq!(result.outcome, RunOutcome::Succeeded);
        assert_eq!(result.checkin_status_text.as_deref(), Some("done"));
    }

    /// A [`FakeDriver`] wrapper that reports one selector as showing
    /// non-empty text for its first `remaining_showing_reads` reads, then
    /// empty afterward -- simulating a user clearing a CAPTCHA/OTP step
    /// partway through the wait.
    struct ClearsAfterNReads {
        inner: FakeDriver,
        verify_selector: String,
        remaining_showing_reads: u32,
    }

    #[async_trait::async_trait]
    impl AutomationDriver for ClearsAfterNReads {
        async fn navigate(&mut self, url: &str) -> Result<(), AutomationError> {
            self.inner.navigate(url).await
        }
        async fn fill(&mut self, selector: &str, value: &str) -> Result<(), AutomationError> {
            self.inner.fill(selector, value).await
        }
        async fn click(&mut self, selector: &str) -> Result<(), AutomationError> {
            self.inner.click(selector).await
        }
        async fn read_text(&mut self, selector: &str) -> Result<String, AutomationError> {
            if selector == self.verify_selector && self.remaining_showing_reads > 0 {
                self.remaining_showing_reads -= 1;
                return Ok("Verifying your identity...".to_string());
            }
            self.inner.read_text(selector).await
        }
        async fn current_url(&mut self) -> Result<String, AutomationError> {
            self.inner.current_url().await
        }
    }

    /// A driver wrapper (generic over any inner [`AutomationDriver`], so it
    /// composes with [`ClearsAfterNReads`]) whose `click(status_selector)`
    /// is what makes that selector start reading `confirmation_text` --
    /// simulating a real page where the status element only shows
    /// confirmation once the check-in action actually runs. Needed so a
    /// test can tell T17's pre-click (duplicate-check) read apart from
    /// T16's post-click (verification) read, the way they differ on a real
    /// page but never would against a static [`FakeDriver`] alone.
    struct RecordsStatusOnClick<D> {
        inner: D,
        status_selector: String,
        confirmation_text: String,
        clicked: bool,
    }

    #[async_trait::async_trait]
    impl<D: AutomationDriver> AutomationDriver for RecordsStatusOnClick<D> {
        async fn navigate(&mut self, url: &str) -> Result<(), AutomationError> {
            self.inner.navigate(url).await
        }
        async fn fill(&mut self, selector: &str, value: &str) -> Result<(), AutomationError> {
            self.inner.fill(selector, value).await
        }
        async fn click(&mut self, selector: &str) -> Result<(), AutomationError> {
            if selector == self.status_selector {
                self.clicked = true;
            }
            self.inner.click(selector).await
        }
        async fn read_text(&mut self, selector: &str) -> Result<String, AutomationError> {
            if selector == self.status_selector && self.clicked {
                return Ok(self.confirmation_text.clone());
            }
            self.inner.read_text(selector).await
        }
        async fn current_url(&mut self) -> Result<String, AutomationError> {
            self.inner.current_url().await
        }
    }

    #[tokio::test]
    async fn pauses_for_human_verification_and_resumes_once_it_clears() {
        let conn = open_and_migrate(":memory:").unwrap();
        let (site_id, account_id) = fully_configured_site(&conn);
        selectors::save_selector(&conn, site_id, HUMAN_VERIFICATION_KIND, "#verify").unwrap();

        // #status starts blank (T17's duplicate check must see no
        // attendance yet) and only gets its confirmation text once the
        // check-in action is clicked -- composed on top of ClearsAfterNReads
        // so this one test still covers both the T15 pause and the T16/T17
        // status-reading behavior together.
        let mut driver = RecordsStatusOnClick {
            inner: ClearsAfterNReads {
                inner: FakeDriver::default(),
                verify_selector: "#verify".to_string(),
                remaining_showing_reads: 2,
            },
            status_selector: "#status".to_string(),
            confirmation_text: "Checked in at 08:01".to_string(),
            clicked: false,
        };

        let phases = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let phases_clone = phases.clone();
        let result = run_checkin(&conn, &mut driver, account_id, Duration::from_secs(5), move |phase| {
            phases_clone.lock().unwrap().push(phase);
        })
        .await
        .unwrap();

        assert_eq!(result.outcome, RunOutcome::Succeeded);
        assert_eq!(result.checkin_status_text.as_deref(), Some("Checked in at 08:01"));
        assert!(
            !driver.inner.inner.calls.iter().any(|c| c.contains("#verify")),
            "the verification element itself should only ever be read, never clicked or filled \
             (AC-3): {:?}",
            driver.inner.inner.calls
        );
        assert!(
            phases.lock().unwrap().contains(&RunPhase::Paused),
            "T18, AC-2: a detected human-verification step should report RunPhase::Paused"
        );
    }

    #[tokio::test]
    async fn gives_up_as_awaiting_human_instead_of_hanging_or_silently_failing() {
        let conn = open_and_migrate(":memory:").unwrap();
        let (site_id, account_id) = fully_configured_site(&conn);
        selectors::save_selector(&conn, site_id, HUMAN_VERIFICATION_KIND, "#verify").unwrap();

        let mut driver = FakeDriver::default();
        driver.texts.insert("#verify".to_string(), "Verifying...".to_string());

        let result = run_checkin(&conn, &mut driver, account_id, Duration::from_millis(250), |_phase| {})
            .await
            .unwrap();

        assert_eq!(result.outcome, RunOutcome::AwaitingHuman);
        assert_eq!(result.checkin_status_text, None);
        assert!(
            !driver.calls.iter().any(|c| c == "click:#status"),
            "the check-in action should never run while verification is still showing: {:?}",
            driver.calls
        );
    }

    #[tokio::test]
    async fn a_site_with_no_human_verification_selector_configured_skips_the_check() {
        let conn = open_and_migrate(":memory:").unwrap();
        let (_site_id, account_id) = fully_configured_site(&conn);
        // fully_configured_site only saves the 4 required kinds -- no
        // human_verification selector here.

        let mut driver = RecordsStatusOnClick {
            inner: FakeDriver::default(),
            status_selector: "#status".to_string(),
            confirmation_text: "Checked in at 08:01".to_string(),
            clicked: false,
        };

        let result = run_checkin(&conn, &mut driver, account_id, Duration::from_millis(50), |_phase| {})
            .await
            .unwrap();

        assert_eq!(result.outcome, RunOutcome::Succeeded);
    }

    #[test]
    fn verify_checkin_requires_real_non_blank_evidence() {
        assert!(verify_checkin("Checked in at 08:01"));
        assert!(verify_checkin("  Hadir  "), "surrounding whitespace shouldn't matter");
        assert!(!verify_checkin(""));
        assert!(!verify_checkin("   "), "whitespace-only is not real evidence either");
    }

    #[tokio::test]
    async fn an_empty_status_element_is_reported_unverified_not_succeeded() {
        let conn = open_and_migrate(":memory:").unwrap();
        let (_site_id, account_id) = fully_configured_site(&conn);

        // No text seeded for "#status" -- FakeDriver::read_text defaults to
        // "", simulating a status element that exists but never confirmed
        // anything (AC-2).
        let mut driver = FakeDriver::default();

        let result = run_checkin(&conn, &mut driver, account_id, Duration::from_millis(50), |_phase| {})
            .await
            .unwrap();

        assert_eq!(result.outcome, RunOutcome::Unverified);
        assert_eq!(result.checkin_status_text.as_deref(), Some(""));
        assert!(
            driver.calls.contains(&"click:#status".to_string()),
            "the check-in action should still have been attempted: {:?}",
            driver.calls
        );
    }

    #[tokio::test]
    async fn skips_the_check_in_action_when_attendance_is_already_recorded() {
        let conn = open_and_migrate(":memory:").unwrap();
        let (_site_id, account_id) = fully_configured_site(&conn);

        // The page already shows a confirmation -- a previous run today,
        // or the user did it manually -- before this run clicks anything.
        let mut driver = FakeDriver::default();
        driver.texts.insert("#status".to_string(), "Checked in at 07:45".to_string());

        let result = run_checkin(&conn, &mut driver, account_id, Duration::from_secs(1), |_phase| {})
            .await
            .unwrap();

        assert_eq!(result.outcome, RunOutcome::SkippedDuplicate);
        assert_eq!(result.checkin_status_text.as_deref(), Some("Checked in at 07:45"));
        assert!(
            !driver.calls.iter().any(|c| c == "click:#status"),
            "the check-in action should never run once today's attendance is already showing \
             (AC-1): {:?}",
            driver.calls
        );
        assert_eq!(
            driver.calls,
            vec![
                "navigate:https://example.com",
                "fill:#username=alice",
                "fill:#password=hunter2-correct",
                "click:#submit",
            ],
            "login itself should still happen -- only the check-in action is skipped"
        );
    }

    /// A driver wrapper whose `click(trigger_selector)` is what makes
    /// `status_selector` start reading `confirmation_text` -- like
    /// `RecordsStatusOnClick`, but the click that triggers it is a
    /// different selector than the one read for verification, which is
    /// exactly the shape a custom multi-step sequence has (T21): the last
    /// step clicks something other than `checkin_status` itself.
    struct ConfirmsStatusOnClick<D> {
        inner: D,
        trigger_selector: String,
        status_selector: String,
        confirmation_text: String,
        triggered: bool,
    }

    #[async_trait::async_trait]
    impl<D: AutomationDriver> AutomationDriver for ConfirmsStatusOnClick<D> {
        async fn navigate(&mut self, url: &str) -> Result<(), AutomationError> {
            self.inner.navigate(url).await
        }
        async fn fill(&mut self, selector: &str, value: &str) -> Result<(), AutomationError> {
            self.inner.fill(selector, value).await
        }
        async fn click(&mut self, selector: &str) -> Result<(), AutomationError> {
            if selector == self.trigger_selector {
                self.triggered = true;
            }
            self.inner.click(selector).await
        }
        async fn read_text(&mut self, selector: &str) -> Result<String, AutomationError> {
            if selector == self.status_selector && self.triggered {
                return Ok(self.confirmation_text.clone());
            }
            self.inner.read_text(selector).await
        }
        async fn current_url(&mut self) -> Result<String, AutomationError> {
            self.inner.current_url().await
        }
    }

    /// T21, AC-1/AC-2: a saved custom step sequence runs instead of the
    /// default single click, in order, and the run is still verified off
    /// `checkin_status` afterward exactly as an uncustomized run would be.
    #[tokio::test]
    async fn custom_checkin_steps_run_in_order_instead_of_the_default_click() {
        let conn = open_and_migrate(":memory:").unwrap();
        let (site_id, account_id) = fully_configured_site(&conn);
        let steps = vec![
            CheckinStep { action: CheckinStepAction::Click, selector: "#open-dropdown".into(), value: None },
            CheckinStep { action: CheckinStepAction::Fill, selector: "#note".into(), value: Some("Hadir".into()) },
            CheckinStep { action: CheckinStepAction::Click, selector: "#confirm".into(), value: None },
        ];
        checkin_steps::save_checkin_steps(&conn, site_id, &steps).unwrap();

        let mut driver = ConfirmsStatusOnClick {
            inner: FakeDriver::default(),
            trigger_selector: "#confirm".to_string(),
            status_selector: "#status".to_string(),
            confirmation_text: "Checked in at 08:01".to_string(),
            triggered: false,
        };

        let result = run_checkin(&conn, &mut driver, account_id, Duration::from_secs(1), |_phase| {})
            .await
            .unwrap();

        assert_eq!(result.outcome, RunOutcome::Succeeded);
        assert_eq!(result.checkin_status_text.as_deref(), Some("Checked in at 08:01"));
        assert_eq!(
            driver.inner.calls,
            vec![
                "navigate:https://example.com",
                "fill:#username=alice",
                "fill:#password=hunter2-correct",
                "click:#submit",
                "click:#open-dropdown",
                "fill:#note=Hadir",
                "click:#confirm",
            ],
            "the custom sequence should run in order instead of a single click:#status \
             (AC-1/AC-2): {:?}",
            driver.inner.calls
        );
    }

    #[tokio::test]
    async fn proceeds_to_the_check_in_action_when_no_attendance_is_recorded_yet() {
        let conn = open_and_migrate(":memory:").unwrap();
        let (_site_id, account_id) = fully_configured_site(&conn);

        // #status starts blank (AC-2): nothing recorded yet, so the
        // check-in action must actually run.
        let mut driver = RecordsStatusOnClick {
            inner: FakeDriver::default(),
            status_selector: "#status".to_string(),
            confirmation_text: "Checked in at 08:01".to_string(),
            clicked: false,
        };

        let result = run_checkin(&conn, &mut driver, account_id, Duration::from_secs(1), |_phase| {})
            .await
            .unwrap();

        assert_eq!(result.outcome, RunOutcome::Succeeded);
        assert!(
            driver.inner.calls.iter().any(|c| c == "click:#status"),
            "the check-in action should have run: {:?}",
            driver.inner.calls
        );
    }

    /// Fails whichever single call matches `fails_selector`, with no
    /// selector-specific detail of its own -- the point of T22, AC-3 is
    /// that [`DriverError::StepFailed`] names the step even when the
    /// underlying automation error (here, [`AutomationError::PickerTimedOut`],
    /// reused only as a stand-in failure with no payload to construct) says
    /// nothing about which selector it was for.
    struct FailsOn<D> {
        inner: D,
        fails_selector: String,
    }

    #[async_trait::async_trait]
    impl<D: AutomationDriver> AutomationDriver for FailsOn<D> {
        async fn navigate(&mut self, url: &str) -> Result<(), AutomationError> {
            self.inner.navigate(url).await
        }
        async fn fill(&mut self, selector: &str, value: &str) -> Result<(), AutomationError> {
            if selector == self.fails_selector {
                return Err(AutomationError::PickerTimedOut);
            }
            self.inner.fill(selector, value).await
        }
        async fn click(&mut self, selector: &str) -> Result<(), AutomationError> {
            if selector == self.fails_selector {
                return Err(AutomationError::PickerTimedOut);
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

    /// T22, AC-3: a broken selector's failure names the step it broke on,
    /// not just the raw driver error.
    #[tokio::test]
    async fn a_broken_selector_names_which_step_failed() {
        let conn = open_and_migrate(":memory:").unwrap();
        let (_site_id, account_id) = fully_configured_site(&conn);
        let mut driver = FailsOn { inner: FakeDriver::default(), fails_selector: "#submit".to_string() };

        let err = run_checkin(&conn, &mut driver, account_id, Duration::from_secs(1), |_phase| {})
            .await
            .unwrap_err();

        assert!(err.to_string().contains("submit login form"), "message should name the step: {err}");
        match err {
            DriverError::StepFailed { step, .. } => assert_eq!(step, "submit login form"),
            other => panic!("expected StepFailed, got {other:?}"),
        }
    }

    /// T22, AC-3: the same naming applies to a custom check-in step, with
    /// its index and action kind, not just the login steps.
    #[tokio::test]
    async fn a_broken_custom_checkin_step_names_its_index_and_action() {
        let conn = open_and_migrate(":memory:").unwrap();
        let (site_id, account_id) = fully_configured_site(&conn);
        crate::checkin_steps::save_checkin_steps(
            &conn,
            site_id,
            &[
                crate::ipc::CheckinStep { selector: "#open-dropdown".to_string(), action: CheckinStepAction::Click, value: None },
                crate::ipc::CheckinStep { selector: "#broken".to_string(), action: CheckinStepAction::Click, value: None },
            ],
        )
        .unwrap();
        let mut driver = FailsOn { inner: FakeDriver::default(), fails_selector: "#broken".to_string() };

        let err = run_checkin(&conn, &mut driver, account_id, Duration::from_secs(1), |_phase| {})
            .await
            .unwrap_err();

        match err {
            DriverError::StepFailed { step, .. } => assert_eq!(step, "custom check-in step 1 (click)"),
            other => panic!("expected StepFailed, got {other:?}"),
        }
    }

    /// T25, AC-1/AC-2: a browser/network hiccup is retryable; every
    /// policy or configuration problem is not.
    #[test]
    fn is_retryable_classifies_by_variant_not_message_text() {
        assert!(DriverError::Automation(AutomationError::PickerTimedOut).is_retryable());
        assert!(
            DriverError::StepFailed { step: "fill login username".to_string(), source: AutomationError::PickerTimedOut }
                .is_retryable()
        );

        assert!(!DriverError::ComplianceProhibited.is_retryable());
        assert!(!DriverError::NotAllowlisted.is_retryable());
        assert!(!DriverError::AccountNotFound.is_retryable());
        assert!(!DriverError::SiteNotFound.is_retryable());
        assert!(!DriverError::MissingSelector("checkin_status").is_retryable());
        assert!(!DriverError::Db("disk I/O error".to_string()).is_retryable());
        assert!(!DriverError::Credential("bad key".to_string()).is_retryable());
    }
}
