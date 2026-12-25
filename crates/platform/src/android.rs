//! Calls to Android's Java services.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use jni::errors::Result;
use jni::objects::{JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};

use crate::background::{Failure, Job, Status};

/// Runs `f` with the app's context. A Java exception counts as an error.
fn with_java<T>(f: impl FnOnce(&mut JNIEnv, &JObject) -> Result<T>) -> Result<T> {
    let android = ndk_context::android_context();
    // SAFETY: Tauri set both pointers when the app started, and they stay valid while it runs.
    let (vm, context) =
        unsafe { (JavaVM::from_raw(android.vm().cast())?, JObject::from_raw(android.context().cast())) };
    let mut env = vm.attach_current_thread()?;
    // The frame frees what the calls below create, which would pile up on a long-lived thread.
    env.push_local_frame(32)?;
    let result = f(&mut env, &context);
    if result.is_err() {
        let _ = env.exception_clear();
    }
    // SAFETY: nothing from the frame is used after this.
    unsafe { env.pop_local_frame(&JObject::null())? };
    result
}

fn service<'a>(env: &mut JNIEnv<'a>, context: &JObject, name: &str) -> Result<JObject<'a>> {
    let name = env.new_string(name)?;
    let args = [JValue::Object(&name)];
    env.call_method(context, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &args)?.l()
}

/// This app's folder on the shared storage, the only place that the system's
/// downloads can go to and that only this app uses.
pub fn files_folder() -> Option<PathBuf> {
    with_java(|env, context| {
        let none = JObject::null();
        let args = [JValue::Object(&none)];
        let file = env
            .call_method(context, "getExternalFilesDir", "(Ljava/lang/String;)Ljava/io/File;", &args)?
            .l()?;
        let path = env.call_method(&file, "getPath", "()Ljava/lang/String;", &[])?.l()?;
        text(env, path)
    })
    .ok()
    .map(PathBuf::from)
}

fn text(env: &mut JNIEnv, string: JObject) -> Result<String> {
    let string = JString::from(string);
    let copy = env.get_string(&string)?.into();
    env.delete_local_ref(string)?;
    Ok(copy)
}

pub fn go_home() {
    const NEW_TASK: i32 = 0x1000_0000;
    const SELF: &str = "Landroid/content/Intent;";
    let _ = with_java(|env, context| {
        let main = env.new_string("android.intent.action.MAIN")?;
        let home = env.new_string("android.intent.category.HOME")?;
        let intent =
            env.new_object("android/content/Intent", "(Ljava/lang/String;)V", &[JValue::Object(&main)])?;
        let category = [JValue::Object(&home)];
        env.call_method(&intent, "addCategory", format!("(Ljava/lang/String;){SELF}"), &category)?;
        env.call_method(&intent, "addFlags", format!("(I){SELF}"), &[JValue::Int(NEW_TASK)])?;
        env.call_method(context, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
        Ok(())
    });
}

/// Whether the user has the phone in dark mode.
pub fn dark() -> bool {
    const NIGHT_MASK: i32 = 0x30;
    const NIGHT_YES: i32 = 0x20;
    with_java(|env, context| {
        let resources =
            env.call_method(context, "getResources", "()Landroid/content/res/Resources;", &[])?.l()?;
        let config = env
            .call_method(&resources, "getConfiguration", "()Landroid/content/res/Configuration;", &[])?
            .l()?;
        let mode = env.get_field(&config, "uiMode", "I")?.i()?;
        Ok(mode & NIGHT_MASK == NIGHT_YES)
    })
    .unwrap_or(false)
}

/// Makes the clock and the other icons around the app readable. Call it on the main thread.
pub fn color_bars(env: &mut JNIEnv, activity: &JObject, dark: bool) {
    // For dark icons behind the status bar and the navigation bar.
    const LIGHT_BARS: i32 = 8 | 16;
    let result = env.with_local_frame(8, |env| -> Result<()> {
        let window = env.call_method(activity, "getWindow", "()Landroid/view/Window;", &[])?.l()?;
        let bars = env
            .call_method(&window, "getInsetsController", "()Landroid/view/WindowInsetsController;", &[])?
            .l()?;
        let on = if dark { 0 } else { LIGHT_BARS };
        let args = [JValue::Int(on), JValue::Int(LIGHT_BARS)];
        env.call_method(&bars, "setSystemBarsAppearance", "(II)V", &args)?;
        Ok(())
    });
    // Android 10 doesn't have this. There the icons follow the phone's own theme.
    if result.is_err() {
        let _ = env.exception_clear();
    }
}

/// Whether the connection in use may cost money, as mobile data does.
pub fn metered() -> bool {
    with_java(|env, context| {
        let service = service(env, context, "connectivity")?;
        env.call_method(&service, "isActiveNetworkMetered", "()Z", &[])?.z()
    })
    .unwrap_or(false)
}

pub fn start(job: &Job) -> std::result::Result<(), String> {
    forget(job);
    with_java(|env, context| {
        let url = env.new_string(job.url)?;
        let url = env
            .call_static_method(
                "android/net/Uri",
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&url)],
            )?
            .l()?;
        let request = env.new_object(
            "android/app/DownloadManager$Request",
            "(Landroid/net/Uri;)V",
            &[JValue::Object(&url)],
        )?;
        let path = env.new_string(job.file.to_string_lossy())?;
        let file = env.new_object("java/io/File", "(Ljava/lang/String;)V", &[JValue::Object(&path)])?;
        let target = env
            .call_static_method(
                "android/net/Uri",
                "fromFile",
                "(Ljava/io/File;)Landroid/net/Uri;",
                &[JValue::Object(&file)],
            )?
            .l()?;
        let title = env.new_string(job.title)?;
        const SELF: &str = "Landroid/app/DownloadManager$Request;";
        const VISIBLE_NOTIFY_COMPLETED: i32 = 1;
        let set = [
            ("setTitle", "Ljava/lang/CharSequence;", JValue::Object(&title)),
            ("setDestinationUri", "Landroid/net/Uri;", JValue::Object(&target)),
            ("setAllowedOverMetered", "Z", JValue::Bool((!job.wifi_only).into())),
            ("setNotificationVisibility", "I", JValue::Int(VISIBLE_NOTIFY_COMPLETED)),
        ];
        for (name, kind, value) in set {
            env.call_method(&request, name, format!("({kind}){SELF}"), &[value])?;
        }
        let manager = service(env, context, "download")?;
        let signature = "(Landroid/app/DownloadManager$Request;)J";
        env.call_method(&manager, "enqueue", signature, &[JValue::Object(&request)])?;
        Ok(())
    })
    .map_err(|e| e.to_string())
}

