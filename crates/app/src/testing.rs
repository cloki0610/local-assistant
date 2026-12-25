//! What the tests stand on: an app without a window, a model that says what it
//! is told to, and a small web server in place of Hugging Face.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use core_engine::{
    CancelToken, ChatMessage, EngineError, GenParams, GenStats, LlmEngine, LoadOptions, ModelInfo, ToolCall,
};
use core_models::Catalog;
use core_store::InstalledModel;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::{Listener, Manager};

use crate::models::relative_path;
use crate::state::{AppState, lock};
use crate::{AppHandle, Runtime};

/// Can call tools.
pub const TALKER: &str = "talker";
/// Can't call tools.
pub const PLAIN: &str = "plain";
/// Can be downloaded.
pub const ONLINE: &str = "online";
/// Too large for any phone.
pub const HUGE: &str = "huge";

const PATIENCE: Duration = Duration::from_secs(20);

pub struct TestApp {
    app: tauri::App<Runtime>,
    dir: PathBuf,
    pub engine: FakeEngine,
    /// What the UI was told, in order.
    events: Arc<Mutex<Vec<(&'static str, Value)>>>,
    /// Keeps the addresses of tests that run at the same time apart.
    number: u32,
}

impl Deref for TestApp {
    type Target = AppHandle;

    fn deref(&self) -> &AppHandle {
        self.app.handle()
    }
}

impl Drop for TestApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl TestApp {
    /// An app with these models installed. The first one is active.
    pub fn new(installed: &[&str]) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("local-assistant-{}-{number}", std::process::id()));
        let state = AppState::open(dir.clone()).unwrap();
        let engine = FakeEngine::default();
        state.engine.write().unwrap().llm = Box::new(engine.clone());
        state.set_catalog(catalog(number)).unwrap();

        let context = tauri::test::mock_context(tauri::test::noop_assets());
        let app = tauri::Builder::<Runtime>::new().build(context).unwrap();
        app.manage(state);
        let events = Arc::new(Mutex::new(Vec::new()));
        for name in [
            api::EVENT_ENGINE_STATE,
            api::EVENT_TOKEN,
            api::EVENT_DONE,
            api::EVENT_CHAT_ERROR,
            api::EVENT_TOOL_CALL,
            api::EVENT_TOOL_RESULT,
            api::EVENT_CONFIRM,
            api::EVENT_DOWNLOAD,
            api::EVENT_CATALOG,
        ] {
            let events = events.clone();
            app.listen_any(name, move |e| {
                lock(&events).push((name, serde_json::from_str(e.payload()).unwrap()));
            });
        }
        let app = Self { app, dir, engine, events, number };
        for id in installed {
            app.install(id);
        }
        app
    }

    pub fn app_state(&self) -> &AppState {
        self.app.state::<AppState>().inner()
    }

    pub fn install(&self, id: &str) {
        let state = self.app_state();
        std::fs::write(self.model_file(id), "model").unwrap();
        let mut store = state.store();
        store
            .add_model(&InstalledModel {
                id: id.into(),
                file_path: relative_path(id),
                size_bytes: 5,
                sha256: String::new(),
                license: "mit".into(),
                active: false,
            })
            .unwrap();
        if store.installed_models().unwrap().len() == 1 {
            store.set_active_model(id).unwrap();
        }
    }

    pub fn model_file(&self, id: &str) -> PathBuf {
        self.app_state().files_dir.join(relative_path(id))
    }

    /// The installed models, with a star after the active one.
    pub fn installed(&self) -> Vec<String> {
        let models = self.app_state().store().installed_models().unwrap();
        models.into_iter().map(|m| if m.active { format!("{}*", m.id) } else { m.id }).collect()
    }

    pub fn events<T: DeserializeOwned>(&self, name: &str) -> Vec<T> {
        let events = lock(&self.events);
        let wanted = events.iter().filter(|(n, _)| *n == name);
        wanted.map(|(_, payload)| serde_json::from_value(payload.clone()).unwrap()).collect()
    }

    /// Waits for the first event with this name since the last call to [`Self::forget`].
    pub fn wait_for<T: DeserializeOwned>(&self, name: &str) -> T {
        until(name, || self.events(name).into_iter().next())
    }

    pub fn forget(&self) {
        lock(&self.events).clear();
    }

    /// The address of a repository that only this test uses.
    pub fn repo(&self) -> String {
        repo(self.number)
    }

    /// Sets what the server answers for the file of [`ONLINE`].
    pub fn serve_file(&self, reply: Reply) {
        serve(&format!("/{}/resolve/{REVISION}/online.gguf", self.repo()), reply);
    }

    /// Sets what the server says about [`ONLINE`]'s repository.
    pub fn serve_info(&self, reply: Reply) {
        serve(&format!("/api/models/{}", self.repo()), reply);
    }
}

