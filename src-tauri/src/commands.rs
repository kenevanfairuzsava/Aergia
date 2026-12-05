//! Tauri command stubs for the IPC contract in `contracts/ipc/v1.md`.
//!
//! Every command validates its input via `aergia_core::ipc` before touching
//! its store. Sites, the allowlist, runs, and schedules are all persisted
//! in the real SQLite database now (T02/T08/T09/T18/T19) -- nothing left
//! in an in-memory mock.

use aergia_core::automation::ChromiumoxideDriver;
use aergia_core::ipc::{
    validate_add_site, validate_account_id, validate_configure_login_workflow, validate_create_account,
    validate_create_schedule, validate_run_id, validate_save_checkin_steps, validate_set_allowlist_entry,
    validate_set_compliance_flag, validate_set_retry_policy, AccountSummary, AddSiteInput, AllowlistEntryView,
    CheckinStep, ComplianceFlagView, ComplianceReminderEvent, ConfigureLoginWorkflowInput, CreateAccountInput,
    CreateScheduleInput, DryRunResult, LoginConfigView, LoginReadinessView, ReplayStepView, RetryPolicyView,
    RunProgressEvent, RunView, SaveCheckinStepsInput, ScheduleMissedEvent, ScheduleView, SelectorView,
    SetAllowlistEntryInput, SetComplianceFlagInput, SetRetryPolicyInput, SiteSummary,
};
use tauri::Emitter;

/// The app's real SQLite connection (migrated at startup), managed as Tauri
/// state. Guarded by a `Mutex` since `rusqlite::Connection` is `!Sync`.
pub struct AppDb(pub std::sync::Mutex<rusqlite::Connection>);

/// The one currently open selector-picker session (T12), if any: which site
/// it's for and the browser driver driving it. An async `Mutex` because
/// picker commands hold it across `.await` points.
#[derive(Default)]
pub struct PickerSession(pub tokio::sync::Mutex<Option<(i32, ChromiumoxideDriver)>>);

