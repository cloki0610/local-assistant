//! The download queue. One worker thread fetches one model at a time.
//!
//! The database holds what each download should be doing. Changing it, and
//! telling the worker to stop, always happen together under [`Downloads`]'s
//! lock, so a late report from the worker can't undo a pause or a cancel.
//! Lock order: this lock first, then the store.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Mutex;

use api::{AppError, EVENT_DOWNLOAD, ErrorCode};
use core_download::{Client, DownloadError, Event, Outcome, Request, StopToken};
use core_models::{Fit, Model, Source};
use core_store::{Download, DownloadState, InstalledModel};
use tauri::{AppHandle, Emitter, Manager};

use crate::models::{self, relative_path};
use crate::state::{AppState, lock, store_error};

#[derive(Default)]
pub struct Downloads(Mutex<Worker>);

#[derive(Default)]
struct Worker {
    running: bool,
    current: Option<(String, StopToken)>,
}

impl Worker {
    fn stop(&self, model_id: &str) -> bool {
        match &self.current {
            Some((id, stop)) if id == model_id => {
                stop.stop();
                true
            }
            _ => false,
        }
    }
}

pub fn list(app: &AppHandle) -> Result<Vec<api::Download>, AppError> {
    let downloads = app.state::<AppState>().store().downloads().map_err(store_error)?;
    Ok(downloads.into_iter().map(|d| with_speed(d, 0.0)).collect())
}

/// Starts, resumes or retries a download.
pub fn start(app: &AppHandle, model_id: &str) -> Result<(), AppError> {
    let state = app.state::<AppState>();
    let catalog = state.catalog();
    let model = catalog
        .get(model_id)
        .filter(|m| m.source.is_some())
        .ok_or_else(|| AppError::new(ErrorCode::NoModel, "This model can’t be downloaded."))?;
    let ram = core_models::advertised_ram(platform::total_memory());
    if core_models::fit(model.size_bytes, ram) == Fit::TooLarge {
        return Err(AppError::new(ErrorCode::OutOfMemory, "This model is too large for this phone."));
    }
    let dest = dest(&state, model_id);
    let missing = core_download::missing_space(&dest, model.size_bytes)
        .map_err(|e| AppError::new(ErrorCode::Internal, e.to_string()))?;
    if let Some(bytes) = missing {
        // Rounded up, so freeing what it says is always enough.
        let gb = (bytes as f64 / 1e8).ceil() / 10.0;
        let message = format!("Not enough space. Free up {gb:.1} GB to download this model.");
        return Err(AppError::new(ErrorCode::Storage, message));
    }

    let mut worker = lock(&state.downloads.0);
    if state.store().installed_models().map_err(store_error)?.iter().any(|m| m.id == model_id) {
        return Ok(());
    }
    if find(&state, model_id)?.is_some_and(|d| is_going(d.state)) {
        return Ok(());
    }
    save(app, model, DownloadState::Queued, None)?;
    wake(app, &mut worker);
    Ok(())
}

pub fn pause(app: &AppHandle, model_id: &str) -> Result<(), AppError> {
    let state = app.state::<AppState>();
    let worker = lock(&state.downloads.0);
    // It may have finished just before the tap.
    let catalog = state.catalog();
    if let (Some(d), Some(model)) = (find(&state, model_id)?, catalog.get(model_id))
        && is_going(d.state)
    {
        worker.stop(model_id);
        save(app, model, DownloadState::Paused, None)?;
    }
    Ok(())
}

pub fn cancel(app: &AppHandle, model_id: &str) -> Result<(), AppError> {
    let state = app.state::<AppState>();
    let worker = lock(&state.downloads.0);
    let Some(d) = find(&state, model_id)? else { return Ok(()) };
    state.store().remove_download(model_id).map_err(store_error)?;
    // If the worker has the file open, it deletes it when it stops.
    if !worker.stop(model_id) {
        delete_part(&state, model_id);
    }
    models::forget_found(&state, model_id)?;
    emit(app, api::Download { state: api::DownloadState::Cancelled, ..with_speed(d, 0.0) });
    Ok(())
}

