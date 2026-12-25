//! What an agent or a skill means for a chat: its model, its prompt and its tools.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use api::{
    AppError, ConfirmEvent, DESCRIPTION_CHARS, EVENT_CONFIRM, EVENT_TOOL_CALL, EVENT_TOOL_RESULT, ErrorCode,
    INSTRUCTION_CHARS, MAX_SKILLS, MAX_STARTERS, NAME_CHARS, ToolCallEvent, ToolResultEvent, ToolUse,
};
use core_engine::{CancelToken, ToolCall, ToolSpec};
use core_models::ToolCalling;
use core_store::{AgentFields, InstalledModel, Skill, SkillFields};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{Emitter, Manager};

use crate::AppHandle;
use crate::settings;
use crate::state::{AppState, lock, store_error};

/// Tool results are cut here so that one can't push the chat out of the model's memory.
const RESULT_CHARS: usize = 1200;

/// How a chat is answered.
pub struct Setup {
    pub model: InstalledModel,
    pub instructions: String,
    pub tools: Vec<ToolSpec>,
}

/// The id a skill goes by while it is tried out in the editor.
const UNSAVED: &str = "unsaved";

/// A chat with just a skill is answered like one with an agent that has only that skill.
pub fn skill_alone(id: &str, fields: &SkillFields) -> AgentFields {
    AgentFields {
        model_id: fields.preferred_model.clone(),
        skills: vec![id.to_owned()],
        ..AgentFields::default()
    }
}

/// How to try out a skill that isn't saved.
pub fn setup_unsaved(state: &AppState, fields: SkillFields) -> Result<Setup, AppError> {
    let agent = skill_alone(UNSAVED, &fields);
    setup_with(state, &agent, vec![Skill { id: UNSAVED.into(), fields }])
}

pub fn setup(state: &AppState, agent: &AgentFields) -> Result<Setup, AppError> {
    let skills = state.store().skills().map_err(store_error)?;
    setup_with(state, agent, skills)
}

/// Uses the agent's model if it is on this phone, and the active one otherwise.
fn setup_with(state: &AppState, agent: &AgentFields, skills: Vec<Skill>) -> Result<Setup, AppError> {
    let mut installed = state.store().installed_models().map_err(store_error)?;
    let at = installed
        .iter()
        .position(|m| Some(&m.id) == agent.model_id.as_ref())
        .or_else(|| installed.iter().position(|m| m.active))
        .ok_or_else(|| AppError::new(ErrorCode::NoModel, "Choose a model first."))?;
    let model = installed.swap_remove(at);
    let tools = if can_call(state, &model.id) { core_skills::tools(agent, &skills) } else { Vec::new() };
    let for_all = settings::get(state)?.system_prompt;
    let own = core_skills::instructions(agent, &skills);
    let parts = [for_all.trim(), &own];
    let instructions = parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n\n");
    Ok(Setup { model, instructions, tools })
}

fn can_call(state: &AppState, model_id: &str) -> bool {
    state.catalog().get(model_id).is_some_and(|m| m.tool_calling != ToolCalling::None)
}

pub fn prompt_percent(state: &AppState, fields: AgentFields) -> Result<u32, AppError> {
    let setup = setup(state, &fields)?;
    let chars = core_engine::system_prompt(&setup.instructions, &setup.tools).chars().count();
    // About four characters to a token.
    Ok((chars as u32 / 4) * 100 / crate::models::context_tokens())
}

/// A tool call as saved with the chat.
#[derive(Serialize, Deserialize)]
struct Saved {
    #[serde(flatten)]
    call: ToolCall,
    result: String,
    /// The user's answer, if the tool had to ask.
    confirmed: Option<bool>,
    #[serde(default)]
    failed: bool,
}

/// Reads a saved call back for the model: the call and its result.
pub fn for_model(saved: &str) -> Option<(String, String)> {
    let saved: Saved = serde_json::from_str(saved).ok()?;
    Some((serde_json::to_string(&saved.call).ok()?, saved.result))
}

/// Reads a saved call back for the screen.
pub fn shown(saved: &str) -> Option<ToolUse> {
    let saved: Saved = serde_json::from_str(saved).ok()?;
    Some(ToolUse { result: Some(saved.result), failed: saved.failed, ..describe(&saved.call) })
}

