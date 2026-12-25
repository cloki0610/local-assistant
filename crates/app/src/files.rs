//! Files the user keeps: exported chats, and skills to share.

use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use api::{AppError, ErrorCode, ExportFormat};
use core_export::{Chat, Entry, Format, Who};
use core_store::{Role, SkillFields};
use serde::{Deserialize, Serialize};
use tauri::Manager;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_fs::{FsExt, OpenOptions};

use crate::AppHandle;
use crate::agents;
use crate::state::{AppState, store_error};

/// Marks a skill file as ours, so any other JSON is refused.
const SKILL_FILE: &str = "local-assistant-skill";
/// Far more than any skill needs.
const MAX_SKILL_BYTES: usize = 100_000;

/// Returns the name of the saved file, or `None` if the user changed their mind.
pub fn export(app: &AppHandle, ids: &[String], format: ExportFormat) -> Result<Option<String>, AppError> {
    let chats = read_chats(&app.state::<AppState>(), ids)?;
    let format = match format {
        ExportFormat::Markdown => Format::Markdown,
        ExportFormat::Pdf => Format::Pdf,
        ExportFormat::Excel => Format::Excel,
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let bytes = core_export::export(&chats, format, now).map_err(cant_save)?;
    save(app, &core_export::file_name(&chats, format, now), &bytes)
}

fn read_chats(state: &AppState, ids: &[String]) -> Result<Vec<Chat>, AppError> {
    let catalog = state.catalog();
    let store = state.store();
    let titles = store.conversations().map_err(store_error)?;
    let mut chats = Vec::new();
    for id in ids {
        let Some(c) = titles.iter().find(|c| c.id == *id) else { continue };
        let entries = store
            .messages(id)
            .map_err(store_error)?
            .into_iter()
            .filter_map(|m| {
                let name = |id: String| catalog.get(&id).map_or(id, |m| m.name.clone());
                let (who, text) = match m.role {
                    Role::User => (Who::User, m.content),
                    Role::Assistant => (Who::Assistant, m.content),
                    Role::Tool => {
                        let tool = agents::shown(m.tool_call.as_deref()?)?;
                        (Who::Tool { name: tool.name, input: tool.input }, tool.result.unwrap_or_default())
                    }
                };
                Some(Entry { who, at: m.created_at, text, model: m.model_id.map(name), tokens: m.tokens })
            })
            .collect();
        chats.push(Chat { title: c.title.clone(), entries });
    }
    Ok(chats)
}

#[derive(Serialize, Deserialize)]
struct SkillFile {
    format: String,
    version: u32,
    name: String,
    #[serde(default)]
    description: String,
    instructions: String,
    #[serde(default)]
    tools: Vec<String>,
    #[serde(default)]
    starters: Vec<String>,
}

pub fn share_skill(app: &AppHandle, skill: SkillFields) -> Result<Option<String>, AppError> {
    let safe: String = skill.name.chars().filter(|c| c.is_alphanumeric() || " -".contains(*c)).collect();
    let name = if safe.trim().is_empty() { "skill" } else { safe.trim() };
    save(app, &format!("{name}.skill.json"), to_file(skill).as_bytes())
}

/// Lets the user pick a skill file, and reads it.
pub fn open_skill(app: &AppHandle) -> Result<Option<SkillFields>, AppError> {
    let bytes = match test_folder() {
        Some(folder) => std::fs::read(folder.join("open.skill.json")),
        None => {
            // No filter: Android can't tell that .skill.json is JSON, and would grey it out.
            let Some(file) = app.dialog().file().blocking_pick_file() else { return Ok(None) };
            app.fs().read(file)
        }
    };
    let text = bytes.ok().filter(|b| b.len() <= MAX_SKILL_BYTES).and_then(|b| String::from_utf8(b).ok());
    text.and_then(|t| from_file(&t))
        .map(Some)
        .ok_or_else(|| AppError::new(ErrorCode::Internal, "This isn’t a skill file."))
}

fn to_file(s: SkillFields) -> String {
    let file = SkillFile {
        format: SKILL_FILE.into(),
        version: 1,
        name: s.name,
        description: s.description,
        instructions: s.instructions,
        tools: s.tools,
        starters: s.starters,
    };
    serde_json::to_string_pretty(&file).expect("plain data is always valid JSON")
}

fn from_file(json: &str) -> Option<SkillFields> {
    let file: SkillFile = serde_json::from_str(json).ok().filter(|f: &SkillFile| f.format == SKILL_FILE)?;
    // Tools from a newer version of the app are left out.
    let known = |t: &String| core_skills::KITS.iter().any(|k| k.id == t);
    let fields = api::SkillFields {
        name: file.name,
        description: file.description,
        instructions: file.instructions,
        tools: file.tools.into_iter().filter(known).collect(),
        preferred_model: None,
        starters: file.starters,
    };
    agents::checked_skill(fields).ok()
}

/// Asks where to put the file, except on an iPhone, which has a folder for it and a share sheet.
fn save(app: &AppHandle, name: &str, bytes: &[u8]) -> Result<Option<String>, AppError> {
    if let Some(folder) = test_folder() {
        std::fs::write(folder.join(name), bytes).map_err(cant_save)?;
        return Ok(Some(name.to_owned()));
    }
    #[cfg(target_os = "ios")]
    {
        let path = app.path().document_dir().map_err(cant_save)?.join(name);
        std::fs::write(&path, bytes).map_err(cant_save)?;
        let _ = app.run_on_main_thread(move || platform::share(&path));
        Ok(Some(name.to_owned()))
    }
    #[cfg(not(target_os = "ios"))]
    {
        let Some(target) = app.dialog().file().set_file_name(name).blocking_save_file() else {
            return Ok(None);
        };
        // Android gives an address that only the system can open, not a path.
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        let mut file = app.fs().open(target, options).map_err(cant_save)?;
        file.write_all(bytes).and_then(|()| file.flush()).map_err(cant_save)?;
        Ok(Some(name.to_owned()))
    }
}

fn cant_save(e: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::Export, format!("Couldn’t save the file. {e}"))
}

