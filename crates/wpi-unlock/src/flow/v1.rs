//! The firmware unlock and relock of phones with Bootloader Spec A
//! (`LumiaV1UnlockFirmware`, `LumiaV1RelockFirmware`): the first boot
//! loaders (SBL1, SBL2, SBL3) and UEFI are written patched, or as the FFU
//! image has them, either by the flash application of a phone whose boot
//! loader takes unsigned data, or by a loader in emergency flash mode after
//! the phone was soft-bricked on purpose. Also `RecoverBadGPT` of
//! `TestCode.cs` (`restoregptusingedl`).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use lumia_flashapp::{FlashOptions, Progress};
use qcom_edl::{Download, LOADER_ADDRESS, QualcommSerial};
use wpi_core::{Bus, Mode, Phone, Session};
use wpi_ffu::{Ffu as FfuImage, FileSource};

type Ffu = FfuImage<FileSource>;
use wpi_gpt::{Gpt, Partition};
use wpi_imagepatch::VolumeAccess;
use wpi_qcom_image::{QualcommPartition, Sbl1, Sbl2, Sbl3};
use wpi_storage::DiskOpener;

use super::relock::{RelockUefi, relock};
use super::unlock::{UnlockUefi, unlock};
use super::{Done, RESTART_LIMIT, Run, all_zero, interface_name};
use crate::error::{Error, Result};
use crate::hooks::SwitchHooks;
use crate::host::Activity;
use crate::operations::fresh_guid;
use crate::tracker::Tracker;

/// The flash loaders cannot write beyond this byte of the eMMC; WINSECAPP is
/// cut there.
const LOADER_WRITE_LIMIT: u32 = 0x1E7_FE00;
/// What of the partition table the loaders write: one byte short of the
/// 0x21 sectors, because of a bad bounds check in the loaders.
const GPT_WRITE_LENGTH: u32 = 0x41FF;
/// The whole eMMC, for `OpenPartition`.
const WHOLE_EMMC: u8 = 0x21;

/// What the firmware relock needs.
#[derive(Debug, Clone)]
pub struct RelockFirmware<'a> {
    /// The FFU image of the phone, with the original boot loaders.
    pub ffu: &'a Path,
    /// The folder with the emergency flash loaders. The original asks for
    /// it when the phone is in emergency download mode, and needs it when
    /// the boot loader of the phone does not take unsigned data.
    pub loaders: Option<&'a Path>,
    /// How the volumes of the phone are reached in mass storage mode, for
    /// the relock of UEFI that comes first.
    pub volumes: VolumeAccess,
}

/// What the firmware unlock needs.
#[derive(Debug, Clone)]
pub struct UnlockFirmware<'a> {
    /// The FFU image of the phone.
    pub ffu: &'a Path,
    /// The folder with the emergency flash loaders; needed unless the boot
    /// loader of the phone takes unsigned data.
    pub loaders: Option<&'a Path>,
    /// An engineering SBL3 (an FFU image or a raw image that holds one), to
    /// put in place of the one of the FFU image. The partition table then
    /// gets `IS_UNLOCKED_SBL3`.
    pub sbl3: Option<&'a Path>,
    /// An FFU image whose OS version `SecureBootHack-V1.1-EFIESP` supports,
    /// when the one of `ffu` is not supported.
    pub donor_ffu: Option<&'a Path>,
    /// How the volumes of the phone are reached in mass storage mode.
    pub volumes: VolumeAccess,
}

