use std::num::NonZeroU32;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{LlamaChatMessage, LlamaChatTemplate, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use llama_cpp_2::token::logit_bias::LlamaLogitBias;

use crate::tools::{self, Marker};
use crate::trim::{self, Fitted};
use crate::utf8::Utf8Stream;
use crate::{
    CancelToken, ChatMessage, EngineError, GenParams, GenStats, LlmEngine, LoadOptions, ModelInfo, Role,
    ToolCall,
};

/// Prompt tokens computed per step. Stop is checked between steps.
const BATCH: usize = 512;

/// Runs GGUF models with llama.cpp.
///
/// The model lives on its own thread. That keeps it off the UI thread, and lets
/// the thread hold on to what it already computed for the conversation, so each
/// turn only has to read the new message.
#[derive(Default)]
pub struct LlamaCppEngine {
    worker: Option<Worker>,
}

struct Worker {
    /// Also makes generations run one at a time.
    jobs: Mutex<Sender<Job>>,
    thread: JoinHandle<()>,
}

struct Job {
    messages: Vec<ChatMessage>,
    params: GenParams,
    cancel: CancelToken,
    events: Sender<Event>,
}

enum Event {
    Text(String),
    Done(Result<GenStats, EngineError>),
}

impl LlmEngine for LlamaCppEngine {
    fn load(&mut self, model_path: &Path, opts: LoadOptions) -> Result<ModelInfo, EngineError> {
        // Free the old model first: a phone can't hold two.
        self.unload();
        if !model_path.is_file() {
            return Err(EngineError::FileNotFound);
        }
        let path = model_path.to_owned();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (job_tx, job_rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("llama".into())
            .spawn(move || run(&path, opts, &ready_tx, &job_rx))
            .map_err(internal)?;
        let info = ready_rx.recv().map_err(internal)??;
        self.worker = Some(Worker { jobs: Mutex::new(job_tx), thread });
        Ok(info)
    }

    fn unload(&mut self) {
        if let Some(Worker { jobs, thread }) = self.worker.take() {
            drop(jobs);
            // Wait, so the memory is free when this returns.
            let _ = thread.join();
        }
    }

    fn is_loaded(&self) -> bool {
        self.worker.is_some()
    }

    fn generate(
        &self,
        messages: &[ChatMessage],
        params: GenParams,
        cancel: CancelToken,
        on_token: &mut dyn FnMut(&str),
    ) -> Result<GenStats, EngineError> {
        let worker = self.worker.as_ref().ok_or(EngineError::NotLoaded)?;
        let jobs = worker.jobs.lock().map_err(internal)?;
        let (events, received) = mpsc::channel();
        jobs.send(Job { messages: messages.to_vec(), params, cancel, events }).map_err(internal)?;
        loop {
            match received.recv().map_err(internal)? {
                Event::Text(text) => on_token(&text),
                Event::Done(result) => return result,
            }
        }
    }
}

impl Drop for LlamaCppEngine {
    fn drop(&mut self) {
        self.unload();
    }
}

fn internal(e: impl std::fmt::Display) -> EngineError {
    EngineError::Internal(e.to_string())
}

fn backend() -> Result<&'static LlamaBackend, EngineError> {
    static BACKEND: OnceLock<Result<LlamaBackend, EngineError>> = OnceLock::new();
    BACKEND
        .get_or_init(|| {
            let mut backend = LlamaBackend::init().map_err(internal)?;
            backend.void_logs();
            Ok(backend)
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// The worker thread: loads the model, then serves jobs until the engine is unloaded.
fn run(path: &Path, opts: LoadOptions, ready: &Sender<Result<ModelInfo, EngineError>>, jobs: &Receiver<Job>) {
    let loaded = backend().and_then(|b| Ok((b, load_model(b, path, opts)?)));
    let (backend, model) = match loaded {
        Ok(ok) => ok,
        Err(e) => return drop(ready.send(Err(e))),
    };
    let threads = opts.n_threads.max(1) as i32;
    let ctx_params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(opts.n_ctx.min(model.n_ctx_train())))
        .with_n_batch(BATCH as u32)
        .with_n_threads(threads)
        .with_n_threads_batch(threads);
    // The model file is mapped, so this is where memory is actually claimed.
    let Ok(ctx) = model.new_context(backend, ctx_params) else {
        return drop(ready.send(Err(EngineError::OutOfMemory)));
    };
    let mut session = Session::new(&model, ctx);
    let info = ModelInfo { n_ctx: session.ctx.n_ctx(), size_bytes: model.size(), params: model.n_params() };
    if ready.send(Ok(info)).is_err() {
        return;
    }
    while let Ok(job) = jobs.recv() {
        let result = session.generate(&job);
        let _ = job.events.send(Event::Done(result));
    }
}

fn load_model(backend: &LlamaBackend, path: &Path, opts: LoadOptions) -> Result<LlamaModel, EngineError> {
    let layers = if opts.use_gpu { 999 } else { 0 };
    let params = LlamaModelParams::default().with_n_gpu_layers(layers);
    LlamaModel::load_from_file(backend, path, &params).map_err(|_| EngineError::InvalidModel)
}

struct Session<'m> {
    model: &'m LlamaModel,
    ctx: LlamaContext<'m>,
    template: LlamaChatTemplate,
    /// Written after the assistant marker to stop the model thinking first.
    no_think: &'static str,
    /// The tokens whose state the context currently holds.
    held: Vec<LlamaToken>,
}

impl<'m> Session<'m> {
    fn new(model: &'m LlamaModel, ctx: LlamaContext<'m>) -> Self {
        let own = model.chat_template(None).ok();
        // Qwen3 and SmolLM3 write a long hidden reasoning section before
        // answering, which is far too slow on a phone. Their own templates turn
        // it off by starting the reply with an empty one.
        let thinks =
            own.as_ref().and_then(|t| t.to_str().ok()).is_some_and(|t| t.contains("enable_thinking"));
        Self {
            model,
            ctx,
            template: own.unwrap_or_else(chatml),
            no_think: if thinks { "<think>\n\n</think>\n\n" } else { "" },
            held: Vec::new(),
        }
    }

    fn generate(&mut self, job: &Job) -> Result<GenStats, EngineError> {
        let mut messages = Vec::with_capacity(job.messages.len() + 1);
        let system = tools::system_prompt(&job.params.system_prompt, &job.params.tools);
        if !system.is_empty() {
            messages.push(ChatMessage { role: Role::System, content: system });
        }
        messages.extend_from_slice(&job.messages);

        let Fitted { prompt, max_tokens } =
            trim::fit(&messages, self.ctx.n_ctx(), job.params.max_tokens, |m| self.tokenize(m))?;
        let mut stats = GenStats { prompt_tokens: prompt.len() as u32, ..GenStats::default() };

        let Some(reused) = self.read_prompt(&prompt, &job.cancel)? else {
            stats.stopped = true;
            return Ok(stats);
        };
        stats.reused_tokens = reused as u32;

        let has_tools = !job.params.tools.is_empty();
        // Small models can start thinking again after the empty section.
        let mut banned = Vec::new();
        if !self.no_think.is_empty() {
            banned.extend(["<think>", "</think>"].iter().filter_map(|m| self.only_token(m)));
        }
        if has_tools && !job.params.may_call {
            banned.extend(tools::MARKERS.iter().filter_map(|m| self.first_token(m)));
        }
        let mut sampler = self.sampler(&job.params, &banned, None)?;
        // Used for the first token only.
        let mut opener = None;
        if has_tools {
            let bare = tools::BARE_CALL.iter().filter_map(|m| self.first_token(m));
            let banned = banned.iter().copied().chain(bare).collect::<Vec<_>>();
            opener = Some(self.sampler(&job.params, &banned, None)?);
        }
        let mut marker = Marker::new(has_tools);
        // Set once the model starts a call.
        let mut call: Option<String> = None;
        let mut text = Utf8Stream::default();
        let mut batch = LlamaBatch::new(1, 1);
        let vocab = self.model.vocab();
        let started = Instant::now();
        while stats.output_tokens < max_tokens {
            if job.cancel.is_cancelled() {
                stats.stopped = true;
                break;
            }
            let token = opener.take().as_mut().unwrap_or(&mut sampler).sample(&self.ctx, -1);
            if vocab.is_eog(token) {
                break;
            }
            stats.output_tokens += 1;
            let piece = text.push(&vocab.token_to_piece(token, has_tools, None));
            batch.clear();
            batch.add(token, self.held.len() as i32, &[0], true).map_err(internal)?;
            self.decode(&mut batch, &[token])?;
            if let Some(call) = &mut call {
                call.push_str(&piece);
                continue;
            }
            let (visible, starts_call) = marker.push(&piece);
            if !visible.is_empty() && job.events.send(Event::Text(visible)).is_err() {
                break;
            }
            if starts_call {
                if !job.params.may_call {
                    break;
                }
                call = Some(String::new());
                // From here on the model can only write a valid call.
                let params = GenParams { temperature: 0.0, ..job.params.clone() };
                sampler = self.sampler(&params, &[], Some(&tools::grammar(&job.params.tools)))?;
            }
        }
        if !stats.stopped {
            match &call {
                // Unreadable only if the reply ran out of room in the middle of it.
                Some(json) => stats.tool_call = serde_json::from_str::<ToolCall>(json).ok(),
                None => drop(job.events.send(Event::Text(marker.rest()))),
            }
        }
        let secs = started.elapsed().as_secs_f32();
        stats.tokens_per_sec = if secs > 0.0 { stats.output_tokens as f32 / secs } else { 0.0 };
        Ok(stats)
    }

    fn sampler(
        &self,
        p: &GenParams,
        banned: &[LlamaToken],
        grammar: Option<&str>,
    ) -> Result<LlamaSampler, EngineError> {
        let mut chain = Vec::new();
        if let Some(grammar) = grammar {
            chain.push(LlamaSampler::grammar(self.model, grammar, "root").map_err(internal)?);
        }
        if !banned.is_empty() {
            let biases =
                banned.iter().map(|t| LlamaLogitBias::new(*t, f32::NEG_INFINITY)).collect::<Vec<_>>();
            chain.push(LlamaSampler::logit_bias(self.model.vocab().n_tokens(), &biases));
        }
        if p.temperature <= 0.0 {
            chain.push(LlamaSampler::greedy());
        } else {
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos());
            chain.extend([
                LlamaSampler::top_p(p.top_p, 1),
                LlamaSampler::temp(p.temperature),
                LlamaSampler::dist(seed),
            ]);
        }
        Ok(LlamaSampler::chain_simple(chain))
    }

    fn first_token(&self, text: &str) -> Option<LlamaToken> {
        self.model.vocab().tokenize(text.as_bytes(), false, true).first().copied()
    }

    /// The token for `text`, if the model has one for exactly that.
    fn only_token(&self, text: &str) -> Option<LlamaToken> {
        match self.model.vocab().tokenize(text.as_bytes(), false, true)[..] {
            [token] => Some(token),
            _ => None,
        }
    }

    fn tokenize(&self, messages: &[ChatMessage]) -> Result<Vec<LlamaToken>, EngineError> {
        let chat = tools::render(messages)
            .into_iter()
            // llama.cpp takes C strings, which can't hold a null byte.
            .map(|(role, text)| LlamaChatMessage::new(role.into(), text.replace('\0', "")).map_err(internal))
            .collect::<Result<Vec<_>, _>>()?;
        let mut prompt = self
            .model
            .apply_chat_template(&self.template, &chat, true)
            // llama.cpp only knows common templates; ChatML is the closest for the rest.
            .or_else(|_| self.model.apply_chat_template(&chatml(), &chat, true))
            .map_err(internal)?;
        prompt.push_str(self.no_think);
        Ok(self.model.vocab().tokenize(prompt.as_bytes(), true, true))
    }

    /// Computes the prompt, skipping the part that is unchanged since last time.
    /// Returns how much was skipped, or `None` if stopped.
    fn read_prompt(
        &mut self,
        prompt: &[LlamaToken],
        cancel: &CancelToken,
    ) -> Result<Option<usize>, EngineError> {
        let same = self.held.iter().zip(prompt).take_while(|(a, b)| a == b).count();
        // The last token is always recomputed, because sampling needs its output.
        let mut keep = same.min(prompt.len().saturating_sub(1));
        // Some model types can't forget only the end of their state.
        if !self.ctx.clear_kv_cache_seq(Some(0), Some(keep as u32), None).unwrap_or(false) {
            self.ctx.clear_kv_cache();
            keep = 0;
        }
        self.held.truncate(keep);

        let mut batch = LlamaBatch::new(BATCH, 1);
        for chunk in prompt[keep..].chunks(BATCH) {
            if cancel.is_cancelled() {
                return Ok(None);
            }
            batch.clear();
            for (i, token) in chunk.iter().enumerate() {
                let pos = self.held.len() + i;
                batch.add(*token, pos as i32, &[0], pos + 1 == prompt.len()).map_err(internal)?;
            }
            self.decode(&mut batch, chunk)?;
        }
        Ok(Some(keep))
    }

    fn decode(&mut self, batch: &mut LlamaBatch, tokens: &[LlamaToken]) -> Result<(), EngineError> {
        if let Err(e) = self.ctx.decode(batch) {
            // What the context holds is now unknown, so start clean next time.
            self.ctx.clear_kv_cache();
            self.held.clear();
            return Err(internal(e));
        }
        self.held.extend_from_slice(tokens);
        Ok(())
    }
}

fn chatml() -> LlamaChatTemplate {
    LlamaChatTemplate::new("chatml").expect("no null byte")
}