fn test_folder() -> Option<PathBuf> {
    if cfg!(feature = "testing") { std::env::var_os("FILES").map(PathBuf::from) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TALKER, TestApp};

    #[test]
    fn a_chat_is_exported_with_its_tools_and_model_names() {
        let app = TestApp::new(&[TALKER]);
        let state = app.app_state();
        let id = {
            let mut store = state.store();
            let id = store.create_conversation("6 times 7?", TALKER, Default::default()).unwrap();
            let (_, reply) = store.begin_turn(&id, "6 times 7?", TALKER).unwrap();
            let call =
                r#"{"name":"calculator","arguments":{"expression":"6 * 7"},"result":"42","confirmed":null}"#;
            store.add_tool_call(&reply, call).unwrap();
            store.finish_reply(&reply, "It is 42.", 4, false).unwrap();
            id
        };
        let chats = read_chats(state, &[id, "deleted".into()]).unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].title, "6 times 7?");
        let texts = chats[0].entries.iter().map(|e| e.text.as_str()).collect::<Vec<_>>();
        assert_eq!(texts, ["6 times 7?", "42", "It is 42."]);
        assert_eq!(chats[0].entries[1].who, Who::Tool { name: "Calculator".into(), input: "6 * 7".into() });
        assert_eq!(chats[0].entries[2].model.as_deref(), Some("The talker model"));
    }

    #[test]
    fn a_shared_skill_reads_back_and_other_files_are_refused() {
        let skill = SkillFields {
            name: "Recipe scaler".into(),
            description: "Resizes recipes".into(),
            instructions: "Scale it.".into(),
            tools: vec!["calculator".into()],
            preferred_model: None,
            starters: vec!["Scale this".into()],
        };
        let json = to_file(skill.clone());
        assert_eq!(from_file(&json), Some(skill));
        let newer = json.replace("\"calculator\"", "\"teleport\", \"notes\"");
        assert_eq!(from_file(&newer).unwrap().tools, ["notes"]);
        assert_eq!(from_file(&json.replace(SKILL_FILE, "other")), None);
        assert_eq!(from_file("{}"), None);
        assert_eq!(from_file(&json.replace("Scale it.", &"x".repeat(4001))), None);
    }
}
