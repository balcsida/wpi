//! Parameters of the flashing application: values that are read with
//! `NOKXFR` and written with `NOKXFW`, each under a name of up to four
//! characters.
//!
//! The original takes the length of a value from the byte at 0x10 of the
//! answer and the value from the bytes after it. One byte of length means
//! that a value of more than 255 bytes does not come through whole: one of
//! 256 bytes reads as empty. That is kept, because what a phone puts in the
//! bytes before 0x10 is not known.

use wpi_bytes::{Guid, be, slice, text};
use wpi_transport::Transport;

use crate::uefi::{BootOption, UefiVariable, UefiVariableAttributes};
use crate::{AppType, DeviceTargetingInfo, Error, Ufp, ascii, partition_name, request};

/// Where the name of the parameter stands in a request.
const NAME_AT: usize = 7;
/// Where the arguments of a query and the value of a write start.
const DATA_AT: usize = 15;
/// Shortest answer that holds a value.
const SHORTEST_ANSWER: usize = 0x10;
/// Where the UEFI boot options start in their answer.
const BOOT_OPTIONS_AT: usize = 0x19;
/// Size of the field for the name of a UEFI variable that is written.
const VARIABLE_NAME_FIELD: usize = 512;

/// A log that the phone keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceLogType {
    /// The log of flashing.
    Flashing = 1,
    /// The log of servicing.
    Servicing = 2,
}

/// A mode whose data can be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Diagnostic mode.
    Diagnostic = 0,
}

/// Whether the phone is protected against a reset by someone who is not its
/// owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResetProtectionInfo {
    /// Whether reset protection is switched on.
    pub is_reset_protection_enabled: bool,
    /// Major version of the protection.
    pub major_version: u32,
    /// Minor version of the protection.
    pub minor_version: u32,
}

/// Versions of the flashing application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashAppInfo {
    /// Major version of the protocol.
    pub protocol_major_version: u8,
    /// Minor version of the protocol.
    pub protocol_minor_version: u8,
    /// Major version of the application.
    pub implementation_major_version: u8,
    /// Minor version of the application.
    pub implementation_minor_version: u8,
}

/// Speed of the USB connection, as the phone sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbSpeed {
    /// The speed that the connection runs at.
    pub current_usb_speed: u8,
    /// The highest speed that the phone can do.
    pub max_usb_speed: u8,
}

/// The four bytes that a parameter name takes in a request.
fn name_bytes(param: &str) -> Result<[u8; 4], Error> {
    let mut name = [0u8; 4];
    if !param.is_ascii() || param.len() > name.len() {
        return Err(Error::InvalidArgument(
            "a parameter name has at most four ASCII characters",
        ));
    }
    name[..param.len()].copy_from_slice(param.as_bytes());
    Ok(name)
}

/// A query of `length` bytes for the parameter `param`.
fn query(param: &str, length: usize) -> Result<Vec<u8>, Error> {
    let mut query = request(b"NOKXFR", length);
    query[NAME_AT..NAME_AT + 4].copy_from_slice(&name_bytes(param)?);
    Ok(query)
}

/// The value in the answer to a query.
fn value_of(answer: &[u8]) -> Result<&[u8], Error> {
    if answer.len() < SHORTEST_ANSWER {
        return Err(Error::NoValue);
    }
    let length = answer
        .get(SHORTEST_ANSWER)
        .copied()
        .ok_or(Error::BadAnswer(
            "the answer ends before the length of the value",
        ))?;
    slice(answer, SHORTEST_ANSWER + 1, usize::from(length))
        .map_err(|_| Error::BadAnswer("the answer is shorter than the length of its value"))
}

/// A value that has to have exactly `N` bytes.
fn exact<const N: usize>(value: &[u8]) -> Result<[u8; N], Error> {
    value
        .try_into()
        .map_err(|_| Error::BadAnswer("the value has another length than expected"))
}

/// A 64-bit number at the end of a value. The original takes the last eight
/// bytes of a longer value.
fn trailing_u64(value: &[u8]) -> Result<u64, Error> {
    value
        .len()
        .checked_sub(8)
        .and_then(|at| be::read_u64(value, at).ok())
        .ok_or(Error::BadAnswer("the value is too short for a number"))
}

fn first_byte(value: &[u8]) -> Result<u8, Error> {
    value
        .first()
        .copied()
        .ok_or(Error::BadAnswer("the value is empty"))
}

impl<T: Transport> Ufp<T> {
    /// Reads a parameter by its name, for example `"EMS"` or `"RRKH"`.
    pub fn read_param(&mut self, param: &str) -> Result<Vec<u8>, Error> {
        let answer = self.ask(&query(param, 0x0B)?)?;
        value_of(&answer).map(<[u8]>::to_vec)
    }

