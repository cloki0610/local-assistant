use api::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Serialize;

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
}

/// The reply being written. It keeps going if the user opens another chat.
#[derive(Clone, PartialEq)]
pub struct Reply {
    /// Unknown until the core has answered `chat_send`. Text can arrive before that.
    pub message_id: Option<String>,
    pub conversation_id: Option<String>,
    pub text: String,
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
    text: &'a str,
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
            messages: RwSignal::new(Vec::new()),
            reply: RwSignal::new(None),
            error: RwSignal::new(None),
        }
    }

    pub fn active_model(self) -> Option<CatalogItem> {
        self.catalog.with(|c| c.as_ref()?.models.iter().find(|m| m.active).cloned())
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
        ipc::listen(EVENT_DOWNLOAD, move |d| self.on_download(d)).await;
        // Asked after listening, so a change in between isn't missed.
        self.take(ipc::call("engine_state", &NoArgs {}).await, |s| self.engine.set(s));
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
        self.reply.update(|reply| {
            if let Some(r) = reply
                && r.message_id.get_or_insert_with(|| t.message_id.clone()) == &t.message_id
            {
                r.text.push_str(&t.text);
            }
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
        self.open.set(id.clone());
        if let Some(id) = id {
            spawn_local(async move { self.load_messages(&id).await });
        }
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
        self.messages.update(|m| {
            m.push(Message {
                id: "sending".into(),
                role: Role::User,
                content: text.clone(),
                stopped: false,
                created_at: 0,
            });
        });
        self.reply.set(Some(Reply {
            message_id: None,
            conversation_id: conversation_id.clone(),
            text: String::new(),
        }));
        spawn_local(async move {
            let args = SendArgs { conversation_id: conversation_id.as_deref(), text: &text };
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
    move || match model.screen.get() {
        Screen::Starting => ().into_any(),
        Screen::Welcome => view! { <Welcome /> }.into_any(),
        Screen::Picker => view! { <Picker /> }.into_any(),
        Screen::Download => view! { <DownloadScreen /> }.into_any(),
        Screen::Chat => view! { <Chat /> }.into_any(),
    }
}
