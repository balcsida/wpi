//! UEFI structures that the flashing application hands out: boot options,
//! directory entries and variables.
//!
//! Text in these structures is UTF-16 and usually ends with a NUL inside the
//! field. The original keeps those NULs in its strings; here the NULs at the
//! end are cut off.

use wpi_bytes::{be, le, slice, text};

use crate::Error;

/// Attributes of a UEFI variable (`EFI_VARIABLE_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UefiVariableAttributes(pub u32);

impl UefiVariableAttributes {
    /// The variable survives a power cycle.
    pub const NON_VOLATILE: Self = Self(0x01);
    /// The variable can be read by boot services.
    pub const BOOT_SERVICE_ACCESS: Self = Self(0x02);
    /// The variable can be read by the running operating system.
    pub const RUNTIME_ACCESS: Self = Self(0x04);
    /// The variable is a hardware error record.
    pub const HARDWARE_ERROR_RECORD: Self = Self(0x08);
    /// Writes have to be authenticated (deprecated form).
    pub const AUTHENTICATED_WRITE_ACCESS: Self = Self(0x10);
    /// Writes have to be authenticated with a time stamp.
    pub const TIME_BASED_AUTHENTICATED_WRITE_ACCESS: Self = Self(0x20);
    /// A write appends to the value.
    pub const APPEND_WRITE: Self = Self(0x40);
    /// Writes use the enhanced authentication descriptor.
    pub const ENHANCED_AUTHENTICATED_ACCESS: Self = Self(0x80);

    /// Whether every bit of `other` is set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for UefiVariableAttributes {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Attributes of a boot option (`LOAD_OPTION_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LoadOptionAttributes(pub u32);

impl LoadOptionAttributes {
    /// The option is tried when booting.
    pub const ACTIVE: Self = Self(0x0001);
    /// All drivers are reconnected before the option is started.
    pub const FORCE_RECONNECT: Self = Self(0x0002);
    /// The option is not shown in a boot menu.
    pub const HIDDEN: Self = Self(0x0008);
    /// The bits that hold the category of the option.
    pub const CATEGORY: Self = Self(0x1F00);
    /// Category value of an application, as opposed to a boot entry (zero).
    pub const CATEGORY_APP: Self = Self(0x0100);

    /// Whether every bit of `other` is set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

/// Attributes of a file (`EFI_FILE_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FileAttributes(pub u64);

impl FileAttributes {
    /// The file cannot be written.
    pub const READ_ONLY: Self = Self(0x01);
    /// The file is hidden.
    pub const HIDDEN: Self = Self(0x02);
    /// The file belongs to the system.
    pub const SYSTEM: Self = Self(0x04);
    /// Reserved by the UEFI specification.
    pub const RESERVED: Self = Self(0x08);
    /// The entry is a directory.
    pub const DIRECTORY: Self = Self(0x10);
    /// The file was changed since the last backup.
    pub const ARCHIVE: Self = Self(0x20);
    /// Every bit that the UEFI specification defines.
    pub const VALID: Self = Self(0x37);

    /// Whether every bit of `other` is set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

/// A UEFI variable as the phone hands it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UefiVariable {
    /// Attributes of the variable.
    pub attributes: UefiVariableAttributes,
    /// Size of the value as the phone reports it.
    pub data_size: u32,
    /// The value, as far as it came with the answer. An answer carries at
    /// most 247 bytes of it; compare the length with `data_size`.
    pub data: Vec<u8>,
}

/// A point in time in the form of `EFI_TIME`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EfiTime {
    /// Year, 1900 to 9999. Zero when the time is not set.
    pub year: u16,
    /// Month, 1 to 12.
    pub month: u8,
    /// Day of the month, 1 to 31.
    pub day: u8,
    /// Hour, 0 to 23.
    pub hour: u8,
    /// Minute, 0 to 59.
    pub minute: u8,
    /// Second, 0 to 59.
    pub second: u8,
    /// Nanoseconds, 0 to 999,999,999.
    pub nanosecond: u32,
    /// Offset from UTC in minutes, or [`EfiTime::UNSPECIFIED_TIMEZONE`].
    pub timezone: i16,
    /// Daylight saving flags.
    pub daylight: u8,
}

impl EfiTime {
    /// Size of the structure in bytes.
    pub const SIZE: usize = 16;

    /// Value of `timezone` when the time is local time.
    pub const UNSPECIFIED_TIMEZONE: i16 = 0x07FF;

    /// Reads the 16 bytes at `offset`.
    pub fn parse(buffer: &[u8], offset: usize) -> Result<Self, Error> {
        let bytes: &[u8; Self::SIZE] = slice(buffer, offset, Self::SIZE)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or(CUT_ENTRY)?;
        Ok(Self {
            year: u16::from_le_bytes([bytes[0], bytes[1]]),
            month: bytes[2],
            day: bytes[3],
            hour: bytes[4],
            minute: bytes[5],
            second: bytes[6],
            nanosecond: u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
            timezone: i16::from_le_bytes([bytes[12], bytes[13]]),
            daylight: bytes[14],
        })
    }