    /// Reads a parameter as text. NULs at both ends are cut off.
    pub fn read_string_param(&mut self, param: &str) -> Result<String, Error> {
        let value = self.read_param(param)?;
        Ok(ascii(&value).trim_matches('\0').to_owned())
    }

    fn read_u16_param(&mut self, param: &str) -> Result<u16, Error> {
        Ok(u16::from_be_bytes(exact(&self.read_param(param)?)?))
    }

    fn read_u32_param(&mut self, param: &str) -> Result<u32, Error> {
        Ok(u32::from_be_bytes(exact(&self.read_param(param)?)?))
    }

    fn read_u64_param(&mut self, param: &str) -> Result<u64, Error> {
        Ok(u64::from_be_bytes(exact(&self.read_param(param)?)?))
    }

    fn read_guid_param(&mut self, param: &str) -> Result<Guid, Error> {
        Ok(Guid::from_bytes(exact(&self.read_param(param)?)?))
    }

    fn read_flag_param(&mut self, param: &str) -> Result<bool, Error> {
        Ok(first_byte(&self.read_param(param)?)? == 1)
    }

    /// Which stage of the firmware runs the application (`APPT`).
    ///
    /// The original only tells [`AppType::Uefi`] apart and calls everything
    /// else, a failed query included, `Min`.
    pub fn read_app_type(&mut self) -> Result<AppType, Error> {
        Ok(AppType::from(first_byte(&self.read_param("APPT")?)?))
    }

    /// Whether the phone is protected against a reset (`ATRP`).
    pub fn read_reset_protection(&mut self) -> Result<ResetProtectionInfo, Error> {
        const CUT: Error = Error::BadAnswer("the reset protection info is cut off");
        let value = self.read_param("ATRP")?;
        Ok(ResetProtectionInfo {
            is_reset_protection_enabled: *value.first().ok_or(CUT)? == 1,
            major_version: be::read_u32(&value, 1).map_err(|_| CUT)?,
            minor_version: be::read_u32(&value, 5).map_err(|_| CUT)?,
        })
    }

    /// Whether the storage is encrypted with BitLocker (`BITL`).
    pub fn read_bitlocker(&mut self) -> Result<bool, Error> {
        self.read_flag_param("BITL")
    }

    /// The build of the firmware (`BNFO`).
    pub fn read_build_info(&mut self) -> Result<String, Error> {
        self.read_string_param("BNFO")
    }

    /// The boot option that the firmware started (`CUFO`).
    pub fn read_current_boot_option(&mut self) -> Result<u16, Error> {
        self.read_u16_param("CUFO")
    }

    /// Whether the phone can do the asynchronous flash protocol (`DAS`).
    pub fn read_device_async_support(&mut self) -> Result<bool, Error> {
        Ok(self.read_u16_param("DAS")? == 1)
    }

    /// The platform ID that FFU images are matched against (`DPI`).
    pub fn read_device_platform_id(&mut self) -> Result<String, Error> {
        self.read_string_param("DPI")
    }

    /// The device properties from the UEFI variable
    /// `MSRuntimeDeviceProperties` (`DPR`).
    pub fn read_device_properties(&mut self) -> Result<String, Error> {
        self.read_string_param("DPR")
    }

    /// The names that an FFU image is matched against (`DTI`).
    pub fn read_device_target_info(&mut self) -> Result<DeviceTargetingInfo, Error> {
        DeviceTargetingInfo::parse(&self.read_param("DTI")?)
    }

    /// Speed of verifying the data of the last flash, in KB/s (`DTSP`).
    pub fn read_data_verify_speed(&mut self) -> Result<u32, Error> {
        self.read_u32_param("DTSP")
    }

    /// The unique ID of the device (`DUI`).
    pub fn read_device_id(&mut self) -> Result<Guid, Error> {
        self.read_guid_param("DUI")
    }

    /// Result of the last test of the internal storage (`EMMT`).
    pub fn read_emmc_test_result(&mut self) -> Result<u32, Error> {
        self.read_u32_param("EMMT")
    }

    /// Size of the internal storage in sectors (`EMS`).
    pub fn read_emmc_size(&mut self) -> Result<u32, Error> {
        self.read_u32_param("EMS")
    }

    /// Write speed of the internal storage in KB/s (`EMWS`).
    pub fn read_emmc_write_speed(&mut self) -> Result<u32, Error> {
        self.read_u32_param("EMWS")
    }

    /// Versions of the flashing application (`FAI`).
    pub fn read_flash_app_info(&mut self) -> Result<FlashAppInfo, Error> {
        let value: [u8; 6] = exact(&self.read_param("FAI")?)?;
        if value[0] != crate::PhoneInfo::FLASH_APP {
            return Err(Error::BadAnswer(
                "the versions are not those of a flashing application",
            ));
        }
        Ok(FlashAppInfo {
            protocol_major_version: value[1],
            protocol_minor_version: value[2],
            implementation_major_version: value[3],
            implementation_minor_version: value[4],
        })
    }

