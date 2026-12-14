//! Complete downloads, in segments over a few connections, that go on
//! where they stopped.
//!
//! Ported from `HttpDownloader.HttpDownload` and `DownloadSegments` of
//! `HttpDownloader.cs`, as far as LumiaDB needs them. The file is fetched in
//! segments of 32 MiB, four at a time, and each segment is written at its
//! place in the part file `<name>.dlPart`. The map file `<name>.dlPart.map`
//! next to it lists the segments that are complete; a segment is only
//! listed after its data was flushed to disk, so that after a crash or a
//! Ctrl+C the map never claims more than the file has. The next attempt
//! only fetches the segments that the map does not list. A server that
//! does not send parts of a file gets the file fetched front to back into
//! `<name>.dlTmp`, as in the original.
//!
//! Left out, because only Microsoft's old servers needed it: decrypting
//! downloads, expiring links that are asked for again, and lists of hashes
//! that come with the files (SHA-1 or SHA-256 per file). The original has a
//! queue of several files with a progress for all of them; here one call is
//! one file. The original marks the part file sparse on Windows; that needs
//! a system call that this crate does not make, so the file is only set to
//! its full size.
//!
//! The original does not check what LumiaDB sends: the screen that
//! downloads turns the hash check off, and LumiaDB has no hashes to give.
//! An FFU image carries its own: a SHA-256 for every chunk after the
//! security header. So a finished FFU image is checked against those before
//! it gets its final name, and a mismatch is reported as a damaged download.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use wpi_ffu::Ffu;

use crate::http::{self, ByteRange, HttpClient, Limits};
use crate::{Error, Result, file_name_from_url};

/// A file is fetched in segments of this size.
pub const SEGMENT_SIZE: u64 = 32 * 1024 * 1024;
/// Segments that are fetched at the same time.
pub const CONNECTIONS_PER_FILE: usize = 4;
/// How often a segment is tried again after a failure in a row.
pub const SEGMENT_RETRIES: u32 = 5;
/// The pause after a failure, times the number of failures in a row.
pub const RETRY_DELAY: Duration = Duration::from_millis(500);
/// The shortest time between two progress reports.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);
/// A connection that sends nothing for this long is given up.
///
/// The original restarts this limit at every read. `ureq` has no limit
/// between two reads, only one for the whole body; so a request gets this
/// long for its headers and this long for its body. When the body is not
/// complete by then, the rest is asked for in a new request. That costs a
/// request every 30 seconds on a slow line and finds a connection that
/// stopped within 30 seconds, as the original does.
pub const STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// The extension of a download that is written front to back.
pub const TEMP_EXTENSION: &str = ".dlTmp";
/// The extension of a download in segments.
pub const PART_EXTENSION: &str = ".dlPart";
/// The extension of the map of a download in segments, after
/// [`PART_EXTENSION`].
pub const MAP_EXTENSION: &str = ".map";
const BUFFER_SIZE: usize = 65_536;

/// What a progress report is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Bytes of the file that are there, of the size of the file (0 when
    /// the server does not say).
    Downloading,
    /// Bytes of an FFU image that were checked, of those to check.
    Verifying,
}

/// A function that gets progress reports: the phase, what is done and the
/// total. It is called from several threads.
pub type Progress<'a> = &'a (dyn Fn(Phase, u64, u64) + Sync);

/// How a download is done.
#[derive(Clone, Copy)]
pub struct Options<'a> {
    /// Gets progress reports, at most every [`PROGRESS_INTERVAL`] while
    /// downloading.
    pub progress: Option<Progress<'a>>,
    /// Stops the download when set. What arrived stays, and the next
    /// attempt goes on from there.
    pub cancel: Option<&'a AtomicBool>,
    /// Checks a finished FFU image (a file whose name ends with `.ffu`)
    /// against the hashes in its security header. On by default.
    pub verify_ffu: bool,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Options {
            progress: None,
            cancel: None,
            verify_ffu: true,
        }
    }
}

impl std::fmt::Debug for Options<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("progress", &self.progress.is_some())
            .field("cancel", &self.cancel)
            .field("verify_ffu", &self.verify_ffu)
            .finish()
    }
}

impl Options<'_> {
    fn report(&self, phase: Phase, done: u64, total: u64) {
        if let Some(progress) = self.progress {
            progress(phase, done, total);
        }
    }
}

/// How a download ended, when it did not fail on this computer.
#[derive(Debug)]
pub enum Outcome {
    /// The file is complete at this path.
    Completed(PathBuf),
    /// The server does not have the file (it answered 401, 403 or 404).
    Expired,
    /// The file could not be fetched: the server could not be reached, or
    /// a segment failed too often. What arrived stays for the next attempt.
    Failed(Error),
}

