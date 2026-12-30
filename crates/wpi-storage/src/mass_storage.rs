//! The operations of the `MassStorage` class of the C#.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use wpi_bytes::checksum::crc32;
use wpi_bytes::le;
use wpi_gpt::{Gpt, Partition};

use crate::disk::{SECTOR, SECTOR_SIZE, SectorDisk, check_range};
use crate::layout::{EfiespInfo, VolumeKind};
use crate::stream::PartitionStream;
use crate::{Error, Result};

/// Number of sectors that the dump and restore loops of the C# move at a
/// time: a buffer of 0x10000 bytes.
const CHUNK_SECTORS: u64 = 0x80;

/// How far a dump or a restore has come. It is reported after every chunk of
/// at most 0x80 sectors.
///
/// The `ProgressUpdater` of the C# turns the same numbers into a percentage
/// and an estimate of the time that is left, at most twice a second. That is
/// left to the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Sectors that were moved so far.
    pub sectors_done: u64,
    /// Sectors of the whole operation.
    pub sectors_total: u64,
}

/// The storage of a phone in Mass Storage mode: its whole eMMC as a disk with
/// a GUID partition table.
///
/// This is the `MassStorage` class of the C#, without the parts that find the
/// disk (see [`find_phone_disks`](crate::find_phone_disks)) and that reboot
/// the phone through its serial port. `D` is the disk of the phone, or an
/// image of it.
///
/// The C# opens and closes the drive around every operation. Here the disk is
/// open as long as this value lives; give it up with
/// [`into_inner`](Self::into_inner) or drop it.
///
/// Every operation that writes ends with a flush of the disk.
#[derive(Debug)]
pub struct MassStorage<D> {
    disk: D,
}

impl<D: SectorDisk> MassStorage<D> {
    /// Wraps the disk of a phone.
    pub fn new(disk: D) -> Self {
        MassStorage { disk }
    }

    /// The disk.
    pub fn disk_mut(&mut self) -> &mut D {
        &mut self.disk
    }

    /// Gives the disk back.
    pub fn into_inner(self) -> D {
        self.disk
    }

    /// Reads `sector_count` sectors, starting at `first_sector`.
    ///
    /// The C# `ReadSectors` does not look at how much was read and returns
    /// zeros for what is missing. Here a short read is an error.
    pub fn read_sectors(&mut self, first_sector: u64, sector_count: u64) -> Result<Vec<u8>> {
        let out_of_range = || Error::OutOfRange {
            what: "disk",
            first_sector,
            sector_count,
            size: self.disk.sector_count().unwrap_or(u64::MAX / SECTOR),
        };
        let len = sector_count
            .checked_mul(SECTOR)
            .and_then(|len| usize::try_from(len).ok())
            .ok_or_else(out_of_range)?;
        // Checked before the memory is taken: a wrong sector count from a
        // damaged partition table must not ask for the whole address space.
        check_range("disk", first_sector, len, self.disk.sector_count())?;
        let mut buffer = Vec::new();
        buffer.try_reserve_exact(len).map_err(|_| out_of_range())?;
        buffer.resize(len, 0);
        self.disk.read_sectors(first_sector, &mut buffer)?;
        Ok(buffer)
    }

    /// Writes whole sectors, starting at `first_sector`, in one transfer.
    pub fn write_sectors(&mut self, first_sector: u64, data: &[u8]) -> Result<()> {
        self.disk.write_sectors(first_sector, data)?;
        self.disk.flush()
    }

    /// Reads the partition table: sectors 1 to 33, as the C# does.
    pub fn read_gpt(&mut self) -> Result<Gpt> {
        Ok(Gpt::parse(self.read_sectors(1, 33)?)?)
    }

    /// Writes a partition table to the start of the disk.
    ///
    /// The sectors of `gpt` go where they came from: to sector 1 when they
    /// start with the GPT header, and to sector 0 when a protective MBR comes
    /// first. Call [`Gpt::rebuild`] after the last change to the partition
    /// list; this writes the sectors as they are.
    ///
    /// A table whose checksums are wrong is refused with
    /// [`Error::GptChecksum`], because the boot loader of the phone does not
    /// accept it. The C# (`TestCode.RewriteGPT`) writes any file to sector 1.
    /// Use [`write_sectors`](Self::write_sectors) for that.
    ///
    /// A backup table at the end of the disk is not written, as in the C#.
    pub fn write_gpt(&mut self, gpt: &Gpt) -> Result<()> {
        let first_sector = match gpt.header_offset() {
            0 => 1,
            SECTOR_SIZE => 0,
            header_offset => return Err(Error::MisplacedGpt { header_offset }),
        };
        if !gpt_checksums_match(gpt.buffer(), gpt.header_offset()) {
            return Err(Error::GptChecksum);
        }
        self.write_sectors(first_sector, gpt.buffer())
    }

    /// Reads the partition table and returns the partition with this name.
    ///
    /// The name is compared without regard to case, as everywhere in
    /// `wpi-gpt`. `BackupPartition` and `RestorePartition` of the C# compare
    /// exactly.
    pub fn partition(&mut self, name: &str) -> Result<Partition> {
        let gpt = self.read_gpt()?;
        gpt.partition(name)
            .cloned()
            .ok_or_else(|| Error::PartitionNotFound(name.to_owned()))
    }

    /// Opens a partition as a stream of bytes, for a file system to work on.
    pub fn open_partition(&mut self, partition: &Partition) -> Result<PartitionStream<&mut D>> {
        let (first_sector, sector_count) = partition_range(partition)?;
        PartitionStream::new(&mut self.disk, first_sector, sector_count)
    }

