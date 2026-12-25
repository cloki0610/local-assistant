//! Calls to iOS's own frameworks.

use std::collections::HashMap;
use std::ffi::CStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::mpsc::channel;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use block2::{Block, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Imp, ProtocolObject, Sel};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, ffi, msg_send, sel};
use objc2_foundation::*;
use objc2_ui_kit::*;
use objc2_user_notifications::*;

use crate::background::{Failure, Job, Status};

/// Without news for this long, a download counts as waiting for a connection.
const QUIET: Duration = Duration::from_secs(10);

/// What the system told us about each download, by its file.
static NEWS: Mutex<Option<HashMap<PathBuf, (Status, Instant)>>> = Mutex::new(None);

type Handler = RcBlock<dyn Fn()>;
struct Shared<T>(T);
// SAFETY: sessions may be used from any thread, and the handler is only run on the main one.
unsafe impl<T> Send for Shared<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for Shared<T> {}

/// To be called when the work that iOS woke the app for is done.
static WOKEN_FOR: Mutex<Option<Shared<Handler>>> = Mutex::new(None);

/// iOS keeps downloading for this session while the app is closed. The fixed
/// name is what connects a new launch of the app to its old downloads.
static SESSION: LazyLock<Shared<Retained<NSURLSession>>> = LazyLock::new(|| {
    let name = NSString::from_str("dev.localassistant.mobile.models");
    let config = NSURLSessionConfiguration::backgroundSessionConfigurationWithIdentifier(&name);
    // SAFETY: the delegate implements the protocol, and the session keeps it.
    let session = unsafe {
        let delegate: Retained<Delegate> = msg_send![Delegate::alloc(), init];
        NSURLSession::sessionWithConfiguration_delegate_delegateQueue(
            &config,
            Some(ProtocolObject::from_ref(&*delegate)),
            None,
        )
    };
    // Downloads that are still going since the last launch.
    let (send, receive) = channel();
    let found = RcBlock::new(move |tasks: NonNull<NSArray<NSURLSessionTask>>| {
        // SAFETY: the system passes a valid array.
        let tasks = unsafe { tasks.as_ref() };
        let _ =
            send.send(tasks.iter().filter_map(|t| Some((file_of(&t)?, received(&t)))).collect::<Vec<_>>());
    });
    // SAFETY: the block has the type that the method asks for.
    unsafe { session.getAllTasksWithCompletionHandler(&found) };
    for (file, done) in receive.recv_timeout(Duration::from_secs(5)).unwrap_or_default() {
        tell(&file, Status::Running(done));
    }
    // Those that ended while the app was closed are reported right after the session opens.
    std::thread::sleep(Duration::from_secs(1));
    Shared(session)
});

fn news() -> MutexGuard<'static, Option<HashMap<PathBuf, (Status, Instant)>>> {
    NEWS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn tell(file: &Path, status: Status) {
    news().get_or_insert_default().insert(file.to_owned(), (status, Instant::now()));
}

/// Each task carries the path of its file as its description.
fn file_of(task: &NSURLSessionTask) -> Option<PathBuf> {
    Some(task.taskDescription()?.to_string().into())
}

fn received(task: &NSURLSessionTask) -> u64 {
    task.countOfBytesReceived().max(0) as u64
}

define_class!(
    // SAFETY: NSObject has no requirements for subclasses, and this one has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "LocalAssistantDownloads"]
    struct Delegate;

    // SAFETY: NSObjectProtocol has no requirements.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the protocol has no required methods.
    unsafe impl NSURLSessionDelegate for Delegate {}

    // SAFETY: the signature is the one of the protocol.
    unsafe impl NSURLSessionTaskDelegate for Delegate {
        #[unsafe(method(URLSession:task:didCompleteWithError:))]
        fn completed(&self, _session: &NSURLSession, task: &NSURLSessionTask, error: Option<&NSError>) {
            let (Some(file), Some(error)) = (file_of(task), error) else { return };
            // Stopped by us, which tells the news itself.
            if news().get_or_insert_default().get(&file).is_none() && error.code() == NSURLErrorCancelled {
                return;
            }
            // SAFETY: the key is a constant of the framework.
            let resume = error.userInfo().objectForKey(unsafe { NSURLSessionDownloadTaskResumeData });
            let kept = resume
                .and_then(|data| data.downcast::<NSData>().ok())
                .is_some_and(|data| keep_resume_data(&file, received(task), &data));
            let no_space = [NSURLErrorCannotWriteToFile, NSURLErrorCannotCreateFile].contains(&error.code());
            let status = match kept {
                true => Status::Interrupted,
                false if no_space => Status::Failed(Failure::Space),
                false => Status::Failed(Failure::Other),
            };
            tell(&file, status);
        }
    }

    // SAFETY: the signatures are those of the protocol.
    unsafe impl NSURLSessionDownloadDelegate for Delegate {
        #[unsafe(method(URLSession:downloadTask:didFinishDownloadingToURL:))]
        fn finished(&self, _session: &NSURLSession, task: &NSURLSessionDownloadTask, location: &NSURL) {
            let Some(file) = file_of(task) else { return };
            let code = task
                .response()
                .and_then(|r| r.downcast::<NSHTTPURLResponse>().ok())
                .map_or(200, |r| r.statusCode());
            // The system deletes its copy as soon as this method returns.
            let status = match location.path() {
                _ if code >= 400 => Status::Failed(Failure::Http(code as u16)),
                Some(from) if fs::rename(from.to_string(), &file).is_ok() => Status::Done,
                _ => Status::Failed(Failure::Other),
            };
            tell(&file, status);
        }

        #[unsafe(method(URLSession:downloadTask:didWriteData:totalBytesWritten:totalBytesExpectedToWrite:))]
        fn progressed(
            &self,
            _session: &NSURLSession,
            task: &NSURLSessionDownloadTask,
            _new: i64,
            done: i64,
            _expected: i64,
        ) {
            if let Some(file) = file_of(task) {
                tell(&file, Status::Running(done.max(0) as u64));
            }
        }
    }
);

