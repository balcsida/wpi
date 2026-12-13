//! Full Flash Update (FFU) image reading for Windows Phone.
//!
//! Ported from `FFU.cs`, `PartialFfu.cs`, `PE.cs`, `CompressedStream.cs` and
//! `DecompressedStream.cs` of WPinternals,
//! Copyright (c) 2018, Rene Lergner - @Heathcliff74xda, MIT licensed.
//!
//! An FFU image is three headers followed by chunks of disk data:
//!
//! * the security header, with a catalog and a SHA-256 hash for every chunk
//!   that follows it,
//! * the image header, with the manifest,
//! * the store header, with the write descriptors that say where on the disk
//!   each chunk of the payload goes.
//!
//! Each header is padded to a whole number of chunks. [`Ffu`] reads the
//! headers, builds the map from disk chunks to payload chunks and then gives
//! access to the disk by sector or by partition. Only version 1 store headers
//! are understood, as in the original.

mod error;
mod source;

pub mod partial;
pub mod partition_image;
pub mod pe;

use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

use sha2::{Digest, Sha256};
use wpi_bytes::{le, pattern, text};
use wpi_gpt::{Gpt, Partition};

pub use error::{Error, Result};
pub use source::{FileSource, ImageSource};

/// Size of a disk sector in an FFU image.
pub const SECTOR_SIZE: u64 = 0x200;

const SECURITY_SIGNATURE: &[u8] = b"SignedImage ";
const IMAGE_SIGNATURE: &[u8] = b"ImageFlash  ";
const STORE_HEADER_SIZE: u64 = 248;
/// `CALG_SHA_256`, the only hash algorithm that is supported.
const ALGORITHM_SHA256: u32 = 0x800C;
/// Upper limit for the chunk size, to keep a damaged header from asking for
/// absurd buffers. Real images use 128 KiB.
const MAX_CHUNK_KB: u32 = 0x1_0000;
/// Upper limit for the number of disk chunks in the chunk map (2 TiB of disk
/// at 128 KiB per chunk).
const MAX_DISK_CHUNKS: u64 = 1 << 24;
const NO_CHUNK: u32 = u32::MAX;

/// The disk image inside an FFU: the payload, and the map that says which
/// chunk of the payload holds which chunk of the disk.
#[derive(Debug)]
struct Disk<S> {
    source: S,
    chunk_size: u64,
    /// Size of the three headers together. The payload starts here.
    header_size: u64,
    /// For every chunk of the disk, the chunk of the payload that holds it.
    chunk_map: Vec<u32>,
}

/// An opened FFU image.
#[derive(Debug)]
pub struct Ffu<S> {
    disk: Disk<S>,
    security_header: Vec<u8>,
    image_header: Vec<u8>,
    store_header: Vec<u8>,
    platform_id: String,
    gpt: Gpt,
    total_chunk_count: u64,
    total_size: u64,
}

fn read_at<S: Read + Seek>(source: &mut S, offset: u64, len: u64, limit: u64) -> Result<Vec<u8>> {
    if offset.checked_add(len).is_none_or(|end| end > limit) {
        return Err(Error::BadHeader("a header is larger than the file"));
    }
    let mut buf = vec![0u8; len as usize];
    source.seek(SeekFrom::Start(offset))?;
    source.read_exact(&mut buf)?;
    Ok(buf)
}

fn round_up(size: u64, chunk_size: u64) -> u64 {
    size.div_ceil(chunk_size) * chunk_size
}

impl Ffu<FileSource> {
    /// Opens an FFU image file, complete or partial.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ffu::new(FileSource::open(path)?)
    }
}

