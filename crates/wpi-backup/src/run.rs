//! The three backups of the original, on a disk that is already open.

use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use wpi_gpt::Gpt;
use wpi_storage::{MassStorage, SectorDisk};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::plan::{Destination, FileTargets, Item, Job, PARTITIONS_XML, Plan};
use crate::{Error, Result};

/// The first message of every backup.
pub const INITIALIZING_MESSAGE: &str = "Initializing backup...";
/// The message once the partitions are known, before the first is copied.
pub const CREATING_MESSAGE: &str = "Create backup...";
/// The message while the partition list goes into a backup archive. The
/// spelling is that of the original.
pub const PARTITION_TABLE_MESSAGE: &str = "Create backup of partition tablle";
/// What the original shows when the backup is done.
pub const SUCCESS_MESSAGE: &str = "Successfully created a backup!";
/// What the original shows when the backup failed.
pub const FAILURE_MESSAGE: &str = "Failed to create backup!";

/// What the caller hears while a backup runs. Each call returns whether to
/// go on: [`ControlFlow::Break`] stops the backup with [`Error::Cancelled`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event<'a> {
    /// The text that the original shows in its busy view, such as
    /// "Create backup of partition MainOS (2/3)".
    Message(&'a str),
    /// Sectors copied so far, out of all sectors of the backup. Reported
    /// after every 0x80 sectors.
    Progress {
        /// Sectors copied so far.
        sectors_done: u64,
        /// Sectors of the whole backup ([`Plan::total_sectors`]).
        sectors_total: u64,
    },
    /// A file of the backup is complete and in its place.
    Written(&'a Path),
}

/// The answer of an event handler.
pub type Flow = ControlFlow<()>;

/// What a backup that went well did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The partitions that were copied, and where to.
    pub plan: Plan,
    /// The files that were written, in order.
    pub files: Vec<PathBuf>,
    /// The closing message of the original, [`SUCCESS_MESSAGE`].
    pub message: &'static str,
}

/// Runs `job` on the disk of a phone, or on an image of one.
///
/// The partition table is read from the disk. A file is written under a
/// temporary name next to its destination and gets its name only when it
/// is complete; when the backup fails or is cancelled the temporary file is
/// removed, and a file that was there under the name before stays as it
/// was. Files of a backup to image files that were completed before a
/// later one failed stay (the original leaves them too).
pub fn run<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    job: &Job,
    events: &mut dyn FnMut(Event<'_>) -> Flow,
) -> Result<Report> {
    match job {
        Job::Files(targets) => backup_files(storage, targets, events),
        Job::Archive(path) => backup_archive(storage, path, events),
        Job::ProvisioningArchive(path) => backup_archive_provisioning(storage, path, events),
    }
}

/// `BackupTask`: EFIESP, MainOS and Data, each to an image file of its own,
/// in this order. Partitions without a file are left out.
///
/// When a chosen partition is missing, nothing is written.
pub fn backup_files<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    targets: &FileTargets,
    events: &mut dyn FnMut(Event<'_>) -> Flow,
) -> Result<Report> {
    emit(events, Event::Message(INITIALIZING_MESSAGE))?;
    let gpt = storage.read_gpt()?;
    let plan = Plan::files(&gpt, targets);
    // The original shows the progress view before it finds out that a
    // partition is missing.
    emit(events, Event::Message(CREATING_MESSAGE))?;
    let plan = plan?;

    let mut copier = Copier::new(plan.total_sectors);
    let mut files = Vec::new();
    let count = plan.items.len();
    for (index, item) in plan.items.iter().enumerate() {
        let Destination::File(path) = &item.destination else {
            unreachable!("a plan of files has only files");
        };
        let message = partition_message(&item.stored_as, index + 1, count);
        emit(events, Event::Message(&message))?;
        write_file(path, |file| {
            copier
                .copy(storage, item, file, events)
                .map_err(|error| error.in_file(path))
        })?;
        emit(events, Event::Written(path))?;
        files.push(path.clone());
    }
    Ok(Report {
        plan,
        files,
        message: SUCCESS_MESSAGE,
    })
}

