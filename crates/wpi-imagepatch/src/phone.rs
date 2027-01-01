//! The parts of the unlock, relock and root access flows that run while the
//! phone is in Mass Storage mode.
//!
//! Each function takes the disk of the phone, or an image of it, and does
//! what the original does between switching the phone to Mass Storage mode
//! and switching it away. Nothing here talks to the phone over USB: the
//! functions return what the caller has to flash or do next.

use std::fs;
use std::path::{Path, PathBuf};

use wpi_bytes::Guid;
use wpi_gpt::{Gpt, Partition};
use wpi_patch::{DirTarget, PatchEngine, PatchReport, PatchTarget};
use wpi_storage::{MassStorage, NtfsTarget, Progress, SectorDisk, VolumeKind};
use wpi_uefi::Uefi;

use crate::efiesp::{Donor, RelockReport, RestoreStep, patch_efiesp};
use crate::payload::{EfiespProfile, PayloadPart, efiesp_flash_payload, first_efiesp_sector_count};
use crate::volume::{BcdChange, DirVolume, FatVolume, FileVolume};
use crate::{
    EFIESP_DEFINITIONS, Error, MAIN_OS_DEFINITIONS, ROOT_ACCESS_MAIN_OS, Result,
    SECURE_BOOT_HACK_MAIN_OS, SECURE_BOOT_HACK_V1_EFIESP, SECURE_BOOT_HACK_V2_EFIESP,
};

const PATCH_FAILED: &str = "Patch failed";
// The texts of the original, with its spelling.
const PATCH_FAILED_EFIESP: &str = "An error occured while patching Operating System files on the EFIESP partition of your phone. Make sure no boot files have been tampered with and you use the latest version of the tool. This error cannot be caused by an incorrect Operating System version as the tool automatically uses replacement if the version isn't supported.";
const PATCH_FAILED_MAIN_OS: &str = "An error occured while patching Operating System files on the MainOS partition of your phone. Make sure your phone runs a supported Operating System version.";
const PATCH_FAILED_ROOT_ACCESS: &str = "An error occured while modifying Operating System files on the MainOS partition of your phone for Root Access. Make sure your phone runs a supported Operating System version.";
const ROOT_ACCESS_FAILED_EFIESP: &str = "Failed to enable Root Access on EFIESP! Check the OS version on the phone and verify the compatibility-list in the \"Getting started\" section.";
const ROOT_ACCESS_FAILED_MAIN_OS: &str = "Failed to enable Root Access on MainOS! Check the OS version on the phone and verify the compatibility-list in the \"Getting started\" section.";
const ROOT_ACCESS_FAILED: &str = "Failed to enable Root Access";

/// How the files on the volumes of the phone are reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VolumeAccess {
    /// Through the partitions of the disk: EFIESP with the FAT code of this
    /// crate and MainOS with the NTFS code of `wpi-storage`. This works on
    /// every system and on disk images. No volume of the phone may be mounted
    /// meanwhile: `wpi_storage::PhoneDisk::open` takes care of that on
    /// Windows and macOS, and refuses the disk on Linux.
    Partitions,
    /// Through the file system of the host, as the original does: the root
    /// folder of the mounted MainOS volume, like `E:\`, with EFIESP in its
    /// folder `EFIESP`. On Windows the files of MainOS are patched through
    /// `OwnershipTarget`, which needs an elevated
    /// process; elsewhere through a plain folder.
    Mounted(PathBuf),
}

/// Opens EFIESP of the phone and runs `operation` on it.
fn with_efiesp<D: SectorDisk, R>(
    storage: &mut MassStorage<D>,
    access: &VolumeAccess,
    operation: impl FnOnce(&mut dyn FileVolume) -> Result<R>,
) -> Result<R> {
    match access {
        VolumeAccess::Partitions => {
            let mut volume = FatVolume::new(storage.partition_stream("EFIESP")?);
            operation(&mut volume)
        }
        VolumeAccess::Mounted(root) => {
            let root = root.join("EFIESP");
            let target = wpi_storage::mounted_target(&root)?;
            let mut volume = DirVolume::with_target(target.root().to_owned(), target);
            let result = operation(&mut volume)?;
            write_out(&root)?;
            Ok(result)
        }
    }
}

/// Writes out the volume mounted at `root`. The `sync` before the phone is
/// restarted reports no error, so a write that failed would go unnoticed.
#[cfg(target_os = "linux")]
fn write_out(root: &Path) -> Result<()> {
    fs::File::open(root)
        .and_then(|folder| Ok(rustix::fs::syncfs(folder)?))
        .map_err(|error| Error::file(root, error))
}

/// Windows and macOS report an error when they flush or unmount the volumes
/// before the restart.
#[cfg(not(target_os = "linux"))]
fn write_out(_: &Path) -> Result<()> {
    Ok(())
}

/// Opens MainOS of the phone and runs `operation` on it.
fn with_main_os<D: SectorDisk, R>(
    storage: &mut MassStorage<D>,
    access: &VolumeAccess,
    operation: impl FnOnce(&mut dyn PatchTarget) -> Result<R>,
) -> Result<R> {
    match access {
        VolumeAccess::Partitions => {
            let mut target = NtfsTarget::new(storage.partition_stream("MainOS")?)?;
            operation(&mut target)
        }
        VolumeAccess::Mounted(root) => {
            let target = wpi_storage::mounted_target(root)?;
            let result = mounted_main_os(target, operation)?;
            write_out(root)?;
            Ok(result)
        }
    }
}