impl<S: ImageSource> Ffu<S> {
    /// Reads the headers and the partition table of the image in `source`.
    pub fn new(mut source: S) -> Result<Self> {
        let file_len = source.seek(SeekFrom::End(0))?;

        // Security header
        let short = read_at(&mut source, 0, 0x20, file_len).map_err(|e| match e {
            Error::BadHeader(_) => Error::NotAnFfu,
            other => other,
        })?;
        if &short[0x04..0x10] != SECURITY_SIGNATURE {
            return Err(Error::NotAnFfu);
        }
        let chunk_kb = le::read_u32(&short, 0x10)?;
        if chunk_kb == 0 || chunk_kb > MAX_CHUNK_KB {
            return Err(Error::BadHeader("unsupported chunk size"));
        }
        let chunk_size = u64::from(chunk_kb) * 1024;
        let security_size = u64::from(le::read_u32(&short, 0x00)?)
            + u64::from(le::read_u32(&short, 0x18)?)
            + u64::from(le::read_u32(&short, 0x1C)?);
        let security_header = read_at(
            &mut source,
            0,
            round_up(security_size, chunk_size),
            file_len,
        )?;

        // Image header
        let image_offset = security_header.len() as u64;
        let short = read_at(&mut source, image_offset, 0x1C, file_len)?;
        if &short[0x04..0x10] != IMAGE_SIGNATURE {
            return Err(Error::BadHeader("the \"ImageFlash\" signature is missing"));
        }
        let image_size =
            u64::from(le::read_u32(&short, 0x00)?) + u64::from(le::read_u32(&short, 0x10)?);
        let image_header = read_at(
            &mut source,
            image_offset,
            round_up(image_size, chunk_size),
            file_len,
        )?;

        // Store header
        let store_offset = image_offset + image_header.len() as u64;
        let short = read_at(&mut source, store_offset, STORE_HEADER_SIZE, file_len)?;
        let platform_id = text::read_ascii(&short, 0x0C, 192)?
            .trim_end_matches(['\0', ' '])
            .to_owned();
        let write_descriptor_count = le::read_u32(&short, 208)?;
        let write_descriptor_length = u64::from(le::read_u32(&short, 212)?);
        let validate_descriptor_length = u64::from(le::read_u32(&short, 220)?);
        let store_header = read_at(
            &mut source,
            store_offset,
            round_up(
                STORE_HEADER_SIZE + write_descriptor_length + validate_descriptor_length,
                chunk_size,
            ),
            file_len,
        )?;

        let (chunk_map, total_chunk_count) = parse_write_descriptors(
            &store_header,
            (STORE_HEADER_SIZE + validate_descriptor_length) as usize,
            write_descriptor_count,
        )?;

        let header_size = store_offset + store_header.len() as u64;
        let total_size = total_chunk_count
            .checked_mul(chunk_size)
            .and_then(|payload| payload.checked_add(header_size))
            .ok_or(Error::BadHeader("the payload size overflows"))?;

        if total_size != file_len {
            return Err(Error::SizeMismatch {
                expected: total_size,
                actual: file_len,
            });
        }

        let mut disk = Disk {
            source,
            chunk_size,
            header_size,
            chunk_map,
        };

        // Sector 1 holds the GPT header, the 0x20 sectors after it the table.
        let gpt = Gpt::parse(disk.get_sectors(0x01, 0x21)?)?;

        Ok(Ffu {
            disk,
            security_header,
            image_header,
            store_header,
            platform_id,
            gpt,
            total_chunk_count,
            total_size,
        })
    }

    /// Size of a chunk in bytes. The headers are padded to it and the payload is made of it.
    pub fn chunk_size(&self) -> u64 {
        self.disk.chunk_size
    }

    /// The platform ID from the store header, for example `Nokia.MSM8974.P6180`.
    pub fn platform_id(&self) -> &str {
        &self.platform_id
    }

    /// The partition table of the disk image.
    pub fn gpt(&self) -> &Gpt {
        &self.gpt
    }

    /// The security header with catalog and hash table, padded to chunks.
    pub fn security_header(&self) -> &[u8] {
        &self.security_header
    }

