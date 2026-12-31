//! `LumiaRelockUEFI` and its wrapper `LumiaV2RelockUEFI`: puts the boot
//! loader of a phone that this tool unlocked back the way it was.

use std::path::Path;

use wpi_core::{Bus, Mode, Phone, Session};
use wpi_ffu::{Ffu as FfuImage, FileSource};

type Ffu = FfuImage<FileSource>;
use wpi_gpt::Gpt;
use wpi_imagepatch::{EfiespProfile, PayloadPart, RelockFindings, VolumeAccess};
use wpi_storage::DiskOpener;

use super::{Done, Run, interface_name};
use crate::FlashPart;
use crate::error::{Error, Result};
use crate::flash::CustomFlash;
use crate::hooks::SwitchHooks;
use crate::host::Activity;

/// The chunk with the partition table that the relock reads and writes back.
const GPT_CHUNK_SIZE: u32 = 0x20000;
const FAILED: &str = "Failed to relock phone";
const SKIPPED: &str = "The boot loader was put back, but the phone did not get to mass storage mode, so files that the unlock patched may still be there. If Windows does not start, relock the phone again or flash a stock ROM.";
const FLASHING: &str = "Flashing...";
const FLASHING_DETAIL: &str = "The phone may reboot a couple of times. Just wait for it.";

/// What the relock needs.
#[derive(Debug, Clone)]
pub struct RelockUefi<'a> {
    /// An FFU image for the phone (the profile FFU): the custom flash
    /// borrows its headers, and the original EFIESP is taken from it.
    pub profile_ffu: &'a Path,
    /// Restart the phone before the custom flash (`DoResetFirst`); the
    /// original always does.
    pub do_reset_first: bool,
    /// How the volumes of the phone are reached in mass storage mode.
    pub volumes: VolumeAccess,
}

/// `LumiaRelockUEFI`: restores the files that the unlock patched (in mass
/// storage mode, for Bootloader Spec B and for engineering Spec A phones),
/// then writes back the partition table without the unlock, the original
/// start of EFIESP and the NV variables, with the custom flash.
///
/// The phone must be in flash mode. It ends restarting, in the boot manager
/// or in flash mode.
///
/// The original logs a failure in mass storage mode, does the rest without
/// it ("Skipping Mass Storage mode") and says that the phone is relocked.
/// Here only a phone that is half unlocked and does not get to that mode is
/// flashed without it, and that ends with an error too. Any other failure
/// there ends the relock before the flash.
pub fn relock_uefi<B: Bus, O: DiskOpener>(
    hooks: &mut SwitchHooks<'_>,
    session: &mut Session<B>,
    phone: Phone<B::Link>,
    opener: &O,
    args: &RelockUefi<'_>,
) -> Result<Done<B::Link>> {
    let mut run = Run::new(hooks, session, phone);
    relock(&mut run, opener, args, false)?;
    Ok(run.finish("Phone is relocked", None))
}

/// `LumiaV2RelockUEFI`: [`relock_uefi`], then the phone is booted to
/// Windows.
pub fn relock_uefi_and_boot<B: Bus, O: DiskOpener>(
    hooks: &mut SwitchHooks<'_>,
    session: &mut Session<B>,
    phone: Phone<B::Link>,
    opener: &O,
    args: &RelockUefi<'_>,
) -> Result<Done<B::Link>> {
    let mut run = Run::new(hooks, session, phone);
    relock(&mut run, opener, args, false)?;
    run.finish_booted(
        true,
        None,
        "Bootloader restored successfully!",
        FAILED,
        "Your phone is half relocked. You may need to reflash a stock ROM",
    )
}

/// A part of `wpi-imagepatch` as the custom flash takes it.
pub(crate) fn flash_part(part: &PayloadPart) -> FlashPart<'_> {
    FlashPart {
        start_sector: part.start_sector,
        data: &part.data,
        progress_text: part.progress_text.as_deref(),
    }
}

