//! What the view models and the command line decide before an unlock or a
//! relock: which flow fits the phone (`LumiaUnlockBootViewModel`), and
//! which files of the repository it gets when none were given.

use std::path::{Path, PathBuf};
use std::time::Duration;

use qcom_edl::{BadAnswer, Download, QualcommSerial, Sahara};
use wpi_core::switch::{ENGINEERING_SBL3_PARTITION, SPEC_A_HACK_PARTITION};
use wpi_core::{Bus, DEFAULT_TRANSFER_TIMEOUT, Mode, Phone, Session};
use wpi_ffu::{Ffu, FileSource};
use wpi_gpt::Gpt;
use wpi_transport::Transport;

use super::Run;
use crate::error::{Error, Result};
use crate::flash::Kept;
use crate::hooks::SwitchHooks;
use crate::store::ProfileStore;

/// Which unlock and relock fit a phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Generation {
    /// Bootloader Spec A with a flash application of protocol 1, or a phone
    /// in emergency mode whose boot ROM does not speak Sahara:
    /// [`super::unlock_firmware_v1`] and [`super::relock_firmware_v1`].
    SpecA,
    /// Bootloader Spec B, or a phone in emergency mode whose boot ROM speaks
    /// Sahara: [`super::unlock_uefi_and_boot`] and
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
            let (generation, root_key_hash, told) = match run.t.phone_mut() {
                Some(Phone::QualcommDownload(serial)) => ask_boot_rom(serial),
                _ => (Generation::SpecA, None, Vec::new()),
            };
            for line in told {
                run.log(&line);
            }
            PhoneFacts {
                mode,
                generation,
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

/// How long the hello of a boot ROM that speaks Sahara is waited for. It
/// sends it by itself when the phone is connected.
const HELLO_WAIT: Duration = Duration::from_secs(3);

/// A number that the boot ROM sent with its lowest byte first, as it is
/// usually written.
fn number(bytes: &[u8]) -> String {
    bytes
        .iter()
        .rev()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

/// Asks the boot ROM of a phone in emergency download mode for the hash of
/// its root key, and tells which kind of phone it is by the protocol that
/// the boot ROM speaks. Also gives lines for the log.
///
/// The boot ROM of the newer chips (Spec B) speaks Sahara and says hello by
/// itself. It is asked in Sahara, which the original does not do here: the
/// request of the older protocol is a packet that such a boot ROM does not
/// know, and after it a Lumia 550 took no more packets until it was
/// restarted. A boot ROM that says nothing is asked as before.
fn ask_boot_rom<T: Transport>(
    serial: &mut QualcommSerial<T>,
) -> (Generation, Option<Vec<u8>>, Vec<String>) {
    let _ = serial.set_timeout(HELLO_WAIT);
    let mut sahara = Sahara::new(serial);
    let answer = sahara.chip_info();
    let said_hello = sahara.hello().is_some();
    let _ = serial.set_timeout(DEFAULT_TRANSFER_TIMEOUT);
    match answer {
        Ok(info) => {
            let mut told = vec!["The boot ROM of the phone speaks Sahara.".to_owned()];
            if let Some(serial_number) = &info.serial_number {
                told.push(format!("Chip serial number: {}", number(serial_number)));
            }
            // The ID is the first eight bytes; some chips repeat it.
            if let Some(id) = info.hardware_id.as_deref().and_then(|id| id.get(..8)) {
                told.push(format!("Hardware ID: {}", number(id)));
            }
            let hash = info.root_key_hashes.first().map(|hash| hash.to_vec());
            (Generation::SpecB, hash, told)
        }
        Err(qcom_edl::Error::BadConnection(BadAnswer::Receive(_))) if !said_hello => {
            // Sahara has no frames; the older protocol has.
            serial.set_encode_commands(true);
            serial.set_decode_responses(true);
            let hash = Download::new(serial).get_rkh().ok();
            (
                Generation::SpecA,
                hash.map(|hash| hash.to_vec()),
                Vec::new(),
            )
        }
        Err(error) => (
            Generation::SpecB,
            None,
            vec![format!(
                "The boot ROM of the phone speaks Sahara, but it could not be asked: {error}. \
                 Restart the phone to ask it again."
            )],
        ),
    }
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

#[cfg(test)]
mod tests {
    use qcom_edl::{decode_frame, encode_frame};
    use wpi_transport::testing::{RespondingTransport, ScriptedTransport};

    use super::*;

    fn packet(command: u32, body: &[u32]) -> Vec<u8> {
        let length = 8 + 4 * body.len() as u32;
        let words = [command, length].into_iter().chain(body.iter().copied());
        words.flat_map(u32::to_le_bytes).collect()
    }

    fn hello() -> Vec<u8> {
        packet(1, &[2, 1, 0x400, 0, 0, 0, 0, 0, 0, 0])
    }

    #[test]
    fn a_boot_rom_that_says_hello_is_asked_in_sahara() {
        let mut phone = ScriptedTransport::new([
            hello(),
            packet(0x0B, &[]),
            packet(0x0E, &[3, 0x20]),
            vec![0x11; 0x20],
            packet(0x0E, &[1, 4]),
            vec![0x8C, 0xDC, 0x4C, 0x5B],
            packet(0x0E, &[2, 0x18]),
            [[0xE1, 0x60, 0x09, 0x00, 0x2A, 0x00, 0x00, 0x00]; 3].concat(),
        ]);
        let mut serial = QualcommSerial::new(&mut phone);
        let (generation, hash, told) = ask_boot_rom(&mut serial);
        assert_eq!(generation, Generation::SpecB);
        assert_eq!(hash, Some(vec![0x11; 0x20]));
        assert_eq!(
            told,
            [
                "The boot ROM of the phone speaks Sahara.",
                "Chip serial number: 5B4CDC8C",
                "Hardware ID: 0000002A000960E1",
            ]
        );
        // Nothing of the older protocol went to it, and it is left waiting
        // for an image.
        let written = phone.written();
        assert!(written.iter().all(|sent| sent[0] != 0x7E), "{written:02X?}");
        assert_eq!(written.last().unwrap()[..4], [0x0C, 0, 0, 0]);
    }

    #[test]
    fn a_silent_boot_rom_is_asked_as_before() {
        let mut phone = RespondingTransport::new(|data: &[u8]| {
            assert_eq!(decode_frame(data).expect("a frame"), [0x18]);
            let mut answer = vec![0x18, 0x01, 0x00];
            answer.extend([0x22; 0x20]);
            vec![encode_frame(&answer).unwrap()]
        });
        let mut serial = QualcommSerial::new(&mut phone);
        let (generation, hash, told) = ask_boot_rom(&mut serial);
        assert_eq!(generation, Generation::SpecA);
        assert_eq!(hash, Some(vec![0x22; 0x20]));
        assert!(told.is_empty());
        assert_eq!(phone.written().len(), 1);
    }

    #[test]
    fn a_sahara_boot_rom_that_is_past_its_hello_gets_nothing_sent() {
        // What a Lumia 550 had waiting after it was asked in the older
        // protocol: the end of the transfer, "invalid command".
        let mut phone = ScriptedTransport::new([packet(0x04, &[13, 1])]);
        let mut serial = QualcommSerial::new(&mut phone);
        let (generation, hash, told) = ask_boot_rom(&mut serial);
        assert_eq!(generation, Generation::SpecB);
        assert_eq!(hash, None);
        assert!(told[0].contains("Restart the phone"), "{told:?}");
        assert!(phone.written().is_empty());
    }
}
