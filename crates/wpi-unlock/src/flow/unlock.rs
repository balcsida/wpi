//! `LumiaUnlockUEFI` and its wrapper `LumiaV2UnlockUEFI`: the UEFI Secure
//! Boot hack, which unlocks the boot loader of a phone with Bootloader
//! Spec B, or finishes the unlock of a Spec A phone.

use std::path::{Path, PathBuf};

use wpi_core::{Bus, Mode, Phone, Session};
use wpi_ffu::{Ffu as FfuImage, FileSource};

type Ffu = FfuImage<FileSource>;
use wpi_gpt::{Gpt, Partition};
use wpi_imagepatch::{
    Donor, EfiespProfile, EfiespSplit, OriginalEfiesp, PayloadPart, VolumeAccess,
};
use wpi_patch::PatchEngine;
use wpi_storage::DiskOpener;

use super::relock::{RelockUefi, flash_part, relock};
use super::{Done, Run, interface_name};
use crate::FlashPart;
use crate::error::{Error, Result};
use crate::flash::CustomFlash;
use crate::hooks::SwitchHooks;
use crate::host::Activity;
use crate::operations::{
    fresh_guid, nv_backup_layout, secure_boot_policy, secure_boot_policy_spec_a,
};

const ENCRYPTED: &str = "The storage of this phone is encrypted, so the changes for the unlock cannot be made. Turn off \"Device encryption\" in the settings of the phone, wait until the phone is done decrypting, and then unlock again.";
const NOT_RESTORED: &str =
    " The phone could not be put back as it was. Use \"Restore bootloader\" for that.";
const FAILED: &str = "Failed to unlock the bootloader";

/// What the unlock needs.
#[derive(Debug, Clone)]
pub struct UnlockUefi<'a> {
    /// An FFU image for the phone (the profile FFU). Its platform ID must
    /// start the one of a phone with a secure boot loader. The custom flash
    /// borrows its headers, and the unlocked EFIESP is made from its EFIESP.
    pub profile_ffu: &'a Path,
    /// The emergency programmer, for a phone that comes back in emergency
    /// download mode during the custom flash (`EDEPath`). `None`: the store
    /// picks one.
    pub programmer: Option<&'a Path>,
    /// An FFU image whose OS version the EFIESP patch supports, when the one
    /// of the profile FFU is not supported (the donor FFU,
    /// `SupportedFFUPath`).
    pub donor_ffu: Option<&'a Path>,
    /// The phone was unlocked before (`ReUnlockDevice`): the partition
    /// table has `IS_UNLOCKED` or `BACKUP_EFIESP`.
    pub re_unlock: bool,
    /// How the volumes of the phone are reached in mass storage mode.
    pub volumes: VolumeAccess,
}

/// `LumiaUnlockUEFI`: turns secure boot off through the NV variables,
/// writes an unlocked EFIESP next to the original one, patches MainOS in
/// mass storage mode and finishes the new partition layout.
///
/// The phone must be in flash mode. It ends in the boot manager or in flash
/// mode, or restarting. Before the first write the flow checks what the
/// later steps need: the rights to the disk of the phone, an FFU image of
/// the phone in the repository for the switch to mass storage mode, and the
/// fit of the unlocked EFIESP ([`Error::Preflight`]). When the phone does
/// not reach mass storage mode
/// after the first steps, they are rolled back and the unlock fails with
/// "Failed to unlock the bootloader"; so it does when MainOS is encrypted,
/// after the phone was put back as it was.
pub fn unlock_uefi<B: Bus, O: DiskOpener>(
    hooks: &mut SwitchHooks<'_>,
    session: &mut Session<B>,
    phone: Phone<B::Link>,
    opener: &O,
    args: &UnlockUefi<'_>,
) -> Result<Done<B::Link>> {
    let mut run = Run::new(hooks, session, phone);
    let message = unlock(&mut run, opener, args)?;
    Ok(run.finish(message, None))
}

