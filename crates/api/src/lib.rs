//! Types that cross the IPC boundary. Both sides use this crate, so a change
//! to a command or event is a compile error rather than a runtime surprise.

use serde::{Deserialize, Serialize};

pub const EVENT_TOKEN: &str = "chat://token";
pub const EVENT_DONE: &str = "chat://done";
pub const EVENT_CHAT_ERROR: &str = "chat://error";
/// The model started using a tool. Carries a [`ToolCallEvent`].
pub const EVENT_TOOL_CALL: &str = "chat://tool_call";
pub const EVENT_TOOL_RESULT: &str = "chat://tool_result";
/// A tool waits for the user's yes or no, given with `tool_confirm`.
pub const EVENT_CONFIRM: &str = "chat://confirm_request";
/// Carries a whole [`Download`], on every change of state and at most 4 times a second.
pub const EVENT_DOWNLOAD: &str = "download://changed";
pub const EVENT_ENGINE_STATE: &str = "engine://state";
/// The model list was refreshed. Carries nothing.
pub const EVENT_CATALOG: &str = "catalog://changed";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    Recommended,
    Ok,
    TooLarge,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CatalogItem {
    pub id: String,
    pub name: String,
    pub description: String,
    pub size_bytes: u64,
    pub min_ram_gb: u32,
    pub license: String,
    pub fit: Fit,
    /// Share of this phone's memory the file fills, from 0 to 100.
    pub ram_percent: f32,
    pub installed: bool,
    pub active: bool,
    pub tool_calling: ToolCalling,
    /// Found on Hugging Face by the user, rather than on our list.
    pub found: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCalling {
    Native,
    /// One simple call at a time.
    Basic,
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub ram_bytes: u64,
    pub models: Vec<CatalogItem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
    Tool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub role: Role,
    pub content: String,
    pub stopped: bool,
    pub created_at: i64,
    /// For [`Role::Tool`] only.
    pub tool: Option<ToolUse>,
}

/// A tool the model used, as shown to the user.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolUse {
    /// Id of the [`Tool`] it belongs to.
    pub tool: String,
    pub name: String,
    pub input: String,
    /// `None` while it runs.
    pub result: Option<String>,
    /// It didn't work, or the user refused it.
    pub failed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCallEvent {
    pub message_id: String,
    pub tool: ToolUse,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolResultEvent {
    pub message_id: String,
    pub result: String,
    pub failed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConfirmEvent {
    pub message_id: String,
    pub call_id: String,
    pub title: String,
    pub heading: String,
    pub body: String,
    pub yes: String,
    pub no: String,
}

pub const NAME_CHARS: usize = 40;
pub const INSTRUCTION_CHARS: usize = 4000;
pub const MAX_SKILLS: usize = 5;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentFields {
    pub name: String,
    pub icon: String,
    pub instructions: String,
    /// `None` uses whichever model is active.
    pub model_id: Option<String>,
    pub skills: Vec<String>,
    pub extra_tools: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub fields: AgentFields,
}

pub const MAX_STARTERS: usize = 4;
pub const DESCRIPTION_CHARS: usize = 80;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SkillFields {
    pub name: String,
    pub description: String,
    pub instructions: String,
    /// Ids of [`Tool`]s.
    pub tools: Vec<String>,
    pub preferred_model: Option<String>,
    /// Messages to start a chat with.
    pub starters: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    pub id: String,
    pub fields: SkillFields,
}

/// The message id in events about a skill being tried out in the editor. Nothing of it is saved.
pub const TRYOUT: &str = "tryout";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub body: String,
    pub created_at: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

pub const MAX_TEMPERATURE: f32 = 1.5;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Instructions for every chat.
    pub system_prompt: String,
    pub temperature: f32,
    /// Longest reply, in tokens.
    pub max_tokens: u32,
    pub wifi_only: bool,
    pub theme: Theme,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Markdown,
    Pdf,
    Excel,
}

/// A repository on Hugging Face with models this app may use.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Repo {
    pub id: String,
    pub license: String,
    pub downloads: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RepoFile {
    pub file: String,
    pub quant: String,
    pub size_bytes: u64,
    pub fit: Fit,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    pub id: String,
    pub name: String,
    pub about: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConversationSummary {
    pub id: String,
    pub title: String,
    pub last_message: String,
    pub updated_at: i64,
    pub agent_id: Option<String>,
    pub skill_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineStatus {
    Unloaded,
    Loading,
    Ready,
    Error,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EngineState {
    pub status: EngineStatus,
    pub error: Option<AppError>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TokenEvent {
    pub message_id: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DoneEvent {
    pub message_id: String,
    pub prompt_tokens: u32,
    pub output_tokens: u32,
    pub tokens_per_sec: f32,
    pub stopped: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatErrorEvent {
    pub message_id: String,
    pub error: AppError,
}

/// The codes in the specification's "Errors and edge cases" table that exist so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorCode {
    #[serde(rename = "E-STORAGE")]
    Storage,
    #[serde(rename = "E-LOAD")]
    Load,
    #[serde(rename = "E-OOM")]
    OutOfMemory,
    #[serde(rename = "E-CONTEXT")]
    Context,
    #[serde(rename = "E-NETWORK")]
    Network,
    #[serde(rename = "E-EXPORT")]
    Export,
    #[serde(rename = "E-BUSY")]
    Busy,
    #[serde(rename = "E-NO-MODEL")]
    NoModel,
    #[serde(rename = "E-INTERNAL")]
    Internal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppError {
    pub code: ErrorCode,
    pub message: String,
}

impl AppError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

/// What `chat_send` returns. The reply itself arrives through events.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SendReceipt {
    pub conversation_id: String,
    pub message_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    Queued,
    Downloading,
    /// The connection was lost.
    Waiting,
    Verifying,
    Paused,
    Failed,
    /// Finished. The model is now installed.
    Ready,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Download {
    pub model_id: String,
    pub state: DownloadState,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// Zero unless downloading.
    pub bytes_per_sec: f64,
    /// The system carries on with it while the app is closed.
    pub background: bool,
    pub error: Option<String>,
}
