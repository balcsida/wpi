//! Disks that are addressed by sector.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::{Error, Result};

/// Size of a sector in bytes. The storage of every Lumia has sectors of this size.
pub const SECTOR_SIZE: usize = 0x200;

pub(crate) const SECTOR: u64 = SECTOR_SIZE as u64;

/// Whether a disk is opened for reading only, or for reading and writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Reading only.
    Read,
    /// Reading and writing.
    ReadWrite,
}

/// A disk of 512-byte sectors: the storage of a phone in Mass Storage mode, or
/// an image of it.
///
/// Every transfer consists of whole sectors and starts at a sector boundary,
/// which is what a raw device of the operating system needs.
pub trait SectorDisk {
    /// Reads `buffer.len() / 512` sectors, starting at `first_sector`.
    ///
    /// Fails with [`Error::NotWholeSectors`] when the length of the buffer is
    /// not a multiple of the sector size, and with [`Error::EndOfDisk`] or
    /// [`Error::OutOfRange`] when the disk has fewer sectors.
    fn read_sectors(&mut self, first_sector: u64, buffer: &mut [u8]) -> Result<()>;

    /// Writes `data.len() / 512` sectors, starting at `first_sector`.
    ///
    /// Fails with [`Error::ReadOnly`] on a disk that was opened for reading.
    fn write_sectors(&mut self, first_sector: u64, data: &[u8]) -> Result<()>;

    /// Makes sure that everything that was written has reached the storage.
    fn flush(&mut self) -> Result<()>;

    /// Number of sectors of the disk, when it is known.
    ///
    /// It is not known for a physical drive of Windows and for a raw disk of
    /// macOS, where it cannot be asked for without a platform API.
    fn sector_count(&self) -> Option<u64>;
}

impl<D: SectorDisk + ?Sized> SectorDisk for &mut D {
    fn read_sectors(&mut self, first_sector: u64, buffer: &mut [u8]) -> Result<()> {
        (**self).read_sectors(first_sector, buffer)
    }

    fn write_sectors(&mut self, first_sector: u64, data: &[u8]) -> Result<()> {
        (**self).write_sectors(first_sector, data)
    }

    fn flush(&mut self) -> Result<()> {
        (**self).flush()
    }

    fn sector_count(&self) -> Option<u64> {
        (**self).sector_count()
    }
}

impl<D: SectorDisk + ?Sized> SectorDisk for Box<D> {
    fn read_sectors(&mut self, first_sector: u64, buffer: &mut [u8]) -> Result<()> {
        (**self).read_sectors(first_sector, buffer)
    }

    fn write_sectors(&mut self, first_sector: u64, data: &[u8]) -> Result<()> {
        (**self).write_sectors(first_sector, data)
    }

    fn flush(&mut self) -> Result<()> {
        (**self).flush()
    }

    fn sector_count(&self) -> Option<u64> {
        (**self).sector_count()
    }
}

/// Checks a transfer of `len` bytes at `first_sector` against a disk or
/// partition of `size` sectors and returns its number of sectors.
pub(crate) fn check_range(
    what: &'static str,
    first_sector: u64,
    len: usize,
    size: Option<u64>,
) -> Result<u64> {
    if !len.is_multiple_of(SECTOR_SIZE) {
        return Err(Error::NotWholeSectors { len: len as u64 });
    }
    let sector_count = (len / SECTOR_SIZE) as u64;
    // The byte offset of the end has to fit in 64 bits as well.
    let limit = size.unwrap_or(u64::MAX / SECTOR);
    let fits = first_sector
        .checked_add(sector_count)
        .is_some_and(|end| end <= limit);
    if !fits {
        return Err(Error::OutOfRange {
            what,
            first_sector,
            sector_count,
            size: limit,
        });
    }
    Ok(sector_count)
}

/// Memory that starts at an address which is a multiple of 4096.
///
/// Windows wants this for transfers on a handle that was opened without
/// buffering, which every handle of a physical drive is.
#[derive(Debug)]
struct AlignedBuffer {
    storage: Vec<u8>,
    start: usize,
}