/// `BackupArchiveTask`: the partition list (`Partitions.xml`) and the
/// partitions of the operating system ([`crate::KNOWN_OS_PARTITIONS`]) into
/// one ZIP archive, each as `<name>.bin`, compressed with Deflate. This is
/// the layout that the custom ROM flash of the original reads.
pub fn backup_archive<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    path: &Path,
    events: &mut dyn FnMut(Event<'_>) -> Flow,
) -> Result<Report> {
    emit(events, Event::Message(INITIALIZING_MESSAGE))?;
    let gpt = storage.read_gpt()?;
    let plan = Plan::archive(&gpt)?;
    emit(events, Event::Message(CREATING_MESSAGE))?;
    // The original counts the partitions of this backup from 0.
    write_archive(storage, &plan, Some(&gpt), path, 0, events)
}

/// `BackupArchiveProvisioningTask`: the provisioning partitions
/// ([`crate::PROVISIONING_PARTITIONS`]) that the phone has into one ZIP
/// archive, each as `<name>.bin`. `UEFI_BS_NV.bin` holds `BACKUP_BS_NV`
/// when the phone has that partition.
pub fn backup_archive_provisioning<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    path: &Path,
    events: &mut dyn FnMut(Event<'_>) -> Flow,
) -> Result<Report> {
    emit(events, Event::Message(INITIALIZING_MESSAGE))?;
    let gpt = storage.read_gpt()?;
    let plan = Plan::provisioning(&gpt)?;
    emit(events, Event::Message(CREATING_MESSAGE))?;
    write_archive(storage, &plan, None, path, 1, events)
}

/// "Create backup of partition MainOS (2/3)".
pub fn partition_message(partition: &str, number: usize, count: usize) -> String {
    format!("Create backup of partition {partition} ({number}/{count})")
}

fn write_archive<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    plan: &Plan,
    gpt: Option<&Gpt>,
    path: &Path,
    first_number: usize,
    events: &mut dyn FnMut(Event<'_>) -> Flow,
) -> Result<Report> {
    let archive_error = |error: zip::result::ZipError| match error {
        zip::result::ZipError::Io(source) => Error::file(path, source),
        other => Error::Archive {
            path: path.to_path_buf(),
            message: other.to_string(),
        },
    };
    let mut copier = Copier::new(plan.total_sectors);
    let modified = now_for_zip();
    write_file(path, |file| {
        let mut zip = ZipWriter::new(BufWriter::new(file));
        if let Some(gpt) = gpt {
            zip.start_file(PARTITIONS_XML, entry_options(0, modified))
                .map_err(archive_error)?;
            emit(events, Event::Message(PARTITION_TABLE_MESSAGE))?;
            zip.write_all(gpt.to_xml().as_bytes())
                .map_err(|source| Error::file(path, source))?;
        }
        let count = plan.items.len();
        for (index, item) in plan.items.iter().enumerate() {
            let Destination::Entry(name) = &item.destination else {
                unreachable!("a plan of an archive has only entries");
            };
            let bytes = item.sector_count.saturating_mul(512);
            zip.start_file(name.as_str(), entry_options(bytes, modified))
                .map_err(archive_error)?;
            let message = partition_message(&item.stored_as, index + first_number, count);
            emit(events, Event::Message(&message))?;
            copier
                .copy(storage, item, &mut zip, events)
                .map_err(|error| error.in_file(path))?;
        }
        let mut writer = zip.finish().map_err(archive_error)?;
        writer.flush().map_err(|source| Error::file(path, source))
    })?;
    emit(events, Event::Written(path))?;
    Ok(Report {
        plan: plan.clone(),
        files: vec![path.to_path_buf()],
        message: SUCCESS_MESSAGE,
    })
}

/// Deflate at level 6, which is what `CompressionLevel.Optimal` of .NET
/// gives. Entries that may come near 4 GiB get the ZIP64 fields; .NET adds
/// them on its own when it needs them.
fn entry_options(bytes: u64, modified: zip::DateTime) -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(6))
        .last_modified_time(modified)
        .large_file(bytes >= 0xF000_0000)
}

/// The time for the entries of an archive. .NET takes the local time; the
/// zone is not known here, so this is UTC.
fn now_for_zip() -> zip::DateTime {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let (year, month, day) = civil_date(seconds / 86_400);
    let time = seconds % 86_400;
    u16::try_from(year)
        .ok()
        .and_then(|year| {
            zip::DateTime::from_date_and_time(
                year,
                month,
                day,
                (time / 3600) as u8,
                (time / 60 % 60) as u8,
                (time % 60) as u8,
            )
            .ok()
        })
        .unwrap_or_default()
}

/// Year, month and day of a day counted from 1970-01-01 (Howard Hinnant's
/// `civil_from_days`).
fn civil_date(days: u64) -> (u64, u8, u8) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

