//! Types that cross the IPC boundary. Both sides use this crate, so a change
//! to a command or event is a compile error rather than a runtime surprise.

use serde::{Deserialize, Serialize};

pub const EVENT_TOKEN: &str = "chat://token";
pub const EVENT_DONE: &str = "chat://done";
pub const EVENT_CHAT_ERROR: &str = "chat://error";
/// Carries a whole [`Download`], on every change of state and at most 4 times a second.
pub const EVENT_DOWNLOAD: &str = "download://changed";
pub const EVENT_ENGINE_STATE: &str = "engine://state";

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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub role: Role,
    pub content: String,
    pub stopped: bool,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConversationSummary {
    pub id: String,
    pub title: String,
    pub last_message: String,
    pub updated_at: i64,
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
    pub error: Option<String>,
}
