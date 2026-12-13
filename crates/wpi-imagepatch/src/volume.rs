//! The volumes that the flows change: a FAT file system in an image or a
//! partition, or a folder of the host.

use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use fatfs::{Date, DateTime, FileSystem, FsOptions, Time, TimeProvider};
use wpi_patch::{DirTarget, FatTarget, PatchEngine, PatchReport, PatchTarget, split_relative_path};
use wpi_reghive::{Hive, bcd};

use crate::{BCD_PATH, Error, Result};

/// What to do with the element `nointegritychecks` of the BCD store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BcdChange {
    /// Set it on the objects of `mobilestartup.efi` and of the Windows
    /// loader, as the unlock does.
    Unlock,
    /// Remove it from both objects, as the relock does.
    Relock,
}

impl BcdChange {
    fn apply(self, hive: &mut Hive) -> wpi_reghive::Result<bool> {
        match self {
            BcdChange::Unlock => bcd::disable_integrity_checks(hive),
            BcdChange::Relock => bcd::restore_integrity_checks(hive),
        }
    }
}

/// Reads the store from `file`, changes it and writes the changed pages back.
fn edit_store<F: Read + Write + Seek>(file: &mut F, change: BcdChange) -> Result<bool> {
    let bcd_error = |source| Error::Bcd {
        path: BCD_PATH,
        source,
    };
    let mut hive = Hive::read_from(file).map_err(bcd_error)?;
    let changed = change.apply(&mut hive).map_err(bcd_error)?;
    if changed {
        hive.write_changes_to(file).map_err(bcd_error)?;
    }
    Ok(changed)
}

/// A volume with the files of EFIESP, or of an image of it: what the image
/// commands and the flows change besides the patches.
///
/// MainOS only needs a [`PatchTarget`].
pub trait FileVolume {
    /// Applies a patch definition. See [`PatchEngine::patch`].
    fn patch(&mut self, engine: &PatchEngine, definition: &str) -> Result<Option<PatchReport>>;

    /// Removes a patch definition. See [`PatchEngine::restore`].
    fn restore(&mut self, engine: &PatchEngine, definition: &str) -> Result<Option<PatchReport>>;

    /// Reads a whole file. `path` is relative to the root of the volume.
    fn read_file(&mut self, path: &str) -> Result<Vec<u8>>;

    /// Writes a file with `FileMode.Create`: a file that exists is
    /// overwritten and cut to the new length, and a missing file is created
    /// in its folder, which has to exist.
    fn replace_file(&mut self, path: &str, content: &[u8]) -> Result<()>;

    /// Changes the BCD store at [`BCD_PATH`]. Returns whether it changed.
    fn edit_bcd(&mut self, change: BcdChange) -> Result<bool>;
}

/// A FAT file system in an image file, a buffer or a partition of the phone.
///
/// The file system is mounted for each operation and unmounted after it,
/// so that the storage is consistent between them and nothing is pending
/// when this value is dropped.
///
/// Names are found without regard to case. A file that is written gets the
/// current time, in UTC, as its time of modification; the original writes
/// local time.
#[derive(Debug)]
pub struct FatVolume<T> {
    storage: T,
}

impl<T: Read + Write + Seek> FatVolume<T> {
    /// Uses the FAT file system that starts at offset 0 of `storage`.
    ///
    /// Nothing is read yet: an error about the file system comes with the
    /// first operation.
    pub fn new(storage: T) -> Self {
        FatVolume { storage }
    }

    /// Gives the storage back.
    pub fn into_inner(self) -> T {
        self.storage
    }

    fn mount(&mut self) -> Result<FileSystem<&mut T>> {
        self.storage
            .seek(SeekFrom::Start(0))
            .map_err(|error| Error::fat("seeking to the boot sector", error))?;
        let options = FsOptions::new()
            .update_accessed_date(false)
            .time_provider(&CLOCK);
        FileSystem::new(&mut self.storage, options)
            .map_err(|error| Error::fat("mounting the file system", error))
    }