/// What iOS needs to carry on, after the number of bytes it already has.
fn resume_file(file: &Path) -> PathBuf {
    file.with_extension("resume")
}

fn keep_resume_data(file: &Path, done: u64, data: &NSData) -> bool {
    let mut bytes = done.to_le_bytes().to_vec();
    bytes.extend(data.to_vec());
    fs::write(resume_file(file), bytes).is_ok()
}

fn resume_data(file: &Path) -> Option<(u64, Vec<u8>)> {
    let bytes = fs::read(resume_file(file)).ok()?;
    let (done, data) = bytes.split_first_chunk()?;
    Some((u64::from_le_bytes(*done), data.to_vec()))
}

/// What iOS already had of a stopped download.
pub fn kept(job: &Job) -> u64 {
    resume_data(job.file).map_or(0, |(done, _)| done)
}

pub fn start(job: &Job) -> Result<(), String> {
    let session = &SESSION.0;
    let task = match resume_data(job.file) {
        Some((_, data)) => session.downloadTaskWithResumeData(&NSData::from_vec(data)),
        None => {
            let url = NSURL::URLWithString(&NSString::from_str(job.url)).ok_or("bad address")?;
            let request = NSMutableURLRequest::requestWithURL(&url);
            request.setAllowsCellularAccess(!job.wifi_only);
            session.downloadTaskWithRequest(&request)
        }
    };
    let _ = fs::remove_file(resume_file(job.file));
    task.setTaskDescription(Some(&NSString::from_str(&job.file.to_string_lossy())));
    tell(job.file, Status::Running(received(&task)));
    task.resume();
    ask_to_notify();
    Ok(())
}

pub fn status(job: &Job) -> Status {
    LazyLock::force(&SESSION);
    let told = news().get_or_insert_default().get(job.file).copied();
    match told {
        Some((Status::Running(done), at)) if at.elapsed() > QUIET => Status::Waiting(done),
        // Moved away since.
        Some((Status::Done, _)) if !job.file.is_file() => Status::Unknown,
        Some((status, _)) => status,
        None if job.file.is_file() => Status::Done,
        None => Status::Unknown,
    }
}

fn task_of(file: &Path) -> Option<Retained<NSURLSessionDownloadTask>> {
    let (send, receive) = channel();
    let file = file.to_owned();
    let found = RcBlock::new(move |tasks: NonNull<NSArray<NSURLSessionTask>>| {
        // SAFETY: the system passes a valid array.
        let task = unsafe { tasks.as_ref() }.iter().find(|t| file_of(t).as_ref() == Some(&file));
        let _ = send.send(Shared(task));
    });
    // SAFETY: the block has the type that the method asks for.
    unsafe { SESSION.0.getAllTasksWithCompletionHandler(&found) };
    receive.recv_timeout(Duration::from_secs(5)).ok()?.0?.downcast().ok()
}

pub fn take_over(job: &Job, _part: &Path) {
    let Some(task) = task_of(job.file) else { return };
    let done = received(&task);
    news().get_or_insert_default().remove(job.file);
    let (send, receive) = channel();
    let file = job.file.to_owned();
    let keep = RcBlock::new(move |data: *mut NSData| {
        // SAFETY: the system passes a valid object or null.
        if let Some(data) = unsafe { data.as_ref() } {
            keep_resume_data(&file, done, data);
        }
        let _ = send.send(());
    });
    // SAFETY: the block has the type that the method asks for.
    unsafe { task.cancelByProducingResumeData(&keep) };
    let _ = receive.recv_timeout(Duration::from_secs(5));
}

pub fn forget(job: &Job) {
    news().get_or_insert_default().remove(job.file);
    if let Some(task) = task_of(job.file) {
        task.cancel();
    }
    let _ = fs::remove_file(job.file);
    let _ = fs::remove_file(resume_file(job.file));
}

