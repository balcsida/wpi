//! A file on a web server, read by position with range requests.
//!
//! Ported from `RemoteFile` in `PartialFfuDownloader.cs`. What was fetched
//! is kept in memory, in blocks of 1 MiB. Blocks that follow each other are
//! asked for in one request of up to 8 blocks, and up to four requests run
//! at the same time. [`RemoteFile::stream`] gives a `Read + Seek` view that
//! [`wpi_ffu::Ffu::new`] can open: only what the image reader reads gets
//! fetched.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use crate::http::{self, ByteRange, HttpClient, Limits};
use crate::{Error, Result};

/// The size of a block.
pub const BLOCK_SIZE: u64 = 1024 * 1024;
/// The most blocks that one request asks for.
pub const BLOCKS_PER_REQUEST: u64 = 8;
/// The most requests at the same time.
pub const CONNECTIONS: usize = 4;
/// How often a request is tried before the fetch fails.
pub const ATTEMPTS: u32 = 4;
/// How long one request may take, from sending it to its last byte.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// The pause after a failed request, times the number of failures in a row.
const RETRY_DELAY: Duration = Duration::from_millis(500);

/// A file on a web server.
pub struct RemoteFile<'a> {
    client: &'a dyn HttpClient,
    url: String,
    length: u64,
    blocks: Mutex<HashMap<u64, Vec<u8>>>,
    bytes_fetched: AtomicU64,
    requests: AtomicU64,
    cancel: Option<&'a AtomicBool>,
}

impl std::fmt::Debug for RemoteFile<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteFile")
            .field("url", &self.url)
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

/// A run of blocks that is fetched with one request.
#[derive(Debug, Clone, Copy)]
struct Run {
    first: u64,
    count: u64,
}

impl<'a> RemoteFile<'a> {
    /// Asks the server for the size of the file. Fails with
    /// [`Error::RangesNotSupported`] when the server does not say that it
    /// sends parts of the file, or does not say how large it is.
    pub fn open(
        client: &'a dyn HttpClient,
        url: &str,
        cancel: Option<&'a AtomicBool>,
    ) -> Result<Self> {
        let head = http::head(client, url, Limits::whole(REQUEST_TIMEOUT), cancel)?;
        if !http::is_success(head.status) {
            return Err(http::status_error(url, head.status));
        }
        let length = match head.content_length {
            Some(length) if head.accepts_ranges && length > 0 => length,
            _ => return Err(Error::RangesNotSupported),
        };
        Ok(RemoteFile {
            client,
            url: url.to_owned(),
            length,
            blocks: Mutex::new(HashMap::new()),
            bytes_fetched: AtomicU64::new(0),
            requests: AtomicU64::new(0),
            cancel,
        })
    }

    /// The address of the file.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The size of the file.
    pub fn len(&self) -> u64 {
        self.length
    }

    /// Whether the file is empty. It never is: an empty file is refused by
    /// [`Self::open`].
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// How many bytes arrived so far.
    pub fn bytes_fetched(&self) -> u64 {
        self.bytes_fetched.load(Ordering::Relaxed)
    }

    /// How many range requests were sent so far.
    pub fn requests(&self) -> u64 {
        self.requests.load(Ordering::Relaxed)
    }

