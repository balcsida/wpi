//! What the flash application tells about the phone, and the small values
//! that go into its commands.

use std::ops::BitOr;

use wpi_bytes::hex;

use crate::error::Error;
use crate::info::{FlashAppType, InfoAnswer, LogAudience, PhoneInfoState};

/// What the flash application tells about itself and the phone.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FlashAppPhoneInfo {
    /// How much was read.
    pub state: PhoneInfoState,
    /// The firmware version (parameter `FVER`). Extended information.
    pub firmware: Option<String>,
    /// The hash of the root key (parameter `RRKH`). Extended information.
    pub root_key_hash: Option<Vec<u8>>,
    /// The application that answered. `None` when it did not say.
    pub app: Option<FlashAppType>,
    /// Major version of the flash application.
    pub flash_app_version_major: u8,
    /// Minor version of the flash application.
    pub flash_app_version_minor: u8,
    /// Major version of the flash protocol.
    pub flash_app_protocol_version_major: u8,
    /// Minor version of the flash protocol.
    pub flash_app_protocol_version_minor: u8,
    /// Largest transfer that the phone takes.
    pub transfer_size: u32,
    /// Whether the manufacturing operating system can be loaded over USB.
    pub mmos_over_usb_supported: bool,
    /// Size of the SD card in sectors.
    pub sd_card_size_in_sectors: u32,
    /// Size of the buffer that the phone collects data in before it writes.
    pub write_buffer_size: u32,
    /// Size of the eMMC in sectors.
    pub emmc_size_in_sectors: u32,
    /// The platform ID, for example `Nokia.MSM8226.P6036`.
    pub platform_id: Option<String>,
    /// The flash protocols that the phone takes, as bits of [`FfuProtocol`].
    pub secure_ffu_supported_protocol_mask: u16,
    /// Whether the phone takes asynchronous flashing.
    pub async_support: bool,
    /// Whether Secure Boot of the platform is on.
    pub platform_secure_boot_enabled: bool,
    /// Whether the phone only takes signed FFU images.
    pub secure_ffu_enabled: bool,
    /// Whether JTAG is switched off.
    pub jtag_disabled: bool,
    /// Whether the phone has a research and development certificate.
    pub rdc_present: bool,
    /// Whether the phone was authenticated.
    pub authenticated: bool,
    /// Whether UEFI Secure Boot is on.
    pub uefi_secure_boot_enabled: bool,
    /// Whether the phone has a secondary hardware key.
    pub secondary_hardware_key_present: bool,
    /// Whether the flash application insists on signed images: it does
    /// unless the phone is authenticated, has an RDC or has secure FFU off.
    pub is_bootloader_secure: bool,
}

fn enabled(on: bool) -> &'static str {
    if on { "Enabled" } else { "Disabled" }
}

impl FlashAppPhoneInfo {
    /// Takes over what an answer to `NOKV` says.
    pub(crate) fn apply(&mut self, answer: &InfoAnswer<'_>) -> Result<(), Error> {
        let app = answer.app()?;
        self.app = Some(app);
        if app == FlashAppType::FlashApp {
            let versions = answer.versions()?;
            self.flash_app_protocol_version_major = versions.protocol_major;
            self.flash_app_protocol_version_minor = versions.protocol_minor;
            self.flash_app_version_major = versions.major;
            self.flash_app_version_minor = versions.minor;
        }

        for block in answer.subblocks()? {
            let payload = block.payload;
            match block.id {
                0x01 => self.transfer_size = answer.u32(payload)?,
                0x02 => self.write_buffer_size = answer.u32(payload)?,
                0x03 => self.emmc_size_in_sectors = answer.u32(payload)?,
                0x04 => self.sd_card_size_in_sectors = answer.u32(payload)?,
                0x05 => {
                    let id = answer.ascii(payload, block.length)?;
                    self.platform_id = Some(id.trim_matches([' ', '\0']).to_owned());
                }
                0x0D => self.async_support = answer.byte(payload + 1)? == 1,
                0x0F => {
                    // The first byte is the version of the block.
                    self.platform_secure_boot_enabled = answer.byte(payload + 1)? == 1;
                    self.secure_ffu_enabled = answer.byte(payload + 2)? == 1;
                    self.jtag_disabled = answer.byte(payload + 3)? == 1;
                    self.rdc_present = answer.byte(payload + 4)? == 1;
                    self.authenticated = matches!(answer.byte(payload + 5)?, 1 | 2);
                    self.uefi_secure_boot_enabled = answer.byte(payload + 6)? == 1;
                    self.secondary_hardware_key_present = answer.byte(payload + 7)? == 1;
                }
                0x10 => {
                    // The first byte is the version of the block.
                    answer.byte(payload)?;
                    self.secure_ffu_supported_protocol_mask = answer.u16(payload + 1)?;
                }
                0x1F => self.mmos_over_usb_supported = answer.byte(payload)? == 1,
                _ => {}
            }
        }
        Ok(())
    }

