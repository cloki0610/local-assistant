use api::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use std::cell::Cell;
use std::time::Duration;
use wasm_bindgen::prelude::*;

use crate::agents::{AgentEditor, Agents, NeedsModel};
use crate::chat::Chat;
use crate::download::DownloadScreen;
use crate::export::ExportSheet;
use crate::ipc;
use crate::models::{Browse, Models, NewModel};
use crate::settings::{About, Licenses, SettingsScreen};
use crate::setup::{Picker, Welcome};
use crate::skills::{Notes, SkillEditor, Skills};

/// Placeholder until the app has a name.
pub const APP_NAME: &str = "Local Assistant";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Starting,
    Welcome,
    Picker,
    Download,
    Chat,
    Agents,
    AgentEditor,
    Models,
    Browse,
    Skills,
    SkillEditor,
    Notes,
    Settings,
    About,
    Licenses,
}

/// The reply being written. It keeps going if the user opens another chat.
#[derive(Clone, Default, PartialEq)]
pub struct Reply {
    /// Unknown until the core has answered `chat_send`. Text can arrive before that.
    pub message_id: Option<String>,
    pub conversation_id: Option<String>,
    pub text: String,
    pub tools: Vec<ToolUse>,
    /// Set while a tool waits for the user.
    pub question: Option<ConfirmEvent>,
    /// Only for a skill being tried out: a finished reply in a chat comes from the store.
    pub done: bool,
}

/// The agent or skill open in the editor.
#[derive(Clone)]
pub struct Editing<T> {
    /// `None` for a new one.
    pub id: Option<String>,
    pub fields: T,
}

#[derive(Clone, Copy)]
pub struct Model {
    pub screen: RwSignal<Screen>,
    /// The screens to go back to.
    trail: RwSignal<Vec<Screen>>,
    pub drawer: RwSignal<bool>,
    /// How to close each open dialog, the top one last.
    pub dialogs: RwSignal<Vec<Callback<()>>>,
    pub catalog: RwSignal<Option<Catalog>>,
    /// Unfinished downloads.
    pub downloads: RwSignal<Vec<Download>>,
    /// The model the download screen is about.
    pub fetching: RwSignal<String>,
    /// A model that just arrived while another one is in use.
    pub arrived: RwSignal<Option<String>>,
    /// The model that is being loaded to be used from now on.
    pub switching: RwSignal<Option<String>>,
    pub engine: RwSignal<EngineState>,
    pub conversations: RwSignal<Vec<ConversationSummary>>,
    /// The open conversation, or `None` for a new one that has no message yet.
    pub open: RwSignal<Option<String>>,
    /// The agent of the open conversation.
    pub agent: RwSignal<Option<String>>,
    /// The skill of the open conversation.
    pub skill: RwSignal<Option<String>>,
    pub agents: RwSignal<Vec<Agent>>,
    pub skills: RwSignal<Vec<Skill>>,
    pub tools: RwSignal<Vec<Tool>>,
    pub notes: RwSignal<Vec<Note>>,
    pub editing: RwSignal<Option<Editing<AgentFields>>>,
    pub editing_skill: RwSignal<Option<Editing<SkillFields>>>,
    /// The agent the user wants to chat with, but whose model isn't here.
    pub needs_model: RwSignal<Option<Agent>>,
    pub messages: RwSignal<Vec<Message>>,
    pub reply: RwSignal<Option<Reply>>,
    /// The answer of a skill being tried out in the editor.
    pub tryout: RwSignal<Option<Reply>>,
    /// The message being typed.
    pub draft: RwSignal<String>,
    pub settings: RwSignal<Option<Settings>>,
    /// The conversations to export, while the user chooses a format.
    pub exporting: RwSignal<Option<Vec<String>>>,
    last_export: RwSignal<Vec<String>>,
    pub error: RwSignal<Option<AppError>>,
    /// Said briefly at the bottom of the screen, such as "Copied".
    pub toast: RwSignal<Option<String>>,
}