#[cfg(windows)]
fn mounted_main_os<R>(
    target: DirTarget,
    operation: impl FnOnce(&mut dyn PatchTarget) -> Result<R>,
) -> Result<R> {
    let mut target = crate::OwnershipTarget::new(target);
    operation(&mut target)
}

#[cfg(not(windows))]
fn mounted_main_os<R>(
    mut target: DirTarget,
    operation: impl FnOnce(&mut dyn PatchTarget) -> Result<R>,
) -> Result<R> {
    operation(&mut target)
}

/// Returns whether MainOS is encrypted with BitLocker: `IsLockedByBitLocker`
/// of the original for a mounted volume, and the boot sector of the
/// partition otherwise.
pub fn is_encrypted<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    access: &VolumeAccess,
) -> Result<bool> {
    Ok(match access {
        VolumeAccess::Partitions => storage.volume_kind("MainOS")? == VolumeKind::BitLocker,
        VolumeAccess::Mounted(root) => wpi_storage::is_locked_by_bitlocker(root),
    })
}

/// Returns whether the phone has the boot manager of Bootloader Spec B:
/// `HasNewBootloaderFromMassStorage` of `LumiaUnlockRootViewModel`.
///
/// The first file of the UEFI partition whose name contains `BootMgrApp`
/// or `FlashApp` is searched for the text `Header V2`.
pub fn has_new_bootloader<D: SectorDisk>(storage: &mut MassStorage<D>) -> Result<bool> {
    let gpt = storage.read_gpt()?;
    let partition = gpt
        .partition("UEFI")
        .ok_or(Error::PartitionNotFound("UEFI"))?;
    // The original reads `LastSector - FirstSector + 1` sectors.
    let sectors = partition
        .last_sector()
        .wrapping_sub(partition.first_sector())
        .wrapping_add(1);
    let binary = storage.read_sectors(partition.first_sector(), sectors)?;
    let uefi = Uefi::parse(&binary)?;
    let name = uefi
        .files()
        .iter()
        .filter_map(|file| file.name.as_deref())
        .find(|name| name.contains("BootMgrApp") || name.contains("FlashApp"))
        .ok_or(Error::NoBootManager)?;
    let boot_manager = uefi.file(name)?.unwrap_or_default();
    Ok(boot_manager
        .windows(b"Header V2".len())
        .any(|window| window == b"Header V2"))
}

/// Returns whether the partition table has `BACKUP_BS_NV`, which the
/// boot loader unlock of version 1.1 and later creates:
/// `HasV11PatchesFromMassStorage`.
pub fn has_v11_patches<D: SectorDisk>(storage: &mut MassStorage<D>) -> Result<bool> {
    Ok(storage.read_gpt()?.partition("BACKUP_BS_NV").is_some())
}

/// What [`enable_root_access`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootAccessReport {
    /// Whether the phone has the boot manager of Spec B. EFIESP is left
    /// alone then.
    pub has_new_bootloader: bool,
    /// Whether the phone carries the unlock of version 1.1 or later.
    /// EFIESP is left alone then as well.
    pub has_v11_patches: bool,
    /// What `SecureBootHack-V1-EFIESP` did, when it ran.
    pub efiesp: Option<PatchReport>,
    /// What the MainOS definitions did, in order.
    pub main_os: Vec<(&'static str, PatchReport)>,
}

impl RootAccessReport {
    /// Returns whether anything was written.
    pub fn changed(&self) -> bool {
        self.efiesp.as_ref().is_some_and(PatchReport::changed)
            || self.main_os.iter().any(|(_, report)| report.changed())
    }
}

/// Enables root access on the phone, as the Root Access page of the
/// original does: `LumiaUnlockRootViewModel.DoUnlockPhone` and `StartPatch`.
///
/// On a phone without the boot manager of Spec B and without the unlock of
/// version 1.1, `SecureBootHack-V1-EFIESP` is applied to EFIESP. Then
/// `RootAccess-MainOS` and `SecureBootHack-MainOS` are applied to MainOS.
/// That a definition matches no version is an error, and what was written
/// before it stays.
///
/// Afterwards the phone has to be restarted.
pub fn enable_root_access<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    access: &VolumeAccess,
    engine: &PatchEngine,
) -> Result<RootAccessReport> {
    let has_new_bootloader = has_new_bootloader(storage)?;
    let has_v11_patches = has_v11_patches(storage)?;

    let efiesp = if !has_new_bootloader && !has_v11_patches {
        Some(with_efiesp(storage, access, |volume| {
            root_access_on_efiesp(volume, engine)
        })?)
    } else {
        None
    };

    let main_os = with_main_os(storage, access, |target| {
        root_access_on_main_os(target, engine)
    })?;

    Ok(RootAccessReport {
        has_new_bootloader,
        has_v11_patches,
        efiesp,
        main_os,
    })
}

/// Enables root access on ROM images, as the Root Access page of the
/// original does: `LumiaUnlockRootViewModel.DoUnlockImage` and `StartPatch`.
///
/// `SecureBootHack-V1-EFIESP` is applied to EFIESP, then `RootAccess-MainOS`
/// and `SecureBootHack-MainOS` to MainOS. The BCD store is left alone. This
/// is for phones of Spec A only. That a definition matches no version is an
/// error, and what was written before it stays.
///
/// The commands of the original for images are another thing: see
/// [`run_image_command`](crate::run_image_command).
pub fn enable_root_access_on_images(
    engine: &PatchEngine,
    efiesp: &mut dyn FileVolume,
    main_os: Option<&mut dyn PatchTarget>,
) -> Result<RootAccessReport> {
    Ok(RootAccessReport {
        has_new_bootloader: false,
        has_v11_patches: false,
        efiesp: Some(root_access_on_efiesp(efiesp, engine)?),
        main_os: match main_os {
            Some(target) => root_access_on_main_os(target, engine)?,
            None => Vec::new(),
        },
    })
}

