mod agents;
mod chat;
mod commands;
mod downloads;
mod models;
mod state;

use tauri::Manager;

use state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let state = AppState::open(app.path().app_data_dir()?)?;
            app.manage(state);
            downloads::resume_all(app.handle());
            let handle = app.handle().clone();
            // Loading takes seconds, so the window doesn't wait for it.
            std::thread::spawn(move || models::load_active(&handle));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::catalog_list,
            commands::engine_state,
            commands::model_set_active,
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
            commands::tools_list,
            commands::tool_confirm,
            commands::conversations_list,
            commands::messages_list,
            commands::chat_send,
            commands::chat_stop,
        ])
        .run(tauri::generate_context!())
        .expect("the app failed to start");
}
