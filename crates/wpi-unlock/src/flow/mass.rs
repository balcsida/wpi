//! The changes of the phone in mass storage mode that follow an unlock:
//! `LumiaV2FixBoot`, the root access of `LumiaUnlockRootViewModel`, and the
//! commands `fixbootafterunlockingbootloader` and `enablerootaccess` of
//! `CommandLine.cs` with `LumiaV2SwitchToMassStorageMode`.
//!
//! Each leaves the phone in mass storage mode, as the original does, and
//! each refuses to start when this program may not open the disk of the
//! phone ([`wpi_storage::DiskOpener::check_raw_access`]): the switch to
//! mass storage mode writes to the phone already.

use wpi_core::{Bus, Mode, Phone, Session};
use wpi_imagepatch::VolumeAccess;
use wpi_storage::DiskOpener;

use super::{Done, Run};
use crate::error::{Error, Result};
use crate::hooks::SwitchHooks;
use crate::host::Activity;

const LEFT_IN_MASS_STORAGE: &str = "The phone is left in Mass Storage mode. Press and hold the power-button of the phone for at least 10 seconds to reset the phone.";

/// `LumiaV2SwitchToMassStorageMode`: a phone in mass storage mode stays
/// there; any other goes through flash mode to mass storage mode.
pub fn switch_to_mass_storage<B: Bus>(
    hooks: &mut SwitchHooks<'_>,
    session: &mut Session<B>,
    phone: Phone<B::Link>,
) -> Result<Done<B::Link>> {
    let mut run = Run::new(hooks, session, phone);
    to_mass_storage(&mut run)?;
    Ok(run.finish("Phone is in Mass Storage Mode", None))
}

fn to_mass_storage<B: Bus>(run: &mut Run<'_, '_, '_, B>) -> Result<()> {
    if run.mode() == Some(Mode::MassStorage) {
        run.log("Phone is already in Mass Storage Mode");
        return Ok(());
    }
    run.switch_to(Mode::Flash)?;
    run.switch_to(Mode::MassStorage)?;
    if run.mode() != Some(Mode::MassStorage) {
        return Err(Error::failed("Failed to switch to Mass Storage Mode", None));
    }
    Ok(())
}

fn left_in_mass_storage<B: Bus>(run: &mut Run<'_, '_, '_, B>) {
    run.log("The phone is left in Mass Storage mode");
    run.log(
        "Press and hold the power-button of the phone for at least 10 seconds to reset the phone",
    );
}

/// `LumiaV2FixBoot` and `fixbootafterunlockingbootloader`: applies
/// `SecureBootHack-MainOS` to MainOS after an unlock. A version of MainOS
/// that the patch does not know is the failure "Patch failed".
pub fn fix_boot<B: Bus, O: DiskOpener>(
    hooks: &mut SwitchHooks<'_>,
    session: &mut Session<B>,
    phone: Phone<B::Link>,
    opener: &O,
    volumes: &VolumeAccess,
) -> Result<Done<B::Link>> {
    let mut run = Run::new(hooks, session, phone);
    run.log("Command: Fix boot after unlocking bootloader");
    run.require_disk_access(opener)?;
    to_mass_storage(&mut run)?;
    run.status(Activity::Patching, "Applying patches...", None);
    {
        let mut storage = run.open_disk(opener, volumes)?;
        let engine = wpi_imagepatch::default_engine()?;
        wpi_imagepatch::fix_boot(&mut storage, volumes, &engine)?;
    }
    run.log("Fixed bootloader");
    left_in_mass_storage(&mut run);
    Ok(run.finish("Fixed bootloader!", Some(LEFT_IN_MASS_STORAGE)))
}