    /// The image header with the manifest, padded to chunks.
    pub fn image_header(&self) -> &[u8] {
        &self.image_header
    }

    /// The store header with the descriptors, padded to chunks.
    pub fn store_header(&self) -> &[u8] {
        &self.store_header
    }

    /// Size of the three headers together. The payload starts here.
    pub fn header_size(&self) -> u64 {
        self.disk.header_size
    }

    /// Number of chunks in the payload.
    pub fn total_chunk_count(&self) -> u64 {
        self.total_chunk_count
    }

    /// Size of the payload in bytes.
    pub fn payload_size(&self) -> u64 {
        self.total_chunk_count * self.disk.chunk_size
    }

    /// Size of the complete image file.
    pub fn total_size(&self) -> u64 {
        self.total_size
    }

    /// Whether the image was only downloaded in part.
    pub fn is_partial(&self) -> bool {
        self.disk.source.is_partial()
    }

    /// Gives back the source the image is read from.
    pub fn into_source(self) -> S {
        self.disk.source
    }

    /// Copies `sector_count` sectors of the disk, starting at `start_sector`, to `out`.
    ///
    /// Sectors that the image does not describe are written as zeros.
    /// `progress` is called after every chunk with the number of sectors done
    /// and the total.
    pub fn copy_sectors(
        &mut self,
        start_sector: u64,
        sector_count: u64,
        out: &mut dyn Write,
        progress: Option<&mut dyn FnMut(u64, u64)>,
    ) -> Result<()> {
        self.disk
            .copy_sectors(start_sector, sector_count, out, progress)
    }

    /// Reads `sector_count` sectors of the disk, starting at `start_sector`.
    ///
    /// Sectors that the image does not describe read as zeros.
    pub fn get_sectors(&mut self, start_sector: u64, sector_count: u64) -> Result<Vec<u8>> {
        self.disk.get_sectors(start_sector, sector_count)
    }

    fn find_partition(&self, name: &str) -> Result<&Partition> {
        self.gpt
            .partition(name)
            .ok_or_else(|| Error::PartitionNotFound(name.to_owned()))
    }

    /// Reads a whole partition into memory. The name is matched without case.
    pub fn get_partition(&mut self, name: &str) -> Result<Vec<u8>> {
        let partition = self.find_partition(name)?;
        let (first, count) = (partition.first_sector(), partition.size_in_sectors());
        self.get_sectors(first, count)
    }

    /// Writes a whole partition to `out`. See [`Ffu::copy_sectors`] for `progress`.
    ///
    /// To write a compressed partition image, wrap the output in a
    /// [`partition_image::CompressedPartitionWriter`].
    pub fn write_partition(
        &mut self,
        name: &str,
        out: &mut dyn Write,
        progress: Option<&mut dyn FnMut(u64, u64)>,
    ) -> Result<()> {
        let partition = self.find_partition(name)?;
        let (first, count) = (partition.first_sector(), partition.size_in_sectors());
        self.copy_sectors(first, count, out, progress)
    }

    /// Whether the image holds data for the start of the partition.
    ///
    /// An FFU image only stores the chunks that are in use. A partition whose
    /// first chunk is not stored is taken to be absent from the image.
    pub fn is_partition_present(&self, name: &str) -> Result<bool> {
        let partition = self.find_partition(name)?;
        let disk_chunk = partition.first_sector() / self.disk.sectors_per_chunk();
        Ok(self.disk.payload_chunk(disk_chunk).is_some())
    }

