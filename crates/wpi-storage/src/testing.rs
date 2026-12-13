//! Disk images for the tests.

use wpi_bytes::Guid;
use wpi_gpt::{Gpt, Partition};

use crate::disk::SECTOR_SIZE;

/// Name, first sector and last sector of the partitions of a small phone.
pub(crate) const PHONE_PARTITIONS: &[(&str, u64, u64)] = &[
    ("DPP", 0x40, 0x4F),
    ("SBL1", 0x50, 0x5F),
    ("UEFI", 0x60, 0x7F),
    ("TZ", 0x80, 0x8F),
    ("PLAT", 0x90, 0x9F),
    ("EFIESP", 0x100, 0x17F),
    ("MMOS", 0x180, 0x1FF),
    ("MainOS", 0x200, 0x2FF),
    ("Data", 0x300, 0x3DD),
];

/// The partitions of a small PC.
pub(crate) const PC_PARTITIONS: &[(&str, u64, u64)] = &[
    ("EFI system partition", 0x40, 0xBF),
    ("Microsoft reserved partition", 0xC0, 0xFF),
    ("Basic data partition", 0x100, 0x37F),
    ("Recovery", 0x380, 0x3DD),
];

/// The byte that an untouched disk image has at `index`.
pub(crate) fn filler(index: usize) -> u8 {
    (index % 251) as u8 ^ (index / 251) as u8
}

/// Sectors 1 to 33 of a disk with these partitions: the GPT header and a
/// table of 128 entries.
pub(crate) fn gpt_sectors(partitions: &[(&str, u64, u64)], disk_sectors: u64) -> Vec<u8> {
    let mut buffer = vec![0u8; 33 * SECTOR_SIZE];
    buffer[..8].copy_from_slice(b"EFI PART");
    buffer[0x08..0x0C].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    buffer[0x0C..0x10].copy_from_slice(&0x5Cu32.to_le_bytes());
    buffer[0x18..0x20].copy_from_slice(&1u64.to_le_bytes());
    buffer[0x20..0x28].copy_from_slice(&(disk_sectors - 1).to_le_bytes());
    buffer[0x28..0x30].copy_from_slice(&34u64.to_le_bytes());
    buffer[0x30..0x38].copy_from_slice(&(disk_sectors - 34).to_le_bytes());
    buffer[0x38..0x48].copy_from_slice(&[0xD1; 16]);
    buffer[0x48..0x50].copy_from_slice(&2u64.to_le_bytes());
    buffer[0x50..0x54].copy_from_slice(&128u32.to_le_bytes());
    buffer[0x54..0x58].copy_from_slice(&128u32.to_le_bytes());

    let mut gpt = Gpt::parse(buffer).unwrap();
    for (index, (name, first_sector, last_sector)) in partitions.iter().enumerate() {
        let mut partition = Partition::with_sectors(*name, *first_sector, *last_sector);
        partition.partition_type_guid = Guid::from_bytes([0xA0 + index as u8; 16]);
        partition.partition_guid = Guid::from_bytes([0x10 + index as u8; 16]);
        gpt.partitions.push(partition);
    }
    gpt.rebuild().unwrap();
    gpt.into_buffer()
}

/// A disk of `sectors` sectors with a protective MBR and these partitions.
/// Every sector after the partition table is filled with [`filler`].
pub(crate) fn disk_image(partitions: &[(&str, u64, u64)], sectors: usize) -> Vec<u8> {
    let mut image: Vec<u8> = (0..sectors * SECTOR_SIZE).map(filler).collect();
    image[..SECTOR_SIZE].fill(0);
    // One partition of the type 0xEE over the whole disk.
    image[0x1BE..0x1CE].copy_from_slice(&[
        0x00, 0x00, 0x02, 0x00, 0xEE, 0xFF, 0xFF, 0xFF, 0x01, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF,
        0xFF,
    ]);
    image[510..512].copy_from_slice(&[0x55, 0xAA]);
    image[SECTOR_SIZE..34 * SECTOR_SIZE].copy_from_slice(&gpt_sectors(partitions, sectors as u64));
    image
}

/// A disk in memory.
pub(crate) type MemDisk = crate::StreamDisk<std::io::Cursor<Vec<u8>>>;

/// A disk in memory with the content `image`.
pub(crate) fn mem_disk(image: Vec<u8>) -> MemDisk {
    crate::StreamDisk::new(std::io::Cursor::new(image))
}

/// Notes the transfers that reach a disk, as first sector and number of sectors.
pub(crate) struct Counting<D> {
    pub(crate) disk: D,
    pub(crate) reads: Vec<(u64, usize)>,
    pub(crate) writes: Vec<(u64, usize)>,
    pub(crate) flushes: usize,
}

impl<D> Counting<D> {
    pub(crate) fn new(disk: D) -> Self {
        Counting {
            disk,
            reads: Vec::new(),
            writes: Vec::new(),
            flushes: 0,
        }
    }
}

impl<D: crate::SectorDisk> crate::SectorDisk for Counting<D> {
    fn read_sectors(&mut self, first_sector: u64, buffer: &mut [u8]) -> crate::Result<()> {
        self.reads.push((first_sector, buffer.len() / SECTOR_SIZE));
        self.disk.read_sectors(first_sector, buffer)
    }

    fn write_sectors(&mut self, first_sector: u64, data: &[u8]) -> crate::Result<()> {
        self.writes.push((first_sector, data.len() / SECTOR_SIZE));
        self.disk.write_sectors(first_sector, data)
    }

    fn flush(&mut self) -> crate::Result<()> {
        self.flushes += 1;
        self.disk.flush()
    }

    fn sector_count(&self) -> Option<u64> {
        self.disk.sector_count()
    }
}