fn describe(call: &ToolCall) -> ToolUse {
    let (tool, name) = match call.name.as_str() {
        "calculator" => ("calculator", "Calculator"),
        "unit_convert" => ("unit_convert", "Unit converter"),
        "date_time" => ("date_time", "Date and time"),
        "days_between" => ("date_time", "Days between dates"),
        "notes_save" => ("notes", "Save a note"),
        "notes_search" => ("notes", "Search notes"),
        "notes_read" => ("notes", "Read a note"),
        "notes_delete" => ("notes", "Delete a note"),
        "search_chats" => ("search_chats", "Search chats"),
        other => ("", other),
    };
    let plain = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
    let input = match call.args.as_object() {
        Some(args) if args.len() == 1 => args.values().map(plain).collect(),
        Some(args) => args.iter().map(|(k, v)| format!("{k}: {}", plain(v))).collect::<Vec<_>>().join("\n"),
        None => String::new(),
    };
    ToolUse { tool: tool.into(), name: name.into(), input, result: None, failed: false }
}

/// Runs a tool for the reply being written, asking the user first if it changes
/// their data. Returns what the model should read, or `None` if stopped.
pub fn run(
    app: &AppHandle,
    call: ToolCall,
    message_id: &str,
    conversation_id: &str,
    cancel: &CancelToken,
) -> Option<String> {
    let state = app.state::<AppState>();
    let event = ToolCallEvent { message_id: message_id.to_owned(), tool: describe(&call) };
    let _ = app.emit(EVENT_TOOL_CALL, event);

    let question = core_skills::question(&call, &state.store());
    let (confirmed, answer) = match question {
        Err(problem) => (None, Err(problem)),
        Ok(None) => (None, core_skills::run(&call, &state.store(), conversation_id)),
        Ok(Some(question)) => {
            let allowed = ask(app, &question, message_id, cancel)?;
            let answer = if allowed {
                core_skills::run(&call, &state.store(), conversation_id)
            } else {
                Err("Cancelled. Nothing was changed.".to_owned())
            };
            (Some(allowed), answer)
        }
    };
    let failed = answer.is_err();
    let result: String = answer.unwrap_or_else(|problem| problem).chars().take(RESULT_CHARS).collect();
    let saved = Saved { call, result: result.clone(), confirmed, failed };
    if let Ok(json) = serde_json::to_string(&saved) {
        let _ = state.store().add_tool_call(message_id, &json);
    }
    let event = ToolResultEvent { message_id: message_id.to_owned(), result: result.clone(), failed };
    let _ = app.emit(EVENT_TOOL_RESULT, event);
    Some(result)
}

fn ask(
    app: &AppHandle,
    question: &core_skills::Question,
    message_id: &str,
    cancel: &CancelToken,
) -> Option<bool> {
    let state = app.state::<AppState>();
    let (answer, answered) = mpsc::channel();
    // Unique, because a reply only asks one question at a time and answers are used up.
    let call_id = format!("{message_id}-{:?}", std::time::Instant::now());
    *lock(&state.question) = Some((call_id.clone(), answer));
    let _ = app.emit(
        EVENT_CONFIRM,
        ConfirmEvent {
            message_id: message_id.to_owned(),
            call_id,
            title: question.title.into(),
            heading: question.heading.clone(),
            body: question.body.clone(),
            yes: question.yes.into(),
            no: question.no.into(),
        },
    );
    loop {
        match answered.recv_timeout(Duration::from_millis(200)) {
            Ok(allowed) => return Some(allowed),
            Err(RecvTimeoutError::Timeout) if !cancel.is_cancelled() => {}
            Err(_) => {
                *lock(&state.question) = None;
                return None;
            }
        }
    }
}

/// Checks what the user typed. The editor enforces the same limits.
pub fn checked(fields: api::AgentFields) -> Result<AgentFields, AppError> {
    let fields = api::AgentFields { name: fields.name.trim().to_owned(), ..fields };
    let problem = if fields.name.is_empty() {
        "Give the agent a name."
    } else if fields.name.chars().count() > NAME_CHARS {
        "The name is too long."
    } else if fields.instructions.chars().count() > INSTRUCTION_CHARS {
        "The instructions are too long."
    } else if fields.skills.len() > MAX_SKILLS {
        "An agent can have up to 5 skills."
    } else {
        return Ok(from_api(fields));
    };
    Err(AppError::new(ErrorCode::Internal, problem))
}

pub fn checked_skill(f: api::SkillFields) -> Result<SkillFields, AppError> {
    let name = f.name.trim().to_owned();
    let problem = if name.is_empty() {
        "Give the skill a name."
    } else if name.chars().count() > NAME_CHARS {
        "The name is too long."
    } else if f.description.chars().count() > DESCRIPTION_CHARS {
        "The description is too long."
    } else if f.instructions.chars().count() > INSTRUCTION_CHARS {
        "The instructions are too long."
    } else if f.starters.len() > MAX_STARTERS {
        "A skill can have up to 4 starter prompts."
    } else {
        return Ok(skill_from_api(api::SkillFields { name, ..f }));
    };
    Err(AppError::new(ErrorCode::Internal, problem))
}