    /// Whether the time is local time and not UTC with an offset.
    pub fn is_local(&self) -> bool {
        self.timezone == Self::UNSPECIFIED_TIMEZONE
    }
}

const CUT_ENTRY: Error = Error::BadAnswer("a directory entry is cut off");
const CUT_OPTION: Error = Error::BadAnswer("a boot option is cut off");

/// One entry of a directory on the phone, in the form of `EFI_FILE_INFO`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo {
    /// Size of this entry in the listing, name included.
    pub size: u64,
    /// Size of the file in bytes.
    pub file_size: u64,
    /// Space that the file takes on the volume.
    pub physical_size: u64,
    /// When the file was created.
    pub create_time: EfiTime,
    /// When the file was last read.
    pub last_access_time: EfiTime,
    /// When the file was last changed.
    pub modification_time: EfiTime,
    /// Attributes of the file.
    pub attribute: FileAttributes,
    /// Name of the file.
    pub file_name: String,
}

impl FileInfo {
    /// Size of the fixed part of an entry. The name follows it.
    pub const HEADER_SIZE: usize = 80;

    /// Reads the entry at `offset` of a listing.
    pub fn parse(buffer: &[u8], offset: usize) -> Result<Self, Error> {
        let field = |at: usize| le::read_u64(buffer, offset + at).map_err(|_| CUT_ENTRY);
        let size = field(0)?;
        let name_length = usize::try_from(size)
            .ok()
            .and_then(|size| size.checked_sub(Self::HEADER_SIZE))
            .ok_or(Error::BadAnswer(
                "a directory entry is smaller than its fixed part",
            ))?;
        let file_name = text::read_utf16le(buffer, offset + Self::HEADER_SIZE, name_length)
            .map_err(|_| CUT_ENTRY)?;
        Ok(Self {
            size,
            file_size: field(8)?,
            physical_size: field(16)?,
            create_time: EfiTime::parse(buffer, offset + 24)?,
            last_access_time: EfiTime::parse(buffer, offset + 40)?,
            modification_time: EfiTime::parse(buffer, offset + 56)?,
            attribute: FileAttributes(field(72)?),
            file_name: without_trailing_nuls(file_name),
        })
    }

    /// Whether the entry is a directory.
    pub fn is_directory(&self) -> bool {
        self.attribute.contains(FileAttributes::DIRECTORY)
    }

    /// Reads a whole listing: entries one after the other, each as long as
    /// its `size` says.
    pub fn parse_list(listing: &[u8]) -> Result<Vec<Self>, Error> {
        let mut entries = Vec::new();
        let mut offset = 0;
        while offset != listing.len() {
            let entry = Self::parse(listing, offset)?;
            // `parse` made sure that the entry is not empty and fits, so this
            // loop always moves on and stops at the end. The original spins
            // forever on an entry of size zero.
            offset += entry.size as usize;
            entries.push(entry);
        }
        Ok(entries)
    }
}

/// One entry of the boot menu of the firmware.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootOption {
    /// Position in the boot order.
    pub boot_order_index: u8,
    /// Number of the option, as in the variable name `Boot0003`.
    pub boot_option: u16,
    /// Attributes of the option.
    pub attributes: LoadOptionAttributes,
    /// Name of the option.
    pub description: String,
    /// What is started, as text.
    pub device_path: String,
    /// Arguments for what is started. Empty when the option has none.
    pub command_line: String,
    /// Where the description starts inside the entry.
    pub description_string_offset: u16,
    /// Where the device path starts inside the entry.
    pub device_path_string_offset: u16,
    /// Where the command line starts inside the entry, or zero.
    pub command_line_string_offset: u16,
    /// Size of the entry.
    pub total_size: u16,
}

impl BootOption {
    /// Size of the fixed part of an entry.
    pub const HEADER_SIZE: usize = 15;

