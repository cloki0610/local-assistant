use std::sync::PoisonError;
use std::time::{Duration, Instant};

use api::{
    AppError, ChatErrorEvent, DoneEvent, EVENT_CHAT_ERROR, EVENT_DONE, EVENT_TOKEN, ErrorCode, SendReceipt,
    TRYOUT, TokenEvent,
};
use core_engine::{CancelToken, ChatMessage, GenParams, GenStats, Role};
use core_store::{AgentFields, SkillFields, With};
use tauri::{Emitter, Manager};

use crate::AppHandle;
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

#[cfg(test)]
mod tests {
    use api::{
        ConfirmEvent, EVENT_CONFIRM, EVENT_TOOL_CALL, EVENT_TOOL_RESULT, ToolCallEvent, ToolResultEvent,
    };
    use core_engine::EngineError;
    use serde_json::json;

    use super::*;
    use crate::commands;
    use crate::testing::{PLAIN, TALKER, TestApp, Turn, call, until};

    fn send(app: &TestApp, conversation_id: Option<&str>, text: &str) -> SendReceipt {
        super::send(app, conversation_id.map(Into::into), None, None, text).unwrap()
    }

    /// Sends a message and waits for the whole reply.
    fn ask(app: &TestApp, conversation_id: Option<&str>, text: &str) -> (SendReceipt, DoneEvent) {
        app.forget();
        let receipt = send(app, conversation_id, text);
        (receipt, app.wait_for(EVENT_DONE))
    }

    /// The saved chat, one line for each message.
    fn saved(app: &TestApp, conversation_id: &str) -> Vec<String> {
        let messages = app.app_state().store().messages(conversation_id).unwrap();
        messages.into_iter().map(|m| format!("{:?}: {}", m.role, m.content)).collect()
    }

    fn roles(messages: &[ChatMessage]) -> Vec<Role> {
        messages.iter().map(|m| m.role).collect()
    }

    #[test]
    fn a_reply_is_streamed_and_saved_and_the_next_message_builds_on_it() {
        let app = TestApp::new(&[PLAIN]);
        app.engine.will([Turn::Say("It is Paris.")]);
        let (receipt, done) = ask(&app, None, "  Capital of France? ");
        let id = receipt.conversation_id.as_str();
        let streamed: String = app.events::<TokenEvent>(EVENT_TOKEN).into_iter().map(|t| t.text).collect();
        assert_eq!(streamed, "It is Paris.");
        assert_eq!((done.message_id, done.output_tokens, done.stopped), (receipt.message_id, 4, false));
        assert_eq!(saved(&app, id), ["User: Capital of France?", "Assistant: It is Paris."]);

        ask(&app, Some(id), "And of Spain?");
        let (messages, _) = app.engine.asked().pop().unwrap();
        let texts = messages.iter().map(|m| m.content.as_str()).collect::<Vec<_>>();
        assert_eq!(texts, ["Capital of France?", "It is Paris.", "And of Spain?"]);
        assert_eq!(app.app_state().store().conversations().unwrap().len(), 1);
        assert_eq!(app.engine.loaded(), [PLAIN], "loaded once");
    }

    #[test]
    fn a_tool_is_run_and_the_model_answers_with_its_result() {
        let app = TestApp::new(&[TALKER]);
        app.engine.will([call("calculator", json!({ "expression": "6 * 7" })), Turn::Say("It is 42.")]);
        let fields = SkillFields { tools: vec!["calculator".into()], ..Default::default() };
        let skill = app.app_state().store().create_skill(&fields).unwrap();
        let receipt = super::send(&app, None, None, Some(skill), "6 times 7?").unwrap();
        let done: DoneEvent = app.wait_for(EVENT_DONE);

        assert_eq!(done.output_tokens, 8, "of both rounds");
        let called: ToolCallEvent = app.wait_for(EVENT_TOOL_CALL);
        assert_eq!((called.tool.name.as_str(), called.tool.input.as_str()), ("Calculator", "6 * 7"));
        let result: ToolResultEvent = app.wait_for(EVENT_TOOL_RESULT);
        assert_eq!((result.result.as_str(), result.failed), ("42", false));
        let asked = app.engine.asked();
        assert_eq!(asked[0].1.tools.iter().map(|t| t.name).collect::<Vec<_>>(), ["calculator"]);
        assert_eq!(roles(&asked[1].0), [Role::User, Role::ToolCall, Role::ToolResult]);
        assert_eq!(asked[1].0[2].content, "42");
        assert_eq!(
            saved(&app, &receipt.conversation_id),
            ["User: 6 times 7?", "Tool: ", "Assistant: It is 42."]
        );

        // The tool call stays part of the chat, but not for a model that knows no tools.
        ask(&app, Some(&receipt.conversation_id), "Thanks");
        let (messages, _) = app.engine.asked().pop().unwrap();
        assert_eq!(
            roles(&messages),
            [Role::User, Role::ToolCall, Role::ToolResult, Role::Assistant, Role::User]
        );
        app.install(PLAIN);
        models::activate(&app, PLAIN).unwrap();
        ask(&app, Some(&receipt.conversation_id), "Bye");
        let (messages, params) = app.engine.asked().pop().unwrap();
        assert!(params.tools.is_empty());
        assert!(!roles(&messages).contains(&Role::ToolCall));
    }