fn root_access_on_efiesp(volume: &mut dyn FileVolume, engine: &PatchEngine) -> Result<PatchReport> {
    volume
        .patch(engine, SECURE_BOOT_HACK_V1_EFIESP)?
        .ok_or(Error::Failed {
            message: ROOT_ACCESS_FAILED,
            sub_message: ROOT_ACCESS_FAILED_EFIESP,
        })
}

fn root_access_on_main_os(
    target: &mut dyn PatchTarget,
    engine: &PatchEngine,
) -> Result<Vec<(&'static str, PatchReport)>> {
    let mut reports = Vec::new();
    for definition in [ROOT_ACCESS_MAIN_OS, SECURE_BOOT_HACK_MAIN_OS] {
        let report = engine.patch(target, definition)?.ok_or(Error::Failed {
            message: ROOT_ACCESS_FAILED,
            sub_message: ROOT_ACCESS_FAILED_MAIN_OS,
        })?;
        reports.push((definition, report));
    }
    Ok(reports)
}

/// Disables root access on the phone: the other way of `StartPatch`.
///
/// Restores `SecureBootHack-V1-EFIESP` on EFIESP under the same condition
/// as [`enable_root_access`], then `RootAccess-MainOS`, and
/// `SecureBootHack-MainOS` unless the phone has the boot manager of Spec B.
/// A restore that fails is recorded and the next one runs, as in the
/// original. An error while opening a volume is returned.
pub fn disable_root_access<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    access: &VolumeAccess,
    engine: &PatchEngine,
) -> Result<Vec<RestoreStep>> {
    let has_new_bootloader = has_new_bootloader(storage)?;
    let has_v11_patches = has_v11_patches(storage)?;
    let mut steps = Vec::new();

    if !has_new_bootloader && !has_v11_patches {
        with_efiesp(storage, access, |volume| {
            steps.push(RestoreStep {
                definition: SECURE_BOOT_HACK_V1_EFIESP,
                outcome: volume.restore(engine, SECURE_BOOT_HACK_V1_EFIESP),
            });
            Ok(())
        })?;
    }

    with_main_os(storage, access, |target| {
        let mut definitions = vec![ROOT_ACCESS_MAIN_OS];
        if !has_new_bootloader {
            definitions.push(SECURE_BOOT_HACK_MAIN_OS);
        }
        for definition in definitions {
            steps.push(RestoreStep {
                definition,
                outcome: engine.restore(target, definition).map_err(Error::from),
            });
        }
        Ok(())
    })?;
    Ok(steps)
}

/// The command `enablerootaccess`: `SecureBootHack-V2-EFIESP` on EFIESP,
/// then `SecureBootHack-MainOS` and `RootAccess-MainOS` on MainOS. That one
/// of them matches no version is an error.
///
/// The original leaves the phone in Mass Storage mode; the user restarts it
/// by holding the power button for ten seconds.
pub fn command_enable_root_access<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    access: &VolumeAccess,
    engine: &PatchEngine,
) -> Result<Vec<(&'static str, PatchReport)>> {
    let failed = |sub_message| Error::Failed {
        message: PATCH_FAILED,
        sub_message,
    };
    let efiesp = with_efiesp(storage, access, |volume| {
        volume
            .patch(engine, SECURE_BOOT_HACK_V2_EFIESP)?
            .ok_or(failed(PATCH_FAILED_EFIESP))
    })?;
    let mut reports = vec![(SECURE_BOOT_HACK_V2_EFIESP, efiesp)];
    with_main_os(storage, access, |target| {
        for (definition, detail) in [
            (SECURE_BOOT_HACK_MAIN_OS, PATCH_FAILED_MAIN_OS),
            (ROOT_ACCESS_MAIN_OS, PATCH_FAILED_ROOT_ACCESS),
        ] {
            let report = engine.patch(target, definition)?.ok_or(failed(detail))?;
            reports.push((definition, report));
        }
        Ok(())
    })?;
    Ok(reports)
}

/// The command `fixbootafterunlockingbootloader`: `SecureBootHack-MainOS`
/// on MainOS. That it matches no version is an error.
///
/// The original leaves the phone in Mass Storage mode.
pub fn fix_boot<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    access: &VolumeAccess,
    engine: &PatchEngine,
) -> Result<PatchReport> {
    with_main_os(storage, access, |target| {
        engine
            .patch(target, SECURE_BOOT_HACK_MAIN_OS)?
            .ok_or(Error::Failed {
                message: PATCH_FAILED,
                sub_message: PATCH_FAILED_MAIN_OS,
            })
    })
}

/// What the Mass Storage part of the relock found.
#[derive(Debug, Default)]
pub struct RelockFindings {
    /// What was restored, and the BCD change. `None` when MainOS is
    /// encrypted and nothing could be restored.
    pub restored: Option<RelockReport>,
    /// The second half of EFIESP, when a FAT boot sector with the name
    /// `MSDOS5.0` starts in its middle: the unlocked file system that has to
    /// go back to the start of the partition.
    pub efiesp_backup: Option<Vec<u8>>,
    /// Whether the reserved sectors of EFIESP are the count of the unlock,
    /// so the original boot sector has to be flashed back.
    pub undo_efiesp_padding: bool,
}