/// Tries again until there is a result.
pub fn until<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(start.elapsed() < PATIENCE, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

// Models

const REVISION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn repo(number: u32) -> String {
    format!("test-{number}/online")
}

/// The content of [`ONLINE`]'s file.
pub fn file() -> Vec<u8> {
    (0..300_000).map(|i| (i * 31 % 251) as u8).collect()
}

fn catalog(number: u32) -> Catalog {
    let model = |id: &str, size: u64, tools: &str, source: Value| {
        json!({
            "id": id, "name": format!("The {id} model"), "description": "", "size_bytes": size,
            "license": "mit", "base_model": repo(number), "quant": "Q4_K_M", "min_ram_gb": 3,
            "tool_calling": tools, "source": source,
        })
    };
    let source = |file: &str, sha: String| json!({ "repo": repo(number), "revision": REVISION, "file": file, "sha256": sha });
    let models = [
        model(TALKER, 5, "native", Value::Null),
        model(PLAIN, 5, "none", Value::Null),
        model(ONLINE, file().len() as u64, "none", source("online.gguf", sha256(&file()))),
        model(HUGE, u64::MAX / 2, "none", source("huge.gguf", "b".repeat(64))),
    ];
    Catalog::parse(&json!({ "version": 1, "models": models }).to_string()).unwrap()
}

pub fn sha256(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// One reply of the stand-in model.
pub enum Turn {
    Say(&'static str),
    Call(ToolCall),
    /// Says this, and then nothing more until it is stopped.
    Hang(&'static str),
    Fail(EngineError),
}

/// Does its turns in order. Says "Fine." after that.
#[derive(Clone, Default)]
pub struct FakeEngine(Arc<Mutex<Script>>);

#[derive(Default)]
struct Script {
    turns: VecDeque<Turn>,
    asked: Vec<(Vec<ChatMessage>, GenParams)>,
    loaded: Vec<String>,
    is_loaded: bool,
}

impl FakeEngine {
    pub fn will(&self, turns: impl IntoIterator<Item = Turn>) {
        lock(&self.0).turns.extend(turns);
    }

    /// What it was asked, each time.
    pub fn asked(&self) -> Vec<(Vec<ChatMessage>, GenParams)> {
        lock(&self.0).asked.clone()
    }

    /// The models it loaded, in order.
    pub fn loaded(&self) -> Vec<String> {
        lock(&self.0).loaded.clone()
    }
}

pub fn call(name: &str, args: Value) -> Turn {
    Turn::Call(ToolCall { name: name.into(), args })
}

impl LlmEngine for FakeEngine {
    fn load(&mut self, path: &Path, opts: LoadOptions) -> Result<ModelInfo, EngineError> {
        let mut script = lock(&self.0);
        script.is_loaded = false;
        match std::fs::read(path) {
            Err(_) => return Err(EngineError::FileNotFound),
            Ok(data) if data == b"damaged" => return Err(EngineError::InvalidModel),
            Ok(_) => {}
        }
        script.loaded.push(path.file_stem().unwrap().to_string_lossy().into_owned());
        script.is_loaded = true;
        Ok(ModelInfo { n_ctx: opts.n_ctx, size_bytes: 5, params: 1 })
    }

    fn unload(&mut self) {
        lock(&self.0).is_loaded = false;
    }

    fn is_loaded(&self) -> bool {
        lock(&self.0).is_loaded
    }

    fn generate(
        &self,
        messages: &[ChatMessage],
        params: GenParams,
        cancel: CancelToken,
        on_token: &mut dyn FnMut(&str),
    ) -> Result<GenStats, EngineError> {
        let turn = {
            let mut script = lock(&self.0);
            script.asked.push((messages.to_vec(), params));
            script.turns.pop_front().unwrap_or(Turn::Say("Fine."))
        };
        let mut stats =
            GenStats { prompt_tokens: 10, output_tokens: 4, tokens_per_sec: 8.0, ..Default::default() };
        match turn {
            Turn::Say(text) => text.split_inclusive(' ').for_each(on_token),
            Turn::Call(call) => stats.tool_call = Some(call),
            Turn::Hang(text) => {
                on_token(text);
                until("the stop button", || cancel.is_cancelled().then_some(()));
                stats.stopped = true;
            }
            Turn::Fail(error) => return Err(error),
        }
        Ok(stats)
    }
}

// The server

#[derive(Clone)]
pub enum Reply {
    Body(Vec<u8>),
    /// Sends the body so slowly that a test can do something in between.
    Slow(Vec<u8>),
    Status(u16),
}

impl From<Value> for Reply {
    fn from(json: Value) -> Self {
        Self::Body(json.to_string().into_bytes())
    }
}

#[derive(Default)]
struct Server {
    replies: Mutex<HashMap<String, Reply>>,
    /// The path and the first byte asked for, of each request.
    requests: Mutex<Vec<(String, usize)>>,
}

static SERVER: OnceLock<(String, Arc<Server>)> = OnceLock::new();

fn running() -> &'static (String, Arc<Server>) {
    SERVER.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = Arc::new(Server::default());
        let shared = server.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let server = shared.clone();
                std::thread::spawn(move || answer(&server, stream));
            }
        });
        (url, server)
    })
}

