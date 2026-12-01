//! Tauri command stubs for the IPC contract in `contracts/ipc/v1.md`.
//!
//! Every command validates its input via `aergia_core::ipc` before touching
//! the mock store. The store is in-memory only; real DB-backed versions land
//! with the tasks that wire up persistence (T08+).

use std::sync::Mutex;

use aergia_core::ipc::{
    validate_add_site, validate_create_schedule, validate_set_allowlist_entry,
    AddSiteInput, AllowlistEntryView, CreateScheduleInput, RunView, ScheduleView,
    SetAllowlistEntryInput, SiteSummary,
};

#[derive(Default)]
pub struct MockStore {
    pub sites: Mutex<Vec<SiteSummary>>,
    pub allowlist: Mutex<Vec<AllowlistEntryView>>,
    pub schedules: Mutex<Vec<ScheduleView>>,
    pub runs: Mutex<Vec<RunView>>,
}

impl MockStore {
    pub fn seeded() -> Self {
        Self {
            sites: Mutex::new(vec![SiteSummary {
                id: 1,
                name: "Contoh Portal Absensi".into(),
                base_url: "https://attendance.example.com".into(),
            }]),
            allowlist: Mutex::new(vec![AllowlistEntryView {
                site_id: 1,
                enabled: true,
            }]),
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
#[tracing::instrument(skip(store))]
pub fn list_sites(store: tauri::State<MockStore>) -> Vec<SiteSummary> {
    store.sites.lock().unwrap().clone()
}

#[tauri::command]
#[tracing::instrument(skip(store))]
pub fn add_site(
    input: AddSiteInput,
    store: tauri::State<MockStore>,
) -> Result<SiteSummary, String> {
    validate_add_site(&input)?;
    let mut sites = store.sites.lock().unwrap();
    let next_id = sites.iter().map(|s| s.id).max().unwrap_or(0) + 1;
    let site = SiteSummary {
        id: next_id,
        name: input.name,
        base_url: input.base_url,
    };
    sites.push(site.clone());
    Ok(site)
}

#[tauri::command]
#[tracing::instrument(skip(store))]
pub fn list_allowlist(store: tauri::State<MockStore>) -> Vec<AllowlistEntryView> {
    store.allowlist.lock().unwrap().clone()
}

#[tauri::command]
#[tracing::instrument(skip(store))]
pub fn set_allowlist_entry(
    input: SetAllowlistEntryInput,
    store: tauri::State<MockStore>,
) -> Result<AllowlistEntryView, String> {
    validate_set_allowlist_entry(&input)?;
    let mut allowlist = store.allowlist.lock().unwrap();
    allowlist.retain(|e| e.site_id != input.site_id);
    let entry = AllowlistEntryView {
        site_id: input.site_id,
        enabled: input.enabled,
    };
    allowlist.push(entry.clone());
    Ok(entry)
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
