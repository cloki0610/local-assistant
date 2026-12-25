//! The download queue. One worker thread fetches one model at a time.
//!
//! The database holds what each download should be doing. Changing it, and
//! telling the worker to stop, always happen together under [`Downloads`]'s
//! lock, so a late report from the worker can't undo a pause or a cancel.
//! Lock order: this lock first, then the store.
//!
//! On phones the system fetches the file, so that it goes on while the app is
//! closed. What it can't finish, the app's own [`Client`] does.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use api::{AppError, EVENT_DOWNLOAD, ErrorCode};
use core_download::{
    Client, DownloadError, Event, Outcome, Progress, Request, Speed, StopToken, downloaded, part_path,
};
use core_models::{Fit, Model, Source};
use core_store::{Download, DownloadState, InstalledModel};
use platform::background::{self, Failure, Job, Status};
use tauri::{Emitter, Manager};

use crate::AppHandle;
use crate::models::{self, relative_path};
use crate::settings;
use crate::state::{AppState, lock, store_error};

const GONE: &str = "This model is no longer available.";
const NO_SPACE: &str = "Not enough space. Free some up, then try again.";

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
    let state = app.state::<AppState>();
    let downloads = state.store().downloads().map_err(store_error)?;
    Ok(downloads.into_iter().map(|d| to_api(&state, d)).collect())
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
    emit(app, api::Download { state: api::DownloadState::Cancelled, ..to_api(&state, d) });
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
    let handle = app.clone();
    let client = Client::new(move || !(wifi_only(&handle) && platform::metered()));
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
                #[cfg(target_os = "ios")]
                let _ = app.run_on_main_thread(platform::settled);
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
    let request = Request {
        url: address(source),
        dest: dest(&state, &model.id),
        size: model.size_bytes,
        sha256: source.sha256.clone(),
    };
    let file = system_file(&request.dest);
    let job = Job { url: &request.url, file: &file, title: &model.name, wifi_only: wifi_only(app) };
    // One that is already on its way was checked when it started.
    if background::status(&job) == Status::Unknown {
        check_licenses(client, model, source)?;
    }
    let mut saved = None;
    let mut on_event = |event| {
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
                    background: in_background(&request.dest),
                    error: None,
                },
            );
        }
    };
    if background::AVAILABLE {
        fetch_in_background(app, &request, job, stop, &mut on_event)?;
    }
    client.download(&request, stop, &mut on_event).map_err(|e| match e {
        DownloadError::Hash => "The download was damaged. Try again.".into(),
        DownloadError::Http(_) => GONE.into(),
        DownloadError::Disk(e) if e.kind() == ErrorKind::StorageFull => NO_SPACE.into(),
        DownloadError::Disk(e) => format!("The file couldn’t be saved. {e}"),
    })
}

fn address(source: &Source) -> String {
    format!("{}/{}/resolve/{}/{}", hugging_face(), source.repo, source.revision, source.file)
}