impl AlignedBuffer {
    const ALIGNMENT: usize = 0x1000;
    /// Size of one transfer through the buffer. A Lumia 820 in Mass Storage
    /// mode stopped answering at a read of 128 KiB, after many of 64 KiB.
    const LEN: usize = 0x1_0000;

    fn new() -> Self {
        let storage = vec![0u8; Self::LEN + Self::ALIGNMENT];
        // The vector is never resized, so its address stays the same.
        let start = storage.as_ptr().align_offset(Self::ALIGNMENT);
        let start = if start < Self::ALIGNMENT { start } else { 0 };
        AlignedBuffer { storage, start }
    }

    fn slice(&mut self, len: usize) -> &mut [u8] {
        &mut self.storage[self.start..self.start + len]
    }
}

/// A [`SectorDisk`] on top of anything that can be read, written and seeked:
/// an image file, a block device, or a `Cursor` over bytes in memory.
#[derive(Debug)]
pub struct StreamDisk<T> {
    stream: T,
    sector_count: Option<u64>,
    writable: bool,
    bounce: Option<AlignedBuffer>,
}

/// A [`StreamDisk`] on an image file or on a device of the operating system.
pub type FileDisk = StreamDisk<DeviceFile>;

impl<T: Read + Write + Seek> StreamDisk<T> {
    /// Wraps `stream`. The disk can be written.
    ///
    /// The size is taken from the end position of the stream. A stream that
    /// cannot tell its end gives a disk of unknown size.
    pub fn new(mut stream: T) -> Self {
        let sector_count = match stream.seek(SeekFrom::End(0)) {
            Ok(len) if len > 0 => Some(len / SECTOR),
            _ => None,
        };
        StreamDisk {
            stream,
            sector_count,
            writable: true,
            bounce: None,
        }
    }

    /// Makes the disk refuse every write with [`Error::ReadOnly`].
    pub fn read_only(mut self) -> Self {
        self.writable = false;
        self
    }

    /// Sets the number of sectors, for a stream that cannot tell its size.
    pub fn with_sector_count(mut self, sector_count: Option<u64>) -> Self {
        self.sector_count = sector_count;
        self
    }

    /// Makes every transfer go through memory that is aligned to 4096 bytes,
    /// in pieces of at most 64 KiB.
    pub fn with_aligned_transfers(mut self) -> Self {
        self.bounce = Some(AlignedBuffer::new());
        self
    }

    /// Returns whether the disk accepts writes.
    pub fn is_writable(&self) -> bool {
        self.writable
    }

    /// The stream below the disk.
    pub fn get_ref(&self) -> &T {
        &self.stream
    }

    /// Gives the stream back.
    pub fn into_inner(self) -> T {
        self.stream
    }

    fn seek_to(&mut self, first_sector: u64) -> io::Result<()> {
        // `check_range` made sure that this does not overflow.
        self.stream
            .seek(SeekFrom::Start(first_sector * SECTOR))
            .map(|_| ())
    }

    fn read_at(&mut self, first_sector: u64, buffer: &mut [u8]) -> io::Result<()> {
        self.seek_to(first_sector)?;
        match &mut self.bounce {
            None => self.stream.read_exact(buffer),
            Some(bounce) => {
                for piece in buffer.chunks_mut(AlignedBuffer::LEN) {
                    let aligned = bounce.slice(piece.len());
                    self.stream.read_exact(aligned)?;
                    piece.copy_from_slice(aligned);
                }
                Ok(())
            }
        }
    }

    fn write_at(&mut self, first_sector: u64, data: &[u8]) -> io::Result<()> {
        self.seek_to(first_sector)?;
        match &mut self.bounce {
            None => self.stream.write_all(data),
            Some(bounce) => {
                for piece in data.chunks(AlignedBuffer::LEN) {
                    let aligned = bounce.slice(piece.len());
                    aligned.copy_from_slice(piece);
                    self.stream.write_all(aligned)?;
                }
                Ok(())
            }
        }
    }
}

