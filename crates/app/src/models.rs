use std::path::Path;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::Duration;

use api::{AppError, EVENT_ENGINE_STATE, EngineState, EngineStatus, ErrorCode};
use core_engine::LoadOptions;
use core_models::Catalog;
use core_store::{InstalledModel, Store, StoreError};
use tauri::{Emitter, Manager};

use crate::AppHandle;
use crate::state::{AppState, engine_error, lock, store_error};

/// Phones with at least this much memory get the longer context.
const LONG_CONTEXT_RAM: u64 = 8_000_000_000;

/// How long the app can be out of sight before the model is unloaded.
const UNLOAD_AFTER: Duration = Duration::from_secs(5 * 60);

/// Paths are saved relative to the data folder, because iOS moves the folder on updates.
pub fn relative_path(id: &str) -> String {
    format!("models/{id}.gguf")
}

/// Makes the database match the files on disk, and makes sure one model is active.
pub fn reconcile(store: &mut Store, catalog: &Catalog, files_dir: &Path) -> Result<(), StoreError> {
    for m in store.installed_models()? {
        if !files_dir.join(&m.file_path).is_file() {
            store.remove_model(&m.id)?;
        }
    }
    if cfg!(feature = "testing") {
        for m in &catalog.models {
            let file_path = relative_path(&m.id);
            let Ok(file) = std::fs::metadata(files_dir.join(&file_path)) else { continue };
            store.add_model(&InstalledModel {
                id: m.id.clone(),
                file_path,
                size_bytes: file.len(),
                sha256: "sideloaded".into(),
                license: m.license.clone(),
                active: false,
            })?;
        }
    }
    let installed = store.installed_models()?;
    if let Some(first) = installed.first()
        && !installed.iter().any(|m| m.active)
    {
        store.set_active_model(&first.id)?;
    }
    Ok(())
}

pub fn load_active(app: &AppHandle) {
    let installed = app.state::<AppState>().store().installed_models();
    if let Ok(models) = installed
        && let Some(active) = models.into_iter().find(|m| m.active)
    {
        // The UI hears about a failure through the engine state.
        let _ = ensure_loaded(app, &active);
    }
}

/// Switches to another installed model. Any reply being written is stopped and kept.
pub fn activate(app: &AppHandle, id: &str) -> Result<(), AppError> {
    let state = app.state::<AppState>();
    let model = state
        .store()
        .installed_models()
        .map_err(store_error)?
        .into_iter()
        .find(|m| m.id == id)
        .ok_or_else(|| AppError::new(ErrorCode::NoModel, "This model isn’t installed."))?;
    if let Some(cancel) = &*lock(&state.generating) {
        cancel.cancel();
    }
    ensure_loaded(app, &model)?;
    state.store().set_active_model(id).map_err(store_error)
}

/// Deletes an installed model and returns how many bytes that freed. One always stays.
pub fn delete(app: &AppHandle, id: &str) -> Result<u64, AppError> {
    let state = app.state::<AppState>();
    let installed = state.store().installed_models().map_err(store_error)?;
    let Some(model) = installed.iter().find(|m| m.id == id) else { return Ok(0) };
    let Some(other) = installed.iter().find(|m| m.id != id) else {
        return Err(AppError::new(ErrorCode::NoModel, "Add another model first. The app needs one."));
    };
    if model.active {
        activate(app, &other.id)?;
    }
    remove(&state, model)?;
    forget_found(&state, id)?;
    Ok(model.size_bytes)
}

/// Takes a model the user found off the list. Does nothing to our own models.
pub fn forget_found(state: &AppState, id: &str) -> Result<(), AppError> {
    let catalog = state.catalog();
    if catalog.get(id).is_some_and(|m| m.found) {
        state.store().remove_found_model(id).map_err(store_error)?;
        state.set_catalog((*catalog).clone()).map_err(store_error)?;
    }
    Ok(())
}

/// Gets rid of a damaged file, even of the only model, and downloads it again.
pub fn replace(app: &AppHandle, id: &str) -> Result<(), AppError> {
    let state = app.state::<AppState>();
    let installed = state.store().installed_models().map_err(store_error)?;
    if let Some(model) = installed.iter().find(|m| m.id == id) {
        remove(&state, model)?;
    }
    crate::downloads::start(app, id)
}

