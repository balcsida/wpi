//! A range of sectors as a byte stream.

use std::io::{self, Read, Seek, SeekFrom, Write};

use crate::disk::{SECTOR, SECTOR_SIZE, SectorDisk};
use crate::{Error, Result};

/// Number of sectors that are read ahead and kept: 64 KiB, the buffer size of
/// the dump and restore loops.
const WINDOW_SECTORS: u64 = 0x80;

/// A range of sectors of a disk as a stream of bytes: a partition of the
/// phone, or of an image of its storage.
///
/// This is what a file system needs: [`FatTarget`](wpi_patch::FatTarget) for
/// EFIESP and [`NtfsTarget`](crate::NtfsTarget) for MainOS work directly on
/// it. Reads and writes of any size and at any position are turned into
/// transfers of whole sectors. A write that does not cover whole sectors
/// reads the sectors first and writes them back with the new bytes in place.
///
/// Small reads are served from a window of 64 KiB that is read in one
/// transfer. Writes go to the disk at once. [`Write::flush`] flushes the disk.
#[derive(Debug)]
pub struct PartitionStream<D> {
    disk: D,
    first_sector: u64,
    sector_count: u64,
    position: u64,
    /// Sector, relative to the range, at which `window` starts.
    window_start: u64,
    /// The sectors that were read last. Empty when nothing is kept.
    window: Vec<u8>,
}

impl<D: SectorDisk> PartitionStream<D> {
    /// Creates a stream over `sector_count` sectors of `disk`, starting at `first_sector`.
    ///
    /// Fails with [`Error::OutOfRange`] when the disk is known to be smaller.
    pub fn new(disk: D, first_sector: u64, sector_count: u64) -> Result<Self> {
        let limit = disk.sector_count().unwrap_or(u64::MAX / SECTOR);
        let fits = first_sector
            .checked_add(sector_count)
            .is_some_and(|end| end <= limit);
        if !fits {
            return Err(Error::OutOfRange {
                what: "disk",
                first_sector,
                sector_count,
                size: limit,
            });
        }
        Ok(PartitionStream {
            disk,
            first_sector,
            sector_count,
            position: 0,
            window_start: 0,
            window: Vec::new(),
        })
    }

    /// Creates a stream over a whole disk, for an image file that holds one
    /// partition. The size of the disk has to be known.
    pub fn whole(disk: D) -> Result<Self> {
        let sector_count = disk.sector_count().ok_or(Error::OutOfRange {
            what: "disk",
            first_sector: 0,
            sector_count: 0,
            size: 0,
        })?;
        Self::new(disk, 0, sector_count)
    }

    /// First sector of the range on the disk.
    pub fn first_sector(&self) -> u64 {
        self.first_sector
    }

    /// Number of sectors of the range.
    pub fn sector_count(&self) -> u64 {
        self.sector_count
    }

    /// Size of the range in bytes.
    pub fn len(&self) -> u64 {
        self.sector_count * SECTOR
    }

    /// Returns whether the range has no sectors.
    pub fn is_empty(&self) -> bool {
        self.sector_count == 0
    }

    /// Gives the disk back.
    pub fn into_inner(self) -> D {
        self.disk
    }

    /// Makes the window hold the sector `sector` of the range.
    fn load_window(&mut self, sector: u64) -> Result<()> {
        let held = (self.window.len() / SECTOR_SIZE) as u64;
        if sector >= self.window_start && sector < self.window_start + held {
            return Ok(());
        }
        let start = sector / WINDOW_SECTORS * WINDOW_SECTORS;
        let count = WINDOW_SECTORS.min(self.sector_count - start);
        // Nothing is kept when the read fails.
        self.window.clear();
        let mut window = vec![0u8; count as usize * SECTOR_SIZE];
        self.disk
            .read_sectors(self.first_sector + start, &mut window)?;
        self.window = window;
        self.window_start = start;
        Ok(())
    }

    fn read_some(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let left = self.len().saturating_sub(self.position);
        let wanted = (buffer.len() as u64).min(left) as usize;
        if wanted == 0 {
            return Ok(0);
        }
        let sector = self.position / SECTOR;
        let offset = (self.position % SECTOR) as usize;

        // A large read that starts at a sector goes straight to the disk.
        if offset == 0 && wanted >= WINDOW_SECTORS as usize * SECTOR_SIZE {
            let whole = wanted / SECTOR_SIZE * SECTOR_SIZE;
            self.disk
                .read_sectors(self.first_sector + sector, &mut buffer[..whole])?;
            self.position += whole as u64;
            return Ok(whole);
        }

        self.load_window(sector)?;
        let start = (sector - self.window_start) as usize * SECTOR_SIZE + offset;
        let count = wanted.min(self.window.len() - start);
        buffer[..count].copy_from_slice(&self.window[start..start + count]);
        self.position += count as u64;
        Ok(count)
    }

