//! The flash application.

mod mmos;
mod raw;
mod secure;
#[cfg(test)]
mod testing;
mod types;

use std::ops::{Deref, DerefMut};

use wpi_bytes::{be, text};
use wpi_gpt::Gpt;
use wpi_transport::Transport;

use crate::error::Error;
use crate::info::{InfoAnswer, PhoneInfoState};
use crate::mode::{ModeChange, PhoneMode};
use crate::terminal::TerminalResponse;
use crate::uefi::{
    NokiaUefi, SecureBootKeyType, check_accepted, check_flash_result, gpt_chunk_from_answer,
    gpt_from_answer, request, short_answer,
};

pub use types::{FfuProtocol, FlashAppPhoneInfo, FlashOptions, FlashVersion, Fuse, SecurityStatus};

/// The partitions that the phone can keep in memory during a flash.
const RAM_BACKUP_PARTITIONS: [&str; 5] = ["MODEM_FSG", "MODEM_FS1", "MODEM_FS2", "SSD", "DPP"];

/// What a question for a parameter gave.
enum Param {
    /// The value.
    Value(Vec<u8>),
    /// No value, in a way that the original takes for "the phone does not
    /// have this": no answer at all or one without room for a value. Its own
    /// operations go on after this.
    Missing(Error),
}

/// A connection to the flash application.
///
/// The commands that all applications know are reached through this type as
/// well, see [`NokiaUefi`].
#[derive(Debug)]
pub struct FlashApp<T> {
    uefi: NokiaUefi<T>,
    info: FlashAppPhoneInfo,
    security_status: Option<SecurityStatus>,
}

impl<T> Deref for FlashApp<T> {
    type Target = NokiaUefi<T>;

    fn deref(&self) -> &Self::Target {
        &self.uefi
    }
}

impl<T> DerefMut for FlashApp<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.uefi
    }
}

impl<T: Transport> FlashApp<T> {
    /// Takes over a connection and sets the default time limits.
    pub fn new(transport: T) -> Result<Self, Error> {
        Ok(Self {
            uefi: NokiaUefi::new(transport)?,
            info: FlashAppPhoneInfo::default(),
            security_status: None,
        })
    }

    /// Gives the connection back.
    pub fn into_inner(self) -> T {
        self.uefi.into_inner()
    }

    /// What was read about the phone so far, without asking it.
    pub fn info(&self) -> &FlashAppPhoneInfo {
        &self.info
    }

    // ----------------------------------------------------------------
    // Questions
    // ----------------------------------------------------------------

    /// Reads what the flash application tells about itself and the phone
    /// (`NOKV`), and with `extended` also the firmware version and the hash
    /// of the root key (parameters `FVER` and `RRKH`).
    ///
    /// The phone is asked once for each of the two; later calls give what
    /// was read. A phone that does not know `NOKV` gives empty information.
    /// The two parameters are `None` when the phone does not give them;
    /// [`NokiaUefi::last_communication_failed`] tells whether it was silent.
    pub fn read_phone_info(&mut self, extended: bool) -> Result<FlashAppPhoneInfo, Error> {
        if self.info.state == PhoneInfoState::Empty {
            let answer = self.uefi.execute(b"NOKV")?;
            if let Some(answer) = InfoAnswer::new(&answer)? {
                // Nothing is kept of an answer that cannot be read to its end.
                let mut info = self.info.clone();
                info.apply(&answer)?;
                self.info = info;
            }
            self.info.state = PhoneInfoState::Basic;
        }
        self.info.is_bootloader_secure =
            !(self.info.authenticated || self.info.rdc_present || !self.info.secure_ffu_enabled);

        if extended && self.info.state == PhoneInfoState::Basic {
            self.info.firmware = match self.query_param("FVER")? {
                Param::Value(value) => Some(param_text(&value)),
                Param::Missing(_) => None,
            };
            self.info.root_key_hash = self.param_or_none("RRKH")?;
            self.info.state = PhoneInfoState::Extended;
        }
        Ok(self.info.clone())
    }