pub fn skill_from_api(f: api::SkillFields) -> SkillFields {
    SkillFields {
        name: f.name,
        description: f.description.trim().to_owned(),
        instructions: f.instructions,
        tools: f.tools,
        preferred_model: f.preferred_model,
        starters: f.starters.into_iter().filter(|s| !s.trim().is_empty()).collect(),
    }
}

pub fn skill_to_api(f: SkillFields) -> api::SkillFields {
    api::SkillFields {
        name: f.name,
        description: f.description,
        instructions: f.instructions,
        tools: f.tools,
        preferred_model: f.preferred_model,
        starters: f.starters,
    }
}

pub fn from_api(f: api::AgentFields) -> AgentFields {
    AgentFields {
        name: f.name,
        icon: f.icon,
        instructions: f.instructions,
        model_id: f.model_id,
        skills: f.skills,
        extra_tools: f.extra_tools,
    }
}

pub fn to_api(f: AgentFields) -> api::AgentFields {
    api::AgentFields {
        name: f.name,
        icon: f.icon,
        instructions: f.instructions,
        model_id: f.model_id,
        skills: f.skills,
        extra_tools: f.extra_tools,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_saved_call_reads_back_for_the_model_and_the_screen() {
        let call = ToolCall { name: "calculator".into(), args: json!({ "expression": "300 / 4 * 6" }) };
        let saved =
            serde_json::to_string(&Saved { call, result: "450".into(), confirmed: None, failed: false })
                .unwrap();
        let (for_model, result) = for_model(&saved).unwrap();
        assert_eq!(for_model, r#"{"name":"calculator","arguments":{"expression":"300 / 4 * 6"}}"#);
        assert_eq!(result, "450");
        let shown = shown(&saved).unwrap();
        assert_eq!((shown.name.as_str(), shown.input.as_str()), ("Calculator", "300 / 4 * 6"));
    }

    #[test]
    fn agents_outside_the_limits_are_refused() {
        let named = |name: &str| api::AgentFields { name: name.into(), ..Default::default() };
        assert_eq!(checked(named("  Meal planner ")).unwrap().name, "Meal planner");
        assert!(checked(named("  ")).is_err());
        assert!(checked(named(&"é".repeat(40))).is_ok());
        assert!(checked(named(&"é".repeat(41))).is_err());
        let instructions = "x".repeat(INSTRUCTION_CHARS + 1);
        assert!(checked(api::AgentFields { instructions, ..named("A") }).is_err());
        let skills = vec![String::new(); 6];
        assert!(checked(api::AgentFields { skills, ..named("A") }).is_err());
    }

    #[test]
    fn skills_outside_the_limits_are_refused() {
        let named = |name: &str| api::SkillFields { name: name.into(), ..Default::default() };
        let starters = vec!["Hi".into(), " ".into()];
        let skill = checked_skill(api::SkillFields { starters, ..named(" Sums ") }).unwrap();
        assert_eq!((skill.name.as_str(), skill.starters), ("Sums", vec!["Hi".to_owned()]));
        for bad in [
            named(" "),
            named(&"x".repeat(NAME_CHARS + 1)),
            api::SkillFields { description: "x".repeat(DESCRIPTION_CHARS + 1), ..named("A") },
            api::SkillFields { instructions: "x".repeat(INSTRUCTION_CHARS + 1), ..named("A") },
            api::SkillFields { starters: vec!["Hi".into(); MAX_STARTERS + 1], ..named("A") },
        ] {
            assert!(checked_skill(bad).is_err());
        }
    }

    #[test]
    fn every_built_in_tool_has_a_name_for_the_screen() {
        let all = AgentFields {
            extra_tools: core_skills::KITS.iter().map(|k| k.id.to_owned()).collect(),
            ..AgentFields::default()
        };
        for tool in core_skills::tools(&all, &[]) {
            let shown = describe(&ToolCall { name: tool.name.into(), args: json!({}) });
            assert!(core_skills::KITS.iter().any(|k| k.id == shown.tool), "{}", tool.name);
            assert_ne!(shown.name, tool.name);
        }
        let args = json!({ "value": 10, "from": "km", "to": "miles" });
        let mut input = describe(&ToolCall { name: "unit_convert".into(), args }).input;
        input.retain(|c| c != ' ');
        let mut lines = input.lines().collect::<Vec<_>>();
        lines.sort();
        assert_eq!(lines, ["from:km", "to:miles", "value:10"]);
    }
}
