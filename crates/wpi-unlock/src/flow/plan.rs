//! What the view models and the command line decide before an unlock or a
//! relock: which flow fits the phone (`LumiaUnlockBootViewModel`), and
//! which files of the repository it gets when none were given.

use std::path::{Path, PathBuf};

use wpi_core::switch::{ENGINEERING_SBL3_PARTITION, SPEC_A_HACK_PARTITION};
use wpi_core::{Bus, Mode, Phone, Session};
use wpi_ffu::{Ffu, FileSource};
use wpi_gpt::Gpt;

use super::Run;
use crate::error::{Error, Result};
use crate::flash::Kept;
use crate::hooks::SwitchHooks;
use crate::store::ProfileStore;

/// Which unlock and relock fit a phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Generation {
    /// Bootloader Spec A with a flash application of protocol 1, or a phone
    /// in emergency mode: [`super::unlock_firmware_v1`] and
    /// [`super::relock_firmware_v1`].
    SpecA,
    /// Bootloader Spec B: [`super::unlock_uefi_and_boot`] and
    /// [`super::relock_uefi_and_boot`].
    SpecB,
}

/// What the view model finds out about a phone before it offers an unlock
/// or a relock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneFacts {
    /// The mode the phone is in.
    pub mode: Mode,
    /// Which flows fit.
    pub generation: Generation,
    /// The platform ID, in flash mode.
    pub platform_id: Option<String>,
    /// The hash of the root key: from flash mode (`RRKH`, else the phone
    /// information) or emergency download mode; 32 zeros when neither has
    /// one, as the original takes it.
    pub root_key_hash: Option<Vec<u8>>,
    /// The boot loader takes unsigned data (`IsBootLoaderUnlocked`): the
    /// phone is authenticated, has an R&D certificate, or the fuse for
    /// secure FFU images is not blown.
    pub boot_loader_unlocked: bool,
    /// Spec B: the partition table has `IS_UNLOCKED` or `BACKUP_EFIESP`, so
    /// the unlock runs as a re-unlock (`ReUnlockDevice`). Spec A: the
    /// partition table has `HACK`, which every unlock by this tool adds.
    pub already_unlocked: bool,
    /// Spec A: the partition table has `IS_UNLOCKED_SBL3`: the unlock put an
    /// engineering SBL3 in place, the only one with mass storage mode.
    pub engineering_sbl3: bool,
    /// Spec B: the partition table has `BACKUP_EFIESP`, which only an unlock
    /// that stopped between its two flashes of EFIESP leaves behind. The
    /// next unlock finishes that one, whatever `already_unlocked` says.
    pub unlock_stopped: bool,
}

/// Looks at a phone in flash mode or emergency mode the way the view model
/// does before an unlock or a relock. A Spec B phone has its partition
/// table read, through the boot manager when its boot loader is secure.
pub fn inspect<B: Bus>(
    hooks: &mut SwitchHooks<'_>,
    session: &mut Session<B>,
    phone: Phone<B::Link>,
) -> Result<(PhoneFacts, Kept<B::Link>)> {
    let mut run = Run::new(hooks, session, phone);
    let facts = match run.mode() {
        Some(Mode::Flash) => {
            let flash = run.t.flash()?;
            let rkh = flash.read_param("RRKH").ok();
            let security = flash.read_security_status().ok();
            let info = match flash.read_phone_info(true) {
                Ok(info) => info,
                Err(error) => {
                    run.log(&error.to_string());
                    return Err(Error::failed(
                        "Phone is not responding in Flash mode.",
                        None,
                    ));
                }
            };
            let unlocked = match security {
                Some(status) => {
                    status.authentication_status
                        || status.rdc_status
                        || !status.secure_ffu_efuse_status
                }
                None => !info.is_bootloader_secure,
            };
            let root_key_hash = rkh
                .filter(|hash| !hash.is_empty())
                .or_else(|| info.root_key_hash.clone())
                .or_else(|| Some(vec![0; 32]));
            let generation = if info.flash_app_protocol_version_major < 2 {
                Generation::SpecA
            } else {
                Generation::SpecB
            };
            let platform_id = info.platform_id.clone();
            let (already_unlocked, unlock_stopped, engineering_sbl3) = match generation {
                Generation::SpecB => {
                    let gpt: Gpt = run.flasher(false, |flasher, t| flasher.read_gpt(t))?;
                    let stopped = gpt.partition("BACKUP_EFIESP").is_some();
                    (
                        gpt.partition("IS_UNLOCKED").is_some() || stopped,
                        stopped,
                        false,
                    )
                }
                // The original does not look, and offers the unlock again.
                // The partition table is read only when the boot loader
                // takes unsigned data: the flash application gives it then,
                // without a restart in the boot manager. A locked phone was
                // not unlocked before.
                Generation::SpecA if unlocked => {
                    match run.flasher(false, |flasher, t| flasher.read_gpt(t)) {
                        Ok(gpt) => (
                            gpt.partition(SPEC_A_HACK_PARTITION).is_some(),
                            false,
                            gpt.partition(ENGINEERING_SBL3_PARTITION).is_some(),
                        ),
                        Err(error) => {
                            run.log(&format!("The partition table could not be read: {error}"));
                            (false, false, false)
                        }
                    }
                }
                Generation::SpecA => (false, false, false),
            };
            PhoneFacts {
                mode: Mode::Flash,
                generation,
                platform_id,
                root_key_hash,
                boot_loader_unlocked: unlocked,
                already_unlocked,
                unlock_stopped,
                engineering_sbl3,
            }
        }
        Some(mode @ (Mode::QualcommDownload | Mode::QualcommFlash)) => {
            let root_key_hash = match run.t.phone_mut() {
                Some(Phone::QualcommDownload(serial)) => qcom_edl::Download::new(serial)
                    .get_rkh()
                    .ok()
                    .map(|hash| hash.to_vec()),
                _ => None,
            };
            PhoneFacts {
                mode,
                generation: Generation::SpecA,
                platform_id: None,
                root_key_hash,
                boot_loader_unlocked: false,
                already_unlocked: false,
                unlock_stopped: false,
                engineering_sbl3: false,
            }
        }
        found => {
            return Err(crate::error::Error::UnexpectedMode {
                wanted: Mode::Flash,
                found,
            });
        }
    };
    Ok((facts, run.t.into_phone()))
}

