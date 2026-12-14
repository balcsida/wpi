//! Downloads only the parts of an FFU image that unlocking and mass
//! storage mode read, and stores them as a partial FFU.
//!
//! Ported from `PartialFfuDownloader` in `PartialFfuDownloader.cs`. MainOS
//! and Data hold the ROM itself and make up nearly all of an image; only a
//! full flash or a dump reads them, so they are left out. What is kept is
//! checked against the hashes of the security header before it is written.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use wpi_ffu::Ffu;

use crate::http::HttpClient;
use crate::remote::RemoteFile;
use crate::{Error, Result, file_name_from_url};

/// The partitions that are left out.
pub const LEFT_OUT: [&str; 2] = ["MainOS", "Data"];

/// The headers are at the start of the image and the partition table is in
/// its last chunks. Fetching both right away saves round trips.
pub const HEAD_SIZE: u64 = 4 * 1024 * 1024;
/// See [`HEAD_SIZE`].
pub const TAIL_SIZE: u64 = 1024 * 1024;

/// What is left without the ROM is 20 to 30 MB for the images that were
/// looked at. Much more than that means the image is laid out differently.
pub const MAX_SIZE: u64 = 400 * 1024 * 1024;

/// Where the partial FFU of the image at `url` goes: its file name with
/// [`wpi_ffu::partial::EXTENSION`] instead of its own extension.
pub fn target_path(url: &str, folder: &Path) -> Result<PathBuf> {
    let name = file_name_from_url(url)?;
    let stem = Path::new(&name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(&name);
    Ok(folder.join(format!("{stem}{}", wpi_ffu::partial::EXTENSION)))
}

/// What a partial download did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialDownload {
    /// The partial FFU.
    pub path: PathBuf,
    /// Whether a usable partial FFU was there already and nothing was
    /// downloaded.
    pub reused: bool,
    /// The bytes that the partial FFU holds.
    pub kept: u64,
    /// The size of the complete image.
    pub complete_size: u64,
    /// The bytes that arrived.
    pub fetched: u64,
    /// The range requests that were sent.
    pub requests: u64,
}

/// Downloads the partial FFU of the image at `url` into `folder` and returns
/// what it did. A usable partial FFU that is there already is taken as it
/// is. Blocks until it is done.
///
/// `progress` gets the bytes of the kept parts that are there so far, and
/// how many they are in all.
pub fn download(
    client: &dyn HttpClient,
    url: &str,
    folder: &Path,
    progress: Option<&(dyn Fn(u64, u64) + Sync)>,
    cancel: Option<&AtomicBool>,
) -> Result<PartialDownload> {
    let target = target_path(url, folder)?;
    if target.is_file()
        && let Some(complete_size) = usable(&target)
    {
        let kept = std::fs::metadata(&target)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        return Ok(PartialDownload {
            path: target,
            reused: true,
            kept,
            complete_size,
            fetched: 0,
            requests: 0,
        });
    }

    let remote = RemoteFile::open(client, url, cancel)?;
    let length = remote.len();
    remote.fetch(
        &[
            (0, HEAD_SIZE.min(length)),
            (length.saturating_sub(TAIL_SIZE), TAIL_SIZE.min(length)),
        ],
        None,
    )?;

    // The image is read where it is. Only what is read gets fetched.
    let image = Ffu::new(remote.stream()).map_err(from_ffu)?;
    let extents = image.file_extents(|partition| {
        !LEFT_OUT
            .iter()
            .any(|name| partition.name.eq_ignore_ascii_case(name))
    });

    let total: u64 = extents.iter().map(|(_, length)| length).sum();
    if total > MAX_SIZE {
        return Err(Error::PartialTooLarge {
            megabytes: total / 1024 / 1024,
        });
    }

    // What the image reader fetched already counts as done.
    let report = |done: u64, missing: u64| {
        if let Some(progress) = progress {
            progress(total.saturating_sub(missing) + done, total);
        }
    };
    remote.fetch(&extents, Some(&report))?;

    // The security header has a hash for every chunk that comes after it,
    // so everything that is kept can be checked.
    let file = file_name_from_url(url)?;
    let security_length = image.security_header().len() as u64;
    let mut parts: Vec<(u64, Vec<u8>)> = Vec::with_capacity(extents.len());
    for &(offset, length) in &extents {
        let data = remote.read(offset, length)?;
        let hashed_from = offset.max(security_length);
        if hashed_from < offset + length {
            let hashed = &data[(hashed_from - offset) as usize..];
            if !image.verify_chunks(hashed_from, hashed)? {
                return Err(Error::Damaged { file });
            }
        }
        parts.push((offset, data));
    }

    std::fs::create_dir_all(folder).map_err(|source| Error::io(folder, source))?;
    let temp = PathBuf::from(format!("{}.tmp", target.display()));
    let borrowed: Vec<(u64, &[u8])> = parts
        .iter()
        .map(|(offset, data)| (*offset, data.as_slice()))
        .collect();
    let written = File::create(&temp).and_then(|file| {
        let mut out = BufWriter::new(file);
        wpi_ffu::partial::write(&mut out, length, &borrowed)?;
        out.into_inner()?.sync_all()
    });
    written.map_err(|source| Error::io(&temp, source))?;
    std::fs::rename(&temp, &target).map_err(|source| Error::io(&target, source))?;

    Ok(PartialDownload {
        path: target,
        reused: false,
        kept: total,
        complete_size: length,
        fetched: remote.bytes_fetched(),
        requests: remote.requests(),
    })
}

/// The size of the complete image, when the file is a partial FFU that
/// can be opened.
fn usable(path: &Path) -> Option<u64> {
    let ffu = Ffu::open(path).ok()?;
    ffu.is_partial().then(|| ffu.total_size())
}

/// An error of the image reader. A read of the remote file that failed
/// carries the error of this crate, which is taken back out.
pub(crate) fn from_ffu(error: wpi_ffu::Error) -> Error {
    match error {
        wpi_ffu::Error::Io(io) => Error::from_io(io),
        other => Error::Ffu(other),
    }
}