impl<T: Read + Write + Seek> SectorDisk for StreamDisk<T> {
    fn read_sectors(&mut self, first_sector: u64, buffer: &mut [u8]) -> Result<()> {
        let sector_count = check_range("disk", first_sector, buffer.len(), self.sector_count)?;
        self.read_at(first_sector, buffer)
            .map_err(|source| match source.kind() {
                io::ErrorKind::UnexpectedEof => Error::EndOfDisk {
                    first_sector,
                    sector_count,
                },
                _ => Error::Io {
                    operation: "read",
                    first_sector,
                    sector_count,
                    source,
                },
            })
    }

    fn write_sectors(&mut self, first_sector: u64, data: &[u8]) -> Result<()> {
        if !self.writable {
            return Err(Error::ReadOnly);
        }
        let sector_count = check_range("disk", first_sector, data.len(), self.sector_count)?;
        self.write_at(first_sector, data)
            .map_err(|source| Error::Io {
                operation: "write",
                first_sector,
                sector_count,
                source,
            })
    }

    fn flush(&mut self) -> Result<()> {
        // A handle that was opened for reading cannot be flushed on Windows.
        if !self.writable {
            return Ok(());
        }
        self.stream.flush().map_err(|source| Error::Io {
            operation: "flush",
            first_sector: 0,
            sector_count: 0,
            source,
        })
    }

    fn sector_count(&self) -> Option<u64> {
        self.sector_count
    }
}

/// A file or a device whose `flush` asks the operating system to write
/// everything through to the storage, which the `flush` of a [`File`] does not do.
#[derive(Debug)]
pub struct DeviceFile {
    file: File,
    /// Locked volumes of the disk, which are free again when this is dropped.
    _volumes: Vec<File>,
}

impl DeviceFile {
    /// Wraps an open file or device.
    pub fn new(file: File) -> Self {
        DeviceFile {
            file,
            _volumes: Vec::new(),
        }
    }

    /// Gives the file back, without the locks on its volumes.
    pub fn into_inner(self) -> File {
        self.file
    }
}

impl Read for DeviceFile {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.file.read(buffer)
    }
}

impl Write for DeviceFile {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.file.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        const ENOTTY: i32 = 25;
        match self.file.sync_data() {
            // A raw disk of macOS (`/dev/rdisk4`) has no F_FULLFSYNC, and
            // needs none: writes to it do not go through a cache of macOS.
            Err(error) if cfg!(target_os = "macos") && error.raw_os_error() == Some(ENOTTY) => {
                Ok(())
            }
            result => result,
        }
    }
}

impl Seek for DeviceFile {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}

impl StreamDisk<DeviceFile> {
    /// Opens an image file: a regular file that holds the sectors of a disk
    /// or of a partition.
    ///
    /// A last sector that is not complete cannot be reached.
    pub fn open_image(path: impl AsRef<Path>, access: Access) -> Result<Self> {
        let path = path.as_ref();
        let file = OpenOptions::new()
            .read(true)
            .write(access == Access::ReadWrite)
            .open(path)
            .map_err(|source| Error::file(path, source))?;
        let len = file
            .metadata()
            .map_err(|source| Error::file(path, source))?
            .len();
        let mut disk = StreamDisk {
            stream: DeviceFile::new(file),
            sector_count: Some(len / SECTOR),
            writable: true,
            bounce: None,
        };
        if access == Access::Read {
            disk = disk.read_only();
        }
        Ok(disk)
    }