    /// The flash options from the UEFI variable `FfuConfigurationOptions`
    /// (`FO`).
    pub fn read_flash_options(&mut self) -> Result<String, Error> {
        self.read_string_param("FO")
    }

    /// State of the flash that is going on (`FS`).
    pub fn read_flashing_status(&mut self) -> Result<u32, Error> {
        self.read_u32_param("FS")
    }

    /// Whether Secure Boot is on (`GSBS`).
    pub fn read_secure_boot_status(&mut self) -> Result<bool, Error> {
        self.read_flag_param("GSBS")
    }

    /// The largest memory region that the application can use, in bytes
    /// (`LGMR`).
    pub fn read_largest_memory_region(&mut self) -> Result<u64, Error> {
        self.read_u64_param("LGMR")
    }

    /// The MAC address, as `xx-xx-xx-xx-xx-xx` (`MAC`).
    pub fn read_mac_address(&mut self) -> Result<String, Error> {
        self.read_string_param("MAC")
    }

    /// The maker of the processor (`pm`).
    pub fn read_processor_manufacturer(&mut self) -> Result<String, Error> {
        self.read_string_param("pm")
    }

    /// Size of the SD card in sectors (`SDS`).
    pub fn read_sd_card_size(&mut self) -> Result<u32, Error> {
        self.read_u32_param("SDS")
    }

    /// The flash protocols that the phone offers (`SFPI`). The form of the
    /// value is not known; the original reads it as text.
    pub fn read_supported_ffu_protocol_info(&mut self) -> Result<Vec<u8>, Error> {
        self.read_param("SFPI")
    }

    /// SMBIOS data (`SMBD`). The form of the value is not known; the original
    /// reads it as text.
    pub fn read_smbios_data(&mut self) -> Result<Vec<u8>, Error> {
        self.read_param("SMBD")
    }

    /// The serial number of the device (`SN`).
    pub fn read_serial_number(&mut self) -> Result<Guid, Error> {
        self.read_guid_param("SN")
    }

    /// Size of the memory of the phone in kB (`SOSM`).
    pub fn read_size_of_system_memory(&mut self) -> Result<u64, Error> {
        self.read_u64_param("SOSM")
    }

    /// The security status (`SS`). The form of the value is not known; the
    /// original reads it as text.
    pub fn read_security_status(&mut self) -> Result<Vec<u8>, Error> {
        self.read_param("SS")
    }

    /// Size of the telemetry log (`TELS`). The form of the value is not
    /// known; the original reads it as text.
    pub fn read_telemetry_log_size(&mut self) -> Result<Vec<u8>, Error> {
        self.read_param("TELS")
    }

    /// Largest transfer that the phone accepts (`TS`).
    pub fn read_transfer_size(&mut self) -> Result<u32, Error> {
        self.read_u32_param("TS")
    }

    /// The UEFI boot flag variable (`UBF`).
    pub fn read_uefi_boot_flag(&mut self) -> Result<String, Error> {
        self.read_string_param("UBF")
    }

    /// The boot options of the firmware (`UEBO`).
    pub fn read_uefi_boot_options(&mut self) -> Result<Vec<BootOption>, Error> {
        let answer = self.ask(&query("UEBO", 0x0B)?)?;
        if answer.len() < SHORTEST_ANSWER {
            return Err(Error::NoValue);
        }
        // The list is longer than the one byte of length can say, so it is
        // taken to run to the end of the answer.
        let list = answer
            .get(BOOT_OPTIONS_AT..)
            .ok_or(Error::BadAnswer("the answer ends before the boot options"))?;
        BootOption::parse_list(list)
    }

    /// The ID that an unlock token is made for, from the UEFI variable
    /// `UnlockID` (`UKID`).
    pub fn read_unlock_id(&mut self) -> Result<Vec<u8>, Error> {
        self.read_param("UKID")
    }

    /// The unlock token files (`UKTF`). The form of the value is not known;
    /// the original reads it as text.
    pub fn read_unlock_token_files(&mut self) -> Result<Vec<u8>, Error> {
        self.read_param("UKTF")
    }

    /// Speed of the USB connection (`USBS`).
    pub fn read_usb_speed(&mut self) -> Result<UsbSpeed, Error> {
        let [current_usb_speed, max_usb_speed] = exact(&self.read_param("USBS")?)?;
        Ok(UsbSpeed {
            current_usb_speed,
            max_usb_speed,
        })
    }

    /// Largest payload of one flash message (`WBS`).
    pub fn read_write_buffer_size(&mut self) -> Result<u32, Error> {
        self.read_u32_param("WBS")
    }