impl Model {
    fn new() -> Self {
        Self {
            screen: RwSignal::new(Screen::Starting),
            trail: RwSignal::new(Vec::new()),
            drawer: RwSignal::new(false),
            dialogs: RwSignal::new(Vec::new()),
            catalog: RwSignal::new(None),
            downloads: RwSignal::new(Vec::new()),
            fetching: RwSignal::new(String::new()),
            arrived: RwSignal::new(None),
            switching: RwSignal::new(None),
            engine: RwSignal::new(EngineState { status: EngineStatus::Unloaded, error: None }),
            conversations: RwSignal::new(Vec::new()),
            open: RwSignal::new(None),
            agent: RwSignal::new(None),
            skill: RwSignal::new(None),
            agents: RwSignal::new(Vec::new()),
            skills: RwSignal::new(Vec::new()),
            tools: RwSignal::new(Vec::new()),
            notes: RwSignal::new(Vec::new()),
            editing: RwSignal::new(None),
            editing_skill: RwSignal::new(None),
            needs_model: RwSignal::new(None),
            messages: RwSignal::new(Vec::new()),
            reply: RwSignal::new(None),
            tryout: RwSignal::new(None),
            draft: RwSignal::new(String::new()),
            settings: RwSignal::new(None),
            exporting: RwSignal::new(None),
            last_export: RwSignal::new(Vec::new()),
            error: RwSignal::new(None),
            toast: RwSignal::new(None),
        }
    }

    // Getting around

    pub fn go(self, screen: Screen) {
        self.error.set(None);
        self.drawer.set(false);
        self.trail.update(|t| t.push(self.screen.get_untracked()));
        self.screen.set(screen);
    }

    pub fn back(self) {
        self.error.set(None);
        match self.trail.try_update(Vec::pop).flatten() {
            Some(screen) => self.screen.set(screen),
            None => self.home(),
        }
    }

    /// The chat, or the welcome page if there is no model to chat with and none on its way.
    pub fn home(self) {
        self.error.set(None);
        self.trail.set(Vec::new());
        let ready = self.any_installed() || self.downloads.with_untracked(|d| !d.is_empty());
        self.screen.set(if ready { Screen::Chat } else { Screen::Welcome });
    }

    /// Android's back button closes what is on top. With nothing left to
    /// close, the app moves to the background, where a reply can go on.
    fn on_back_button(self) {
        if let Some(close) = self.dialogs.with_untracked(|d| d.last().copied()) {
            close.run(());
        } else if self.drawer.get_untracked() {
            self.drawer.set(false);
        } else if matches!(self.screen.get_untracked(), Screen::Starting | Screen::Welcome | Screen::Chat) {
            self.run("app_hide", json!({}));
        } else {
            self.back();
        }
    }

    pub fn say(self, text: impl Into<String>) {
        let text = Some(text.into());
        self.toast.set(text.clone());
        set_timeout(
            move || {
                if self.toast.get_untracked() == text {
                    self.toast.set(None);
                }
            },
            Duration::from_secs(3),
        );
    }

    // Calling the core

    /// Puts the result in place, or shows what went wrong.
    fn take<T>(self, result: Result<T, AppError>, then: impl FnOnce(T)) {
        match result {
            Ok(value) => then(value),
            Err(e) => self.error.set(Some(e)),
        }
    }

    /// Runs a command whose result shows up elsewhere.
    fn run(self, command: &'static str, args: Value) {
        self.error.set(None);
        spawn_local(async move { self.take(ipc::call::<()>(command, args).await, |()| {}) });
    }

