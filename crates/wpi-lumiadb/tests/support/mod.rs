//! A small HTTP/1.1 server on the loopback for the tests: enough of `HEAD`
//! and ranged `GET` to serve files from memory or disk, and faults on
//! request.

#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// What a path serves.
#[derive(Debug, Clone)]
pub enum Content {
    /// Bytes in memory.
    Memory(Arc<Vec<u8>>),
    /// A file on disk, read where it is asked for.
    File(PathBuf),
}

impl Content {
    fn len(&self) -> u64 {
        match self {
            Content::Memory(data) => data.len() as u64,
            Content::File(path) => std::fs::metadata(path).unwrap().len(),
        }
    }
}

/// Something the server does wrong, once, to the next request that fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Sends this many bytes of the body and closes the connection.
    CutAfter(u64),
    /// Answers 200 with the whole file instead of the range.
    Full,
    /// Sends the range this many bytes further on, and says so.
    ShiftRange(u64),
    /// Answers with this status and no body.
    Status(u16),
    /// Answers 503 with `Retry-After` of this many seconds.
    RetryAfter(u64),
}

/// Which requests a fault is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The next `GET`.
    AnyGet,
    /// The next `HEAD`.
    AnyHead,
    /// The next `GET` of a range that starts here.
    RangeFrom(u64),
}

/// A request that arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// `GET` or `HEAD`.
    pub method: String,
    /// The path, with the query.
    pub path: String,
    /// The range that was asked for: first and last byte, the last one
    /// `None` for an open end.
    pub range: Option<(u64, Option<u64>)>,
    /// The `User-Agent`.
    pub user_agent: Option<String>,
}

#[derive(Default)]
struct State {
    files: Mutex<HashMap<String, Content>>,
    faults: Mutex<VecDeque<(Target, Fault)>>,
    log: Mutex<Vec<Request>>,
    no_ranges: AtomicBool,
    corrupt_at: Mutex<Option<u64>>,
    body_bytes: AtomicU64,
}

/// The server. It runs until the test process ends.
pub struct Server {
    base: String,
    state: Arc<State>,
}

impl Server {
    /// Starts a server on a free port of 127.0.0.1.
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let state = Arc::new(State::default());
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let state = Arc::clone(&shared);
                std::thread::spawn(move || serve(stream, &state));
            }
        });
        Server { base, state }
    }

    /// The address of a path, which has no leading slash.
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// The address that the paths start with, ending with a slash.
    pub fn base(&self) -> &str {
        &self.base
    }

    /// Serves `content` at `path` (no leading slash).
    pub fn add(&self, path: &str, content: Content) {
        self.state
            .files
            .lock()
            .unwrap()
            .insert(format!("/{path}"), content);
    }

    /// Serves bytes at `path`.
    pub fn add_bytes(&self, path: &str, data: Vec<u8>) {
        self.add(path, Content::Memory(Arc::new(data)));
    }

    /// Does `fault` once, to the next request that `target` fits.
    pub fn fault(&self, target: Target, fault: Fault) {
        self.state.faults.lock().unwrap().push_back((target, fault));
    }

    /// Whether faults are still waiting.
    pub fn faults_left(&self) -> usize {
        self.state.faults.lock().unwrap().len()
    }

    /// Stops sending `Accept-Ranges` and ignores `Range`.
    pub fn without_ranges(&self) {
        self.state.no_ranges.store(true, Ordering::SeqCst);
    }

    /// Flips the bits of the byte at this offset of every file it sends.
    pub fn corrupt_at(&self, offset: u64) {
        *self.state.corrupt_at.lock().unwrap() = Some(offset);
    }

    /// The requests so far.
    pub fn requests(&self) -> Vec<Request> {
        self.state.log.lock().unwrap().clone()
    }

    /// Forgets the requests so far.
    pub fn clear_requests(&self) {
        self.state.log.lock().unwrap().clear();
    }

    /// The body bytes sent so far.
    pub fn body_bytes(&self) -> u64 {
        self.state.body_bytes.load(Ordering::SeqCst)
    }
}

fn parse_range(value: &str) -> Option<(u64, Option<u64>)> {
    let (first, last) = value.trim().strip_prefix("bytes=")?.split_once('-')?;
    let first = first.trim().parse().ok()?;
    let last = match last.trim() {
        "" => None,
        last => Some(last.parse().ok()?),
    };
    Some((first, last))
}

fn take_fault(state: &State, request: &Request) -> Option<Fault> {
    let mut faults = state.faults.lock().unwrap();
    let position = faults.iter().position(|(target, _)| match target {
        Target::AnyGet => request.method == "GET",
        Target::AnyHead => request.method == "HEAD",
        Target::RangeFrom(first) => {
            request.method == "GET" && request.range.is_some_and(|(at, _)| at == *first)
        }
    })?;
    faults.remove(position).map(|(_, fault)| fault)
}

