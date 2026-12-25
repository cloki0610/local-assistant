use std::sync::PoisonError;
use std::time::{Duration, Instant};

use api::{
    AppError, ChatErrorEvent, DoneEvent, EVENT_CHAT_ERROR, EVENT_DONE, EVENT_TOKEN, ErrorCode, SendReceipt,
    TRYOUT, TokenEvent,
};
use core_engine::{CancelToken, ChatMessage, GenParams, GenStats, Role};
use core_store::{AgentFields, SkillFields, With};
use tauri::{AppHandle, Emitter, Manager};

use crate::agents::{self, Setup};
use crate::state::{AppState, engine_error, lock, store_error};
use crate::{models, settings};

const EMIT_EVERY: Duration = Duration::from_millis(50);
const SAVE_EVERY: Duration = Duration::from_secs(1);

/// Starts a new conversation if there is none yet, with the given agent or skill.
pub fn send(
    app: &AppHandle,
    conversation_id: Option<String>,
    agent_id: Option<String>,
    skill_id: Option<String>,
    text: &str,
) -> Result<SendReceipt, AppError> {
    let state = app.state::<AppState>();
    let text = checked(text)?;
    let slot = Slot::claim(app)?;

    let with = match (&agent_id, &skill_id) {
        (Some(id), _) => With::Agent(id),
        (None, Some(id)) => With::Skill(id),
        (None, None) => With::Model,
    };
    let persona = match &conversation_id {
        Some(id) => persona_of(&state, id)?,
        None => persona(&state, with)?,
    };
    let setup = agents::setup(&state, &persona)?;

    let receipt = {
        let mut store = state.store();
        let conversation_id = match conversation_id {
            Some(id) => id,
            None => store.create_conversation(text, &setup.model.id, with).map_err(store_error)?,
        };
        let (_, message_id) =
            store.begin_turn(&conversation_id, text, &setup.model.id).map_err(store_error)?;
        SendReceipt { conversation_id, message_id }
    };
    write(app, slot, setup, receipt)
}

/// Writes the last reply again.
pub fn regenerate(app: &AppHandle, conversation_id: String) -> Result<SendReceipt, AppError> {
    let state = app.state::<AppState>();
    let slot = Slot::claim(app)?;
    let setup = agents::setup(&state, &persona_of(&state, &conversation_id)?)?;
    let message_id = state.store().begin_again(&conversation_id, &setup.model.id).map_err(store_error)?;
    write(app, slot, setup, SendReceipt { conversation_id, message_id })
}

/// Answers one message with a skill as it is in the editor, without saving anything.
/// The events carry [`TRYOUT`] as the message id.
pub fn try_skill(app: &AppHandle, fields: SkillFields, text: &str) -> Result<(), AppError> {
    let text = checked(text)?.to_owned();
    let slot = Slot::claim(app)?;
    let setup = agents::setup_unsaved(&app.state::<AppState>(), fields)?;
    let ids = SendReceipt { conversation_id: String::new(), message_id: TRYOUT.into() };
    let app = app.clone();
    std::thread::spawn(move || {
        let messages = vec![ChatMessage { role: Role::User, content: text }];
        Reply::new(&app, slot, ids).write(setup, messages);
    });
    Ok(())
}

fn checked(text: &str) -> Result<&str, AppError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(AppError::new(ErrorCode::Internal, "The message is empty."));
    }
    Ok(text)
}

fn persona(state: &AppState, with: With) -> Result<AgentFields, AppError> {
    let store = state.store();
    let found = match with {
        With::Model => None,
        With::Agent(id) => {
            store.agents().map_err(store_error)?.into_iter().find(|a| a.id == id).map(|a| a.fields)
        }
        With::Skill(id) => {
            let skills = store.skills().map_err(store_error)?;
            skills.iter().find(|s| s.id == id).map(|s| agents::skill_alone(id, &s.fields))
        }
    };
    Ok(found.unwrap_or_default())
}

fn persona_of(state: &AppState, conversation_id: &str) -> Result<AgentFields, AppError> {
    let store = state.store();
    if let Some(agent) = store.conversation_agent(conversation_id).map_err(store_error)? {
        return Ok(agent.fields);
    }
    let skill = store.conversation_skill(conversation_id).map_err(store_error)?;
    Ok(skill.map(|s| agents::skill_alone(&s.id, &s.fields)).unwrap_or_default())
}

fn write(app: &AppHandle, slot: Slot, setup: Setup, ids: SendReceipt) -> Result<SendReceipt, AppError> {
    let history = app.state::<AppState>().store().messages(&ids.conversation_id).map_err(store_error)?;
    let messages = for_model(history, !setup.tools.is_empty());
    let app = app.clone();
    let receipt = ids.clone();
    std::thread::spawn(move || Reply::new(&app, slot, ids).write(setup, messages));
    Ok(receipt)
}

