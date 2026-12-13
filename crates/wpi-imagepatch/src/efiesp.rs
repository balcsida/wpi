//! The boot loader unlock of an EFIESP volume, and the image commands of the
//! command line.

use std::io::Cursor;
use std::path::Path;

use wpi_ffu::Ffu;
use wpi_patch::{PatchEngine, PatchReport, PatchTarget};

use crate::volume::{BcdChange, FatVolume, FileVolume, open_fat_image, open_ntfs_image};
use crate::{
    EFIESP_DEFINITIONS, Error, MAIN_OS_DEFINITIONS, MOBILE_STARTUP_PATH, ROOT_ACCESS_MAIN_OS,
    Result, SECURE_BOOT_HACK_MAIN_OS, SECURE_BOOT_HACK_V2_EFIESP, unlock_definition,
};

const FAILED_BOOTLOADER: &str = "Failed to patch bootloader";
// The texts of the original, with its spelling.
const FAILED_BOOTLOADER_DETAIL: &str = "An error occured while patching Operating System files on the EFIESP partition provided. Make sure no boot files have been tampered with and you use the latest version of the tool. This error cannot be caused by an incorrect Operating System version as the tool automatically uses replacement if the version isn't supported, unless the replacement files have been tampered with or are not compatible.";
const FAILED_MAIN_OS: &str = "Failed to patch MainOS";
const FAILED_MAIN_OS_DETAIL: &str = "An error occured while patching Operating System files on the MainOS partition you provided. Make sure your phone runs a supported Operating System version.";
const FAILED_ROOT_ACCESS_DETAIL: &str = "An error occured while modifying Operating System files on the MainOS partition you provided for Root Access. Make sure your phone runs a supported Operating System version.";

/// Where a supported `mobilestartup.efi` comes from when the one of the
/// phone or image matches no version of the patch: the "donor FFU" of the
/// original.
#[derive(Debug, Clone, Copy)]
pub enum Donor<'a> {
    /// An FFU image file. Its EFIESP partition is read when it is needed.
    Ffu(&'a Path),
    /// The bytes of an EFIESP partition.
    Efiesp(&'a [u8]),
    /// The file `mobilestartup.efi` itself.
    MobileStartup(&'a [u8]),
}

impl Donor<'_> {
    /// Reads `Windows\System32\Boot\mobilestartup.efi` of the donor.
    pub fn mobile_startup(&self) -> Result<Vec<u8>> {
        match *self {
            Donor::Ffu(path) => {
                let efiesp = Ffu::open(path)?.get_partition("EFIESP")?;
                FatVolume::new(Cursor::new(efiesp)).read_file(MOBILE_STARTUP_PATH)
            }
            Donor::Efiesp(efiesp) => {
                // The FAT code wants storage that can be written; nothing is.
                FatVolume::new(Cursor::new(efiesp.to_vec())).read_file(MOBILE_STARTUP_PATH)
            }
            Donor::MobileStartup(content) => Ok(content.to_vec()),
        }
    }
}

/// What [`patch_efiesp`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EfiespUnlock {
    /// The definition that was applied.
    pub definition: &'static str,
    /// Whether `mobilestartup.efi` of the donor replaced the one of the volume.
    pub used_donor: bool,
    /// What the patch engine did.
    pub report: PatchReport,
    /// Whether the BCD store changed.
    pub bcd_changed: bool,
}

