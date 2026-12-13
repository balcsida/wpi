//! A patch target inside a FAT file system.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use fatfs::{Date, DateTime, FileSystem, FsOptions, Time, TimeProvider};

use crate::{Error, PatchTarget, Result, split_relative_path};

/// The files of a FAT file system as a [`PatchTarget`].
///
/// This is the target for the EFIESP partition of a phone: as an image that
/// was taken out of an FFU file, or as the partition itself when the phone is
/// in Mass Storage mode. The partition is read and written directly, so it
/// does not have to be mounted and the operating system does not have to
/// know FAT. The C# code does the same with the FAT code of DiscUtils when
/// its `PatchEngine.TargetImage` is set.
///
/// `T` is the storage that holds the file system: a file, a block device, or
/// a `Cursor` over the bytes of an image. A mutable reference to one of these
/// works as well, which leaves the storage with the caller.
///
/// Names are matched without regard to case, as FAT does. A patched file gets
/// the current time as its time of modification, in UTC, because the local
/// time zone is not known here; the C# code writes local time.
///
/// ```
/// # fn patch(image: &mut Vec<u8>, engine: &wpi_patch::PatchEngine) -> wpi_patch::Result<()> {
/// use std::io::Cursor;
/// use wpi_patch::FatTarget;
///
/// let mut efiesp = FatTarget::new(Cursor::new(image))?;
/// engine.patch(&mut efiesp, "SecureBootHack-V2-EFIESP")?;
/// efiesp.unmount()?;
/// # Ok(())
/// # }
/// ```
pub struct FatTarget<T: Read + Write + Seek> {
    fs: FileSystem<T>,
}

impl<T: Read + Write + Seek> FatTarget<T> {
    /// Opens the FAT file system that starts at the current position of `storage`.
    ///
    /// Fails with [`Error::FileSystem`] when there is no FAT file system.
    pub fn new(storage: T) -> Result<Self> {
        let options = FsOptions::new()
            .update_accessed_date(false)
            .time_provider(&CLOCK);
        let fs = FileSystem::new(storage, options).map_err(Error::FileSystem)?;
        Ok(FatTarget { fs })
    }

    /// Writes what is still pending to the storage and closes the file system.
    ///
    /// Dropping the target does the same, but cannot report a failure.
    pub fn unmount(self) -> Result<()> {
        self.fs.unmount().map_err(Error::FileSystem)
    }

    /// The path in the notation of the FAT code, after the checks of
    /// [`split_relative_path`].
    fn fat_path(path: &str) -> Result<String> {
        Ok(split_relative_path(path)?.join("/"))
    }

    fn open(&self, path: &str) -> Result<fatfs::File<'_, T>> {
        let fat_path = Self::fat_path(path)?;
        self.fs
            .root_dir()
            .open_file(&fat_path)
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => Error::FileNotFound(path.to_owned()),
                _ => Error::io(path, error),
            })
    }
}

impl<T: Read + Write + Seek> PatchTarget for FatTarget<T> {
    fn exists(&mut self, path: &str) -> Result<bool> {
        match self.open(path) {
            Ok(_) => Ok(true),
            Err(Error::FileNotFound(_)) => Ok(false),
            // The name of a folder is not a file.
            Err(error) => {
                let fat_path = Self::fat_path(path)?;
                if self.fs.root_dir().open_dir(&fat_path).is_ok() {
                    Ok(false)
                } else {
                    Err(error)
                }
            }
        }
    }

    fn read(&mut self, path: &str) -> Result<Vec<u8>> {
        let mut file = self.open(path)?;
        let mut content = Vec::new();
        file.read_to_end(&mut content)
            .map_err(|error| Error::io(path, error))?;
        Ok(content)
    }

    fn write_at(&mut self, path: &str, offset: u64, bytes: &[u8]) -> Result<()> {
        let mut file = self.open(path)?;
        let io_error = |error| Error::io(path, error);

        let size = file.seek(SeekFrom::End(0)).map_err(io_error)?;
        let fits = offset
            .checked_add(bytes.len() as u64)
            .is_some_and(|end| end <= size);
        if !fits {
            return Err(Error::OutOfBounds {
                path: path.to_owned(),
                offset,
                len: bytes.len(),
                size,
            });
        }

        file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
        file.write_all(bytes).map_err(io_error)?;
        file.flush().map_err(io_error)
    }
}

