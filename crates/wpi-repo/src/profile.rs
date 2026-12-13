//! Flashing profiles: the settings with which the custom flash gets through
//! on a phone.
//!
//! The settings follow from the firmware of the phone and from the FFU that
//! is used as the template, so a profile that was found on one phone fits
//! every phone with the same firmware. Without a profile the settings are
//! searched for, with a restart of the phone for every try.

use crate::text::{eq_ignore_case_opt, is_null_or_white_space};
use crate::{Error, Result};

/// The scan only tries sizes that are a small multiple of the memory gap it
/// estimates, which is under a megabyte on the phones that were seen. A
/// profile from a file is sent to the phone as it is, so anything far outside
/// of that is not taken.
pub const MAXIMUM_FILL_SIZE: u32 = 0x400_0000;

/// How much larger than the fill size the header size can be. See
/// [`MAXIMUM_FILL_SIZE`].
pub const MAXIMUM_HEADER_SURPLUS: u32 = 0x10_0000;

/// The version byte at the start of the stored form of [`FlashSettings`].
const FORMAT_VERSION: u8 = 1;
/// Length of the stored form of [`FlashSettings`] before it is made text.
const FORMAT_LENGTH: usize = 10;

/// The four settings of the custom flash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FlashSettings {
    /// How many bytes are sent to fill the gap in the memory of the phone.
    pub fill_size: u32,
    /// The size of the header allocation that the exploit asks for.
    pub header_size: u32,
    /// Whether the image header is assumed to fall into the memory gap.
    pub assume_image_header_falls_in_gap: bool,
    /// Whether the phone is made to allocate its buffers asynchronously.
    pub allocate_async_buffers_on_phone: bool,
}

impl FlashSettings {
    /// The text that stands for these settings in the settings file, in a
    /// file with exported profiles and in the shared profile service:
    /// Base64 of a version byte, the two sizes as little-endian numbers and a
    /// byte with the two flags.
    pub fn to_text(&self) -> String {
        let mut bytes = [0u8; FORMAT_LENGTH];
        bytes[0] = FORMAT_VERSION;
        bytes[1..5].copy_from_slice(&self.fill_size.to_le_bytes());
        bytes[5..9].copy_from_slice(&self.header_size.to_le_bytes());
        if self.assume_image_header_falls_in_gap {
            bytes[9] |= 1;
        }
        if self.allocate_async_buffers_on_phone {
            bytes[9] |= 2;
        }
        base64_encode(&bytes)
    }

    /// Reads the text that [`Self::to_text`] makes.
    ///
    /// White space in the text is skipped. Bits of the flags byte that have
    /// no meaning are accepted and dropped, as the C# does it.
    pub fn from_text(text: &str) -> Result<Self> {
        let bytes = base64_decode(text).ok_or(Error::ProfileBase64)?;
        if bytes.len() != FORMAT_LENGTH || bytes[0] != FORMAT_VERSION {
            return Err(Error::ProfileFormat);
        }
        let number = |offset: usize| {
            u32::from_le_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ])
        };
        Ok(Self {
            fill_size: number(1),
            header_size: number(5),
            assume_image_header_falls_in_gap: bytes[9] & 1 != 0,
            allocate_async_buffers_on_phone: bytes[9] & 2 != 0,
        })
    }

    /// Whether the sizes are in the range that the scan of the app could
    /// have found. Settings from a file or from the shared profile service
    /// are only used when this holds.
    pub fn is_valid(&self) -> bool {
        self.fill_size <= MAXIMUM_FILL_SIZE
            && self.header_size > self.fill_size
            && self.header_size - self.fill_size <= MAXIMUM_HEADER_SURPLUS
    }
}

/// Where a flashing profile comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ProfileSource {
    /// Found by the scan on this PC, or imported from a file, and saved in
    /// the settings file.
    #[default]
    Saved,
    /// From the list that comes with the app.
    BuiltIn,
    /// From the shared profile service.
    Shared {
        /// Whether the service counts the profile as confirmed: reported as
        /// working by enough installs from enough networks.
        confirmed: bool,
        /// How many installs reported that the profile worked.
        installs: i32,
    },
}

/// The settings of the custom flash for one combination of phone firmware
/// and FFU.
///
/// The texts can be missing, as they can in the settings file. A missing
/// text is not the same as an empty one, and the file keeps the difference.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FlashProfile {
    /// The product type of the phone, like `RM-1045`. Element `Type`.
    pub phone_type: Option<String>,
    /// The platform ID that the phone reports in flash mode, like
    /// `Nokia.MSM8974.P6180.2.2`.
    pub platform_id: Option<String>,
    /// The product code of the phone. It says where a phone was sold, and it
    /// is left out when profiles are exported or shared.
    pub product_code: Option<String>,
    /// The firmware version of the phone.
    pub phone_firmware: Option<String>,
    /// The firmware version of the FFU that is used as the template.
    pub ffu_firmware: Option<String>,
    /// The settings. Element `Profile`.
    pub settings: FlashSettings,
    /// Where the profile comes from. This is not stored in a file.
    pub source: ProfileSource,
}