/// Unlocks the boot loader on an EFIESP volume: `LumiaPatchEFIESP`.
///
/// Applies `SecureBootHack-V2-EFIESP` for Spec B and
/// `SecureBootHack-V1.1-EFIESP` otherwise. When no version of it matches,
/// `mobilestartup.efi` of `donor` replaces the one of the volume and the
/// patch is tried again; that it matches no version then is an error. At the
/// end the BCD store gets `nointegritychecks` on the objects of
/// `mobilestartup.efi` and of the Windows loader.
///
/// An error of the patch engine stops it, and what was written before stays.
pub fn unlock_efiesp_volume(
    engine: &PatchEngine,
    volume: &mut dyn FileVolume,
    donor: &Donor<'_>,
    spec_b: bool,
) -> Result<EfiespUnlock> {
    let definition = unlock_definition(spec_b);
    let mut used_donor = false;
    let report = match volume.patch(engine, definition)? {
        Some(report) => report,
        None => {
            let mobile_startup = donor.mobile_startup()?;
            volume.replace_file(MOBILE_STARTUP_PATH, &mobile_startup)?;
            used_donor = true;
            volume.patch(engine, definition)?.ok_or(Error::Failed {
                message: FAILED_BOOTLOADER,
                sub_message: FAILED_BOOTLOADER_DETAIL,
            })?
        }
    };
    let bcd_changed = volume.edit_bcd(BcdChange::Unlock)?;
    Ok(EfiespUnlock {
        definition,
        used_donor,
        report,
        bcd_changed,
    })
}

/// [`unlock_efiesp_volume`] on the bytes of an EFIESP partition, which keep
/// their size: `LumiaPatchEFIESP` as the unlock flows call it.
pub fn patch_efiesp(
    engine: &PatchEngine,
    partition: &mut [u8],
    donor: &Donor<'_>,
    spec_b: bool,
) -> Result<EfiespUnlock> {
    unlock_efiesp_volume(
        engine,
        &mut FatVolume::new(Cursor::new(partition)),
        donor,
        spec_b,
    )
}

/// The image commands of the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageCommand {
    /// `unlockbootloaderonimage` and `unlockbootloaderonmountedimage`: the
    /// boot loader patch on EFIESP and `SecureBootHack-MainOS` on MainOS.
    UnlockBootloader,
    /// `enablerootaccessonimage` and `enablerootaccessonmountedimage`: the
    /// same and `RootAccess-MainOS`.
    EnableRootAccess,
}

/// What an image command did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageReport {
    /// Whether `mobilestartup.efi` of the donor was written.
    pub used_donor: bool,
    /// What `SecureBootHack-V2-EFIESP` did.
    pub efiesp: PatchReport,
    /// Whether the BCD store changed.
    pub bcd_changed: bool,
    /// What the MainOS definitions did, in order.
    pub main_os: Vec<(&'static str, PatchReport)>,
}

impl ImageReport {
    /// Returns whether anything was written.
    pub fn changed(&self) -> bool {
        self.used_donor
            || self.efiesp.changed()
            || self.bcd_changed
            || self.main_os.iter().any(|(_, report)| report.changed())
    }
}

/// Runs an image command on volumes: the statements of `CommandLine.cs`.
///
/// 1. With a donor, its `mobilestartup.efi` replaces the one of EFIESP,
///    always, before anything is checked.
/// 2. `SecureBootHack-V2-EFIESP`; that it matches no version is an error.
///    Unlike [`unlock_efiesp_volume`], the donor is not a fallback here.
/// 3. The BCD store gets `nointegritychecks`.
/// 4. With MainOS, `SecureBootHack-MainOS`, and for
///    [`ImageCommand::EnableRootAccess`] then `RootAccess-MainOS`; that one
///    of them matches no version is an error.
///
/// What was written before an error stays.
pub fn run_image_command(
    engine: &PatchEngine,
    command: ImageCommand,
    efiesp: &mut dyn FileVolume,
    main_os: Option<&mut dyn PatchTarget>,
    donor: Option<&Donor<'_>>,
) -> Result<ImageReport> {
    let used_donor = match donor {
        Some(donor) => {
            let mobile_startup = donor.mobile_startup()?;
            efiesp.replace_file(MOBILE_STARTUP_PATH, &mobile_startup)?;
            true
        }
        None => false,
    };

    let efiesp_report = efiesp
        .patch(engine, SECURE_BOOT_HACK_V2_EFIESP)?
        .ok_or(Error::Failed {
            message: FAILED_BOOTLOADER,
            sub_message: FAILED_BOOTLOADER_DETAIL,
        })?;
    let bcd_changed = efiesp.edit_bcd(BcdChange::Unlock)?;

    let mut main_os_reports = Vec::new();
    if let Some(main_os) = main_os {
        let mut steps = vec![(SECURE_BOOT_HACK_MAIN_OS, FAILED_MAIN_OS_DETAIL)];
        if command == ImageCommand::EnableRootAccess {
            steps.push((ROOT_ACCESS_MAIN_OS, FAILED_ROOT_ACCESS_DETAIL));
        }
        for (definition, detail) in steps {
            let report = engine.patch(main_os, definition)?.ok_or(Error::Failed {
                message: FAILED_MAIN_OS,
                sub_message: detail,
            })?;
            main_os_reports.push((definition, report));
        }
    }

    Ok(ImageReport {
        used_donor,
        efiesp: efiesp_report,
        bcd_changed,
        main_os: main_os_reports,
    })
}