    /// The public ID of the phone (`PID`), without the four bytes that
    /// precede it in the value.
    pub fn read_public_id(&mut self) -> Result<Vec<u8>, Error> {
        let value = self.read_param("PID")?;
        match value.get(4..) {
            Some(id) if !id.is_empty() => Ok(id.to_vec()),
            _ => Err(Error::BadAnswer("the value is too short for a public ID")),
        }
    }

    /// The hash of the root key that the phone accepts signatures of
    /// (`RRKH`).
    pub fn read_root_key_hash(&mut self) -> Result<Vec<u8>, Error> {
        self.read_param("RRKH")
    }

    /// A query about a path on a partition.
    fn read_path_param(&mut self, param: &str, partition: &str, path: &str) -> Result<u64, Error> {
        const PATH_AT: usize = 87;
        let partition = partition_name(partition)?;
        let path = text::utf16le_bytes(path);
        // Two more bytes end the path.
        let mut query = query(param, PATH_AT + path.len() + 2)?;
        query[DATA_AT..DATA_AT + partition.len()].copy_from_slice(&partition);
        query[PATH_AT..PATH_AT + path.len()].copy_from_slice(&path);
        trailing_u64(value_of(&self.ask(&query)?)?)
    }

    /// Size of the listing of a directory, in bytes (`DES`).
    pub fn read_directory_entries_size(
        &mut self,
        partition: &str,
        directory: &str,
    ) -> Result<u64, Error> {
        self.read_path_param("DES", partition, directory)
    }

    /// Size of a file, in bytes (`FZ`).
    pub fn read_file_size(&mut self, partition: &str, file: &str) -> Result<u64, Error> {
        self.read_path_param("FZ", partition, file)
    }

    /// A query about a UEFI variable.
    fn uefi_variable_query(
        param: &str,
        guid: Guid,
        name: &str,
        size: u32,
    ) -> Result<Vec<u8>, Error> {
        const VARIABLE_NAME_AT: usize = 39;
        let name = text::utf16le_bytes(name);
        // The name is sent with its closing NUL.
        let name_size = u32::try_from(name.len() + 2)
            .map_err(|_| Error::InvalidArgument("the name of the variable is too long"))?;
        let mut query = query(param, VARIABLE_NAME_AT + name.len() + 2)?;
        query[DATA_AT..DATA_AT + 16].copy_from_slice(&guid.to_bytes());
        query[31..35].copy_from_slice(&size.to_be_bytes());
        query[35..39].copy_from_slice(&name_size.to_be_bytes());
        query[VARIABLE_NAME_AT..VARIABLE_NAME_AT + name.len()].copy_from_slice(&name);
        Ok(query)
    }

    /// Reads a UEFI variable (`GUFV`). `size` is the size of the value, from
    /// [`Ufp::read_uefi_variable_size`].
    pub fn read_uefi_variable(
        &mut self,
        guid: Guid,
        name: &str,
        size: u32,
    ) -> Result<UefiVariable, Error> {
        const CUT: Error = Error::BadAnswer("the variable is cut off");
        let answer = self.ask(&Self::uefi_variable_query("GUFV", guid, name, size)?)?;
        let value = value_of(&answer)?;
        Ok(UefiVariable {
            attributes: UefiVariableAttributes(be::read_u32(value, 0).map_err(|_| CUT)?),
            data_size: be::read_u32(value, 4).map_err(|_| CUT)?,
            data: value.get(8..).ok_or(CUT)?.to_vec(),
        })
    }

    /// Size of the value of a UEFI variable (`GUVS`).
    pub fn read_uefi_variable_size(&mut self, guid: Guid, name: &str) -> Result<u32, Error> {
        let answer = self.ask(&Self::uefi_variable_query("GUVS", guid, name, 0)?)?;
        Ok(u32::from_be_bytes(exact(value_of(&answer)?)?))
    }

    /// Size of a log of the phone, in bytes (`LZ`).
    ///
    /// The original calls a query that failed a log of size zero.
    pub fn read_log_size(&mut self, log: DeviceLogType) -> Result<u64, Error> {
        let mut query = query("LZ", 0x10)?;
        query[DATA_AT] = log as u8;
        trailing_u64(value_of(&self.ask(&query)?)?)
    }

    /// The data of a mode (`MODE`).
    pub fn read_mode_data(&mut self, mode: Mode) -> Result<u32, Error> {
        let mut query = query("MODE", 0x10)?;
        query[DATA_AT] = mode as u8;
        let answer = self.ask(&query)?;
        Ok(u32::from_be_bytes(exact(value_of(&answer)?)?))
    }