    fn write_some(&mut self, data: &[u8]) -> Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        let left = self.len().saturating_sub(self.position);
        if left == 0 {
            let sector = self.position / SECTOR;
            return Err(Error::OutOfRange {
                what: "partition",
                first_sector: sector,
                sector_count: 1,
                size: self.sector_count,
            });
        }
        let sector = self.position / SECTOR;
        let offset = (self.position % SECTOR) as usize;
        // At most one window of sectors at a time.
        let window_bytes = WINDOW_SECTORS as usize * SECTOR_SIZE;
        let count = (data.len() as u64)
            .min(left)
            .min((window_bytes - offset) as u64) as usize;
        let span = (offset + count).div_ceil(SECTOR_SIZE);

        let mut sectors = vec![0u8; span * SECTOR_SIZE];
        if offset != 0 || !(offset + count).is_multiple_of(SECTOR_SIZE) {
            self.disk
                .read_sectors(self.first_sector + sector, &mut sectors)?;
        }
        sectors[offset..offset + count].copy_from_slice(&data[..count]);

        // The window is dropped first: after a failed write it is not known
        // what the disk holds.
        self.window.clear();
        self.disk
            .write_sectors(self.first_sector + sector, &sectors)?;
        self.position += count as u64;
        Ok(count)
    }
}

impl<D: SectorDisk> Read for PartitionStream<D> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        Ok(self.read_some(buffer)?)
    }
}

impl<D: SectorDisk> Write for PartitionStream<D> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Ok(self.write_some(data)?)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(self.disk.flush()?)
    }
}

impl<D: SectorDisk> Seek for PartitionStream<D> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(offset) => self.len().checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        match target {
            Some(target) => {
                self.position = target;
                Ok(target)
            }
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek to a negative or overflowing position",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::disk::StreamDisk;
    use crate::testing::{Counting, MemDisk};

    /// A disk whose every byte tells its position.
    fn disk(sectors: usize) -> MemDisk {
        let bytes = (0..sectors * SECTOR_SIZE)
            .map(|index| (index % 251) as u8 ^ (index / 251) as u8)
            .collect();
        StreamDisk::new(Cursor::new(bytes))
    }

    fn bytes(disk: MemDisk) -> Vec<u8> {
        disk.into_inner().into_inner()
    }

    fn counting(sectors: usize) -> Counting<MemDisk> {
        Counting::new(disk(sectors))
    }

    #[test]
    fn reads_any_range_of_the_partition() {
        let image = bytes(disk(0x400));
        let (first, count) = (0x10u64, 0x300u64);
        let partition =
            &image[first as usize * SECTOR_SIZE..(first + count) as usize * SECTOR_SIZE];

        let mut stream = PartitionStream::new(disk(0x400), first, count).unwrap();
        assert_eq!(stream.len(), count * SECTOR);
        assert_eq!(stream.first_sector(), first);
        assert_eq!(stream.sector_count(), count);
        assert!(!stream.is_empty());

        // The whole partition, in one go.
        let mut all = Vec::new();
        stream.read_to_end(&mut all).unwrap();
        assert_eq!(all, partition);
        assert_eq!(stream.read(&mut [0u8; 16]).unwrap(), 0);

        // Small and large reads at odd places, across sectors and windows.
        for (offset, len) in [
            (0usize, 1usize),
            (1, 1),
            (511, 2),
            (510, 1030),
            (0xFFFF, 2),
            (0x1_0000 - 7, 0x2_0000 + 13),
            (0x200, 0x1_0000),
            (0x1_0000, 0x3_0000),
            (partition.len() - 5, 5),
        ] {
            stream.seek(SeekFrom::Start(offset as u64)).unwrap();
            let mut buffer = vec![0u8; len];
            stream.read_exact(&mut buffer).unwrap();
            assert_eq!(
                buffer,
                partition[offset..offset + len],
                "{offset:#x} {len:#x}"
            );
        }

        // Past the end.
        stream.seek(SeekFrom::End(-3)).unwrap();
        let mut buffer = [0u8; 8];
        assert_eq!(stream.read(&mut buffer).unwrap(), 3);
        assert_eq!(buffer[..3], partition[partition.len() - 3..]);
        stream.seek(SeekFrom::End(100)).unwrap();
        assert_eq!(stream.read(&mut buffer).unwrap(), 0);
    }