/// Mobile data is the only connection when Wi-Fi, which is always `en0`, has no address.
pub fn metered() -> bool {
    let mut list = std::ptr::null_mut();
    // SAFETY: `list` receives a linked list that is only read here, and freed once.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return false;
        }
        let mut wifi = false;
        let mut at = list;
        while let Some(entry) = at.as_ref() {
            let has_address =
                entry.ifa_addr.as_ref().is_some_and(|a| i32::from(a.sa_family) == libc::AF_INET);
            wifi |= has_address && CStr::from_ptr(entry.ifa_name) == c"en0";
            at = entry.ifa_next;
        }
        libc::freeifaddrs(list);
        !wifi
    }
}

/// Models can be downloaded again, so they don't need a place in the user's backup.
pub fn exclude_from_backup(folder: &Path) {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&folder.to_string_lossy()));
    let yes = NSNumber::new_bool(true);
    // SAFETY: the key takes a boolean number.
    let _ = unsafe { url.setResourceValue_forKey_error(Some(&yes), NSURLIsExcludedFromBackupKey) };
}

/// Offers to send a saved file on, or to open it elsewhere. Only does something on the main thread.
pub fn share(file: &Path) {
    let Some(main) = MainThreadMarker::new() else { return };
    let url = NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()));
    let items: Retained<NSArray> =
        NSArray::from_retained_slice(&[Retained::into_super(Retained::into_super(url))]);
    // SAFETY: a file address is one of the things that can be shared.
    let sheet = unsafe {
        UIActivityViewController::initWithActivityItems_applicationActivities(
            UIActivityViewController::alloc(main),
            &items,
            None,
        )
    };
    if let Some(screen) = window(main).and_then(|w| w.rootViewController()) {
        screen.presentViewController_animated_completion(&sheet, true, None);
    }
}

#[expect(deprecated, reason = "the app has a single window")]
fn window(main: MainThreadMarker) -> Option<Retained<UIWindow>> {
    UIApplication::sharedApplication(main).windows().firstObject()
}

/// Uses the dark look, the light one, or with `None` the phone's own. This
/// also goes for the clock above the app. Only does something on the main thread.
pub fn force_dark(dark: Option<bool>) {
    if let Some(window) = MainThreadMarker::new().and_then(window) {
        window.setOverrideUserInterfaceStyle(match dark {
            Some(true) => UIUserInterfaceStyle::Dark,
            Some(false) => UIUserInterfaceStyle::Light,
            None => UIUserInterfaceStyle::Unspecified,
        });
    }
}

/// The user sees the question once. Without a yes there is just no notification.
fn ask_to_notify() {
    let ignore = RcBlock::new(|_: Bool, _: *mut NSError| {});
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &ignore);
}

/// iOS shows it only if the app isn't on the screen.
pub fn notify(title: &str, text: &str) {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(text));
    let id = NSString::from_str("download");
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
    UNUserNotificationCenter::currentNotificationCenter()
        .addNotificationRequest_withCompletionHandler(&request, None);
}

/// Lets iOS wake the app when a download ends. Call it on the main thread at launch.
///
/// iOS asks the app delegate, which Tauri provides, so the method is added to that.
pub fn on_launch() {
    let Some(main) = MainThreadMarker::new() else { return };
    let app = UIApplication::sharedApplication(main);
    // SAFETY: the delegate lives as long as the app.
    let Some(delegate) = (unsafe { app.delegate() }) else { return };
    let object: &AnyObject = delegate.as_ref();
    let method = sel!(application:handleEventsForBackgroundURLSession:completionHandler:);
    // SAFETY: the function has the arguments that the type string says, after the usual two.
    let added = unsafe {
        let function = std::mem::transmute::<
            extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &AnyObject, &Block<dyn Fn()>),
            Imp,
        >(woken);
        ffi::class_addMethod(object.class() as *const _ as *mut _, method, function, c"v@:@@@?".as_ptr())
    };
    if added.as_bool() {
        // iOS looks up once which methods the delegate has, so it has to be set again.
        // SAFETY: it is the same delegate, and it is kept alive below.
        unsafe {
            app.setDelegate(None);
            app.setDelegate(Some(&delegate));
        }
        // The app doesn't own its delegate, so nobody else may keep it alive.
        std::mem::forget(delegate);
    }
}

extern "C-unwind" fn woken(
    _delegate: &AnyObject,
    _method: Sel,
    _app: &AnyObject,
    _session: &AnyObject,
    done: &Block<dyn Fn()>,
) {
    *WOKEN_FOR.lock().unwrap_or_else(PoisonError::into_inner) = Some(Shared(done.copy()));
}

/// Tells iOS that the app has dealt with what it was woken for. Call it on the main thread.
pub fn settled() {
    if let Some(done) = WOKEN_FOR.lock().unwrap_or_else(PoisonError::into_inner).take() {
        done.0.call(());
    }
}
