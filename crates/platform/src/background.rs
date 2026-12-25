//! Downloads that the system carries on with while the app is closed.
//! Neither phone hands out the unfinished file, so progress has to be asked for.

use std::path::Path;

/// What the system is told about a download. The same job always has the same file.
#[derive(Clone, Copy, Debug)]
pub struct Job<'a> {
    pub url: &'a str,
    /// Where the system puts the finished file.
    pub file: &'a Path,
    /// For the system's own notification.
    pub title: &'a str,
    pub wifi_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The system knows nothing about this job.
    Unknown,
    Running(u64),
    /// No suitable connection.
    Waiting(u64),
    /// The file is in place.
    Done,
    /// It stopped, and starting the job again carries on from there.
    Interrupted,
    Failed(Failure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Space,
    /// The server's answer, such as 404.
    Http(u16),
    Other,
}

#[cfg(target_os = "android")]
pub use crate::android::{forget, start, status, take_over};
#[cfg(target_os = "ios")]
pub use crate::ios::{forget, start, status, take_over};

/// How much of the file the system has.
pub fn bytes(job: &Job) -> u64 {
    match status(job) {
        Status::Running(done) | Status::Waiting(done) => done,
        #[cfg(target_os = "ios")]
        _ => crate::ios::kept(job),
        #[cfg(not(target_os = "ios"))]
        _ => 0,
    }
}

/// Whether this system has such a service.
pub const AVAILABLE: bool = cfg!(any(target_os = "android", target_os = "ios"));

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod none {
    use super::*;

    pub fn start(_: &Job) -> Result<(), String> {
        Err("there is no such service here".into())
    }

    pub fn status(_: &Job) -> Status {
        Status::Unknown
    }

    /// Stops the job and keeps what it has. On Android the unfinished file is
    /// then at `part`, and on iOS the system can carry on from it later.
    pub fn take_over(_: &Job, _part: &Path) {}

    /// Stops the job, and removes all trace of it.
    pub fn forget(_: &Job) {}
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use none::{forget, start, status, take_over};