    #[test]
    fn small_reads_share_one_transfer() {
        let mut stream = PartitionStream::new(counting(0x400), 0x10, 0x300).unwrap();
        let mut buffer = [0u8; 100];
        for offset in [0u64, 300, 0x8000, 0xFFF0 - 100] {
            stream.seek(SeekFrom::Start(offset)).unwrap();
            stream.read_exact(&mut buffer).unwrap();
        }
        // Into the next window.
        stream.seek(SeekFrom::Start(0x1_0000 - 50)).unwrap();
        stream.read_exact(&mut buffer).unwrap();
        // The last window of the partition is shorter.
        stream.seek(SeekFrom::End(-100)).unwrap();
        stream.read_exact(&mut buffer).unwrap();
        // A large aligned read does not go through the window.
        stream.seek(SeekFrom::Start(0x400)).unwrap();
        let mut large = vec![0u8; 0x2_0000 + 5];
        stream.read_exact(&mut large).unwrap();

        let counted = stream.into_inner();
        assert_eq!(
            counted.reads,
            [
                (0x10, 0x80),
                (0x90, 0x80),
                (0x10 + 0x280, 0x80),
                (0x12, 0x100),
                (0x10 + 0x100, 0x80)
            ]
        );
        assert!(counted.writes.is_empty());
    }

    #[test]
    fn writes_touch_only_the_bytes_that_were_given() {
        let original = bytes(disk(0x400));
        let (first, count) = (0x10usize, 0x300usize);
        let start = first * SECTOR_SIZE;

        for (offset, len) in [
            (0usize, 1usize),
            (5, 3),
            (0x200, 0x200),
            (0x1FF, 2),
            (0x1F0, 0x420),
            (0x400, 0x1_0000),
            (0xFFFE, 0x2_0005),
            (count * SECTOR_SIZE - 1, 1),
            (count * SECTOR_SIZE - 0x200, 0x200),
        ] {
            let mut stream = PartitionStream::new(disk(0x400), first as u64, count as u64).unwrap();
            // Fill the window, so that a stale window would show.
            stream.seek(SeekFrom::Start(offset as u64)).unwrap();
            stream.read_exact(&mut [0u8; 1]).unwrap();

            let data: Vec<u8> = (0..len).map(|index| 0xA5 ^ (index % 199) as u8).collect();
            stream.seek(SeekFrom::Start(offset as u64)).unwrap();
            stream.write_all(&data).unwrap();
            stream.flush().unwrap();

            // The stream reads the new bytes back.
            stream.seek(SeekFrom::Start(offset as u64)).unwrap();
            let mut back = vec![0u8; len];
            stream.read_exact(&mut back).unwrap();
            assert_eq!(back, data, "{offset:#x} {len:#x}");

            let mut expected = original.clone();
            expected[start + offset..start + offset + len].copy_from_slice(&data);
            assert!(
                bytes(stream.into_inner()) == expected,
                "{offset:#x} {len:#x}"
            );
        }
    }

    #[test]
    fn whole_sectors_are_written_without_reading_them() {
        let mut stream = PartitionStream::new(counting(0x400), 0x10, 0x300).unwrap();
        stream.seek(SeekFrom::Start(0x400)).unwrap();
        stream.write_all(&[0x5A; 0x600]).unwrap();
        // A part of a sector needs the rest of that sector.
        stream.seek(SeekFrom::Start(0x1003)).unwrap();
        stream.write_all(&[0x5A; 4]).unwrap();
        stream.flush().unwrap();

        let counted = stream.into_inner();
        assert_eq!(counted.reads, [(0x18, 1)]);
        assert_eq!(counted.writes, [(0x12, 3), (0x18, 1)]);
        assert_eq!(counted.flushes, 1);
    }

