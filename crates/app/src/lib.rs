mod agents;
mod chat;
mod commands;
mod downloads;
mod files;
mod hub;
mod models;
mod settings;
mod state;
#[cfg(test)]
mod testing;

use tauri::Manager;

use state::AppState;

#[cfg(not(test))]
type Runtime = tauri::Wry;
/// Tests run without a window.
#[cfg(test)]
type Runtime = tauri::test::MockRuntime;
type AppHandle = tauri::AppHandle<Runtime>;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::<Runtime>::new()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let state = AppState::open(app.path().app_data_dir()?)?;
            app.manage(state);
            let handle = app.handle().clone();
            // Asking the system about its downloads may take a moment.
            std::thread::spawn(move || downloads::resume_all(&handle));
            let handle = app.handle().clone();
            // Loading takes seconds, so the window doesn't wait for it.
            std::thread::spawn(move || models::load_active(&handle));
            let handle = app.handle().clone();
            std::thread::spawn(move || hub::refresh_catalog(&handle));
            let handle = app.handle().clone();
            std::thread::spawn(move || models::watch_memory(&handle));
            #[cfg(target_os = "ios")]
            platform::on_launch();
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::catalog_list,
            commands::engine_state,
            commands::model_set_active,
            commands::model_delete,
            commands::model_replace,
            commands::hf_search,
            commands::hf_files,
            commands::hf_download,
            commands::downloads_list,
            commands::download_start,
            commands::download_pause,
            commands::download_resume,
            commands::download_cancel,
            commands::agents_list,
            commands::agent_create,
            commands::agent_update,
            commands::agent_delete,
            commands::agent_prompt_percent,
            commands::skills_list,
            commands::skill_create,
            commands::skill_update,
            commands::skill_delete,
            commands::skill_export,
            commands::skill_import,
            commands::skill_try,
            commands::notes_list,
            commands::note_delete,
            commands::settings_get,
            commands::settings_set,
            commands::tools_list,
            commands::tool_confirm,
            commands::conversations_list,
            commands::conversation_rename,
            commands::conversation_delete,
            commands::conversation_set_skill,
            commands::export,
            commands::copy,
            commands::report_reply,
            commands::messages_list,
            commands::chat_send,
            commands::chat_regenerate,
            commands::app_visible,
            commands::app_hide,
            commands::theme_apply,
            commands::chat_stop,
        ])
        .run(tauri::generate_context!())
        .expect("the app failed to start");
}