    /// Whether the flash application insists on signed images, the way the
    /// original decides it before it asks for the partition table: a phone
    /// that stays silent is taken for one that does not.
    fn is_bootloader_secure(&mut self) -> Result<bool, Error> {
        match self.read_phone_info(false) {
            Ok(info) => Ok(info.is_bootloader_secure),
            Err(Error::BadConnection(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Reads the partition table (`NOKT`).
    ///
    /// The flash application only gives it with an unlocked boot loader;
    /// the phone is not even asked when [`read_phone_info`](Self::read_phone_info)
    /// says that it is locked.
    pub fn read_gpt(&mut self) -> Result<Gpt, Error> {
        let answer = self.read_gpt_answer()?;
        gpt_from_answer(&answer)
    }

    /// Reads the first sectors of the disk (`NOKT`): the protective MBR and
    /// the partition table, at the start of a buffer of `size` bytes that is
    /// zero otherwise. `size` is at least 0x4400.
    ///
    /// The result can be flashed back to the start of the disk as a chunk
    /// that changes nothing. The same limits as for
    /// [`read_gpt`](Self::read_gpt) apply.
    pub fn gpt_chunk(&mut self, size: u32) -> Result<Vec<u8>, Error> {
        let answer = self.read_gpt_answer()?;
        gpt_chunk_from_answer(&answer, size)
    }

    fn read_gpt_answer(&mut self) -> Result<Vec<u8>, Error> {
        if self.is_bootloader_secure()? {
            return Err(Error::BootloaderLocked);
        }
        let answer = self.uefi.read_gpt_answer()?;
        check_flash_result(&answer)?;
        Ok(answer)
    }

    /// Asks for a parameter (`NOKXFR`) and gives its value. A name has at
    /// most four characters.
    pub fn read_param(&mut self, param: &str) -> Result<Vec<u8>, Error> {
        match self.query_param(param)? {
            Param::Value(value) => Ok(value),
            Param::Missing(error) => Err(error),
        }
    }

    fn query_param(&mut self, param: &str) -> Result<Param, Error> {
        let name = text::ascii_bytes(param);
        if name.len() > 4 {
            return Err(Error::InvalidArgument(
                "the name of a parameter has at most 4 characters",
            ));
        }
        let mut request = request(b"NOKXFR", 0x0B);
        request[7..7 + name.len()].copy_from_slice(&name);

        let answer = match self.uefi.execute(&request) {
            Ok(answer) => answer,
            Err(error) => return Ok(Param::Missing(error)),
        };
        if answer.len() < 0x10 {
            return Ok(Param::Missing(short_answer(&answer)));
        }
        // The length of the value is one byte at 0x10, the value follows.
        let length = usize::from(*answer.get(0x10).ok_or(Error::BadAnswer)?);
        let value = wpi_bytes::slice(&answer, 0x11, length)?;
        Ok(Param::Value(value.to_vec()))
    }

    fn param_or_none(&mut self, param: &str) -> Result<Option<Vec<u8>>, Error> {
        Ok(match self.query_param(param)? {
            Param::Value(value) => Some(value),
            Param::Missing(_) => None,
        })
    }

    /// Asks for a parameter that holds text.
    pub fn read_string_param(&mut self, param: &str) -> Result<String, Error> {
        Ok(param_text(&self.read_param(param)?))
    }

    /// Asks whether the storage of the phone is encrypted with BitLocker
    /// (parameter `BITL`). Phones that do not report it answer with an
    /// error; it is not known which versions of the application do.
    pub fn read_bitlocker_state(&mut self) -> Result<bool, Error> {
        let value = self.read_param("BITL")?;
        value
            .first()
            .map(|state| *state == 1)
            .ok_or(Error::BadAnswer)
    }

    /// Reads the security flags of the phone (parameter `FCS`): one bit for
    /// each [`Fuse`].
    pub fn read_security_flags(&mut self) -> Result<u32, Error> {
        let value = self.read_param("FCS")?;
        if value.len() != 4 {
            return Err(Error::BadAnswer);
        }
        Ok(be::read_u32(&value, 0)?)
    }

    /// Whether a fuse of the phone is blown.
    pub fn read_fuse_status(&mut self, fuse: Fuse) -> Result<bool, Error> {
        Ok(fuse.is_set_in(self.read_security_flags()?))
    }

    /// Reads the charge level of the battery (parameter `CS`).
    pub fn read_current_charge_level(&mut self) -> Result<u32, Error> {
        let value = self.read_charging_status()?;
        Ok(be::read_u32(&value, 0)?.wrapping_add(1))
    }

    /// Reads the charge current of the battery (parameter `CS`).
    pub fn read_current_charge_current(&mut self) -> Result<i32, Error> {
        let value = self.read_charging_status()?;
        // The phone sends the current with its sign turned around.
        Ok(be::read_i32(&value, 4)?.wrapping_neg())
    }

    fn read_charging_status(&mut self) -> Result<Vec<u8>, Error> {
        let value = self.read_param("CS")?;
        if value.len() != 8 {
            return Err(Error::BadAnswer);
        }
        Ok(value)
    }

    /// Reads the security state of the phone (parameter `SS`). The phone is
    /// asked once; later calls give what was read.
    pub fn read_security_status(&mut self) -> Result<SecurityStatus, Error> {
        match self.query_security_status()? {
            Ok(status) => Ok(status),
            Err(error) => Err(error),
        }
    }

    /// The security state, or the reason why the original would go on
    /// without one.
    fn query_security_status(&mut self) -> Result<Result<SecurityStatus, Error>, Error> {
        if let Some(status) = self.security_status {
            return Ok(Ok(status));
        }
        let value = match self.query_param("SS")? {
            Param::Value(value) => value,
            Param::Missing(error) => return Ok(Err(error)),
        };
        let flag = |index: usize| value.get(index).map(|byte| *byte != 0);
        let status = (|| {
            Some(SecurityStatus {
                is_test_device: *value.first()?,
                platform_secure_boot_status: flag(1)?,
                secure_ffu_efuse_status: flag(2)?,
                debug_status: flag(3)?,
                rdc_status: flag(4)?,
                authentication_status: flag(5)?,
                uefi_secure_boot_status: flag(6)?,
                crypto_hardware_key: flag(7)?,
            })
        })()
        .ok_or(Error::BadAnswer)?;
        self.security_status = Some(status);
        Ok(Ok(status))
    }

    /// Whether the flash application takes unsigned data, see
    /// [`SecurityStatus::is_bootloader_unlocked`].
    pub fn is_bootloader_unlocked(&mut self) -> Result<bool, Error> {
        Ok(self.read_security_status()?.is_bootloader_unlocked())
    }

    /// Fails when the phone says that its boot loader is locked. Like the
    /// original, a phone that does not tell its security state is not
    /// stopped here: it refuses the data itself when it has to.
    fn require_unlocked(&mut self) -> Result<(), Error> {
        match self.query_security_status()? {
            Ok(status) if !status.is_bootloader_unlocked() => Err(Error::BootloaderLocked),
            _ => Ok(()),
        }
    }

    /// Reads the versions of the flash application and its protocol
    /// (parameter `FAI`).
    pub fn flash_version(&mut self) -> Result<FlashVersion, Error> {
        let value = self.read_param("FAI")?;
        if value.len() < 6 {
            return Err(Error::BadAnswer);
        }
        Ok(FlashVersion {
            protocol_major: value[1],
            protocol_minor: value[2],
            application_major: value[3],
            application_minor: value[4],
        })
    }

    /// Reads which flash protocols the phone takes (parameter `SFPI`), as
    /// bits of [`FfuProtocol`].
    pub fn read_secure_ffu_supported_protocol_mask(&mut self) -> Result<u16, Error> {
        let value = self.read_param("SFPI")?;
        Ok(be::read_u16(&value, 0)?)
    }

    /// Sends a terminal challenge (`NOKXFT`) and reads what the phone says
    /// about itself: its public ID and the hash of its root key.
    pub fn terminal_response(&mut self) -> Result<TerminalResponse, Error> {
        const ASSK_MASK: [u8; 16] = [1, 0, 16, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64];
        let mut request = request(b"NOKXFT", 0xAC);
        request[7] = 1;
        // One subblock of type 0x18 and length 0x9C, for ASIC 0.
        request[0x08..0x0C].copy_from_slice(&0x18u32.to_be_bytes());
        request[0x0C..0x10].copy_from_slice(&0x9Cu32.to_be_bytes());
        request[0x14..0x24].copy_from_slice(&ASSK_MASK);

        let answer = self.uefi.execute(&request)?;
        if answer.len() <= 0x20 {
            return Err(short_answer(&answer));
        }
        let length = answer.len() as u64;
        let outer = u64::from(be::read_u32(&answer, 0x14)?);
        let inner = u64::from(wpi_bytes::le::read_u32(&answer, 0x1C)?);
        if outer != length - 0x18 || inner != length - 0x20 {
            return Err(Error::BadAnswer);
        }
        TerminalResponse::parse(&answer, 0x18)
    }

    // ----------------------------------------------------------------
    // Commands
    // ----------------------------------------------------------------

    /// Sets a parameter (`NOKXFW`). A name has at most four characters.
    ///
    /// The request of the original is as long as the header and the name
    /// together, so a value that is shorter than the name is followed by
    /// zeros, and a value that is longer does not fit and is never sent.
    /// The first is kept here. For the second the request is made long
    /// enough for the value; that case could not be compared with the
    /// original.
    pub fn write_param(&mut self, param: &str, value: &[u8]) -> Result<(), Error> {
        let name = text::ascii_bytes(param);
        if name.len() > 4 {
            return Err(Error::InvalidArgument(
                "the name of a parameter has at most 4 characters",
            ));
        }
        let length = u32::try_from(value.len())
            .map_err(|_| Error::InvalidArgument("the value of a parameter is too long"))?;

        let mut request = request(b"NOKXFW", 15 + name.len().max(value.len()));
        request[7..7 + name.len()].copy_from_slice(&name);
        request[11..15].copy_from_slice(&length.to_be_bytes());
        request[15..15 + value.len()].copy_from_slice(value);

        let answer = self.uefi.execute(&request)?;
        check_accepted(&answer, "the parameter write")
    }

    /// Restarts the phone into mass storage mode (`NOKM`).
    ///
    /// A phone that goes without an answer has taken the command.
    pub fn reset_to_mass_storage_mode(&mut self) -> Result<ModeChange, Error> {
        match self.uefi.execute(b"NOKM") {
            Ok(answer) => check_accepted(&answer, "the restart to mass storage mode")?,
            Err(Error::BadConnection(_)) => {}
            Err(error) => return Err(error),
        }
        Ok(ModeChange::Reconnect(PhoneMode::MassStorage))
    }

    /// Makes the phone keep a copy of a partition in memory (`NOKXFB`), so
    /// that it survives a flash that overwrites it. Only `MODEM_FSG`,
    /// `MODEM_FS1`, `MODEM_FS2`, `SSD` and `DPP` can be kept.
    pub fn backup_partition_to_ram(&mut self, partition_name: &str) -> Result<(), Error> {
        let name = partition_name.to_uppercase();
        if !RAM_BACKUP_PARTITIONS.contains(&name.as_str()) {
            return Err(Error::InvalidArgument(
                "only MODEM_FSG, MODEM_FS1, MODEM_FS2, SSD and DPP can be backed up to RAM",
            ));
        }
        let mut request = request(b"NOKXFB", 84);
        request[0x07] = 1; // One subblock,
        request[0x08] = 6; // "create partition backup to RAM",
        request[0x09..0x0B].copy_from_slice(&73u16.to_be_bytes()); // of 73 bytes.
        let name = text::utf16le_bytes(&name);
        request[0x0C..0x0C + name.len()].copy_from_slice(&name);

        let answer = self.uefi.execute(&request)?;
        check_flash_result(&answer)
    }

    /// Erases a partition (`NOKXFP`). The name has at most 35 characters.
    ///
    /// `Data` can always be erased, other partitions only on a phone with
    /// an RDC or after authentication. The original does not look at the
    /// answer, so what the phone says to a refused erase is not known; only
    /// a missing answer is an error here.
    pub fn erase_partition(&mut self, partition_name: &str) -> Result<(), Error> {
        let name = text::utf16le_bytes(partition_name);
        if name.len() > 2 * 0x23 {
            return Err(Error::InvalidArgument(
                "the name of a partition has at most 35 characters",
            ));
        }
        let mut request = request(b"NOKXFP", 0x50);
        request[0x06] = 1; // Version of the protocol.
        request[0x08..0x08 + name.len()].copy_from_slice(&name);
        self.uefi.execute(&request).map(|_| ())
    }

    /// Starts asynchronous flashing (`NOKXFFS`).
    pub fn start_async_flash(&mut self) -> Result<(), Error> {
        let mut request = request(b"NOKXFFS", 14);
        request[8] = 1; // Version of the protocol.
        self.uefi.execute(&request).map(|_| ())
    }

    /// Ends asynchronous flashing (`NOKXFFE`).
    pub fn end_async_flash(&mut self) -> Result<(), Error> {
        self.uefi.execute(b"NOKXFFE").map(|_| ())
    }

    /// Resets the modem settings to those of the factory (`NOKG`): erases
    /// `MODEM_FS1` and `MODEM_FS2` and restores `MODEM_FSG` to `MODEM_FS1`.
    pub fn factory_reset(&mut self) -> Result<(), Error> {
        self.uefi.execute(b"NOKG").map(|_| ())
    }

    /// Provisions the keys for UEFI Secure Boot (`NOKXFK`).
    pub fn provision_secure_boot_keys(&mut self, key_type: SecureBootKeyType) -> Result<(), Error> {
        self.uefi.provision_keys(b"NOKXFK", key_type)
    }

    /// Switches the phone off (`NOKZ`).
    ///
    /// The original does not care whether an answer comes; here a missing
    /// answer is an error that a caller may well ignore.
    pub fn shutdown(&mut self) -> Result<ModeChange, Error> {
        self.uefi.execute(b"NOKZ")?;
        Ok(ModeChange::Reconnect(PhoneMode::Off))
    }

    /// Restarts the phone (`NOKR`). There is no answer.
    ///
    /// The original takes a failure to send this for a phone that is
    /// already restarting and goes on.
    pub fn reset_phone(&mut self) -> Result<ModeChange, Error> {
        self.uefi.send(b"NOKR")?;
        Ok(ModeChange::Reconnect(PhoneMode::Restart))
    }

    /// Restarts the phone into the phone info application with the command
    /// of old flash applications (`NOKP`). There is no answer. Applications
    /// of version 2 and later have
    /// [`switch_to_phone_info_app`](NokiaUefi::switch_to_phone_info_app).
    pub fn switch_to_phone_info_app_legacy(&mut self) -> Result<ModeChange, Error> {
        self.uefi.send(b"NOKP")?;
        Ok(ModeChange::Reconnect(PhoneMode::PhoneInfo))
    }
}

/// The text of a parameter: ASCII without the zeros around it.
fn param_text(value: &[u8]) -> String {
    let text = text::read_ascii(value, 0, value.len()).unwrap_or_default();
    text.trim_matches('\0').to_owned()
}

#[cfg(test)]
mod tests {
    use wpi_transport::testing::ScriptedTransport;

    use super::testing::{
        OK, flash_app, gpt_answer, info_answer, param_answer, security_status_answer,
    };
    use super::*;
    use crate::error::FlashError;
    use crate::info::FlashAppType;

    /// The answer to `NOKV` of a phone that insists on signed images.
    const LOCKED_INFO: &[u8] =
        b"NOKV\0\x02\x02\x00\x02\x1B\x01\x0F\x00\x08\x03\x01\x01\x01\x00\x00\x01\x01";

    #[test]
    fn basic_information_asks_one_question() {
        let mut app = flash_app(&[&info_answer(5, 0x10_0000, true)]);
        let info = app.read_phone_info(false).unwrap();
        assert_eq!(info.state, PhoneInfoState::Basic);
        assert_eq!(info.app, Some(FlashAppType::FlashApp));
        assert_eq!(info.write_buffer_size, 0x10_0000);
        assert_eq!(info.secure_ffu_supported_protocol_mask, 5);
        assert!(info.mmos_over_usb_supported);
        assert!(!info.is_bootloader_secure);
        assert_eq!(app.read_phone_info(false).unwrap(), info);
        assert_eq!(app.info(), &info);
        assert_eq!(app.into_inner().written(), [b"NOKV"]);
    }

    #[test]
    fn extended_information_asks_for_two_parameters_once() {
        let mut app = flash_app(&[
            LOCKED_INFO,
            &param_answer(b"02040.00021.15235.50000\0\0"),
            &param_answer(&[0xAB; 32]),
        ]);
        let basic = app.read_phone_info(false).unwrap();
        assert!(basic.is_bootloader_secure);
        assert_eq!(basic.firmware, None);

        let info = app.read_phone_info(true).unwrap();
        assert_eq!(info.state, PhoneInfoState::Extended);
        assert_eq!(info.firmware.as_deref(), Some("02040.00021.15235.50000"));
        assert_eq!(info.root_key_hash.as_deref(), Some(&[0xAB; 32][..]));
        assert_eq!(app.read_phone_info(true).unwrap(), info);
        assert_eq!(app.read_phone_info(false).unwrap(), info);
        assert_eq!(
            app.into_inner().written(),
            [&b"NOKV"[..], b"NOKXFR\0FVER", b"NOKXFR\0RRKH"]
        );
    }

    #[test]
    fn parameters_that_the_phone_does_not_give_stay_empty() {
        let mut phone = ScriptedTransport::default();
        phone.answer(LOCKED_INFO).silence().answer(*b"NOKU");
        let mut app = FlashApp::new(phone).unwrap();
        let info = app.read_phone_info(true).unwrap();
        assert_eq!(info.state, PhoneInfoState::Extended);
        assert_eq!((info.firmware, info.root_key_hash), (None, None));

        // A value that is cut off is an error, and the question comes again.
        let mut app = flash_app(&[
            LOCKED_INFO,
            &param_answer(b"1.0")[..0x12],
            &param_answer(b"1.0"),
            &param_answer(&[1]),
        ]);
        assert!(matches!(app.read_phone_info(true), Err(Error::BadAnswer)));
        assert_eq!(app.info().state, PhoneInfoState::Basic);
        let info = app.read_phone_info(true).unwrap();
        assert_eq!(info.firmware.as_deref(), Some("1.0"));
        assert_eq!(app.into_inner().written().len(), 4);
    }

    #[test]
    fn information_of_phones_that_tell_little() {
        let mut app = flash_app(&[b"NOKU", b"NOKU", b"NOKU"]);
        let info = app.read_phone_info(true).unwrap();
        assert_eq!((info.state, info.app), (PhoneInfoState::Extended, None));

        let mut app = flash_app(&[]);
        assert!(matches!(
            app.read_phone_info(true),
            Err(Error::BadConnection(_))
        ));
        assert!(app.last_communication_failed());
        assert_eq!(app.info().state, PhoneInfoState::Empty);
        assert_eq!(app.into_inner().written(), [b"NOKV"]);

        // Half an answer: nothing of it is kept.
        let mut app = flash_app(&[&LOCKED_INFO[..LOCKED_INFO.len() - 1]]);
        assert!(matches!(app.read_phone_info(false), Err(Error::BadAnswer)));
        assert_eq!(app.info(), &FlashAppPhoneInfo::default());
    }

    #[test]
    fn the_partition_table_of_an_unlocked_phone() {
        let partitions = [("SBL1", 0x100, 0x1FF), ("UEFI", 0x4000, 0x6FFF)];
        let mut app = flash_app(&[
            &info_answer(1, 0, false),
            &gpt_answer(&partitions),
            &gpt_answer(&partitions),
        ]);
        let gpt = app.read_gpt().unwrap();
        assert_eq!(gpt.partitions.len(), 2);
        assert_eq!(gpt.partitions[1].name, "UEFI");
        assert_eq!(gpt.partitions[1].first_sector(), 0x4000);
        assert_eq!(gpt.header_offset(), 0);

        let chunk = app.gpt_chunk(0x4400).unwrap();
        assert_eq!(&chunk[0x1FE..0x208], b"\x55\xAAEFI PART");
        assert!(matches!(
            app.gpt_chunk(0x1000),
            Err(Error::BadConnection(_))
        ));
        assert_eq!(
            app.into_inner().written(),
            [b"NOKV", b"NOKT", b"NOKT", b"NOKT"]
        );
    }

    #[test]
    fn a_locked_phone_is_not_asked_for_its_partition_table() {
        let mut app = flash_app(&[LOCKED_INFO]);
        assert!(matches!(app.read_gpt(), Err(Error::BootloaderLocked)));
        assert!(matches!(
            app.gpt_chunk(0x4400),
            Err(Error::BootloaderLocked)
        ));
        assert_eq!(app.into_inner().written(), [b"NOKV"]);
    }

    #[test]
    fn answers_to_the_question_for_the_partition_table() {
        let mut refused = gpt_answer(&[]);
        refused[6..8].copy_from_slice(&[0x00, 0x12]);
        let mut phone = ScriptedTransport::default();
        // A phone that does not say what it is gets asked all the same.
        phone.silence().answer(refused);
        phone.answer(info_answer(1, 0, false));
        phone.answer(&gpt_answer(&[])[..0x4407]);
        phone.answer(*b"NOKU");
        let mut garbled = gpt_answer(&[]);
        garbled[0x208] = b'X';
        phone.answer(garbled);
        let mut app = FlashApp::new(phone).unwrap();

        assert!(matches!(
            app.read_gpt(),
            Err(Error::Flash(FlashError { code: 0x12 }))
        ));
        assert!(matches!(app.read_gpt(), Err(Error::BadAnswer)));
        assert!(matches!(app.read_gpt(), Err(Error::NotSupported)));
        assert!(matches!(app.read_gpt(), Err(Error::Gpt(_))));
        assert_eq!(
            app.into_inner().written(),
            [b"NOKV", b"NOKT", b"NOKV", b"NOKT", b"NOKT", b"NOKT"]
        );
    }

    #[test]
    fn a_parameter_and_its_readings() {
        let mut app = flash_app(&[
            &param_answer(&[1, 2, 3])[..],
            &param_answer(b"\0text\0\0"),
            &param_answer(&[1]),
            &param_answer(&[]),
            &param_answer(&[0x00, 0x00, 0x40, 0x05]),
            &param_answer(&[0x00, 0x00, 0x40, 0x05]),
            &param_answer(&[0, 0, 0, 0x63, 0xFF, 0xFF, 0xFE, 0x0C]),
            &param_answer(&[0, 0, 0, 0x63, 0xFF, 0xFF, 0xFE, 0x0C]),
            &param_answer(&[0, 2, 0, 2, 27, 0]),
            &param_answer(&[0x00, 0x1F]),
        ]);
        assert_eq!(app.read_param("ABCD").unwrap(), [1, 2, 3]);
        assert_eq!(app.read_string_param("FVER").unwrap(), "text");
        assert!(app.read_bitlocker_state().unwrap());
        assert!(matches!(app.read_bitlocker_state(), Err(Error::BadAnswer)));
        assert_eq!(app.read_security_flags().unwrap(), 0x4005);
        assert!(app.read_fuse_status(Fuse::Ssm).unwrap());
        assert_eq!(app.read_current_charge_level().unwrap(), 100);
        assert_eq!(app.read_current_charge_current().unwrap(), 500);
        assert_eq!(
            app.flash_version().unwrap(),
            FlashVersion {
                application_major: 2,
                application_minor: 27,
                protocol_major: 2,
                protocol_minor: 0,
            }
        );
        assert_eq!(app.read_secure_ffu_supported_protocol_mask().unwrap(), 0x1F);
        assert!(matches!(
            app.read_param("TOOLONG"),
            Err(Error::InvalidArgument(_))
        ));

        let sent = app.into_inner();
        let written = sent.written();
        assert_eq!(written[0], b"NOKXFR\0ABCD");
        let names: Vec<&[u8]> = written.iter().map(|w| &w[7..]).collect();
        assert_eq!(
            names,
            [
                &b"ABCD"[..],
                b"FVER",
                b"BITL",
                b"BITL",
                b"FCS\0",
                b"FCS\0",
                b"CS\0\0",
                b"CS\0\0",
                b"FAI\0",
                b"SFPI"
            ]
        );
    }

    #[test]
    fn parameters_with_answers_that_do_not_fit() {
        let mut app = flash_app(&[
            &param_answer(&[1, 2, 3])[..0x10],
            &param_answer(&[1, 2, 3])[..0x13],
            &param_answer(&[1, 2, 3])[..0x0F],
            b"NOKU",
            &param_answer(&[1, 2, 3]),
            &param_answer(&[1, 2, 3]),
            &param_answer(&[1, 2, 3, 4, 5]),
            &param_answer(&[1]),
        ]);
        assert!(matches!(app.read_param("X"), Err(Error::BadAnswer)));
        assert!(matches!(app.read_param("X"), Err(Error::BadAnswer)));
        assert!(matches!(app.read_param("X"), Err(Error::BadAnswer)));
        assert!(matches!(app.read_param("X"), Err(Error::NotSupported)));
        assert!(matches!(app.read_security_flags(), Err(Error::BadAnswer)));
        assert!(matches!(
            app.read_current_charge_level(),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(app.flash_version(), Err(Error::BadAnswer)));
        assert!(matches!(
            app.read_secure_ffu_supported_protocol_mask(),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(app.read_param("X"), Err(Error::BadConnection(_))));
    }

    #[test]
    fn the_security_state_is_asked_for_once() {
        let mut app = flash_app(&[&security_status_answer(false)]);
        let status = app.read_security_status().unwrap();
        assert_eq!(
            status,
            SecurityStatus {
                is_test_device: 0,
                platform_secure_boot_status: true,
                secure_ffu_efuse_status: true,
                debug_status: false,
                rdc_status: false,
                authentication_status: false,
                uefi_secure_boot_status: true,
                crypto_hardware_key: true,
            }
        );
        assert!(!app.is_bootloader_unlocked().unwrap());
        assert_eq!(app.into_inner().written(), [b"NOKXFR\0SS\0\0"]);

        // A failed question is asked again.
        let mut phone = ScriptedTransport::default();
        phone.silence().answer(param_answer(&[0, 1, 1, 0, 0, 0]));
        phone.answer(security_status_answer(true));
        let mut app = FlashApp::new(phone).unwrap();
        assert!(matches!(
            app.read_security_status(),
            Err(Error::BadConnection(_))
        ));
        assert!(matches!(
            app.is_bootloader_unlocked(),
            Err(Error::BadAnswer)
        ));
        assert!(app.is_bootloader_unlocked().unwrap());
        assert_eq!(app.into_inner().written().len(), 3);
    }

    #[test]
    fn the_terminal_challenge() {
        let mut answer = b"NOKXFT".to_vec();
        answer.resize(0x14, 0);
        let mut nodes = Vec::new();
        for (number, data) in [(3u32, &[0xAA; 20][..]), (7, &[0xBB; 32])] {
            nodes.extend(number.to_le_bytes());
            nodes.extend((data.len() as u32).to_le_bytes());
            nodes.extend(data);
        }
        answer.extend((nodes.len() as u32 + 8).to_be_bytes());
        answer.extend(0x1_0000u32.to_le_bytes());
        answer.extend((nodes.len() as u32).to_le_bytes());
        answer.extend(&nodes);
        let mut wrong_length = answer.clone();
        wrong_length[0x17] ^= 1;

        let mut app = flash_app(&[&answer[..], &wrong_length, &answer[..0x20], b"NOKU"]);
        let response = app.terminal_response().unwrap();
        assert_eq!(response.public_id.as_deref(), Some(&[0xAA; 20][..]));
        assert_eq!(response.root_key_hash.as_deref(), Some(&[0xBB; 32][..]));
        assert!(matches!(app.terminal_response(), Err(Error::BadAnswer)));
        assert!(matches!(app.terminal_response(), Err(Error::BadAnswer)));
        assert!(matches!(app.terminal_response(), Err(Error::NotSupported)));
        assert!(matches!(
            app.terminal_response(),
            Err(Error::BadConnection(_))
        ));

        let sent = app.into_inner();
        let written = sent.written();
        let mut expected = b"NOKXFT\0\x01\x00\x00\x00\x18\x00\x00\x00\x9C\0\0\0\0".to_vec();
        expected.extend([1, 0, 16, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64]);
        expected.resize(0xAC, 0);
        assert_eq!(written[0], expected);
    }

    #[test]
    fn a_parameter_is_written_in_a_request_sized_by_its_name() {
        let mut app = flash_app(&[OK, OK, OK, b"NOKXFW\0\x07", b"NOKU", b"NOKXFW\0", b"NO"]);
        app.write_param("UBF", b"Y").unwrap();
        app.write_param("ABCD", &[]).unwrap();
        app.write_param("AB", &[1, 2, 3, 4, 5]).unwrap();
        assert!(matches!(
            app.write_param("UBF", b"M"),
            Err(Error::Refused { code: 7, .. })
        ));
        assert!(matches!(
            app.write_param("UBF", b"M"),
            Err(Error::NotSupported)
        ));
        assert!(matches!(
            app.write_param("UBF", b"M"),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(
            app.write_param("UBF", b"M"),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(
            app.write_param("UBF", b"M"),
            Err(Error::BadConnection(_))
        ));
        assert!(matches!(
            app.write_param("ABCDE", b"M"),
            Err(Error::InvalidArgument(_))
        ));

        let sent = app.into_inner();
        let written = sent.written();
        assert_eq!(written[0], b"NOKXFW\0UBF\0\x00\x00\x00\x01Y\0\0");
        assert_eq!(written[1], b"NOKXFW\0ABCD\x00\x00\x00\x00\0\0\0\0");
        assert_eq!(
            written[2],
            b"NOKXFW\0AB\0\0\x00\x00\x00\x05\x01\x02\x03\x04\x05"
        );
    }

    #[test]
    fn mass_storage_mode_may_come_without_an_answer() {
        let mut app = flash_app(&[b"NOKM\0\0\0\0", b"NOKM\0\0\0\x09", b"NOKU", b"NOK"]);
        let wanted = ModeChange::Reconnect(PhoneMode::MassStorage);
        assert_eq!(app.reset_to_mass_storage_mode().unwrap(), wanted);
        assert!(matches!(
            app.reset_to_mass_storage_mode(),
            Err(Error::Refused { code: 9, .. })
        ));
        assert!(matches!(
            app.reset_to_mass_storage_mode(),
            Err(Error::NotSupported)
        ));
        assert!(matches!(
            app.reset_to_mass_storage_mode(),
            Err(Error::BadAnswer)
        ));
        assert_eq!(app.reset_to_mass_storage_mode().unwrap(), wanted);
    }

    #[test]
    fn a_partition_is_kept_in_memory() {
        let mut app = flash_app(&[OK, b"NOKXFB\0\x04", b"NOKXFB"]);
        app.backup_partition_to_ram("modem_fsg").unwrap();
        assert!(matches!(
            app.backup_partition_to_ram("DPP"),
            Err(Error::Flash(FlashError { code: 4 }))
        ));
        assert!(matches!(
            app.backup_partition_to_ram("SSD"),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(
            app.backup_partition_to_ram("MODEM_FS1"),
            Err(Error::BadConnection(_))
        ));
        assert!(matches!(
            app.backup_partition_to_ram("EFIESP"),
            Err(Error::InvalidArgument(_))
        ));

        let sent = app.into_inner();
        let written = sent.written();
        assert_eq!(written.len(), 4);
        let mut expected = b"NOKXFB\0\x01\x06\x00\x49\0".to_vec();
        expected.extend(b"M\0O\0D\0E\0M\0_\0F\0S\0G\0");
        expected.resize(84, 0);
        assert_eq!(written[0], expected);
    }

    #[test]
    fn a_partition_is_erased() {
        let mut app = flash_app(&[b"NOKU", b"anything"]);
        app.erase_partition("Data").unwrap();
        let longest = "P".repeat(0x23);
        app.erase_partition(&longest).unwrap();
        assert!(matches!(
            app.erase_partition("Data"),
            Err(Error::BadConnection(_))
        ));
        assert!(matches!(
            app.erase_partition(&"P".repeat(0x24)),
            Err(Error::InvalidArgument(_))
        ));

        let sent = app.into_inner();
        let written = sent.written();
        let mut expected = b"NOKXFP\x01\0D\0a\0t\0a\0".to_vec();
        expected.resize(0x50, 0);
        assert_eq!(written[0], expected);
        assert_eq!(written[1].len(), 0x50);
        assert_eq!(&written[1][0x4C..], b"P\0\0\0");
    }

    #[test]
    fn small_commands() {
        let mut app = flash_app(&[
            OK,
            OK,
            OK,
            b"NOKXFK\0\0\0\0",
            b"NOKXFK\x01\x10\0\0",
            b"NOKZ",
        ]);
        app.start_async_flash().unwrap();
        app.end_async_flash().unwrap();
        app.factory_reset().unwrap();
        app.provision_secure_boot_keys(SecureBootKeyType::Engineering)
            .unwrap();
        assert!(matches!(
            app.provision_secure_boot_keys(SecureBootKeyType::Retail),
            Err(Error::Flash(FlashError { code: 0x1001 }))
        ));
        assert_eq!(
            app.shutdown().unwrap(),
            ModeChange::Reconnect(PhoneMode::Off)
        );
        assert_eq!(
            app.reset_phone().unwrap(),
            ModeChange::Reconnect(PhoneMode::Restart)
        );
        assert_eq!(
            app.switch_to_phone_info_app_legacy().unwrap(),
            ModeChange::Reconnect(PhoneMode::PhoneInfo)
        );
        assert!(matches!(
            app.start_async_flash(),
            Err(Error::BadConnection(_))
        ));
        assert!(matches!(
            app.end_async_flash(),
            Err(Error::BadConnection(_))
        ));
        assert!(matches!(app.factory_reset(), Err(Error::BadConnection(_))));
        assert!(matches!(app.shutdown(), Err(Error::BadConnection(_))));

        let sent = app.into_inner();
        let written = sent.written();
        assert_eq!(written[0], b"NOKXFFS\0\x01\0\0\0\0\0");
        assert_eq!(written[1], b"NOKXFFE");
        assert_eq!(written[2], b"NOKG");
        assert_eq!(written[3], b"NOKXFK\0\x01");
        assert_eq!(written[4], b"NOKXFK\0\0");
        assert_eq!(written[5], b"NOKZ");
        assert_eq!(written[6], b"NOKR");
        assert_eq!(written[7], b"NOKP");
    }

    #[test]
    fn the_shared_commands_are_within_reach() {
        let mut app = flash_app(&[b"NOKXCB\0\0", b"NOKD"]);
        assert_eq!(
            app.switch_to_normal_mode().unwrap(),
            ModeChange::Reconnect(PhoneMode::Normal)
        );
        app.disable_reboot_timeout().unwrap();
        assert!(!app.last_communication_failed());
    }
}