    /// The lines that the original writes to its log for this information.
    pub fn log_lines(&self, audience: LogAudience) -> Vec<String> {
        let mut lines = Vec::new();
        if self.state == PhoneInfoState::Extended {
            if let Some(hash) = &self.root_key_hash {
                lines.push(format!("Root key hash: {}", hex::encode_upper(hash, "")));
            }
            if let Some(firmware) = self.firmware.as_deref().filter(|f| !f.is_empty()) {
                lines.push(format!("Firmware version: {firmware}"));
            }
        }
        if self.app == Some(FlashAppType::FlashApp) {
            lines.push(format!(
                "Flash app: {}.{}",
                self.flash_app_version_major, self.flash_app_version_minor
            ));
            lines.push(format!(
                "Flash protocol: {}.{}",
                self.flash_app_protocol_version_major, self.flash_app_protocol_version_minor
            ));
        }
        lines.push(format!(
            "SecureBoot: {} (Platform Secure Boot: {}, UEFI Secure Boot: {})",
            enabled(self.platform_secure_boot_enabled && self.uefi_secure_boot_enabled),
            enabled(self.platform_secure_boot_enabled),
            enabled(self.uefi_secure_boot_enabled)
        ));
        lines.push(match audience {
            LogAudience::Console => {
                format!("Flash app security: {}", enabled(self.is_bootloader_secure))
            }
            LogAudience::File => format!(
                "Flash app security: {} (FFU security: {}, RDC: {}, Authenticated: {})",
                enabled(self.is_bootloader_secure),
                enabled(self.secure_ffu_enabled),
                if self.rdc_present {
                    "Present"
                } else {
                    "Not found"
                },
                if self.authenticated { "True" } else { "False" }
            ),
        });
        lines.push(format!(
            "JTAG: {}",
            if self.jtag_disabled {
                "Disabled"
            } else {
                "Enabled"
            }
        ));
        lines
    }
}

/// The security state of the phone (parameter `SS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecurityStatus {
    /// Not zero on a test device.
    pub is_test_device: u8,
    /// Whether Secure Boot of the platform is on.
    pub platform_secure_boot_status: bool,
    /// Whether the fuse is blown that makes the phone insist on signed FFU images.
    pub secure_ffu_efuse_status: bool,
    /// Whether debugging is on.
    pub debug_status: bool,
    /// Whether the phone has a research and development certificate.
    pub rdc_status: bool,
    /// Whether the phone was authenticated.
    pub authentication_status: bool,
    /// Whether UEFI Secure Boot is on.
    pub uefi_secure_boot_status: bool,
    /// Whether the phone has a hardware key for cryptography.
    pub crypto_hardware_key: bool,
}

impl SecurityStatus {
    /// Whether the flash application takes unsigned data: it does when the
    /// phone is authenticated, has an RDC, or does not insist on signed FFU
    /// images.
    pub fn is_bootloader_unlocked(&self) -> bool {
        self.authentication_status || self.rdc_status || !self.secure_ffu_efuse_status
    }
}

/// Versions of the flash application and its protocol (parameter `FAI`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashVersion {
    /// Major version of the application.
    pub application_major: u8,
    /// Minor version of the application.
    pub application_minor: u8,
    /// Major version of the protocol.
    pub protocol_major: u8,
    /// Minor version of the protocol.
    pub protocol_minor: u8,
}

/// The flash protocols for FFU images. The values are the bits of
/// [`FlashAppPhoneInfo::secure_ffu_supported_protocol_mask`] and the protocol
/// number in the flash messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfuProtocol {
    /// Synchronous, version 1: one chunk in a message.
    SyncV1 = 1,
    /// Asynchronous, version 1.
    AsyncV1 = 2,
    /// Synchronous, version 2: as many chunks in a message as the write buffer holds.
    SyncV2 = 4,
    /// Asynchronous, version 2.
    AsyncV2 = 8,
    /// Asynchronous, version 3.
    AsyncV3 = 16,
}

impl FfuProtocol {
    /// The bit of this protocol in the mask of supported protocols.
    pub fn mask(self) -> u16 {
        self as u16
    }
}

/// Options for flashing an FFU image, sent with its header.
///
/// The checks can only be skipped on phones that allow it, such as
/// engineering phones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FlashOptions(pub u8);