    async fn start(self) {
        ipc::listen(EVENT_ENGINE_STATE, move |s| self.engine.set(s)).await;
        ipc::listen(EVENT_TOKEN, move |t: TokenEvent| {
            self.on_reply(&t.message_id, |r| r.text.push_str(&t.text));
        })
        .await;
        ipc::listen(EVENT_DONE, move |d: DoneEvent| self.on_finished(&d.message_id)).await;
        ipc::listen(EVENT_CHAT_ERROR, move |e: ChatErrorEvent| {
            self.on_finished(&e.message_id);
            self.error.set(Some(e.error));
        })
        .await;
        ipc::listen(EVENT_TOOL_CALL, move |e: ToolCallEvent| {
            self.on_reply(&e.message_id, |r| r.tools.push(e.tool.clone()));
        })
        .await;
        ipc::listen(EVENT_TOOL_RESULT, move |e: ToolResultEvent| {
            self.on_reply(&e.message_id, |r| {
                r.question = None;
                if let Some(tool) = r.tools.last_mut() {
                    tool.result = Some(e.result.clone());
                    tool.failed = e.failed;
                }
            });
        })
        .await;
        ipc::listen(EVENT_CONFIRM, move |e: ConfirmEvent| {
            self.on_reply(&e.message_id, |r| r.question = Some(e.clone()));
        })
        .await;
        ipc::listen(EVENT_DOWNLOAD, move |d| self.on_download(d)).await;
        ipc::listen(EVENT_CATALOG, move |()| spawn_local(self.refresh_catalog())).await;
        // Asked after listening, so a change in between isn't missed.
        self.take(ipc::call("engine_state", json!({})).await, |s| self.engine.set(s));
        self.take(ipc::call("settings_get", json!({})).await, |s| self.settings.set(Some(s)));
        self.take(ipc::call("tools_list", json!({})).await, |t| self.tools.set(t));
        self.refresh_skills().await;
        self.refresh_agents().await;
        self.refresh_conversations().await;
        self.refresh_catalog().await;
        self.take(ipc::call("downloads_list", json!({})).await, |d: Vec<Download>| self.downloads.set(d));
        self.home();
        if !self.any_installed()
            && let Some(id) = self.downloads.with_untracked(|d| Some(d.first()?.model_id.clone()))
        {
            self.show_download(id);
        }
        ipc::on_back_button(move || self.on_back_button()).await;
        let _ = window_event_listener(leptos::ev::visibilitychange, move |_| {
            let visible = !document().hidden();
            spawn_local(async move {
                let _ = ipc::call::<()>("app_visible", json!({ "visible": visible })).await;
            });
        });
    }

    async fn refresh_catalog(self) {
        self.take(ipc::call("catalog_list", json!({})).await, |c| self.catalog.set(Some(c)));
    }

    async fn refresh_conversations(self) {
        self.take(ipc::call("conversations_list", json!({})).await, |c| self.conversations.set(c));
    }

    async fn refresh_agents(self) {
        self.take(ipc::call("agents_list", json!({})).await, |a| self.agents.set(a));
    }

    async fn refresh_skills(self) {
        self.take(ipc::call("skills_list", json!({})).await, |s| self.skills.set(s));
    }

    pub fn load_notes(self) {
        spawn_local(
            async move { self.take(ipc::call("notes_list", json!({})).await, |n| self.notes.set(n)) },
        );
    }

    pub fn delete_note(self, id: String) {
        spawn_local(async move {
            self.take(ipc::call("note_delete", json!({ "noteId": id })).await, |()| {
                self.notes.update(|n| n.retain(|n| n.id != id));
                self.say("Note deleted");
            });
        });
    }

    // Models

    pub fn installed_models(self) -> Vec<CatalogItem> {
        self.catalog.with(|c| c.iter().flat_map(|c| &c.models).filter(|m| m.installed).cloned().collect())
    }

    fn any_installed(self) -> bool {
        untrack(move || !self.installed_models().is_empty())
    }

    pub fn active_model(self) -> Option<CatalogItem> {
        self.catalog.with(|c| c.as_ref()?.models.iter().find(|m| m.active).cloned())
    }