/// The clock for the modification time of patched files.
#[derive(Debug)]
struct SystemClock;

static CLOCK: SystemClock = SystemClock;

impl TimeProvider for SystemClock {
    fn get_current_date(&self) -> Date {
        self.get_current_date_time().date
    }

    fn get_current_date_time(&self) -> DateTime {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        date_time_from_unix(seconds)
    }
}

/// Converts seconds since 1970 to a calendar date and time, in UTC, limited
/// to the years that FAT can store.
fn date_time_from_unix(seconds: u64) -> DateTime {
    const FIRST: DateTime = DateTime {
        date: Date {
            year: 1980,
            month: 1,
            day: 1,
        },
        time: Time {
            hour: 0,
            min: 0,
            sec: 0,
            millis: 0,
        },
    };
    const LAST: DateTime = DateTime {
        date: Date {
            year: 2107,
            month: 12,
            day: 31,
        },
        time: Time {
            hour: 23,
            min: 59,
            sec: 58,
            millis: 0,
        },
    };

    // The civil calendar from a day count, after Howard Hinnant's
    // "chrono-compatible low-level date algorithms".
    let days = seconds / 86_400;
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);

    if year < 1980 {
        return FIRST;
    }
    if year > 2107 {
        return LAST;
    }
    let second_of_day = seconds % 86_400;
    // Every value is in range for u16 after the checks above.
    DateTime {
        date: Date {
            year: year as u16,
            month: month as u16,
            day: day as u16,
        },
        time: Time {
            hour: (second_of_day / 3_600) as u16,
            min: (second_of_day % 3_600 / 60) as u16,
            sec: (second_of_day % 60) as u16,
            millis: 0,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::PatchEngine;

    /// A FAT image with `Windows\System32\Boot\app.efi` and `EFI\note.txt`.
    fn image() -> Vec<u8> {
        let mut storage = Cursor::new(vec![0u8; 2 * 1024 * 1024]);
        fatfs::format_volume(&mut storage, fatfs::FormatVolumeOptions::new()).unwrap();
        {
            let fs = FileSystem::new(&mut storage, FsOptions::new()).unwrap();
            let root = fs.root_dir();
            root.create_dir("Windows").unwrap();
            root.create_dir("Windows/System32").unwrap();
            root.create_dir("Windows/System32/Boot").unwrap();
            let mut file = root.create_file("Windows/System32/Boot/app.efi").unwrap();
            file.write_all(&[0x11; 0x3000]).unwrap();
            root.create_dir("EFI").unwrap();
            let mut note = root.create_file("EFI/note.txt").unwrap();
            note.write_all(b"hello").unwrap();
        }
        storage.into_inner()
    }

    fn date(seconds: u64) -> (u16, u16, u16, u16, u16, u16) {
        let DateTime { date, time } = date_time_from_unix(seconds);
        (
            date.year, date.month, date.day, time.hour, time.min, time.sec,
        )
    }

    #[test]
    fn calendar_dates() {
        assert_eq!(date(315_532_800), (1980, 1, 1, 0, 0, 0));
        assert_eq!(date(951_782_399), (2000, 2, 28, 23, 59, 59));
        assert_eq!(date(951_782_400), (2000, 2, 29, 0, 0, 0));
        assert_eq!(date(951_868_800), (2000, 3, 1, 0, 0, 0));
        assert_eq!(date(1_797_174_245), (2026, 12, 13, 15, 4, 5));
        assert_eq!(date(4_107_542_399), (2100, 2, 28, 23, 59, 59));
        assert_eq!(date(4_107_542_400), (2100, 3, 1, 0, 0, 0));
        // Outside of what FAT can store
        assert_eq!(date(0), (1980, 1, 1, 0, 0, 0));
        assert_eq!(date(u64::MAX / 4), (2107, 12, 31, 23, 59, 58));
    }

    #[test]
    fn files_are_found_without_regard_to_case() {
        let mut image = image();
        let mut target = FatTarget::new(Cursor::new(&mut image)).unwrap();

        assert!(target.exists(r"Windows\System32\Boot\app.efi").unwrap());
        assert!(target.exists(r"WINDOWS\system32\BOOT\APP.EFI").unwrap());
        assert!(target.exists("efi/note.txt").unwrap());
        assert!(!target.exists(r"Windows\System32\Boot\other.efi").unwrap());
        assert!(!target.exists(r"Windows\System32\Boot").unwrap());

        assert_eq!(target.read(r"efi\NOTE.TXT").unwrap(), b"hello");
        assert_eq!(
            target.read(r"windows\system32\boot\app.efi").unwrap().len(),
            0x3000
        );
        assert!(matches!(
            target.read(r"EFI\gone.txt"),
            Err(Error::FileNotFound(_))
        ));
        assert!(matches!(
            target.read(r"..\EFI\note.txt"),
            Err(Error::InvalidPath { .. })
        ));
        assert!(matches!(
            target.read(r"C:\EFI\note.txt"),
            Err(Error::InvalidPath { .. })
        ));
    }

    #[test]
    fn writes_stay_inside_the_file() {
        let mut image = image();
        {
            let mut target = FatTarget::new(Cursor::new(&mut image)).unwrap();
            let path = r"Windows\System32\Boot\app.efi";

            // Across a cluster boundary
            target
                .write_at(path, 0x0FFE, &[0xAA, 0xBB, 0xCC, 0xDD])
                .unwrap();
            target.write_at(path, 0x2FFF, &[0xEE]).unwrap();

            assert!(matches!(
                target.write_at(path, 0x2FFF, &[1, 2]),
                Err(Error::OutOfBounds { size: 0x3000, .. })
            ));
            assert!(matches!(
                target.write_at(path, u64::MAX, &[1]),
                Err(Error::OutOfBounds { .. })
            ));
            assert!(matches!(
                target.write_at(r"EFI\gone.txt", 0, &[1]),
                Err(Error::FileNotFound(_))
            ));
            target.unmount().unwrap();
        }

        // What was written is in the image, and nothing else changed.
        let mut target = FatTarget::new(Cursor::new(&mut image)).unwrap();
        let content = target.read(r"Windows\System32\Boot\app.efi").unwrap();
        let mut expected = vec![0x11u8; 0x3000];
        expected[0x0FFE..0x1002].copy_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
        expected[0x2FFF] = 0xEE;
        assert_eq!(content, expected);
        assert_eq!(target.read(r"EFI\note.txt").unwrap(), b"hello");
    }

    #[test]
    fn something_else_is_not_a_file_system() {
        assert!(matches!(
            FatTarget::new(Cursor::new(vec![0x5Au8; 0x10000])),
            Err(Error::FileSystem(_))
        ));
    }

    #[test]
    fn the_engine_patches_and_restores_a_file_in_the_image() {
        use sha1::{Digest, Sha1};

        let hex = |bytes: &[u8]| {
            bytes
                .iter()
                .map(|byte| format!("{byte:02X}"))
                .collect::<String>()
        };
        let original = vec![0x11u8; 0x3000];
        let mut patched = original.clone();
        patched[0x1000..0x1004].copy_from_slice(&[1, 2, 3, 4]);
        let xml = format!(
            r#"<PatchDefinitions><PatchDefinition Name="Test"><TargetVersions>
               <TargetVersion Description="1.0"><TargetFiles>
               <TargetFile Path="Windows\System32\BOOT\app.efi" HashOriginal="{}" HashPatched="{}"><Patches>
               <Patch Address="0x00001000" OriginalBytes="11111111" PatchedBytes="01020304" />
               </Patches><Obsolete /></TargetFile></TargetFiles></TargetVersion>
               </TargetVersions></PatchDefinition></PatchDefinitions>"#,
            hex(&Sha1::digest(&original)),
            hex(&Sha1::digest(&patched)),
        );
        let engine = PatchEngine::from_xml(&xml).unwrap();

        let mut image = image();
        let mut target = FatTarget::new(Cursor::new(&mut image)).unwrap();
        let path = r"Windows\System32\Boot\app.efi";

        let report = engine.patch(&mut target, "Test").unwrap().unwrap();
        assert!(report.changed());
        assert_eq!(target.read(path).unwrap(), patched);

        // A second run finds the file patched.
        let report = engine.patch(&mut target, "Test").unwrap().unwrap();
        assert!(!report.changed());

        engine.restore(&mut target, "Test").unwrap().unwrap();
        assert_eq!(target.read(path).unwrap(), original);
    }
}