/// The server's address.
pub fn server() -> String {
    running().0.clone()
}

/// Sets the answer for a path. Any other path is not found.
pub fn serve(path: &str, reply: Reply) {
    lock(&running().1.replies).insert(path.into(), reply);
}

/// Where each request whose path contains `part` wanted to start.
pub fn starts(part: &str) -> Vec<usize> {
    let requests = lock(&running().1.requests);
    requests.iter().filter(|(path, _)| path.contains(part)).map(|(_, start)| *start).collect()
}

fn answer(server: &Server, mut stream: TcpStream) -> Option<()> {
    let mut lines = BufReader::new(stream.try_clone().ok()?).lines().map_while(Result::ok);
    let first = lines.next()?;
    let path = first.split(' ').nth(1)?.split('?').next()?.to_owned();
    let mut start = 0;
    for line in lines.take_while(|l| !l.is_empty()) {
        if let Some(range) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
            start = range.trim_end_matches('-').parse().ok()?;
        }
    }
    lock(&server.requests).push((path.clone(), start));
    let reply = lock(&server.replies).get(&path).cloned().unwrap_or(Reply::Status(404));
    let (body, pause) = match reply {
        Reply::Body(body) => (body, Duration::ZERO),
        Reply::Slow(body) => (body, Duration::from_millis(20)),
        Reply::Status(code) => {
            return write!(stream, "HTTP/1.1 {code} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .ok();
        }
    };
    let total = body.len();
    let status = match start {
        0 => "200 OK".to_owned(),
        _ => format!("206 Partial Content\r\nContent-Range: bytes {start}-{}/{total}", total - 1),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        total - start
    );
    stream.write_all(head.as_bytes()).ok()?;
    for part in body[start..].chunks(4096) {
        stream.write_all(part).ok()?;
        std::thread::sleep(pause);
    }
    Some(())
}