    /// Reads the partition table and opens the partition with this name as a
    /// stream of bytes.
    pub fn partition_stream(&mut self, name: &str) -> Result<PartitionStream<&mut D>> {
        let partition = self.partition(name)?;
        self.open_partition(&partition)
    }

    /// Reads a whole partition into memory, as the flows do with EFIESP and UEFI.
    pub fn read_partition(&mut self, name: &str) -> Result<Vec<u8>> {
        let partition = self.partition(name)?;
        let (first_sector, sector_count) = partition_range(&partition)?;
        self.read_sectors(first_sector, sector_count)
    }

    /// Looks at the first sector of a partition: NTFS, FAT, or encrypted
    /// with BitLocker.
    ///
    /// A phone with "Device encryption" turned on has a MainOS and a Data
    /// partition of the kind [`VolumeKind::BitLocker`]. No file on them can
    /// be read or patched; the partitions themselves can still be read.
    pub fn volume_kind(&mut self, name: &str) -> Result<VolumeKind> {
        let partition = self.partition(name)?;
        let (first_sector, _) = partition_range(&partition)?;
        Ok(VolumeKind::of(&self.read_sectors(first_sector, 1)?))
    }

    /// Reads the fields of EFIESP that tell whether the phone carries the
    /// second, unlocked EFIESP of the boot loader unlock.
    ///
    /// The C# reads the whole partition for this. Here only its first sector
    /// and the place in its middle are read.
    pub fn efiesp_info(&mut self) -> Result<EfiespInfo> {
        let partition = self.partition("EFIESP")?;
        let (first_sector, sector_count) = partition_range(&partition)?;
        let first = self.read_sectors(first_sector, 1)?;

        // Eight bytes at `bytes / 2 + 3`. With an odd number of sectors that
        // is in the middle of a sector.
        let offset = sector_count * SECTOR / 2 + 3;
        let middle_sector = offset / SECTOR;
        let last_sector = (offset + 7) / SECTOR;
        let oem_name = if last_sector < sector_count {
            let sectors = self.read_sectors(
                first_sector + middle_sector,
                last_sector - middle_sector + 1,
            )?;
            let start = (offset % SECTOR) as usize;
            Some(sectors[start..start + 8].to_vec())
        } else {
            None
        };
        Ok(EfiespInfo::from_parts(
            sector_count,
            &first,
            oem_name.as_deref(),
        ))
    }

    /// Copies `sector_count` sectors, starting at `first_sector`, to `out`.
    ///
    /// The sectors are read 0x80 at a time, as in the C#, and `progress` is
    /// called after each read. Where the C# writes a shorter dump without a
    /// word when the disk ends early, this fails.
    pub fn dump_sectors(
        &mut self,
        first_sector: u64,
        sector_count: u64,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        self.check_sectors(first_sector, sector_count)?;

        let mut buffer = vec![0u8; sector_count.min(CHUNK_SECTORS) as usize * SECTOR_SIZE];
        let mut done = 0;
        while done < sector_count {
            let count = CHUNK_SECTORS.min(sector_count - done);
            let chunk = &mut buffer[..count as usize * SECTOR_SIZE];
            self.disk.read_sectors(first_sector + done, chunk)?;
            out.write_all(chunk).map_err(Error::Output)?;
            done += count;
            progress(Progress {
                sectors_done: done,
                sectors_total: sector_count,
            });
        }
        out.flush().map_err(Error::Output)
    }

    /// Copies sectors to a new file. An existing file is replaced.
    ///
    /// The file is created after the range was checked against the size of
    /// the disk. When a read fails later, the file is left with what was
    /// read until then.
    pub fn dump_sectors_to_file(
        &mut self,
        first_sector: u64,
        sector_count: u64,
        path: impl AsRef<Path>,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        let path = path.as_ref();
        self.check_sectors(first_sector, sector_count)?;
        let mut file = File::create(path).map_err(|source| Error::file(path, source))?;
        self.dump_sectors(first_sector, sector_count, &mut file, progress)
            .map_err(|error| with_path(error, path))
    }

    /// Copies a partition to `out`.
    pub fn backup_partition(
        &mut self,
        name: &str,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        let partition = self.partition(name)?;
        let (first_sector, sector_count) = partition_range(&partition)?;
        self.dump_sectors(first_sector, sector_count, out, progress)
    }

    /// Copies a partition to a new file. An existing file is replaced.
    pub fn backup_partition_to_file(
        &mut self,
        name: &str,
        path: impl AsRef<Path>,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        let partition = self.partition(name)?;
        let (first_sector, sector_count) = partition_range(&partition)?;
        self.dump_sectors_to_file(first_sector, sector_count, path, progress)
    }

    /// Writes `len` bytes from `source` to the disk, starting at `first_sector`.
    ///
    /// The data is written 0x10000 bytes at a time, as in the C#, and
    /// `progress` is called after each write.
    ///
    /// `len` has to be a whole number of sectors. The C# writes the whole
    /// sectors of a file and drops the rest, or fails in the middle,
    /// depending on the size. Here nothing is written then.
    pub fn write_sectors_from(
        &mut self,
        first_sector: u64,
        source: &mut dyn Read,
        len: u64,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        if !len.is_multiple_of(SECTOR) {
            return Err(Error::NotWholeSectors { len });
        }
        let sector_count = len / SECTOR;
        self.check_sectors(first_sector, sector_count)?;

        let mut buffer = vec![0u8; sector_count.min(CHUNK_SECTORS) as usize * SECTOR_SIZE];
        let mut done = 0;
        while done < sector_count {
            let count = CHUNK_SECTORS.min(sector_count - done);
            let chunk = &mut buffer[..count as usize * SECTOR_SIZE];
            source.read_exact(chunk).map_err(Error::Input)?;
            self.disk.write_sectors(first_sector + done, chunk)?;
            done += count;
            progress(Progress {
                sectors_done: done,
                sectors_total: sector_count,
            });
        }
        self.disk.flush()
    }