pub fn status(job: &Job) -> Status {
    match rows(job).unwrap_or_default().last() {
        Some(row) => row.status(job),
        None => Status::Unknown,
    }
}

pub fn take_over(job: &Job, part: &Path) {
    let done = match status(job) {
        Status::Running(done) | Status::Waiting(done) => done,
        Status::Done => u64::MAX,
        _ => 0,
    };
    // Removing the job deletes its file, unless that has another name by then.
    let moved = done > 0 && fs::rename(job.file, part).is_ok();
    forget(job);
    if moved && done < u64::MAX {
        // Android writes to the open file until it notices.
        sleep(Duration::from_secs(2));
        // The file may have its full size from the start, with nothing at the end of it yet.
        if keep_start(part, done).is_err() {
            let _ = fs::remove_file(part);
        }
    }
}

/// Cuts the file off after `len` bytes and makes sure this app can add to it.
fn keep_start(path: &Path, len: u64) -> io::Result<()> {
    if OpenOptions::new().append(true).open(path).and_then(|f| f.set_len(len)).is_ok() {
        return Ok(());
    }
    // The file belongs to the system's download service, so make one that is ours.
    let copy = path.with_extension("copy");
    io::copy(&mut File::open(path)?.take(len), &mut File::create(&copy)?)?;
    fs::rename(copy, path)
}

pub fn forget(job: &Job) {
    let ids = rows(job).unwrap_or_default().into_iter().map(|r| r.id).collect::<Vec<_>>();
    if !ids.is_empty() {
        let _ = with_java(|env, context| {
            let manager = service(env, context, "download")?;
            let array = env.new_long_array(ids.len() as i32)?;
            env.set_long_array_region(&array, 0, &ids)?;
            env.call_method(&manager, "remove", "([J)I", &[JValue::Object(&array)])?;
            Ok(())
        });
    }
    let _ = fs::remove_file(job.file);
}

#[derive(Debug)]
struct Row {
    id: i64,
    status: i32,
    reason: i32,
    done: u64,
}

impl Row {
    /// The numbers are those of `DownloadManager`.
    fn status(&self, job: &Job) -> Status {
        match self.status {
            // Pending is either about to start, or waiting for Wi-Fi.
            1 if !(job.wifi_only && metered()) => Status::Running(self.done),
            1 | 4 => Status::Waiting(self.done),
            2 => Status::Running(self.done),
            // The entry stays after the file has moved on, for its notification.
            8 if job.file.is_file() => Status::Done,
            8 => Status::Unknown,
            _ => Status::Failed(match self.reason {
                400..=599 => Failure::Http(self.reason as u16),
                1006 => Failure::Space,
                _ => Failure::Other,
            }),
        }
    }
}

/// The system's entries for this job, oldest first.
fn rows(job: &Job) -> Result<Vec<Row>> {
    with_java(|env, context| {
        let manager = service(env, context, "download")?;
        let query = env.new_object("android/app/DownloadManager$Query", "()V", &[])?;
        let cursor = env
            .call_method(
                &manager,
                "query",
                "(Landroid/app/DownloadManager$Query;)Landroid/database/Cursor;",
                &[JValue::Object(&query)],
            )?
            .l()?;
        let mut columns = [0; 5];
        for (at, name) in columns.iter_mut().zip(["uri", "_id", "status", "reason", "bytes_so_far"]) {
            let name = env.new_string(name)?;
            let args = [JValue::Object(&name)];
            *at = env.call_method(&cursor, "getColumnIndexOrThrow", "(Ljava/lang/String;)I", &args)?.i()?;
        }
        let [uri, id, status, reason, done] = columns.map(JValue::Int);
        let mut found = Vec::new();
        while env.call_method(&cursor, "moveToNext", "()Z", &[])?.z()? {
            let url = env.call_method(&cursor, "getString", "(I)Ljava/lang/String;", &[uri])?.l()?;
            let same = text(env, url)? == job.url;
            if same {
                let mut long = |column| env.call_method(&cursor, "getLong", "(I)J", &[column])?.j();
                found.push(Row {
                    id: long(id)?,
                    status: long(status)? as i32,
                    reason: long(reason)? as i32,
                    done: long(done)?.max(0) as u64,
                });
            }
        }
        env.call_method(&cursor, "close", "()V", &[])?;
        found.sort_by_key(|r| r.id);
        Ok(found)
    })
}
