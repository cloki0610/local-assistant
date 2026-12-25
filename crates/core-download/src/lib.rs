//! Fetches a model file over this app's own connection.
//!
//! The bytes on disk are the only record of progress, so a download carries on
//! correctly after a lost connection, a pause, or the app being killed.

mod speed;

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use ureq::Agent;
use ureq::http::header::{CONTENT_RANGE, IF_RANGE, RANGE};
use ureq::http::{HeaderMap, StatusCode};

pub use speed::Speed;

const REPORT_EVERY: Duration = Duration::from_millis(250);
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct Request {
    pub url: String,
    /// Where the finished, checked file goes. Until then it is `<dest>.part`.
    pub dest: PathBuf,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Progress(Progress),
    /// The connection was lost. It is retried until it works or is stopped.
    Waiting,
    Verifying,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    pub bytes_per_sec: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ready,
    /// Stopped on request. What was fetched stays on disk.
    Stopped,
}

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("the server answered {0}")]
    Http(u16),
    #[error("the file did not match its hash, twice")]
    Hash,
    #[error("can't write the file: {0}")]
    Disk(#[from] io::Error),
}

/// Stops a download from another thread.
#[derive(Clone, Debug, Default)]
pub struct StopToken(Arc<AtomicBool>);

impl StopToken {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// How one attempt to fetch the rest of the file ended.
enum Attempt {
    Complete,
    Stopped,
    ConnectionLost,
}

pub struct Client {
    agent: Agent,
    /// Asked before and during a download. A `false` counts as a lost connection.
    may_connect: Box<dyn Fn() -> bool>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new(|| true)
    }
}

impl Client {
    /// `may_connect` tells whether the connection in use is one that downloads may use.
    pub fn new(may_connect: impl Fn() -> bool + 'static) -> Self {
        let config = Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            // A connection that goes quiet counts as lost.
            .timeout_per_read(Some(Duration::from_secs(20)))
            .build();
        Self { agent: config.into(), may_connect: Box::new(may_connect) }
    }