/// The text that the original shows for a download that ended as
/// [`Outcome::Expired`].
pub fn expired_text(name: &str) -> String {
    format!("Error: \"{name}\" is not on the server.")
}

/// The text that the original shows for a download that ended as
/// [`Outcome::Failed`].
pub fn failed_text(name: &str) -> String {
    format!(
        "Error: \"{name}\" could not be downloaded. Start the download again to go on where it stopped."
    )
}

fn with_extension(path: &Path, extension: &str) -> PathBuf {
    let mut text = path.as_os_str().to_owned();
    text.push(extension);
    PathBuf::from(text)
}

fn length_of(path: &Path) -> Result<u64> {
    std::fs::metadata(path)
        .map(|metadata| metadata.len())
        .map_err(|source| Error::io(path, source))
}

fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(Error::io(path, source)),
    }
}

fn rename(from: &Path, to: &Path) -> Result<()> {
    std::fs::rename(from, to).map_err(|source| Error::io(to, source))
}

/// Downloads the file at `url` into `folder`, under the name at the end of
/// the address. Blocks until it is done.
///
/// A file of that name that is there already counts as downloaded. Errors
/// are problems on this computer (disk, a stop on request, a damaged FFU
/// image); what the network or the server did is in the [`Outcome`].
pub fn download(
    client: &dyn HttpClient,
    url: &str,
    folder: &Path,
    options: &Options<'_>,
) -> Result<Outcome> {
    let name = file_name_from_url(url)?;
    let file_path = folder.join(&name);
    let temp_path = with_extension(&file_path, TEMP_EXTENSION);
    let part_path = with_extension(&file_path, PART_EXTENSION);
    let map_path = with_extension(&part_path, MAP_EXTENSION);
    let verify = options.verify_ffu && is_ffu_name(&name);

    // A finished download needs nothing from the server.
    if file_path.is_file() && !temp_path.exists() {
        return Ok(Outcome::Completed(file_path));
    }

    let head = match http::head(
        client,
        url,
        Limits::steps(STALL_TIMEOUT, None),
        options.cancel,
    ) {
        Ok(head) => head,
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(error) => return Ok(Outcome::Failed(error)),
    };
    if !http::is_success(head.status) {
        return Ok(match http::status_error(url, head.status) {
            Error::NotFound { .. } => Outcome::Expired,
            error => Outcome::Failed(error),
        });
    }
    let size = head.content_length.filter(|size| *size > 0);

    // A complete file and a front-to-back download of the same name: keep
    // the one that has the size of the file.
    if temp_path.is_file() && file_path.is_file() {
        if Some(length_of(&temp_path)?) == size {
            remove(&file_path)?;
        } else if Some(length_of(&file_path)?) == size {
            remove(&temp_path)?;
        } else {
            remove(&file_path)?;
        }
    }
    if temp_path.is_file() {
        let length = length_of(&temp_path)?;
        if Some(length) == size {
            // It may have stopped just before the rename.
            return finish(&temp_path, &file_path, &name, verify, options);
        } else if size.is_some_and(|size| length > size) {
            remove(&temp_path)?;
        }
        // A shorter file is the start of the download. The segments below
        // take it over.
    }
    if file_path.is_file() {
        return Ok(Outcome::Completed(file_path));
    }

    std::fs::create_dir_all(folder).map_err(|source| Error::io(folder, source))?;

    let Some(size) = size.filter(|_| head.accepts_ranges) else {
        // A way to fetch a range is missing, so everything is fetched from
        // the start.
        return match front_to_back(client, url, &temp_path, options)? {
            None => finish(&temp_path, &file_path, &name, verify, options),
            Some(outcome) => Ok(outcome),
        };
    };

    match download_segments(
        client, url, &part_path, &map_path, &temp_path, size, options,
    )? {
        None => finish(&part_path, &file_path, &name, verify, options),
        Some(outcome) => Ok(outcome),
    }
}

fn is_ffu_name(name: &str) -> bool {
    name.len() >= 4
        && name.is_char_boundary(name.len() - 4)
        && name[name.len() - 4..].eq_ignore_ascii_case(".ffu")
}

/// Checks a finished file when it is an FFU image and gives it its final
/// name.
fn finish(
    from: &Path,
    to: &Path,
    name: &str,
    verify: bool,
    options: &Options<'_>,
) -> Result<Outcome> {
    if verify && !verify_ffu(from, options.progress, options.cancel)? {
        // Which part is bad cannot be told, so it all goes, as in the
        // original when a hash does not match.
        remove(from)?;
        return Err(Error::Damaged {
            file: name.to_owned(),
        });
    }
    rename(from, to)?;
    Ok(Outcome::Completed(to.to_path_buf()))
}