/// The step of a restore, or its failure. A file that is not there is none:
/// the definitions also name files that only other versions of Windows have.
fn restore_step(
    definition: &'static str,
    outcome: Result<Option<PatchReport>>,
) -> Result<RestoreStep> {
    match outcome {
        Err(error) if !matches!(error, Error::Patch(wpi_patch::Error::FileNotFound(_))) => {
            Err(error)
        }
        outcome => Ok(RestoreStep {
            definition,
            outcome,
        }),
    }
}

/// The Mass Storage part of `LumiaRelockUEFI`.
///
/// Unless MainOS is encrypted, the patches are restored and the BCD change
/// is undone, as [`relock_volumes`](crate::relock_volumes) does, but the
/// first restore that fails is an error. Then EFIESP is read, at the place
/// that `gpt` gives, which is the partition table that the original read in
/// Flash mode, and the two findings are made.
///
/// The original catches every error of this part, writes it to its log and
/// goes on. The flash after it turns Secure Boot on again, which does not
/// start Windows with files that are still patched.
///
/// Afterwards the phone has to be switched to Flash mode, and
/// [`relock_flash_parts`] says what to flash there.
pub fn relock_mass_storage<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    access: &VolumeAccess,
    engine: &PatchEngine,
    gpt: &Gpt,
    profile: &EfiespProfile,
    spec_b: bool,
) -> Result<RelockFindings> {
    let restored = if is_encrypted(storage, access)? {
        None
    } else {
        // EFIESP and MainOS are not open at the same time: with
        // `VolumeAccess::Partitions` both borrow the disk.
        let mut restores = Vec::new();
        with_efiesp(storage, access, |volume| {
            for definition in EFIESP_DEFINITIONS {
                restores.push(restore_step(
                    definition,
                    volume.restore(engine, definition),
                )?);
            }
            Ok(())
        })?;
        with_main_os(storage, access, |target| {
            for definition in MAIN_OS_DEFINITIONS {
                let outcome = engine.restore(target, definition).map_err(Error::from);
                restores.push(restore_step(definition, outcome)?);
            }
            Ok(())
        })?;
        let bcd_changed =
            with_efiesp(storage, access, |volume| volume.edit_bcd(BcdChange::Relock))?;
        Some(RelockReport {
            restores,
            bcd_changed: Some(bcd_changed),
        })
    };

    let partition = gpt
        .partition("EFIESP")
        .ok_or(Error::PartitionNotFound("EFIESP"))?;
    let efiesp = storage.read_sectors(partition.first_sector(), partition.size_in_sectors())?;
    // The original works with 32-bit sizes here.
    let size_in_sectors = partition.size_in_sectors() as u32;

    let middle = efiesp.len() / 2 + 3;
    let oem_name = efiesp.get(middle..middle + 8).ok_or_else(|| {
        Error::DoesNotFit("EFIESP is too short for its middle boot sector".into())
    })?;
    let efiesp_backup = if oem_name == b"MSDOS5.0" {
        let half = (size_in_sectors.wrapping_mul(0x200) / 2) as usize;
        Some(
            efiesp
                .get(half..half * 2)
                .ok_or_else(|| Error::DoesNotFit("the second half of EFIESP".into()))?
                .to_vec(),
        )
    } else {
        None
    };

    let reserved = efiesp
        .get(0x0E..0x10)
        .map(|field| u16::from_le_bytes([field[0], field[1]]))
        .ok_or_else(|| Error::DoesNotFit("EFIESP has no boot sector".into()))?;
    let undo_efiesp_padding = reserved == first_efiesp_sector_count(gpt, profile, spec_b)?;

    Ok(RelockFindings {
        restored,
        efiesp_backup,
        undo_efiesp_padding,
    })
}

/// What the relock flashes in Flash mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelockPlan {
    /// The parts, in order.
    pub parts: Vec<PayloadPart>,
    /// Whether `UEFI_BS_NV` is cleared. The original then lets the flash
    /// end without clearing the flashing status.
    pub nv_cleared: bool,
    /// Whether a second, empty flash is needed to clear the flashing status
    /// that the restored `UEFI_BS_NV` may hold (Spec B only).
    pub second_flash: bool,
}

fn index_of(gpt: &Gpt, name: &str) -> Option<usize> {
    gpt.partitions
        .iter()
        .position(|partition| partition.name.eq_ignore_ascii_case(name))
}