    /// Writes a file to the disk, starting at `first_sector`. See
    /// [`write_sectors_from`](Self::write_sectors_from).
    pub fn write_sectors_from_file(
        &mut self,
        first_sector: u64,
        path: impl AsRef<Path>,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        let path = path.as_ref();
        let (mut file, len) = open_with_len(path)?;
        self.write_sectors_from(first_sector, &mut file, len, progress)
            .map_err(|error| with_path(error, path))
    }

    /// Writes `len` bytes from `source` to the start of a partition.
    ///
    /// Data that is larger than the partition is refused with
    /// [`Error::ImageTooLarge`] before anything is written. Smaller data
    /// leaves the rest of the partition as it is.
    ///
    /// Windows does not let anyone write below a file system that it has
    /// mounted, so the C# notes that partitions with a file system are better
    /// restored in Flash mode. [`PhoneDisk::open`](crate::PhoneDisk::open)
    /// dismounts them.
    pub fn restore_partition(
        &mut self,
        name: &str,
        source: &mut dyn Read,
        len: u64,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        let partition = self.partition(name)?;
        let (first_sector, sector_count) = partition_range(&partition)?;
        // The size of a partition from a table can be anything.
        let partition_bytes = sector_count.saturating_mul(SECTOR);
        if len > partition_bytes {
            return Err(Error::ImageTooLarge {
                partition: partition.name,
                image_bytes: len,
                partition_bytes,
            });
        }
        self.write_sectors_from(first_sector, source, len, progress)
    }

    /// Writes a file to the start of a partition. See
    /// [`restore_partition`](Self::restore_partition).
    pub fn restore_partition_from_file(
        &mut self,
        path: impl AsRef<Path>,
        name: &str,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        let path = path.as_ref();
        let (mut file, len) = open_with_len(path)?;
        self.restore_partition(name, &mut file, len, progress)
            .map_err(|error| with_path(error, path))
    }

    /// Checks a range against the size of the disk, when that is known.
    fn check_sectors(&self, first_sector: u64, sector_count: u64) -> Result<()> {
        let limit = self.disk.sector_count().unwrap_or(u64::MAX / SECTOR);
        let fits = first_sector
            .checked_add(sector_count)
            .is_some_and(|end| end <= limit);
        if fits {
            Ok(())
        } else {
            Err(Error::OutOfRange {
                what: "disk",
                first_sector,
                sector_count,
                size: limit,
            })
        }
    }
}

/// A progress callback that does nothing.
pub fn no_progress(_: Progress) {}

/// First sector and number of sectors of a partition, which is at least one.
///
/// An entry whose last sector lies before its first is refused: its size
/// would be nothing, or wrap around to almost 2^64 sectors.
pub(crate) fn partition_range(partition: &Partition) -> Result<(u64, u64)> {
    let (first_sector, last_sector) = (partition.first_sector(), partition.last_sector());
    let count = last_sector
        .checked_sub(first_sector)
        .and_then(|difference| difference.checked_add(1));
    match count {
        Some(count) => Ok((first_sector, count)),
        None => Err(Error::BadPartitionEntry {
            name: partition.name.clone(),
            first_sector,
            last_sector,
        }),
    }
}

/// Checks the two checksums of a partition table: over the header, and over
/// the partition entries.
fn gpt_checksums_match(buffer: &[u8], header_offset: usize) -> bool {
    let check = || -> Option<bool> {
        let header_size = le::read_u32(buffer, header_offset + 0x0C).ok()? as usize;
        let header_crc = le::read_u32(buffer, header_offset + 0x10).ok()?;
        let entry_count = le::read_u32(buffer, header_offset + 0x50).ok()? as usize;
        let entry_size = le::read_u32(buffer, header_offset + 0x54).ok()? as usize;
        let table_crc = le::read_u32(buffer, header_offset + 0x58).ok()?;

        let mut header = buffer
            .get(header_offset..header_offset.checked_add(header_size)?)?
            .to_vec();
        header.get_mut(0x10..0x14)?.fill(0);

        // The table follows the header one sector later, as `wpi-gpt` reads it.
        let table_offset = header_offset + SECTOR_SIZE;
        let table_size = entry_count.checked_mul(entry_size)?;
        let table = buffer.get(table_offset..table_offset.checked_add(table_size)?)?;

        Some(crc32(&header) == header_crc && crc32(table) == table_crc)
    };
    check().unwrap_or(false)
}

fn open_with_len(path: &Path) -> Result<(File, u64)> {
    let file = File::open(path).map_err(|source| Error::file(path, source))?;
    let len = file
        .metadata()
        .map_err(|source| Error::file(path, source))?
        .len();
    Ok((file, len))
}