    /// Opens a raw disk of the operating system: `\\.\PhysicalDrive1`,
    /// `/dev/sdb`, `/dev/rdisk2`.
    ///
    /// For writing, Windows gets the flags that the C# code passes
    /// (`FILE_FLAG_WRITE_THROUGH` and `FILE_FLAG_NO_BUFFERING`). On every
    /// system the transfers consist of whole sectors, and they go through
    /// aligned memory.
    ///
    /// This does not check what the disk is. Use
    /// [`find_phone_disks`](crate::find_phone_disks) to get at the disk of a
    /// phone; it only hands out a disk that has the partition table of one.
    ///
    /// The error of the operating system is returned as it is, so that the
    /// caller can tell a missing device from one that it may not open.
    pub fn open_device(path: impl AsRef<Path>, access: Access) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.read(true).write(access == Access::ReadWrite);
        #[cfg(windows)]
        if access == Access::ReadWrite {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_WRITE_THROUGH: u32 = 0x8000_0000;
            const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
            options.custom_flags(FILE_FLAG_WRITE_THROUGH | FILE_FLAG_NO_BUFFERING);
        }
        let file = options.open(path.as_ref())?;

        let mut disk = StreamDisk::new(DeviceFile::new(file)).with_aligned_transfers();
        if access == Access::Read {
            disk = disk.read_only();
        }
        Ok(disk)
    }

    /// Locks and dismounts the volumes of the disk until it is dropped.
    #[cfg(windows)]
    pub(crate) fn lock_volumes(&mut self) -> io::Result<()> {
        let file_systems = crate::volumes::file_system_starts(self)?;
        let disk = &self.stream.file;
        self.stream._volumes = crate::volumes::lock_all(
            &file_systems,
            || {
                wpi_usb::volumes::volumes_of(disk)?
                    .into_iter()
                    .map(|volume| Ok((volume.start()?, volume)))
                    .collect()
            },
            |volume, force| volume.lock(force),
            std::thread::sleep,
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn disk(sectors: usize) -> StreamDisk<Cursor<Vec<u8>>> {
        let bytes = (0..sectors * SECTOR_SIZE)
            .map(|index| (index / SECTOR_SIZE) as u8 ^ (index % 251) as u8)
            .collect();
        StreamDisk::new(Cursor::new(bytes))
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_raw_disk_of_macos_can_be_written_and_flushed() {
        use std::process::Command;

        // A disk image that is attached and not mounted is a raw disk that
        // needs no rights.
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("disk.img");
        std::fs::write(&image, vec![0u8; 0x10_0000]).unwrap();
        let attached = Command::new("hdiutil")
            .args(["attach", "-nomount", "-imagekey"])
            .arg("diskimage-class=CRawDiskImage")
            .arg(&image)
            .output()
            .unwrap();
        let said = String::from_utf8(attached.stdout).unwrap();
        let device = said.split_whitespace().next().expect("a disk is attached");
        let raw = device.replace("/dev/disk", "/dev/rdisk");

        let result = FileDisk::open_device(&raw, Access::ReadWrite)
            .map_err(|source| Error::file(&raw, source))
            .and_then(|mut disk| {
                disk.write_sectors(3, &[0xAB; SECTOR_SIZE])?;
                disk.flush()?;
                let mut sector = [0u8; SECTOR_SIZE];
                disk.read_sectors(3, &mut sector)?;
                Ok(sector)
            });
        let detached = Command::new("hdiutil")
            .args(["detach", device])
            .output()
            .unwrap();
        assert_eq!(result.unwrap(), [0xAB; SECTOR_SIZE]);
        assert!(detached.status.success());
        let bytes = std::fs::read(&image).unwrap();
        assert_eq!(bytes[3 * SECTOR_SIZE..4 * SECTOR_SIZE], [0xAB; SECTOR_SIZE]);
    }

    #[test]
    fn reads_and_writes_whole_sectors() {
        let mut disk = disk(16);
        assert_eq!(disk.sector_count(), Some(16));
        let original = disk.get_ref().get_ref().clone();

        let mut buffer = vec![0u8; 3 * SECTOR_SIZE];
        disk.read_sectors(5, &mut buffer).unwrap();
        assert_eq!(buffer, original[5 * SECTOR_SIZE..8 * SECTOR_SIZE]);

        disk.write_sectors(14, &[0xAB; 2 * SECTOR_SIZE]).unwrap();
        disk.flush().unwrap();
        let image = disk.into_inner().into_inner();
        assert_eq!(image[..14 * SECTOR_SIZE], original[..14 * SECTOR_SIZE]);
        assert_eq!(image[14 * SECTOR_SIZE..], [0xAB; 2 * SECTOR_SIZE]);
    }

    #[test]
    fn refuses_what_is_not_whole_sectors_or_outside_the_disk() {
        let mut disk = disk(16);
        let before = disk.get_ref().get_ref().clone();

        assert!(matches!(
            disk.read_sectors(0, &mut [0u8; 100]),
            Err(Error::NotWholeSectors { len: 100 })
        ));
        assert!(matches!(
            disk.write_sectors(0, &[0u8; 513]),
            Err(Error::NotWholeSectors { len: 513 })
        ));
        assert!(matches!(
            disk.read_sectors(15, &mut [0u8; 2 * SECTOR_SIZE]),
            Err(Error::OutOfRange {
                what: "disk",
                first_sector: 15,
                sector_count: 2,
                size: 16
            })
        ));
        assert!(matches!(
            disk.write_sectors(16, &[0u8; SECTOR_SIZE]),
            Err(Error::OutOfRange { .. })
        ));
        assert!(matches!(
            disk.write_sectors(u64::MAX, &[0u8; SECTOR_SIZE]),
            Err(Error::OutOfRange { .. })
        ));
        // Nothing of a transfer without sectors is an error.
        disk.read_sectors(16, &mut []).unwrap();
        disk.write_sectors(16, &[]).unwrap();
        assert_eq!(disk.get_ref().get_ref(), &before);
    }

    #[test]
    fn a_disk_of_unknown_size_reports_its_end() {
        let mut disk = disk(4).with_sector_count(None);
        let mut buffer = vec![0u8; 2 * SECTOR_SIZE];
        disk.read_sectors(2, &mut buffer).unwrap();
        assert!(matches!(
            disk.read_sectors(3, &mut buffer),
            Err(Error::EndOfDisk {
                first_sector: 3,
                sector_count: 2
            })
        ));
        // A sector number whose byte offset does not fit in 64 bits.
        assert!(matches!(
            disk.read_sectors(u64::MAX / 2, &mut buffer),
            Err(Error::OutOfRange { .. })
        ));
    }

    #[test]
    fn a_read_only_disk_refuses_writes() {
        let mut disk = disk(4).read_only();
        assert!(!disk.is_writable());
        assert!(matches!(
            disk.write_sectors(0, &[0u8; SECTOR_SIZE]),
            Err(Error::ReadOnly)
        ));
        disk.flush().unwrap();
        let mut buffer = vec![0u8; SECTOR_SIZE];
        disk.read_sectors(3, &mut buffer).unwrap();
    }

    #[test]
    fn aligned_transfers_give_the_same_bytes() {
        // More than one piece of the aligned buffer.
        let sectors = AlignedBuffer::LEN / SECTOR_SIZE * 2 + 3;
        let mut plain = disk(sectors);
        let mut aligned = disk(sectors).with_aligned_transfers();

        let mut expected = vec![0u8; (sectors - 1) * SECTOR_SIZE];
        plain.read_sectors(1, &mut expected).unwrap();
        let mut buffer = vec![0u8; expected.len()];
        aligned.read_sectors(1, &mut buffer).unwrap();
        assert_eq!(buffer, expected);

        let data: Vec<u8> = (0..expected.len())
            .map(|index| (index % 253) as u8)
            .collect();
        plain.write_sectors(1, &data).unwrap();
        aligned.write_sectors(1, &data).unwrap();
        assert_eq!(
            plain.into_inner().into_inner(),
            aligned.into_inner().into_inner()
        );
    }

    /// A phone that fails every transfer larger than 64 KiB, as the mass
    /// storage mode of a Lumia 820 seems to do.
    struct SmallTransfers(Cursor<Vec<u8>>);

    impl SmallTransfers {
        fn check(len: usize) -> io::Result<()> {
            if len > 0x1_0000 {
                return Err(io::Error::other(format!("a transfer of {len:#x} bytes")));
            }
            Ok(())
        }
    }

    impl Read for SmallTransfers {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            Self::check(buffer.len())?;
            self.0.read(buffer)
        }
    }

    impl Write for SmallTransfers {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            Self::check(data.len())?;
            self.0.write(data)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    impl Seek for SmallTransfers {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.0.seek(position)
        }
    }

    #[test]
    fn a_device_gets_at_most_64_kib_in_one_transfer() {
        // 0x80 sectors are 64 KiB.
        for sectors in [0x80, 0x81, 0x100, 0x905] {
            let original = disk(0x1000).into_inner();
            let mut disk = StreamDisk::new(SmallTransfers(original.clone()))
                // As `open_device` does.
                .with_aligned_transfers();
            let range = 3 * SECTOR_SIZE..(3 + sectors) * SECTOR_SIZE;

            let mut buffer = vec![0u8; sectors * SECTOR_SIZE];
            disk.read_sectors(3, &mut buffer).unwrap();
            assert!(buffer == original.get_ref()[range.clone()]);

            let data: Vec<u8> = buffer.iter().map(|byte| !byte).collect();
            disk.write_sectors(3, &data).unwrap();
            let mut expected = original.into_inner();
            expected[range].copy_from_slice(&data);
            assert!(disk.into_inner().0.into_inner() == expected);
        }
    }

    #[test]
    fn the_aligned_buffer_is_aligned() {
        let mut buffer = AlignedBuffer::new();
        let slice = buffer.slice(AlignedBuffer::LEN);
        assert_eq!(slice.len(), AlignedBuffer::LEN);
        assert_eq!(slice.as_ptr().align_offset(AlignedBuffer::ALIGNMENT), 0);
    }

    #[test]
    fn opens_image_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("disk.img");
        // One and a half sectors too many: the half cannot be reached.
        std::fs::write(&path, vec![0x11u8; 4 * SECTOR_SIZE + 100]).unwrap();

        let mut disk = FileDisk::open_image(&path, Access::Read).unwrap();
        assert_eq!(disk.sector_count(), Some(4));
        assert!(matches!(
            disk.write_sectors(0, &[0u8; SECTOR_SIZE]),
            Err(Error::ReadOnly)
        ));
        drop(disk);

        let mut disk = FileDisk::open_image(&path, Access::ReadWrite).unwrap();
        disk.write_sectors(3, &[0x22u8; SECTOR_SIZE]).unwrap();
        disk.flush().unwrap();
        drop(disk);
        let content = std::fs::read(&path).unwrap();
        assert_eq!(
            content[3 * SECTOR_SIZE..4 * SECTOR_SIZE],
            [0x22u8; SECTOR_SIZE]
        );
        assert_eq!(content[..3 * SECTOR_SIZE], [0x11u8; 3 * SECTOR_SIZE]);

        assert!(matches!(
            FileDisk::open_image(dir.path().join("missing.img"), Access::Read),
            Err(Error::File { .. })
        ));
    }

    #[test]
    fn a_device_path_that_is_a_regular_file_works_like_a_disk() {
        // No device of this machine is opened in a test. A regular file takes
        // the same code path, with the flags of a device.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device.img");
        std::fs::write(&path, vec![0x33u8; 0x2000]).unwrap();

        let mut disk = FileDisk::open_device(&path, Access::Read).unwrap();
        assert_eq!(disk.sector_count(), Some(0x10));
        let mut buffer = vec![0u8; 0x1000];
        disk.read_sectors(8, &mut buffer).unwrap();
        assert_eq!(buffer, [0x33u8; 0x1000]);

        let missing = FileDisk::open_device(dir.path().join("missing"), Access::Read);
        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
