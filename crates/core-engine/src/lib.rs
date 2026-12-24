//! Text generation. Everything outside this crate uses [`LlmEngine`], so
//! llama.cpp can be swapped for Candle without changes elsewhere.

mod llama;
mod trim;
mod utf8;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub use llama::LlamaCppEngine;

pub trait LlmEngine: Send + Sync {
    /// Loads a model, replacing the current one. Blocks until it is ready.
    fn load(&mut self, model_path: &Path, opts: LoadOptions) -> Result<ModelInfo, EngineError>;
    fn unload(&mut self);
    fn is_loaded(&self) -> bool;
    /// Streams the reply through `on_token` and returns when it is done or stopped.
    /// The oldest messages are left out if the conversation outgrows the context.
    fn generate(
        &self,
        messages: &[ChatMessage],
        params: GenParams,
        cancel: CancelToken,
        on_token: &mut dyn FnMut(&str),
    ) -> Result<GenStats, EngineError>;
}

#[derive(Clone, Copy, Debug)]
pub struct LoadOptions {
    pub n_ctx: u32,
    pub n_threads: u32,
    pub use_gpu: bool,
}

#[derive(Clone, Debug)]
pub struct ModelInfo {
    pub n_ctx: u32,
    pub size_bytes: u64,
    pub params: u64,
}

#[derive(Clone, Debug)]
pub struct GenParams {
    pub temperature: f32,
    pub top_p: f32,
    pub max_tokens: u32,
    pub system_prompt: String,
}

impl Default for GenParams {
    fn default() -> Self {
        Self { temperature: 0.7, top_p: 0.9, max_tokens: 1024, system_prompt: String::new() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GenStats {
    pub prompt_tokens: u32,
    /// Prompt tokens already in memory from the previous turn, so not computed again.
    pub reused_tokens: u32,
    pub output_tokens: u32,
    pub tokens_per_sec: f32,
    pub stopped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    #[error("model file not found")]
    FileNotFound,
    #[error("the model file can't be opened")]
    InvalidModel,
    #[error("not enough memory")]
    OutOfMemory,
    #[error("the message is too long for the model")]
    ContextOverflow,
    #[error("no model is loaded")]
    NotLoaded,
    #[error("{0}")]
    Internal(String),
}

/// Stops a running generation from another thread.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}