/// The flash part of `LumiaRelockUEFI`, from `gpt_chunk`, the chunk with
/// the partition table that the original reads in Flash mode, and the
/// findings of [`relock_mass_storage`] (default ones when that part was
/// skipped).
///
/// 1. The undo payload ([`undo_efiesp_flash_payload`]) when the findings
///    ask for it, or when the table has `BACKUP_BS_NV` but not
///    `IS_UNLOCKED_SBL3`.
/// 2. The partition table without `IS_UNLOCKED`, with `BACKUP_EFIESP` back
///    in the place of `EFIESP` and `BACKUP_BS_NV` in the place of
///    `UEFI_BS_NV`, when one of these changes applies.
/// 3. The second half of EFIESP at its start, when it was found.
/// 4. Zeros over the first 0x40000 bytes of `UEFI_BS_NV`, when there was no
///    `BACKUP_BS_NV` and Secure Boot is off.
///
/// [`undo_efiesp_flash_payload`]: crate::undo_efiesp_flash_payload
pub fn relock_flash_parts(
    gpt_chunk: Vec<u8>,
    profile: &EfiespProfile,
    spec_b: bool,
    findings: &RelockFindings,
    secure_boot_enabled: bool,
) -> Result<RelockPlan> {
    let mut gpt = Gpt::parse(gpt_chunk)?;
    let mut changed = false;
    let mut undo_padding = findings.undo_efiesp_padding;
    if gpt.partition("IS_UNLOCKED_SBL3").is_none() && gpt.partition("BACKUP_BS_NV").is_some() {
        undo_padding = true;
    }

    let mut parts = if undo_padding {
        crate::undo_efiesp_flash_payload(&gpt, profile, spec_b)?
    } else {
        Vec::new()
    };

    if let Some(index) = index_of(&gpt, "IS_UNLOCKED") {
        gpt.partitions.remove(index);
        changed = true;
    }

    if let Some(backup) = index_of(&gpt, "BACKUP_EFIESP") {
        let current = index_of(&gpt, "EFIESP").ok_or(Error::PartitionNotFound("EFIESP"))?;
        let original = gpt.partitions[current].clone();
        let partition = &mut gpt.partitions[backup];
        "EFIESP".clone_into(&mut partition.name);
        partition.set_last_sector(original.last_sector());
        partition.partition_guid = original.partition_guid;
        partition.partition_type_guid = original.partition_type_guid;
        gpt.partitions.remove(current);
        changed = true;
    }

    let nv_backup = index_of(&gpt, "BACKUP_BS_NV");
    if let Some(backup) = nv_backup {
        let current = index_of(&gpt, "UEFI_BS_NV").ok_or(Error::PartitionNotFound("UEFI_BS_NV"))?;
        let original = gpt.partitions[current].clone();
        let partition = &mut gpt.partitions[backup];
        "UEFI_BS_NV".clone_into(&mut partition.name);
        partition.partition_guid = original.partition_guid;
        partition.partition_type_guid = original.partition_type_guid;
        gpt.partitions.remove(current);
        changed = true;
    }

    if changed {
        gpt.rebuild()?;
        parts.push(PayloadPart::new(0, gpt.buffer().to_vec()));
    }

    if let Some(backup) = &findings.efiesp_backup {
        let efiesp = gpt
            .partition("EFIESP")
            .ok_or(Error::PartitionNotFound("EFIESP"))?;
        parts.push(PayloadPart::new(
            efiesp.first_sector() as u32,
            backup.clone(),
        ));
    }

    let mut nv_cleared = false;
    if nv_backup.is_none() && !secure_boot_enabled {
        let nv = gpt
            .partition("UEFI_BS_NV")
            .ok_or(Error::PartitionNotFound("UEFI_BS_NV"))?;
        parts.push(PayloadPart::new(nv.first_sector() as u32, vec![0; 0x40000]));
        nv_cleared = true;
    }

    Ok(RelockPlan {
        parts,
        nv_cleared,
        second_flash: nv_backup.is_some() && spec_b,
    })
}

/// A source of new partition GUIDs, for [`unlock_old_method_mass_storage`].
/// [`random_guid`] is the one of the original.
pub type GuidSource<'a> = &'a mut dyn FnMut() -> Guid;

/// A random GUID of version 4, as `Guid.NewGuid()` makes one.
///
/// # Panics
///
/// When the operating system has no source of random numbers.
pub fn random_guid() -> Guid {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the operating system has no source of randomness");
    Guid::from_random_bytes(bytes)
}

/// The layout of EFIESP before the unlock: the partition table that
/// `LumiaUnlockUEFI` read in Flash mode, before it made `BACKUP_EFIESP`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OriginalEfiesp {
    /// Size of EFIESP in sectors, cast to 32 bits as in the original.
    pub size_in_sectors: u32,
    /// Last sector of EFIESP, cast to 32 bits as in the original.
    pub last_sector: u32,
}

impl OriginalEfiesp {
    /// Takes the values from a partition table.
    pub fn from_gpt(gpt: &Gpt) -> Result<Self> {
        let efiesp = gpt
            .partition("EFIESP")
            .ok_or(Error::PartitionNotFound("EFIESP"))?;
        Ok(OriginalEfiesp {
            size_in_sectors: efiesp.size_in_sectors() as u32,
            last_sector: efiesp.last_sector() as u32,
        })
    }
}

/// EFIESP as the older way of the unlock leaves it between its two flashes:
/// the space of the original partition in two halves, `BACKUP_EFIESP` and
/// `EFIESP`. A phone stays like that only when the unlock stopped there.
///
/// The original does not know this state. On a second run it reads the half
/// that is called `EFIESP` as the original partition, and takes the phone
/// for one that was unlocked before because it has `BACKUP_EFIESP`. After a
/// first unlock that stopped, the backup then goes a quarter of the space
/// too far: over the second half of the new EFIESP and on over what follows
/// the space (MainOS on a Lumia 640, where this was found). Here the space
/// and the way to go on are taken from the two halves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EfiespSplit {
    /// The partition before the split.
    pub original: OriginalEfiesp,
    /// True when `BACKUP_EFIESP` is the first half, as the unlock of a phone
    /// that was not unlocked before makes it; false when `EFIESP` is, as
    /// the unlock of an unlocked phone makes it.
    pub backup_first: bool,
}

