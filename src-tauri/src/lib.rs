mod commands;

use commands::MockStore;

// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
#[tauri::command]
fn greet(name: &str) -> String {
    format!(
        "Hello, {}! You've been greeted from Rust! (aergia-core v{})",
        name,
        aergia_core::version()
    )
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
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