    /// Writes a parameter by its name. Returns the answer of the phone, which
    /// the original does not look at.
    pub fn write_param(&mut self, param: &str, data: &[u8]) -> Result<Vec<u8>, Error> {
        let mut request = request(b"NOKXFW", DATA_AT + data.len());
        request[NAME_AT..NAME_AT + 4].copy_from_slice(&name_bytes(param)?);
        request[DATA_AT..].copy_from_slice(data);
        self.ask(&request)
    }

    /// Sets a UEFI variable (`SUFV`).
    ///
    /// The original cannot do this: it fails on the attributes before it
    /// sends anything. The request is built the way its code lays it out, and
    /// no phone has been seen to accept it.
    pub fn set_uefi_variable(
        &mut self,
        guid: Guid,
        name: &str,
        attributes: UefiVariableAttributes,
        data: &[u8],
    ) -> Result<(), Error> {
        const VARIABLE_NAME_AT: usize = 20;
        const ATTRIBUTES_AT: usize = VARIABLE_NAME_AT + VARIABLE_NAME_FIELD;
        let name = text::utf16le_bytes(name);
        if name.len() > VARIABLE_NAME_FIELD {
            return Err(Error::InvalidArgument(
                "the name of a variable to set has at most 256 characters",
            ));
        }
        let data_size = u32::try_from(data.len())
            .map_err(|_| Error::InvalidArgument("the value of the variable is too large"))?;

        let mut value = vec![0u8; ATTRIBUTES_AT + 8 + data.len()];
        value[..16].copy_from_slice(&guid.to_bytes());
        value[16..20].copy_from_slice(&(name.len() as u32).to_be_bytes());
        value[VARIABLE_NAME_AT..VARIABLE_NAME_AT + name.len()].copy_from_slice(&name);
        value[ATTRIBUTES_AT..ATTRIBUTES_AT + 4].copy_from_slice(&attributes.0.to_be_bytes());
        value[ATTRIBUTES_AT + 4..ATTRIBUTES_AT + 8].copy_from_slice(&data_size.to_be_bytes());
        value[ATTRIBUTES_AT + 8..].copy_from_slice(data);
        self.write_param("SUFV", &value).map(drop)
    }

    /// Makes the firmware start a boot option once, at the next boot
    /// (`UOBU`).
    pub fn set_one_time_boot_sequence(&mut self, boot_entry_id: u16) -> Result<(), Error> {
        // Little-endian, unlike the other numbers of the protocol.
        self.write_param("UOBU", &boot_entry_id.to_le_bytes())
            .map(drop)
    }

    /// Moves a boot option to the start of the boot order (`UBOF`).
    pub fn set_boot_option_as_first_entry(&mut self, boot_entry_id: u16) -> Result<(), Error> {
        // Little-endian, unlike the other numbers of the protocol.
        self.write_param("UBOF", &boot_entry_id.to_le_bytes())
            .map(drop)
    }

    /// Moves a boot option to the end of the boot order (`BOL`).
    pub fn set_boot_option_as_last_entry(&mut self, boot_entry_id: u16) -> Result<(), Error> {
        self.write_param("BOL", &boot_entry_id.to_be_bytes())
            .map(drop)
    }