    /// The firmware version from the PLAT partition, or `None` when the image
    /// has no PLAT partition or it holds no `SWVERSION=` text.
    pub fn firmware_version(&mut self) -> Result<Option<String>> {
        if self.gpt.partition("PLAT").is_none() {
            return Ok(None);
        }
        let data = self.get_partition("PLAT")?;
        let Some(offset) = pattern::find_ascii(&data, "SWVERSION=") else {
            return Ok(None);
        };

        // The version ends at a NUL or a carriage return within 0x100 bytes.
        let start = offset + 10;
        let end = pattern::find_pattern_in(&data, start, Some(0x100), &[0x00], None)
            .ok_or(Error::FirmwareVersionUnterminated)?;
        let end = match pattern::find_pattern_in(&data, start, Some(0x100), &[0x0D], None) {
            Some(carriage_return) if carriage_return < end => carriage_return,
            _ => end,
        };
        Ok(Some(text::read_ascii(&data, start, end - start)?))
    }

    /// The OS version, taken from the product version of
    /// `\Windows\System32\Boot\mobilestartup.efi` on the EFIESP partition.
    pub fn os_version(&mut self) -> Result<pe::Version> {
        let efiesp = self.get_partition("EFIESP")?;
        let volume = fatfs::FileSystem::new(Cursor::new(efiesp), fatfs::FsOptions::new())
            .map_err(Error::Fat)?;
        let mut mobilestartup = Vec::new();
        volume
            .root_dir()
            .open_file("Windows/System32/Boot/mobilestartup.efi")
            .and_then(|mut file| file.read_to_end(&mut mobilestartup))
            .map_err(Error::Fat)?;
        pe::product_version(&mobilestartup)
    }

