use api::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Serialize;

use crate::agents::{AgentEditor, Agents, NeedsModel};
use crate::chat::Chat;
use crate::download::DownloadScreen;
use crate::ipc;
use crate::setup::{Picker, Welcome};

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
}

/// The reply being written. It keeps going if the user opens another chat.
#[derive(Clone, PartialEq)]
pub struct Reply {
    /// Unknown until the core has answered `chat_send`. Text can arrive before that.
    pub message_id: Option<String>,
    pub conversation_id: Option<String>,
    pub text: String,
    pub tools: Vec<ToolUse>,
    /// Set while a tool waits for the user.
    pub question: Option<ConfirmEvent>,
}

/// The agent open in the editor.
#[derive(Clone)]
pub struct Editing {
    /// `None` for a new one.
    pub id: Option<String>,
    pub fields: AgentFields,
    pub back: Screen,
}

#[derive(Clone, Copy)]
pub struct Model {
    pub screen: RwSignal<Screen>,
    pub catalog: RwSignal<Option<Catalog>>,
    /// Unfinished downloads.
    pub downloads: RwSignal<Vec<Download>>,
    /// The model the download screen is about.
    pub fetching: RwSignal<String>,
    pub engine: RwSignal<EngineState>,
    pub conversations: RwSignal<Vec<ConversationSummary>>,
    /// The open conversation, or `None` for a new one that has no message yet.
    pub open: RwSignal<Option<String>>,
    /// The agent of the open conversation.
    pub agent: RwSignal<Option<String>>,
    pub agents: RwSignal<Vec<Agent>>,
    pub skills: RwSignal<Vec<Skill>>,
    pub tools: RwSignal<Vec<Tool>>,
    pub editing: RwSignal<Option<Editing>>,
    /// The agent the user wants to chat with, but whose model isn't here.
    pub needs_model: RwSignal<Option<Agent>>,
    pub messages: RwSignal<Vec<Message>>,
    pub reply: RwSignal<Option<Reply>>,
    pub error: RwSignal<Option<AppError>>,
}

#[derive(Serialize)]
struct NoArgs {}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelArgs<'a> {
    model_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConversationArgs<'a> {
    conversation_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SendArgs<'a> {
    conversation_id: Option<&'a str>,
    agent_id: Option<&'a str>,
    text: &'a str,
}

#[derive(Serialize)]
struct ConfirmArgs {
    #[serde(rename = "callId")]
    call_id: String,
    allow: bool,
}

#[derive(Serialize)]
struct FieldsArgs<'a> {
    fields: &'a AgentFields,
}

#[derive(Serialize)]
struct AgentArgs {
    agent: Agent,
}

#[derive(Serialize)]
struct AgentIdArgs<'a> {
    #[serde(rename = "agentId")]
    agent_id: &'a str,
}