/// `LumiaV1RelockFirmware`: for a phone in flash mode the relock of UEFI
/// runs first ([`super::relock_uefi`]); then the original boot loaders of the
/// FFU image go back, by the flash application when the boot loader takes
/// unsigned data, else through emergency download and flash mode. The phone
/// is booted at the end, unless it recovered from a failed unlock and needs
/// a stock ROM ("Bootloader is restored").
pub fn relock_firmware_v1<B: Bus, O: DiskOpener>(
    hooks: &mut SwitchHooks<'_>,
    session: &mut Session<B>,
    phone: Phone<B::Link>,
    opener: &O,
    args: &RelockFirmware<'_>,
) -> Result<Done<B::Link>> {
    let mut run = Run::new(hooks, session, phone);
    let limit = run.limits().app_switch;
    if run.mode() == Some(Mode::Flash) {
        let uefi = RelockUefi {
            profile_ffu: args.ffu,
            do_reset_first: true,
            volumes: args.volumes.clone(),
        };
        // The original goes on after a failure here; this stops.
        relock(&mut run, opener, &uefi, false)?;
        run.wait_unless(&[Mode::BootManager, Mode::Flash], limit)?;
        if run.mode() == Some(Mode::BootManager) {
            run.switch_to(Mode::Flash)?;
            run.expect_flash()?;
        }
    }

    run.log("Assembling data for relock");
    run.status(Activity::Initializing, "Assembling data for relock", None);
    if run.mode() == Some(Mode::QualcommDownload) && args.loaders.is_none() {
        return Err(Error::failed("Error: Path for Loaders is mandatory.", None));
    }
    let mut ffu = open_ffu(&mut run, args.ffu)?;
    let unlocked = check_flash_app(&mut run)?;

    let mut gpt = phone_or_ffu_gpt(&mut run, &ffu)?;
    gpt.restore_backup_partitions()?;
    if let Err(error) = gpt.remove_hack() {
        run.log(&error.to_string());
        return Err(Error::failed("Error: Parsing partitions failed.", None));
    }
    if let Some(index) = position(&gpt, "IS_UNLOCKED_SBL3") {
        gpt.partitions.remove(index);
    }
    gpt.rebuild()?;
    let gpt_bytes = gpt.buffer().to_vec();

    let sbl1 = parse_sbl1(&mut run, &mut ffu)?;
    let root_key_hash = check_root_key_hash(&mut run, &sbl1)?;
    let sbl2 = partition_of(&mut run, &mut ffu, "SBL2", "Error: Parsing SBL2 failed.")?;
    let sbl3 = partition_of(
        &mut run,
        &mut ffu,
        "SBL3",
        "Error: Parsing SBL3 from FFU failed.",
    )?;
    let uefi = partition_of(&mut run, &mut ffu, "UEFI", "Error: Parsing UEFI failed.")?;
    if wpi_uefi::Uefi::parse(&uefi).is_err() {
        return Err(Error::failed("Error: Parsing UEFI failed.", None));
    }
    let loaders = find_loaders(&mut run, unlocked, args.loaders, root_key_hash.as_deref())?;

    let images = Images {
        gpt: &gpt,
        gpt_bytes: &gpt_bytes,
        extra_sector: None,
        sbl2: &sbl2,
        sbl3: &sbl3,
        uefi: &uefi,
    };
    let text = "Flashing original bootloader...";
    if unlocked {
        write_by_flash_app(&mut run, &images, text)?;
    } else {
        write_by_loader(&mut run, args.ffu, &mut ffu, &images, &loaders, text)?;
    }

    run.status(Activity::Initializing, "Rebooting phone...", None);
    run.switch_to(Mode::BootManager)?;
    run.wait_unless(&[Mode::BootManager, Mode::Flash], limit)?;
    if !run.in_mode(&[Mode::BootManager, Mode::Flash]) {
        return Err(unexpected_mode(run.mode(), "flash"));
    }
    if run.mode() == Some(Mode::BootManager) {
        run.boot_manager_to_flash()?;
    }
    run.expect_flash()?;
    let status = run.t.flash()?.read_param("FS")?;
    if status.get(3).is_some_and(|byte| *byte > 0) {
        return Ok(run.finish(
            "Bootloader is restored",
            Some("NOTE: You need to flash a stock ROM because you recovered a phone from a bootloader unlock failure."),
        ));
    }
    // The original waits here for the phone to leave flash mode by itself,
    // which it does not; it is told to restart instead.
    let change = run.t.flash()?.reset_phone()?;
    run.t.follow(change)?;
    if run.boot(false)? {
        run.log("Bootloader restored!");
        Ok(run.finish("Bootloader restored successfully!", None))
    } else {
        Err(Error::failed(
            "Failed to relock phone",
            Some("Your phone is half relocked. You may need to reflash a stock ROM"),
        ))
    }
}