    /// Reads the entry at `offset` of a list of boot options.
    pub fn parse(buffer: &[u8], offset: usize) -> Result<Self, Error> {
        let word = |at: usize| be::read_u16(buffer, offset + at).map_err(|_| CUT_OPTION);
        let boot_order_index = *buffer.get(offset).ok_or(CUT_OPTION)?;
        let attributes = be::read_u32(buffer, offset + 1).map_err(|_| CUT_OPTION)?;
        let boot_option = word(5)?;
        let description_at = word(7)?;
        let device_path_at = word(9)?;
        let command_line_at = word(11)?;
        let total_size = word(13)?;

        // The texts lie one after the other; each ends where the next starts.
        let string = |from: u16, to: u16| -> Result<String, Error> {
            let length = usize::from(to)
                .checked_sub(usize::from(from))
                .ok_or(Error::BadAnswer(
                    "the texts of a boot option are out of order",
                ))?;
            text::read_utf16le(buffer, offset + usize::from(from), length)
                .map(without_trailing_nuls)
                .map_err(|_| CUT_OPTION)
        };
        let description = string(description_at, device_path_at)?;
        let (device_path, command_line) = if command_line_at == 0 {
            (string(device_path_at, total_size)?, String::new())
        } else {
            (
                string(device_path_at, command_line_at)?,
                string(command_line_at, total_size)?,
            )
        };

        Ok(Self {
            boot_order_index,
            boot_option,
            attributes: LoadOptionAttributes(attributes),
            description,
            device_path,
            command_line,
            description_string_offset: description_at,
            device_path_string_offset: device_path_at,
            command_line_string_offset: command_line_at,
            total_size,
        })
    }

    /// Reads a whole list: entries one after the other, each as long as its
    /// `total_size` says.
    pub fn parse_list(list: &[u8]) -> Result<Vec<Self>, Error> {
        let mut options = Vec::new();
        let mut offset = 0;
        while offset != list.len() {
            let option = Self::parse(list, offset)?;
            // The original spins forever on an entry of size zero and reads
            // past the end when the sizes do not add up.
            if option.total_size == 0 {
                return Err(Error::BadAnswer("a boot option has no size"));
            }
            offset += usize::from(option.total_size);
            if offset > list.len() {
                return Err(CUT_OPTION);
            }
            options.push(option);
        }
        Ok(options)
    }
}