/// Carries on with whatever was going when the app last closed.
pub fn resume_all(app: &AppHandle) {
    let state = app.state::<AppState>();
    let catalog = state.catalog();
    let mut worker = lock(&state.downloads.0);
    let Ok(downloads) = state.store().downloads() else { return };
    for d in downloads {
        match catalog.get(&d.model_id) {
            Some(model) if is_going(d.state) => {
                let _ = save(app, model, DownloadState::Queued, None);
            }
            Some(_) => {}
            // No longer in the catalog.
            None => {
                let _ = state.store().remove_download(&d.model_id);
                delete_part(&state, &d.model_id);
            }
        }
    }
    wake(app, &mut worker);
}

fn wake(app: &AppHandle, worker: &mut Worker) {
    if !worker.running {
        worker.running = true;
        let app = app.clone();
        std::thread::spawn(move || work(&app));
    }
}

fn work(app: &AppHandle) {
    let state = app.state::<AppState>();
    let client = Client::default();
    loop {
        let (model, source, stop) = {
            let mut worker = lock(&state.downloads.0);
            worker.current = None;
            let queued = state.store().downloads().unwrap_or_default();
            let next = queued.iter().find(|d| d.state == DownloadState::Queued);
            let catalog = state.catalog();
            let Some((model, source)) = next
                .and_then(|d| catalog.get(&d.model_id))
                .and_then(|m| Some((m.clone(), m.source.clone()?)))
            else {
                worker.running = false;
                return;
            };
            let stop = StopToken::default();
            worker.current = Some((model.id.clone(), stop.clone()));
            (model, source, stop)
        };
        let result = fetch(app, &client, &model, &source, &stop);
        finish(app, &model, &source, &stop, result);
    }
}

/// `Err` holds what to tell the user.
fn fetch(
    app: &AppHandle,
    client: &Client,
    model: &Model,
    source: &Source,
    stop: &StopToken,
) -> Result<Outcome, String> {
    let state = app.state::<AppState>();
    let host = hugging_face();
    for repo in [&source.repo, &model.base_model] {
        let reply = client.text(&format!("{host}/api/models/{repo}"));
        match reply.and_then(|r| core_models::allows_download(&r)) {
            Some(true) => {}
            Some(false) => {
                return Err("This model can’t be downloaded because its license isn’t open.".into());
            }
            None if model.found => {
                return Err(
                    "Couldn’t check this model’s license. Check your connection and try again.".into()
                );
            }
            // The licenses on our own list were checked when it was made.
            None => {}
        }
    }
    let request = Request {
        url: format!("{host}/{}/resolve/{}/{}", source.repo, source.revision, source.file),
        dest: dest(&state, &model.id),
        size: model.size_bytes,
        sha256: source.sha256.clone(),
    };
    let mut saved = None;
    let result = client.download(&request, stop, &mut |event| {
        let _worker = lock(&state.downloads.0);
        if stop.is_stopped() {
            return;
        }
        let new = match event {
            Event::Progress(_) => DownloadState::Downloading,
            Event::Waiting => DownloadState::Waiting,
            Event::Verifying => DownloadState::Verifying,
        };
        if saved != Some(new) {
            let _ = save(app, model, new, None);
            saved = Some(new);
        }
        if let Event::Progress(p) = event {
            emit(
                app,
                api::Download {
                    model_id: model.id.clone(),
                    state: api::DownloadState::Downloading,
                    bytes_done: p.done,
                    bytes_total: p.total,
                    bytes_per_sec: p.bytes_per_sec,
                    error: None,
                },
            );
        }
    });
    result.map_err(|e| match e {
        DownloadError::Hash => "The download was damaged. Try again.".into(),
        DownloadError::Http(_) => "This model is no longer available.".into(),
        DownloadError::Disk(e) if e.kind() == ErrorKind::StorageFull => {
            "Not enough space. Free some up, then try again.".into()
        }
        DownloadError::Disk(e) => format!("The file couldn’t be saved. {e}"),
    })
}