    fn app_with_notes_agent() -> (TestApp, Option<String>) {
        let app = TestApp::new(&[TALKER]);
        let fields =
            AgentFields { name: "Notes".into(), extra_tools: vec!["notes".into()], ..Default::default() };
        let agent = app.app_state().store().create_agent(&fields).unwrap();
        (app, Some(agent))
    }

    #[test]
    fn a_note_is_only_saved_with_the_users_yes() {
        let (app, agent) = app_with_notes_agent();
        for allow in [false, true] {
            app.forget();
            app.engine.will([call("notes_save", json!({ "title": "Milk", "body": "Two liters" }))]);
            super::send(&app, None, agent.clone(), None, "Save a note").unwrap();
            let question: ConfirmEvent = app.wait_for(EVENT_CONFIRM);
            assert_eq!((question.heading.as_str(), question.body.as_str()), ("Milk", "Two liters"));
            assert!(app.events::<ToolResultEvent>(EVENT_TOOL_RESULT).is_empty());

            commands::tool_confirm(app.state(), "an old question".into(), true);
            commands::tool_confirm(app.state(), question.call_id, allow);
            app.wait_for::<DoneEvent>(EVENT_DONE);
            let result: ToolResultEvent = app.wait_for(EVENT_TOOL_RESULT);
            assert_eq!(result.failed, !allow);
            assert_eq!(app.app_state().store().find_notes("").unwrap().len(), usize::from(allow));
        }
    }

    #[test]
    fn stopping_also_ends_a_question() {
        let (app, agent) = app_with_notes_agent();
        app.engine.will([call("notes_save", json!({ "title": "Milk", "body": "Two liters" }))]);
        super::send(&app, None, agent, None, "Save a note").unwrap();
        app.wait_for::<ConfirmEvent>(EVENT_CONFIRM);
        commands::chat_stop(app.state());
        assert!(app.wait_for::<DoneEvent>(EVENT_DONE).stopped);
        assert!(lock(&app.app_state().question).is_none());
        assert!(app.app_state().store().find_notes("").unwrap().is_empty());
    }

    #[test]
    fn after_three_calls_the_model_has_to_answer() {
        let app = TestApp::new(&[TALKER]);
        let fields = AgentFields { extra_tools: vec!["calculator".into()], ..Default::default() };
        let agent = app.app_state().store().create_agent(&fields).unwrap();
        app.engine.will((0..3).map(|_| call("calculator", json!({ "expression": "1 +" }))));
        app.engine.will([Turn::Say("")]);
        let receipt = super::send(&app, None, Some(agent), None, "Hm").unwrap();
        app.wait_for::<DoneEvent>(EVENT_DONE);

        let asked = app.engine.asked();
        let may_call = asked.iter().map(|(_, params)| params.may_call).collect::<Vec<_>>();
        assert_eq!(may_call, [true, true, true, false]);
        assert!(asked[3].0.last().unwrap().content.ends_with("Answer now.)"));
        assert!(app.events::<ToolResultEvent>(EVENT_TOOL_RESULT).iter().all(|r| r.failed));
        let reply = saved(&app, &receipt.conversation_id).pop().unwrap();
        assert!(reply.starts_with("Assistant: I couldn’t work out an answer."), "{reply}");
    }