/// The relock itself; `skip_mass_storage` is for a phone of which it is
/// known that nothing was changed on its volumes.
pub(crate) fn relock<B: Bus, O: DiskOpener>(
    run: &mut Run<'_, '_, '_, B>,
    opener: &O,
    args: &RelockUefi<'_>,
    skip_mass_storage: bool,
) -> Result<()> {
    run.log("Command: Relock phone");
    let limits = run.limits();
    if run.mode().is_none() {
        run.t
            .expect_arrival(limits.app_switch, crate::error::Wait::AppSwitch)?;
    }
    let info = run.t.flash()?.read_phone_info(true)?;
    let spec_b = info.flash_app_protocol_version_major >= 2;
    let chunk = run.flasher(false, |flasher, t| flasher.gpt_chunk(t, GPT_CHUNK_SIZE))?;
    let gpt = Gpt::parse(chunk.clone())?;
    let sbl3_unlocked = gpt.partition("IS_UNLOCKED_SBL3").is_some();
    // The patched files are put back in mass storage mode. Without the
    // rights to the disk that part would be skipped after the switch had
    // written to the phone, and the phone relocked with patched files.
    if !skip_mass_storage && (spec_b || sbl3_unlocked) {
        run.require_disk_access(opener)?;
    }

    if !spec_b {
        run.switch_to(Mode::Flash)?;
        run.wait_unless(&[Mode::Flash], limits.app_switch)?;
        if !run.in_mode(&[Mode::Flash]) {
            return Err(Error::failed(
                "Phone is in an unexpected mode.",
                Some(&format!(
                    "The phone should have been detected in flash mode. Instead it has been detected in {} mode.",
                    interface_name(run.mode())
                )),
            ));
        }
    }

    // The original opens the image where it needs it; a missing image
    // stops it there as well.
    let profile = EfiespProfile::from_ffu(&mut Ffu::open(args.profile_ffu)?)?;

    let mut findings = RelockFindings::default();
    let mut skipped = false;
    if !skip_mass_storage && (spec_b || sbl3_unlocked) {
        match restore_in_mass_storage(run, opener, &args.volumes, &gpt, &profile, spec_b) {
            Ok(found) => findings = found,
            // Without this part the phone would be relocked with patched
            // files, and here the user can do something about it.
            Err(error @ Error::Core(wpi_core::Error::OtherPhoneDisk)) => return Err(error),
            Err(error) => {
                run.log("An unexpected error happened");
                run.log(&error.to_string());
                // A phone that is half unlocked may not get there, and the
                // flash is what puts it back. Any other phone has patched
                // files, which do not start once the flash has turned Secure
                // Boot on again. IS_UNLOCKED is the last step of the unlock
                // of a Spec B phone; a Spec A phone has no such mark.
                let half_unlocked = spec_b && gpt.partition("IS_UNLOCKED").is_none();
                if !half_unlocked || run.mode() == Some(Mode::MassStorage) {
                    return Err(Error::failed(
                        FAILED,
                        Some(&format!(
                            "The files that the unlock patched could not be put back: {error}. The boot loader was not changed and is still unlocked. If the phone is in mass storage mode, hold its power button for about 10 seconds until it vibrates. Then relock it again."
                        )),
                    ));
                }
                run.log("Skipping Mass Storage mode");
                skipped = true;
            }
        }
        // Out here a restart that fails does not lose the findings. The
        // original waits for the user without a limit; here it is asked for
        // a second time.
        if run.mode() == Some(Mode::MassStorage)
            && let Err(error) = run.leave_mass_storage("relock")
        {
            run.log(&error.to_string());
        }
        if run.mode() == Some(Mode::MassStorage) {
            run.leave_mass_storage("relock")?;
        }
    }

    // The phone is in normal mode when the switch to mass storage failed.
    if run.mode() == Some(Mode::Normal) {
        run.switch_to(Mode::Flash)?;
    }
    if run.mode() == Some(Mode::BootManager) {
        run.boot_manager_to_flash()?;
    }
    run.expect_flash()?;
    run.status(Activity::Initializing, FLASHING, Some(FLASHING_DETAIL));

    let secure_boot = run
        .t
        .flash()?
        .read_phone_info(true)?
        .uefi_secure_boot_enabled;
    let plan = wpi_imagepatch::relock_flash_parts(chunk, &profile, spec_b, &findings, secure_boot)?;
    if gpt.partition("BACKUP_BS_NV").is_some() {
        run.log("BS Removed");
    }
    let parts: Vec<FlashPart<'_>> = plan.parts.iter().map(flash_part).collect();
    let job = CustomFlash {
        ffu: Some(args.profile_ffu.to_path_buf()),
        parts: Some(&parts),
        do_reset_first: args.do_reset_first,
        clear_flashing_status_at_end: !plan.nv_cleared,
        ..CustomFlash::default()
    };
    run.flasher(true, |flasher, t| flasher.flash_parts_on(t, &job))?;

    if plan.second_flash {
        // An NV backup was put back, which may hold the flashing flag. It
        // cannot be cleared at once, so another flash follows.
        run.status(Activity::Flashing, FLASHING, Some(FLASHING_DETAIL));
        // A phone that crashed at the end of the flash may already be in
        // the boot manager (Lumia 950); otherwise it is waited for.
        if !plan.nv_cleared || !run.in_mode(&[Mode::BootManager, Mode::Flash]) {
            run.t.wait_for_arrival(limits.app_switch)?;
        }
        if run.mode() == Some(Mode::BootManager) {
            run.boot_manager_to_flash()?;
            run.wait_unless(&[Mode::Flash], limits.app_switch)?;
        }
        if !run.in_mode(&[Mode::Flash]) {
            return Err(run.t.unexpected(Mode::Flash));
        }
        let job = CustomFlash {
            ffu: Some(args.profile_ffu.to_path_buf()),
            parts: None,
            do_reset_first: args.do_reset_first,
            clear_flashing_status_at_end: true,
            show_progress: false,
            ..CustomFlash::default()
        };
        run.flasher(true, |flasher, t| flasher.flash_parts_on(t, &job))?;
    }

    if skipped {
        return Err(Error::failed(FAILED, Some(SKIPPED)));
    }
    run.log("Phone is relocked");
    Ok(())
}

/// The part of the relock in mass storage mode: the patches and the BCD
/// change are undone (unless MainOS is encrypted), and EFIESP is looked
/// at for what the flash has to put back. The phone stays in that mode.
fn restore_in_mass_storage<B: Bus, O: DiskOpener>(
    run: &mut Run<'_, '_, '_, B>,
    opener: &O,
    volumes: &VolumeAccess,
    gpt: &Gpt,
    profile: &EfiespProfile,
    spec_b: bool,
) -> Result<RelockFindings> {
    if run.mode() != Some(Mode::MassStorage) {
        run.switch_to(Mode::MassStorage)?;
    }
    if run.mode() != Some(Mode::MassStorage) {
        return Err(Error::failed("Failed to switch to Mass Storage mode", None));
    }
    run.status(Activity::Patching, "Patching...", None);
    let findings = {
        let mut storage = run.open_disk(opener, volumes)?;
        let engine = wpi_imagepatch::default_engine()?;
        wpi_imagepatch::relock_mass_storage(&mut storage, volumes, &engine, gpt, profile, spec_b)?
    };
    if findings.restored.is_none() {
        run.log("The storage of the phone is encrypted. Patched files cannot be restored on it.");
    } else {
        run.log("Edit BCD");
    }
    Ok(findings)
}