fn finish(
    app: &AppHandle,
    model: &Model,
    source: &Source,
    stop: &StopToken,
    result: Result<Outcome, String>,
) {
    let state = app.state::<AppState>();
    let first = {
        let _worker = lock(&state.downloads.0);
        let row = find(&state, &model.id).ok().flatten();
        if row.is_none() {
            // Cancelled. It may even have finished in the same moment.
            delete_part(&state, &model.id);
            let _ = std::fs::remove_file(dest(&state, &model.id));
            return;
        }
        match result {
            // Installed even if paused in the last moment: the file is complete.
            Ok(Outcome::Ready) => install(app, model, source),
            Ok(Outcome::Stopped) => return,
            Err(_) if stop.is_stopped() => return,
            Err(message) => {
                let _ = save(app, model, DownloadState::Failed, Some(message));
                return;
            }
        }
    };
    match first {
        // The first model is loaded straight away, so the user can start chatting.
        Ok(true) => models::load_active(app),
        Ok(false) => {}
        Err(e) => {
            let _ = save(app, model, DownloadState::Failed, Some(e.message));
        }
    }
}

/// Records the finished model. Returns whether it became the active one.
fn install(app: &AppHandle, model: &Model, source: &Source) -> Result<bool, AppError> {
    let state = app.state::<AppState>();
    let mut store = state.store();
    store
        .add_model(&InstalledModel {
            id: model.id.clone(),
            file_path: relative_path(&model.id),
            size_bytes: model.size_bytes,
            sha256: source.sha256.clone(),
            license: model.license.clone(),
            active: false,
        })
        .map_err(store_error)?;
    let first = !store.installed_models().map_err(store_error)?.iter().any(|m| m.active);
    if first {
        store.set_active_model(&model.id).map_err(store_error)?;
    }
    store.remove_download(&model.id).map_err(store_error)?;
    drop(store);
    emit(
        app,
        api::Download {
            model_id: model.id.clone(),
            state: api::DownloadState::Ready,
            bytes_done: model.size_bytes,
            bytes_total: model.size_bytes,
            bytes_per_sec: 0.0,
            error: None,
        },
    );
    Ok(first)
}

/// Writes the new state down and tells the UI.
fn save(app: &AppHandle, model: &Model, new: DownloadState, error: Option<String>) -> Result<(), AppError> {
    let state = app.state::<AppState>();
    let download = Download {
        model_id: model.id.clone(),
        state: new,
        bytes_done: core_download::downloaded(&dest(&state, &model.id)),
        bytes_total: model.size_bytes,
        error,
    };
    state.store().save_download(&download).map_err(store_error)?;
    emit(app, with_speed(download, 0.0));
    Ok(())
}

fn find(state: &AppState, model_id: &str) -> Result<Option<Download>, AppError> {
    let downloads = state.store().downloads().map_err(store_error)?;
    Ok(downloads.into_iter().find(|d| d.model_id == model_id))
}

/// Queued or being worked on, as opposed to waiting for the user.
fn is_going(state: DownloadState) -> bool {
    !matches!(state, DownloadState::Paused | DownloadState::Failed)
}

fn dest(state: &AppState, model_id: &str) -> PathBuf {
    state.data_dir.join(relative_path(model_id))
}

fn delete_part(state: &AppState, model_id: &str) {
    let _ = std::fs::remove_file(core_download::part_path(&dest(state, model_id)));
}

pub fn hugging_face() -> String {
    if cfg!(feature = "testing")
        && let Ok(url) = std::env::var("HF_ENDPOINT")
    {
        return url;
    }
    "https://huggingface.co".into()
}

fn with_speed(d: Download, bytes_per_sec: f64) -> api::Download {
    api::Download {
        model_id: d.model_id,
        state: match d.state {
            DownloadState::Queued => api::DownloadState::Queued,
            DownloadState::Downloading => api::DownloadState::Downloading,
            DownloadState::Waiting => api::DownloadState::Waiting,
            DownloadState::Verifying => api::DownloadState::Verifying,
            DownloadState::Paused => api::DownloadState::Paused,
            DownloadState::Failed => api::DownloadState::Failed,
        },
        bytes_done: d.bytes_done,
        bytes_total: d.bytes_total,
        bytes_per_sec,
        error: d.error,
    }
}

fn emit(app: &AppHandle, download: api::Download) {
    let _ = app.emit(EVENT_DOWNLOAD, download);
}