impl FlashProfile {
    /// Whether this is the profile for a phone and an FFU.
    ///
    /// Platform ID and firmware versions are compared without regard to
    /// case. Without `ffu_firmware` the profile for any FFU matches.
    pub fn matches(
        &self,
        platform_id: Option<&str>,
        phone_firmware: Option<&str>,
        ffu_firmware: Option<&str>,
    ) -> bool {
        eq_ignore_case_opt(self.platform_id.as_deref(), platform_id)
            && eq_ignore_case_opt(self.phone_firmware.as_deref(), phone_firmware)
            && (ffu_firmware.is_none()
                || eq_ignore_case_opt(self.ffu_firmware.as_deref(), ffu_firmware))
    }

    /// Whether the profile can be taken from a file or exported to one: it
    /// names the phone and the FFU it is for, and its settings are in range.
    pub fn is_valid(&self) -> bool {
        !is_null_or_white_space(self.platform_id.as_deref())
            && !is_null_or_white_space(self.phone_firmware.as_deref())
            && !is_null_or_white_space(self.ffu_firmware.as_deref())
            && self.settings.is_valid()
    }
}

const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = u32::from(chunk[0]) << 16
            | u32::from(chunk.get(1).copied().unwrap_or(0)) << 8
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        let digit = |shift: u32| char::from(BASE64_ALPHABET[(group >> shift & 0x3F) as usize]);
        text.push(digit(18));
        text.push(digit(12));
        text.push(if chunk.len() > 1 { digit(6) } else { '=' });
        text.push(if chunk.len() > 2 { digit(0) } else { '=' });
    }
    text
}