impl EfiespSplit {
    /// Looks for the split in a partition table. `None` when the table has
    /// no `BACKUP_EFIESP`.
    ///
    /// # Errors
    ///
    /// [`Error::EfiespSplit`] when `BACKUP_EFIESP` and `EFIESP` are not two
    /// halves of the same size that touch: nothing can be told about the
    /// original partition then, and nothing should be written.
    pub fn of(gpt: &Gpt) -> Result<Option<Self>> {
        let Some(backup) = gpt.partition("BACKUP_EFIESP") else {
            return Ok(None);
        };
        let efiesp = gpt
            .partition("EFIESP")
            .ok_or(Error::PartitionNotFound("EFIESP"))?;
        let backup_first = backup.first_sector() < efiesp.first_sector();
        let (first, second) = if backup_first {
            (backup, efiesp)
        } else {
            (efiesp, backup)
        };
        let halves = first.last_sector().checked_add(1) == Some(second.first_sector())
            && first.size_in_sectors() == second.size_in_sectors();
        let size = first.size_in_sectors().saturating_mul(2);
        let (Ok(size_in_sectors), Ok(last_sector), true) = (
            u32::try_from(size),
            u32::try_from(second.last_sector()),
            halves,
        ) else {
            return Err(Error::EfiespSplit(format!(
                "BACKUP_EFIESP has the sectors 0x{:08X} to 0x{:08X}, EFIESP 0x{:08X} to 0x{:08X}",
                backup.first_sector(),
                backup.last_sector(),
                efiesp.first_sector(),
                efiesp.last_sector()
            )));
        };
        Ok(Some(EfiespSplit {
            original: OriginalEfiesp {
                size_in_sectors,
                last_sector,
            },
            backup_first,
        }))
    }

    /// Whether the rest of the unlock goes the way of a phone that was
    /// unlocked before (`ReUnlockDevice`): that is the way that leaves
    /// `EFIESP` in the first half.
    pub fn re_unlock(&self) -> bool {
        !self.backup_first
    }
}

/// The text that the original shows while the unlock flashes its parts.
fn unlock_progress_text(part: u8) -> String {
    format!("Flashing unlocked bootloader (part {part})...")
}

/// The Mass Storage part of the old way of the unlock (`ShouldApplyOldEFIESPMethod`),
/// where EFIESP was split into `BACKUP_EFIESP` and `EFIESP` in Flash mode.
///
/// 1. MainOS must not be encrypted; that is [`Error::BitLocker`], and the
///    original then flashes the phone back to how it was (the relock with
///    its Mass Storage part skipped).
/// 2. `BACKUP_EFIESP` is read into a buffer of `unlocked_efiesp_len` bytes
///    and unlocked with [`patch_efiesp`]. When that fails, the EFIESP of the
///    profile is used instead, as the original does.
/// 3. `SecureBootHack-MainOS` is applied to MainOS; that it matches no
///    version is not an error.
///
/// The returned parts are for Flash mode, after the phone was restarted
/// (which the user does by holding the power button): the partition table
/// with `EFIESP` over the whole original space and `IS_UNLOCKED` added, the
/// unlocked backup at the start of the space and the backup itself in its
/// second half.
///
/// When the backup could not be unlocked, the EFIESP of the profile is used
/// for both. The original writes all of it as the third part, which is twice
/// as long as half the space and runs over what follows EFIESP; here the
/// third part is cut to the half it belongs in.
///
/// No part leaves the space of the original partition: a part that would is
/// [`Error::OutsideEfiesp`], and nothing is returned to flash. `original`
/// and `re_unlock` have to fit the table of the phone (see [`EfiespSplit`]
/// for a phone whose unlock stopped half way).
#[allow(clippy::too_many_arguments)]
pub fn unlock_old_method_mass_storage<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    access: &VolumeAccess,
    engine: &PatchEngine,
    donor: &Donor<'_>,
    profile: &EfiespProfile,
    unlocked_efiesp_len: usize,
    original: OriginalEfiesp,
    re_unlock: bool,
    spec_b: bool,
    new_guid: GuidSource<'_>,
) -> Result<Vec<PayloadPart>> {
    if is_encrypted(storage, access)? {
        return Err(Error::BitLocker);
    }

    let mut gpt = Gpt::parse(storage.read_sectors(0, 0x100)?)?;
    let backup_index =
        index_of(&gpt, "BACKUP_EFIESP").ok_or(Error::PartitionNotFound("BACKUP_EFIESP"))?;
    let backup = &gpt.partitions[backup_index];
    let mut backup_efiesp =
        storage.read_sectors(backup.first_sector(), backup.size_in_sectors())?;

    let copy_into = |source: &[u8], len: usize| -> Result<Vec<u8>> {
        let mut buffer = vec![0u8; unlocked_efiesp_len];
        let target = buffer.get_mut(..len).ok_or_else(|| {
            Error::DoesNotFit(format!(
                "{len} bytes of EFIESP do not fit into {unlocked_efiesp_len}"
            ))
        })?;
        let source = source
            .get(..len)
            .ok_or_else(|| Error::DoesNotFit(format!("EFIESP has fewer than {len} bytes")))?;
        target.copy_from_slice(source);
        Ok(buffer)
    };

    let mut unlocked_backup = copy_into(&backup_efiesp, backup_efiesp.len())?;
    if patch_efiesp(engine, &mut unlocked_backup, donor, spec_b).is_err() {
        // "It seems that the backed up EFIESP partition is invalid. Using
        // the FFU partition as a failsafe."
        backup_efiesp = profile.efiesp.clone();
        unlocked_backup = copy_into(&backup_efiesp, unlocked_efiesp_len)?;
        patch_efiesp(engine, &mut unlocked_backup, donor, spec_b)?;
        // The backup has the second half of the space, no more.
        backup_efiesp.truncate((original.size_in_sectors / 2) as usize * 0x200);
    }

    // "Don't care about result here. Some phones do not need this."
    with_main_os(storage, access, |target| {
        engine.patch(target, SECURE_BOOT_HACK_MAIN_OS)?;
        Ok(())
    })?;

    let original_first_sector = if !re_unlock {
        let current = index_of(&gpt, "EFIESP").ok_or(Error::PartitionNotFound("EFIESP"))?;
        let efiesp = gpt.partitions[current].clone();
        let partition = &mut gpt.partitions[backup_index];
        let first_sector = partition.first_sector() as u32;
        "EFIESP".clone_into(&mut partition.name);
        partition.set_last_sector(u64::from(original.last_sector));
        partition.partition_guid = efiesp.partition_guid;
        partition.partition_type_guid = efiesp.partition_type_guid;
        gpt.partitions.remove(current);
        first_sector
    } else {
        let current = index_of(&gpt, "EFIESP").ok_or(Error::PartitionNotFound("EFIESP"))?;
        let partition = &mut gpt.partitions[current];
        let first_sector = partition.first_sector() as u32;
        partition.set_last_sector(u64::from(original.last_sector));
        gpt.partitions.remove(backup_index);
        first_sector
    };

    if index_of(&gpt, "IS_UNLOCKED").is_none() {
        let mut flag = Partition::with_sectors("IS_UNLOCKED", 0x40, 0x40);
        flag.partition_guid = new_guid();
        flag.partition_type_guid = new_guid();
        gpt.partitions.push(flag);
    }
    gpt.rebuild()?;

    // Both halves stay in the space of the original partition. With values
    // that do not fit the table (the original has them after an unlock that
    // stopped half way) the backup would go over what follows the space.
    let backup_first_sector = original_first_sector.wrapping_add(original.size_in_sectors / 2);
    let space_end = u64::from(original.last_sector) + 1;
    let space_first = space_end.saturating_sub(u64::from(original.size_in_sectors));
    for (start, data) in [
        (original_first_sector, &unlocked_backup),
        (backup_first_sector, &backup_efiesp),
    ] {
        let sectors = (data.len() as u64).div_ceil(0x200);
        if u64::from(start) < space_first || u64::from(start) + sectors > space_end {
            return Err(Error::OutsideEfiesp {
                start,
                sectors,
                first: space_first as u32,
                last: original.last_sector,
            });
        }
    }

    let text = Some(unlock_progress_text(2));
    Ok(vec![
        PayloadPart {
            start_sector: 0,
            data: gpt.into_buffer(),
            progress_text: text.clone(),
        },
        PayloadPart {
            start_sector: original_first_sector,
            data: unlocked_backup,
            progress_text: text.clone(),
        },
        PayloadPart {
            start_sector: backup_first_sector,
            data: backup_efiesp,
            progress_text: text,
        },
    ])
}