    pub fn catalog_model(self, id: &str) -> Option<CatalogItem> {
        self.catalog.with(|c| c.as_ref()?.models.iter().find(|m| m.id == id).cloned())
    }

    /// The agent of the open conversation.
    pub fn open_agent(self) -> Option<Agent> {
        let id = self.agent.get()?;
        self.agents.with(|list| list.iter().find(|a| a.id == id).cloned())
    }

    /// The skill of the open conversation.
    pub fn open_skill(self) -> Option<Skill> {
        let id = self.skill.get()?;
        self.skills.with(|list| list.iter().find(|s| s.id == id).cloned())
    }

    /// The model that answers in the open conversation: the one its agent or
    /// skill asks for if it is on this phone, and the active one otherwise.
    pub fn answering_model(self) -> Option<CatalogItem> {
        let wanted = match self.open_agent() {
            Some(agent) => agent.fields.model_id,
            None => self.open_skill().and_then(|s| s.fields.preferred_model),
        };
        wanted.and_then(|id| self.catalog_model(&id)).filter(|m| m.installed).or_else(|| self.active_model())
    }

    pub fn use_model(self, id: String) {
        self.error.set(None);
        self.switching.set(Some(id.clone()));
        spawn_local(async move {
            let result = ipc::call("model_set_active", json!({ "modelId": id })).await;
            self.refresh_catalog().await;
            self.switching.set(None);
            self.take(result, |()| {});
        });
    }

    pub fn delete_model(self, id: String) {
        self.error.set(None);
        spawn_local(async move {
            let result = ipc::call::<u64>("model_delete", json!({ "modelId": id })).await;
            self.refresh_catalog().await;
            self.take(result, |freed| self.say(format!("Freed {}", crate::text::gigabytes(freed))));
        });
    }

    /// Deletes the damaged model of the open chat and downloads it again.
    pub fn replace_model(self) {
        self.error.set(None);
        let Some(model) = untrack(move || self.answering_model()) else { return };
        spawn_local(async move {
            let result = ipc::call("model_replace", json!({ "modelId": model.id })).await;
            self.refresh_catalog().await;
            self.take(result, |()| self.show_download(model.id));
        });
    }

    fn on_download(self, d: Download) {
        let shown = self.screen.get_untracked() == Screen::Download
            && self.fetching.with_untracked(|id| *id == d.model_id);
        match d.state {
            DownloadState::Ready => {
                // Only the first model goes into use by itself.
                let first = !self.any_installed();
                spawn_local(async move {
                    self.refresh_catalog().await;
                    self.downloads.update(|list| list.retain(|x| x.model_id != d.model_id));
                    if shown {
                        self.home();
                        if !first {
                            self.go(Screen::Models);
                        }
                    }
                    if !first {
                        self.arrived.set(Some(d.model_id));
                    }
                });
            }
            DownloadState::Cancelled => {
                self.downloads.update(|list| list.retain(|x| x.model_id != d.model_id));
                if shown {
                    self.back();
                }
            }
            _ => self.downloads.update(|list| match list.iter_mut().find(|x| x.model_id == d.model_id) {
                Some(old) => *old = d,
                None => list.push(d),
            }),
        }
    }

    pub fn download(self, id: &str) -> Option<Download> {
        self.downloads.with(|list| list.iter().find(|d| d.model_id == id).cloned())
    }

    pub fn show_download(self, id: String) {
        self.fetching.set(id);
        self.go(Screen::Download);
    }

    pub fn start_download(self, id: String) {
        self.error.set(None);
        spawn_local(async move {
            let result = ipc::call("download_start", json!({ "modelId": id })).await;
            self.take(result, |()| self.show_download(id));
        });
    }

    pub async fn download_found(self, repo: String, file: String) {
        let result = ipc::call("hf_download", json!({ "repo": repo, "file": file })).await;
        self.refresh_catalog().await;
        self.take(result, |id| self.show_download(id));
    }

