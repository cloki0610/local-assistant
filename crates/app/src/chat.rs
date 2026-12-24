use std::sync::PoisonError;
use std::time::{Duration, Instant};

use api::{
    AppError, ChatErrorEvent, DoneEvent, EVENT_CHAT_ERROR, EVENT_DONE, EVENT_TOKEN, ErrorCode, SendReceipt,
    TokenEvent,
};
use core_engine::{CancelToken, ChatMessage, GenParams, Role};
use tauri::{AppHandle, Emitter, Manager};

use crate::state::{AppState, engine_error, lock, store_error};

const EMIT_EVERY: Duration = Duration::from_millis(50);
const SAVE_EVERY: Duration = Duration::from_secs(1);

pub fn send(app: &AppHandle, conversation_id: Option<String>, text: &str) -> Result<SendReceipt, AppError> {
    let state = app.state::<AppState>();
    let text = text.trim();
    if text.is_empty() {
        return Err(AppError::new(ErrorCode::Internal, "The message is empty."));
    }
    let slot = Slot::claim(app)?;

    let (history, receipt) = {
        let mut store = state.store();
        let model = store
            .installed_models()
            .map_err(store_error)?
            .into_iter()
            .find(|m| m.active)
            .ok_or_else(|| AppError::new(ErrorCode::NoModel, "Choose a model first."))?;
        let conversation_id = match conversation_id {
            Some(id) => id,
            None => store.create_conversation(text, &model.id).map_err(store_error)?,
        };
        let (_, message_id) = store.begin_turn(&conversation_id, text, &model.id).map_err(store_error)?;
        let history = store.messages(&conversation_id).map_err(store_error)?;
        (history, SendReceipt { conversation_id, message_id })
    };
    let messages = history
        .into_iter()
        // Leaves out the reply about to be written, and any that failed before the first word.
        .filter(|m| !m.content.is_empty())
        .map(|m| ChatMessage {
            role: match m.role {
                core_store::Role::User => Role::User,
                core_store::Role::Assistant => Role::Assistant,
            },
            content: m.content,
        })
        .collect::<Vec<_>>();

    let app = app.clone();
    let message_id = receipt.message_id.clone();
    std::thread::spawn(move || write_reply(&app, slot, &message_id, &messages));
    Ok(receipt)
}

fn write_reply(app: &AppHandle, slot: Slot, message_id: &str, messages: &[ChatMessage]) {
    let state = app.state::<AppState>();
    let mut reply = String::new();
    let mut emitted = 0;
    let (mut last_emit, mut last_save) = (Instant::now(), Instant::now());

    let result = {
        // Waits here if the model is still loading.
        let engine = state.engine.read().unwrap_or_else(PoisonError::into_inner);
        engine.generate(messages, GenParams::default(), slot.cancel.clone(), &mut |text| {
            reply.push_str(text);
            if last_emit.elapsed() >= EMIT_EVERY {
                emit_token(app, message_id, &reply[emitted..]);
                emitted = reply.len();
                last_emit = Instant::now();
            }
            if last_save.elapsed() >= SAVE_EVERY {
                let _ = state.store().save_partial_reply(message_id, &reply);
                last_save = Instant::now();
            }
        })
    };
    if emitted < reply.len() {
        emit_token(app, message_id, &reply[emitted..]);
    }

    let stats = result.as_ref().copied().unwrap_or_default();
    let stopped = stats.stopped || result.is_err();
    let saved = state.store().finish_reply(message_id, &reply, stats.output_tokens, stopped);
    // Free the slot before the UI hears that it may send again.
    drop(slot);

    match result.map_err(engine_error).and_then(|_| saved.map_err(store_error)) {
        Ok(()) => {
            let done = DoneEvent {
                message_id: message_id.to_owned(),
                prompt_tokens: stats.prompt_tokens,
                output_tokens: stats.output_tokens,
                tokens_per_sec: stats.tokens_per_sec,
                stopped,
            };
            let _ = app.emit(EVENT_DONE, done);
        }
        Err(error) => {
            let _ = app.emit(EVENT_CHAT_ERROR, ChatErrorEvent { message_id: message_id.to_owned(), error });
        }
    }
}

fn emit_token(app: &AppHandle, message_id: &str, text: &str) {
    let _ = app.emit(EVENT_TOKEN, TokenEvent { message_id: message_id.to_owned(), text: text.to_owned() });
}

/// The right to write a reply. Only one exists at a time, and dropping it frees
/// it, even if the generation panics.
struct Slot {
    app: AppHandle,
    cancel: CancelToken,
}

impl Slot {
    fn claim(app: &AppHandle) -> Result<Self, AppError> {
        let state = app.state::<AppState>();
        let mut generating = lock(&state.generating);
        if generating.is_some() {
            return Err(AppError::new(ErrorCode::Busy, "Wait for the current reply, or stop it."));
        }
        let cancel = CancelToken::default();
        *generating = Some(cancel.clone());
        Ok(Self { app: app.clone(), cancel })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        *lock(&self.app.state::<AppState>().generating) = None;
    }
}
