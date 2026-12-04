//! T23, AC-3: proves "an unlisted command fails" structurally, against the
//! app's real IPC dispatch, instead of a manual check in the webview
//! console (this environment's GUI automation is documented as unreliable
//! -- see project memory). Uses `tauri::test`'s mock runtime so no real
//! window or browser is needed.
//!
//! Also proves the inverse (a command this app genuinely registers still
//! succeeds), so the "unlisted command" test isn't passing for the wrong
//! reason (e.g. a mock app that rejects everything).

use aergia_lib::commands::AppDb;

fn mock_app_with_list_sites() -> tauri::App<tauri::test::MockRuntime> {
    use tauri::Manager;
    let app = tauri::test::mock_builder()
        .invoke_handler(tauri::generate_handler![aergia_lib::commands::list_sites])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .expect("failed to build the mock app");
    app.manage(AppDb(std::sync::Mutex::new(
        aergia_core::db::open_and_migrate(":memory:").expect("in-memory db should migrate"),
    )));
    app
}

fn invoke(
    window: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    cmd: &str,
) -> Result<serde_json::Value, serde_json::Value> {
    tauri::test::get_ipc_response(
        window,
        tauri::webview::InvokeRequest {
            cmd: cmd.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: "http://tauri.localhost".parse().unwrap(),
            body: tauri::ipc::InvokeBody::default(),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.to_string(),
        },
    )
    .map(|b| b.deserialize::<serde_json::Value>().unwrap())
}

#[test]
fn a_command_this_app_actually_registers_still_succeeds() {
    let app = mock_app_with_list_sites();
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let result = invoke(&window, "list_sites").expect("list_sites is registered and should succeed");
    assert_eq!(result, serde_json::json!([]), "a fresh in-memory db has no sites yet");
}

#[test]
fn an_unregistered_command_name_is_rejected_by_tauris_own_dispatch() {
    let app = mock_app_with_list_sites();
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let err = invoke(&window, "definitely_not_a_registered_command")
        .expect_err("a command never passed to generate_handler! must be rejected");
    let message = err.as_str().unwrap_or_default();
    assert!(
        message.contains("not found"),
        "expected a 'command ... not found' rejection, got {message:?}"
    );
}