/// Writes a file under a temporary name in the folder of `path`, and gives
/// it its name when `write` succeeded. The temporary file is removed
/// otherwise.
fn write_file(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let folder = match path.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temporary = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .suffix(".partial")
        .tempfile_in(folder)
        .map_err(|source| Error::file(path, source))?;
    let (mut file, temporary_path) = temporary.into_parts();
    let written =
        write(&mut file).and_then(|()| file.sync_all().map_err(|source| Error::file(path, source)));
    // Closed before it is renamed or removed, which Windows needs.
    drop(file);
    written?;
    temporary_path
        .persist(path)
        .map_err(|error| Error::file(path, error.error))
}

/// Copies partitions and keeps the progress over all of them.
struct Copier {
    done: u64,
    total: u64,
}

impl Copier {
    fn new(total: u64) -> Self {
        Copier { done: 0, total }
    }

    fn copy<D: SectorDisk>(
        &mut self,
        storage: &mut MassStorage<D>,
        item: &Item,
        out: &mut dyn Write,
        events: &mut dyn FnMut(Event<'_>) -> Flow,
    ) -> Result<()> {
        let cancelled = Cell::new(false);
        let mut guarded = Guarded {
            inner: out,
            cancelled: &cancelled,
        };
        let (done, total) = (self.done, self.total);
        let result = storage.dump_sectors(
            item.first_sector,
            item.sector_count,
            &mut guarded,
            &mut |progress| {
                if cancelled.get() {
                    return;
                }
                let event = Event::Progress {
                    sectors_done: done + progress.sectors_done,
                    sectors_total: total,
                };
                if events(event).is_break() {
                    cancelled.set(true);
                }
            },
        );
        if cancelled.get() {
            return Err(Error::Cancelled);
        }
        result.map_err(|source| Error::Partition {
            partition: item.partition.clone(),
            source,
        })?;
        self.done += item.sector_count;
        Ok(())
    }
}

impl Error {
    /// An error of the writer of a dump is an error of the file it writes.
    fn in_file(self, path: &Path) -> Error {
        match self {
            Error::Partition {
                source: wpi_storage::Error::Output(source),
                ..
            } => Error::file(path, source),
            other => other,
        }
    }
}

/// A writer that refuses to go on once the caller has cancelled, so that a
/// dump stops at the next chunk.
struct Guarded<'a, 'c> {
    inner: &'a mut dyn Write,
    cancelled: &'c Cell<bool>,
}

impl Write for Guarded<'_, '_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.cancelled.get() {
            return Err(io::Error::other("cancelled"));
        }
        self.inner.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn emit(events: &mut dyn FnMut(Event<'_>) -> Flow, event: Event<'_>) -> Result<()> {
    match events(event) {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(()) => Err(Error::Cancelled),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates() {
        assert_eq!(civil_date(0), (1970, 1, 1));
        assert_eq!(civil_date(11_016), (2000, 2, 29));
        assert_eq!(civil_date(20_800), (2026, 12, 13));
    }

    /// Takes a few chunks, then fails like a full disk.
    struct FullDisk {
        room: usize,
        taken: usize,
    }

    impl Write for FullDisk {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if self.taken + data.len() > self.room {
                return Err(io::Error::new(io::ErrorKind::StorageFull, "no room"));
            }
            self.taken += data.len();
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_write_error_is_an_error_of_the_file() {
        let disk = wpi_storage::StreamDisk::new(io::Cursor::new(vec![0u8; 0x400 * 512]));
        let mut storage = MassStorage::new(disk);
        let item = Item {
            partition: "MainOS".to_owned(),
            stored_as: "MainOS".to_owned(),
            destination: Destination::Entry("MainOS.bin".to_owned()),
            first_sector: 0x40,
            sector_count: 0x200,
        };
        let mut out = FullDisk {
            room: 0x20000,
            taken: 0,
        };
        let mut progress = Vec::new();
        let mut events = |event: Event<'_>| {
            if let Event::Progress { sectors_done, .. } = event {
                progress.push(sectors_done);
            }
            ControlFlow::Continue(())
        };
        let error = Copier::new(0x200)
            .copy(&mut storage, &item, &mut out, &mut events)
            .unwrap_err()
            .in_file(Path::new("x.bin"));
        assert!(
            matches!(&error, Error::File { path, source } if path == Path::new("x.bin") && source.kind() == io::ErrorKind::StorageFull),
            "{error}"
        );
        assert_eq!(progress, [0x80, 0x100]);
    }
}