/// `LumiaV2UnlockUEFI`: [`unlock_uefi`], then the phone is booted to
/// Windows.
pub fn unlock_uefi_and_boot<B: Bus, O: DiskOpener>(
    hooks: &mut SwitchHooks<'_>,
    session: &mut Session<B>,
    phone: Phone<B::Link>,
    opener: &O,
    args: &UnlockUefi<'_>,
) -> Result<Done<B::Link>> {
    let mut run = Run::new(hooks, session, phone);
    unlock(&mut run, opener, args)?;
    run.finish_booted(
        true,
        None,
        "Bootloader unlocked successfully!",
        "Failed to unlock phone",
        "Your phone is half unlocked. You may need to reflash a stock ROM",
    )
}

/// Whether the EFIESP patch of the unlock supports the OS of an image.
fn supported(engine: &PatchEngine, ffu: &mut Ffu, spec_b: bool) -> Result<bool> {
    let version = ffu.os_version()?.to_string();
    Ok(wpi_imagepatch::supports_os_version(
        engine,
        wpi_imagepatch::unlock_definition(spec_b),
        &version,
    )?)
}

fn with_text(parts: &mut [PayloadPart], text: &str) {
    for part in parts {
        part.progress_text = Some(text.to_owned());
    }
}

/// The unlock; returns the text the original ends with.
pub(crate) fn unlock<B: Bus, O: DiskOpener>(
    run: &mut Run<'_, '_, '_, B>,
    opener: &O,
    args: &UnlockUefi<'_>,
) -> Result<&'static str> {
    let info = run.t.flash()?.read_phone_info(true)?;
    let spec_b = info.flash_app_protocol_version_major >= 2;

    let mut profile_ffu = Ffu::open(args.profile_ffu)?;
    let platform = info.platform_id.clone().unwrap_or_default();
    let profile_platform = profile_ffu.platform_id().to_owned();
    let fits = platform
        .get(..profile_platform.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(&profile_platform));
    if info.is_bootloader_secure && !fits {
        return Err(Error::failed(
            "Profile FFU has wrong Platform ID for connected phone",
            None,
        ));
    }

    let engine = wpi_imagepatch::default_engine()?;
    let donor_path: PathBuf = if supported(&engine, &mut profile_ffu, spec_b)? {
        args.profile_ffu.to_path_buf()
    } else {
        let no_donor =
            || Error::failed("Donor-FFU with supported OS version was not provided", None);
        let path = args.donor_ffu.ok_or_else(no_donor)?;
        if !supported(&engine, &mut Ffu::open(path)?, spec_b)? {
            return Err(no_donor());
        }
        path.to_path_buf()
    };
    let donor = Donor::Ffu(&donor_path);

    run.log("Assembling data for unlock");
    run.status(Activity::Initializing, "Assembling data for unlock", None);
    let profile = EfiespProfile::from_ffu(&mut profile_ffu)?;
    let mut unlocked_efiesp = profile.efiesp.clone();
    wpi_imagepatch::patch_efiesp(&engine, &mut unlocked_efiesp, &donor, spec_b)?;

    let chunk_size = u32::try_from(profile_ffu.chunk_size()).map_err(|_| {
        Error::InvalidArgument("the chunk size of the profile FFU is too large".into())
    })?;
    let chunk = run.flasher(false, |flasher, t| flasher.gpt_chunk(t, chunk_size))?;
    let chunk_backup = chunk.clone();
    let mut gpt = Gpt::parse(chunk)?;

    // `ShouldApplyOldEFIESPMethod` with the defaults of the original: the
    // older way for Spec B, the newer one for Spec A.
    let old_method = spec_b;
    // An unlock of the older way that stopped between its two flashes left
    // EFIESP in two halves. A table where they are not two halves ends the
    // unlock here, before anything is written.
    let stopped_half_way = old_method && EfiespSplit::of(&gpt)?.is_some();
    let sbl3_engineering = gpt.partition("IS_UNLOCKED_SBL3").is_some();
    let mut problems = Vec::new();
    // What steps 3 and 4 need is checked before step 1 changes the boot
    // configuration: a failure there leaves the phone half unlocked.
    if spec_b || sbl3_engineering {
        run.t.session_mut().refuse_other_phone_disk()?;
        problems.extend(super::preflight::raw_access_problem(opener));
    }
    // Only a Spec B phone with a secure boot loader goes to mass storage
    // mode through the custom flash, which borrows from the repository.
    if spec_b && info.is_bootloader_secure {
        let firmware = info.firmware.as_deref();
        if let Some(problem) = run.with_store(|store| {
            super::preflight::reference_ffu_problem(store, &platform, firmware)
        })? {
            problems.push(problem);
        }
    }
    if old_method {
        problems.extend(efiesp_fit_problem(
            &gpt,
            unlocked_efiesp.len(),
            args.re_unlock,
        )?);
    }
    if !problems.is_empty() {
        return Err(Error::Preflight(problems));
    }

    if stopped_half_way {
        run.log(
            "An earlier unlock of this phone stopped half way: EFIESP is in two halves (BACKUP_EFIESP and EFIESP). This run finishes it.",
        );
    }

    // Step 1: secure boot off, through an NV partition of its own.
    run.log("Enabling Test Signing");
    run.status(Activity::Initializing, "Enabling Test Signing", None);
    let changed = nv_backup_layout(&mut gpt, &mut fresh_guid)?;
    let nv_first = partition(&gpt, "UEFI_BS_NV")?.first_sector();
    let policy = if spec_b {
        secure_boot_policy()?
    } else {
        secure_boot_policy_spec_a()?
    };
    let text = Some("Enabling Test Signing...");
    let mut parts = vec![FlashPart {
        // The table has room for 64-bit sectors, the flash application not.
        start_sector: nv_first as u32,
        data: &policy,
        progress_text: text,
    }];
    if changed {
        parts.push(FlashPart {
            start_sector: 0,
            data: gpt.buffer(),
            progress_text: text,
        });
    }
    let programmer = args.programmer.map(Path::to_path_buf);
    let job = CustomFlash {
        ffu: Some(args.profile_ffu.to_path_buf()),
        parts: Some(&parts),
        clear_flashing_status_at_end: false,
        programmer: programmer.clone(),
        ..CustomFlash::default()
    };
    run.flasher(false, |flasher, t| flasher.flash_parts_on(t, &job))?;
    drop(parts);
    to_flash_after_restart(run)?;

    // Step 2: the unlocked EFIESP.
    let (original, re_unlock) = if old_method {
        efiesp_plan(&gpt, args.re_unlock)?
    } else {
        (OriginalEfiesp::from_gpt(&gpt)?, args.re_unlock)
    };
    let mut owned = if old_method {
        Vec::new()
    } else {
        wpi_imagepatch::efiesp_flash_payload(&unlocked_efiesp, &gpt, &profile, spec_b)?
    };
    let mut gpt_changed = false;
    if old_method {
        let efiesp;
        (efiesp, gpt_changed) = split_for_old_method(&mut gpt, original, re_unlock)?;
        let size = efiesp.size_in_sectors().wrapping_mul(0x200);
        if unlocked_efiesp.len() as u64 > size {
            unlocked_efiesp.truncate(size as usize);
            // The size of the partition in the boot sector, corrected.
            if let Some(field) = unlocked_efiesp.get_mut(0x20..0x24) {
                field.copy_from_slice(&(efiesp.size_in_sectors() as u32).to_le_bytes());
            }
        }
        if unlocked_efiesp.len() as u64 != size {
            return Err(wrong_efiesp_size(unlocked_efiesp.len(), size));
        }
        owned.push(PayloadPart::new(
            efiesp.first_sector() as u32,
            unlocked_efiesp.clone(),
        ));
    }
    if gpt_changed {
        gpt.rebuild()?;
        owned.push(PayloadPart::new(0, gpt.buffer().to_vec()));
    }
    with_text(
        &mut owned,
        if spec_b {
            "Flashing unlocked bootloader (part 1)..."
        } else {
            "Flashing unlocked bootloader (part 2)..."
        },
    );
    flash_owned(run, args, &owned, true)?;
    run.expect_boot_manager_or_flash()?;

    if !spec_b && !sbl3_engineering {
        restart(run)?;
        run.log("Bootloader unlocked!");
        return Ok("Bootloader unlocked successfully!");
    }

    // Step 3: mass storage mode. A second try would end in a boot loop, so
    // a failure is rolled back and the user tries again later.
    let mut error_message = None;
    if let Err(error) = run.switch_to(Mode::MassStorage) {
        run.log(&error.to_string());
        error_message = Some(format!("Error: {error}"));
    }
    if run.mode() != Some(Mode::MassStorage) {
        roll_back(run, args, &chunk_backup, error_message.as_deref())?;
        return Err(Error::failed(
            FAILED,
            Some(
                "It is not possible to unlock the bootloader straight after flashing. NOTE: Fully reboot the phone and then properly shutdown the phone, before you can try to unlock again!",
            ),
        ));
    }

    run.status(Activity::Initializing, "Create backup partition...", None);
    let mut storage = run.open_disk(opener, &args.volumes)?;
    if wpi_imagepatch::is_encrypted(&mut storage, &args.volumes)? {
        drop(storage);
        return Err(put_back_encrypted(run, opener, args));
    }

    if old_method {
        run.status(Activity::Initializing, "Boot optimization...", None);
        let mut parts = wpi_imagepatch::unlock_old_method_mass_storage(
            &mut storage,
            &args.volumes,
            &engine,
            &donor,
            &profile,
            unlocked_efiesp.len(),
            original,
            re_unlock,
            spec_b,
            &mut fresh_guid,
        )?;
        drop(storage);
        // The original always has the user restart the phone here.
        if run.t.has_only_a_disk() {
            run.leave_mass_storage("unlock")?;
        } else {
            run.release_disk();
            run.manual_reset_in_mass_storage("unlock")?;
        }
        if run.mode() != Some(Mode::BootManager) {
            return Err(wrong_mode_not_boot_manager(run.mode()));
        }
        run.boot_manager_to_flash()?;
        let limit = run.limits().app_switch;
        run.wait_unless(&[Mode::Flash], limit)?;
        with_text(&mut parts, "Flashing unlocked bootloader (part 2)...");
        flash_owned(run, args, &parts, true)?;
    } else {
        run.log("Unlocking backup partition");
        run.status(Activity::Initializing, "Unlocking backup partition", None);
        run.status(Activity::Initializing, "Boot optimization...", None);
        let mut parts = wpi_imagepatch::unlock_mass_storage(
            &mut storage,
            &args.volumes,
            &engine,
            &donor,
            &profile,
            spec_b,
        )?;
        drop(storage);
        mass_storage_to_flash(run)?;
        with_text(
            &mut parts,
            if spec_b {
                "Flashing unlocked bootloader (part 2)..."
            } else {
                "Flashing unlocked bootloader (part 3)..."
            },
        );
        flash_owned(run, args, &parts, true)?;
        if !spec_b {
            restart(run)?;
        }
    }

    run.expect_boot_manager_or_flash()?;
    run.log("Bootloader unlocked!");
    Ok("Bootloader unlocked!")
}

