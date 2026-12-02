//! Tauri command stubs for the IPC contract in `contracts/ipc/v1.md`.
//!
//! Every command validates its input via `aergia_core::ipc` before touching
//! its store. Sites and the allowlist are persisted in the real SQLite
//! database (T02/T08/T09); schedules/runs are still an in-memory mock,
//! pending the tasks that wire up their persistence.

use std::sync::Mutex;

use aergia_core::automation::ChromiumoxideDriver;
use aergia_core::ipc::{
    validate_add_site, validate_configure_login_workflow, validate_create_account,
    validate_create_schedule, validate_set_allowlist_entry, AccountSummary, AddSiteInput,
    AllowlistEntryView, ConfigureLoginWorkflowInput, CreateAccountInput, CreateScheduleInput,
    LoginConfigView, LoginReadinessView, RunView, ScheduleView, SelectorView,
    SetAllowlistEntryInput, SiteSummary,
};

/// The app's real SQLite connection (migrated at startup), managed as Tauri
/// state. Guarded by a `Mutex` since `rusqlite::Connection` is `!Sync`.
pub struct AppDb(pub Mutex<rusqlite::Connection>);

/// The one currently open selector-picker session (T12), if any: which site
/// it's for and the browser driver driving it. An async `Mutex` because
/// picker commands hold it across `.await` points.
#[derive(Default)]
pub struct PickerSession(pub tokio::sync::Mutex<Option<(i32, ChromiumoxideDriver)>>);

#[derive(Default)]
pub struct MockStore {
    pub schedules: Mutex<Vec<ScheduleView>>,
    pub runs: Mutex<Vec<RunView>>,
}

impl MockStore {
    pub fn seeded() -> Self {
        Self {
            schedules: Mutex::new(vec![ScheduleView {
                id: 1,
                account_id: 1,
                time_of_day: "08:00".into(),
                timezone: "Asia/Jakarta".into(),
                days_of_week: "mon,tue,wed,thu,fri".into(),
                enabled: true,
            }]),
            runs: Mutex::new(vec![RunView {
                id: 1,
                account_id: 1,
                trigger: "manual".into(),
                status: "succeeded".into(),
                verified: true,
            }]),
        }
    }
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

#[tauri::command]
#[tracing::instrument(skip(store))]
pub fn list_schedules(account_id: i32, store: tauri::State<MockStore>) -> Vec<ScheduleView> {
    store
        .schedules
        .lock()
        .unwrap()
        .iter()
        .filter(|s| s.account_id == account_id)
        .cloned()
        .collect()
}

#[tauri::command]
#[tracing::instrument(skip(store))]
pub fn create_schedule(
    input: CreateScheduleInput,
    store: tauri::State<MockStore>,
) -> Result<ScheduleView, String> {
    validate_create_schedule(&input)?;
    let mut schedules = store.schedules.lock().unwrap();
    let next_id = schedules.iter().map(|s| s.id).max().unwrap_or(0) + 1;
    let schedule = ScheduleView {
        id: next_id,
        account_id: input.account_id,
        time_of_day: input.time_of_day,
        timezone: input.timezone,
        days_of_week: input.days_of_week,
        enabled: true,
    };
    schedules.push(schedule.clone());
    Ok(schedule)
}

#[tauri::command]
#[tracing::instrument(skip(store))]
pub fn trigger_run(account_id: i32, store: tauri::State<MockStore>) -> Result<RunView, String> {
    aergia_core::ipc::validate_account_id(account_id)?;
    let mut runs = store.runs.lock().unwrap();
    let next_id = runs.iter().map(|r| r.id).max().unwrap_or(0) + 1;
    let run = RunView {
        id: next_id,
        account_id,
        trigger: "manual".into(),
        status: "pending".into(),
        verified: false,
    };
    runs.push(run.clone());
    Ok(run)
}

#[tauri::command]
#[tracing::instrument(skip(store))]
pub fn list_run_history(account_id: i32, store: tauri::State<MockStore>) -> Vec<RunView> {
    store
        .runs
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.account_id == account_id)
        .cloned()
        .collect()
}
