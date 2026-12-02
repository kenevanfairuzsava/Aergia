mod commands;

use std::sync::Mutex;

use commands::{AppDb, MockStore, PickerSession};

// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
#[tauri::command]
#[tracing::instrument]
fn greet(name: &str) -> String {
    format!(
        "Hello, {}! You've been greeted from Rust! (aergia-core v{})",
        name,
        aergia_core::version()
    )
}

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
        .manage(AppDb(Mutex::new(db_connection)))
        .manage(MockStore::seeded())
        .manage(PickerSession::default())
        .invoke_handler(tauri::generate_handler![
            greet,
            commands::list_sites,
            commands::add_site,
            commands::create_account,
            commands::list_accounts,
            commands::open_selector_picker,
            commands::pick_selector,
            commands::close_selector_picker,
            commands::save_selector,
            commands::list_selectors,
            commands::configure_login_workflow,
            commands::get_login_config,
            commands::get_login_readiness,
            commands::list_allowlist,
            commands::set_allowlist_entry,
            commands::list_schedules,
            commands::create_schedule,
            commands::trigger_run,
            commands::list_run_history,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