    #[test]
    fn nothing_is_written_outside_the_partition() {
        let original = bytes(disk(0x40));
        let mut stream = PartitionStream::new(disk(0x40), 0x10, 0x20).unwrap();

        // A write that reaches the end is cut there.
        stream.seek(SeekFrom::End(-2)).unwrap();
        assert_eq!(stream.write(&[1, 2, 3, 4]).unwrap(), 2);
        // And the next one fails.
        let error = stream.write(&[5]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(stream.write_all(&[5, 6]).is_err());
        stream.seek(SeekFrom::End(10)).unwrap();
        assert!(stream.write(&[7]).is_err());
        // Writing nothing is fine anywhere.
        assert_eq!(stream.write(&[]).unwrap(), 0);

        let image = bytes(stream.into_inner());
        let end = 0x30 * SECTOR_SIZE;
        assert_eq!(image[end - 2..end], [1, 2]);
        assert_eq!(image[..end - 2], original[..end - 2]);
        assert_eq!(image[end..], original[end..]);
    }

    #[test]
    fn seeks_like_a_file() {
        let mut stream = PartitionStream::new(disk(0x40), 0x10, 0x20).unwrap();
        assert_eq!(stream.seek(SeekFrom::End(0)).unwrap(), 0x4000);
        assert_eq!(stream.seek(SeekFrom::Current(-0x1000)).unwrap(), 0x3000);
        assert_eq!(stream.seek(SeekFrom::Current(0x10)).unwrap(), 0x3010);
        assert_eq!(stream.stream_position().unwrap(), 0x3010);
        assert!(stream.seek(SeekFrom::Current(-0x3011)).is_err());
        assert!(stream.seek(SeekFrom::End(-0x4001)).is_err());
        // The position is kept after a failed seek.
        assert_eq!(stream.stream_position().unwrap(), 0x3010);
        // Far past the end is a position like any other, until it overflows.
        let far = 0x3010 + i64::MAX as u64;
        assert_eq!(stream.seek(SeekFrom::Current(i64::MAX)).unwrap(), far);
        assert!(stream.seek(SeekFrom::Current(i64::MAX)).is_err());
        assert_eq!(stream.stream_position().unwrap(), far);
        assert_eq!(stream.read(&mut [0u8; 4]).unwrap(), 0);
        assert_eq!(stream.seek(SeekFrom::Start(7)).unwrap(), 7);
    }

    #[test]
    fn the_range_has_to_be_on_the_disk() {
        assert!(matches!(
            PartitionStream::new(disk(0x40), 0x30, 0x11),
            Err(Error::OutOfRange {
                what: "disk",
                first_sector: 0x30,
                sector_count: 0x11,
                size: 0x40
            })
        ));
        assert!(matches!(
            PartitionStream::new(disk(0x40), u64::MAX, 2),
            Err(Error::OutOfRange { .. })
        ));
        let empty = PartitionStream::new(disk(0x40), 0x40, 0).unwrap();
        assert!(empty.is_empty());

        let whole = PartitionStream::whole(disk(0x40)).unwrap();
        assert_eq!(whole.len(), 0x8000);
        assert!(PartitionStream::whole(disk(0x40).with_sector_count(None)).is_err());
    }

    #[test]
    fn errors_of_the_disk_come_out_as_io_errors() {
        // The disk is shorter than the partition says and does not know it.
        let short = disk(0x20).with_sector_count(None);
        let mut stream = PartitionStream::new(short, 0x10, 0x40).unwrap();
        stream.seek(SeekFrom::Start(0x2800)).unwrap();
        let error = stream.read(&mut [0u8; 4]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert!(matches!(
            error
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<Error>()),
            Some(Error::EndOfDisk { .. })
        ));

        let mut stream = PartitionStream::new(disk(0x40).read_only(), 0x10, 0x20).unwrap();
        let error = stream.write(&[1]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_fat_file_system_works_on_a_partition() {
        let (first, count) = (0x40u64, 0x1000u64);
        let mut stream = PartitionStream::new(disk(0x1100), first, count).unwrap();
        fatfs::format_volume(&mut stream, fatfs::FormatVolumeOptions::new()).unwrap();
        {
            let fs = fatfs::FileSystem::new(&mut stream, fatfs::FsOptions::new()).unwrap();
            let root = fs.root_dir();
            root.create_dir("EFI").unwrap();
            let mut file = root.create_file("EFI/boot.efi").unwrap();
            file.write_all(&[0x42; 0x2345]).unwrap();
        }

        let original = bytes(disk(0x1100));
        let image = bytes(stream.into_inner());
        let (start, end) = (
            first as usize * SECTOR_SIZE,
            (first + count) as usize * SECTOR_SIZE,
        );
        assert!(image[..start] == original[..start]);
        assert!(image[end..] == original[end..]);

        // The partition alone is a FAT image with that file.
        let mut partition = Cursor::new(image[start..end].to_vec());
        let fs = fatfs::FileSystem::new(&mut partition, fatfs::FsOptions::new()).unwrap();
        let mut content = Vec::new();
        fs.root_dir()
            .open_file("efi/BOOT.EFI")
            .unwrap()
            .read_to_end(&mut content)
            .unwrap();
        assert_eq!(content, [0x42; 0x2345]);
    }
}