fn remove(state: &AppState, model: &InstalledModel) -> Result<(), AppError> {
    let mut engine = state.engine.write().unwrap_or_else(PoisonError::into_inner);
    if engine.model_id.as_ref() == Some(&model.id) {
        engine.llm.unload();
        engine.model_id = None;
    }
    // First the file: if the app dies in between, the next start notices that it is gone.
    if let Err(e) = std::fs::remove_file(state.files_dir.join(&model.file_path))
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(AppError::new(ErrorCode::Internal, format!("The file couldn’t be deleted. {e}")));
    }
    state.store().remove_model(&model.id).map_err(store_error)
}

/// Frees the memory the model uses, unless it is writing. The next message loads it again.
pub fn unload(app: &AppHandle) {
    let state = app.state::<AppState>();
    // A reply being written holds the lock, and so does a model being loaded.
    let Ok(mut engine) = state.engine.try_write() else { return };
    if lock(&state.generating).is_none() && engine.model_id.take().is_some() {
        engine.llm.unload();
        set_state(app, EngineStatus::Unloaded, None);
    }
}

/// Frees the memory after the app has been out of sight for a while, and gets
/// the model ready again when the user comes back.
pub fn visible(app: &AppHandle, visible: bool) {
    let state = app.state::<AppState>();
    let visit = state.visits.fetch_add(1, Ordering::SeqCst) + 1;
    if visible {
        if state.engine.try_read().is_ok_and(|e| e.model_id.is_none()) {
            load_active(app);
        }
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(UNLOAD_AFTER);
        if app.state::<AppState>().visits.load(Ordering::SeqCst) == visit {
            unload(&app);
        }
    });
}

/// Frees the model's memory when the phone runs short, so the system doesn't close the app.
pub fn watch_memory(app: &AppHandle) {
    loop {
        std::thread::sleep(Duration::from_secs(10));
        if platform::memory_is_low() {
            unload(app);
        }
    }
}

/// How much the model can keep in mind, in tokens.
pub fn context_tokens() -> u32 {
    let ram = core_models::advertised_ram(platform::total_memory());
    if ram >= LONG_CONTEXT_RAM { 4096 } else { 2048 }
}

/// Loads a model unless it is the one already loaded. The active model and an
/// agent's model can differ, and a phone only has room for one at a time.
pub fn ensure_loaded(app: &AppHandle, model: &InstalledModel) -> Result<(), AppError> {
    let state = app.state::<AppState>();
    let opts = LoadOptions {
        n_ctx: context_tokens(),
        n_threads: platform::generation_threads(),
        use_gpu: platform::has_gpu(),
    };
    // Taking the lock first keeps the reported state in step when two loads race.
    let mut engine = state.engine.write().unwrap_or_else(PoisonError::into_inner);
    if engine.model_id.as_ref() == Some(&model.id) {
        return Ok(());
    }
    engine.model_id = None;
    set_state(app, EngineStatus::Loading, None);
    match engine.llm.load(&state.files_dir.join(&model.file_path), opts) {
        Ok(_) => {
            engine.model_id = Some(model.id.clone());
            set_state(app, EngineStatus::Ready, None);
            Ok(())
        }
        Err(e) => {
            let e = engine_error(e);
            set_state(app, EngineStatus::Error, Some(e.clone()));
            Err(e)
        }
    }
}