    /// Sets the progress bar on the screen of the phone, in percent (`PBI`).
    pub fn set_progress_bar(&mut self, percentage: u8) -> Result<(), Error> {
        self.write_param("PBI", &[percentage]).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use wpi_transport::testing::ScriptedTransport;

    use super::*;
    use crate::testing::param_answer;

    fn phone<const N: usize>(answers: [&[u8]; N]) -> Ufp<ScriptedTransport> {
        Ufp::new(ScriptedTransport::new(answers.map(<[u8]>::to_vec)))
    }

    /// A phone that answers one query with `value`.
    fn with_value(value: &[u8]) -> Ufp<ScriptedTransport> {
        phone([&param_answer(b"TEST", value)])
    }

    #[test]
    fn a_query_is_the_signature_and_the_padded_name() {
        let mut ufp = phone([
            &param_answer(b"EMS\0", &[0x03, 0xA3, 0xE0, 0x00]),
            &param_answer(b"pm\0\0", b"QUALCOMM\0"),
        ]);
        assert_eq!(ufp.read_emmc_size().unwrap(), 0x03A3_E000);
        assert_eq!(ufp.read_processor_manufacturer().unwrap(), "QUALCOMM");
        assert_eq!(
            ufp.into_inner().written(),
            [b"NOKXFR\0EMS\0".as_slice(), b"NOKXFR\0pm\0\0"]
        );
    }

    #[test]
    fn answers_without_a_value() {
        // Too short to hold a value.
        assert!(matches!(
            phone([b"NOKXFR\0\0\0\x0E"]).read_param("EMS"),
            Err(Error::NoValue)
        ));
        assert!(matches!(
            phone([b""]).read_param("EMS"),
            Err(Error::NoValue)
        ));
        assert!(matches!(
            phone([b"NOKU"]).read_param("EMS"),
            Err(Error::NotSupported)
        ));
        assert!(matches!(
            phone([]).read_param("EMS"),
            Err(Error::NoAnswer(_))
        ));
        // Ends right before the length, and before the end of the value.
        // The original crashes on both.
        let whole = param_answer(b"EMS\0", &[1, 2, 3, 4]);
        assert!(matches!(
            phone([&whole[..0x10]]).read_param("EMS"),
            Err(Error::BadAnswer(_))
        ));
        assert!(matches!(
            phone([&whole[..whole.len() - 1]]).read_param("EMS"),
            Err(Error::BadAnswer(_))
        ));
        // What follows the value is ignored.
        let mut long = whole.clone();
        long.extend_from_slice(&[9; 5]);
        assert_eq!(phone([&long]).read_param("EMS").unwrap(), [1, 2, 3, 4]);
    }

    #[test]
    fn parameter_names_are_checked() {
        let mut ufp = phone([]);
        assert!(matches!(
            ufp.read_param("TOOLONG"),
            Err(Error::InvalidArgument(_))
        ));
        assert!(matches!(
            ufp.read_param("é"),
            Err(Error::InvalidArgument(_))
        ));
        assert!(matches!(
            ufp.write_param("TOOLONG", &[]),
            Err(Error::InvalidArgument(_))
        ));
        assert!(ufp.into_inner().written().is_empty());
    }

    #[test]
    fn numbers_need_their_exact_length() {
        assert_eq!(
            with_value(&[1, 2, 3, 4]).read_transfer_size().unwrap(),
            0x0102_0304
        );
        assert!(matches!(
            with_value(&[1, 2, 3]).read_transfer_size(),
            Err(Error::BadAnswer(_))
        ));
        assert!(matches!(
            with_value(&[1, 2, 3, 4, 5]).read_transfer_size(),
            Err(Error::BadAnswer(_))
        ));
        assert_eq!(with_value(&[0, 3]).read_current_boot_option().unwrap(), 3);
        assert!(with_value(&[0, 1]).read_device_async_support().unwrap());
        assert!(!with_value(&[1, 0]).read_device_async_support().unwrap());
        assert_eq!(
            with_value(&[0, 0, 0, 0, 0, 0x30, 0, 0])
                .read_size_of_system_memory()
                .unwrap(),
            0x30_0000
        );
        assert!(matches!(
            with_value(&[0; 7]).read_largest_memory_region(),
            Err(Error::BadAnswer(_))
        ));
        let id = [
            0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E,
            0xC9, 0x3B,
        ];
        assert_eq!(
            with_value(&id).read_device_id().unwrap().to_string(),
            "c12a7328-f81f-11d2-ba4b-00a0c93ec93b"
        );
        assert!(matches!(
            with_value(&id[..15]).read_serial_number(),
            Err(Error::BadAnswer(_))
        ));
    }

    #[test]
    fn flags_and_small_structures() {
        assert!(with_value(&[1]).read_bitlocker().unwrap());
        assert!(!with_value(&[2]).read_secure_boot_status().unwrap());
        assert!(matches!(
            with_value(&[]).read_bitlocker(),
            Err(Error::BadAnswer(_))
        ));
        assert_eq!(with_value(&[1]).read_app_type().unwrap(), AppType::Uefi);
        assert_eq!(with_value(&[2]).read_app_type().unwrap(), AppType::Boot);
        assert!(matches!(
            with_value(&[]).read_app_type(),
            Err(Error::BadAnswer(_))
        ));
        assert_eq!(
            with_value(&[1, 0, 0, 0, 2, 0, 0, 0, 3])
                .read_reset_protection()
                .unwrap(),
            ResetProtectionInfo {
                is_reset_protection_enabled: true,
                major_version: 2,
                minor_version: 3
            }
        );
        assert!(matches!(
            with_value(&[1, 0, 0, 0, 2, 0, 0, 0]).read_reset_protection(),
            Err(Error::BadAnswer(_))
        ));
        assert_eq!(
            with_value(&[2, 2, 0, 2, 59, 0])
                .read_flash_app_info()
                .unwrap(),
            FlashAppInfo {
                protocol_major_version: 2,
                protocol_minor_version: 0,
                implementation_major_version: 2,
                implementation_minor_version: 59
            }
        );
        assert!(matches!(
            with_value(&[1, 2, 0, 2, 59, 0]).read_flash_app_info(),
            Err(Error::BadAnswer(_))
        ));
        assert!(matches!(
            with_value(&[2, 2, 0, 2, 59]).read_flash_app_info(),
            Err(Error::BadAnswer(_))
        ));
        assert_eq!(
            with_value(&[2, 3]).read_usb_speed().unwrap(),
            UsbSpeed {
                current_usb_speed: 2,
                max_usb_speed: 3
            }
        );
        assert!(matches!(
            with_value(&[2]).read_usb_speed(),
            Err(Error::BadAnswer(_))
        ));
    }

    #[test]
    fn text_is_trimmed_of_nuls_at_both_ends() {
        assert_eq!(
            with_value(b"\0a0-b1\0c2\0\0").read_mac_address().unwrap(),
            "a0-b1\0c2"
        );
        assert_eq!(with_value(b"").read_build_info().unwrap(), "");
        assert_eq!(
            with_value(b"caf\xE9").read_string_param("X").unwrap(),
            "caf?"
        );
    }

    #[test]
    fn public_id_loses_its_first_four_bytes() {
        let mut value = vec![0, 0, 0, 20];
        value.extend_from_slice(&[0xAB; 20]);
        assert_eq!(with_value(&value).read_public_id().unwrap(), [0xAB; 20]);
        assert!(matches!(
            with_value(&value[..4]).read_public_id(),
            Err(Error::BadAnswer(_))
        ));
        assert_eq!(with_value(&[7; 32]).read_root_key_hash().unwrap(), [7; 32]);
    }

    #[test]
    fn path_queries() {
        let mut ufp = phone([
            &param_answer(b"FZ\0\0", &0x12_3456u64.to_be_bytes()),
            // Nine bytes: the last eight count.
            &param_answer(b"DES\0", &[0xFF, 0, 0, 0, 0, 0, 0, 1, 0x68]),
            &param_answer(b"DES\0", &[0; 7]),
        ]);
        assert_eq!(ufp.read_file_size("EFIESP", "\\a.efi").unwrap(), 0x12_3456);
        assert_eq!(
            ufp.read_directory_entries_size(&"P".repeat(35), "")
                .unwrap(),
            0x168
        );
        assert!(matches!(
            ufp.read_directory_entries_size("EFIESP", "\\"),
            Err(Error::BadAnswer(_))
        ));
        assert!(matches!(
            ufp.read_file_size(&"P".repeat(36), "\\a.efi"),
            Err(Error::InvalidArgument(_))
        ));

        let transport = ufp.into_inner();
        let written = transport.written();
        assert_eq!(written.len(), 3);
        let path = text::utf16le_bytes("\\a.efi");
        assert_eq!(written[0].len(), 87 + path.len() + 2);
        assert_eq!(&written[0][..15], b"NOKXFR\0FZ\0\0\0\0\0\0");
        assert_eq!(&written[0][15..27], text::utf16le_bytes("EFIESP"));
        assert_eq!(&written[0][27..87], [0; 60]);
        assert_eq!(&written[0][87..87 + path.len()], path);
        assert_eq!(&written[0][87 + path.len()..], [0, 0]);
        // The longest partition name leaves two bytes before the path.
        assert_eq!(written[1].len(), 89);
        assert_eq!(&written[1][15..85], text::utf16le_bytes(&"P".repeat(35)));
        assert_eq!(&written[1][85..], [0; 4]);
    }

    #[test]
    fn uefi_variables() {
        let guid: Guid = "8be4df61-93ca-11d2-aa0d-00e098032b8c".parse().unwrap();
        let mut value = vec![0, 0, 0, 7, 0, 0, 0, 2];
        value.extend_from_slice(&[0x03, 0x00]);
        let mut ufp = phone([
            &param_answer(b"GUVS", &[0, 0, 0, 2]),
            &param_answer(b"GUFV", &value),
            &param_answer(b"GUFV", &value[..7]),
            &param_answer(b"GUVS", &[0, 0, 2]),
        ]);
        assert_eq!(ufp.read_uefi_variable_size(guid, "BootNext").unwrap(), 2);
        assert_eq!(
            ufp.read_uefi_variable(guid, "BootNext", 2).unwrap(),
            UefiVariable {
                attributes: UefiVariableAttributes(7),
                data_size: 2,
                data: vec![0x03, 0x00]
            }
        );
        assert!(matches!(
            ufp.read_uefi_variable(guid, "BootNext", 2),
            Err(Error::BadAnswer(_))
        ));
        assert!(matches!(
            ufp.read_uefi_variable_size(guid, "BootNext"),
            Err(Error::BadAnswer(_))
        ));

        let transport = ufp.into_inner();
        let written = transport.written();
        let name = text::utf16le_bytes("BootNext");
        for (request, param, size) in [
            (written[0], b"GUVS", [0u8; 4]),
            (written[1], b"GUFV", [0, 0, 0, 2]),
        ] {
            assert_eq!(request.len(), 39 + 18);
            assert_eq!(&request[..7], b"NOKXFR\0");
            assert_eq!(&request[7..11], param);
            assert_eq!(&request[11..15], [0; 4]);
            assert_eq!(&request[15..31], guid.to_bytes());
            assert_eq!(&request[31..35], size);
            assert_eq!(&request[35..39], [0, 0, 0, 18]);
            assert_eq!(&request[39..55], name);
            assert_eq!(&request[55..], [0, 0]);
        }
    }

    #[test]
    fn log_size_and_mode_data_name_what_they_ask_for() {
        let mut ufp = phone([
            &param_answer(b"LZ\0\0", &0x2_0000u64.to_be_bytes()),
            &param_answer(b"MODE", &[0, 0, 0, 5]),
        ]);
        assert_eq!(
            ufp.read_log_size(DeviceLogType::Servicing).unwrap(),
            0x2_0000
        );
        assert_eq!(ufp.read_mode_data(Mode::Diagnostic).unwrap(), 5);
        assert_eq!(
            ufp.into_inner().written(),
            [
                b"NOKXFR\0LZ\0\0\0\0\0\0\x02".as_slice(),
                b"NOKXFR\0MODE\0\0\0\0\0"
            ]
        );
    }

    #[test]
    fn boot_options_run_to_the_end_of_the_answer() {
        let mut answer = param_answer(b"UEBO", &[]);
        answer.resize(BOOT_OPTIONS_AT, 0);
        assert!(
            phone([&answer])
                .read_uefi_boot_options()
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            phone([&answer[..BOOT_OPTIONS_AT - 1]]).read_uefi_boot_options(),
            Err(Error::BadAnswer(_))
        ));
        assert!(matches!(
            phone([&answer[..0x0F]]).read_uefi_boot_options(),
            Err(Error::NoValue)
        ));

        // One option: "A" and "B", no command line.
        answer.extend_from_slice(&[
            1, 0, 0, 0, 1, 0, 2, 0, 15, 0, 19, 0, 0, 0, 23, b'A', 0, 0, 0, b'B', 0, 0, 0,
        ]);
        let options = phone([&answer]).read_uefi_boot_options().unwrap();
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].boot_option, 2);
        assert_eq!(options[0].description, "A");
        assert_eq!(options[0].device_path, "B");
    }

    #[test]
    fn writes() {
        let ok = b"NOKXFW\0\0";
        let mut ufp = phone([ok, ok, ok, ok, ok]);
        assert_eq!(ufp.write_param("LI", b"note").unwrap(), ok);
        ufp.set_one_time_boot_sequence(0x0102).unwrap();
        ufp.set_boot_option_as_first_entry(0x0102).unwrap();
        ufp.set_boot_option_as_last_entry(0x0102).unwrap();
        ufp.set_progress_bar(50).unwrap();
        assert!(matches!(ufp.set_progress_bar(51), Err(Error::NoAnswer(_))));
        assert_eq!(
            ufp.into_inner().written(),
            [
                b"NOKXFW\0LI\0\0\0\0\0\0note".as_slice(),
                b"NOKXFW\0UOBU\0\0\0\0\x02\x01",
                b"NOKXFW\0UBOF\0\0\0\0\x02\x01",
                b"NOKXFW\0BOL\0\0\0\0\0\x01\x02",
                b"NOKXFW\0PBI\0\0\0\0\0\x32",
                b"NOKXFW\0PBI\0\0\0\0\0\x33",
            ]
        );
        assert!(matches!(
            phone([b"NOKU"]).set_progress_bar(1),
            Err(Error::NotSupported)
        ));
    }

    #[test]
    fn setting_a_uefi_variable() {
        let guid: Guid = "8be4df61-93ca-11d2-aa0d-00e098032b8c".parse().unwrap();
        let mut ufp = phone([b"NOKXFW\0\0"]);
        ufp.set_uefi_variable(guid, "BootNext", UefiVariableAttributes(7), &[0x03, 0x00])
            .unwrap();
        assert!(matches!(
            ufp.set_uefi_variable(guid, &"n".repeat(257), UefiVariableAttributes(7), &[]),
            Err(Error::InvalidArgument(_))
        ));

        let transport = ufp.into_inner();
        let written = transport.written();
        assert_eq!(written.len(), 1);
        let request = written[0];
        assert_eq!(request.len(), 15 + 540 + 2);
        assert_eq!(&request[..15], b"NOKXFW\0SUFV\0\0\0\0");
        assert_eq!(&request[15..31], guid.to_bytes());
        assert_eq!(&request[31..35], [0, 0, 0, 16]);
        assert_eq!(&request[35..51], text::utf16le_bytes("BootNext"));
        assert!(request[51..547].iter().all(|&byte| byte == 0));
        assert_eq!(&request[547..551], [0, 0, 0, 7]);
        assert_eq!(&request[551..555], [0, 0, 0, 2]);
        assert_eq!(&request[555..], [0x03, 0x00]);
    }
}