    fn with_target<R>(
        &mut self,
        operation: impl FnOnce(&mut FatTarget<&mut T>) -> wpi_patch::Result<R>,
    ) -> Result<R> {
        self.storage
            .seek(SeekFrom::Start(0))
            .map_err(|error| Error::fat("seeking to the boot sector", error))?;
        let mut target = FatTarget::new(&mut self.storage)?;
        let result = operation(&mut target);
        // Unmount also after a failed write: the FAT code keeps a dirty
        // flag and cached sectors until then.
        let unmounted = target.unmount();
        let value = result?;
        unmounted?;
        Ok(value)
    }
}

fn fat_path(path: &str) -> Result<String> {
    Ok(split_relative_path(path)?.join("/"))
}

impl<T: Read + Write + Seek> FileVolume for FatVolume<T> {
    fn patch(&mut self, engine: &PatchEngine, definition: &str) -> Result<Option<PatchReport>> {
        self.with_target(|target| engine.patch(target, definition))
    }

    fn restore(&mut self, engine: &PatchEngine, definition: &str) -> Result<Option<PatchReport>> {
        self.with_target(|target| engine.restore(target, definition))
    }

    fn read_file(&mut self, path: &str) -> Result<Vec<u8>> {
        self.with_target(|target| target.read(path))
    }

    fn replace_file(&mut self, path: &str, content: &[u8]) -> Result<()> {
        let fat_path = fat_path(path)?;
        let what = || format!("writing {path}");
        let fs = self.mount()?;
        let written = (|| {
            // `create_file` opens a file that exists without cutting it.
            let mut file = fs.root_dir().create_file(&fat_path)?;
            file.truncate()?;
            file.write_all(content)?;
            file.flush()
        })();
        let unmounted = fs.unmount();
        written.map_err(|error| Error::fat(what(), error))?;
        unmounted.map_err(|error| Error::fat(what(), error))
    }

    fn edit_bcd(&mut self, change: BcdChange) -> Result<bool> {
        let fat_path = fat_path(BCD_PATH)?;
        let fs = self.mount()?;
        let edited = (|| -> Result<bool> {
            let mut file = fs
                .root_dir()
                .open_file(&fat_path)
                .map_err(|error| Error::fat(format!("opening {BCD_PATH}"), error))?;
            let changed = edit_store(&mut file, change)?;
            file.flush()
                .map_err(|error| Error::fat(format!("writing {BCD_PATH}"), error))?;
            Ok(changed)
        })();
        let unmounted = fs.unmount();
        let changed = edited?;
        unmounted.map_err(|error| Error::fat(format!("writing {BCD_PATH}"), error))?;
        Ok(changed)
    }
}

/// A folder of the host with the files of a volume: a mounted image or the
/// EFIESP folder of a mounted phone.
///
/// Patches go through `target`, which is a [`DirTarget`] for the same folder
/// or a wrapper of one, such as the `OwnershipTarget` of this crate on
/// Windows. The other operations use the files directly. Names are found
/// without regard to case, as [`DirTarget`] does.
#[derive(Debug)]
pub struct DirVolume<P = DirTarget> {
    files: DirTarget,
    target: P,
}

impl DirVolume<DirTarget> {
    /// Uses the folder `root` for everything.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let files = DirTarget::new(root);
        DirVolume {
            target: files.clone(),
            files,
        }
    }
}

impl<P: PatchTarget> DirVolume<P> {
    /// Uses the folder `root` for files and `target` for patches.
    pub fn with_target(root: impl Into<PathBuf>, target: P) -> Self {
        DirVolume {
            files: DirTarget::new(root),
            target,
        }
    }

    /// The root folder.
    pub fn root(&self) -> &Path {
        self.files.root()
    }

    /// The patch target.
    pub fn target_mut(&mut self) -> &mut P {
        &mut self.target
    }

    fn existing(&self, path: &str) -> Result<PathBuf> {
        self.files
            .resolve(path)?
            .ok_or_else(|| wpi_patch::Error::FileNotFound(path.to_owned()).into())
    }
}

