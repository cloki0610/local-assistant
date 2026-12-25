use api::{
    Agent, AgentFields, AppError, CatalogItem, ConversationSummary, EngineState, ExportFormat, Message, Note,
    Repo, RepoFile, Role, SendReceipt, Settings, Skill, SkillFields, Theme, Tool, ToolCalling,
};
use tauri::State;
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_opener::OpenerExt;

use crate::AppHandle;
use crate::state::{AppState, lock, store_error};
use crate::{agents, chat, downloads, files, hub, models, settings};

/// Where reports about replies go. Empty until there is an address for the published app.
const REPORT_ADDRESS: &str = "";
/// Mail apps refuse very long addresses.
const REPORT_CHARS: usize = 1500;

type Result<T> = std::result::Result<T, AppError>;

#[tauri::command(async)]
pub fn catalog_list(state: State<AppState>) -> Result<api::Catalog> {
    let installed = state.store().installed_models().map_err(store_error)?;
    let ram_bytes = core_models::advertised_ram(platform::total_memory());
    let models = state
        .catalog()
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
                fit: hub::fit(m.size_bytes, ram_bytes),
                ram_percent: (core_models::ram_share(m.size_bytes, ram_bytes) * 100.0).min(100.0) as f32,
                installed: here.is_some(),
                active: here.is_some_and(|i| i.active),
                tool_calling: match m.tool_calling {
                    core_models::ToolCalling::Native => ToolCalling::Native,
                    core_models::ToolCalling::Basic => ToolCalling::Basic,
                    core_models::ToolCalling::None => ToolCalling::None,
                },
                found: m.found,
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

/// Returns the freed bytes.
#[tauri::command(async)]
pub fn model_delete(app: AppHandle, model_id: String) -> Result<u64> {
    models::delete(&app, &model_id)
}

/// Deletes a damaged file and downloads it again.
#[tauri::command(async)]
pub fn model_replace(app: AppHandle, model_id: String) -> Result<()> {
    models::replace(&app, &model_id)
}

#[tauri::command(async)]
pub fn hf_search(query: String) -> Result<Vec<Repo>> {
    hub::search(&query)
}

#[tauri::command(async)]
pub fn hf_files(repo: String) -> Result<Vec<RepoFile>> {
    hub::files(&repo)
}

/// Returns the new model's id.
#[tauri::command(async)]
pub fn hf_download(app: AppHandle, repo: String, file: String) -> Result<String> {
    hub::download(&app, &repo, &file)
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
pub fn agents_list(state: State<AppState>) -> Result<Vec<Agent>> {
    let list = state.store().agents().map_err(store_error)?;
    Ok(list.into_iter().map(|a| Agent { id: a.id, fields: agents::to_api(a.fields) }).collect())
}

/// Returns the new agent's id.
#[tauri::command(async)]
pub fn agent_create(state: State<AppState>, fields: AgentFields) -> Result<String> {
    let fields = agents::checked(fields)?;
    state.store().create_agent(&fields).map_err(store_error)
}

#[tauri::command(async)]
pub fn agent_update(state: State<AppState>, agent: Agent) -> Result<()> {
    let agent = core_store::Agent { id: agent.id, fields: agents::checked(agent.fields)? };
    state.store().update_agent(&agent).map_err(store_error)
}

#[tauri::command(async)]
pub fn agent_delete(state: State<AppState>, agent_id: String) -> Result<()> {
    state.store().delete_agent(&agent_id).map_err(store_error)
}

/// How much of what the model can keep in mind the agent would fill.
#[tauri::command(async)]
pub fn agent_prompt_percent(state: State<AppState>, fields: AgentFields) -> Result<u32> {
    agents::prompt_percent(&state, agents::from_api(fields))
}

#[tauri::command(async)]
pub fn skills_list(state: State<AppState>) -> Result<Vec<Skill>> {
    let list = state.store().skills().map_err(store_error)?;
    Ok(list.into_iter().map(|s| Skill { id: s.id, fields: agents::skill_to_api(s.fields) }).collect())
}

/// Returns the new skill's id.
#[tauri::command(async)]
pub fn skill_create(state: State<AppState>, fields: SkillFields) -> Result<String> {
    let fields = agents::checked_skill(fields)?;
    state.store().create_skill(&fields).map_err(store_error)
}

#[tauri::command(async)]
pub fn skill_update(state: State<AppState>, skill: Skill) -> Result<()> {
    let skill = core_store::Skill { id: skill.id, fields: agents::checked_skill(skill.fields)? };
    state.store().update_skill(&skill).map_err(store_error)
}

#[tauri::command(async)]
pub fn skill_delete(state: State<AppState>, skill_id: String) -> Result<()> {
    state.store().delete_skill(&skill_id).map_err(store_error)
}

/// Returns the saved file's name, or nothing if the user changed their mind.
#[tauri::command(async)]
pub fn skill_export(app: AppHandle, state: State<AppState>, skill_id: String) -> Result<Option<String>> {
    let skills = state.store().skills().map_err(store_error)?;
    match skills.into_iter().find(|s| s.id == skill_id) {
        Some(skill) => files::share_skill(&app, skill.fields),
        None => Ok(None),
    }
}

/// Returns the new skill's id, or nothing if the user changed their mind.
#[tauri::command(async)]
pub fn skill_import(app: AppHandle, state: State<AppState>) -> Result<Option<String>> {
    let Some(fields) = files::open_skill(&app)? else { return Ok(None) };
    state.store().create_skill(&fields).map(Some).map_err(store_error)
}

/// The reply arrives through events with [`api::TRYOUT`] as the message id.
#[tauri::command(async)]
pub fn skill_try(app: AppHandle, fields: SkillFields, text: String) -> Result<()> {
    chat::try_skill(&app, agents::skill_from_api(fields), &text)
}

#[tauri::command(async)]
pub fn notes_list(state: State<AppState>) -> Result<Vec<Note>> {
    let notes = state.store().find_notes("").map_err(store_error)?;
    Ok(notes
        .into_iter()
        .map(|n| Note { id: n.id, title: n.title, body: n.body, created_at: n.created_at })
        .collect())
}

#[tauri::command(async)]
pub fn note_delete(state: State<AppState>, note_id: String) -> Result<()> {
    state.store().delete_note(&note_id).map_err(store_error)
}

#[tauri::command(async)]
pub fn settings_get(state: State<AppState>) -> Result<Settings> {
    settings::get(&state)
}

#[tauri::command(async)]
pub fn settings_set(state: State<AppState>, settings: Settings) -> Result<()> {
    settings::set(&state, &settings)
}

#[tauri::command]
pub fn tools_list() -> Vec<Tool> {
    core_skills::KITS
        .iter()
        .map(|k| Tool { id: k.id.into(), name: k.name.into(), about: k.about.into() })
        .collect()
}

/// The user's answer to a confirm request. An answer to an old one is ignored.
#[tauri::command]
pub fn tool_confirm(state: State<AppState>, call_id: String, allow: bool) {
    let mut question = lock(&state.question);
    if let Some((_, answer)) = question.take_if(|(id, _)| *id == call_id) {
        let _ = answer.send(allow);
    }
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
            agent_id: c.agent_id,
            skill_id: c.skill_id,
        })
        .collect())
}