    /// Checks data against the hash table in the security header.
    ///
    /// The table holds a SHA-256 hash for every chunk after the security
    /// header: the other two headers and the payload. `data` is one or more
    /// whole chunks that start at `file_offset` in the image file. Returns
    /// `false` when a hash differs or the table has no entry for a chunk.
    pub fn verify_chunks(&self, file_offset: u64, data: &[u8]) -> Result<bool> {
        if le::read_u32(&self.security_header, 0x14)? != ALGORITHM_SHA256 {
            return Err(Error::UnsupportedHash);
        }

        let table_offset = u64::from(le::read_u32(&self.security_header, 0x00)?)
            + u64::from(le::read_u32(&self.security_header, 0x18)?);
        let table_size = u64::from(le::read_u32(&self.security_header, 0x1C)?);

        let security_len = self.security_header.len() as u64;
        let chunk_size = self.disk.chunk_size;
        if file_offset < security_len
            || !(file_offset - security_len).is_multiple_of(chunk_size)
            || !(data.len() as u64).is_multiple_of(chunk_size)
        {
            return Err(Error::NotOnChunkBoundary);
        }
        let first_chunk = (file_offset - security_len) / chunk_size;

        for (index, chunk) in data.chunks_exact(chunk_size as usize).enumerate() {
            let entry = (first_chunk + index as u64)
                .checked_mul(0x20)
                .and_then(|relative| relative.checked_add(table_offset));
            let Some(entry) = entry.filter(|&entry| entry + 0x20 <= table_offset + table_size)
            else {
                return Ok(false);
            };
            let Ok(expected) = wpi_bytes::slice(&self.security_header, entry as usize, 0x20) else {
                return Ok(false);
            };
            if Sha256::digest(chunk).as_slice() != expected {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The parts of the image file that hold the headers, the partition table
    /// and the partitions for which `is_wanted` returns true.
    ///
    /// Returns `(offset, length)` pairs of positions in the image file, in
    /// order, with adjacent parts joined. A partial download fetches these.
    pub fn file_extents(&self, is_wanted: impl Fn(&Partition) -> bool) -> Vec<(u64, u64)> {
        let disk = &self.disk;
        let per_chunk = disk.sectors_per_chunk();
        let mut payload_chunks = std::collections::BTreeSet::new();

        let mut add = |first_sector: u64, last_sector: u64| {
            let last_described = (disk.chunk_map.len() as u64).saturating_sub(1);
            let last = (last_sector / per_chunk).min(last_described);
            for disk_chunk in first_sector / per_chunk..=last {
                if let Some(payload_chunk) = disk.payload_chunk(disk_chunk) {
                    payload_chunks.insert(payload_chunk);
                }
            }
        };

        // The protective MBR and the GPT
        add(0, 0x21);
        for partition in self.gpt.partitions.iter().filter(|p| is_wanted(p)) {
            add(partition.first_sector(), partition.last_sector());
        }

        let mut extents = vec![(0, disk.header_size)];
        for payload_chunk in payload_chunks {
            let offset = disk.payload_offset(payload_chunk);
            match extents.last_mut() {
                Some((last_offset, last_length)) if *last_offset + *last_length == offset => {
                    *last_length += disk.chunk_size;
                }
                _ => extents.push((offset, disk.chunk_size)),
            }
        }
        extents
    }
}

impl<S: ImageSource> Disk<S> {
    fn sectors_per_chunk(&self) -> u64 {
        self.chunk_size / SECTOR_SIZE
    }

    /// The payload chunk that holds a chunk of the disk, if the image has it.
    fn payload_chunk(&self, disk_chunk: u64) -> Option<u64> {
        usize::try_from(disk_chunk)
            .ok()
            .and_then(|index| self.chunk_map.get(index))
            .filter(|&&chunk| chunk != NO_CHUNK)
            .map(|&chunk| u64::from(chunk))
    }

    fn payload_offset(&self, payload_chunk: u64) -> u64 {
        self.header_size + payload_chunk * self.chunk_size
    }

    /// Reads one chunk of the disk. A chunk that the image does not describe reads as zeros.
    fn read_disk_chunk(&mut self, disk_chunk: u64, buf: &mut [u8]) -> Result<()> {
        match self.payload_chunk(disk_chunk) {
            None => buf.fill(0),
            Some(payload_chunk) => {
                let offset = self.payload_offset(payload_chunk);
                self.source.seek(SeekFrom::Start(offset))?;
                self.source.read_exact(buf)?;
            }
        }
        Ok(())
    }

    /// For a partial image: fails when a chunk of the range is described by
    /// the image but was not downloaded.
    fn ensure_chunks_present(&self, first_chunk: u64, last_chunk: u64) -> Result<()> {
        if !self.source.is_partial() {
            return Ok(());
        }
        let last_described = (self.chunk_map.len() as u64).saturating_sub(1);
        for disk_chunk in first_chunk..=last_chunk.min(last_described) {
            if let Some(payload_chunk) = self.payload_chunk(disk_chunk)
                && !self
                    .source
                    .is_present(self.payload_offset(payload_chunk), self.chunk_size)
            {
                return Err(Error::PartialImage);
            }
        }
        Ok(())
    }

    /// See [`Ffu::copy_sectors`].
    ///
    /// `progress` is called after every chunk with the number of sectors done
    /// and the total.
    fn copy_sectors(
        &mut self,
        start_sector: u64,
        sector_count: u64,
        out: &mut dyn Write,
        mut progress: Option<&mut dyn FnMut(u64, u64)>,
    ) -> Result<()> {
        if sector_count == 0 {
            return Ok(());
        }
        let end_sector = start_sector
            .checked_add(sector_count)
            .ok_or(Error::TooLarge(sector_count))?;

        let per_chunk = self.sectors_per_chunk();
        let first_chunk = start_sector / per_chunk;
        let last_chunk = (end_sector - 1) / per_chunk;

        // Find out before anything is written, so that half a partition is
        // never left behind.
        self.ensure_chunks_present(first_chunk, last_chunk)?;

        let mut buf = vec![0u8; self.chunk_size as usize];
        let mut done = 0u64;
        for disk_chunk in first_chunk..=last_chunk {
            self.read_disk_chunk(disk_chunk, &mut buf)?;

            let chunk_start = disk_chunk * per_chunk;
            let from = start_sector.max(chunk_start) - chunk_start;
            let to = end_sector.min(chunk_start + per_chunk) - chunk_start;
            out.write_all(&buf[(from * SECTOR_SIZE) as usize..(to * SECTOR_SIZE) as usize])?;

            done += to - from;
            if let Some(progress) = progress.as_mut() {
                progress(done, sector_count);
            }
        }
        Ok(())
    }

    /// See [`Ffu::get_sectors`].
    ///
    /// Sectors that the image does not describe read as zeros.
    fn get_sectors(&mut self, start_sector: u64, sector_count: u64) -> Result<Vec<u8>> {
        let len = sector_count
            .checked_mul(SECTOR_SIZE)
            .and_then(|bytes| usize::try_from(bytes).ok())
            .ok_or(Error::TooLarge(sector_count))?;
        let mut data = Vec::new();
        data.try_reserve_exact(len)
            .map_err(|_| Error::TooLarge(sector_count))?;

        let mut out = Cursor::new(data);
        self.copy_sectors(start_sector, sector_count, &mut out, None)?;
        Ok(out.into_inner())
    }
}

/// Whether the file is an FFU image, complete or partial.
pub fn is_ffu(path: impl AsRef<Path>) -> io::Result<bool> {
    let mut file = File::open(path)?;
    if partial::is_partial(&mut file)? {
        return Ok(true);
    }

    file.seek(SeekFrom::Start(0))?;
    let mut signature = [0u8; 0x10];
    let mut filled = 0;
    while filled < signature.len() {
        match file.read(&mut signature[filled..])? {
            0 => return Ok(false),
            n => filled += n,
        }
    }
    Ok(&signature[0x04..0x10] == SECURITY_SIGNATURE)
}

/// Reads the write descriptors of the store header.
///
/// Each descriptor says that the next `chunk_count` chunks of the payload go
/// to one or more locations on the disk. Returns the map from disk chunk to
/// payload chunk and the number of chunks in the payload. Locations counted
/// from the end of the disk are skipped: they hold the backup GPT.
fn parse_write_descriptors(
    store_header: &[u8],
    table_offset: usize,
    descriptor_count: u32,
) -> Result<(Vec<u32>, u64)> {
    const FROM_BEGIN: u32 = 0;

    struct Run {
        disk_chunk: u64,
        payload_chunk: u64,
        chunk_count: u64,
    }

    let overflow = || Error::BadHeader("a write descriptor lies outside the store header");

    let mut runs = Vec::new();
    let mut highest = 0u64;
    let mut payload_chunk = 0u64;
    let mut offset = table_offset;
    for _ in 0..descriptor_count {
        let location_count = le::read_u32(store_header, offset)? as usize;
        let chunk_count = u64::from(le::read_u32(store_header, offset + 4)?);

        for location in 0..location_count {
            let entry = location
                .checked_mul(8)
                .and_then(|relative| relative.checked_add(offset + 8))
                .ok_or_else(overflow)?;
            let access_method = le::read_u32(store_header, entry)?;
            let disk_chunk = u64::from(le::read_u32(store_header, entry + 4)?);

            if access_method == FROM_BEGIN && chunk_count > 0 {
                highest = highest.max(disk_chunk + chunk_count - 1);
                runs.push(Run {
                    disk_chunk,
                    payload_chunk,
                    chunk_count,
                });
            }
        }

        offset = location_count
            .checked_mul(8)
            .and_then(|size| size.checked_add(offset + 8))
            .ok_or_else(overflow)?;
        payload_chunk += chunk_count;
    }

    if highest >= MAX_DISK_CHUNKS || payload_chunk >= u64::from(NO_CHUNK) {
        return Err(Error::BadHeader(
            "the write descriptors describe too many chunks",
        ));
    }

    let mut chunk_map = vec![NO_CHUNK; highest as usize + 1];
    for run in runs {
        for index in 0..run.chunk_count {
            chunk_map[(run.disk_chunk + index) as usize] = (run.payload_chunk + index) as u32;
        }
    }
    Ok((chunk_map, payload_chunk))
}

#[cfg(test)]
mod tests;