/// The restart of the newer way after the work in mass storage mode, by the
/// user where the phone cannot be told to.
pub(super) fn mass_storage_to_flash<B: Bus>(run: &mut Run<'_, '_, '_, B>) -> Result<()> {
    run.status(Activity::Initializing, "Rebooting phone...", None);
    match run.switch_to(Mode::Flash) {
        Ok(()) => run.expect_flash()?,
        Err(error) if super::cannot_restart_mass_storage(&error) => {
            run.log(&format!("The phone cannot be restarted from here: {error}"));
            run.manual_reset_in_mass_storage("unlock")?;
            if run.mode() != Some(Mode::BootManager) {
                return Err(wrong_mode_not_boot_manager(run.mode()));
            }
        }
        Err(error) => return Err(error),
    }
    if run.mode() == Some(Mode::BootManager) {
        run.boot_manager_to_flash()?;
    }
    run.expect_flash()
}

/// The split of EFIESP of the older way (see [`split_efiesp`]): the new
/// EFIESP, and whether the table changed.
fn split_for_old_method(
    gpt: &mut Gpt,
    original: OriginalEfiesp,
    re_unlock: bool,
) -> Result<(Partition, bool)> {
    let changed = split_efiesp(gpt, original, re_unlock)?;
    let efiesp = gpt.partition("EFIESP").cloned().ok_or_else(|| {
        Error::failed(
            "EFIESP partition not found!",
            Some("No EFIESP partition was found in the provided FFU's GPT."),
        )
    })?;
    Ok((efiesp, changed))
}

