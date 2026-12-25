use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Mutex, MutexGuard, PoisonError, RwLock};

use api::{AppError, EngineState, EngineStatus, ErrorCode};
use core_engine::{CancelToken, EngineError, LlamaCppEngine, LlmEngine};
use core_models::Catalog;
use core_store::{Store, StoreError};

use crate::downloads::Downloads;
use crate::models;

pub struct AppState {
    pub data_dir: PathBuf,
    pub catalog: Catalog,
    pub engine: RwLock<Engine>,
    pub engine_state: Mutex<EngineState>,
    /// Set while a reply is being written.
    pub generating: Mutex<Option<CancelToken>>,
    /// The question a tool is waiting on: its id, and where the answer goes.
    pub question: Mutex<Option<(String, Sender<bool>)>>,
    pub downloads: Downloads,
    store: Mutex<Store>,
}

pub struct Engine {
    pub llm: Box<dyn LlmEngine>,
    /// Which model is loaded.
    pub model_id: Option<String>,
}

impl AppState {
    pub fn open(data_dir: PathBuf) -> Result<Self, Box<dyn std::error::Error>> {
        std::fs::create_dir_all(data_dir.join("models"))?;
        let catalog = load_catalog()?;
        let mut store = Store::open(&data_dir.join("app.db"))?;
        models::reconcile(&mut store, &catalog, &data_dir)?;
        Ok(Self {
            data_dir,
            catalog,
            engine: RwLock::new(Engine { llm: Box::new(LlamaCppEngine::default()), model_id: None }),
            engine_state: Mutex::new(EngineState { status: EngineStatus::Unloaded, error: None }),
            generating: Mutex::new(None),
            question: Mutex::new(None),
            downloads: Downloads::default(),
            store: Mutex::new(store),
        })
    }

    pub fn store(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }
}

fn load_catalog() -> Result<Catalog, Box<dyn std::error::Error>> {
    if cfg!(feature = "testing")
        && let Some(path) = std::env::var_os("CATALOG")
    {
        return Ok(Catalog::parse(&std::fs::read_to_string(path)?)?);
    }
    Ok(Catalog::bundled()?)
}

/// Locks even if another thread panicked while holding it. Nothing here is left
/// half-changed by a panic: the database uses transactions.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn store_error(e: StoreError) -> AppError {
    AppError::new(ErrorCode::Internal, e.to_string())
}

pub fn engine_error(e: EngineError) -> AppError {
    let (code, message) = match e {
        EngineError::FileNotFound | EngineError::InvalidModel => {
            (ErrorCode::Load, "This model file can’t be opened.".to_owned())
        }
        EngineError::OutOfMemory => {
            (ErrorCode::OutOfMemory, "Not enough memory. Try a smaller model.".to_owned())
        }
        EngineError::ContextOverflow => {
            (ErrorCode::Context, "This message is too long for the model.".to_owned())
        }
        EngineError::NotLoaded => (ErrorCode::NoModel, "Choose a model first.".to_owned()),
        EngineError::Internal(detail) => {
            (ErrorCode::Internal, format!("The model stopped working. {detail}"))
        }
    };
    AppError::new(code, message)
}