    /// Fetches, checks and moves the file into place, retrying until done or stopped.
    pub fn download(
        &self,
        req: &Request,
        stop: &StopToken,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Outcome, DownloadError> {
        let part = part_path(&req.dest);
        let mut damaged_before = false;
        loop {
            if !self.fetch_all(req, &part, stop, on_event)? {
                return Ok(Outcome::Stopped);
            }
            on_event(Event::Verifying);
            match sha256(&part, stop)? {
                None => return Ok(Outcome::Stopped),
                Some(hash) if hash.eq_ignore_ascii_case(&req.sha256) => {
                    fs::rename(&part, &req.dest)?;
                    return Ok(Outcome::Ready);
                }
                Some(_) => fs::remove_file(&part)?,
            }
            if damaged_before {
                return Err(DownloadError::Hash);
            }
            damaged_before = true;
        }
    }

    /// A small text file, such as an API reply. `None` if it can't be reached.
    pub fn text(&self, url: &str) -> Option<String> {
        let mut response = self.agent.get(url).call().ok()?;
        (response.status() == StatusCode::OK).then(|| response.body_mut().read_to_string().ok())?
    }

    /// Returns `false` if stopped.
    fn fetch_all(
        &self,
        req: &Request,
        part: &Path,
        stop: &StopToken,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<bool, DownloadError> {
        let mut speed = Speed::default();
        let mut etag = None;
        let mut delay = FIRST_RETRY;
        loop {
            while !(self.may_connect)() {
                on_event(Event::Waiting);
                if !sleep(FIRST_RETRY, stop) {
                    return Ok(false);
                }
            }
            let before = size_of(part);
            match self.fetch_rest(req, part, &mut etag, stop, &mut speed, on_event)? {
                Attempt::Complete => return Ok(true),
                Attempt::Stopped => return Ok(false),
                Attempt::ConnectionLost => {}
            }
            // Some bytes arrived, so the connection was fine until just now.
            if size_of(part) > before {
                delay = FIRST_RETRY;
            }
            on_event(Event::Waiting);
            if !sleep(delay, stop) {
                return Ok(false);
            }
            delay = (delay * 2).min(LAST_RETRY);
        }
    }

    fn fetch_rest(
        &self,
        req: &Request,
        part: &Path,
        etag: &mut Option<String>,
        stop: &StopToken,
        speed: &mut Speed,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Attempt, DownloadError> {
        if stop.is_stopped() {
            return Ok(Attempt::Stopped);
        }
        let mut have = size_of(part);
        if have == req.size {
            return Ok(Attempt::Complete);
        }
        if have > req.size {
            fs::remove_file(part)?;
            have = 0;
        }

        let mut call = self.agent.get(&req.url);
        if have > 0 {
            call = call.header(RANGE, format!("bytes={have}-"));
            if let Some(tag) = etag.as_ref() {
                call = call.header(IF_RANGE, tag);
            }
        }
        let Ok(response) = call.call() else { return Ok(Attempt::ConnectionLost) };
        let resumed = match response.status() {
            StatusCode::PARTIAL_CONTENT if range_start(response.headers()) == Some(have) => true,
            // The whole file again: the server ignored the range, or the file changed.
            StatusCode::OK => false,
            StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE => {
                let _ = fs::remove_file(part);
                return Ok(Attempt::ConnectionLost);
            }
            // Busy or broken for now, so worth another try.
            s if s.is_server_error() || matches!(s.as_u16(), 408 | 429) => {
                return Ok(Attempt::ConnectionLost);
            }
            s => return Err(DownloadError::Http(s.as_u16())),
        };
        *etag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            // Weak tags aren't allowed in If-Range.
            .filter(|v| !v.starts_with("W/"))
            .map(str::to_owned);

        let mut file =
            OpenOptions::new().create(true).append(resumed).write(true).truncate(!resumed).open(part)?;
        let mut done = if resumed { have } else { 0 };
        let mut body = response.into_body().into_reader();
        let mut buffer = vec![0; 64 * 1024];
        let mut reported: Option<Instant> = None;
        while done < req.size {
            if stop.is_stopped() {
                return Ok(Attempt::Stopped);
            }
            let n = match body.read(&mut buffer) {
                Ok(0) | Err(_) => return Ok(Attempt::ConnectionLost),
                Ok(n) => n,
            };
            // A server that sends too much must not fill the disk.
            let n = n.min((req.size - done) as usize);
            file.write_all(&buffer[..n])?;
            done += n as u64;
            speed.add(n as u64);
            if done == req.size || reported.is_none_or(|t| t.elapsed() >= REPORT_EVERY) {
                on_event(Event::Progress(Progress {
                    done,
                    total: req.size,
                    bytes_per_sec: speed.bytes_per_sec(),
                }));
                reported = Some(Instant::now());
                if done < req.size && !(self.may_connect)() {
                    return Ok(Attempt::ConnectionLost);
                }
            }
        }
        file.sync_all()?;
        Ok(Attempt::Complete)
    }
}

pub fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_owned();
    name.push(".part");
    name.into()
}

/// Bytes already on disk for this download.
pub fn downloaded(dest: &Path) -> u64 {
    size_of(&part_path(dest))
}

/// How much more space is needed to fetch the rest and keep 20% of the file's
/// size spare, or `None` if there is enough.
pub fn missing_space(dest: &Path, size: u64) -> io::Result<Option<u64>> {
    let folder = dest.parent().unwrap_or(Path::new("."));
    let needed = (size + size / 5).saturating_sub(downloaded(dest));
    let free = fs4::available_space(folder)?;
    Ok((needed > free).then(|| needed - free))
}

fn size_of(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |m| m.len())
}

/// The first byte in `Content-Range: bytes 100-199/200`.
fn range_start(headers: &HeaderMap) -> Option<u64> {
    let value = headers.get(CONTENT_RANGE)?.to_str().ok()?;
    value.strip_prefix("bytes ")?.split('-').next()?.parse().ok()
}

/// `None` if stopped.
fn sha256(path: &Path, stop: &StopToken) -> io::Result<Option<String>> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        if stop.is_stopped() {
            return Ok(None);
        }
        match file.read(&mut buffer)? {
            0 => break,
            n => hasher.update(&buffer[..n]),
        }
    }
    Ok(Some(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()))
}

/// Returns `false` if stopped.
fn sleep(time: Duration, stop: &StopToken) -> bool {
    let end = Instant::now() + time;
    while Instant::now() < end {
        if stop.is_stopped() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    !stop.is_stopped()
}