/// Names the file in an error of its reader or writer.
fn with_path(error: Error, path: &Path) -> Error {
    match error {
        Error::Output(source) | Error::Input(source) => Error::file(path, source),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use wpi_patch::PatchTarget;

    use super::*;
    use crate::testing::{Counting, MemDisk, PHONE_PARTITIONS, disk_image, gpt_sectors, mem_disk};

    const DISK_SECTORS: usize = 0x400;

    fn phone() -> Vec<u8> {
        disk_image(PHONE_PARTITIONS, DISK_SECTORS)
    }

    fn storage() -> MassStorage<MemDisk> {
        MassStorage::new(mem_disk(phone()))
    }

    fn image(storage: MassStorage<MemDisk>) -> Vec<u8> {
        storage.into_inner().into_inner().into_inner()
    }

    fn sectors(first: usize, count: usize) -> std::ops::Range<usize> {
        first * SECTOR_SIZE..(first + count) * SECTOR_SIZE
    }

    /// Partitions of sizes around the chunk size of the dump and restore loops.
    const CHUNK_PARTITIONS: &[(&str, u64, u64)] = &[
        ("ONE", 0x40, 0x40),
        ("SHORT", 0x80, 0xFE),
        ("EXACT", 0x100, 0x17F),
        ("LONG", 0x180, 0x200),
        ("DOUBLE", 0x280, 0x37F),
        ("ODD", 0x380, 0x3DD),
    ];

    #[test]
    fn reads_and_writes_sector_ranges() {
        let original = phone();
        let mut storage = storage();
        assert_eq!(storage.read_sectors(0, 1).unwrap(), original[sectors(0, 1)]);
        assert_eq!(
            storage.read_sectors(0x123, 0x45).unwrap(),
            original[sectors(0x123, 0x45)]
        );
        assert!(storage.read_sectors(0x3FF, 0).unwrap().is_empty());

        let data: Vec<u8> = (0..3 * SECTOR_SIZE)
            .map(|index| (index % 7) as u8)
            .collect();
        storage.write_sectors(0x222, &data).unwrap();
        assert_eq!(storage.read_sectors(0x222, 3).unwrap(), data);

        let mut expected = original;
        expected[sectors(0x222, 3)].copy_from_slice(&data);
        assert!(image(storage) == expected);
    }

    #[test]
    fn ranges_outside_the_disk_are_refused() {
        let mut storage = storage();
        assert!(matches!(
            storage.read_sectors(0x3FF, 2),
            Err(Error::OutOfRange {
                what: "disk",
                first_sector: 0x3FF,
                sector_count: 2,
                size: 0x400
            })
        ));
        // A sector count from a damaged table must not take the memory for it.
        for count in [u64::MAX, u64::MAX / 0x200, 1 << 55, 1 << 40] {
            assert!(matches!(
                storage.read_sectors(1, count),
                Err(Error::OutOfRange { .. })
            ));
        }
        assert!(matches!(
            storage.write_sectors(0x400, &[0u8; SECTOR_SIZE]),
            Err(Error::OutOfRange { .. })
        ));
        assert!(matches!(
            storage.write_sectors(0, &[0u8; 100]),
            Err(Error::NotWholeSectors { len: 100 })
        ));
        assert!(matches!(
            storage.dump_sectors(0x300, 0x101, &mut Vec::new(), &mut no_progress),
            Err(Error::OutOfRange { .. })
        ));
        assert!(matches!(
            storage.write_sectors_from(
                0x3FF,
                &mut Cursor::new(vec![0u8; 0x400]),
                0x400,
                &mut no_progress
            ),
            Err(Error::OutOfRange { .. })
        ));
        assert!(image(storage) == phone());
    }

    #[test]
    fn a_short_read_is_an_error() {
        // A disk that does not know its size, like a physical drive of Windows.
        let disk = mem_disk(phone()).with_sector_count(None);
        let mut storage = MassStorage::new(disk);
        assert_eq!(storage.read_sectors(0x3FF, 1).unwrap().len(), SECTOR_SIZE);
        assert!(matches!(
            storage.read_sectors(0x3FF, 2),
            Err(Error::EndOfDisk {
                first_sector: 0x3FF,
                sector_count: 2
            })
        ));

        // The dump stops with what it has, and says so.
        let mut out = Vec::new();
        let mut reported = Vec::new();
        let result = storage.dump_sectors(0x300, 0x180, &mut out, &mut |progress| {
            reported.push(progress.sectors_done);
        });
        assert!(matches!(
            result,
            Err(Error::EndOfDisk {
                first_sector: 0x400,
                sector_count: 0x80
            })
        ));
        assert_eq!(out.len(), 0x100 * SECTOR_SIZE);
        assert_eq!(reported, [0x80, 0x100]);
    }

    #[test]
    fn reads_the_partition_table() {
        let mut storage = MassStorage::new(Counting::new(mem_disk(phone())));
        let gpt = storage.read_gpt().unwrap();
        // Sectors 1 to 33, as the C# reads them.
        assert_eq!(storage.disk_mut().reads, [(1, 33)]);
        assert_eq!(gpt.header_offset(), 0);
        let names: Vec<&str> = gpt.partitions.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "DPP", "SBL1", "UEFI", "TZ", "PLAT", "EFIESP", "MMOS", "MainOS", "Data"
            ]
        );

        let main_os = storage.partition("MainOS").unwrap();
        assert_eq!(
            (main_os.first_sector(), main_os.last_sector()),
            (0x200, 0x2FF)
        );
        // Names are compared without regard to case.
        assert_eq!(storage.partition("mainos").unwrap(), main_os);
        assert_eq!(storage.partition("EFIESP").unwrap().first_sector(), 0x100);
        assert!(matches!(
            storage.partition("BACKUP_EFIESP"),
            Err(Error::PartitionNotFound(name)) if name == "BACKUP_EFIESP"
        ));

        // A disk without a partition table.
        let mut blank = MassStorage::new(mem_disk(vec![0u8; 0x100 * SECTOR_SIZE]));
        assert!(matches!(
            blank.read_gpt(),
            Err(Error::Gpt(wpi_gpt::Error::SignatureNotFound))
        ));
        assert!(matches!(blank.partition("MainOS"), Err(Error::Gpt(_))));
    }

    #[test]
    fn dumps_sectors_in_chunks_of_0x80() {
        let original = phone();
        for (first, count) in [
            (0x40u64, 0u64),
            (0x40, 1),
            (0x41, 0x7F),
            (0x40, 0x80),
            (0x3F, 0x81),
            (0x100, 0x100),
            (0x100, 0x101),
            (0, 0x400),
        ] {
            let mut storage = MassStorage::new(Counting::new(mem_disk(original.clone())));
            let mut out = Vec::new();
            let mut reported = Vec::new();
            storage
                .dump_sectors(first, count, &mut out, &mut |progress| {
                    reported.push(progress);
                })
                .unwrap();
            assert!(out == original[sectors(first as usize, count as usize)]);

            // One read and one report for every 0x80 sectors, and a last
            // shorter one.
            let mut expected_reads = Vec::new();
            let mut expected_reports = Vec::new();
            let mut done = 0;
            while done < count {
                let chunk = (count - done).min(0x80);
                expected_reads.push((first + done, chunk as usize));
                done += chunk;
                expected_reports.push(Progress {
                    sectors_done: done,
                    sectors_total: count,
                });
            }
            assert_eq!(
                storage.disk_mut().reads,
                expected_reads,
                "{first:#x} {count:#x}"
            );
            assert_eq!(reported, expected_reports);
            assert!(storage.disk_mut().writes.is_empty());
        }
    }

    #[test]
    fn backs_up_partitions() {
        let original = disk_image(CHUNK_PARTITIONS, DISK_SECTORS);
        let dir = tempfile::tempdir().unwrap();

        for (name, first, last) in CHUNK_PARTITIONS {
            let count = (last - first + 1) as usize;
            let expected = &original[sectors(*first as usize, count)];
            let mut storage = MassStorage::new(mem_disk(original.clone()));

            let mut out = Vec::new();
            let mut last_report = None;
            storage
                .backup_partition(name, &mut out, &mut |progress| last_report = Some(progress))
                .unwrap();
            assert!(out == expected, "{name}");
            assert_eq!(
                last_report,
                Some(Progress {
                    sectors_done: count as u64,
                    sectors_total: count as u64
                })
            );

            // To a file. An existing file is replaced.
            let path = dir.path().join(format!("{name}.bin"));
            std::fs::write(&path, vec![0xEE; 0x40000]).unwrap();
            storage
                .backup_partition_to_file(&name.to_lowercase(), &path, &mut no_progress)
                .unwrap();
            assert!(std::fs::read(&path).unwrap() == expected, "{name}");
            assert!(image(storage) == original);
        }

        let mut storage = MassStorage::new(mem_disk(original));
        assert!(matches!(
            storage.backup_partition("MainOS", &mut Vec::new(), &mut no_progress),
            Err(Error::PartitionNotFound(_))
        ));
        // Nothing is created for a partition that does not exist,
        let missing = dir.path().join("missing.bin");
        assert!(
            storage
                .backup_partition_to_file("MainOS", &missing, &mut no_progress)
                .is_err()
        );
        assert!(!missing.exists());
        // nor for sectors that the disk does not have.
        assert!(matches!(
            storage.dump_sectors_to_file(0x3F0, 0x20, &missing, &mut no_progress),
            Err(Error::OutOfRange { .. })
        ));
        assert!(!missing.exists());
        // A file that cannot be created is named.
        let nowhere = dir.path().join("no").join("where.bin");
        assert!(matches!(
            storage.dump_sectors_to_file(0, 1, &nowhere, &mut no_progress),
            Err(Error::File { path, .. }) if path == nowhere
        ));
    }

    #[test]
    fn restores_partitions() {
        let original = disk_image(CHUNK_PARTITIONS, DISK_SECTORS);
        let dir = tempfile::tempdir().unwrap();

        for (name, first, last) in CHUNK_PARTITIONS {
            let size = (last - first + 1) as usize;
            // The whole partition, less than it, and nothing.
            for count in [size, size - 1, size.min(0x80), 0] {
                let data: Vec<u8> = (0..count * SECTOR_SIZE)
                    .map(|index| 0x5A ^ (index % 241) as u8)
                    .collect();
                let mut expected = original.clone();
                expected[sectors(*first as usize, count)].copy_from_slice(&data);

                let mut storage = MassStorage::new(Counting::new(mem_disk(original.clone())));
                let mut reported = Vec::new();
                storage
                    .restore_partition(
                        name,
                        &mut Cursor::new(&data),
                        data.len() as u64,
                        &mut |progress| reported.push(progress.sectors_done),
                    )
                    .unwrap();

                // 0x10000 bytes at a time.
                let mut expected_writes = Vec::new();
                let mut expected_reports = Vec::new();
                let mut done = 0;
                while done < count {
                    let chunk = (count - done).min(0x80);
                    expected_writes.push((first + done as u64, chunk));
                    done += chunk;
                    expected_reports.push(done as u64);
                }
                assert_eq!(
                    storage.disk_mut().writes,
                    expected_writes,
                    "{name} {count:#x}"
                );
                assert_eq!(reported, expected_reports);
                assert_eq!(storage.disk_mut().flushes, 1);
                let counting = storage.into_inner();
                assert!(counting.disk.into_inner().into_inner() == expected);

                // The same from a file.
                let path = dir.path().join("image.bin");
                std::fs::write(&path, &data).unwrap();
                let mut storage = MassStorage::new(mem_disk(original.clone()));
                storage
                    .restore_partition_from_file(&path, &name.to_uppercase(), &mut no_progress)
                    .unwrap();
                assert!(image(storage) == expected);
            }
        }
    }

    #[test]
    fn a_restore_that_does_not_fit_writes_nothing() {
        let original = disk_image(CHUNK_PARTITIONS, DISK_SECTORS);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.bin");

        // One sector too many, and one byte too many.
        for (name, len) in [
            ("ONE", 2 * SECTOR_SIZE),
            ("ONE", SECTOR_SIZE + 1),
            ("EXACT", 0x81 * SECTOR_SIZE),
            ("ODD", 0x5E * SECTOR_SIZE + 1),
        ] {
            let mut storage = MassStorage::new(Counting::new(mem_disk(original.clone())));
            let data = vec![0xCC; len];
            let result = storage.restore_partition(
                name,
                &mut Cursor::new(&data),
                len as u64,
                &mut no_progress,
            );
            match result {
                Err(Error::ImageTooLarge {
                    partition,
                    image_bytes,
                    partition_bytes,
                }) => {
                    assert_eq!(partition, name);
                    assert_eq!(image_bytes, len as u64);
                    assert!(partition_bytes < image_bytes);
                }
                other => panic!("unexpected result {other:?}"),
            }
            std::fs::write(&path, &data).unwrap();
            assert!(matches!(
                storage.restore_partition_from_file(&path, name, &mut no_progress),
                Err(Error::ImageTooLarge { .. })
            ));
            assert!(storage.disk_mut().writes.is_empty());
        }

        // Data that does not end at a sector is refused as a whole. The C#
        // drops the last part of such a file, or fails in the middle of it.
        for len in [1, 0x1FF, 0x201, 0x10000 + 0x100, 0x80 * SECTOR_SIZE - 1] {
            let mut storage = MassStorage::new(Counting::new(mem_disk(original.clone())));
            let data = vec![0xCC; len];
            assert!(matches!(
                storage.restore_partition(
                    "DOUBLE",
                    &mut Cursor::new(&data),
                    len as u64,
                    &mut no_progress
                ),
                Err(Error::NotWholeSectors { len: refused }) if refused == len as u64
            ));
            assert!(storage.disk_mut().writes.is_empty());
        }

        let mut storage = MassStorage::new(mem_disk(original.clone()));
        assert!(matches!(
            storage.restore_partition("MainOS", &mut Cursor::new(&[]), 0, &mut no_progress),
            Err(Error::PartitionNotFound(_))
        ));
        let missing = dir.path().join("missing.bin");
        assert!(matches!(
            storage.restore_partition_from_file(&missing, "ONE", &mut no_progress),
            Err(Error::File { path, .. }) if path == missing
        ));
        assert!(image(storage) == original);
    }

    #[test]
    fn a_source_that_ends_early_is_an_error() {
        let mut storage = MassStorage::new(Counting::new(mem_disk(phone())));
        let data = vec![0xCC; 0x90 * SECTOR_SIZE];
        let result = storage.write_sectors_from(
            0x200,
            &mut Cursor::new(&data),
            0x100 * SECTOR_SIZE as u64,
            &mut no_progress,
        );
        assert!(matches!(
            result,
            Err(Error::Input(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof
        ));
        // The first chunk was written before the source ended.
        assert_eq!(storage.disk_mut().writes, [(0x200, 0x80)]);
    }

    #[test]
    fn writes_sectors_from_a_file() {
        let original = phone();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sectors.bin");
        let data: Vec<u8> = (0..0x123 * SECTOR_SIZE)
            .map(|index| (index % 13) as u8)
            .collect();
        std::fs::write(&path, &data).unwrap();

        let mut storage = MassStorage::new(mem_disk(original.clone()));
        let mut reported = Vec::new();
        storage
            .write_sectors_from_file(0x80, &path, &mut |progress| reported.push(progress))
            .unwrap();
        assert_eq!(
            reported.last(),
            Some(&Progress {
                sectors_done: 0x123,
                sectors_total: 0x123
            })
        );
        assert_eq!(reported.len(), 3);

        let mut expected = original;
        expected[sectors(0x80, 0x123)].copy_from_slice(&data);
        assert!(image(storage) == expected);
    }

    #[test]
    fn writes_a_partition_table() {
        let original = phone();
        let mut storage = MassStorage::new(Counting::new(mem_disk(original.clone())));

        // A table that was read from sector 1 goes back to sector 1.
        let mut gpt = storage.read_gpt().unwrap();
        gpt.partition_mut("MMOS").unwrap().name = "BACKUP_EFIESP".to_owned();
        gpt.rebuild().unwrap();
        storage.write_gpt(&gpt).unwrap();
        assert_eq!(storage.disk_mut().writes, [(1, 33)]);
        assert_eq!(storage.disk_mut().flushes, 1);
        assert!(storage.partition("BACKUP_EFIESP").is_ok());
        assert!(storage.partition("MMOS").is_err());

        let mut expected = original.clone();
        expected[sectors(1, 33)].copy_from_slice(gpt.buffer());
        assert!(storage.read_sectors(0, 0x400).unwrap() == expected);

        // One that was read with the sector before it goes to sector 0.
        let mut gpt = Gpt::parse(storage.read_sectors(0, 34).unwrap()).unwrap();
        assert_eq!(gpt.header_offset(), SECTOR_SIZE);
        gpt.partition_mut("BACKUP_EFIESP").unwrap().name = "MMOS".to_owned();
        gpt.rebuild().unwrap();
        storage.disk_mut().writes.clear();
        storage.write_gpt(&gpt).unwrap();
        assert_eq!(storage.disk_mut().writes, [(0, 34)]);
        assert!(storage.read_sectors(0, 0x400).unwrap() == original);
    }

    #[test]
    fn a_partition_table_that_would_not_boot_is_not_written() {
        let original = phone();
        let mut storage = MassStorage::new(Counting::new(mem_disk(original.clone())));

        // Changed, but not rebuilt: the sectors still are the old ones, so
        // this writes what is there already.
        let mut gpt = storage.read_gpt().unwrap();
        gpt.partition_mut("MMOS").unwrap().name = "OTHER".to_owned();
        storage.write_gpt(&gpt).unwrap();
        assert!(storage.read_sectors(0, 0x400).unwrap() == original);
        storage.disk_mut().writes.clear();

        // A wrong checksum of the entries, and one of the header.
        let good = gpt_sectors(PHONE_PARTITIONS, DISK_SECTORS as u64);
        for offset in [SECTOR_SIZE + 0x38, 0x20, 0x58, 0x10] {
            let mut sectors = good.clone();
            sectors[offset] ^= 0x01;
            let gpt = Gpt::parse(sectors).unwrap();
            assert!(matches!(storage.write_gpt(&gpt), Err(Error::GptChecksum)));
        }
        // A header size that reaches past the data.
        let mut sectors = good.clone();
        sectors[0x0C..0x10].copy_from_slice(&0x10_0000u32.to_le_bytes());
        assert!(matches!(
            storage.write_gpt(&Gpt::parse(sectors).unwrap()),
            Err(Error::GptChecksum)
        ));

        // The header somewhere else than in the first two sectors of the data.
        let mut shifted = vec![0u8; 2 * SECTOR_SIZE];
        shifted.extend_from_slice(&good);
        assert!(matches!(
            storage.write_gpt(&Gpt::parse(shifted).unwrap()),
            Err(Error::MisplacedGpt {
                header_offset: 0x400
            })
        ));
        assert!(storage.disk_mut().writes.is_empty());

        // The good one passes.
        storage.write_gpt(&Gpt::parse(good).unwrap()).unwrap();
        assert!(storage.read_sectors(0, 0x400).unwrap() == original);
    }

    #[test]
    fn a_partition_that_ends_before_it_starts_is_refused() {
        let image = disk_image(&[("EFIESP", 0x100, 0xFF), ("MainOS", 0x200, 0x1FE)], 0x400);
        let mut storage = MassStorage::new(mem_disk(image));
        assert!(matches!(
            storage.efiesp_info(),
            Err(Error::BadPartitionEntry { .. })
        ));
        assert!(matches!(
            storage.volume_kind("EFIESP"),
            Err(Error::BadPartitionEntry { .. })
        ));
        assert!(matches!(
            storage.read_partition("MainOS"),
            Err(Error::BadPartitionEntry {
                first_sector: 0x200,
                last_sector: 0x1FE,
                ..
            })
        ));
        assert!(matches!(
            storage.backup_partition("MainOS", &mut Vec::new(), &mut no_progress),
            Err(Error::BadPartitionEntry { .. })
        ));
        assert!(matches!(
            storage.restore_partition("MainOS", &mut Cursor::new(&[]), 0, &mut no_progress),
            Err(Error::BadPartitionEntry { .. })
        ));
        assert!(storage.partition_stream("MainOS").is_err());

        // A partition that the disk does not have room for.
        let image = disk_image(&[("Data", 0x300, 0x4FF)], 0x400);
        let mut storage = MassStorage::new(mem_disk(image));
        assert!(matches!(
            storage.read_partition("Data"),
            Err(Error::OutOfRange { .. })
        ));
        assert!(matches!(
            storage.partition_stream("Data"),
            Err(Error::OutOfRange { .. })
        ));
        let huge = disk_image(&[("Data", 0x300, u64::MAX - 1)], 0x400);
        let mut storage = MassStorage::new(mem_disk(huge));
        assert!(matches!(
            storage.read_partition("Data"),
            Err(Error::OutOfRange { .. })
        ));
    }

    /// Puts a boot sector with this OEM name at a sector.
    fn put_boot_sector(image: &mut [u8], sector: usize, oem_name: &[u8; 8]) {
        let start = sector * SECTOR_SIZE;
        image[start..start + SECTOR_SIZE].fill(0);
        image[start + 3..start + 11].copy_from_slice(oem_name);
        image[start + 510..start + 512].copy_from_slice(&[0x55, 0xAA]);
    }

    #[test]
    fn tells_the_kind_of_a_volume() {
        let mut image = phone();
        put_boot_sector(&mut image, 0x200, b"NTFS    ");
        put_boot_sector(&mut image, 0x300, b"-FVE-FS-");
        put_boot_sector(&mut image, 0x100, b"MSDOS5.0");
        image[0x100 * SECTOR_SIZE + 0x52..0x100 * SECTOR_SIZE + 0x57].copy_from_slice(b"FAT32");

        let mut storage = MassStorage::new(mem_disk(image));
        assert_eq!(storage.volume_kind("MainOS").unwrap(), VolumeKind::Ntfs);
        assert_eq!(storage.volume_kind("Data").unwrap(), VolumeKind::BitLocker);
        assert_eq!(storage.volume_kind("EFIESP").unwrap(), VolumeKind::Fat);
        assert_eq!(storage.volume_kind("DPP").unwrap(), VolumeKind::Unknown);
        assert!(storage.volume_kind("Nothing").is_err());
    }

    #[test]
    fn reads_the_fields_of_efiesp_without_reading_all_of_it() {
        // An even and an odd number of sectors: the middle of the second is
        // inside a sector.
        for (last, second_at) in [(0x17Fu64, 0x140usize), (0x17E, 0x13F)] {
            let partitions = [("EFIESP", 0x100u64, last), ("MainOS", 0x200, 0x2FF)];
            let mut image = disk_image(&partitions, DISK_SECTORS);
            put_boot_sector(&mut image, 0x100, b"MSDOS5.0");
            let start = 0x100 * SECTOR_SIZE;
            image[start + 0x0E..start + 0x10].copy_from_slice(&0x2040u16.to_le_bytes());
            let sectors = last - 0x100 + 1;
            let half = sectors / 2;
            image[start + 0x20..start + 0x24].copy_from_slice(&(half as u32).to_le_bytes());

            for unlocked in [false, true] {
                if unlocked {
                    // The middle of the partition in bytes.
                    let middle = start + (last as usize - 0x100 + 1) * SECTOR_SIZE / 2;
                    assert!(middle >= second_at * SECTOR_SIZE);
                    image[middle + 3..middle + 11].copy_from_slice(b"MSDOS5.0");
                }
                let mut storage = MassStorage::new(Counting::new(mem_disk(image.clone())));
                let info = storage.efiesp_info().unwrap();
                assert_eq!(info.second_boot_sector, unlocked);
                assert_eq!(info.reserved_sectors, 0x2040);
                assert_eq!(info.partition_sectors, last - 0x100 + 1);
                assert_eq!(u64::from(info.total_sectors), half);
                assert!(info.file_system_is_half());

                // The table, the first sector, and one sector in the middle.
                assert_eq!(
                    storage.disk_mut().reads,
                    [(1, 33), (0x100, 1), (second_at as u64, 1)]
                );
                // The same as from the whole partition, which the C# reads.
                let whole = storage.read_partition("EFIESP").unwrap();
                assert_eq!(EfiespInfo::from_partition(&whole), Some(info));
            }
        }

        // The name can lie across two sectors.
        let partitions = [("EFIESP", 0x100u64, 0x100)];
        let mut storage = MassStorage::new(mem_disk(disk_image(&partitions, DISK_SECTORS)));
        let info = storage.efiesp_info().unwrap();
        assert_eq!(info.partition_sectors, 1);
        assert!(!info.second_boot_sector);
        let whole = storage.read_partition("EFIESP").unwrap();
        assert_eq!(EfiespInfo::from_partition(&whole), Some(info));

        let mut storage = MassStorage::new(mem_disk(disk_image(&[("DPP", 0x40, 0x4F)], 0x400)));
        assert!(matches!(
            storage.efiesp_info(),
            Err(Error::PartitionNotFound(_))
        ));
    }

    #[test]
    fn a_fat_partition_is_patched_through_its_stream() {
        let original = phone();
        let mut storage = MassStorage::new(mem_disk(original.clone()));
        {
            let mut stream = storage.partition_stream("EFIESP").unwrap();
            fatfs::format_volume(&mut stream, fatfs::FormatVolumeOptions::new()).unwrap();
            let fs = fatfs::FileSystem::new(&mut stream, fatfs::FsOptions::new()).unwrap();
            let boot = fs
                .root_dir()
                .create_dir("EFI")
                .unwrap()
                .create_dir("Boot")
                .unwrap();
            let mut file = boot.create_file("mobilestartup.efi").unwrap();
            std::io::Write::write_all(&mut file, &[0x11; 0x1234]).unwrap();
        }
        assert_eq!(storage.volume_kind("EFIESP").unwrap(), VolumeKind::Fat);

        let mut target =
            wpi_patch::FatTarget::new(storage.partition_stream("efiesp").unwrap()).unwrap();
        assert!(target.exists(r"efi\boot\MobileStartup.efi").unwrap());
        target
            .write_at(r"EFI\Boot\mobilestartup.efi", 0x1000, &[0x22; 0x10])
            .unwrap();
        let content = target.read(r"EFI\Boot\mobilestartup.efi").unwrap();
        assert_eq!(content.len(), 0x1234);
        assert_eq!(content[0x1000..0x1010], [0x22; 0x10]);
        assert_eq!(content[0xFFF], 0x11);
        assert_eq!(content[0x1010], 0x11);
        target.unmount().unwrap();

        // Nothing outside the partition was touched.
        let image = image(storage);
        assert!(image[..0x100 * SECTOR_SIZE] == original[..0x100 * SECTOR_SIZE]);
        assert!(image[0x180 * SECTOR_SIZE..] == original[0x180 * SECTOR_SIZE..]);
    }
}
