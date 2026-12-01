mod commands;

use commands::MockStore;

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

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(MockStore::seeded())
        .invoke_handler(tauri::generate_handler![
            greet,
            commands::list_sites,
            commands::add_site,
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
