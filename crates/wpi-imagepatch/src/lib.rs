//! The boot loader unlock and root access of Windows Phone Internals on
//! partition images, on mounted images, and on the storage of a phone in
//! Mass Storage mode.
//!
//! This ports the parts of the original that change files and sectors, not
//! the parts that talk to the phone:
//!
//! * the flash payloads of the EFIESP unlock ([`first_efiesp_sector_count`],
//!   [`efiesp_flash_payload`], [`undo_efiesp_flash_payload`]) and the unlock
//!   of an EFIESP partition in memory ([`patch_efiesp`]), from
//!   `LumiaUnlockBootloaderViewModel`;
//! * the image commands of the command line ([`run_image_command`],
//!   [`run_image_command_on_files`]);
//! * root access on images, as the Root Access page does it
//!   ([`enable_root_access_on_images`]);
//! * the Mass Storage parts of the unlock, relock and root access flows, on
//!   a [`wpi_storage::MassStorage`] that holds the disk of the phone or an
//!   image of it (the functions of the module `phone`, re-exported here);
//! * on Windows, `OwnershipTarget`, which patches files that belong to
//!   TrustedInstaller on a mounted volume.
//!
//! Volumes are reached through [`FileVolume`] (EFIESP: a FAT image or
//! partition, or a folder) and [`wpi_patch::PatchTarget`] (MainOS: an NTFS
//! image or partition through [`wpi_storage::NtfsTarget`], or a folder).

mod definitions;
mod efiesp;
mod error;
#[cfg(windows)]
mod ownership;
mod payload;
mod phone;
mod volume;

pub use definitions::{
    BCD_PATH, EFIESP_DEFINITIONS, MAIN_OS_DEFINITIONS, MOBILE_STARTUP_PATH, PATCH_DEFINITIONS_XML,
    ROOT_ACCESS_MAIN_OS, SECURE_BOOT_HACK_MAIN_OS, SECURE_BOOT_HACK_V1_1_EFIESP,
    SECURE_BOOT_HACK_V1_EFIESP, SECURE_BOOT_HACK_V2_EFIESP, default_engine, supports_os_version,
    unlock_definition,
};
pub use efiesp::{
    Donor, EfiespUnlock, ImageCommand, ImageReport, RelockReport, RestoreStep, patch_efiesp,
    relock_volumes, run_image_command, run_image_command_on_files, unlock_efiesp_volume,
};
pub use error::{Error, Result};
#[cfg(windows)]
pub use ownership::OwnershipTarget;
pub use payload::{
    EfiespProfile, PayloadPart, efiesp_flash_payload, first_efiesp_sector_count,
    undo_efiesp_flash_payload,
};
pub use phone::{
    EfiespSplit, GuidSource, OriginalEfiesp, RelockFindings, RelockPlan, RewriteStep,
    RootAccessReport, VolumeAccess, command_enable_root_access, disable_root_access,
    enable_root_access, enable_root_access_on_images, fix_boot, has_new_bootloader,
    has_v11_patches, is_encrypted, partition_name_of, random_guid, relock_flash_parts,
    relock_mass_storage, restore_gpt_from_file, rewrite_partitions_from_folder,
    unlock_mass_storage, unlock_old_method_mass_storage,
};
pub use volume::{BcdChange, DirVolume, FatVolume, FileVolume, open_fat_image, open_ntfs_image};
