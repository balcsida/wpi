//! Access to a Lumia in Mass Storage mode.
//!
//! In this mode the phone shows its whole eMMC to the PC as a USB disk with a
//! GUID partition table. This crate finds that disk, reads and writes its
//! sectors and partitions, and patches files on its volumes. It ports the
//! `MassStorage` class of the C#, and the parts of its flows that rely on
//! Windows having mounted the volumes of the phone.
//!
//! * [`find_phone_disks`] looks at the disks of the machine and tells which
//!   of them has the partition table of a Windows Phone. Only such a disk is
//!   opened for writing.
//! * [`MassStorage`] has the operations of the C# class on a [`SectorDisk`]:
//!   the disk of the phone, or an image of it.
//! * [`PartitionStream`] is a partition as a stream of bytes, for a file
//!   system: [`wpi_patch::FatTarget`] patches EFIESP on it, and
//!   [`NtfsTarget`] patches MainOS.
//! * [`mounted_target`] patches a volume that the operating system has
//!   mounted, as the C# does on Windows.
//!
//! Nothing here uses `unsafe`. Disks are opened as files, and the calls that
//! lock their volumes on Windows are in `wpi-usb`.

mod discovery;
mod disk;
mod error;
mod journal;
mod layout;
mod mass_storage;
mod mounted;
mod ntfs_clusters;
#[cfg(test)]
mod ntfs_image;
mod ntfs_target;
#[cfg(test)]
mod ntfs_tests;
mod ntfs_volume;
mod record;
mod stream;
#[cfg(test)]
mod testing;
#[cfg(any(windows, test))]
mod volumes;
mod wof;

pub use discovery::{
    Candidate, DiskOpener, HEAD_SECTORS, PhoneDisk, Platform, ProgramRunner, Rejection, Survey,
    SystemDisks, UDEV_RULES, access_hint, check_disk, find_phone_disks, macos_mounts_of_disk,
    run_program,
};
pub use disk::{Access, DeviceFile, FileDisk, SECTOR_SIZE, SectorDisk, StreamDisk};
pub use error::{Error, Result};
pub use journal::JournalState;
pub use layout::{
    EfiespInfo, MIN_PHONE_MARKERS, PHONE_MARKERS, VolumeKind, is_bitlocker, is_phone_layout,
    phone_markers,
};
pub use mass_storage::{MassStorage, Progress, no_progress};
pub use mounted::{
    find_mounted_main_os, is_locked_by_bitlocker, looks_like_main_os, mounted_target,
    windows_drive_roots,
};
pub use ntfs_target::{Extent, FileLayout, FileStorage, NtfsTarget, VolumeState};
pub use stream::PartitionStream;