/// Whether an FFU image is for the phone: its platform ID starts the one of
/// the phone, without regard to case.
pub fn ffu_fits_phone(ffu: &Path, platform_id: &str) -> Result<bool> {
    let image = Ffu::<FileSource>::open(ffu)?;
    let start = image.platform_id();
    Ok(platform_id
        .get(..start.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(start)))
}

/// Whether the EFIESP patch of the unlock supports the OS version of an FFU
/// image (`SecureBootHack-V2-EFIESP` for Spec B, `-V1.1-` for Spec A).
pub fn ffu_supported_for_unlock(ffu: &Path, spec_b: bool) -> Result<bool> {
    let version = Ffu::<FileSource>::open(ffu)?.os_version()?.to_string();
    let engine = wpi_imagepatch::default_engine()?;
    Ok(wpi_imagepatch::supports_os_version(
        &engine,
        wpi_imagepatch::unlock_definition(spec_b),
        &version,
    )?)
}

/// Whether the unlock needs a donor FFU besides the profile FFU.
pub fn donor_ffu_needed(profile_ffu: &Path, spec_b: bool) -> Result<bool> {
    Ok(!ffu_supported_for_unlock(profile_ffu, spec_b)?)
}

/// The profile FFU of the repository for a phone, or the failure the
/// original reports ("Profile FFU missing").
pub fn find_profile_ffu(store: &mut dyn ProfileStore, platform_id: &str) -> Result<PathBuf> {
    store.profile_ffu(platform_id).ok_or_else(|| {
        Error::failed(
            "Profile FFU missing",
            Some("No profile FFU has been found in the repository for your device. You can add a profile FFU within the download section of the tool or by using the command line."),
        )
    })
}

/// The donor FFU of the repository, or the failure the original reports.
pub fn find_donor_ffu(store: &mut dyn ProfileStore, spec_b: bool) -> Result<PathBuf> {
    let engine = wpi_imagepatch::default_engine()?;
    let definition = wpi_imagepatch::unlock_definition(spec_b);
    let supports = |version: &str| {
        wpi_imagepatch::supports_os_version(&engine, definition, version).unwrap_or(false)
    };
    store.donor_ffu(&supports).ok_or_else(|| {
        Error::failed(
            "No donor-FFU found with supported OS version",
            Some("No donor-FFU has been found in the repository with a supported OS version. You can add a donor-FFU within the download section of the tool or by using the command line. A donor-FFU can be for a different device and a different CPU than your device. It is only used to gather Operating System specific binaries to be patched and used as part of the unlock process."),
        )
    })
}

/// The first of `folders` that holds a loader for the hash of the root key
/// of a phone with Bootloader Spec A, as [`unlock_firmware_v1`] takes them
/// from the folder of the loaders. The firmware download of LumiaDB puts
/// these loaders (a `.hex` file with an `.mbn` image) next to the FFU image
/// of the product type. The original only takes a folder that the user
/// chooses.
///
/// [`unlock_firmware_v1`]: super::unlock_firmware_v1
pub fn find_loaders_folder<'a>(
    folders: impl IntoIterator<Item = &'a Path>,
    root_key_hash: Option<&[u8]>,
) -> Option<PathBuf> {
    folders
        .into_iter()
        .find(|folder| {
            !wpi_qcom_image::possible_loaders_for_root_key_hash(folder, root_key_hash).is_empty()
        })
        .map(Path::to_path_buf)
}

/// The emergency programmer of the repository for the hash of the root key
/// and the product type of a phone (`GetProgrammerPath`).
pub fn find_programmer(
    store: &mut dyn ProfileStore,
    root_key_hash: Option<&[u8]>,
    phone_type: Option<&str>,
) -> Option<PathBuf> {
    store.programmer(root_key_hash, phone_type)
}