    #[test]
    fn a_stopped_reply_keeps_its_words_and_only_one_is_written_at_a_time() {
        let app = TestApp::new(&[PLAIN]);
        app.engine.will([Turn::Hang("Once upon")]);
        let receipt = send(&app, None, "Tell a story");
        until("the first words", || (app.engine.asked().len() == 1).then_some(()));
        let busy = super::send(&app, None, None, None, "Hello?").unwrap_err();
        assert_eq!(busy.code, ErrorCode::Busy);

        commands::chat_stop(app.state());
        assert!(app.wait_for::<DoneEvent>(EVENT_DONE).stopped);
        let messages = app.app_state().store().messages(&receipt.conversation_id).unwrap();
        assert_eq!((messages[1].content.as_str(), messages[1].stopped), ("Once upon", true));
        ask(&app, None, "Hello?");
    }

    #[test]
    fn a_failure_is_reported_and_the_next_message_works() {
        let app = TestApp::new(&[PLAIN]);
        app.engine.will([Turn::Fail(EngineError::ContextOverflow)]);
        let receipt = send(&app, None, "A very long message");
        let failure: ChatErrorEvent = app.wait_for(EVENT_CHAT_ERROR);
        assert_eq!((failure.message_id, failure.error.code), (receipt.message_id, ErrorCode::Context));
        ask(&app, Some(&receipt.conversation_id), "Hi");
        let (messages, _) = app.engine.asked().pop().unwrap();
        assert_eq!(roles(&messages), [Role::User, Role::User], "the empty reply is left out");
    }

    #[test]
    fn nothing_is_sent_without_words_or_a_model() {
        let app = TestApp::new(&[]);
        assert_eq!(super::send(&app, None, None, None, " \n").unwrap_err().message, "The message is empty.");
        assert_eq!(super::send(&app, None, None, None, "Hi").unwrap_err().code, ErrorCode::NoModel);
        assert!(app.app_state().store().conversations().unwrap().is_empty());
        assert!(lock(&app.app_state().generating).is_none());
    }

    #[test]
    fn a_reply_can_be_written_again() {
        let app = TestApp::new(&[PLAIN]);
        app.engine.will([Turn::Say("First."), Turn::Say("Second.")]);
        let (receipt, _) = ask(&app, None, "Hi");
        app.forget();
        regenerate(&app, receipt.conversation_id.clone()).unwrap();
        app.wait_for::<DoneEvent>(EVENT_DONE);
        assert_eq!(saved(&app, &receipt.conversation_id), ["User: Hi", "Assistant: Second."]);
        assert_eq!(app.engine.asked()[1].0.len(), 1, "the model doesn't see its first reply");
    }

    #[test]
    fn trying_out_a_skill_saves_nothing() {
        let app = TestApp::new(&[PLAIN]);
        let fields = SkillFields { instructions: "Talk like a pirate.".into(), ..Default::default() };
        try_skill(&app, fields, "Hi").unwrap();
        let done: DoneEvent = app.wait_for(EVENT_DONE);
        assert_eq!(done.message_id, TRYOUT);
        assert!(app.engine.asked()[0].1.system_prompt.contains("Talk like a pirate."));
        assert!(app.app_state().store().conversations().unwrap().is_empty());
    }

    #[test]
    fn the_settings_and_the_skill_shape_the_reply() {
        let app = TestApp::new(&[PLAIN]);
        let state = app.app_state();
        let chosen = api::Settings {
            system_prompt: "Be brief.".into(),
            temperature: 0.2,
            max_tokens: 100,
            ..settings::get(state).unwrap()
        };
        settings::set(state, &chosen).unwrap();
        let fields = SkillFields { instructions: "Answer in French.".into(), ..Default::default() };
        let skill = state.store().create_skill(&fields).unwrap();
        super::send(&app, None, None, Some(skill), "Hi").unwrap();
        app.wait_for::<DoneEvent>(EVENT_DONE);
        let (_, params) = app.engine.asked().pop().unwrap();
        assert_eq!((params.temperature, params.max_tokens), (0.2, 100));
        assert!(params.system_prompt.starts_with("Be brief."), "{}", params.system_prompt);
        assert!(params.system_prompt.contains("Answer in French."));
    }
}
