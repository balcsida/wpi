//! The whole backup on a phone: into Mass Storage mode, find the disk, back
//! up (`DoBackup`, `DoBackupArchive` and `DoBackupArchiveProvisioning` of the
//! original).

use std::path::PathBuf;
use std::time::Duration;

use wpi_core::{Bus, Lumia, Mode, SwitchOptions, wait_for_phone_disk};
use wpi_storage::{Access, DiskOpener};

use crate::run::{Event, Flow, Report, run};
use crate::{Job, Result};

/// What a backup on a phone did, and what comes next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneReport {
    /// The disk of the phone that was read.
    pub disk: PathBuf,
    /// The backup.
    pub report: Report,
    /// The mode the phone was left in: always [`Mode::MassStorage`].
    ///
    /// The original shows [`crate::SUCCESS_MESSAGE`] and goes back to where
    /// the user came from; the phone stays in Mass Storage mode. To use it
    /// again, the caller switches it to another mode (normal mode, as a
    /// rule), which goes through the diagnostic channel of the phone, or
    /// the user restarts it by holding the power key.
    pub phone_mode: Mode,
}

/// Brings the phone into Mass Storage mode, waits for its disk, and runs
/// `job` on it.
///
/// `options` are those of the mode switch: on a phone with an unlocked boot
/// loader of the newer generation the way into Mass Storage mode needs the
/// custom flash that they carry. Their `progress` hears the steps of the
/// switch; `events` hears the backup. The disk gets `disk_timeout` to show
/// up (see [`wpi_core::DISK_TIMEOUT`]); it is opened for reading only.
pub fn backup_phone<B, O>(
    lumia: &mut Lumia<B>,
    opener: &O,
    job: &Job,
    options: &mut SwitchOptions<'_>,
    disk_timeout: Duration,
    events: &mut dyn FnMut(Event<'_>) -> Flow,
) -> Result<PhoneReport>
where
    B: Bus,
    O: DiskOpener,
{
    lumia.switch_to(Mode::MassStorage, options)?;
    let disk = wait_for_phone_disk(lumia.session_mut().bus_mut(), opener, disk_timeout)?;
    let mut storage = disk.open(opener, Access::Read)?;
    let report = run(&mut storage, job, events)?;
    Ok(PhoneReport {
        disk: disk.path().to_path_buf(),
        report,
        phone_mode: Mode::MassStorage,
    })
}