    /// Runs `download_pause`, `download_resume` or `download_cancel`.
    pub fn change_download(self, command: &'static str) {
        self.run(command, json!({ "modelId": self.fetching.get_untracked() }));
    }

    // Chatting

    fn on_reply(self, message_id: &str, change: impl FnOnce(&mut Reply)) {
        let which = if message_id == TRYOUT { self.tryout } else { self.reply };
        which.update(|reply| {
            if let Some(r) = reply
                && r.message_id.get_or_insert_with(|| message_id.to_owned()) == message_id
            {
                change(r);
            }
        });
    }

    pub fn answer_question(self, call_id: String, allow: bool) {
        for reply in [self.reply, self.tryout] {
            reply.update(|r| {
                if let Some(r) = r {
                    r.question.take_if(|q| q.call_id == call_id);
                }
            });
        }
        self.run("tool_confirm", json!({ "callId": call_id, "allow": allow }));
    }

    fn on_finished(self, message_id: &str) {
        if message_id == TRYOUT {
            self.on_reply(message_id, |r| {
                r.done = true;
                r.question = None;
            });
            return;
        }
        let is_this = |r: &Reply| r.message_id.as_deref().is_none_or(|id| id == message_id);
        if !self.reply.with_untracked(|r| r.as_ref().is_some_and(is_this)) {
            return;
        }
        spawn_local(async move {
            // The saved message takes over from the streamed one in a single
            // step, so the reply never blinks out.
            if let Some(id) = self.open.get_untracked() {
                self.load_messages(&id).await;
            }
            self.reply.set(None);
            self.refresh_conversations().await;
        });
    }

    async fn load_messages(self, id: &str) {
        let result = ipc::call("messages_list", json!({ "conversationId": id })).await;
        // The user may have opened another chat in the meantime.
        if self.open.with_untracked(|open| open.as_deref() == Some(id)) {
            self.take(result, |m| self.messages.set(m));
        }
    }

    pub fn open_conversation(self, id: Option<String>) {
        self.error.set(None);
        self.messages.set(Vec::new());
        let chat = id
            .as_ref()
            .and_then(|id| self.conversations.with_untracked(|c| c.iter().find(|c| c.id == *id).cloned()));
        self.agent.set(chat.as_ref().and_then(|c| c.agent_id.clone()));
        self.skill.set(chat.and_then(|c| c.skill_id));
        self.open.set(id.clone());
        if let Some(id) = id {
            spawn_local(async move { self.load_messages(&id).await });
        }
    }

    pub fn rename_conversation(self, id: String, title: String) {
        spawn_local(async move {
            let args = json!({ "conversationId": id, "title": title });
            self.take(ipc::call("conversation_rename", args).await, |()| {});
            self.refresh_conversations().await;
        });
    }

    pub fn delete_conversation(self, id: String) {
        spawn_local(async move {
            let result = ipc::call("conversation_delete", json!({ "conversationId": id })).await;
            if result.is_ok() && self.open.get_untracked().as_ref() == Some(&id) {
                self.open_conversation(None);
            }
            self.take(result, |()| self.say("Chat deleted"));
            self.refresh_conversations().await;
        });
    }

    /// Follows a skill, or none, from the next message on.
    pub fn choose_skill(self, skill_id: Option<String>) {
        self.agent.set(None);
        self.skill.set(skill_id.clone());
        let Some(id) = self.open.get_untracked() else { return };
        spawn_local(async move {
            let args = json!({ "conversationId": id, "skillId": skill_id });
            self.take(ipc::call("conversation_set_skill", args).await, |()| {});
            self.refresh_conversations().await;
        });
    }

    /// Starts a chat with an agent, or asks first if its model isn't on this phone.
    pub fn chat_with(self, agent: Agent) {
        let model = agent.fields.model_id.as_ref();
        let here = model.is_none_or(|id| self.catalog_model(id).is_some_and(|m| m.installed));
        if here && self.any_installed() {
            self.start_chat_with(agent.id);
        } else {
            self.needs_model.set(Some(agent));
        }
    }

