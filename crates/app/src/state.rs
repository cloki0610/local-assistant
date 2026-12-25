use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use api::{AppError, EngineState, EngineStatus, ErrorCode};
use core_engine::{CancelToken, EngineError, LlamaCppEngine, LlmEngine};
use core_models::{Catalog, Model};
use core_store::{Store, StoreError};

use crate::downloads::Downloads;
use crate::models;

/// The last fetched copy of the model list, in the data folder.
pub const CATALOG_FILE: &str = "catalog.json";

pub struct AppState {
    pub data_dir: PathBuf,
    /// The `models` folder is in here. The same as `data_dir`, except on Android.
    pub files_dir: PathBuf,
    catalog: RwLock<Arc<Catalog>>,
    pub engine: RwLock<Engine>,
    pub engine_state: Mutex<EngineState>,
    /// Set while a reply is being written.
    pub generating: Mutex<Option<CancelToken>>,
    /// The question a tool is waiting on: its id, and where the answer goes.
    pub question: Mutex<Option<(String, Sender<bool>)>>,
    pub downloads: Downloads,
    /// Goes up each time the app is left or opened, so an old timer knows it is out of date.
    pub visits: AtomicU32,
    store: Mutex<Store>,
}

pub struct Engine {
    pub llm: Box<dyn LlmEngine>,
    /// Which model is loaded.
    pub model_id: Option<String>,
}

impl AppState {
    pub fn open(data_dir: PathBuf) -> Result<Self, Box<dyn std::error::Error>> {
        std::fs::create_dir_all(&data_dir)?;
        let files_dir = platform::files_folder().unwrap_or_else(|| data_dir.clone());
        std::fs::create_dir_all(files_dir.join("models"))?;
        #[cfg(target_os = "ios")]
        platform::exclude_from_backup(&files_dir.join("models"));
        let mut store = Store::open(&data_dir.join("app.db"))?;
        let catalog = with_found(load_catalog(&data_dir)?, &store)?;
        models::reconcile(&mut store, &catalog, &files_dir)?;
        Ok(Self {
            data_dir,
            files_dir,
            catalog: RwLock::new(Arc::new(catalog)),
            engine: RwLock::new(Engine { llm: Box::new(LlamaCppEngine::default()), model_id: None }),
            engine_state: Mutex::new(EngineState { status: EngineStatus::Unloaded, error: None }),
            generating: Mutex::new(None),
            question: Mutex::new(None),
            downloads: Downloads::default(),
            visits: AtomicU32::new(0),
            store: Mutex::new(store),
        })
    }

    pub fn store(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }

    pub fn catalog(&self) -> Arc<Catalog> {
        self.catalog.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Uses another model list from now on, along with the models the user found.
    pub fn set_catalog(&self, catalog: Catalog) -> Result<(), StoreError> {
        let catalog = with_found(catalog, &self.store())?;
        *self.catalog.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(catalog);
        Ok(())
    }
}

fn with_found(catalog: Catalog, store: &Store) -> Result<Catalog, StoreError> {
    let found = store.found_models()?;
    Ok(catalog.with_found(found.iter().filter_map(|json| serde_json::from_str::<Model>(json).ok())))
}

/// The newest list this phone has: the one built in, or a copy fetched later.
pub fn load_catalog(data_dir: &Path) -> Result<Catalog, Box<dyn std::error::Error>> {
    if cfg!(feature = "testing")
        && let Some(path) = std::env::var_os("CATALOG")
    {
        return Ok(Catalog::parse(&std::fs::read_to_string(path)?)?);
    }
    let bundled = Catalog::bundled()?;
    let fetched = std::fs::read_to_string(data_dir.join(CATALOG_FILE));
    let fetched = fetched.ok().and_then(|json| Catalog::parse(&json).ok());
    Ok(fetched.filter(|f| f.version > bundled.version).unwrap_or(bundled))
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