fn check_licenses(client: &Client, model: &Model, source: &Source) -> Result<(), String> {
    for repo in [&source.repo, &model.base_model] {
        let reply = client.text(&format!("{}/api/models/{repo}", hugging_face()));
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
    Ok(())
}

/// Has the system fetch the file and follows its progress. Returns when the app's
/// own client can go on with what is there: all of the file, a part, or nothing.
fn fetch_in_background(
    app: &AppHandle,
    request: &Request,
    mut job: Job,
    stop: &StopToken,
    on_event: &mut dyn FnMut(Event),
) -> Result<(), String> {
    let part = part_path(&request.dest);
    // The system can only start from the beginning, or from its own unfinished file.
    while !stop.is_stopped() && downloaded(&request.dest) == 0 {
        job.wifi_only = wifi_only(app);
        if background::status(&job) == Status::Unknown && background::start(&job).is_err() {
            return Ok(());
        }
        let mut speed = Speed::default();
        let mut before = None;
        loop {
            if stop.is_stopped() || wifi_only(app) != job.wifi_only {
                // The kind of connection can't be changed for a job that has started.
                background::take_over(&job, &part);
                break;
            }
            match background::status(&job) {
                Status::Running(done) => {
                    speed.add(done.saturating_sub(before.unwrap_or(done)));
                    before = Some(done);
                    on_event(Event::Progress(Progress {
                        done,
                        total: request.size,
                        bytes_per_sec: speed.bytes_per_sec(),
                    }));
                }
                Status::Waiting(_) => on_event(Event::Waiting),
                Status::Done => {
                    return std::fs::rename(job.file, &part)
                        .map_err(|e| format!("The file couldn’t be saved. {e}"));
                }
                Status::Interrupted => {
                    std::thread::sleep(Duration::from_secs(2));
                    background::start(&job)?;
                }
                Status::Unknown => return Err("Your phone stopped this download. Try again.".into()),
                Status::Failed(failure) => {
                    background::forget(&job);
                    return match failure {
                        Failure::Space => Err(NO_SPACE.into()),
                        Failure::Http(401 | 403 | 404 | 410) => Err(GONE.into()),
                        // Perhaps the app itself has more luck.
                        Failure::Http(_) | Failure::Other => Ok(()),
                    };
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    Ok(())
}

/// Where the system puts a download. It is moved from there to be checked.
fn system_file(dest: &Path) -> PathBuf {
    dest.with_extension("system")
}

/// Once the app has a part of the file, it has to fetch the rest itself.
fn in_background(dest: &Path) -> bool {
    background::AVAILABLE && downloaded(dest) == 0
}

fn wifi_only(app: &AppHandle) -> bool {
    settings::get(&app.state::<AppState>()).is_ok_and(|s| s.wifi_only)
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
    #[cfg(target_os = "ios")]
    if first.is_ok() {
        platform::notify(&format!("{} is ready", model.name), "Open the app to start chatting.");
    }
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
            background: false,
            error: None,
        },
    );
    Ok(first)
}

/// Writes the new state down and tells the UI.
fn save(app: &AppHandle, model: &Model, new: DownloadState, error: Option<String>) -> Result<(), AppError> {
    let state = app.state::<AppState>();
    let dest = dest(&state, &model.id);
    let mut bytes_done = downloaded(&dest);
    if bytes_done == 0 && background::AVAILABLE {
        bytes_done = with_job(&state, &model.id, background::bytes);
    }
    let download =
        Download { model_id: model.id.clone(), state: new, bytes_done, bytes_total: model.size_bytes, error };
    state.store().save_download(&download).map_err(store_error)?;
    emit(app, to_api(&state, download));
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
    state.files_dir.join(relative_path(model_id))
}

/// The job that the system knows this download by.
fn with_job<T>(state: &AppState, model_id: &str, f: impl FnOnce(&Job) -> T) -> T {
    let catalog = state.catalog();
    let source = catalog.get(model_id).and_then(|m| m.source.as_ref());
    let (url, file) = (source.map_or(String::new(), address), system_file(&dest(state, model_id)));
    f(&Job { url: &url, file: &file, title: "", wifi_only: false })
}

fn delete_part(state: &AppState, model_id: &str) {
    if background::AVAILABLE {
        with_job(state, model_id, background::forget);
    }
    let _ = std::fs::remove_file(part_path(&dest(state, model_id)));
}

#[cfg(not(test))]
pub fn hugging_face() -> String {
    if cfg!(feature = "testing")
        && let Ok(url) = std::env::var("HF_ENDPOINT")
    {
        return url;
    }
    "https://huggingface.co".into()
}

#[cfg(test)]
pub use crate::testing::server as hugging_face;

fn to_api(state: &AppState, d: Download) -> api::Download {
    let background = in_background(&dest(state, &d.model_id));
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
        bytes_per_sec: 0.0,
        background,
        error: d.error,
    }
}

fn emit(app: &AppHandle, download: api::Download) {
    let _ = app.emit(EVENT_DOWNLOAD, download);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{HUGE, ONLINE, PLAIN, Reply, TALKER, TestApp, file, starts, until};

    fn state_of(app: &TestApp) -> Option<DownloadState> {
        find(app.app_state(), ONLINE).unwrap().map(|d| d.state)
    }

    fn wait_until(app: &TestApp, state: Option<DownloadState>) {
        until(&format!("{state:?}"), || (state_of(app) == state).then_some(()));
    }

    fn wait_for_bytes(app: &TestApp) {
        let partly = |d: &api::Download| d.state == api::DownloadState::Downloading && d.bytes_done > 0;
        until("the first bytes", || app.events(EVENT_DOWNLOAD).into_iter().find(partly));
    }

    fn part(app: &TestApp) -> PathBuf {
        part_path(&app.model_file(ONLINE))
    }

    fn worker_is_idle(app: &TestApp) {
        until("the worker to stop", || (!lock(&app.app_state().downloads.0).running).then_some(()));
    }

    #[test]
    fn the_first_model_is_ready_to_chat_when_it_arrives() {
        let app = TestApp::new(&[]);
        app.serve_file(Reply::Body(file()));
        start(&app, ONLINE).unwrap();
        until("the model to load", || (app.engine.loaded() == [ONLINE]).then_some(()));
        assert_eq!(app.installed(), ["online*"]);
        assert_eq!(std::fs::read(app.model_file(ONLINE)).unwrap(), file());
        assert_eq!(state_of(&app), None);
        let last = app.events::<api::Download>(EVENT_DOWNLOAD).pop().unwrap();
        assert_eq!((last.state, last.bytes_done), (api::DownloadState::Ready, file().len() as u64));

        // Asking for it again does nothing.
        start(&app, ONLINE).unwrap();
        assert_eq!(state_of(&app), None);
    }

    #[test]
    fn a_second_model_does_not_take_over() {
        let app = TestApp::new(&[PLAIN]);
        app.serve_file(Reply::Body(file()));
        start(&app, ONLINE).unwrap();
        until("the model", || (app.installed().len() == 2).then_some(()));
        worker_is_idle(&app);
        assert!(app.installed().contains(&"plain*".to_owned()));
        assert!(app.engine.loaded().is_empty());
    }

    #[test]
    fn a_paused_download_carries_on_where_it_stopped() {
        let app = TestApp::new(&[]);
        app.serve_file(Reply::Slow(file()));
        start(&app, ONLINE).unwrap();
        wait_for_bytes(&app);
        pause(&app, ONLINE).unwrap();
        worker_is_idle(&app);
        assert_eq!(state_of(&app), Some(DownloadState::Paused));
        let kept = std::fs::metadata(part(&app)).unwrap().len();
        assert!((1..file().len() as u64).contains(&kept));

        app.serve_file(Reply::Body(file()));
        start(&app, ONLINE).unwrap();
        until("the model", || (app.installed().len() == 1).then_some(()));
        assert_eq!(std::fs::read(app.model_file(ONLINE)).unwrap(), file());
        assert_eq!(starts(&format!("{}/resolve", app.repo())), [0, kept as usize]);
    }

    #[test]
    fn a_cancelled_download_leaves_nothing_behind() {
        let app = TestApp::new(&[]);
        app.serve_file(Reply::Slow(file()));
        start(&app, ONLINE).unwrap();
        wait_for_bytes(&app);
        cancel(&app, ONLINE).unwrap();
        worker_is_idle(&app);
        assert_eq!(state_of(&app), None);
        assert!(!part(&app).exists() && !app.model_file(ONLINE).exists());
        let last = app.events::<api::Download>(EVENT_DOWNLOAD).pop().unwrap();
        assert_eq!(last.state, api::DownloadState::Cancelled);
        cancel(&app, ONLINE).unwrap();
    }

    #[test]
    fn cancelling_a_paused_download_deletes_its_part() {
        let app = TestApp::new(&[]);
        std::fs::write(part(&app), "half").unwrap();
        let row = Download {
            model_id: ONLINE.into(),
            state: DownloadState::Paused,
            bytes_done: 4,
            bytes_total: 8,
            error: None,
        };
        app.app_state().store().save_download(&row).unwrap();
        cancel(&app, ONLINE).unwrap();
        assert!(!part(&app).exists());
    }

    #[test]
    fn a_failure_says_what_happened_and_can_be_tried_again() {
        let app = TestApp::new(&[]);
        let mut damaged = file();
        damaged[100] ^= 1;
        for (reply, expected) in
            [(Reply::Status(404), GONE), (Reply::Body(damaged), "The download was damaged. Try again.")]
        {
            app.serve_file(reply);
            start(&app, ONLINE).unwrap();
            wait_until(&app, Some(DownloadState::Failed));
            worker_is_idle(&app);
            assert_eq!(list(&app).unwrap()[0].error.as_deref(), Some(expected));
            assert!(app.installed().is_empty());
        }
        app.serve_file(Reply::Body(file()));
        start(&app, ONLINE).unwrap();
        until("the model", || (app.installed() == ["online*"]).then_some(()));
    }

    #[test]
    fn a_model_whose_license_is_no_longer_open_is_refused() {
        let app = TestApp::new(&[]);
        app.serve_file(Reply::Body(file()));
        app.serve_info(json!({ "gated": false, "cardData": { "license": "other" } }).into());
        start(&app, ONLINE).unwrap();
        wait_until(&app, Some(DownloadState::Failed));
        assert!(list(&app).unwrap()[0].error.as_ref().unwrap().contains("license isn’t open"));
        assert!(starts(&format!("{}/resolve", app.repo())).is_empty(), "nothing was downloaded");
    }

    #[test]
    fn what_cannot_work_is_refused_at_once() {
        let app = TestApp::new(&[]);
        assert_eq!(start(&app, "unknown").unwrap_err().code, ErrorCode::NoModel);
        assert_eq!(start(&app, TALKER).unwrap_err().code, ErrorCode::NoModel, "it has no address");
        assert_eq!(start(&app, HUGE).unwrap_err().code, ErrorCode::OutOfMemory);
        assert!(list(&app).unwrap().is_empty());
        pause(&app, ONLINE).unwrap();
    }

    #[test]
    fn only_what_was_going_is_resumed_at_the_next_start() {
        let app = TestApp::new(&[PLAIN]);
        app.serve_file(Reply::Body(file()));
        let row = |model_id: &str, state| Download {
            model_id: model_id.into(),
            state,
            bytes_done: 0,
            bytes_total: 8,
            error: None,
        };
        let state = app.app_state();
        state.store().save_download(&row(ONLINE, DownloadState::Downloading)).unwrap();
        state.store().save_download(&row(TALKER, DownloadState::Paused)).unwrap();
        state.store().save_download(&row("dropped-from-the-list", DownloadState::Queued)).unwrap();
        resume_all(&app);
        until("the model", || (app.installed().len() == 2).then_some(()));
        let left = list(&app).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!((left[0].model_id.as_str(), left[0].state), (TALKER, api::DownloadState::Paused));
    }
}