fn without_trailing_nuls(mut text: String) -> String {
    text.truncate(text.trim_end_matches('\0').len());
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boot_option(description: &str, device_path: &str, command_line: Option<&str>) -> Vec<u8> {
        let description = text::utf16le_bytes(&format!("{description}\0"));
        let device_path = text::utf16le_bytes(&format!("{device_path}\0"));
        let command_line = command_line.map(|line| text::utf16le_bytes(&format!("{line}\0")));

        let description_at = BootOption::HEADER_SIZE;
        let device_path_at = description_at + description.len();
        let command_line_at = device_path_at + device_path.len();
        let total = command_line_at + command_line.as_ref().map_or(0, Vec::len);

        let mut entry = vec![2u8];
        entry.extend_from_slice(&0x0000_0101u32.to_be_bytes());
        entry.extend_from_slice(&7u16.to_be_bytes());
        entry.extend_from_slice(&(description_at as u16).to_be_bytes());
        entry.extend_from_slice(&(device_path_at as u16).to_be_bytes());
        let command_line_field = if command_line.is_some() {
            command_line_at as u16
        } else {
            0
        };
        entry.extend_from_slice(&command_line_field.to_be_bytes());
        entry.extend_from_slice(&(total as u16).to_be_bytes());
        entry.extend_from_slice(&description);
        entry.extend_from_slice(&device_path);
        entry.extend_from_slice(&command_line.unwrap_or_default());
        entry
    }

    fn file_info(name: &str, file_size: u64, attribute: u64) -> Vec<u8> {
        let name = text::utf16le_bytes(&format!("{name}\0"));
        let mut entry = vec![0u8; FileInfo::HEADER_SIZE];
        le::write_u64(&mut entry, 0, (FileInfo::HEADER_SIZE + name.len()) as u64).unwrap();
        le::write_u64(&mut entry, 8, file_size).unwrap();
        le::write_u64(&mut entry, 16, file_size.next_multiple_of(4096)).unwrap();
        // 2015-11-20 14:05:59.5 local time, with daylight saving.
        let time = [
            0xDF, 0x07, 11, 20, 14, 5, 59, 0, 0x00, 0x65, 0xCD, 0x1D, 0xFF, 0x07, 1, 0,
        ];
        entry[24..40].copy_from_slice(&time);
        entry[56..72].copy_from_slice(&time);
        le::write_u64(&mut entry, 72, attribute).unwrap();
        entry.extend_from_slice(&name);
        entry
    }

    #[test]
    fn boot_options_with_and_without_a_command_line() {
        let mut list = boot_option("Windows Boot Manager", "HD(1,GPT)/bootmgfw.efi", None);
        let first_size = list.len();
        list.extend(boot_option("Flash", "FvFile(1234)", Some("-ufp")));

        let options = BootOption::parse_list(&list).unwrap();
        assert_eq!(options.len(), 2);
        assert_eq!(options[0].boot_order_index, 2);
        assert_eq!(options[0].boot_option, 7);
        assert!(options[0].attributes.contains(LoadOptionAttributes::ACTIVE));
        assert!(
            options[0]
                .attributes
                .contains(LoadOptionAttributes::CATEGORY_APP)
        );
        assert!(!options[0].attributes.contains(LoadOptionAttributes::HIDDEN));
        assert_eq!(options[0].description, "Windows Boot Manager");
        assert_eq!(options[0].device_path, "HD(1,GPT)/bootmgfw.efi");
        assert_eq!(options[0].command_line, "");
        assert_eq!(options[0].command_line_string_offset, 0);
        assert_eq!(usize::from(options[0].total_size), first_size);
        assert_eq!(options[1].description, "Flash");
        assert_eq!(options[1].device_path, "FvFile(1234)");
        assert_eq!(options[1].command_line, "-ufp");
    }

    #[test]
    fn broken_boot_options_are_errors() {
        let good = boot_option("A", "B", None);
        assert!(BootOption::parse_list(&[]).unwrap().is_empty());

        // The original never returns from these two.
        assert!(matches!(
            BootOption::parse_list(&[0u8; 15]),
            Err(Error::BadAnswer(_))
        ));
        assert!(matches!(
            BootOption::parse_list(&[0u8; 40]),
            Err(Error::BadAnswer(_))
        ));

        // Padding after the last entry.
        let mut padded = good.clone();
        padded.extend_from_slice(&[0; 3]);
        assert!(matches!(
            BootOption::parse_list(&padded),
            Err(Error::BadAnswer(_))
        ));

        // An entry that says it is longer than the list.
        let mut long = good.clone();
        long[13..15].copy_from_slice(&0x0100u16.to_be_bytes());
        assert!(matches!(
            BootOption::parse_list(&long),
            Err(Error::BadAnswer(_))
        ));

        // The device path starts before the description.
        let mut swapped = good.clone();
        swapped[9..11].copy_from_slice(&3u16.to_be_bytes());
        assert!(matches!(
            BootOption::parse_list(&swapped),
            Err(Error::BadAnswer(_))
        ));

        for cut in 1..good.len() {
            assert!(
                matches!(
                    BootOption::parse_list(&good[..cut]),
                    Err(Error::BadAnswer(_))
                ),
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn directory_entries() {
        let mut listing = file_info(".", 0, 0x10);
        listing.extend(file_info("bootmgfw.efi", 1_234_567, 0x21));

        let entries = FileInfo::parse_list(&listing).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].file_name, ".");
        assert!(entries[0].is_directory());
        assert_eq!(entries[0].size, 84);
        assert_eq!(entries[1].file_name, "bootmgfw.efi");
        assert_eq!(entries[1].file_size, 1_234_567);
        assert_eq!(entries[1].physical_size, 1_236_992);
        assert!(!entries[1].is_directory());
        assert!(entries[1].attribute.contains(FileAttributes::READ_ONLY));
        assert_eq!(
            entries[1].create_time,
            EfiTime {
                year: 2015,
                month: 11,
                day: 20,
                hour: 14,
                minute: 5,
                second: 59,
                nanosecond: 500_000_000,
                timezone: EfiTime::UNSPECIFIED_TIMEZONE,
                daylight: 1,
            }
        );
        assert!(entries[1].create_time.is_local());
        assert_eq!(entries[1].last_access_time, EfiTime::default());
        assert!(!entries[1].last_access_time.is_local());
    }

    #[test]
    fn broken_directory_entries_are_errors() {
        let good = file_info("a.txt", 5, 0);
        assert!(FileInfo::parse_list(&[]).unwrap().is_empty());

        // The original never returns from an entry of size zero.
        assert!(matches!(
            FileInfo::parse_list(&[0u8; 80]),
            Err(Error::BadAnswer(_))
        ));

        let mut small = good.clone();
        le::write_u64(&mut small, 0, 79).unwrap();
        assert!(matches!(
            FileInfo::parse_list(&small),
            Err(Error::BadAnswer(_))
        ));

        let mut long = good.clone();
        le::write_u64(&mut long, 0, good.len() as u64 + 2).unwrap();
        assert!(matches!(
            FileInfo::parse_list(&long),
            Err(Error::BadAnswer(_))
        ));

        let mut huge = good.clone();
        le::write_u64(&mut huge, 0, u64::MAX).unwrap();
        assert!(matches!(
            FileInfo::parse_list(&huge),
            Err(Error::BadAnswer(_))
        ));

        for cut in 1..good.len() {
            assert!(
                matches!(FileInfo::parse_list(&good[..cut]), Err(Error::BadAnswer(_))),
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn variable_attributes_combine() {
        let attributes =
            UefiVariableAttributes::NON_VOLATILE | UefiVariableAttributes::BOOT_SERVICE_ACCESS;
        assert_eq!(attributes.0, 3);
        assert!(attributes.contains(UefiVariableAttributes::NON_VOLATILE));
        assert!(!attributes.contains(UefiVariableAttributes::RUNTIME_ACCESS));
    }
}
