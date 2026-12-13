//! Disks of phones in memory, for the tests.

#![allow(dead_code)]

use std::io::{self, Cursor, Read};
use std::ops::ControlFlow;
use std::path::Path;

use wpi_gpt::{Gpt, Partition};
use wpi_storage::{MassStorage, SECTOR_SIZE, SectorDisk, StreamDisk};

pub type MemDisk = StreamDisk<Cursor<Vec<u8>>>;

/// A disk in memory with a protective MBR, a partition table with these
/// partitions (name and size in sectors) one after another from sector
/// 0x40, and sectors that tell their number.
pub fn disk(partitions: &[(&str, u64)]) -> (Vec<u8>, Gpt) {
    let mut gpt = empty_gpt(0x40 + partitions.iter().map(|(_, size)| size).sum::<u64>() + 0x40);
    let mut first = 0x40;
    for (name, size) in partitions {
        gpt.partitions
            .push(Partition::with_sectors(*name, first, first + size - 1));
        first += size;
    }
    gpt.rebuild().unwrap();
    (disk_with(&gpt), gpt)
}

/// A partition table without partitions for a disk of `sectors` sectors.
pub fn empty_gpt(sectors: u64) -> Gpt {
    let mut header = vec![0u8; 33 * SECTOR_SIZE];
    header[..8].copy_from_slice(b"EFI PART");
    header[0x08..0x0C].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    header[0x0C..0x10].copy_from_slice(&0x5Cu32.to_le_bytes());
    header[0x18..0x20].copy_from_slice(&1u64.to_le_bytes());
    header[0x20..0x28].copy_from_slice(&(sectors - 1).to_le_bytes());
    header[0x28..0x30].copy_from_slice(&34u64.to_le_bytes());
    header[0x30..0x38].copy_from_slice(&(sectors - 34).to_le_bytes());
    header[0x38..0x48].copy_from_slice(&[0xD1; 16]);
    header[0x48..0x50].copy_from_slice(&2u64.to_le_bytes());
    header[0x50..0x54].copy_from_slice(&128u32.to_le_bytes());
    header[0x54..0x58].copy_from_slice(&128u32.to_le_bytes());
    Gpt::parse(header).unwrap()
}

/// The disk of a partition table: up to the end of its last partition, with
/// sectors that tell their number.
pub fn disk_with(gpt: &Gpt) -> Vec<u8> {
    let end = gpt
        .partitions
        .iter()
        .map(|partition| partition.last_sector() + 1)
        .max()
        .unwrap_or(34)
        .max(34);
    let mut image = vec![0u8; end as usize * SECTOR_SIZE];
    for (sector, data) in image.chunks_mut(SECTOR_SIZE).enumerate() {
        data.fill(sector as u8 ^ 0x5A);
        data[..8].copy_from_slice(&(sector as u64).to_le_bytes());
    }
    image[..SECTOR_SIZE].fill(0);
    image[0x1BE..0x1CE].copy_from_slice(&[
        0x00, 0x00, 0x02, 0x00, 0xEE, 0xFF, 0xFF, 0xFF, 0x01, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF,
        0xFF,
    ]);
    image[510..512].copy_from_slice(&[0x55, 0xAA]);
    image[SECTOR_SIZE..34 * SECTOR_SIZE].copy_from_slice(gpt.buffer());
    image
}

/// The bytes of a partition of a disk.
pub fn partition_bytes<'a>(disk: &'a [u8], gpt: &Gpt, name: &str) -> &'a [u8] {
    let partition = gpt
        .partitions
        .iter()
        .find(|partition| partition.name == name)
        .unwrap();
    &disk[partition.first_sector() as usize * SECTOR_SIZE
        ..(partition.last_sector() as usize + 1) * SECTOR_SIZE]
}

pub fn storage(disk: &[u8]) -> MassStorage<MemDisk> {
    MassStorage::new(StreamDisk::new(Cursor::new(disk.to_vec())))
}

/// What a backup told, as text, without the progress.
#[derive(Default)]
pub struct Heard {
    pub messages: Vec<String>,
    pub progress: Vec<(u64, u64)>,
    pub written: Vec<String>,
    /// Stop at this progress event (counted from 0).
    pub stop_at_progress: Option<usize>,
}

impl Heard {
    pub fn handler(&mut self) -> impl FnMut(wpi_backup::Event<'_>) -> wpi_backup::Flow + '_ {
        move |event| {
            match event {
                wpi_backup::Event::Message(text) => self.messages.push(text.to_owned()),
                wpi_backup::Event::Progress {
                    sectors_done,
                    sectors_total,
                } => {
                    self.progress.push((sectors_done, sectors_total));
                    if self.stop_at_progress == Some(self.progress.len() - 1) {
                        return ControlFlow::Break(());
                    }
                }
                wpi_backup::Event::Written(path) => {
                    self.written.push(file_name(path));
                }
            }
            ControlFlow::Continue(())
        }
    }
}

pub fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

/// The names of the files in a folder, sorted.
pub fn files_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The entries of a ZIP archive, in order, with their content, read with
/// the `zip` crate.
pub fn unzip(path: &Path) -> Vec<(String, Vec<u8>)> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    (0..archive.len())
        .map(|index| {
            let mut file = archive.by_index(index).unwrap();
            assert_eq!(file.compression(), zip::CompressionMethod::Deflated);
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (file.name().unwrap().into_owned(), data)
        })
        .collect()
}

/// A disk that fails to read from a sector on.
pub struct FailingDisk {
    pub inner: MemDisk,
    pub fail_from: u64,
}

impl SectorDisk for FailingDisk {
    fn read_sectors(&mut self, first_sector: u64, buffer: &mut [u8]) -> wpi_storage::Result<()> {
        let count = (buffer.len() / SECTOR_SIZE) as u64;
        if first_sector + count > self.fail_from {
            return Err(wpi_storage::Error::Io {
                operation: "read",
                first_sector,
                sector_count: count,
                source: io::Error::other("the phone went away"),
            });
        }
        self.inner.read_sectors(first_sector, buffer)
    }

    fn write_sectors(&mut self, first_sector: u64, data: &[u8]) -> wpi_storage::Result<()> {
        self.inner.write_sectors(first_sector, data)
    }

    fn flush(&mut self) -> wpi_storage::Result<()> {
        self.inner.flush()
    }

    fn sector_count(&self) -> Option<u64> {
        self.inner.sector_count()
    }
}