impl Model {
    fn new() -> Self {
        Self {
            screen: RwSignal::new(Screen::Starting),
            catalog: RwSignal::new(None),
            downloads: RwSignal::new(Vec::new()),
            fetching: RwSignal::new(String::new()),
            engine: RwSignal::new(EngineState { status: EngineStatus::Unloaded, error: None }),
            conversations: RwSignal::new(Vec::new()),
            open: RwSignal::new(None),
            agent: RwSignal::new(None),
            agents: RwSignal::new(Vec::new()),
            skills: RwSignal::new(Vec::new()),
            tools: RwSignal::new(Vec::new()),
            editing: RwSignal::new(None),
            needs_model: RwSignal::new(None),
            messages: RwSignal::new(Vec::new()),
            reply: RwSignal::new(None),
            error: RwSignal::new(None),
        }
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

    /// The model that answers in the open conversation: the agent's if it is on
    /// this phone, and the active one otherwise.
    pub fn answering_model(self) -> Option<CatalogItem> {
        self.open_agent()
            .and_then(|a| self.catalog_model(&a.fields.model_id?))
            .filter(|m| m.installed)
            .or_else(|| self.active_model())
    }

    /// Puts the result in place, or shows what went wrong.
    fn take<T>(self, result: Result<T, AppError>, then: impl FnOnce(T)) {
        match result {
            Ok(value) => then(value),
            Err(e) => self.error.set(Some(e)),
        }
    }

    async fn start(self) {
        ipc::listen(EVENT_ENGINE_STATE, move |s| self.engine.set(s)).await;
        ipc::listen(EVENT_TOKEN, move |t: TokenEvent| self.on_token(t)).await;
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
        // Asked after listening, so a change in between isn't missed.
        self.take(ipc::call("engine_state", &NoArgs {}).await, |s| self.engine.set(s));
        self.take(ipc::call("skills_list", &NoArgs {}).await, |s| self.skills.set(s));
        self.take(ipc::call("tools_list", &NoArgs {}).await, |t| self.tools.set(t));
        self.refresh_agents().await;
        self.refresh_conversations().await;
        self.refresh_catalog().await;
        self.take(ipc::call("downloads_list", &NoArgs {}).await, |d: Vec<Download>| self.downloads.set(d));
        self.screen.set(if self.active_model().is_some() {
            Screen::Chat
        } else if let Some(id) = self.downloads.with_untracked(|d| Some(d.first()?.model_id.clone())) {
            self.fetching.set(id);
            Screen::Download
        } else {
            Screen::Welcome
        });
    }

    async fn refresh_catalog(self) {
        self.take(ipc::call("catalog_list", &NoArgs {}).await, |c| self.catalog.set(Some(c)));
    }

    async fn refresh_conversations(self) {
        self.take(ipc::call("conversations_list", &NoArgs {}).await, |c| self.conversations.set(c));
    }

    async fn refresh_agents(self) {
        self.take(ipc::call("agents_list", &NoArgs {}).await, |a| self.agents.set(a));
    }

    fn on_download(self, d: Download) {
        let shown = self.screen.get_untracked() == Screen::Download
            && self.fetching.with_untracked(|id| *id == d.model_id);
        match d.state {
            DownloadState::Ready => {
                // Only the first model goes into use by itself.
                let first = self.active_model().is_none();
                spawn_local(async move {
                    self.refresh_catalog().await;
                    self.downloads.update(|list| list.retain(|x| x.model_id != d.model_id));
                    if shown {
                        self.screen.set(if first { Screen::Chat } else { Screen::Picker });
                    }
                });
            }
            DownloadState::Cancelled => {
                if shown {
                    self.screen.set(Screen::Picker);
                }
                self.downloads.update(|list| list.retain(|x| x.model_id != d.model_id));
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
        self.error.set(None);
        self.fetching.set(id);
        self.screen.set(Screen::Download);
    }

    pub fn start_download(self, id: String) {
        self.error.set(None);
        spawn_local(async move {
            let result = ipc::call::<()>("download_start", &ModelArgs { model_id: &id }).await;
            self.take(result, |()| self.show_download(id.clone()));
        });
    }

    /// Runs `download_pause`, `download_resume` or `download_cancel`.
    pub fn change_download(self, command: &'static str) {
        self.error.set(None);
        let id = self.fetching.get_untracked();
        spawn_local(async move {
            self.take(ipc::call::<()>(command, &ModelArgs { model_id: &id }).await, |()| {});
        });
    }

    fn on_token(self, t: TokenEvent) {
        self.on_reply(&t.message_id, |r| r.text.push_str(&t.text));
    }

    fn on_reply(self, message_id: &str, change: impl FnOnce(&mut Reply)) {
        self.reply.update(|reply| {
            if let Some(r) = reply
                && r.message_id.get_or_insert_with(|| message_id.to_owned()) == message_id
            {
                change(r);
            }
        });
    }

    pub fn answer_question(self, call_id: String, allow: bool) {
        self.reply.update(|r| r.iter_mut().for_each(|r| r.question = None));
        spawn_local(async move {
            let args = ConfirmArgs { call_id, allow };
            self.take(ipc::call::<()>("tool_confirm", &args).await, |()| {});
        });
    }

    fn on_finished(self, message_id: &str) {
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
        let result = ipc::call("messages_list", &ConversationArgs { conversation_id: id }).await;
        // The user may have opened another chat in the meantime.
        if self.open.with_untracked(|open| open.as_deref() == Some(id)) {
            self.take(result, |m| self.messages.set(m));
        }
    }

    pub fn open_conversation(self, id: Option<String>) {
        self.error.set(None);
        self.messages.set(Vec::new());
        self.agent.set(id.as_ref().and_then(|id| {
            self.conversations.with_untracked(|c| c.iter().find(|c| c.id == *id)?.agent_id.clone())
        }));
        self.open.set(id.clone());
        if let Some(id) = id {
            spawn_local(async move { self.load_messages(&id).await });
        }
    }

    /// Starts a chat with an agent, or asks first if its model isn't on this phone.
    pub fn chat_with(self, agent: Agent) {
        let model = agent.fields.model_id.as_ref();
        let here = model.is_none_or(|id| self.catalog_model(id).is_some_and(|m| m.installed));
        if here && self.catalog.with_untracked(|c| c.iter().any(|c| c.models.iter().any(|m| m.installed))) {
            self.start_chat_with(agent.id);
        } else {
            self.needs_model.set(Some(agent));
        }
    }

    pub fn start_chat_with(self, agent_id: String) {
        self.open_conversation(None);
        self.agent.set(Some(agent_id));
        self.screen.set(Screen::Chat);
    }

    pub fn edit(self, agent: Option<Agent>) {
        self.error.set(None);
        let (id, fields) = match agent {
            Some(a) => (Some(a.id), a.fields),
            None => {
                let model_id = self.active_model().map(|m| m.id);
                (None, AgentFields { icon: "💬".into(), model_id, ..AgentFields::default() })
            }
        };
        self.editing.set(Some(Editing { id, fields, back: self.screen.get_untracked() }));
        self.screen.set(Screen::AgentEditor);
    }

    /// Asks the core how much of the model's memory an agent fills, in percent.
    pub async fn prompt_percent(self, fields: &AgentFields) -> u32 {
        // Only used for a warning, so a failure doesn't get in the way of saving.
        ipc::call("agent_prompt_percent", &FieldsArgs { fields }).await.unwrap_or(0)
    }

    pub async fn save_agent(self, id: Option<String>, fields: AgentFields) {
        self.error.set(None);
        let result = match id {
            Some(id) => ipc::call::<()>("agent_update", &AgentArgs { agent: Agent { id, fields } }).await,
            None => ipc::call::<String>("agent_create", &FieldsArgs { fields: &fields }).await.map(|_| ()),
        };
        self.refresh_agents().await;
        self.take(result, |()| self.close_editor());
    }

    pub async fn delete_agent(self, id: String) {
        self.error.set(None);
        let result = ipc::call::<()>("agent_delete", &AgentIdArgs { agent_id: &id }).await;
        if result.is_ok() && self.agent.get_untracked().as_ref() == Some(&id) {
            self.agent.set(None);
        }
        self.refresh_agents().await;
        self.refresh_conversations().await;
        self.take(result, |()| self.close_editor());
    }

    pub fn close_editor(self) {
        self.error.set(None);
        self.screen.set(self.editing.with_untracked(|e| e.as_ref().map_or(Screen::Agents, |e| e.back)));
    }

    pub fn use_model(self, id: String) {
        self.error.set(None);
        self.screen.set(Screen::Chat);
        spawn_local(async move {
            let result = ipc::call::<()>("model_set_active", &ModelArgs { model_id: &id }).await;
            self.take(result, |()| {});
            self.refresh_catalog().await;
        });
    }

    pub fn send(self, text: String) {
        self.error.set(None);
        let conversation_id = self.open.get_untracked();
        let agent_id = self.agent.get_untracked();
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
        self.reply.set(Some(Reply {
            message_id: None,
            conversation_id: conversation_id.clone(),
            text: String::new(),
            tools: Vec::new(),
            question: None,
        }));
        spawn_local(async move {
            let args = SendArgs {
                conversation_id: conversation_id.as_deref(),
                agent_id: agent_id.as_deref(),
                text: &text,
            };
            match ipc::call::<SendReceipt>("chat_send", &args).await {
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
                    self.messages.update(|m| m.retain(|m| m.id != "sending"));
                    self.error.set(Some(e));
                }
            }
        });
    }

    pub fn stop(self) {
        spawn_local(async move {
            self.take(ipc::call::<()>("chat_stop", &NoArgs {}).await, |()| {});
        });
    }
}

#[component]
pub fn App() -> impl IntoView {
    let model = Model::new();
    provide_context(model);
    spawn_local(model.start());
    let screen = move || match model.screen.get() {
        Screen::Starting => ().into_any(),
        Screen::Welcome => view! { <Welcome /> }.into_any(),
        Screen::Picker => view! { <Picker /> }.into_any(),
        Screen::Download => view! { <DownloadScreen /> }.into_any(),
        Screen::Chat => view! { <Chat /> }.into_any(),
        Screen::Agents => view! { <Agents /> }.into_any(),
        Screen::AgentEditor => view! { <AgentEditor /> }.into_any(),
    };
    view! {
        {screen}
        <NeedsModel />
    }
}