impl<P: PatchTarget> FileVolume for DirVolume<P> {
    fn patch(&mut self, engine: &PatchEngine, definition: &str) -> Result<Option<PatchReport>> {
        Ok(engine.patch(&mut self.target, definition)?)
    }

    fn restore(&mut self, engine: &PatchEngine, definition: &str) -> Result<Option<PatchReport>> {
        Ok(engine.restore(&mut self.target, definition)?)
    }

    fn read_file(&mut self, path: &str) -> Result<Vec<u8>> {
        let file = self.existing(path)?;
        fs::read(&file).map_err(|error| Error::file(file, error))
    }

    fn replace_file(&mut self, path: &str, content: &[u8]) -> Result<()> {
        let file = match self.files.resolve(path)? {
            Some(file) => file,
            None => {
                // A new file goes into the folder that holds it, found
                // without regard to case like the rest of the path.
                let components = split_relative_path(path)?;
                let (name, folders) = components
                    .split_last()
                    .expect("a checked path has a component");
                let folder = if folders.is_empty() {
                    self.files.root().to_owned()
                } else {
                    self.existing(&folders.join("\\"))?
                };
                folder.join(name)
            }
        };
        fs::write(&file, content).map_err(|error| Error::file(file, error))
    }

    fn edit_bcd(&mut self, change: BcdChange) -> Result<bool> {
        let path = self.existing(BCD_PATH)?;
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|error| Error::file(&path, error))?;
        let changed = edit_store(&mut file, change)?;
        file.flush().map_err(|error| Error::file(&path, error))?;
        Ok(changed)
    }
}

/// The clock for the time of modification of files that are written.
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

/// Seconds since 1970 as a date and time of FAT, in UTC, within the years
/// that FAT can store.
fn date_time_from_unix(seconds: u64) -> DateTime {
    let date = |year, month, day| Date { year, month, day };
    let time = |hour, min, sec| Time {
        hour,
        min,
        sec,
        millis: 0,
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
        return DateTime {
            date: date(1980, 1, 1),
            time: time(0, 0, 0),
        };
    }
    if year > 2107 {
        return DateTime {
            date: date(2107, 12, 31),
            time: time(23, 59, 58),
        };
    }
    let second_of_day = seconds % 86_400;
    // Every value is in range for u16 after the checks above.
    DateTime {
        date: date(year as u16, month as u16, day as u16),
        time: time(
            (second_of_day / 3_600) as u16,
            (second_of_day % 3_600 / 60) as u16,
            (second_of_day % 60) as u16,
        ),
    }
}

/// Opens an image file of a FAT volume for reading and writing.
pub fn open_fat_image(path: impl AsRef<Path>) -> Result<FatVolume<fs::File>> {
    let path = path.as_ref();
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| Error::file(path, error))?;
    Ok(FatVolume::new(file))
}

/// Opens an image file of an NTFS volume for reading and writing, as a
/// patch target.
///
/// The volume has to have been shut down cleanly; see
/// [`wpi_storage::NtfsTarget::allow_unclean_volume`] for the other case.
pub fn open_ntfs_image(path: impl AsRef<Path>) -> Result<wpi_storage::NtfsTarget<fs::File>> {
    let path = path.as_ref();
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| Error::file(path, error))?;
    Ok(wpi_storage::NtfsTarget::new(file)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_of_the_calendar() {
        let at = |seconds| {
            let value = date_time_from_unix(seconds);
            (
                value.date.year,
                value.date.month,
                value.date.day,
                value.time.hour,
                value.time.min,
                value.time.sec,
            )
        };
        assert_eq!(at(0), (1980, 1, 1, 0, 0, 0));
        assert_eq!(at(951_782_400 + 3_661), (2000, 2, 29, 1, 1, 1));
        assert_eq!(at(1_798_761_599), (2026, 12, 31, 23, 59, 59));
        assert_eq!(at(u64::MAX / 2), (2107, 12, 31, 23, 59, 58));
    }
}
