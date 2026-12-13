//! Backs up the partitions of a Lumia in Mass Storage mode.
//!
//! Ported from `ViewModels\BackupViewModel.cs` of WPinternals,
//! Copyright (c) 2018, Rene Lergner - @Heathcliff74xda, MIT licensed.
//! Only the logic is here; the views are left to the caller.
//!
//! There are three backups ([`Job`]):
//!
//! * [`backup_files`]: EFIESP, MainOS and Data, each to an image file.
//! * [`backup_archive`]: the partitions of the operating system and the
//!   partition list in one ZIP archive, in the layout that the custom ROM
//!   flash reads (`Partitions.xml`, `<partition>.bin`).
//! * [`backup_archive_provisioning`]: the provisioning partitions of the
//!   phone in one ZIP archive.
//!
//! Each works on a [`MassStorage`](wpi_storage::MassStorage): the disk of
//! the phone, or an image of it. [`backup_phone`] does the whole flow on a
//! phone: Mass Storage mode, its disk, the backup.
//!
//! Partitions are copied 0x80 sectors at a time and never held in memory
//! whole. A file of a backup appears under its name only once it is
//! complete, so that a failed or cancelled backup does not leave one that
//! looks complete.
//!
//! The messages are those of the original, in the same order
//! ([`Event::Message`]); the progress counts sectors over the whole backup,
//! as the progress bar of the original does.

mod error;
mod phone;
mod plan;
mod run;

pub use error::{Error, Result};
pub use phone::{PhoneReport, backup_phone};
pub use plan::{
    BACKUP_BS_NV, Destination, FileTargets, Item, Job, KNOWN_OS_PARTITIONS, PARTITIONS_XML,
    PROVISIONING_PARTITIONS, Plan, UEFI_BS_NV,
};
pub use run::{
    CREATING_MESSAGE, Event, FAILURE_MESSAGE, Flow, INITIALIZING_MESSAGE, PARTITION_TABLE_MESSAGE,
    Report, SUCCESS_MESSAGE, backup_archive, backup_archive_provisioning, backup_files,
    partition_message, run,
};