impl FlashOptions {
    /// Everything is checked and written.
    pub const NONE: Self = Self(0);
    /// Go through the image without writing it.
    pub const SKIP_WRITE: Self = Self(1);
    /// Do not compare the chunks with the hash table.
    pub const SKIP_HASH_CHECK: Self = Self(2);
    /// Do not compare the platform ID of the image with that of the phone.
    pub const SKIP_ID_CHECK: Self = Self(4);
    /// Do not check the signature of the image.
    pub const SKIP_SIGNATURE_CHECK: Self = Self(8);

    /// The options as the byte that is sent.
    pub fn bits(self) -> u8 {
        self.0
    }

    /// Whether all of `other` is set.
    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitOr for FlashOptions {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// A fuse of the phone. The values are the bits of the security flags
/// (parameter `FCS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fuse {
    /// Secure Boot.
    SecureBoot = 1,
    /// Verification of FFU images.
    FfuVerify = 2,
    /// JTAG is off.
    Jtag = 4,
    /// Secondary hardware key.
    Shk = 8,
    /// SIM lock.
    Simlock = 16,
    /// Production is done.
    ProductionDone = 32,
    /// Root key hash.
    Rkh = 64,
    /// Public ID.
    PublicId = 128,
    /// Device attestation key.
    Dak = 256,
    /// Security generation.
    SecGen = 512,
    /// OEM ID.
    OemId = 1024,
    /// Fast boot.
    FastBoot = 2048,
    /// Secure mode of the SPDM.
    SpdmSecMode = 4096,
    /// Watchdog of the RPM.
    RpmWdog = 8192,
    /// SSM.
    Ssm = 16384,
}

impl Fuse {
    /// The bit of this fuse in the security flags.
    pub fn mask(self) -> u32 {
        self as u32
    }

