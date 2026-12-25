use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use core_download::*;
use sha2::{Digest, Sha256};

const SIZE: usize = 1_000_000;

#[derive(Clone, Copy)]
enum Reply {
    /// Closes the connection after this many bytes of the body.
    CutAfter(usize),
    Whole,
    IgnoreRange,
    Corrupt,
    Status(u16),
}

struct Server {
    url: String,
    /// The `Range` header of each request.
    ranges: Arc<Mutex<Vec<Option<String>>>>,
}

fn data() -> Vec<u8> {
    (0..SIZE).map(|i| (i * 31 % 251) as u8).collect()
}

/// Answers one request per entry, and then repeats the last one.
fn serve(replies: &'static [Reply]) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/model.gguf", listener.local_addr().unwrap());
    let ranges = Arc::new(Mutex::new(Vec::new()));
    let seen = ranges.clone();
    std::thread::spawn(move || {
        for (i, stream) in listener.incoming().enumerate() {
            let reply = replies[i.min(replies.len() - 1)];
            let range = answer(stream.unwrap(), reply);
            seen.lock().unwrap().push(range);
        }
    });
    Server { url, ranges }
}

fn answer(mut stream: TcpStream, reply: Reply) -> Option<String> {
    let mut range = None;
    for line in BufReader::new(stream.try_clone().unwrap()).lines() {
        let line = line.unwrap();
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: ") {
            range = Some(value.to_owned());
        }
        if line.is_empty() {
            break;
        }
    }
    let mut body = data();
    let from = match (&range, reply) {
        (_, Reply::IgnoreRange) | (None, _) => 0,
        (Some(r), _) => r.trim_start_matches("bytes=").trim_end_matches('-').parse().unwrap(),
    };
    let head = match reply {
        Reply::Status(code) => {
            let _ = write!(stream, "HTTP/1.1 {code} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return range;
        }
        Reply::Corrupt => {
            body[500] ^= 1;
            "200 OK".to_owned()
        }
        _ if from > 0 => format!("206 Partial Content\r\nContent-Range: bytes {from}-{}/{SIZE}", SIZE - 1),
        _ => "200 OK".to_owned(),
    };
    let body = &body[from..];
    let send = if let Reply::CutAfter(n) = reply { &body[..n.min(body.len())] } else { body };
    let _ = write!(
        stream,
        "HTTP/1.1 {head}\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(send);
    range
}

struct Case {
    dir: PathBuf,
    req: Request,
}

impl Case {
    fn new(name: &str, server: &Server) -> Self {
        let dir = std::env::temp_dir().join(format!("download-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sha256 = Sha256::digest(data()).iter().map(|b| format!("{b:02x}")).collect();
        let req = Request { url: server.url.clone(), dest: dir.join("m.gguf"), size: SIZE as u64, sha256 };
        Self { dir, req }
    }

    fn run(&self) -> (Result<Outcome, DownloadError>, Vec<Event>) {
        let mut events = Vec::new();
        let result = Client::default().download(&self.req, &StopToken::default(), &mut |e| events.push(e));
        (result, events)
    }

    fn finished(&self) -> bool {
        std::fs::read(&self.req.dest).is_ok_and(|d| d == data()) && !part_path(&self.req.dest).exists()
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_lost_connection_resumes_from_the_bytes_on_disk() {
    let server = serve(&[Reply::CutAfter(400_000), Reply::CutAfter(100_000), Reply::Whole]);
    let case = Case::new("resume", &server);
    let (result, events) = case.run();
    assert_eq!(result.unwrap(), Outcome::Ready);
    assert!(case.finished());
    assert!(events.contains(&Event::Waiting));
    let ranges = server.ranges.lock().unwrap().clone();
    assert_eq!(ranges[..2], [None, Some("bytes=400000-".to_owned())]);
}

#[test]
fn a_new_process_carries_on_with_the_part_file() {
    let server = serve(&[Reply::Whole]);
    let case = Case::new("restart", &server);
    std::fs::write(part_path(&case.req.dest), &data()[..700_000]).unwrap();
    assert_eq!(downloaded(&case.req.dest), 700_000);
    assert_eq!(case.run().0.unwrap(), Outcome::Ready);
    assert!(case.finished());
}

#[test]
fn starts_over_when_the_server_sends_the_whole_file() {
    let server = serve(&[Reply::IgnoreRange]);
    let case = Case::new("whole", &server);
    std::fs::write(part_path(&case.req.dest), vec![9; 5000]).unwrap();
    assert_eq!(case.run().0.unwrap(), Outcome::Ready);
    assert!(case.finished());
}

#[test]
fn a_damaged_file_is_fetched_once_more() {
    let server = serve(&[Reply::Corrupt, Reply::Whole]);
    let case = Case::new("once", &server);
    assert_eq!(case.run().0.unwrap(), Outcome::Ready);
    assert!(case.finished());
}

#[test]
fn a_file_damaged_twice_is_an_error_and_is_deleted() {
    let server = serve(&[Reply::Corrupt]);
    let case = Case::new("twice", &server);
    assert!(matches!(case.run().0, Err(DownloadError::Hash)));
    assert!(!case.req.dest.exists() && !part_path(&case.req.dest).exists());
}

#[test]
fn a_missing_file_fails_but_a_busy_server_is_retried() {
    let gone = serve(&[Reply::Status(404)]);
    assert!(matches!(Case::new("gone", &gone).run().0, Err(DownloadError::Http(404))));
    let busy = serve(&[Reply::Status(503), Reply::Whole]);
    let case = Case::new("busy", &busy);
    assert_eq!(case.run().0.unwrap(), Outcome::Ready);
}

#[test]
fn stopping_keeps_what_was_fetched() {
    let server = serve(&[Reply::CutAfter(300_000)]);
    let case = Case::new("stop", &server);
    let stop = StopToken::default();
    let result = Client::default().download(&case.req, &stop.clone(), &mut |e| {
        if e == Event::Waiting {
            stop.stop();
        }
    });
    assert_eq!(result.unwrap(), Outcome::Stopped);
    assert_eq!(downloaded(&case.req.dest), 300_000);
}

#[test]
fn space_check_counts_the_spare_fifth_and_what_is_already_there() {
    let dest = std::env::temp_dir().join("space-check.gguf");
    assert_eq!(missing_space(&dest, 1000).unwrap(), None);
    assert!(missing_space(&dest, 1 << 60).unwrap().is_some());
}

#[test]
fn it_waits_for_a_connection_it_may_use_and_carries_on() {
    let server = serve(&[Reply::Whole, Reply::Whole]);
    let case = Case::new("allowed", &server);
    let allowed = Arc::new(Mutex::new(false));
    let asked = allowed.clone();
    let mut events = Vec::new();
    let client = Client::new(move || *asked.lock().unwrap());
    let result = client.download(&case.req, &StopToken::default(), &mut |e| {
        *allowed.lock().unwrap() = true;
        events.push(e);
    });
    assert_eq!(result.unwrap(), Outcome::Ready);
    assert_eq!(events[0], Event::Waiting);
    assert!(case.finished());
}

#[test]
fn a_part_file_that_is_too_long_is_fetched_again() {
    let server = serve(&[Reply::Whole]);
    let case = Case::new("long", &server);
    std::fs::write(part_path(&case.req.dest), vec![9; SIZE + 1]).unwrap();
    assert_eq!(case.run().0.unwrap(), Outcome::Ready);
    assert!(case.finished());
    assert_eq!(server.ranges.lock().unwrap()[..], [None]);
}

#[test]
fn a_download_stopped_before_it_starts_asks_for_nothing() {
    let server = serve(&[Reply::Whole]);
    let case = Case::new("early", &server);
    let stop = StopToken::default();
    stop.stop();
    let result = Client::default().download(&case.req, &stop, &mut |_| {});
    assert_eq!(result.unwrap(), Outcome::Stopped);
    assert!(server.ranges.lock().unwrap().is_empty());
}