/// `LumiaV1UnlockFirmware`: writes SBL2, SBL3 and UEFI patched, with the
/// partition table of the Secure Boot hack and the extra sector that SBL1
/// loads in place of SBL2, by the flash application when the boot loader
/// takes unsigned data, else through emergency download and flash mode.
/// Then the UEFI part of the unlock runs ([`super::unlock_uefi`]) and the
/// phone is booted.
pub fn unlock_firmware_v1<B: Bus, O: DiskOpener>(
    hooks: &mut SwitchHooks<'_>,
    session: &mut Session<B>,
    phone: Phone<B::Link>,
    opener: &O,
    args: &UnlockFirmware<'_>,
) -> Result<Done<B::Link>> {
    let mut run = Run::new(hooks, session, phone);
    let limit = run.limits().app_switch;
    run.log("Assembling data for unlock");
    run.status(Activity::Initializing, "Assembling data for unlock", None);
    let mut ffu = open_ffu(&mut run, args.ffu)?;
    let unlocked = check_flash_app(&mut run)?;
    if !unlocked && args.loaders.is_none() {
        return Err(Error::failed("Error: Path for Loaders is mandatory.", None));
    }

    let engine = wpi_imagepatch::default_engine()?;
    let supports = |ffu: &mut Ffu| -> Result<bool> {
        let version = ffu.os_version()?.to_string();
        Ok(wpi_imagepatch::supports_os_version(
            &engine,
            wpi_imagepatch::SECURE_BOOT_HACK_V1_1_EFIESP,
            &version,
        )?)
    };
    let no_donor = || Error::failed("Donor-FFU with supported OS version was not provided", None);
    let donor = if supports(&mut ffu)? {
        None
    } else {
        let path = args.donor_ffu.ok_or_else(no_donor)?;
        let mut donor = Ffu::open(path)
            .map_err(|_| Error::failed("Error: Parsing Supported FFU-file failed.", None))?;
        if !supports(&mut donor)? {
            return Err(no_donor());
        }
        Some(path)
    };

    let mut gpt = phone_or_ffu_gpt(&mut run, &ffu)?;
    gpt.restore_backup_partitions()?;
    if let Err(error) = gpt.insert_hack() {
        run.log(&error.to_string());
        return Err(Error::failed("Error: Parsing partitions failed.", None));
    }
    if args.sbl3.is_some() && gpt.partition("IS_UNLOCKED_SBL3").is_none() {
        let mut marker = Partition::with_sectors("IS_UNLOCKED_SBL3", 0x40, 0x40);
        marker.attributes = 0;
        marker.partition_guid = fresh_guid();
        marker.partition_type_guid = fresh_guid();
        gpt.partitions.push(marker);
        gpt.rebuild()?;
    }
    let gpt_bytes = gpt.buffer().to_vec();

    let sbl1 = parse_sbl1(&mut run, &mut ffu)?;
    let root_key_hash = check_root_key_hash(&mut run, &sbl1)?;
    let sbl2_original = partition_of(&mut run, &mut ffu, "SBL2", "Error: Parsing SBL2 failed.")?;
    let sbl2 = Sbl2::patch(&sbl2_original)
        .map_err(|_| Error::failed("Error: Patching SBL2 failed.", None))?;
    let header = sbl2_original.get(..0x0C).unwrap_or_default();
    let extra_sector = sbl1
        .generate_extra_sector(header)
        .map_err(|_| Error::failed("Error: Code generation failed.", None))?;
    let original_sbl3 = partition_of(
        &mut run,
        &mut ffu,
        "SBL3",
        "Error: Parsing SBL3 from FFU failed.",
    )?;
    let sbl3_image = match args.sbl3 {
        None => {
            run.log("Taking SBL3 from FFU");
            original_sbl3
        }
        Some(path) => {
            let image = external_sbl3(path)
                .ok_or_else(|| Error::failed("Error: Parsing external SBL3 failed.", None))?;
            if image.len() > original_sbl3.len() {
                return Err(Error::failed("Error: Selected SBL3 is too large.", None));
            }
            run.log("Taking selected SBL3");
            image
        }
    };
    let sbl3 = Sbl3::patch(&sbl3_image)
        .map_err(|_| Error::failed("Error: Patching SBL3 failed.", None))?;
    let uefi_original = partition_of(&mut run, &mut ffu, "UEFI", "Error: Parsing UEFI failed.")?;
    let mut uefi_image = wpi_uefi::Uefi::parse(&uefi_original)
        .map_err(|_| Error::failed("Error: Parsing UEFI failed.", None))?;
    let uefi = uefi_image
        .patch()
        .map_err(|_| Error::failed("Error: Patching UEFI failed.", None))?;
    let loaders = find_loaders(&mut run, unlocked, args.loaders, root_key_hash.as_deref())?;

    let images = Images {
        gpt: &gpt,
        gpt_bytes: &gpt_bytes,
        extra_sector: Some(&extra_sector),
        sbl2: &sbl2,
        sbl3: &sbl3,
        uefi: &uefi,
    };
    // With SBL3 of the user the UEFI part of the unlock goes through mass
    // storage mode, which needs the disk of the phone; known before the
    // first write here.
    if args.sbl3.is_some() {
        run.require_disk_access(opener)?;
    }
    let text = "Flashing unlocked bootloader (part 1)...";
    if unlocked {
        write_by_flash_app(&mut run, &images, text)?;
    } else {
        write_by_loader(&mut run, args.ffu, &mut ffu, &images, &loaders, text)?;
    }
    run.wait_unless(&[Mode::BootManager, Mode::Flash], limit)?;
    if !run.in_mode(&[Mode::BootManager, Mode::Flash]) {
        return Err(unexpected_mode(run.mode(), "flash"));
    }
    if run.mode() == Some(Mode::BootManager) {
        run.switch_to(Mode::Flash)?;
        run.expect_flash()?;
    }

    // The original hands the folder of the loaders on as the emergency
    // programmer, which cannot be loaded; the store picks one here.
    let second = UnlockUefi {
        profile_ffu: args.ffu,
        programmer: None,
        donor_ffu: donor,
        re_unlock: false,
        volumes: args.volumes.clone(),
    };
    // The original boots the phone also after a failure here; this stops.
    unlock(&mut run, opener, &second)?;
    if run.boot(false)? {
        run.log("Bootloader unlocked!");
        Ok(run.finish("Bootloader unlocked successfully!", None))
    } else {
        Err(Error::failed(
            "Failed to unlock phone",
            Some("Your phone is half unlocked. You may need to reflash a stock ROM"),
        ))
    }
}