fn wrong_efiesp_size(len: usize, size: u64) -> Error {
    Error::failed(
        format!(
            "New EFIESP partition has wrong size. Size = 0x{len:08X}. Expected size = 0x{size:08X}"
        ),
        None,
    )
}

/// The partition EFIESP as it was before the unlock, and whether the unlock
/// goes the way of a phone that was unlocked before.
///
/// On a phone whose unlock stopped between its two flashes both come from
/// the two halves that it left ([`EfiespSplit`]). The original takes the
/// half called EFIESP for the whole partition there, and `re_unlock` from
/// the mere presence of `BACKUP_EFIESP`, and then writes the backup over the
/// partition that follows EFIESP.
fn efiesp_plan(gpt: &Gpt, re_unlock: bool) -> Result<(OriginalEfiesp, bool)> {
    Ok(match EfiespSplit::of(gpt)? {
        Some(split) => (split.original, split.re_unlock()),
        None => (OriginalEfiesp::from_gpt(gpt)?, re_unlock),
    })
}

/// Step 2 of the older way on a copy of the partition table, before step 1:
/// whether EFIESP can be split and the unlocked EFIESP of `len` bytes fits
/// the new partition. A larger one is cut to it, a smaller one is the
/// failure of step 2. Nothing of the real table changes.
fn efiesp_fit_problem(gpt: &Gpt, len: usize, re_unlock: bool) -> Result<Option<super::Finding>> {
    let remedy = "Use another FFU file of this phone as the profile FFU.";
    let mut copy = gpt.clone();
    nv_backup_layout(&mut copy, &mut fresh_guid)?;
    let efiesp = efiesp_plan(&copy, re_unlock)
        .and_then(|(original, re_unlock)| split_for_old_method(&mut copy, original, re_unlock));
    Ok(match efiesp {
        Err(error) => Some(super::Finding::new(format!("{error}."), remedy)),
        Ok((efiesp, _)) => {
            let size = efiesp.size_in_sectors().wrapping_mul(0x200);
            ((len as u64) < size)
                .then(|| super::Finding::new(format!("{}.", wrong_efiesp_size(len, size)), remedy))
        }
    })
}