/// `unlockbootloaderonimage` and `enablerootaccessonimage` on image files:
/// a FAT image of EFIESP and an NTFS image of MainOS, as the partitions of
/// an FFU image are. [`ImageCommand::EnableRootAccess`] needs MainOS.
///
/// The MainOS image has to have been shut down cleanly, which the original
/// does not check.
pub fn run_image_command_on_files(
    engine: &PatchEngine,
    command: ImageCommand,
    efiesp: &Path,
    main_os: Option<&Path>,
    donor: Option<&Donor<'_>>,
) -> Result<ImageReport> {
    let mut efiesp = open_fat_image(efiesp)?;
    // The original opens MainOS after EFIESP is done; an image that cannot
    // be opened is found before anything is written here.
    let mut main_os = main_os.map(open_ntfs_image).transpose()?;
    run_image_command(
        engine,
        command,
        &mut efiesp,
        main_os
            .as_mut()
            .map(|target| target as &mut dyn PatchTarget),
        donor,
    )
}

/// What [`relock_volumes`] did for each definition.
#[derive(Debug)]
pub struct RestoreStep {
    /// The definition.
    pub definition: &'static str,
    /// What `restore` returned. The original catches every error of
    /// `Restore`, writes it to its log and goes on; so does the relock here.
    pub outcome: Result<Option<PatchReport>>,
}

/// What [`relock_volumes`] did.
#[derive(Debug)]
pub struct RelockReport {
    /// The restores, in order.
    pub restores: Vec<RestoreStep>,
    /// Whether the BCD store changed; `None` without EFIESP.
    pub bcd_changed: Option<bool>,
}

/// Removes the patches and the BCD change of the unlock from EFIESP and
/// MainOS: the part of `LumiaRelockUEFI` that works on files.
///
/// Restores `SecureBootHack-V2-EFIESP`, `-V1.1-` and `-V1-` on EFIESP and
/// `SecureBootHack-MainOS` and `RootAccess-MainOS` on MainOS, then removes
/// `nointegritychecks` from the BCD store. A restore that fails is recorded
/// and the next one runs. An error of the BCD edit is returned; the original
/// then skips the rest of its Mass Storage part.
pub fn relock_volumes(
    engine: &PatchEngine,
    efiesp: Option<&mut dyn FileVolume>,
    main_os: Option<&mut dyn PatchTarget>,
) -> Result<RelockReport> {
    let mut restores = Vec::new();
    let mut efiesp = efiesp;
    if let Some(volume) = efiesp.as_deref_mut() {
        for definition in EFIESP_DEFINITIONS {
            restores.push(RestoreStep {
                definition,
                outcome: volume.restore(engine, definition),
            });
        }
    }
    if let Some(main_os) = main_os {
        for definition in MAIN_OS_DEFINITIONS {
            restores.push(RestoreStep {
                definition,
                outcome: engine.restore(main_os, definition).map_err(Error::from),
            });
        }
    }
    let bcd_changed = match efiesp {
        Some(volume) => Some(volume.edit_bcd(BcdChange::Relock)?),
        None => None,
    };
    Ok(RelockReport {
        restores,
        bcd_changed,
    })
}