fn serve(stream: TcpStream, state: &State) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut out = stream;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_owned();
        let path = parts.next().unwrap_or_default().to_owned();
        let mut headers = HashMap::new();
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header).unwrap_or(0) == 0 {
                return;
            }
            let header = header.trim_end();
            if header.is_empty() {
                break;
            }
            if let Some((name, value)) = header.split_once(':') {
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
            }
        }
        let request = Request {
            method,
            path: path.clone(),
            range: headers.get("range").and_then(|value| parse_range(value)),
            user_agent: headers.get("user-agent").cloned(),
        };
        state.log.lock().unwrap().push(request.clone());
        let fault = take_fault(state, &request);
        if !answer(&mut out, state, &request, fault) {
            let _ = out.shutdown(Shutdown::Both);
            return;
        }
    }
}

/// Writes the answer. `false` when the connection has to be closed.
fn answer(out: &mut TcpStream, state: &State, request: &Request, fault: Option<Fault>) -> bool {
    let empty = |out: &mut TcpStream, status: &str, extra: &str| {
        write!(out, "HTTP/1.1 {status}\r\nContent-Length: 0\r\n{extra}\r\n").is_ok()
    };
    match fault {
        Some(Fault::Status(code)) => return empty(out, &format!("{code} Fault"), ""),
        Some(Fault::RetryAfter(seconds)) => {
            return empty(
                out,
                "503 Service Unavailable",
                &format!("Retry-After: {seconds}\r\n"),
            );
        }
        _ => {}
    }

    let path = request.path.split('?').next().unwrap_or_default();
    let content = state.files.lock().unwrap().get(path).cloned();
    let Some(content) = content else {
        return empty(out, "404 Not Found", "");
    };
    let length = content.len();
    let ranges = !state.no_ranges.load(Ordering::SeqCst);
    let accept = if ranges {
        "Accept-Ranges: bytes\r\n"
    } else {
        ""
    };

    if request.method == "HEAD" {
        return write!(
            out,
            "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n{accept}ETag: \"test\"\r\n\r\n"
        )
        .is_ok();
    }

    let range = request
        .range
        .filter(|_| ranges && fault != Some(Fault::Full))
        .map(|(first, last)| {
            let last = last.unwrap_or(length - 1).min(length - 1);
            (first, last)
        });
    let (status, first, last, extra) = match range {
        Some((first, last)) if first < length && first <= last => {
            let shift = match fault {
                Some(Fault::ShiftRange(shift)) => shift,
                _ => 0,
            };
            let first = (first + shift).min(last);
            (
                "206 Partial Content",
                first,
                last,
                format!("Content-Range: bytes {first}-{last}/{length}\r\n"),
            )
        }
        Some(_) => {
            return empty(
                out,
                "416 Range Not Satisfiable",
                &format!("Content-Range: bytes */{length}\r\n"),
            );
        }
        None => ("200 OK", 0, length - 1, String::new()),
    };
    let count = last - first + 1;
    if write!(
        out,
        "HTTP/1.1 {status}\r\nContent-Length: {count}\r\n{accept}{extra}\r\n"
    )
    .is_err()
    {
        return false;
    }

    let send = match fault {
        Some(Fault::CutAfter(bytes)) => bytes.min(count),
        _ => count,
    };
    let corrupt_at = *state.corrupt_at.lock().unwrap();
    if send_body(out, state, &content, first, send, corrupt_at).is_err() {
        return false;
    }
    send == count
}

fn send_body(
    out: &mut TcpStream,
    state: &State,
    content: &Content,
    first: u64,
    count: u64,
    corrupt_at: Option<u64>,
) -> std::io::Result<()> {
    let mut buffer = vec![0u8; 64 * 1024];
    let mut file = match content {
        Content::File(path) => {
            let mut file = File::open(path)?;
            file.seek(SeekFrom::Start(first))?;
            Some(file)
        }
        Content::Memory(_) => None,
    };
    let mut at = first;
    while at < first + count {
        let now = (buffer.len() as u64).min(first + count - at) as usize;
        match (&mut file, content) {
            (Some(file), _) => file.read_exact(&mut buffer[..now])?,
            (None, Content::Memory(data)) => {
                buffer[..now].copy_from_slice(&data[at as usize..at as usize + now]);
            }
            (None, Content::File(_)) => unreachable!(),
        }
        if let Some(offset) = corrupt_at
            && offset >= at
            && offset < at + now as u64
        {
            buffer[(offset - at) as usize] ^= 0xFF;
        }
        out.write_all(&buffer[..now])?;
        state.body_bytes.fetch_add(now as u64, Ordering::SeqCst);
        at += now as u64;
    }
    out.flush()
}

/// Bytes that look random enough that a misplaced range shows.
pub fn pattern(length: usize) -> Vec<u8> {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}
