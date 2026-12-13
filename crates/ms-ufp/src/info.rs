//! What the flashing application tells about itself and the phone.

use wpi_bytes::{be, slice, text};

use crate::Error;

/// Which stage of the firmware runs the flashing application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppType {
    /// Value 0: none or unknown.
    #[default]
    Min,
    /// Value 1: the application runs as a UEFI application.
    Uefi,
    /// Value 2: the application runs as a boot application.
    Boot,
    /// Value 3: the end of the range.
    Max,
    /// A value outside the range.
    Other(u8),
}

impl From<u8> for AppType {
    fn from(value: u8) -> Self {
        match value {
            0 => Self::Min,
            1 => Self::Uefi,
            2 => Self::Boot,
            3 => Self::Max,
            other => Self::Other(other),
        }
    }
}

/// A flash protocol, as a bit of
/// [`PhoneInfo::secure_ffu_supported_protocol_mask`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfuProtocol {
    /// Synchronous, version 1: one chunk per message.
    SyncV1 = 1,
    /// Asynchronous, version 1.
    AsyncV1 = 2,
    /// Synchronous, version 2: several chunks per message.
    SyncV2 = 4,
    /// Asynchronous, version 2.
    AsyncV2 = 8,
    /// Asynchronous, version 3.
    AsyncV3 = 16,
}

/// The names that an FFU image is matched against (SMBIOS strings).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceTargetingInfo {
    /// System manufacturer.
    pub manufacturer: String,
    /// System family.
    pub family: String,
    /// Product name.
    pub product_name: String,
    /// Product version.
    pub product_version: String,
    /// SKU number.
    pub sku_number: String,
    /// Manufacturer of the main board.
    pub baseboard_manufacturer: String,
    /// Product name of the main board.
    pub baseboard_product: String,
}

impl DeviceTargetingInfo {
    /// Reads the structure: seven big-endian 16-bit lengths, then the seven
    /// texts one after the other.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        const CUT: Error = Error::BadAnswer("the device targeting info is cut off");
        let mut offset = 14;
        let mut next = |index: usize| -> Result<String, Error> {
            let length = usize::from(be::read_u16(bytes, index * 2).map_err(|_| CUT)?);
            let text = text::read_ascii(bytes, offset, length).map_err(|_| CUT)?;
            offset += length;
            Ok(text)
        };
        Ok(Self {
            manufacturer: next(0)?,
            family: next(1)?,
            product_name: next(2)?,
            product_version: next(3)?,
            sku_number: next(4)?,
            baseboard_manufacturer: next(5)?,
            baseboard_product: next(6)?,
        })
    }
}

/// A storage device that the phone can boot from and flash to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootDevice {
    /// Size in sectors.
    pub sector_count: u32,
    /// Size of a sector in bytes.
    pub sector_size: u32,
    /// Kind of storage.
    pub flash_type: u16,
    /// Number of the device among those of its kind.
    pub flash_index: u16,
    /// A field whose meaning is not known.
    pub unknown: u32,
    /// UEFI device path, as text.
    pub device_path: String,
}

/// The answer to the info query (`NOKV`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PhoneInfo {
    /// Which application answered. [`PhoneInfo::FLASH_APP`] is the flashing
    /// application.
    pub app: u8,
    /// Major version of the application. Only read from a flashing application.
    pub flash_app_version_major: u8,
    /// Minor version of the application. Only read from a flashing application.
    pub flash_app_version_minor: u8,
    /// Major version of the protocol. Only read from a flashing application.
    pub flash_app_protocol_version_major: u8,
    /// Minor version of the protocol. Only read from a flashing application.
    pub flash_app_protocol_version_minor: u8,
    /// Largest transfer that the phone accepts.
    pub transfer_size: u32,
    /// Whether the manufacturing OS can be loaded over USB.
    pub mmos_over_usb_supported: bool,
    /// Size of the SD card in sectors. Only read from a flashing application.
    pub sd_card_size_in_sectors: u32,
    /// Largest payload of one flash message.
    pub write_buffer_size: u32,
    /// Size of the internal storage in sectors.
    pub emmc_size_in_sectors: u32,
    /// Platform ID that FFU images are matched against.
    pub platform_id: Option<String>,
    /// The flash protocols that the phone offers. See [`FfuProtocol`].
    pub secure_ffu_supported_protocol_mask: u16,
    /// Whether the asynchronous flash protocol is offered.
    pub async_support: bool,
    /// Whether the boot ROM checks signatures.
    pub platform_secure_boot_enabled: bool,
    /// Whether FFU images have to be signed.
    pub secure_ffu_enabled: bool,
    /// Whether JTAG is switched off.
    pub jtag_disabled: bool,
    /// Whether a research and development certificate is present.
    pub rdc_present: bool,
    /// Whether the connection was authenticated.
    pub authenticated: bool,
    /// Whether UEFI checks signatures.
    pub uefi_secure_boot_enabled: bool,
    /// Whether a secondary hardware key is present.
    pub secondary_hardware_key_present: bool,
    /// The names that an FFU image is matched against.
    pub targeting: Option<DeviceTargetingInfo>,
    /// Largest free memory region of the application, in bytes.
    pub largest_memory_region: u64,
    /// Which stage of the firmware runs the application.
    pub app_type: AppType,
    /// The storage devices of the phone.
    pub boot_devices: Vec<BootDevice>,
    /// Whether the application refuses unsigned images: FFU security is on,
    /// no development certificate is present and nobody has authenticated.
    pub is_bootloader_secure: bool,
}