    pub fn start_chat_with(self, agent_id: String) {
        self.open_conversation(None);
        self.agent.set(Some(agent_id));
        self.home();
    }

    /// Puts text in the message box, ready to change or send.
    pub fn write(self, text: String) {
        self.draft.set(text);
        request_animation_frame(crate::chat::focus_message_box);
    }

    pub fn send(self, text: String) {
        self.messages.update(|m| {
            m.push(Message {
                id: "sending".into(),
                role: Role::User,
                content: text.clone(),
                stopped: false,
                created_at: 0,
                tool: None,
            });
        });
        let args = json!({
            "conversationId": self.open.get_untracked(),
            "agentId": self.agent.get_untracked(),
            "skillId": self.skill.get_untracked(),
            "text": text,
        });
        self.ask("chat_send", args);
    }

    /// Writes the last reply again.
    pub fn regenerate(self) {
        self.ask("chat_regenerate", json!({ "conversationId": self.open.get_untracked() }));
    }

    fn ask(self, command: &'static str, args: Value) {
        self.error.set(None);
        let conversation_id = self.open.get_untracked();
        self.reply.set(Some(Reply { conversation_id: conversation_id.clone(), ..Reply::default() }));
        spawn_local(async move {
            match ipc::call::<SendReceipt>(command, args).await {
                Ok(receipt) => {
                    // The reply may already have finished, if it was very short.
                    self.reply.update(|r| {
                        if let Some(r) = r {
                            r.message_id = Some(receipt.message_id);
                            r.conversation_id = Some(receipt.conversation_id.clone());
                        }
                    });
                    if self.open.get_untracked() == conversation_id {
                        self.open.set(Some(receipt.conversation_id.clone()));
                        self.load_messages(&receipt.conversation_id).await;
                    }
                    self.refresh_conversations().await;
                }
                Err(e) => {
                    self.reply.set(None);
                    // Nothing was saved, so the text goes back to where it was typed.
                    let unsent = self.messages.try_update(|m| m.pop_if(|m| m.id == "sending")).flatten();
                    if let Some(message) = unsent
                        && self.draft.with_untracked(String::is_empty)
                    {
                        self.draft.set(message.content);
                    }
                    self.error.set(Some(e));
                }
            }
        });
    }

    pub fn stop(self) {
        self.run("chat_stop", json!({}));
    }

    pub fn copy(self, text: String) {
        spawn_local(async move {
            self.take(ipc::call("copy", json!({ "text": text })).await, |()| self.say("Copied"));
        });
    }

    pub fn report(self, text: String) {
        self.run("report_reply", json!({ "text": text }));
    }

    // Files

    pub fn export(self, ids: Vec<String>, format: ExportFormat) {
        self.error.set(None);
        self.last_export.set(ids.clone());
        spawn_local(async move {
            let args = json!({ "conversationIds": ids, "format": format });
            self.take(ipc::call("export", args).await, |name| self.saved(name));
        });
    }

    pub fn try_export_again(self) {
        self.error.set(None);
        self.exporting.set(Some(self.last_export.get_untracked()));
    }

    fn saved(self, name: Option<String>) {
        // Without a name the user changed their mind. They may also have chosen another name.
        if name.is_some() {
            self.say("File saved");
        }
    }

    // Agents and skills

    pub fn edit(self, agent: Option<Agent>) {
        let (id, fields) = match agent {
            Some(a) => (Some(a.id), a.fields),
            None => {
                let model_id = untrack(move || self.active_model()).map(|m| m.id);
                (None, AgentFields { icon: "💬".into(), model_id, ..AgentFields::default() })
            }
        };
        self.editing.set(Some(Editing { id, fields }));
        self.go(Screen::AgentEditor);
    }