/// `enablerootaccess` of the command line: `SecureBootHack-V2-EFIESP` on
/// EFIESP, then `SecureBootHack-MainOS` and `RootAccess-MainOS` on MainOS.
pub fn enable_root_access_command<B: Bus, O: DiskOpener>(
    hooks: &mut SwitchHooks<'_>,
    session: &mut Session<B>,
    phone: Phone<B::Link>,
    opener: &O,
    volumes: &VolumeAccess,
) -> Result<Done<B::Link>> {
    let mut run = Run::new(hooks, session, phone);
    run.log("Command: Enable root access on the phone");
    run.require_disk_access(opener)?;
    to_mass_storage(&mut run)?;
    {
        let mut storage = run.open_disk(opener, volumes)?;
        let engine = wpi_imagepatch::default_engine()?;
        wpi_imagepatch::command_enable_root_access(&mut storage, volumes, &engine)?;
    }
    run.log("Root Access enabled!");
    left_in_mass_storage(&mut run);
    Ok(run.finish("Root Access enabled!", Some(LEFT_IN_MASS_STORAGE)))
}

/// What the root access of the view model shows before each volume.
fn root_access_statuses<B: Bus, D: wpi_storage::SectorDisk>(
    run: &mut Run<'_, '_, '_, B>,
    storage: &mut wpi_storage::MassStorage<D>,
    verb: &str,
) -> Result<()> {
    let new_bootloader = wpi_imagepatch::has_new_bootloader(storage)?;
    let v11 = wpi_imagepatch::has_v11_patches(storage)?;
    if !new_bootloader && !v11 {
        run.status(
            Activity::Patching,
            &format!("{verb} Root Access on EFIESP..."),
            None,
        );
    }
    run.status(
        Activity::Patching,
        &format!("{verb} Root Access on MainOS..."),
        None,
    );
    Ok(())
}

/// `DoUnlockPhone` of `LumiaUnlockRootViewModel`: `SecureBootHack-V1-EFIESP`
/// on EFIESP of a phone with the older boot loader and without the V1.1
/// patches, then `RootAccess-MainOS` and `SecureBootHack-MainOS` on MainOS.
pub fn enable_root_access<B: Bus, O: DiskOpener>(
    hooks: &mut SwitchHooks<'_>,
    session: &mut Session<B>,
    phone: Phone<B::Link>,
    opener: &O,
    volumes: &VolumeAccess,
) -> Result<Done<B::Link>> {
    let mut run = Run::new(hooks, session, phone);
    run.require_disk_access(opener)?;
    run.switch_to(Mode::MassStorage)?;
    {
        let mut storage = run.open_disk(opener, volumes)?;
        root_access_statuses(&mut run, &mut storage, "Enable")?;
        let engine = wpi_imagepatch::default_engine()?;
        wpi_imagepatch::enable_root_access(&mut storage, volumes, &engine)?;
    }
    Ok(run.finish("Root Access successfully enabled!", None))
}

/// The undo of [`enable_root_access`]: the patched files of the same
/// definitions are put back.
pub fn disable_root_access<B: Bus, O: DiskOpener>(
    hooks: &mut SwitchHooks<'_>,
    session: &mut Session<B>,
    phone: Phone<B::Link>,
    opener: &O,
    volumes: &VolumeAccess,
) -> Result<Done<B::Link>> {
    let mut run = Run::new(hooks, session, phone);
    run.require_disk_access(opener)?;
    run.switch_to(Mode::MassStorage)?;
    {
        let mut storage = run.open_disk(opener, volumes)?;
        root_access_statuses(&mut run, &mut storage, "Disable")?;
        let engine = wpi_imagepatch::default_engine()?;
        let steps = wpi_imagepatch::disable_root_access(&mut storage, volumes, &engine)?;
        // The original shows success whatever its restores did. Here a
        // restore that failed, or that knew no version of the files, is told.
        let mut failed = false;
        for step in &steps {
            let problem = match &step.outcome {
                Ok(Some(_)) => continue,
                Ok(None) => "no known version of the files was found".to_owned(),
                Err(error) => error.to_string(),
            };
            failed = true;
            run.log(&format!("{} was not restored: {problem}", step.definition));
        }
        if failed {
            return Err(Error::failed(
                "Root Access could not be disabled.",
                Some("Not every patched file was put back, see the log."),
            ));
        }
    }
    Ok(run.finish("Root Access successfully disabled!", None))
}