/// The Mass Storage part of the current way of the unlock.
///
/// 1. MainOS must not be encrypted ([`Error::BitLocker`], see
///    [`unlock_old_method_mass_storage`]).
/// 2. The first [`first_efiesp_sector_count`] sectors of EFIESP are read
///    into a buffer of the size of the partition, their number of reserved
///    sectors is set back to that of the profile, and the buffer is
///    unlocked with [`patch_efiesp`].
/// 3. `SecureBootHack-MainOS` is applied to MainOS; that it matches no
///    version is not an error.
///
/// The returned parts are [`efiesp_flash_payload`] of the unlocked buffer,
/// for Flash mode after the phone was restarted.
pub fn unlock_mass_storage<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    access: &VolumeAccess,
    engine: &PatchEngine,
    donor: &Donor<'_>,
    profile: &EfiespProfile,
    spec_b: bool,
) -> Result<Vec<PayloadPart>> {
    if is_encrypted(storage, access)? {
        return Err(Error::BitLocker);
    }

    let gpt = Gpt::parse(storage.read_sectors(0, 0x100)?)?;
    let efiesp = gpt
        .partition("EFIESP")
        .ok_or(Error::PartitionNotFound("EFIESP"))?;
    let count = first_efiesp_sector_count(&gpt, profile, spec_b)?;
    let allocation = storage.read_sectors(efiesp.first_sector(), u64::from(count))?;

    let len = usize::try_from(efiesp.size_in_sectors().saturating_mul(0x200))
        .map_err(|_| Error::DoesNotFit("EFIESP does not fit into memory".into()))?;
    let mut unlocked = vec![0u8; len];
    unlocked
        .get_mut(..allocation.len())
        .ok_or_else(|| {
            Error::DoesNotFit(format!(
                "{count} sectors do not fit into EFIESP of {len} bytes"
            ))
        })?
        .copy_from_slice(&allocation);
    let reserved = profile.reserved_sectors()?.to_le_bytes();
    unlocked
        .get_mut(0x0E..0x10)
        .ok_or_else(|| Error::DoesNotFit("EFIESP has no boot sector".into()))?
        .copy_from_slice(&reserved);

    patch_efiesp(engine, &mut unlocked, donor, spec_b)?;

    with_main_os(storage, access, |target| {
        engine.patch(target, SECURE_BOOT_HACK_MAIN_OS)?;
        Ok(())
    })?;

    let text = unlock_progress_text(if spec_b { 2 } else { 3 });
    let mut parts = efiesp_flash_payload(&unlocked, &gpt, profile, spec_b)?;
    for part in &mut parts {
        part.progress_text = Some(text.clone());
    }
    Ok(parts)
}

/// What [`rewrite_partitions_from_folder`] did with one file.
#[derive(Debug)]
pub struct RewriteStep {
    /// The file.
    pub path: PathBuf,
    /// The partition, from the name of the file.
    pub partition: String,
    /// Whether it was written.
    pub outcome: Result<()>,
}

/// The partition name for an image file of
/// `rewritepartitionsfrommassstorage`: the file name with every `.img`
/// removed, as the original does with `Replace(".img", "")`.
pub fn partition_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().replace(".img", ""))
        .unwrap_or_default()
}