/// `RecoverBadGPT` (`restoregptusingedl`): writes `gpt` (the partition table
/// without the MBR) at sector 1 through a loader in emergency flash mode.
/// The phone is switched to emergency download mode first; it restarts at
/// the end.
pub fn restore_gpt_with_loader<B: Bus>(
    hooks: &mut SwitchHooks<'_>,
    session: &mut Session<B>,
    phone: Phone<B::Link>,
    gpt: &[u8],
    loaders: &Path,
) -> Result<Done<B::Link>> {
    let mut run = Run::new(hooks, session, phone);
    if run.mode() != Some(Mode::QualcommFlash) {
        run.switch_to(Mode::QualcommDownload)?;
    }
    if run.mode() == Some(Mode::QualcommDownload) {
        let root_key_hash = Download::new(serial(&mut run.t)?).get_rkh()?;
        let found =
            wpi_qcom_image::possible_loaders_for_root_key_hash(loaders, Some(&root_key_hash));
        if found.is_empty() {
            run.log("Error: No matching loaders found for RootKeyHash.");
            return Err(Error::failed(
                "Error: Unexpected error during scanning for loaders.",
                None,
            ));
        }
        send_loader(&mut run, &found)?;
        let limit = run.limits().app_switch;
        run.wait_unless(&[Mode::QualcommFlash], limit)?;
    }
    if run.mode() != Some(Mode::QualcommFlash) {
        return Err(Error::failed(
            "Phone failed to switch to emergency flash mode.",
            None,
        ));
    }
    let serial = serial(&mut run.t)?;
    serial.set_encode_commands(false);
    let mut flasher = qcom_edl::Flasher::new(serial);
    flasher.hello()?;
    flasher.set_security_mode(0)?;
    flasher.open_partition(WHOLE_EMMC)?;
    let mut noted = Vec::new();
    noted.push("Partition opened.".to_owned());
    noted.push(format!("Flash GPT at 0x{:08X}", 0x200));
    let length = gpt.len().min(GPT_WRITE_LENGTH as usize);
    flasher.flash(0x200, gpt.get(..length).unwrap_or_default())?;
    flasher.close_partition()?;
    noted.push("Partition closed. Flashing ready. Rebooting.".to_owned());
    flasher.reboot()?;
    run.t.close();
    for line in &noted {
        run.log(line);
    }
    Ok(run.finish("Partition closed. Flashing ready. Rebooting.", None))
}

// ---------------------------------------------------------------------------
// The steps
// ---------------------------------------------------------------------------

/// What the two flows write.
struct Images<'a> {
    gpt: &'a Gpt,
    gpt_bytes: &'a [u8],
    extra_sector: Option<&'a [u8]>,
    sbl2: &'a [u8],
    sbl3: &'a [u8],
    uefi: &'a [u8],
}