#[tauri::command(async)]
pub fn conversation_rename(state: State<AppState>, conversation_id: String, title: String) -> Result<()> {
    let title = title.trim();
    if title.is_empty() {
        return Ok(());
    }
    state.store().rename_conversation(&conversation_id, title).map_err(store_error)
}

#[tauri::command(async)]
pub fn conversation_delete(state: State<AppState>, conversation_id: String) -> Result<()> {
    state.store().delete_conversation(&conversation_id).map_err(store_error)
}

/// Follows another skill, or none, from the next message on.
#[tauri::command(async)]
pub fn conversation_set_skill(
    state: State<AppState>,
    conversation_id: String,
    skill_id: Option<String>,
) -> Result<()> {
    state.store().set_conversation_skill(&conversation_id, skill_id.as_deref()).map_err(store_error)
}

/// Returns the saved file's name, or nothing if the user changed their mind.
#[tauri::command(async)]
pub fn export(app: AppHandle, conversation_ids: Vec<String>, format: ExportFormat) -> Result<Option<String>> {
    files::export(&app, &conversation_ids, format)
}

#[tauri::command(async)]
pub fn copy(app: AppHandle, text: String) -> Result<()> {
    app.clipboard().write_text(text).map_err(|e| AppError::new(api::ErrorCode::Internal, e.to_string()))
}

