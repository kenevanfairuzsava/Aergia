pub mod commands;

use std::sync::Mutex;

use commands::{AppDb, PickerSession};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _logging_guard = aergia_core::logging::init_logging()
        .expect("failed to set up logging");
    tracing::info!("Aergia starting (core v{})", aergia_core::version());

    let db_path = aergia_core::db::default_db_path().expect("failed to resolve the database path");
    let db_connection =
        aergia_core::db::open_and_migrate(db_path.to_str().expect("db path should be valid UTF-8"))
            .expect("failed to open and migrate the database");
    tracing::info!("Database ready at {}", db_path.display());

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(AppDb(Mutex::new(db_connection)))
        .manage(PickerSession::default())
        .setup(|app| {
            // T19: a single background task wakes periodically and checks
            // every enabled schedule, firing or reporting a miss for each
            // one whose time has come -- see
            // commands::run_scheduler_tick and contracts/scheduler/v1.md.
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut already_reported_missed = std::collections::HashSet::new();
                loop {
                    commands::run_scheduler_tick(&app_handle, &mut already_reported_missed).await;
                    tokio::time::sleep(aergia_core::scheduler::TICK_INTERVAL).await;
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_sites,
            commands::add_site,
            commands::create_account,
            commands::list_accounts,
            commands::list_all_accounts,
            commands::get_active_profile,
            commands::set_active_profile,
            commands::open_selector_picker,
            commands::pick_selector,
            commands::close_selector_picker,
            commands::save_selector,
            commands::list_selectors,
            commands::save_checkin_steps,
            commands::get_checkin_steps,
            commands::configure_login_workflow,
            commands::get_login_config,
            commands::get_login_readiness,
            commands::list_allowlist,
            commands::set_allowlist_entry,
            commands::list_compliance_flags,
            commands::set_compliance_flag,
            commands::list_retry_policies,
            commands::set_retry_policy,
            commands::list_timezones,
            commands::list_schedules,
            commands::create_schedule,
            commands::trigger_run,
            commands::dry_run_test,
            commands::list_run_history,
            commands::list_run_history_page,
            commands::export_attendance_report,
            commands::get_run_steps,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