    /// Asks the core how much of the model's memory an agent fills, in percent.
    pub async fn prompt_percent(self, fields: &AgentFields) -> u32 {
        // Only used for a warning, so a failure doesn't get in the way of saving.
        ipc::call("agent_prompt_percent", json!({ "fields": fields })).await.unwrap_or(0)
    }

    pub async fn save_agent(self, id: Option<String>, fields: AgentFields) {
        self.error.set(None);
        let result = match id {
            Some(id) => ipc::call("agent_update", json!({ "agent": Agent { id, fields } })).await,
            None => ipc::call::<String>("agent_create", json!({ "fields": fields })).await.map(|_| ()),
        };
        self.refresh_agents().await;
        self.take(result, |()| self.back());
    }

    pub async fn delete_agent(self, id: String) {
        self.error.set(None);
        let result = ipc::call("agent_delete", json!({ "agentId": id })).await;
        if result.is_ok() && self.agent.get_untracked().as_ref() == Some(&id) {
            self.agent.set(None);
        }
        self.refresh_agents().await;
        self.refresh_conversations().await;
        self.take(result, |()| self.back());
    }

    /// Opens a skill in the editor. Without an id it is saved as a new one.
    pub fn edit_skill(self, id: Option<String>, fields: SkillFields) {
        self.editing_skill.set(Some(Editing { id, fields }));
        self.go(Screen::SkillEditor);
    }

    pub async fn save_skill(self, id: Option<String>, fields: SkillFields) {
        self.error.set(None);
        let result = match id {
            Some(id) => ipc::call("skill_update", json!({ "skill": Skill { id, fields } })).await,
            None => ipc::call::<String>("skill_create", json!({ "fields": fields })).await.map(|_| ()),
        };
        self.refresh_skills().await;
        self.take(result, |()| self.back());
    }

    pub fn delete_skill(self, id: String) {
        self.error.set(None);
        spawn_local(async move {
            let result = ipc::call("skill_delete", json!({ "skillId": id })).await;
            if result.is_ok() && self.skill.get_untracked().as_ref() == Some(&id) {
                self.skill.set(None);
            }
            self.refresh_skills().await;
            self.refresh_agents().await;
            self.refresh_conversations().await;
            self.take(result, |()| self.say("Skill deleted"));
        });
    }

    pub fn export_skill(self, id: String) {
        self.error.set(None);
        spawn_local(async move {
            self.take(ipc::call("skill_export", json!({ "skillId": id })).await, |name| self.saved(name));
        });
    }

    pub fn import_skill(self) {
        self.error.set(None);
        spawn_local(async move {
            let result = ipc::call::<Option<String>>("skill_import", json!({})).await;
            self.refresh_skills().await;
            self.take(result, |id| {
                if id.is_some() {
                    self.say("Skill added");
                }
            });
        });
    }

    pub fn try_skill(self, fields: SkillFields, text: String) {
        self.error.set(None);
        self.tryout.set(Some(Reply::default()));
        spawn_local(async move {
            let result = ipc::call("skill_try", json!({ "fields": fields, "text": text })).await;
            if result.is_err() {
                self.tryout.set(None);
            }
            self.take(result, |()| {});
        });
    }

    // Settings

    /// Shows a change at once and saves it when the user pauses.
    pub fn change_settings(self, change: impl FnOnce(&mut Settings)) {
        self.settings.update(|s| {
            if let Some(s) = s {
                change(s);
            }
        });
        let Some(new) = self.settings.get_untracked() else { return };
        set_timeout(
            move || {
                if self.settings.with_untracked(|s| s.as_ref() == Some(&new)) {
                    spawn_local(async move {
                        let result = ipc::call("settings_set", json!({ "settings": new })).await;
                        self.take(result, |()| {});
                    });
                }
            },
            Duration::from_millis(300),
        );
    }