    fn lock_blocks(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Vec<u8>>> {
        self.blocks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn run_length(&self, run: Run) -> u64 {
        (run.count * BLOCK_SIZE).min(self.length - run.first * BLOCK_SIZE)
    }

    /// Makes sure the ranges, `(offset, length)` pairs, are in memory. What
    /// is missing is fetched, a few requests at a time. `progress` gets the
    /// bytes fetched by this call so far, and how many it will fetch.
    pub fn fetch(
        &self,
        ranges: &[(u64, u64)],
        progress: Option<&(dyn Fn(u64, u64) + Sync)>,
    ) -> Result<()> {
        let mut missing: Vec<u64> = {
            let blocks = self.lock_blocks();
            ranges
                .iter()
                .filter(|(_, length)| *length > 0)
                .flat_map(|&(offset, length)| {
                    let last = (offset + length - 1).min(self.length.saturating_sub(1));
                    offset / BLOCK_SIZE..=last / BLOCK_SIZE
                })
                .filter(|block| *block * BLOCK_SIZE < self.length && !blocks.contains_key(block))
                .collect()
        };
        missing.sort_unstable();
        missing.dedup();

        // Blocks that follow each other go into one request.
        let mut runs: Vec<Run> = Vec::new();
        for block in missing {
            match runs.last_mut() {
                Some(run) if run.first + run.count == block && run.count < BLOCKS_PER_REQUEST => {
                    run.count += 1;
                }
                _ => runs.push(Run {
                    first: block,
                    count: 1,
                }),
            }
        }
        if runs.is_empty() {
            return Ok(());
        }

        let total: u64 = runs.iter().map(|&run| self.run_length(run)).sum();
        let done = AtomicU64::new(0);
        let queue = Mutex::new(runs.into_iter().collect::<VecDeque<Run>>());
        let failure: Mutex<Option<Error>> = Mutex::new(None);
        let stop = AtomicBool::new(false);
        let workers = CONNECTIONS.min(queue.lock().map(|q| q.len()).unwrap_or(1));

        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    while !stop.load(Ordering::Relaxed) {
                        let Some(run) = queue
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .pop_front()
                        else {
                            break;
                        };
                        let received = |count: u64| {
                            let now = done.fetch_add(count, Ordering::Relaxed) + count;
                            if let Some(progress) = progress {
                                progress(now, total);
                            }
                        };
                        match self.get(run.first * BLOCK_SIZE, self.run_length(run), &received) {
                            Ok(data) => {
                                let mut blocks = self.lock_blocks();
                                for (index, block) in data.chunks(BLOCK_SIZE as usize).enumerate() {
                                    blocks.insert(run.first + index as u64, block.to_vec());
                                }
                            }
                            Err(error) => {
                                stop.store(true, Ordering::Relaxed);
                                failure
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .get_or_insert(error);
                            }
                        }
                    }
                });
            }
        });

        match failure
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Fetches `count` bytes at `offset`. A request that fails or is cut off
    /// is repeated for the part that did not arrive.
    fn get(&self, offset: u64, count: u64, received: &dyn Fn(u64)) -> Result<Vec<u8>> {
        let mut data = vec![0u8; count as usize];
        let mut have = 0usize;
        let mut failures = 0;

        while (have as u64) < count {
            let attempt = (|| -> Result<()> {
                let first = offset + have as u64;
                self.requests.fetch_add(1, Ordering::Relaxed);
                let mut response = http::get(
                    self.client,
                    &self.url,
                    Some(ByteRange {
                        first,
                        last: offset + count - 1,
                    }),
                    Limits::whole(REQUEST_TIMEOUT),
                    self.cancel,
                )?;
                // Anything but exactly the range that was asked for would
                // end up at the wrong place.
                http::check_range(&self.url, &response, first, None)?;
                while (have as u64) < count {
                    http::check(self.cancel)?;
                    let read = response
                        .body
                        .read(&mut data[have..])
                        .map_err(|error| http::unreachable(&self.url, &error))?;
                    if read == 0 {
                        return Err(Error::CutOff);
                    }
                    have += read;
                    failures = 0;
                    self.bytes_fetched.fetch_add(read as u64, Ordering::Relaxed);
                    received(read as u64);
                }
                Ok(())
            })();

            match attempt {
                Ok(()) => {}
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(error) => {
                    failures += 1;
                    if failures >= ATTEMPTS {
                        return Err(error);
                    }
                    http::sleep(RETRY_DELAY * failures, self.cancel)?;
                }
            }
        }
        Ok(data)
    }

    /// Reads `count` bytes at `offset`, fetching what is not in memory yet.
    pub fn read(&self, offset: u64, count: u64) -> Result<Vec<u8>> {
        if offset
            .checked_add(count)
            .is_none_or(|end| end > self.length)
        {
            return Err(Error::io(
                &self.url,
                io::Error::new(io::ErrorKind::InvalidInput, "read past the end of the file"),
            ));
        }
        self.fetch(&[(offset, count)], None)?;

        let mut result = Vec::with_capacity(count as usize);
        let blocks = self.lock_blocks();
        let mut at = offset;
        while at < offset + count {
            let block = blocks.get(&(at / BLOCK_SIZE)).ok_or(Error::CutOff)?;
            let in_block = (at % BLOCK_SIZE) as usize;
            let available = block
                .len()
                .checked_sub(in_block)
                .filter(|n| *n > 0)
                .ok_or(Error::CutOff)?;
            let now = (available as u64).min(offset + count - at) as usize;
            result.extend_from_slice(&block[in_block..in_block + now]);
            at += now as u64;
        }
        Ok(result)
    }

    /// A `Read + Seek` view of the file. A read error carries the
    /// [`Error`] of this crate inside the [`io::Error`].
    pub fn stream(&self) -> RemoteStream<'_, 'a> {
        RemoteStream {
            remote: self,
            position: 0,
        }
    }
}

/// A `Read + Seek` view of a [`RemoteFile`].
#[derive(Debug)]
pub struct RemoteStream<'r, 'a> {
    remote: &'r RemoteFile<'a>,
    position: u64,
}

impl Read for RemoteStream<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let now = (buf.len() as u64).min(self.remote.length.saturating_sub(self.position));
        if now == 0 {
            return Ok(0);
        }
        let data = self
            .remote
            .read(self.position, now)
            .map_err(io::Error::other)?;
        buf[..data.len()].copy_from_slice(&data);
        self.position += now;
        Ok(data.len())
    }
}

impl Seek for RemoteStream<'_, '_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
            SeekFrom::End(delta) => self.remote.length.checked_add_signed(delta),
        };
        let target = target.ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "seek to a negative position")
        })?;
        self.position = target;
        Ok(target)
    }
}

impl wpi_ffu::ImageSource for RemoteStream<'_, '_> {}