fn partition<'g>(gpt: &'g Gpt, name: &str) -> Result<&'g Partition> {
    gpt.partition(name)
        .ok_or_else(|| Error::PartitionNotFound(name.to_owned()))
}

fn wrong_mode_not_boot_manager(found: Option<Mode>) -> Error {
    Error::failed(
        "Phone is in wrong mode",
        Some(&format!(
            "The phone should have been detected in bootloader mode. Instead it has been detected in {} mode.",
            interface_name(found)
        )),
    )
}

/// After a flash: wait for the boot manager or flash mode, and go on to the
/// flash application.
fn to_flash_after_restart<B: Bus>(run: &mut Run<'_, '_, '_, B>) -> Result<()> {
    run.expect_boot_manager_or_flash()?;
    if run.mode() == Some(Mode::BootManager) {
        run.boot_manager_to_flash()?;
        let limit = run.limits().app_switch;
        run.wait_unless(&[Mode::Flash], limit)?;
    }
    Ok(())
}

/// `LumiaFlashParts` with the arguments the unlock uses.
fn flash_owned<B: Bus>(
    run: &mut Run<'_, '_, '_, B>,
    args: &UnlockUefi<'_>,
    parts: &[PayloadPart],
    clear_flashing_status_at_end: bool,
) -> Result<()> {
    if run.mode() == Some(Mode::BootManager) {
        run.boot_manager_to_flash()?;
        let limit = run.limits().app_switch;
        run.wait_unless(&[Mode::Flash], limit)?;
    }
    let parts: Vec<FlashPart<'_>> = parts.iter().map(flash_part).collect();
    let job = CustomFlash {
        ffu: Some(args.profile_ffu.to_path_buf()),
        parts: if parts.is_empty() { None } else { Some(&parts) },
        clear_flashing_status_at_end,
        programmer: args.programmer.map(Path::to_path_buf),
        ..CustomFlash::default()
    };
    run.flasher(false, |flasher, t| flasher.flash_parts_on(t, &job))
}

/// `ResetPhone` of the flash application at the end of a Spec A unlock.
fn restart<B: Bus>(run: &mut Run<'_, '_, '_, B>) -> Result<()> {
    if run.mode() == Some(Mode::BootManager) {
        run.boot_manager_to_flash()?;
    }
    run.expect_flash()?;
    let change = run.t.flash()?.reset_phone()?;
    run.t.follow(change)
}