/// The command `rewritepartitionsfrommassstorage` (`TestCode.RewriteParts`):
/// every file of `folder` is written to the start of the partition that
/// [`partition_name_of`] names.
///
/// The files are taken in the order of their names; the original takes the
/// order of the file system. A file that cannot be written is recorded and
/// the next one is taken. Partition names are compared without regard to
/// case; the original compares exactly. A file whose length is not a whole
/// number of sectors is not written; the original writes its whole sectors.
pub fn rewrite_partitions_from_folder<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    folder: &Path,
    progress: &mut dyn FnMut(&str, Progress),
) -> Result<Vec<RewriteStep>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).map_err(|error| Error::file(folder, error))? {
        let entry = entry.map_err(|error| Error::file(folder, error))?;
        let is_file = entry
            .file_type()
            .map_err(|error| Error::file(entry.path(), error))?
            .is_file();
        if is_file {
            files.push(entry.path());
        }
    }
    files.sort();

    let mut steps = Vec::new();
    for path in files {
        let partition = partition_name_of(&path);
        let outcome = storage
            .restore_partition_from_file(&path, &partition, &mut |done| progress(&partition, done))
            .map_err(Error::from);
        steps.push(RewriteStep {
            path,
            partition,
            outcome,
        });
    }
    Ok(steps)
}

/// The command `restoregptusingmassstorage` (`TestCode.RewriteGPT`): writes
/// a file to the disk from sector 1 on, without any check of its content.
///
/// The file has to be a whole number of sectors; the original writes its
/// whole sectors and drops the rest.
pub fn restore_gpt_from_file<D: SectorDisk>(
    storage: &mut MassStorage<D>,
    path: &Path,
    progress: &mut dyn FnMut(Progress),
) -> Result<()> {
    Ok(storage.write_sectors_from_file(1, path, progress)?)
}

#[cfg(test)]
mod tests {
    use wpi_patch::{FileDigest, Patch, PatchDefinition, TargetFile, TargetVersion};

    use super::*;

    #[test]
    fn only_a_missing_file_is_no_failed_restore() {
        let missing = wpi_patch::Error::FileNotFound("SecRuntime.dll".into());
        let step = restore_step(ROOT_ACCESS_MAIN_OS, Err(missing.into())).unwrap();
        assert!(step.outcome.is_err());
        assert!(restore_step(ROOT_ACCESS_MAIN_OS, Ok(None)).is_ok());
        let unreadable = wpi_patch::Error::Io {
            path: "winload.efi".into(),
            source: std::io::ErrorKind::Other.into(),
        };
        assert!(restore_step(SECURE_BOOT_HACK_MAIN_OS, Err(unreadable.into())).is_err());
    }

    #[test]
    fn partition_names_drop_every_img() {
        assert_eq!(partition_name_of(Path::new("dir/DPP.img")), "DPP");
        assert_eq!(partition_name_of(Path::new("A.img.img")), "A");
        assert_eq!(partition_name_of(Path::new("MainOS.bin")), "MainOS.bin");
        assert_eq!(partition_name_of(Path::new("UEFI.IMG")), "UEFI.IMG");
    }

    /// A definition that turns the content of `path`, its own name, to upper case.
    fn definition(name: &str, path: &str) -> PatchDefinition {
        let patched = name.to_uppercase();
        PatchDefinition {
            name: name.to_owned(),
            target_versions: vec![TargetVersion {
                description: "1".to_owned(),
                target_files: vec![TargetFile {
                    path: path.to_owned(),
                    hash_original: FileDigest::of(name.as_bytes()).sha1.to_vec(),
                    hash_patched: FileDigest::of(patched.as_bytes()).sha1.to_vec(),
                    patches: vec![Patch {
                        address: 0,
                        original_bytes: name.as_bytes().to_vec(),
                        patched_bytes: patched.into_bytes(),
                    }],
                    obsolete: Vec::new(),
                }],
            }],
        }
    }

    #[test]
    fn root_access_on_images_takes_the_first_boot_patch() {
        let names = [
            SECURE_BOOT_HACK_V1_EFIESP,
            SECURE_BOOT_HACK_V2_EFIESP,
            ROOT_ACCESS_MAIN_OS,
            SECURE_BOOT_HACK_MAIN_OS,
        ];
        let engine = PatchEngine::new(names.map(|name| definition(name, name)).to_vec());
        // Neither folder has a BCD store: an edit of it would fail.
        let folder = tempfile::tempdir().unwrap();
        for name in names {
            fs::write(folder.path().join(name), name).unwrap();
        }
        let mut efiesp = DirVolume::new(folder.path());
        let mut main_os = DirTarget::new(folder.path());

        let report =
            enable_root_access_on_images(&engine, &mut efiesp, Some(&mut main_os)).unwrap();
        assert!(report.changed());
        assert_eq!(
            report
                .main_os
                .iter()
                .map(|(name, _)| *name)
                .collect::<Vec<_>>(),
            [ROOT_ACCESS_MAIN_OS, SECURE_BOOT_HACK_MAIN_OS]
        );
        for name in names {
            let expected = if name == SECURE_BOOT_HACK_V2_EFIESP {
                name.to_owned()
            } else {
                name.to_uppercase()
            };
            let content = fs::read_to_string(folder.path().join(name)).unwrap();
            assert_eq!(content, expected);
        }

        let again = enable_root_access_on_images(&engine, &mut efiesp, None).unwrap();
        assert!(!again.changed());
        assert!(again.main_os.is_empty());
    }
}