/// `Convert.FromBase64String` of .NET 8: space, tab and line ends are
/// skipped wherever they are, the rest must be groups of four characters,
/// and only the last group can end with one or two `=`. Bits of the last
/// group that do not make a whole byte are dropped without a check.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let characters: Vec<u8> = text
        .chars()
        .filter(|character| !matches!(character, ' ' | '\t' | '\r' | '\n'))
        .map(|character| u8::try_from(character).ok())
        .collect::<Option<_>>()?;
    if !characters.len().is_multiple_of(4) {
        return None;
    }
    let value = |character: u8| {
        BASE64_ALPHABET
            .iter()
            .position(|&digit| digit == character)
            .map(|position| position as u32)
    };
    let groups = characters.len() / 4;
    let mut bytes = Vec::with_capacity(groups * 3);
    for (index, group) in characters.as_chunks::<4>().0.iter().enumerate() {
        let padding = if index + 1 == groups {
            match (group[2], group[3]) {
                (b'=', b'=') => 2,
                (_, b'=') => 1,
                _ => 0,
            }
        } else {
            0
        };
        let mut bits = 0u32;
        for &character in &group[..4 - padding] {
            bits = bits << 6 | value(character)?;
        }
        bits <<= 6 * padding;
        bytes.push((bits >> 16) as u8);
        if padding < 2 {
            bytes.push((bits >> 8) as u8);
        }
        if padding < 1 {
            bytes.push(bits as u8);
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(fill_size: u32, header_size: u32, gap: bool, asynchronous: bool) -> FlashSettings {
        FlashSettings {
            fill_size,
            header_size,
            assume_image_header_falls_in_gap: gap,
            allocate_async_buffers_on_phone: asynchronous,
        }
    }

    #[test]
    fn settings_text_round_trip() {
        let cases = [
            (settings(0x40000, 0x60000, true, true), "AQAABAAAAAYAAw=="),
            (settings(0x60000, 0x80000, true, true), "AQAABgAAAAgAAw=="),
            (settings(0, 0, false, false), "AQAAAAAAAAAAAA=="),
            (settings(u32::MAX, u32::MAX, true, true), "Af//////////Aw=="),
            (settings(0, 1, false, false), "AQAAAAABAAAAAA=="),
            (
                settings(0x400_0000, 0x410_0000, true, false),
                "AQAAAAQAABAEAQ==",
            ),
        ];
        for (value, text) in cases {
            assert_eq!(value.to_text(), text);
            assert_eq!(FlashSettings::from_text(text).unwrap(), value);
        }
    }

    #[test]
    fn settings_text_that_is_not_taken() {
        let base64 = |text| matches!(FlashSettings::from_text(text), Err(Error::ProfileBase64));
        let format = |text| matches!(FlashSettings::from_text(text), Err(Error::ProfileFormat));
        assert!(format(""));
        assert!(format(" "));
        assert!(format("AQ=="));
        assert!(format("AQAABAAAAAYA"));
        assert!(format("AQAABAAAAAYAAwAA"));
        assert!(format("AgAABAAAAAYAAw=="));
        assert!(format(" AQAA BAAA"));
        assert!(base64("A"));
        assert!(base64("=="));
        assert!(base64("AQAABAAAAAYAAw"));
        assert!(base64("AQAABAAAAAYAAw="));
        assert!(base64("AQAABAAAAAYAAw==="));
        assert!(base64("AQAA-AAAAAYAAw=="));
        assert!(base64("AQAABAAA=AYAAw=="));
        assert!(base64("AQAABAAAAAYA=w=="));
        assert!(base64("AQAABAAAAAYAAw==AQAABAAAAAYAAw=="));
        assert!(base64("AQAABAAAAAYAAw==\0"));
        assert!(base64("AQAABAAAAAYAAw\u{e9}="));
    }

    #[test]
    fn settings_text_that_is_taken_although_it_is_not_what_is_written() {
        let expected = settings(0x40000, 0x60000, true, true);
        for text in [
            "AQAABAAAAAYAAw==\n",
            "AQAABAAAAAYAAw= =",
            "AQAABAAAAAYA/w==",
            // Bits after the last whole byte: .NET 8 drops them.
            "AQAABAAAAAYAAx==",
            "AQAABAAAAAYAA/==",
        ] {
            assert_eq!(
                FlashSettings::from_text(text).unwrap(),
                expected,
                "{text:?}"
            );
        }
        assert_eq!(
            FlashSettings::from_text("AQAABAAAAAYABA==").unwrap(),
            settings(0x40000, 0x60000, false, false)
        );
    }

    #[test]
    fn settings_validity() {
        assert!(settings(0, 1, false, false).is_valid());
        assert!(settings(0, 0x10_0000, false, false).is_valid());
        assert!(!settings(0, 0x10_0001, false, false).is_valid());
        assert!(!settings(0, 0, false, false).is_valid());
        assert!(!settings(1, 1, false, false).is_valid());
        assert!(!settings(4096, 4095, false, false).is_valid());
        assert!(settings(0x400_0000, 0x410_0000, true, true).is_valid());
        assert!(!settings(0x400_0001, 0x400_0002, true, true).is_valid());
        assert!(!settings(u32::MAX, 0, true, true).is_valid());
    }

    fn profile(platform: &str, phone: &str, ffu: &str) -> FlashProfile {
        FlashProfile {
            platform_id: Some(platform.to_owned()),
            phone_firmware: Some(phone.to_owned()),
            ffu_firmware: Some(ffu.to_owned()),
            settings: settings(0x40000, 0x60000, true, true),
            ..FlashProfile::default()
        }
    }

    #[test]
    fn profile_matching() {
        let saved = profile("Nokia.MSM8974.P6180.2.2", "02540.00019.14522.26000", "1.0");
        let phone = Some("02540.00019.14522.26000");
        assert!(saved.matches(Some("nokia.msm8974.p6180.2.2"), phone, Some("1.0")));
        assert!(saved.matches(Some("Nokia.MSM8974.P6180.2.2"), phone, None));
        assert!(!saved.matches(Some("Nokia.MSM8974.P6180.2.2"), phone, Some("")));
        assert!(!saved.matches(Some("Nokia.MSM8974.P6180.2.2"), phone, Some("1.1")));
        assert!(!saved.matches(Some("Nokia.MSM8974.P6180"), phone, None));
        assert!(!saved.matches(None, phone, None));

        // A profile without texts only matches a question without texts.
        let empty = FlashProfile::default();
        assert!(empty.matches(None, None, None));
        assert!(!empty.matches(Some(""), None, None));
    }

    #[test]
    fn profile_validity() {
        assert!(profile("P", "1", "2").is_valid());
        assert!(profile(" P ", "1", "2").is_valid());
        assert!(!profile("", "1", "2").is_valid());
        assert!(!profile("P", " \t", "2").is_valid());
        assert!(!profile("P", "1", "\u{00A0}").is_valid());
        let mut missing = profile("P", "1", "2");
        missing.ffu_firmware = None;
        assert!(!missing.is_valid());
        let mut out_of_range = profile("P", "1", "2");
        out_of_range.settings.header_size = 0;
        assert!(!out_of_range.is_valid());
        // Type and product code are not needed.
        assert!(profile("P", "1", "2").phone_type.is_none());
    }
}