fn open_ffu<B: Bus>(run: &mut Run<'_, '_, '_, B>, path: &Path) -> Result<Ffu> {
    Ffu::open(path).map_err(|error| {
        run.log(&error.to_string());
        Error::failed("Error: Parsing FFU-file failed.", None)
    })
}

/// The checks on the flash application, and whether its boot loader takes
/// unsigned data (`IsBootLoaderUnlocked`). Not a phone in flash mode: false.
fn check_flash_app<B: Bus>(run: &mut Run<'_, '_, '_, B>) -> Result<bool> {
    if run.mode() != Some(Mode::Flash) {
        return Ok(false);
    }
    let flash = run.t.flash()?;
    let version = flash.flash_version().map_err(|_| {
        Error::failed(
            "Error: The version of the Flash Application on the phone could not be determined.",
            None,
        )
    })?;
    if version.application_major < 1
        || (version.application_major == 1 && version.application_minor < 28)
    {
        return Err(Error::failed(
            "Error: The version of the Flash Application on the phone is too old. Update your phone using Windows Updates or flash a newer ROM to your phone. Then try again.",
            None,
        ));
    }
    let security = flash.read_security_status()?;
    Ok(security.authentication_status || security.rdc_status || !security.secure_ffu_efuse_status)
}

/// The partition table of the phone in flash mode or the boot manager, else
/// the one of the FFU image.
fn phone_or_ffu_gpt<B: Bus>(run: &mut Run<'_, '_, '_, B>, ffu: &Ffu) -> Result<Gpt> {
    if run.in_mode(&[Mode::Flash, Mode::BootManager]) {
        run.flasher(false, |flasher, t| flasher.read_gpt(t))
    } else {
        Ok(ffu.gpt().clone())
    }
}

fn position(gpt: &Gpt, name: &str) -> Option<usize> {
    gpt.partitions
        .iter()
        .position(|partition| partition.name.eq_ignore_ascii_case(name))
}

fn partition_of<B: Bus>(
    run: &mut Run<'_, '_, '_, B>,
    ffu: &mut Ffu,
    name: &str,
    failure: &str,
) -> Result<Vec<u8>> {
    ffu.get_partition(name).map_err(|error| {
        run.log(&error.to_string());
        Error::failed(failure, None)
    })
}

fn parse_sbl1<B: Bus>(run: &mut Run<'_, '_, '_, B>, ffu: &mut Ffu) -> Result<Sbl1> {
    let binary = partition_of(run, ffu, "SBL1", "Error: Parsing SBL1 failed.")?;
    Sbl1::from_vec(binary).map_err(|error| {
        run.log(&error.to_string());
        Error::failed("Error: Parsing SBL1 failed.", None)
    })
}