/// Splits EFIESP in two halves for the older way of the unlock: the
/// original first and the unlocked second, or, on a phone that was unlocked
/// before, the unlocked first and the backup second. In the table EFIESP
/// always comes before the backup. Returns whether the table changed.
fn split_efiesp(gpt: &mut Gpt, original: OriginalEfiesp, re_unlock: bool) -> Result<bool> {
    if gpt.partition("BACKUP_EFIESP").is_some() {
        return Ok(false);
    }
    let half = u64::from(original.size_in_sectors / 2);
    let index = gpt
        .partitions
        .iter()
        .position(|partition| partition.name.eq_ignore_ascii_case("EFIESP"))
        .ok_or_else(|| Error::PartitionNotFound("EFIESP".to_owned()))?;
    let efiesp = &mut gpt.partitions[index];
    let first = efiesp.first_sector();
    if re_unlock {
        efiesp.set_last_sector(first + half - 1);
        let mut backup =
            Partition::with_sectors("BACKUP_EFIESP", first + half, first + 2 * half - 1);
        backup.attributes = efiesp.attributes;
        backup.partition_guid = fresh_guid();
        backup.partition_type_guid = fresh_guid();
        gpt.partitions.push(backup);
    } else {
        let type_guid = efiesp.partition_type_guid;
        let partition_guid = efiesp.partition_guid;
        "BACKUP_EFIESP".clone_into(&mut efiesp.name);
        efiesp.set_last_sector(first + half - 1);
        efiesp.partition_guid = fresh_guid();
        efiesp.partition_type_guid = fresh_guid();
        let mut unlocked = Partition::with_sectors("EFIESP", first + half, first + 2 * half - 1);
        unlocked.attributes = efiesp.attributes;
        unlocked.partition_guid = partition_guid;
        unlocked.partition_type_guid = type_guid;
        // A phone without a saved boot entry starts the first file system
        // of the table that has a boot manager, and that must not be the
        // backup: its boot manager refuses the unlocked files.
        gpt.partitions.insert(index, unlocked);
    }
    Ok(true)
}

/// The phone did not reach mass storage mode: the partition table as it was
/// goes back, and with a second flash the flashing status is cleared.
fn roll_back<B: Bus>(
    run: &mut Run<'_, '_, '_, B>,
    args: &UnlockUefi<'_>,
    chunk_backup: &[u8],
    error_message: Option<&str>,
) -> Result<()> {
    run.status(
        Activity::Initializing,
        "Problem detected, rolling back...",
        error_message,
    );
    run.switch_to(Mode::Flash)?;
    run.expect_flash()?;
    let parts = [PayloadPart::new(0, chunk_backup.to_vec())];
    flash_owned(run, args, &parts, false)?;
    let limit = run.limits().app_switch;
    run.wait_unless(&[Mode::BootManager, Mode::Flash], limit)?;
    if run.in_mode(&[Mode::BootManager, Mode::Flash]) {
        flash_owned(run, args, &[], true)?;
    }
    Ok(())
}