/// Checks a complete FFU image against the hashes in its security header.
/// `false` when a hash differs or the file is not a complete FFU image.
/// `progress` gets [`Phase::Verifying`] reports.
pub fn verify_ffu(
    path: &Path,
    progress: Option<Progress<'_>>,
    cancel: Option<&AtomicBool>,
) -> Result<bool> {
    let ffu = match Ffu::open(path) {
        Ok(ffu) => ffu,
        Err(wpi_ffu::Error::Io(source)) => return Err(Error::io(path, source)),
        Err(_) => return Ok(false),
    };
    if ffu.is_partial() {
        return Ok(false);
    }
    let chunk_size = ffu.chunk_size();
    let start = ffu.security_header().len() as u64;
    let end = ffu.total_size();
    let total = end - start;

    let mut file = File::open(path).map_err(|source| Error::io(path, source))?;
    file.seek(SeekFrom::Start(start))
        .map_err(|source| Error::io(path, source))?;
    let mut buffer = vec![0u8; (chunk_size * 64) as usize];
    let mut at = start;
    while at < end {
        http::check(cancel)?;
        let now = (buffer.len() as u64).min(end - at) as usize;
        file.read_exact(&mut buffer[..now])
            .map_err(|source| Error::io(path, source))?;
        match ffu.verify_chunks(at, &buffer[..now]) {
            Ok(true) => {}
            Ok(false) | Err(wpi_ffu::Error::NotOnChunkBoundary) => return Ok(false),
            Err(error) => return Err(error.into()),
        }
        at += now as u64;
        if let Some(progress) = progress {
            progress(Phase::Verifying, at - start, total);
        }
    }
    Ok(true)
}

/// Fetches the whole file into `temp` with one request. `None` when it is
/// complete.
fn front_to_back(
    client: &dyn HttpClient,
    url: &str,
    temp: &Path,
    options: &Options<'_>,
) -> Result<Option<Outcome>> {
    // There is no way to go on later, so the body gets no time limit.
    let mut response = match http::get(
        client,
        url,
        None,
        Limits::steps(STALL_TIMEOUT, None),
        options.cancel,
    ) {
        Ok(response) => response,
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(error) => return Ok(Some(Outcome::Failed(error))),
    };
    if !http::is_success(response.status) {
        return Ok(Some(match http::status_error(url, response.status) {
            Error::NotFound { .. } => Outcome::Expired,
            error => Outcome::Failed(error),
        }));
    }
    let total = response.content_length.unwrap_or(0);
    let mut out = File::create(temp).map_err(|source| Error::io(temp, source))?;
    let mut buffer = vec![0u8; BUFFER_SIZE];
    let mut received = 0u64;
    let mut last_report = Instant::now();
    options.report(Phase::Downloading, 0, total);
    loop {
        http::check(options.cancel)?;
        let read = match response.body.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) => return Ok(Some(Outcome::Failed(http::unreachable(url, &error)))),
        };
        out.write_all(&buffer[..read])
            .map_err(|source| Error::io(temp, source))?;
        received += read as u64;
        if last_report.elapsed() >= PROGRESS_INTERVAL {
            last_report = Instant::now();
            options.report(Phase::Downloading, received, total);
        }
    }
    out.sync_all().map_err(|source| Error::io(temp, source))?;
    if response
        .content_length
        .is_some_and(|length| length != received)
    {
        return Ok(Some(Outcome::Failed(Error::CutOff)));
    }
    options.report(Phase::Downloading, received, total);
    Ok(None)
}

/// The first line of the map: the size of the file and the size of a
/// segment.
fn map_header(size: u64) -> String {
    format!("segments {size} {SEGMENT_SIZE};")
}

fn map_entry(index: u64) -> String {
    format!("{index};\n")
}

fn write_map(path: &Path, size: u64, finished: impl Iterator<Item = u64>) -> Result<()> {
    let mut text = map_header(size);
    text.push('\n');
    for index in finished {
        text.push_str(&map_entry(index));
    }
    std::fs::write(path, text).map_err(|source| Error::io(path, source))
}