/// The hash of the root key of the phone, which must be the one SBL1 of the
/// image is signed for, unless it is all zeros. Not asked in emergency
/// flash mode.
fn check_root_key_hash<B: Bus>(
    run: &mut Run<'_, '_, '_, B>,
    sbl1: &Sbl1,
) -> Result<Option<Vec<u8>>> {
    let hash = match run.mode() {
        Some(Mode::QualcommFlash) => return Ok(None),
        Some(Mode::QualcommDownload) => {
            Some(Download::new(serial(&mut run.t)?).get_rkh()?.to_vec())
        }
        _ => Some(run.t.flash()?.read_param("RRKH")?),
    };
    let Some(hash) = hash.filter(|hash| !hash.is_empty()) else {
        return Err(Error::failed(
            "Error: Root Key Hash could not be retrieved from the phone.",
            None,
        ));
    };
    if !all_zero(&hash) {
        let Some(image_hash) = sbl1.root_key_hash else {
            return Err(Error::failed(
                "Error: Root Key Hash could not be retrieved from FFU file.",
                None,
            ));
        };
        if hash != image_hash {
            run.log(&format!("Phone: {}", hex(&hash)));
            run.log(&format!("SBL1: {}", hex(&image_hash)));
            return Err(Error::failed(
                "Error: Root Key Hash from phone and from FFU file do not match!",
                None,
            ));
        }
    }
    Ok(Some(hash))
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// The loaders for the hash of the root key, when the loaders are going to
/// be needed.
fn find_loaders<B: Bus>(
    run: &mut Run<'_, '_, '_, B>,
    unlocked: bool,
    folder: Option<&Path>,
    root_key_hash: Option<&[u8]>,
) -> Result<Vec<QualcommPartition>> {
    if unlocked && run.mode() != Some(Mode::QualcommDownload) {
        return Ok(Vec::new());
    }
    let found = folder
        .map(|folder| wpi_qcom_image::possible_loaders_for_root_key_hash(folder, root_key_hash))
        .unwrap_or_default();
    if found.is_empty() {
        run.log("Error: No matching loaders found for RootKeyHash.");
        return Err(Error::failed(
            "Error: Unexpected error during scanning for loaders.",
            None,
        ));
    }
    Ok(found)
}

/// An external SBL3, as `new SBL3(FileName)` reads it: from an FFU image,
/// else from a raw image.
fn external_sbl3(path: &Path) -> Option<Vec<u8>> {
    if wpi_ffu::is_ffu(path).unwrap_or(false)
        && let Ok(binary) = Ffu::open(path).and_then(|mut ffu| ffu.get_partition("SBL3"))
    {
        return Some(binary);
    }
    let file = File::open(path).ok()?;
    Sbl3::from_raw_reader(file).ok().flatten()
}

fn serial<'t, B: Bus>(t: &'t mut Tracker<'_, B>) -> Result<&'t mut QualcommSerial<B::Link>> {
    let found = t.mode();
    match t.phone_mut() {
        Some(Phone::QualcommDownload(serial) | Phone::QualcommFlash(serial)) => Ok(serial),
        _ => Err(Error::UnexpectedMode {
            wanted: Mode::QualcommDownload,
            found,
        }),
    }
}

fn unexpected_mode(found: Option<Mode>, wanted: &str) -> Error {
    Error::failed(
        "Phone is in an unexpected mode.",
        Some(&format!(
            "The phone should have been detected in {wanted} mode. Instead it has been detected in {} mode.",
            interface_name(found)
        )),
    )
}

/// Reports the progress of the writing in percent, when the percentage
/// changed (`ProgressUpdater`).
struct Percent {
    total: u64,
    done: u64,
    shown: Option<u64>,
}

impl Percent {
    fn new(total: u64) -> Self {
        Percent {
            total,
            done: 0,
            shown: None,
        }
    }

    /// Counts `sectors` as written; returns the percentage when it is new.
    fn advance(&mut self, sectors: u64) -> Option<u64> {
        self.done = self.done.saturating_add(sectors);
        self.at(self.done)
    }

    /// Takes `done` as the sectors written so far; returns the percentage
    /// when it is new.
    fn at(&mut self, done: u64) -> Option<u64> {
        self.done = done;
        let percent = (done.saturating_mul(100))
            .checked_div(self.total)
            .unwrap_or(100)
            .min(100);
        (self.shown != Some(percent)).then(|| {
            self.shown = Some(percent);
            percent
        })
    }
}

fn tell_progress(hooks: &mut SwitchHooks<'_>, percent: Option<u64>) {
    if let Some(done) = percent {
        hooks.tell(crate::host::Event::Progress { done, total: 100 });
    }
}

/// Writes the boot loaders with the flash application, whose boot loader
/// takes unsigned data.
fn write_by_flash_app<B: Bus>(
    run: &mut Run<'_, '_, '_, B>,
    images: &Images<'_>,
    text: &str,
) -> Result<()> {
    run.log("Start flashing in Custom Flash mode");
    let total = 0x21
        + 1
        + (images.sbl2.len() / 0x200) as u64
        + (images.sbl3.len() / 0x200) as u64
        + (images.uefi.len() / 0x200) as u64;
    run.status(Activity::Flashing, text, None);
    let first = |name: &str| -> Result<u64> {
        images
            .gpt
            .partition(name)
            .map(Partition::first_sector)
            .ok_or_else(|| Error::PartitionNotFound(name.to_owned()))
    };
    let mut lines = vec![format!("Flash GPT at 0x{:08X}", 0x200)];
    let mut writes: Vec<(&str, &str, &[u8])> = Vec::new();
    if let Some(extra) = images.extra_sector {
        writes.push(("EXT", "HACK", extra));
    }
    writes.push(("SBL2", "SBL2", images.sbl2));
    writes.push(("SBL3", "SBL3", images.sbl3));
    writes.push(("UEFI", "UEFI", images.uefi));
    for (label, name, _) in &writes {
        lines.push(format!(
            "Flash {label} at 0x{:08X}",
            (first(name)? as u32).wrapping_mul(0x200)
        ));
    }

    let (hooks, t) = (&mut *run.hooks, &mut run.t);
    let mut percent = Percent::new(total);
    let report = |done: u64, _total: u64| tell_progress(hooks, percent.at(done));
    let mut progress = Progress::with_report(total, report);
    let flash = t.flash()?;
    flash.flash_sectors(1, images.gpt_bytes, 0)?;
    progress.set(0x21);
    for (_, name, data) in &writes {
        flash.flash_raw_partition(
            images.gpt,
            name,
            *data,
            Some(data.len() as u64),
            Some(&mut progress),
        )?;
    }
    drop(progress);
    for line in &lines {
        run.log(line);
    }
    Ok(())
}

/// `PerformSoftBrick`: the headers of the FFU image and one empty chunk
/// make the phone restart into emergency download mode.
fn soft_brick<B: Bus>(run: &mut Run<'_, '_, '_, B>, path: &Path, ffu: &Ffu) -> Result<()> {
    let size = usize::try_from(ffu.header_size())
        .map_err(|_| Error::InvalidArgument("the headers of the FFU image are too large".into()))?;
    let mut header = vec![0u8; size];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?;
    let flash = run.t.flash()?;
    flash.send_ffu_header_v1(&header, FlashOptions::NONE)?;
    flash.send_ffu_payload_v1(&vec![0u8; 0x20000], 0, FlashOptions::NONE)?;
    let change = flash.reset_phone()?;
    run.t.follow(change)
}

/// `SendLoader`: the loaders are tried in turn until one is taken. The
/// connection is closed after it.
fn send_loader<B: Bus>(run: &mut Run<'_, '_, '_, B>, loaders: &[QualcommPartition]) -> Result<()> {
    if loaders.is_empty() {
        return Ok(());
    }
    run.log("Sending loader");
    let mut lines = Vec::new();
    let mut sent = false;
    {
        let serial = serial(&mut run.t)?;
        let mut download = Download::new(serial);
        if let Err(error) = download.check_alive() {
            lines.push("Failed to communicate to Qualcomm Emergency Download mode".to_owned());
            for line in &lines {
                run.log(line);
            }
            return Err(error.into());
        }
        for (index, loader) in loaders.iter().enumerate() {
            lines.push(format!("Attempt {}", index + 1));
            let result = download
                .send_to_phone_memory(LOADER_ADDRESS, &loader.binary)
                .and_then(|()| download.start_bootloader(LOADER_ADDRESS));
            match result {
                Ok(()) => {
                    lines.push("Loader sent successfully".to_owned());
                    sent = true;
                    break;
                }
                Err(error) => lines.push(error.to_string()),
            }
        }
    }
    run.t.close();
    if !sent {
        lines.push("Loader failed".to_owned());
    }
    for line in &lines {
        run.log(line);
    }
    Ok(())
}

/// Writes the boot loaders through emergency mode: a phone in flash mode is
/// soft-bricked into emergency download mode, gets a loader there, and the
/// loader writes the eMMC.
fn write_by_loader<B: Bus>(
    run: &mut Run<'_, '_, '_, B>,
    path: &Path,
    ffu: &mut Ffu,
    images: &Images<'_>,
    loaders: &[QualcommPartition],
    text: &str,
) -> Result<()> {
    let limit = run.limits().app_switch;
    if !run.in_mode(&[Mode::Flash, Mode::QualcommDownload, Mode::QualcommFlash]) {
        return Err(unexpected_mode(
            run.mode(),
            "flash, download, or emergency flash",
        ));
    }
    if run.mode() == Some(Mode::Flash) {
        run.status(
            Activity::Initializing,
            "Switching to Emergency Download mode...",
            None,
        );

        soft_brick(run, path, ffu)?;
        run.wait_unless(&[Mode::QualcommDownload], limit)?;
        if run.mode() != Some(Mode::QualcommDownload) {
            return Err(Error::failed(
                "Phone failed to switch to emergency download mode.",
                None,
            ));
        }
    }
    if run.mode() == Some(Mode::QualcommDownload) {
        run.status(Activity::Initializing, "Sending loader...", None);
        send_loader(run, loaders)?;
        run.wait_unless(&[Mode::QualcommFlash], limit)?;
        if run.mode() != Some(Mode::QualcommFlash) {
            return Err(Error::failed(
                "Phone failed to switch to emergency flash mode.",
                None,
            ));
        }
    }

    let gpt = images.gpt;
    let size = |name: &str| -> Result<u64> {
        gpt.partition(name)
            .map(Partition::size_in_sectors)
            .ok_or_else(|| Error::PartitionNotFound(name.to_owned()))
    };
    let at = |name: &str| -> Result<u32> {
        gpt.partition(name)
            .map(|partition| (partition.first_sector() as u32).wrapping_mul(0x200))
            .ok_or_else(|| Error::PartitionNotFound(name.to_owned()))
    };
    let total = 1
        + 0x21
        + 1
        + (images.sbl2.len() / 0x200) as u64
        + (images.sbl3.len() / 0x200) as u64
        + (images.uefi.len() / 0x200) as u64
        + size("SBL1")?.wrapping_sub(1)
        + size("TZ")?
        + size("RPM")?
        + size("WINSECAPP")?;
    run.status(Activity::Flashing, text, None);

    let mbr = ffu.get_sectors(0, 1)?;
    let sbl1 = ffu.get_partition("SBL1")?;
    let tz = ffu.get_partition("TZ")?;
    let rpm = ffu.get_partition("RPM")?;
    let winsecapp = ffu.get_partition("WINSECAPP")?;
    let sbl1_length = (size("SBL1")? as u32).wrapping_sub(1).wrapping_mul(0x200);
    let winsecapp_start = at("WINSECAPP")?;
    let mut winsecapp_length = winsecapp.len() as u32;
    if winsecapp_start.wrapping_add(winsecapp_length) > LOADER_WRITE_LIMIT {
        winsecapp_length = LOADER_WRITE_LIMIT.wrapping_sub(winsecapp_start);
    }

    // What is written, in order: (label, offset in bytes, data, length).
    let mut writes: Vec<(&str, u32, &[u8], Option<u32>)> = Vec::new();
    if let Some(extra) = images.extra_sector {
        writes.push(("EXT", at("HACK")?, extra, None));
    }
    writes.push(("MBR", 0, &mbr, Some(0x200)));
    writes.push(("GPT", 0x200, images.gpt_bytes, Some(GPT_WRITE_LENGTH)));
    writes.push(("SBL2", at("SBL2")?, images.sbl2, None));
    writes.push(("SBL3", at("SBL3")?, images.sbl3, None));
    writes.push(("UEFI", at("UEFI")?, images.uefi, None));
    writes.push(("SBL1", at("SBL1")?, &sbl1, Some(sbl1_length)));
    writes.push(("TZ", at("TZ")?, &tz, None));
    writes.push(("RPM", at("RPM")?, &rpm, None));
    writes.push((
        "WINSECAPP",
        winsecapp_start,
        &winsecapp,
        Some(winsecapp_length),
    ));

    let mut percent = Percent::new(total);
    {
        let (hooks, t) = (&mut *run.hooks, &mut run.t);
        let log =
            |hooks: &mut SwitchHooks<'_>, line: &str| hooks.tell(crate::host::Event::Log(line));
        let serial = serial(t)?;
        serial.set_encode_commands(false);
        let mut flasher = qcom_edl::Flasher::new(serial);
        flasher.hello()?;
        flasher.set_security_mode(0)?;
        flasher.open_partition(WHOLE_EMMC)?;
        log(hooks, "Partition opened.");
        for (label, offset, data, length) in &writes {
            log(hooks, &format!("Flash {label} at 0x{offset:08X}"));
            // `Flash(Start, Data, Progress, 0, Length)`: at most `Length`
            // bytes of the data.
            let length = length.map_or(data.len(), |length| (length as usize).min(data.len()));
            let data = data.get(..length).unwrap_or_default();
            flasher.flash_with_progress(*offset, data, |sectors| {
                tell_progress(hooks, percent.advance(sectors));
            })?;
        }
        flasher.close_partition()?;
        log(hooks, "Partition closed. Flashing ready. Rebooting.");
    }
    run.status(Activity::Initializing, "Flashing done. Rebooting...", None);
    let serial = serial(&mut run.t)?;
    qcom_edl::Flasher::new(serial).reboot()?;
    run.t.close();

    run.wait_unless(&[Mode::BootManager, Mode::Flash], RESTART_LIMIT)?;
    if !run.in_mode(&[Mode::BootManager, Mode::Flash]) {
        return Err(unexpected_mode(run.mode(), "flash"));
    }
    if run.mode() == Some(Mode::BootManager) {
        run.switch_to(Mode::Flash)?;
        run.expect_flash()?;
    }
    Ok(())
}