    /// Whether this fuse is set in the security flags.
    pub fn is_set_in(self, security_flags: u32) -> bool {
        security_flags & self.mask() == self.mask()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(answer: &[u8]) -> Result<FlashAppPhoneInfo, Error> {
        let mut info = FlashAppPhoneInfo::default();
        info.apply(&InfoAnswer::new(answer)?.expect("not NOKU"))?;
        Ok(info)
    }

    #[test]
    fn every_block_lands_in_its_field() {
        let mut answer = b"NOKV\0\x02\x02\x00\x02\x1B\x0B".to_vec();
        answer.extend(b"\x01\x00\x04\x00\x24\x00\x00");
        answer.extend(b"\x02\x00\x04\x00\x10\x00\x00");
        answer.extend(b"\x03\x00\x04\x03\xA3\xE0\x00");
        answer.extend(b"\x04\x00\x04\x00\x00\x12\x34");
        answer.extend(b"\x05\x00\x18Nokia.MSM8226.P6036\0\0\0  ");
        answer.extend(b"\x0D\x00\x02\x00\x01");
        answer.extend(b"\x0F\x00\x08\x03\x01\x01\x01\x00\x02\x01\x01");
        answer.extend(b"\x10\x00\x03\x01\x00\x1F");
        answer.extend(b"\x1F\x00\x01\x01");
        answer.extend(b"\x20\x00\x02\xCA\xFE");
        answer.extend(b"\x77\x00\x00");

        assert_eq!(
            parse(&answer).unwrap(),
            FlashAppPhoneInfo {
                app: Some(FlashAppType::FlashApp),
                flash_app_version_major: 2,
                flash_app_version_minor: 0x1B,
                flash_app_protocol_version_major: 2,
                flash_app_protocol_version_minor: 0,
                transfer_size: 0x0024_0000,
                write_buffer_size: 0x0010_0000,
                emmc_size_in_sectors: 0x03A3_E000,
                sd_card_size_in_sectors: 0x1234,
                platform_id: Some("Nokia.MSM8226.P6036".to_owned()),
                async_support: true,
                platform_secure_boot_enabled: true,
                secure_ffu_enabled: true,
                jtag_disabled: true,
                rdc_present: false,
                authenticated: true,
                uefi_secure_boot_enabled: true,
                secondary_hardware_key_present: true,
                secure_ffu_supported_protocol_mask: 0x1F,
                mmos_over_usb_supported: true,
                ..FlashAppPhoneInfo::default()
            }
        );
    }

    #[test]
    fn versions_are_only_taken_from_the_flash_application() {
        let info = parse(b"NOKV\0\x01\x02\x03\x04\x05\x00").unwrap();
        assert_eq!(info.app, Some(FlashAppType::BootManager));
        assert_eq!(info.flash_app_version_major, 0);
        assert_eq!(info.flash_app_protocol_version_major, 0);
    }

    #[test]
    fn fields_outside_the_answer_are_errors() {
        // The security block is cut after six of its eight bytes.
        assert!(matches!(
            parse(b"NOKV\0\x02\x02\x00\x02\x1B\x01\x0F\x00\x08\x03\x01\x01\x01\x00\x02"),
            Err(Error::BadAnswer)
        ));
        // The platform ID claims more bytes than there are.
        assert!(matches!(
            parse(b"NOKV\0\x02\x02\x00\x02\x1B\x01\x05\x00\x09Nokia"),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(
            parse(b"NOKV\0\x02\x02\x00\x02\x1B\x01\x10\x00\x03\x01\x00"),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(parse(b"NOKV\0\x02\x02"), Err(Error::BadAnswer)));
    }

    #[test]
    fn a_field_may_reach_past_the_stated_length_of_its_block() {
        // The block says it is one byte long; the original reads four anyway.
        let info = parse(b"NOKV\0\x02\x02\x00\x02\x1B\x01\x01\x00\x01\x00\x00\x12\x34").unwrap();
        assert_eq!(info.transfer_size, 0x1234);
    }

    #[test]
    fn log_lines_for_the_file_and_the_console() {
        let info = FlashAppPhoneInfo {
            state: PhoneInfoState::Extended,
            firmware: Some("02040.00021.15235.50000".to_owned()),
            root_key_hash: Some(vec![0xDE, 0xAD, 0x01]),
            app: Some(FlashAppType::FlashApp),
            flash_app_version_major: 2,
            flash_app_version_minor: 27,
            flash_app_protocol_version_major: 2,
            flash_app_protocol_version_minor: 0,
            platform_secure_boot_enabled: true,
            uefi_secure_boot_enabled: false,
            secure_ffu_enabled: true,
            is_bootloader_secure: true,
            ..FlashAppPhoneInfo::default()
        };
        assert_eq!(
            info.log_lines(LogAudience::File),
            [
                "Root key hash: DEAD01",
                "Firmware version: 02040.00021.15235.50000",
                "Flash app: 2.27",
                "Flash protocol: 2.0",
                "SecureBoot: Disabled (Platform Secure Boot: Enabled, UEFI Secure Boot: Disabled)",
                "Flash app security: Enabled (FFU security: Enabled, RDC: Not found, Authenticated: False)",
                "JTAG: Enabled",
            ]
        );
        assert_eq!(
            info.log_lines(LogAudience::Console)[5],
            "Flash app security: Enabled"
        );

        let basic = FlashAppPhoneInfo {
            state: PhoneInfoState::Basic,
            firmware: Some(String::new()),
            jtag_disabled: true,
            rdc_present: true,
            authenticated: true,
            ..info
        };
        assert_eq!(
            basic.log_lines(LogAudience::File)[2..],
            [
                "SecureBoot: Disabled (Platform Secure Boot: Enabled, UEFI Secure Boot: Disabled)",
                "Flash app security: Enabled (FFU security: Enabled, RDC: Present, Authenticated: True)",
                "JTAG: Disabled",
            ]
        );
    }

    #[test]
    fn small_values() {
        assert_eq!(
            (FlashOptions::SKIP_WRITE | FlashOptions::SKIP_SIGNATURE_CHECK).bits(),
            9
        );
        assert!(FlashOptions(9).contains(FlashOptions::SKIP_SIGNATURE_CHECK));
        assert!(!FlashOptions::NONE.contains(FlashOptions::SKIP_HASH_CHECK));
        assert!(FlashOptions(7).contains(FlashOptions::SKIP_ID_CHECK));
        assert_eq!(FfuProtocol::SyncV2.mask(), 4);
        assert_eq!(FfuProtocol::AsyncV3.mask(), 16);
        assert_eq!(FfuProtocol::SyncV1.mask() | FfuProtocol::AsyncV1.mask(), 3);
        assert_eq!(FfuProtocol::AsyncV2.mask(), 8);
        assert!(Fuse::Jtag.is_set_in(0x0000_0007));
        assert!(!Fuse::Ssm.is_set_in(0x0000_3FFF));
        assert_eq!(Fuse::Ssm.mask(), 0x4000);

        let status = SecurityStatus {
            is_test_device: 0,
            platform_secure_boot_status: true,
            secure_ffu_efuse_status: true,
            debug_status: false,
            rdc_status: false,
            authentication_status: false,
            uefi_secure_boot_status: true,
            crypto_hardware_key: true,
        };
        assert!(!status.is_bootloader_unlocked());
        assert!(
            SecurityStatus {
                rdc_status: true,
                ..status
            }
            .is_bootloader_unlocked()
        );
        assert!(
            SecurityStatus {
                secure_ffu_efuse_status: false,
                ..status
            }
            .is_bootloader_unlocked()
        );
    }
}