/// The segments that the map lists as complete. `None` when there is no
/// map for a file of this size, which means nothing of the part file can
/// be trusted.
fn read_map(path: &Path, size: u64, segment_count: u64) -> Option<Vec<bool>> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.split('\n');
    if lines.next()?.trim() != map_header(size) {
        return None;
    }
    let mut done = vec![false; segment_count as usize];
    for line in lines {
        // A line without its semicolon was cut off while it was written.
        let entry = line.trim();
        if let Some(number) = entry.strip_suffix(';')
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
            && let Ok(index) = number.parse::<u64>()
            && index < segment_count
        {
            done[index as usize] = true;
        }
    }
    Some(done)
}

/// Why the segments stopped.
enum Stop {
    Expired,
    Failed(Error),
    Local(Error),
}

/// What the workers share.
struct Shared<'a> {
    client: &'a dyn HttpClient,
    url: &'a str,
    size: u64,
    options: &'a Options<'a>,
    file: Mutex<File>,
    part_path: &'a Path,
    map_path: &'a Path,
    pending: Mutex<VecDeque<u64>>,
    done: Mutex<Vec<bool>>,
    stop_reason: Mutex<Option<Stop>>,
    stop: AtomicBool,
    received: AtomicU64,
    last_report: Mutex<Instant>,
}

impl Shared<'_> {
    fn segment(&self, index: u64) -> (u64, u64) {
        let start = index * SEGMENT_SIZE;
        (start, (start + SEGMENT_SIZE).min(self.size) - 1)
    }

    fn fail(&self, reason: Stop) {
        self.stop_reason
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_or_insert(reason);
        self.stop.store(true, Ordering::Relaxed);
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || http::check(self.options.cancel).is_err()
    }

    fn add(&self, count: u64) {
        let total = self.received.fetch_add(count, Ordering::Relaxed) + count;
        if let Ok(mut last) = self.last_report.try_lock()
            && last.elapsed() >= PROGRESS_INTERVAL
        {
            *last = Instant::now();
            self.options.report(Phase::Downloading, total, self.size);
        }
    }

    fn write_at(&self, position: u64, data: &[u8]) -> Result<()> {
        let mut file = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        file.seek(SeekFrom::Start(position))
            .and_then(|_| file.write_all(data))
            .map_err(|source| Error::io(self.part_path, source))
    }

    /// One request for what is left of a segment. Moves `position` on for
    /// what arrived, also when it fails later.
    fn fetch(
        &self,
        position: &mut u64,
        last: u64,
        buffer: &mut [u8],
        failures: &mut u32,
    ) -> Result<()> {
        let mut response = http::get(
            self.client,
            self.url,
            Some(ByteRange {
                first: *position,
                last,
            }),
            Limits::steps(STALL_TIMEOUT, Some(STALL_TIMEOUT)),
            self.options.cancel,
        )?;
        // Anything but exactly the range that was asked for would end up at
        // the wrong place in the file.
        http::check_range(self.url, &response, *position, Some(self.size))?;
        while *position <= last {
            if self.stopped() {
                return Err(Error::Cancelled);
            }
            let want = (buffer.len() as u64).min(last - *position + 1) as usize;
            let read = response
                .body
                .read(&mut buffer[..want])
                .map_err(|error| http::unreachable(self.url, &error))?;
            if read == 0 {
                return Err(Error::CutOff);
            }
            self.write_at(*position, &buffer[..read])?;
            *position += read as u64;
            *failures = 0;
            self.add(read as u64);
        }
        Ok(())
    }

    fn work(&self) {
        let mut buffer = vec![0u8; BUFFER_SIZE];
        while !self.stopped() {
            let Some(index) = self
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .pop_front()
            else {
                return;
            };
            let (mut position, last) = self.segment(index);
            // What arrived stays when a request is repeated.
            let mut failures = 0;
            while position <= last {
                match self.fetch(&mut position, last, &mut buffer, &mut failures) {
                    Ok(()) => {}
                    Err(Error::Cancelled) => return,
                    Err(Error::NotFound { .. }) => return self.fail(Stop::Expired),
                    Err(error @ Error::Io { .. }) => return self.fail(Stop::Local(error)),
                    Err(error) => {
                        if self.stopped() {
                            return;
                        }
                        failures += 1;
                        if failures > SEGMENT_RETRIES {
                            return self.fail(Stop::Failed(error));
                        }
                        if http::sleep(RETRY_DELAY * failures, self.options.cancel).is_err() {
                            return;
                        }
                    }
                }
            }

            // The data goes to disk before the map says so. After a power
            // cut the map must not claim more than the file has.
            let flushed = self
                .file
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .sync_data()
                .map_err(|source| Error::io(self.part_path, source));
            let listed = flushed.and_then(|()| {
                let mut done = self
                    .done
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                done[index as usize] = true;
                OpenOptions::new()
                    .append(true)
                    .open(self.map_path)
                    .and_then(|mut map| map.write_all(map_entry(index).as_bytes()))
                    .map_err(|source| Error::io(self.map_path, source))
            });
            if let Err(error) = listed {
                return self.fail(Stop::Local(error));
            }
        }
    }
}

