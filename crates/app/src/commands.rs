use api::{AppError, CatalogItem, ConversationSummary, EngineState, Fit, Message, Role, SendReceipt};
use tauri::{AppHandle, State};

use crate::state::{AppState, lock, store_error};
use crate::{chat, downloads, models};

type Result<T> = std::result::Result<T, AppError>;

#[tauri::command(async)]
pub fn catalog_list(state: State<AppState>) -> Result<api::Catalog> {
    let installed = state.store().installed_models().map_err(store_error)?;
    let ram_bytes = core_models::advertised_ram(platform::total_memory());
    let models = state
        .catalog
        .models
        .iter()
        .map(|m| {
            let here = installed.iter().find(|i| i.id == m.id);
            CatalogItem {
                id: m.id.clone(),
                name: m.name.clone(),
                description: m.description.clone(),
                size_bytes: m.size_bytes,
                min_ram_gb: m.min_ram_gb,
                license: m.license.clone(),
                fit: match core_models::fit(m.size_bytes, ram_bytes) {
                    core_models::Fit::Recommended => Fit::Recommended,
                    core_models::Fit::Ok => Fit::Ok,
                    core_models::Fit::TooLarge => Fit::TooLarge,
                },
                ram_percent: (core_models::ram_share(m.size_bytes, ram_bytes) * 100.0).min(100.0) as f32,
                installed: here.is_some(),
                active: here.is_some_and(|i| i.active),
            }
        })
        .collect();
    Ok(api::Catalog { ram_bytes, models })
}

#[tauri::command]
pub fn engine_state(state: State<AppState>) -> EngineState {
    lock(&state.engine_state).clone()
}

#[tauri::command(async)]
pub fn model_set_active(app: AppHandle, model_id: String) -> Result<()> {
    models::activate(&app, &model_id)
}

#[tauri::command(async)]
pub fn downloads_list(app: AppHandle) -> Result<Vec<api::Download>> {
    downloads::list(&app)
}

#[tauri::command(async)]
pub fn download_start(app: AppHandle, model_id: String) -> Result<()> {
    downloads::start(&app, &model_id)
}

#[tauri::command(async)]
pub fn download_pause(app: AppHandle, model_id: String) -> Result<()> {
    downloads::pause(&app, &model_id)
}

/// Also tries again after a failure.
#[tauri::command(async)]
pub fn download_resume(app: AppHandle, model_id: String) -> Result<()> {
    downloads::start(&app, &model_id)
}

#[tauri::command(async)]
pub fn download_cancel(app: AppHandle, model_id: String) -> Result<()> {
    downloads::cancel(&app, &model_id)
}

#[tauri::command(async)]
pub fn conversations_list(state: State<AppState>) -> Result<Vec<ConversationSummary>> {
    let list = state.store().conversations().map_err(store_error)?;
    Ok(list
        .into_iter()
        .map(|c| ConversationSummary {
            id: c.id,
            title: c.title,
            last_message: c.last_message,
            updated_at: c.updated_at,
        })
        .collect())
}

#[tauri::command(async)]
pub fn messages_list(state: State<AppState>, conversation_id: String) -> Result<Vec<Message>> {
    let list = state.store().messages(&conversation_id).map_err(store_error)?;
    Ok(list
        .into_iter()
        .map(|m| Message {
            id: m.id,
            role: match m.role {
                core_store::Role::User => Role::User,
                core_store::Role::Assistant => Role::Assistant,
            },
            content: m.content,
            stopped: m.stopped,
            created_at: m.created_at,
        })
        .collect())
}

/// Starts a new conversation when `conversation_id` is empty.
#[tauri::command(async)]
pub fn chat_send(app: AppHandle, conversation_id: Option<String>, text: String) -> Result<SendReceipt> {
    chat::send(&app, conversation_id, &text)
}

#[tauri::command]
pub fn chat_stop(state: State<AppState>) {
    if let Some(cancel) = &*lock(&state.generating) {
        cancel.cancel();
    }
}