/// MainOS is encrypted: nothing on it can be patched. Nothing on it was
/// changed yet, so the relock puts the phone back from flash mode. Returns
/// the failure to end with.
fn put_back_encrypted<B: Bus, O: DiskOpener>(
    run: &mut Run<'_, '_, '_, B>,
    opener: &O,
    args: &UnlockUefi<'_>,
) -> Error {
    run.log("The storage of the phone is encrypted. Putting the phone back as it was.");
    run.status(
        Activity::Initializing,
        "Problem detected, rolling back...",
        Some(ENCRYPTED),
    );
    let not_restored = || Error::failed(FAILED, Some(&format!("{ENCRYPTED}{NOT_RESTORED}")));
    if let Err(error) = run.leave_mass_storage("restore") {
        run.log(&error.to_string());
        return not_restored();
    }
    if run.mode() == Some(Mode::BootManager) && run.boot_manager_to_flash().is_err() {
        return not_restored();
    }
    let limit = run.limits().app_switch;
    if run.wait_unless(&[Mode::Flash], limit).is_err() || !run.in_mode(&[Mode::Flash]) {
        return not_restored();
    }
    let relock_args = RelockUefi {
        profile_ffu: args.profile_ffu,
        do_reset_first: true,
        volumes: args.volumes.clone(),
    };
    match relock(run, opener, &relock_args, true) {
        Ok(()) => Error::failed(
            FAILED,
            Some(&format!("{ENCRYPTED} The phone was put back as it was.")),
        ),
        Err(error) => {
            run.log(&format!("Error: {error}"));
            not_restored()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(efiesp: (u64, u64)) -> Gpt {
        let mut sectors = vec![0u8; 0x4400];
        sectors[0x200..0x208].copy_from_slice(b"EFI PART");
        sectors[0x20C..0x210].copy_from_slice(&0x5Cu32.to_le_bytes());
        sectors[0x248..0x250].copy_from_slice(&2u64.to_le_bytes());
        sectors[0x250..0x254].copy_from_slice(&0x80u32.to_le_bytes());
        sectors[0x254..0x258].copy_from_slice(&0x80u32.to_le_bytes());
        let mut gpt = Gpt::parse(sectors).unwrap();
        let mut partition = Partition::with_sectors("EFIESP", efiesp.0, efiesp.1);
        partition.attributes = 7;
        gpt.partitions.push(partition);
        gpt.rebuild().unwrap();
        gpt
    }

    #[test]
    fn efiesp_is_split_with_the_original_first() {
        let mut gpt = table((0x800, 0x17FF));
        let original = OriginalEfiesp::from_gpt(&gpt).unwrap();
        let guid = gpt.partition("EFIESP").unwrap().partition_guid;
        assert!(split_efiesp(&mut gpt, original, false).unwrap());
        let backup = gpt.partition("BACKUP_EFIESP").unwrap();
        assert_eq!(
            (backup.first_sector(), backup.last_sector()),
            (0x800, 0xFFF)
        );
        let efiesp = gpt.partition("EFIESP").unwrap();
        assert_eq!(
            (efiesp.first_sector(), efiesp.last_sector()),
            (0x1000, 0x17FF)
        );
        assert_eq!(efiesp.partition_guid, guid);
        assert_eq!(efiesp.attributes, 7);
        // The firmware tries the file systems in the order of the table.
        let names: Vec<_> = gpt.partitions.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["EFIESP", "BACKUP_EFIESP"]);
        // A second time changes nothing.
        assert!(!split_efiesp(&mut gpt, original, false).unwrap());
    }

    #[test]
    fn the_fit_of_efiesp_is_checked_on_a_copy_before_step_one() {
        let mut gpt = table((0x800, 0x17FF));
        gpt.partitions
            .push(Partition::with_sectors("UEFI_BS_NV", 0x2000, 0x20FF));
        gpt.rebuild().unwrap();
        let before = gpt.buffer().to_vec();
        // Half of 0x1000 sectors.
        let half = 0x800 * 0x200;
        assert_eq!(efiesp_fit_problem(&gpt, half, false).unwrap(), None);
        // A larger image is cut to the partition.
        assert_eq!(efiesp_fit_problem(&gpt, 2 * half, true).unwrap(), None);
        let problem = efiesp_fit_problem(&gpt, half / 2, false).unwrap().unwrap();
        assert!(
            problem.problem.starts_with(
                "New EFIESP partition has wrong size. Size = 0x00080000. Expected size = 0x00100000"
            ),
            "{problem}"
        );
        assert_eq!(gpt.buffer(), before, "the table itself is not changed");

        // Without EFIESP step 2 cannot be done.
        let mut gpt = table((0x800, 0x17FF));
        gpt.partitions.clear();
        gpt.partitions
            .push(Partition::with_sectors("UEFI_BS_NV", 0x2000, 0x20FF));
        gpt.rebuild().unwrap();
        assert!(efiesp_fit_problem(&gpt, half, false).unwrap().is_some());
        // Without the NV partition step 1 itself fails, before it writes.
        assert!(efiesp_fit_problem(&table((0x800, 0x17FF)), half, false).is_err());
    }

    /// The table of a Lumia 640 whose first unlock stopped after the first
    /// flash of EFIESP, with the sectors that the phone had.
    fn stopped_first_unlock() -> Gpt {
        let mut gpt = table((0x35000, 0x3CFFF));
        gpt.partitions
            .push(Partition::with_sectors("BACKUP_EFIESP", 0x2D000, 0x34FFF));
        gpt.partitions
            .push(Partition::with_sectors("MainOS", 0x40000, 0x0051_D1DF));
        gpt.rebuild().unwrap();
        gpt
    }

    #[test]
    fn a_first_unlock_that_stopped_half_way_goes_on_as_a_first_unlock() {
        let mut gpt = stopped_first_unlock();
        // What the original goes by on a second run: the half called EFIESP
        // as the whole partition, and a phone that was unlocked before.
        let half = OriginalEfiesp::from_gpt(&gpt).unwrap();
        assert_eq!((half.size_in_sectors, half.last_sector), (0x8000, 0x3CFFF));

        // Whatever the caller says about the phone, the halves decide.
        for said in [true, false] {
            let (original, re_unlock) = efiesp_plan(&gpt, said).unwrap();
            assert_eq!(
                (original.size_in_sectors, original.last_sector),
                (0x10000, 0x3CFFF)
            );
            assert!(!re_unlock);
        }

        // Step 2 leaves the table alone and writes the second half again.
        let (original, re_unlock) = efiesp_plan(&gpt, true).unwrap();
        let before = gpt.buffer().to_vec();
        let (efiesp, changed) = split_for_old_method(&mut gpt, original, re_unlock).unwrap();
        assert!(!changed);
        assert_eq!(gpt.buffer(), before);
        assert_eq!(
            (efiesp.first_sector(), efiesp.last_sector()),
            (0x35000, 0x3CFFF)
        );
    }

    #[test]
    fn an_unlock_of_an_unlocked_phone_that_stopped_goes_on_as_one() {
        // EFIESP first, the backup second: what the unlock of a phone that
        // was unlocked before leaves between its two flashes.
        let mut gpt = table((0x2D000, 0x34FFF));
        gpt.partitions
            .push(Partition::with_sectors("BACKUP_EFIESP", 0x35000, 0x3CFFF));
        gpt.rebuild().unwrap();
        for said in [true, false] {
            let (original, re_unlock) = efiesp_plan(&gpt, said).unwrap();
            assert_eq!(
                (original.size_in_sectors, original.last_sector),
                (0x10000, 0x3CFFF)
            );
            assert!(re_unlock);
        }
    }

    #[test]
    fn a_whole_efiesp_is_planned_as_the_caller_says() {
        let gpt = table((0x2D000, 0x3CFFF));
        for said in [true, false] {
            let (original, re_unlock) = efiesp_plan(&gpt, said).unwrap();
            assert_eq!(
                (original.size_in_sectors, original.last_sector),
                (0x10000, 0x3CFFF)
            );
            assert_eq!(re_unlock, said);
        }
    }

    #[test]
    fn halves_that_are_not_halves_end_the_plan() {
        // A gap between the two, and two sizes.
        for backup in [(0x2D000, 0x34FFE), (0x2D000, 0x30FFF), (0x3D000, 0x44FFE)] {
            let mut gpt = table((0x35000, 0x3CFFF));
            gpt.partitions
                .push(Partition::with_sectors("BACKUP_EFIESP", backup.0, backup.1));
            gpt.rebuild().unwrap();
            let error = efiesp_plan(&gpt, true).unwrap_err();
            assert!(
                error.to_string().contains("not the two halves"),
                "{backup:?}: {error}"
            );
        }
    }

    #[test]
    fn efiesp_of_an_unlocked_phone_keeps_the_unlocked_half_first() {
        let mut gpt = table((0x800, 0x17FF));
        let original = OriginalEfiesp::from_gpt(&gpt).unwrap();
        assert!(split_efiesp(&mut gpt, original, true).unwrap());
        let efiesp = gpt.partition("EFIESP").unwrap();
        assert_eq!(
            (efiesp.first_sector(), efiesp.last_sector()),
            (0x800, 0xFFF)
        );
        let backup = gpt.partition("BACKUP_EFIESP").unwrap();
        assert_eq!(
            (backup.first_sector(), backup.last_sector()),
            (0x1000, 0x17FF)
        );
    }
}