/// Opens an email with a reply in it. Nothing is sent unless the user presses Send there.
#[tauri::command(async)]
pub fn report_reply(app: AppHandle, text: String) -> Result<()> {
    let text: String = text.chars().take(REPORT_CHARS).collect();
    let body = format!("What is wrong with this reply?\n\n\n---\n{text}");
    let url = format!(
        "mailto:{REPORT_ADDRESS}?subject={}&body={}",
        hub::encode("Report a reply"),
        hub::encode(&body)
    );
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|_| AppError::new(api::ErrorCode::Internal, "Couldn’t open an email app."))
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
                core_store::Role::Tool => Role::Tool,
            },
            content: m.content,
            stopped: m.stopped,
            created_at: m.created_at,
            tool: m.tool_call.as_deref().and_then(agents::shown),
        })
        .collect())
}

/// Starts a new conversation when `conversation_id` is empty, with the agent or skill if given.
#[tauri::command(async)]
pub fn chat_send(
    app: AppHandle,
    conversation_id: Option<String>,
    agent_id: Option<String>,
    skill_id: Option<String>,
    text: String,
) -> Result<SendReceipt> {
    chat::send(&app, conversation_id, agent_id, skill_id, &text)
}

#[tauri::command(async)]
pub fn chat_regenerate(app: AppHandle, conversation_id: String) -> Result<SendReceipt> {
    chat::regenerate(&app, conversation_id)
}

/// Tells the core whether the app is on screen.
#[tauri::command(async)]
pub fn app_visible(app: AppHandle, visible: bool) {
    models::visible(&app, visible);
}

/// Goes to the home screen and keeps the app running.
#[tauri::command(async)]
pub fn app_hide() {
    platform::go_home();
}

/// Fits the parts of the screen that the page doesn't draw to the theme. The
/// result is whether the page should be dark, where it can't tell by itself.
#[tauri::command(async)]
#[cfg_attr(desktop, expect(unused_variables, reason = "only phones have such parts"))]
pub fn theme_apply(window: tauri::WebviewWindow<crate::Runtime>, theme: Theme) -> Option<bool> {
    let chosen = match theme {
        Theme::System => None,
        Theme::Light => Some(false),
        Theme::Dark => Some(true),
    };
    #[cfg(target_os = "android")]
    {
        let dark = chosen.unwrap_or_else(platform::dark);
        let _ = window.with_webview(move |view| {
            view.jni_handle().exec(move |env, activity, _| platform::color_bars(env, activity, dark));
        });
        return Some(dark);
    }
    #[cfg(target_os = "ios")]
    let _ = window.run_on_main_thread(move || platform::force_dark(chosen));
    #[cfg(not(target_os = "android"))]
    None
}

#[tauri::command]
pub fn chat_stop(state: State<AppState>) {
    if let Some(cancel) = &*lock(&state.generating) {
        cancel.cancel();
    }
}

#[cfg(test)]
mod tests {
    use tauri::Manager;

    use super::*;
    use crate::testing::{HUGE, PLAIN, TALKER, TestApp};

    #[test]
    fn the_model_list_shows_what_is_here_and_what_fits() {
        let app = TestApp::new(&[PLAIN, TALKER]);
        let list = catalog_list(app.state()).unwrap();
        let get = |id: &str| list.models.iter().find(|m| m.id == id).unwrap();
        assert!(get(PLAIN).installed && get(PLAIN).active);
        assert!(get(TALKER).installed && !get(TALKER).active);
        assert_eq!(
            (get(PLAIN).tool_calling, get(TALKER).tool_calling),
            (ToolCalling::None, ToolCalling::Native)
        );
        assert_eq!((get(HUGE).fit, get(HUGE).ram_percent), (api::Fit::TooLarge, 100.0));
        assert!(!get(HUGE).installed);
    }