    /// Shows the chosen theme, and keeps up with the phone's own.
    fn follow_theme(self) {
        let theme = Memo::new(move |_| self.settings.with(|s| s.as_ref().map(|s| s.theme)));
        let apply = move || {
            let Some(theme) = theme.get_untracked() else { return };
            spawn_local(async move {
                let dark: Option<bool> =
                    ipc::call("theme_apply", json!({ "theme": theme })).await.unwrap_or_default();
                let name = match (theme, dark) {
                    (Theme::Dark, _) | (_, Some(true)) => "dark",
                    (Theme::Light, _) | (_, Some(false)) => "light",
                    (Theme::System, None) => "system",
                };
                if let Some(root) = document().document_element() {
                    let _ = root.set_attribute("data-theme", name);
                }
            });
        };
        Effect::new(move |_| {
            theme.track();
            apply();
        });
        // Android tells the page neither the phone's theme nor that it changed.
        if ipc::on_android() {
            set_interval(
                move || {
                    if theme.get_untracked() == Some(Theme::System) && !document().hidden() {
                        apply();
                    }
                },
                Duration::from_secs(2),
            );
        }
    }
}

/// Phones lay the keyboard over the page. This tells the style sheet how much
/// of the page it covers, so that what is being typed stays in view.
fn follow_keyboard() {
    let Some(visible) = window().visual_viewport() else { return };
    let target = visible.clone();
    let before = Cell::new(0.0);
    let update = Closure::<dyn Fn()>::new(move || {
        // Zooming in also makes the visible part smaller.
        if (visible.scale() - 1.0).abs() > 0.01 {
            return;
        }
        let page = window().inner_height().ok().and_then(|h| h.as_f64()).unwrap_or_default();
        let covered = (page - visible.height()).max(0.0).round();
        let chat = document().query_selector(".messages").ok().flatten();
        let scrolled = chat.as_ref().map_or(0, |c| c.scroll_top());
        if let Some(root) = document().document_element() {
            let style = root.unchecked_ref::<web_sys::HtmlElement>().style();
            let _ = style.set_property("--keyboard", &format!("{covered}px"));
        }
        // Keeps the last lines of the chat above the keyboard.
        if let Some(chat) = chat {
            chat.set_scroll_top(scrolled + (covered - before.get()) as i32);
        }
        before.set(covered);
        // The system may have moved the page up before it got smaller.
        window().scroll_to_with_x_and_y(0.0, 0.0);
    });
    let _ = target.add_event_listener_with_callback("resize", update.as_ref().unchecked_ref());
    update.forget();
}

#[component]
pub fn App() -> impl IntoView {
    let model = Model::new();
    provide_context(model);
    model.follow_theme();
    follow_keyboard();
    spawn_local(model.start());
    let screen = move || match model.screen.get() {
        Screen::Starting => ().into_any(),
        Screen::Welcome => view! { <Welcome /> }.into_any(),
        Screen::Picker => view! { <Picker /> }.into_any(),
        Screen::Download => view! { <DownloadScreen /> }.into_any(),
        Screen::Chat => view! { <Chat /> }.into_any(),
        Screen::Agents => view! { <Agents /> }.into_any(),
        Screen::AgentEditor => view! { <AgentEditor /> }.into_any(),
        Screen::Models => view! { <Models /> }.into_any(),
        Screen::Browse => view! { <Browse /> }.into_any(),
        Screen::Skills => view! { <Skills /> }.into_any(),
        Screen::SkillEditor => view! { <SkillEditor /> }.into_any(),
        Screen::Notes => view! { <Notes /> }.into_any(),
        Screen::Settings => view! { <SettingsScreen /> }.into_any(),
        Screen::About => view! { <About /> }.into_any(),
        Screen::Licenses => view! { <Licenses /> }.into_any(),
    };
    view! {
        {screen}
        <NeedsModel />
        <NewModel />
        <ExportSheet />
        <p class="toast" role="status">{move || model.toast.get()}</p>
    }
}