/// Opens a connection dedicated to one command invocation (or one
/// scheduler tick, T19) rather than share `AppDb`'s: several of these
/// (`trigger_run`, the scheduler) can run for minutes if a run pauses for
/// human verification, and holding `AppDb`'s `std::sync::Mutex` for that
/// whole span would block every other command needing the database
/// meanwhile (T18's `contracts/runs/v1.md` explains this in full).
fn open_dedicated_connection() -> Result<rusqlite::Connection, String> {
    let db_path = aergia_core::db::default_db_path().map_err(|e| e.to_string())?;
    aergia_core::db::open_and_migrate(db_path.to_str().ok_or("database path is not valid UTF-8")?)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn list_sites(db: tauri::State<AppDb>) -> Result<Vec<SiteSummary>, String> {
    let conn = db.0.lock().unwrap();
    aergia_core::sites::list_sites(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn add_site(input: AddSiteInput, db: tauri::State<AppDb>) -> Result<SiteSummary, String> {
    validate_add_site(&input)?;
    let conn = db.0.lock().unwrap();
    aergia_core::sites::insert_site(&conn, &input.name, &input.base_url).map_err(|e| e.to_string())
}

/// Never logs `input`: it carries a plaintext secret, so both the argument
/// and the state are skipped from the instrumented span entirely.
#[tauri::command]
#[tracing::instrument(skip(db, input))]
pub fn create_account(input: CreateAccountInput, db: tauri::State<AppDb>) -> Result<AccountSummary, String> {
    validate_create_account(&input)?;
    let conn = db.0.lock().unwrap();
    aergia_core::accounts::create_account(&conn, input.site_id, &input.label, &input.username, &input.secret)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn list_accounts(site_id: i32, db: tauri::State<AppDb>) -> Result<Vec<AccountSummary>, String> {
    let conn = db.0.lock().unwrap();
    aergia_core::accounts::list_accounts(&conn, site_id).map_err(|e| e.to_string())
}

/// Every account across every site (T30): the profile picker's source
/// list on the Settings page.
#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn list_all_accounts(db: tauri::State<AppDb>) -> Result<Vec<AccountSummary>, String> {
    let conn = db.0.lock().unwrap();
    aergia_core::accounts::list_all_accounts(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn get_active_profile(db: tauri::State<AppDb>) -> Result<Option<i32>, String> {
    let conn = db.0.lock().unwrap();
    aergia_core::profile::get_active_profile(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn set_active_profile(account_id: Option<i32>, db: tauri::State<AppDb>) -> Result<(), String> {
    let conn = db.0.lock().unwrap();
    aergia_core::profile::set_active_profile(&conn, account_id).map_err(|e| e.to_string())
}

/// Launches a (visible) browser and navigates it to `site_id`'s URL, ready
/// for [`pick_selector`] calls. Closes any session already open first.
#[tauri::command]
#[tracing::instrument(skip(db, picker))]
pub async fn open_selector_picker(
    site_id: i32,
    db: tauri::State<'_, AppDb>,
    picker: tauri::State<'_, PickerSession>,
) -> Result<(), String> {
    aergia_core::ipc::validate_site_id(site_id)?;
    let base_url = {
        let conn = db.0.lock().unwrap();
        aergia_core::sites::list_sites(&conn)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|s| s.id == site_id)
            .ok_or_else(|| "site not found".to_string())?
            .base_url
    };

    let driver = ChromiumoxideDriver::launch().await.map_err(|e| e.to_string())?;
    driver.open(&base_url).await.map_err(|e| e.to_string())?;

    *picker.0.lock().await = Some((site_id, driver));
    Ok(())
}

/// Waits for the user to click an element on the open picker page and
/// returns a CSS selector for it (not yet saved -- the frontend shows it for
/// confirmation first, per AC-2).
#[tauri::command]
#[tracing::instrument(skip(picker))]
pub async fn pick_selector(kind: String, picker: tauri::State<'_, PickerSession>) -> Result<String, String> {
    tracing::debug!(%kind, "waiting for a click to capture its selector");
    let session = picker.0.lock().await;
    let (_, driver) = session
        .as_ref()
        .ok_or_else(|| "no selector picker session is open".to_string())?;
    driver
        .pick_selector(std::time::Duration::from_secs(120))
        .await
        .map_err(|e| e.to_string())
}

/// Closes the open picker session's browser, if any.
#[tauri::command]
#[tracing::instrument(skip(picker))]
pub async fn close_selector_picker(picker: tauri::State<'_, PickerSession>) -> Result<(), String> {
    *picker.0.lock().await = None; // dropping ChromiumoxideDriver closes the browser
    Ok(())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn save_selector(
    site_id: i32,
    kind: String,
    selector_value: String,
    db: tauri::State<AppDb>,
) -> Result<SelectorView, String> {
    let conn = db.0.lock().unwrap();
    aergia_core::selectors::save_selector(&conn, site_id, &kind, &selector_value).map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn list_selectors(site_id: i32, db: tauri::State<AppDb>) -> Result<Vec<SelectorView>, String> {
    let conn = db.0.lock().unwrap();
    aergia_core::selectors::list_selectors(&conn, site_id).map_err(|e| e.to_string())
}

/// Replaces `input.site_id`'s whole check-in step sequence (T21). An empty
/// `steps` clears any custom sequence, falling back to the driver's
/// default single click (AC-3).
#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn save_checkin_steps(input: SaveCheckinStepsInput, db: tauri::State<AppDb>) -> Result<Vec<CheckinStep>, String> {
    validate_save_checkin_steps(&input)?;
    let conn = db.0.lock().unwrap();
    aergia_core::checkin_steps::save_checkin_steps(&conn, input.site_id, &input.steps).map_err(|e| e.to_string())
}

/// `site_id`'s saved check-in step sequence (T21, AC-4) -- empty if none
/// was ever saved.
#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn get_checkin_steps(site_id: i32, db: tauri::State<AppDb>) -> Result<Vec<CheckinStep>, String> {
    let conn = db.0.lock().unwrap();
    aergia_core::checkin_steps::get_checkin_steps(&conn, site_id).map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn configure_login_workflow(
    input: ConfigureLoginWorkflowInput,
    db: tauri::State<AppDb>,
) -> Result<LoginConfigView, String> {
    validate_configure_login_workflow(&input)?;
    let conn = db.0.lock().unwrap();
    aergia_core::login_config::save_login_config(&conn, input.site_id, input.account_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn get_login_config(site_id: i32, db: tauri::State<AppDb>) -> Result<Option<LoginConfigView>, String> {
    let conn = db.0.lock().unwrap();
    aergia_core::login_config::get_login_config(&conn, site_id).map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn get_login_readiness(site_id: i32, db: tauri::State<AppDb>) -> Result<LoginReadinessView, String> {
    let conn = db.0.lock().unwrap();
    aergia_core::login_config::check_readiness(&conn, site_id).map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn list_allowlist(db: tauri::State<AppDb>) -> Result<Vec<AllowlistEntryView>, String> {
    let conn = db.0.lock().unwrap();
    aergia_core::allowlist::list_allowlist(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn set_allowlist_entry(
    input: SetAllowlistEntryInput,
    db: tauri::State<AppDb>,
) -> Result<AllowlistEntryView, String> {
    validate_set_allowlist_entry(&input)?;
    let conn = db.0.lock().unwrap();
    aergia_core::allowlist::set_allowlist_entry(&conn, input.site_id, input.enabled)
        .map_err(|e| e.to_string())
}

/// T26: independent of [`list_allowlist`] -- see
/// `contracts/compliance/v1.md`.
#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn list_compliance_flags(db: tauri::State<AppDb>) -> Result<Vec<ComplianceFlagView>, String> {
    let conn = db.0.lock().unwrap();
    aergia_core::compliance::list_compliance_flags(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn set_compliance_flag(
    input: SetComplianceFlagInput,
    db: tauri::State<AppDb>,
) -> Result<ComplianceFlagView, String> {
    validate_set_compliance_flag(&input)?;
    let conn = db.0.lock().unwrap();
    aergia_core::compliance::set_compliance_flag(&conn, input.site_id, input.prohibited)
        .map_err(|e| e.to_string())
}

/// T25, AC-4: `list_retry_policies` only returns sites with an explicit
/// row -- the frontend defaults every other site to
/// `aergia_core::retry_policy::DEFAULT_MAX_RETRIES`/`DEFAULT_RETRY_DELAY_SECONDS`
/// itself, same as `aergia_core::retry_policy::get_retry_policy` does.
#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn list_retry_policies(db: tauri::State<AppDb>) -> Result<Vec<RetryPolicyView>, String> {
    let conn = db.0.lock().unwrap();
    aergia_core::retry_policy::list_retry_policies(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn set_retry_policy(input: SetRetryPolicyInput, db: tauri::State<AppDb>) -> Result<RetryPolicyView, String> {
    validate_set_retry_policy(&input)?;
    let conn = db.0.lock().unwrap();
    aergia_core::retry_policy::set_retry_policy(&conn, input.site_id, input.max_retries, input.retry_delay_seconds)
        .map_err(|e| e.to_string())
}

/// Every IANA timezone name the user can pick when creating a schedule
/// (T24, AC-1): the same set `aergia_core::scheduler::decide` accepts, so
/// there's nothing a user could select here that the scheduler would
/// later reject.
#[tauri::command]
#[tracing::instrument]
pub fn list_timezones() -> Vec<&'static str> {
    aergia_core::scheduler::available_timezones()
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn list_schedules(account_id: i32, db: tauri::State<AppDb>) -> Result<Vec<ScheduleView>, String> {
    validate_account_id(account_id)?;
    let conn = db.0.lock().unwrap();
    aergia_core::schedules::list_schedules(&conn, account_id).map_err(|e| e.to_string())
}

#[tauri::command]
#[tracing::instrument(skip(db))]
pub fn create_schedule(input: CreateScheduleInput, db: tauri::State<AppDb>) -> Result<ScheduleView, String> {
    validate_create_schedule(&input)?;
    let conn = db.0.lock().unwrap();
    aergia_core::schedules::create_schedule(&conn, input.account_id, &input.time_of_day, &input.timezone, &input.days_of_week)
        .map_err(|e| e.to_string())
}

/// Runs a configured account's full check-in workflow now (T18): opens a
/// dedicated database connection and a fresh (visible, T07) browser for
/// just this run, drives `aergia_core::runs::run_workflow`, and emits a
/// `run_progress` event per [`aergia_core::driver::RunPhase`] so the
/// frontend can show live status (AC-2) without polling. A setup or
/// automation failure is still returned as `Ok(RunView)` with
/// `status: "failed"` (AC-4) -- `Err` here is reserved for this command's
/// own plumbing (opening the database, launching the browser).
///
/// T26, AC-1/AC-4: a compliance-prohibited site is checked -- and, if
/// flagged, recorded as a failed run explaining why -- *before* the
/// browser is even launched below. `aergia_core::runs::run_workflow`
/// would also catch this (via `driver::prepare_run`), but only after
/// `ChromiumoxideDriver::launch()` already ran, which is too late to
/// satisfy "never triggers the browser driver."
#[tauri::command]
#[tracing::instrument(skip(app))]
pub async fn trigger_run(account_id: i32, app: tauri::AppHandle) -> Result<RunView, String> {
    validate_account_id(account_id)?;

    let conn = open_dedicated_connection()?;

    if let Some(account) = aergia_core::accounts::get_account(&conn, account_id).map_err(|e| e.to_string())? {
        if aergia_core::compliance::is_prohibited(&conn, account.site_id).map_err(|e| e.to_string())? {
            return aergia_core::runs::record_compliance_block(&conn, account_id, "manual")
                .map_err(|e| e.to_string());
        }
    }

    let mut driver = ChromiumoxideDriver::launch().await.map_err(|e| e.to_string())?;

    let (_conn, run) = aergia_core::runs::run_workflow(
        conn,
        &mut driver,
        account_id,
        "manual",
        aergia_core::driver::DEFAULT_HUMAN_VERIFICATION_TIMEOUT,
        move |phase| {
            let _ = app.emit(
                "run_progress",
                RunProgressEvent {
                    account_id,
                    phase: aergia_core::driver::phase_label(phase).to_string(),
                },
            );
        },
    )
    .await
    .map_err(|e| e.to_string())?;

    Ok(run)
}

/// T22's "test this setup": runs `aergia_core::runs::run_dry_run` instead
/// of `run_workflow` -- same compliance short-circuit before the browser
/// is even launched (AC-4), same `run_progress` events -- but never calls
/// `record_compliance_block` (which would write a `runs` row): a dry run
/// is never recorded into attendance execution history (AC-2), prohibited
/// site or not.
#[tauri::command]
#[tracing::instrument(skip(app))]
pub async fn dry_run_test(account_id: i32, app: tauri::AppHandle) -> Result<DryRunResult, String> {
    validate_account_id(account_id)?;

    let conn = open_dedicated_connection()?;

    if let Some(account) = aergia_core::accounts::get_account(&conn, account_id).map_err(|e| e.to_string())? {
        if aergia_core::compliance::is_prohibited(&conn, account.site_id).map_err(|e| e.to_string())? {
            return Ok(DryRunResult {
                status: "failed".to_string(),
                verified: false,
                detail: aergia_core::compliance::ComplianceError::Prohibited.to_string(),
            });
        }
    }

    let mut driver = ChromiumoxideDriver::launch().await.map_err(|e| e.to_string())?;

    let (_conn, result) = aergia_core::runs::run_dry_run(
        conn,
        &mut driver,
        account_id,
        aergia_core::driver::DEFAULT_HUMAN_VERIFICATION_TIMEOUT,
        move |phase| {
            let _ = app.emit(
                "run_progress",
                RunProgressEvent {
                    account_id,
                    phase: aergia_core::driver::phase_label(phase).to_string(),
                },
            );
        },
    )
    .await;

    Ok(result)
}

#[tauri::command]
#[tracing::instrument]
pub fn list_run_history(account_id: i32) -> Result<Vec<RunView>, String> {
    validate_account_id(account_id)?;
    let conn = open_dedicated_connection()?;
    aergia_core::runs::list_run_history(&conn, account_id).map_err(|e| e.to_string())
}

/// The Execution History view's query (T27): one page of run history,
/// optionally narrowed to one site, one profile, and/or one
/// `runs.status` value, most recent first (T31, AC-1/AC-2: `account_id`
/// is the only filter that tells two profiles at the same site apart --
/// `site_id` alone can't). `limit`/`offset` are plain row counts (AC-2's
/// filtering, paginated per the task's "keep the query simple" hint) --
/// the frontend defaults `limit` to
/// `aergia_core::runs::RUN_HISTORY_DEFAULT_PAGE_SIZE` and knows there's
/// no more once a page comes back shorter than it asked for.
#[tauri::command]
#[tracing::instrument]
pub fn list_run_history_page(
    site_id: Option<i32>,
    account_id: Option<i32>,
    status: Option<String>,
    limit: i64,
    offset: i64,
) -> Result<Vec<RunView>, String> {
    let conn = open_dedicated_connection()?;
    aergia_core::runs::list_run_history_page(&conn, site_id, account_id, status.as_deref(), limit, offset)
        .map_err(|e| e.to_string())
}

/// Export Attendance Report (T29): queries the date-ranged history
/// (AC-1/AC-3: `site_id: None` means every site), builds the CSV in Rust
/// (AC-2: site/timestamp/outcome columns; AC-4: `build_attendance_csv`
/// never touches `accounts`, so nothing it builds from could ever carry
/// a credential), and writes it to `path` -- the destination the
/// frontend already obtained via `tauri-plugin-dialog`'s save dialog.
#[tauri::command]
#[tracing::instrument]
pub fn export_attendance_report(
    site_id: Option<i32>,
    start_date: String,
    end_date: String,
    path: String,
) -> Result<(), String> {
    let conn = open_dedicated_connection()?;
    let rows = aergia_core::runs::list_run_history_range(&conn, site_id, &start_date, &end_date)
        .map_err(|e| e.to_string())?;
    let sites = aergia_core::sites::list_sites(&conn).map_err(|e| e.to_string())?;
    let site_names = sites.into_iter().map(|s| (s.id, s.name)).collect();
    let csv = aergia_core::export::build_attendance_csv(&rows, &site_names);
    std::fs::write(&path, csv).map_err(|e| e.to_string())
}

/// Step-by-Step Action Replay (T32): reads this run's recorded steps
/// back out of the audit log T28 already writes (AC-2), in order --
/// never anything that touches the live website again (AC-3: this reads
/// already-written log text and nothing else).
#[tauri::command]
#[tracing::instrument]
pub fn get_run_steps(run_id: i32) -> Result<Vec<ReplayStepView>, String> {
    validate_run_id(run_id)?;
    let log_dir = aergia_core::logging::log_directory().map_err(|e| e.to_string())?;
    aergia_core::replay::read_run_steps(&log_dir, run_id).map_err(|e| e.to_string())
}

/// One scheduler tick (T19): checks every enabled schedule and either
/// fires it (reusing `trigger_run`'s same `run_workflow`, with
/// `trigger: "scheduled"`) or reports a miss, via `run_progress` /
/// `schedule_missed` events the frontend already listens for -- nothing
/// here is a `#[tauri::command]`; `lib.rs`'s `run()` spawns a single loop
/// that calls this once per [`aergia_core::scheduler::TICK_INTERVAL`].
///
/// `already_reported_missed` is this loop's own state (not persisted):
/// it's keyed by `(account_id, date)` so a miss is reported once per
/// account per day rather than every tick for as long as it stays missed.
pub async fn run_scheduler_tick(
    app: &tauri::AppHandle,
    already_reported_missed: &mut std::collections::HashSet<(i32, chrono::NaiveDate)>,
) {
    let mut conn = match open_dedicated_connection() {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("scheduler tick: failed to open the database: {e}");
            return;
        }
    };

    let schedules = match aergia_core::schedules::list_enabled_schedules(&conn) {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("scheduler tick: failed to list schedules: {e}");
            return;
        }
    };

    let now = chrono::Utc::now();
    for schedule in schedules {
        let last_run = match aergia_core::runs::last_scheduled_run_started_at(&conn, schedule.account_id) {
            Ok(l) => l,
            Err(e) => {
                tracing::error!(account_id = schedule.account_id, "scheduler tick: failed to read run history: {e}");
                continue;
            }
        };
        let decision = match aergia_core::scheduler::decide(&schedule, now, last_run) {
            Ok(d) => d,
            Err(e) => {
                tracing::error!(schedule_id = schedule.id, "scheduler tick: {e}");
                continue;
            }
        };

        match decision {
            aergia_core::scheduler::ScheduleDecision::Wait => {}
            aergia_core::scheduler::ScheduleDecision::Missed => {
                if already_reported_missed.insert((schedule.account_id, now.date_naive())) {
                    tracing::warn!(
                        account_id = schedule.account_id,
                        "scheduled run missed -- the app wasn't running through its fire time"
                    );
                    let _ = app.emit("schedule_missed", ScheduleMissedEvent { account_id: schedule.account_id });
                }
            }
            aergia_core::scheduler::ScheduleDecision::Fire => {
                let account_id = schedule.account_id;

                // T26, AC-1/AC-2: a compliance-prohibited site's schedule
                // never launches the browser -- it gets a visible
                // reminder event instead, the same lightweight style as
                // the `Missed` arm above (no `runs` row).
                let site_id = match aergia_core::accounts::get_account(&conn, account_id) {
                    Ok(Some(acc)) => acc.site_id,
                    Ok(None) => {
                        tracing::error!(account_id, "scheduler tick: account not found");
                        continue;
                    }
                    Err(e) => {
                        tracing::error!(account_id, "scheduler tick: failed to look up account: {e}");
                        continue;
                    }
                };
                match aergia_core::compliance::is_prohibited(&conn, site_id) {
                    Ok(true) => {
                        tracing::warn!(
                            account_id,
                            "scheduled run blocked -- this site is flagged as prohibiting automation"
                        );
                        let _ = app.emit("compliance_reminder", ComplianceReminderEvent { account_id });
                        continue;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        tracing::error!(account_id, "scheduler tick: failed to check compliance flag: {e}");
                        continue;
                    }
                }

                let mut driver = match ChromiumoxideDriver::launch().await {
                    Ok(d) => d,
                    Err(e) => {
                        tracing::error!(account_id, "scheduler tick: failed to launch browser: {e}");
                        continue;
                    }
                };
                let app_for_events = app.clone();
                // T25: only the scheduled-run path retries a transient
                // failure (per the site's own configured policy) --
                // trigger_run/dry_run_test stay single-attempt.
                match aergia_core::runs::run_workflow_with_retry(
                    conn,
                    &mut driver,
                    account_id,
                    "scheduled",
                    aergia_core::driver::DEFAULT_HUMAN_VERIFICATION_TIMEOUT,
                    move |phase| {
                        let _ = app_for_events.emit(
                            "run_progress",
                            RunProgressEvent { account_id, phase: aergia_core::driver::phase_label(phase).to_string() },
                        );
                    },
                )
                .await
                {
                    Ok((returned_conn, _run)) => conn = returned_conn,
                    Err(e) => {
                        // `conn` was consumed by this call and isn't given
                        // back on this path -- this tick ends early; the
                        // next one reopens a connection from scratch.
                        tracing::error!(account_id, "scheduler tick: run_workflow_with_retry bookkeeping failed: {e}");
                        return;
                    }
                }
            }
        }
    }
}