impl PhoneInfo {
    /// Value of [`PhoneInfo::app`] for the flashing application.
    pub const FLASH_APP: u8 = 2;

    /// Whether the flashing application answered.
    pub fn is_flash_app(&self) -> bool {
        self.app == Self::FLASH_APP
    }

    /// Whether the phone offers a flash protocol.
    pub fn supports(&self, protocol: FfuProtocol) -> bool {
        self.secure_ffu_supported_protocol_mask & protocol as u16 != 0
    }

    /// Reads the answer to `NOKV`.
    ///
    /// Like the original, the fields of a sub-block are read at their fixed
    /// places even when the sub-block says that it is shorter, as long as the
    /// answer goes on that far.
    pub fn parse(answer: &[u8]) -> Result<Self, Error> {
        const CUT: Error = Error::BadAnswer("the phone info is cut off");
        let byte = |at: usize| answer.get(at).copied().ok_or(CUT);
        let flag = |at: usize| byte(at).map(|value| value == 1);
        let word = |at: usize| be::read_u16(answer, at).map_err(|_| CUT);
        let long = |at: usize| be::read_u32(answer, at).map_err(|_| CUT);

        let mut info = Self {
            app: byte(5)?,
            ..Self::default()
        };
        if info.is_flash_app() {
            info.flash_app_protocol_version_major = byte(6)?;
            info.flash_app_protocol_version_minor = byte(7)?;
            info.flash_app_version_major = byte(8)?;
            info.flash_app_version_minor = byte(9)?;
        }

        let count = byte(10)?;
        let mut offset = 11;
        for _ in 0..count {
            let id = byte(offset)?;
            let length = usize::from(word(offset + 1)?);
            let payload = offset + 3;
            match id {
                0x01 => info.transfer_size = long(payload)?,
                0x02 => info.write_buffer_size = long(payload)?,
                0x03 => info.emmc_size_in_sectors = long(payload)?,
                0x04 => {
                    if info.is_flash_app() {
                        info.sd_card_size_in_sectors = long(payload)?;
                    }
                }
                0x05 => {
                    let id = text::read_ascii(answer, payload, length).map_err(|_| CUT)?;
                    info.platform_id = Some(id.trim_matches([' ', '\0']).to_owned());
                }
                0x0D => info.async_support = flag(payload + 1)?,
                0x0F => {
                    info.platform_secure_boot_enabled = flag(payload + 1)?;
                    info.secure_ffu_enabled = flag(payload + 2)?;
                    info.jtag_disabled = flag(payload + 3)?;
                    info.rdc_present = flag(payload + 4)?;
                    info.authenticated = matches!(byte(payload + 5)?, 1 | 2);
                    info.uefi_secure_boot_enabled = flag(payload + 6)?;
                    info.secondary_hardware_key_present = flag(payload + 7)?;
                }
                0x10 => info.secure_ffu_supported_protocol_mask = word(payload + 1)?,
                0x1F => info.mmos_over_usb_supported = flag(payload)?,
                0x22 => {
                    let path_length = length.checked_sub(16).ok_or(CUT)?;
                    let path =
                        text::read_utf16le(answer, payload + 16, path_length).map_err(|_| CUT)?;
                    info.boot_devices.push(BootDevice {
                        sector_count: long(payload)?,
                        sector_size: long(payload + 4)?,
                        flash_type: word(payload + 8)?,
                        flash_index: word(payload + 10)?,
                        unknown: long(payload + 12)?,
                        device_path: path.trim_matches([' ', '\0']).to_owned(),
                    });
                }
                0x23 => {
                    let block = slice(answer, payload, length).map_err(|_| CUT)?;
                    info.targeting = Some(DeviceTargetingInfo::parse(block)?);
                }
                0x24 => {
                    info.largest_memory_region = be::read_u64(answer, payload).map_err(|_| CUT)?;
                }
                0x25 => info.app_type = AppType::from(byte(payload)?),
                // 0x20 describes the checksum of headers; nothing is read from it.
                _ => {}
            }
            offset = payload + length;
        }

        info.is_bootloader_secure =
            !(info.authenticated || info.rdc_present || !info.secure_ffu_enabled);
        Ok(info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subblock(id: u8, payload: &[u8]) -> Vec<u8> {
        let mut block = vec![id];
        block.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        block.extend_from_slice(payload);
        block
    }

    fn answer(app: u8, blocks: &[Vec<u8>]) -> Vec<u8> {
        let mut answer = b"NOKV\0".to_vec();
        answer.extend_from_slice(&[app, 2, 3, 4, 5, blocks.len() as u8]);
        for block in blocks {
            answer.extend_from_slice(block);
        }
        answer
    }

    fn targeting_block() -> Vec<u8> {
        let texts = [
            "Microsoft",
            "Lumia",
            "RM-1085",
            "1.0",
            "SKU",
            "MS",
            "Cityman",
        ];
        let mut block = Vec::new();
        for text in texts {
            block.extend_from_slice(&(text.len() as u16).to_be_bytes());
        }
        for text in texts {
            block.extend_from_slice(text.as_bytes());
        }
        block
    }

    #[test]
    fn every_subblock_is_read() {
        let mut device = Vec::new();
        device.extend_from_slice(&0x03A3_E000u32.to_be_bytes());
        device.extend_from_slice(&512u32.to_be_bytes());
        device.extend_from_slice(&[0, 1, 0, 2, 0, 0, 0, 9]);
        device.extend_from_slice(&text::utf16le_bytes("VenHw(B615F1F5)\0"));

        let info = PhoneInfo::parse(&answer(
            2,
            &[
                subblock(0x01, &0x00EF_0000u32.to_be_bytes()),
                subblock(0x02, &0x0020_0000u32.to_be_bytes()),
                subblock(0x03, &0x03A3_E000u32.to_be_bytes()),
                subblock(0x04, &0x0100_0000u32.to_be_bytes()),
                subblock(0x05, b" Microsoft.MSM8994.P6211\0\0"),
                subblock(0x0D, &[0, 1]),
                subblock(0x0F, &[3, 1, 1, 1, 0, 2, 1, 0]),
                subblock(0x10, &[1, 0x00, 0x15]),
                subblock(0x1F, &[1]),
                subblock(0x20, &[1, 2, 3]),
                subblock(0x22, &device),
                subblock(0x23, &targeting_block()),
                subblock(0x24, &0x0000_0001_2345_6789u64.to_be_bytes()),
                subblock(0x25, &[2]),
                subblock(0x7E, &[9; 5]),
            ],
        ))
        .unwrap();

        assert!(info.is_flash_app());
        assert_eq!(
            (
                info.flash_app_protocol_version_major,
                info.flash_app_protocol_version_minor,
                info.flash_app_version_major,
                info.flash_app_version_minor
            ),
            (2, 3, 4, 5)
        );
        assert_eq!(info.transfer_size, 0x00EF_0000);
        assert_eq!(info.write_buffer_size, 0x0020_0000);
        assert_eq!(info.emmc_size_in_sectors, 0x03A3_E000);
        assert_eq!(info.sd_card_size_in_sectors, 0x0100_0000);
        assert_eq!(info.platform_id.as_deref(), Some("Microsoft.MSM8994.P6211"));
        assert!(info.async_support);
        assert!(info.platform_secure_boot_enabled);
        assert!(info.secure_ffu_enabled);
        assert!(info.jtag_disabled);
        assert!(!info.rdc_present);
        assert!(info.authenticated);
        assert!(info.uefi_secure_boot_enabled);
        assert!(!info.secondary_hardware_key_present);
        assert_eq!(info.secure_ffu_supported_protocol_mask, 0x15);
        assert!(info.supports(FfuProtocol::SyncV1));
        assert!(info.supports(FfuProtocol::SyncV2));
        assert!(info.supports(FfuProtocol::AsyncV3));
        assert!(!info.supports(FfuProtocol::AsyncV1));
        assert!(info.mmos_over_usb_supported);
        assert_eq!(
            info.boot_devices,
            [BootDevice {
                sector_count: 0x03A3_E000,
                sector_size: 512,
                flash_type: 1,
                flash_index: 2,
                unknown: 9,
                device_path: "VenHw(B615F1F5)".to_owned(),
            }]
        );
        let targeting = info.targeting.unwrap();
        assert_eq!(targeting.manufacturer, "Microsoft");
        assert_eq!(targeting.baseboard_product, "Cityman");
        assert_eq!(info.largest_memory_region, 0x0000_0001_2345_6789);
        assert_eq!(info.app_type, AppType::Boot);
        // Authenticated, so images need no signature.
        assert!(!info.is_bootloader_secure);
    }

    #[test]
    fn another_application_gives_no_versions_and_no_sd_card() {
        let info = PhoneInfo::parse(&answer(
            1,
            &[
                // Cut off, which does not matter because it is not read.
                vec![0x04, 0x00, 0x04],
            ],
        ))
        .unwrap();
        assert!(!info.is_flash_app());
        assert_eq!(info.flash_app_version_major, 0);
        assert_eq!(info.sd_card_size_in_sectors, 0);
        assert_eq!(info.platform_id, None);
        assert_eq!(info.app_type, AppType::Min);
    }

    #[test]
    fn security_decides_whether_the_bootloader_is_secure() {
        let secure = |flags: [u8; 8]| {
            PhoneInfo::parse(&answer(2, &[subblock(0x0F, &flags)]))
                .unwrap()
                .is_bootloader_secure
        };
        assert!(secure([3, 1, 1, 1, 0, 0, 1, 0]));
        assert!(!secure([3, 1, 0, 1, 0, 0, 1, 0]), "FFU security is off");
        assert!(!secure([3, 1, 1, 1, 1, 0, 1, 0]), "certificate present");
        assert!(!secure([3, 1, 1, 1, 0, 1, 1, 0]), "authenticated");
        assert!(!secure([3, 1, 1, 1, 0, 2, 1, 0]), "authenticated");
        assert!(secure([3, 1, 1, 1, 0, 3, 1, 0]));
    }

    #[test]
    fn cut_answers_are_errors() {
        let whole = answer(
            2,
            &[
                subblock(0x05, b"Platform"),
                subblock(0x23, &targeting_block()),
                subblock(0x24, &[0; 8]),
            ],
        );
        PhoneInfo::parse(&whole).unwrap();
        for cut in 0..whole.len() {
            assert!(
                matches!(PhoneInfo::parse(&whole[..cut]), Err(Error::BadAnswer(_))),
                "cut at {cut}"
            );
        }

        // A boot device that is too short for its fixed fields.
        assert!(matches!(
            PhoneInfo::parse(&answer(2, &[subblock(0x22, &[0; 15])])),
            Err(Error::BadAnswer(_))
        ));
        // More sub-blocks announced than sent.
        let mut short = answer(2, &[subblock(0x1F, &[1])]);
        short[10] = 2;
        assert!(matches!(PhoneInfo::parse(&short), Err(Error::BadAnswer(_))));
    }

    #[test]
    fn targeting_info_needs_all_its_texts() {
        let block = targeting_block();
        assert!(DeviceTargetingInfo::parse(&block).is_ok());
        assert!(DeviceTargetingInfo::parse(&block[..block.len() - 1]).is_err());
        assert!(DeviceTargetingInfo::parse(&block[..13]).is_err());
        assert_eq!(
            DeviceTargetingInfo::parse(&[0; 14]).unwrap(),
            DeviceTargetingInfo::default()
        );
    }

    #[test]
    fn app_types() {
        assert_eq!(AppType::from(0), AppType::Min);
        assert_eq!(AppType::from(1), AppType::Uefi);
        assert_eq!(AppType::from(2), AppType::Boot);
        assert_eq!(AppType::from(3), AppType::Max);
        assert_eq!(AppType::from(9), AppType::Other(9));
    }
}