    #[test]
    fn agents_are_made_changed_and_deleted() {
        let app = TestApp::new(&[]);
        let fields = AgentFields { name: " Cook ".into(), icon: "🍳".into(), ..Default::default() };
        let id = agent_create(app.state(), fields).unwrap();
        let mut agent = agents_list(app.state()).unwrap().into_iter().find(|a| a.id == id).unwrap();
        assert_eq!(agent.fields.name, "Cook");
        agent.fields.instructions = "Suggest dinners.".into();
        agent_update(app.state(), agent.clone()).unwrap();
        assert!(agents_list(app.state()).unwrap().contains(&agent));
        agent.fields.name.clear();
        assert!(agent_update(app.state(), agent).is_err());
        agent_delete(app.state(), id.clone()).unwrap();
        assert!(agents_list(app.state()).unwrap().iter().all(|a| a.id != id));
    }

    #[test]
    fn skills_are_made_changed_and_deleted() {
        let app = TestApp::new(&[]);
        let starters = vec!["Go".into(), " ".into()];
        let fields = SkillFields { name: "Rhymes".into(), starters, ..Default::default() };
        let id = skill_create(app.state(), fields).unwrap();
        let mut skill = skills_list(app.state()).unwrap().into_iter().find(|s| s.id == id).unwrap();
        assert_eq!(skill.fields.starters, ["Go"], "empty ones are left out");
        skill.fields.tools = vec!["calculator".into()];
        skill_update(app.state(), skill.clone()).unwrap();
        assert!(skills_list(app.state()).unwrap().contains(&skill));
        assert!(skill_create(app.state(), SkillFields::default()).is_err());
        skill_delete(app.state(), id.clone()).unwrap();
        assert!(skills_list(app.state()).unwrap().iter().all(|s| s.id != id));
    }

    #[test]
    fn an_agents_instructions_fill_part_of_the_models_memory() {
        let app = TestApp::new(&[PLAIN]);
        let percent = |instructions: String| {
            let fields = AgentFields { name: "A".into(), instructions, ..Default::default() };
            agent_prompt_percent(app.state(), fields).unwrap()
        };
        assert!(percent("x".repeat(4000)) > percent("Be kind.".into()));
    }

    #[test]
    fn a_chat_can_be_renamed_read_and_deleted() {
        let app = TestApp::new(&[PLAIN]);
        let id = {
            let mut store = app.app_state().store();
            let id = store.create_conversation("Hi", PLAIN, Default::default()).unwrap();
            let (_, reply) = store.begin_turn(&id, "Hi", PLAIN).unwrap();
            store.add_tool_call(&reply, r#"{"name":"date_time","arguments":{},"result":"Friday"}"#).unwrap();
            store.finish_reply(&reply, "Hello!", 2, false).unwrap();
            id
        };
        conversation_rename(app.state(), id.clone(), "  Greetings ".into()).unwrap();
        conversation_rename(app.state(), id.clone(), " ".into()).unwrap();
        let list = conversations_list(app.state()).unwrap();
        assert_eq!((list[0].title.as_str(), list[0].last_message.as_str()), ("Greetings", "Hello!"));

        let messages = messages_list(app.state(), id.clone()).unwrap();
        let roles = messages.iter().map(|m| m.role).collect::<Vec<_>>();
        assert_eq!(roles, [Role::User, Role::Tool, Role::Assistant]);
        let tool = messages[1].tool.as_ref().unwrap();
        assert_eq!((tool.name.as_str(), tool.result.as_deref()), ("Date and time", Some("Friday")));

        let skill = skills_list(app.state()).unwrap().remove(0).id;
        conversation_set_skill(app.state(), id.clone(), Some(skill.clone())).unwrap();
        assert_eq!(conversations_list(app.state()).unwrap()[0].skill_id, Some(skill));
        conversation_delete(app.state(), id).unwrap();
        assert!(conversations_list(app.state()).unwrap().is_empty());
    }

    #[test]
    fn notes_are_listed_and_deleted() {
        let app = TestApp::new(&[]);
        app.app_state().store().save_note("Milk", "Two liters").unwrap();
        let notes = notes_list(app.state()).unwrap();
        assert_eq!((notes[0].title.as_str(), notes[0].body.as_str()), ("Milk", "Two liters"));
        note_delete(app.state(), notes[0].id.clone()).unwrap();
        assert!(notes_list(app.state()).unwrap().is_empty());
    }

    #[test]
    fn every_tool_has_a_name_and_a_description() {
        let tools = tools_list();
        assert_eq!(tools.len(), 5);
        assert!(tools.iter().all(|t| !t.name.is_empty() && !t.about.is_empty()));
    }
}