fn set_state(app: &AppHandle, status: EngineStatus, error: Option<AppError>) {
    let new = EngineState { status, error };
    *lock(&app.state::<AppState>().engine_state) = new.clone();
    let _ = app.emit(EVENT_ENGINE_STATE, new);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{HUGE, ONLINE, PLAIN, Reply, TALKER, TestApp, Turn, file, until};

    fn status(app: &TestApp) -> EngineStatus {
        lock(&app.app_state().engine_state).status
    }

    #[test]
    fn switching_models_loads_the_new_one_and_stops_the_reply() {
        let app = TestApp::new(&[TALKER, PLAIN]);
        load_active(&app);
        assert_eq!((app.engine.loaded(), status(&app)), (vec![TALKER.to_owned()], EngineStatus::Ready));
        app.engine.will([Turn::Hang("Well")]);
        crate::chat::send(&app, None, None, None, "Hi").unwrap();
        until("the reply", || (app.engine.asked().len() == 1).then_some(()));
        activate(&app, PLAIN).unwrap();
        assert!(app.wait_for::<api::DoneEvent>(api::EVENT_DONE).stopped);
        assert!(app.installed().contains(&"plain*".to_owned()));
        assert_eq!(app.engine.loaded(), [TALKER, PLAIN]);
        assert_eq!(activate(&app, ONLINE).unwrap_err().code, ErrorCode::NoModel);
    }

    #[test]
    fn deleting_the_active_model_switches_to_another_and_the_last_one_stays() {
        let app = TestApp::new(&[TALKER, PLAIN]);
        load_active(&app);
        assert_eq!(delete(&app, "unknown").unwrap(), 0);
        assert_eq!(delete(&app, TALKER).unwrap(), 5);
        assert!(!app.model_file(TALKER).exists());
        assert_eq!(app.installed(), ["plain*"]);
        assert_eq!(delete(&app, PLAIN).unwrap_err().code, ErrorCode::NoModel);
        assert!(app.model_file(PLAIN).exists());
    }

    #[test]
    fn a_damaged_model_is_reported_and_can_be_replaced() {
        let app = TestApp::new(&[ONLINE]);
        std::fs::write(app.model_file(ONLINE), "damaged").unwrap();
        load_active(&app);
        let state = lock(&app.app_state().engine_state).clone();
        assert_eq!((state.status, state.error.unwrap().code), (EngineStatus::Error, ErrorCode::Load));

        app.serve_file(Reply::Body(file()));
        replace(&app, ONLINE).unwrap();
        until("the new file to load", || (status(&app) == EngineStatus::Ready).then_some(()));
        assert_eq!(std::fs::read(app.model_file(ONLINE)).unwrap(), file());
    }

    #[test]
    fn memory_is_freed_but_not_during_a_reply() {
        let app = TestApp::new(&[PLAIN]);
        app.engine.will([Turn::Hang("Well")]);
        crate::chat::send(&app, None, None, None, "Hi").unwrap();
        until("the reply", || (app.engine.asked().len() == 1).then_some(()));
        unload(&app);
        assert_eq!(status(&app), EngineStatus::Ready);
        crate::commands::chat_stop(app.state());
        app.wait_for::<api::DoneEvent>(api::EVENT_DONE);

        unload(&app);
        assert_eq!(status(&app), EngineStatus::Unloaded);
        // Coming back to the app gets it ready again.
        visible(&app, true);
        assert_eq!((status(&app), app.engine.loaded().len()), (EngineStatus::Ready, 2));
    }

    #[test]
    fn only_found_models_leave_the_list() {
        let app = TestApp::new(&[PLAIN]);
        forget_found(app.app_state(), HUGE).unwrap();
        assert!(app.app_state().catalog().get(HUGE).is_some());
    }

    fn installed(id: &str) -> InstalledModel {
        InstalledModel {
            id: id.into(),
            file_path: relative_path(id),
            size_bytes: 1,
            sha256: String::new(),
            license: "mit".into(),
            active: false,
        }
    }

    #[test]
    fn a_model_whose_file_is_gone_is_dropped_and_another_takes_over() {
        let dir = std::env::temp_dir().join(format!("reconcile-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("models")).unwrap();
        std::fs::write(dir.join(relative_path("kept")), b"x").unwrap();
        let mut store = Store::open_in_memory().unwrap();
        store.add_model(&installed("gone")).unwrap();
        store.add_model(&installed("kept")).unwrap();
        store.set_active_model("gone").unwrap();

        reconcile(&mut store, &Catalog::bundled().unwrap(), &dir).unwrap();

        let left = store.installed_models().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!((left[0].id.as_str(), left[0].active), ("kept", true));
    }
}