fn for_model(history: Vec<core_store::Message>, has_tools: bool) -> Vec<ChatMessage> {
    let mut messages = Vec::with_capacity(history.len());
    let mut push = |role, content| messages.push(ChatMessage { role, content });
    for m in history {
        match m.role {
            // Leaves out the reply about to be written, and any that failed before the first word.
            _ if m.role != core_store::Role::Tool && m.content.is_empty() => {}
            core_store::Role::User => push(Role::User, m.content),
            core_store::Role::Assistant => push(Role::Assistant, m.content),
            // A model without tools would only be confused by them.
            core_store::Role::Tool => {
                if let Some((call, result)) =
                    m.tool_call.as_deref().filter(|_| has_tools).and_then(agents::for_model)
                {
                    push(Role::ToolCall, call);
                    push(Role::ToolResult, result);
                }
            }
        }
    }
    messages
}

/// The reply being written: what it says so far, and how much of that the UI
/// and the database already have.
struct Reply<'a> {
    app: &'a AppHandle,
    slot: Slot,
    ids: SendReceipt,
    text: String,
    emitted: usize,
    last_emit: Instant,
    last_save: Instant,
}

impl<'a> Reply<'a> {
    fn new(app: &'a AppHandle, slot: Slot, ids: SendReceipt) -> Self {
        let now = Instant::now();
        Self { app, slot, ids, text: String::new(), emitted: 0, last_emit: now, last_save: now }
    }

    fn write(mut self, setup: Setup, messages: Vec<ChatMessage>) {
        let result = self.generate(setup, messages);
        self.emit();
        let Self { app, slot, ids, text, .. } = self;
        let stats = result.as_ref().cloned().unwrap_or_default();
        let stopped = stats.stopped || result.is_err();
        let state = app.state::<AppState>();
        let saved = if ids.message_id == TRYOUT {
            Ok(())
        } else {
            state.store().finish_reply(&ids.message_id, &text, stats.output_tokens, stopped)
        };
        // Free the slot before the UI hears that it may send again.
        drop(slot);

        let message_id = ids.message_id;
        match result.and_then(|_| saved.map_err(store_error)) {
            Ok(()) => {
                let done = DoneEvent {
                    message_id,
                    prompt_tokens: stats.prompt_tokens,
                    output_tokens: stats.output_tokens,
                    tokens_per_sec: stats.tokens_per_sec,
                    stopped,
                };
                let _ = app.emit(EVENT_DONE, done);
            }
            Err(error) => {
                let _ = app.emit(EVENT_CHAT_ERROR, ChatErrorEvent { message_id, error });
            }
        }
    }

    /// Generates, runs the tool the model asks for, and generates again until it
    /// answers in words.
    fn generate(&mut self, setup: Setup, mut messages: Vec<ChatMessage>) -> Result<GenStats, AppError> {
        let state = self.app.state::<AppState>();
        models::ensure_loaded(self.app, &setup.model)?;
        let chosen = settings::get(&state)?;
        let mut params = GenParams {
            system_prompt: setup.instructions,
            tools: setup.tools,
            temperature: chosen.temperature,
            max_tokens: chosen.max_tokens,
            ..GenParams::default()
        };
        let mut output_tokens = 0;
        for calls_left in (0..=core_skills::MAX_CALLS).rev() {
            params.may_call = calls_left > 0;
            let cancel = self.slot.cancel.clone();
            // Words from before a tool call stay, as their own paragraph.
            let mut gap = !self.text.is_empty();
            let mut stats = {
                let engine = state.engine.read().unwrap_or_else(PoisonError::into_inner);
                engine
                    .llm
                    .generate(&messages, params.clone(), cancel.clone(), &mut |text| {
                        if std::mem::take(&mut gap) {
                            self.text.push_str("\n\n");
                        }
                        self.push(text);
                    })
                    .map_err(engine_error)?
            };
            output_tokens += stats.output_tokens;
            stats.output_tokens = output_tokens;
            let Some(call) = stats.tool_call.take() else {
                if self.text.is_empty() && !stats.stopped && !params.tools.is_empty() {
                    self.push("I couldn’t work out an answer. Try asking in another way.");
                }
                return Ok(stats);
            };
            self.emit();
            let asked = serde_json::to_string(&call).unwrap_or_default();
            let ran = agents::run(self.app, call, &self.ids.message_id, &self.ids.conversation_id, &cancel);
            let Some(mut result) = ran else {
                return Ok(GenStats { stopped: true, ..stats });
            };
            if calls_left == 1 {
                result.push_str("\n(No more tool calls. Answer now.)");
            }
            messages.push(ChatMessage { role: Role::ToolCall, content: asked });
            messages.push(ChatMessage { role: Role::ToolResult, content: result });
        }
        unreachable!("the last round has no tool calls")
    }

    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        if self.last_emit.elapsed() >= EMIT_EVERY {
            self.emit();
        }
        if self.last_save.elapsed() >= SAVE_EVERY {
            let _ = self.app.state::<AppState>().store().save_partial_reply(&self.ids.message_id, &self.text);
            self.last_save = Instant::now();
        }
    }

    fn emit(&mut self) {
        if self.emitted < self.text.len() {
            emit_token(self.app, &self.ids.message_id, &self.text[self.emitted..]);
            self.emitted = self.text.len();
        }
        self.last_emit = Instant::now();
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