/// Downloads the file in segments, a few at a time, and writes each segment
/// at its place in the part file. One connection after the other is much
/// slower than what the server and the line can do. `None` when the part
/// file is complete.
fn download_segments(
    client: &dyn HttpClient,
    url: &str,
    part_path: &Path,
    map_path: &Path,
    front_to_back_path: &Path,
    size: u64,
    options: &Options<'_>,
) -> Result<Option<Outcome>> {
    let segment_count = size.div_ceil(SEGMENT_SIZE);

    // A download that was written front to back has everything up to its
    // length.
    if !part_path.exists() && front_to_back_path.is_file() {
        let have = length_of(front_to_back_path)?.min(size);
        rename(front_to_back_path, part_path)?;
        write_map(map_path, size, 0..have / SEGMENT_SIZE)?;
    }

    let done = if part_path.exists() {
        read_map(map_path, size, segment_count)
    } else {
        None
    };
    let done = match done {
        Some(done) => done,
        None => {
            write_map(map_path, size, std::iter::empty())?;
            vec![false; segment_count as usize]
        }
    };

    let mut received = 0;
    let mut pending = VecDeque::new();
    for (index, finished) in done.iter().enumerate() {
        let start = index as u64 * SEGMENT_SIZE;
        if *finished {
            received += (start + SEGMENT_SIZE).min(size) - start;
        } else {
            pending.push_back(index as u64);
        }
    }

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(part_path)
        .and_then(|file| file.set_len(size).map(|()| file))
        .map_err(|source| Error::io(part_path, source))?;
    options.report(Phase::Downloading, received, size);

    let workers = CONNECTIONS_PER_FILE.min(pending.len());
    let shared = Shared {
        client,
        url,
        size,
        options,
        file: Mutex::new(file),
        part_path,
        map_path,
        pending: Mutex::new(pending),
        done: Mutex::new(done),
        stop_reason: Mutex::new(None),
        stop: AtomicBool::new(false),
        received: AtomicU64::new(received),
        last_report: Mutex::new(Instant::now()),
    };
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| shared.work());
        }
    });

    http::check(options.cancel)?;
    let reason = shared
        .stop_reason
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match reason {
        Some(Stop::Expired) => return Ok(Some(Outcome::Expired)),
        Some(Stop::Failed(error)) => return Ok(Some(Outcome::Failed(error))),
        Some(Stop::Local(error)) => return Err(error),
        None => {}
    }
    let all_done = shared
        .done
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .all(|done| *done);
    if !all_done {
        return Ok(Some(Outcome::Failed(Error::CutOff)));
    }
    let file = shared
        .file
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    file.sync_all()
        .map_err(|source| Error::io(part_path, source))?;
    drop(file);
    remove(map_path)?;
    options.report(Phase::Downloading, size, size);
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_map_lists_complete_segments() {
        let folder = tempfile::tempdir().unwrap();
        let map = folder.path().join("a.ffu.dlPart.map");
        let size = 3 * SEGMENT_SIZE + 5;
        write_map(&map, size, [0, 2].into_iter()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&map).unwrap(),
            format!("segments {size} 33554432;\n0;\n2;\n")
        );
        assert_eq!(
            read_map(&map, size, 4),
            Some(vec![true, false, true, false])
        );
        // Another size: nothing can be trusted.
        assert_eq!(read_map(&map, size + 1, 4), None);
        assert_eq!(read_map(&folder.path().join("missing"), size, 4), None);

        // A line that was cut off, numbers out of range, other text.
        std::fs::write(
            &map,
            format!("segments {size} 33554432;\r\n1;\n3\n9;\n-1;\n+2;\n x;\n 3; \n"),
        )
        .unwrap();
        assert_eq!(
            read_map(&map, size, 4),
            Some(vec![false, true, false, true])
        );
    }

    #[test]
    fn ffu_names() {
        assert!(is_ffu_name("a.ffu"));
        assert!(is_ffu_name("RM1077.FFU"));
        assert!(!is_ffu_name("RM-1077.zip"));
        assert!(!is_ffu_name("ffu"));
        assert!(!is_ffu_name("é.ffuu"));
    }

    #[test]
    fn texts() {
        assert_eq!(
            expired_text("a.ffu"),
            "Error: \"a.ffu\" is not on the server."
        );
        assert!(failed_text("a.ffu").ends_with("to go on where it stopped."));
    }
}
