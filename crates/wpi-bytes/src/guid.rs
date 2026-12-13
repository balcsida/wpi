use std::fmt;
use std::str::FromStr;

use crate::{Error, Result, slice, slice_mut};

/// A GUID stored in the byte order used on disk by GPT and by .NET's
/// `Guid.ToByteArray`: the first three fields little-endian, the last eight
/// bytes as written.
///
/// Reading and writing are therefore plain byte copies, and only formatting
/// and parsing reorder bytes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Guid([u8; 16]);

impl Guid {
    /// The all-zero GUID, `Guid.Empty` in .NET.
    pub const EMPTY: Guid = Guid([0; 16]);

    /// Wraps 16 bytes in on-disk order.
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Guid(bytes)
    }

    /// Returns the 16 bytes in on-disk order.
    pub const fn to_bytes(self) -> [u8; 16] {
        self.0
    }

    /// Returns `true` for the all-zero GUID.
    pub fn is_empty(&self) -> bool {
        self.0 == [0; 16]
    }

    /// Builds a GUID from its four fields, as `new Guid(a, b, c, d...)` does.
    pub fn from_fields(a: u32, b: u16, c: u16, d: [u8; 8]) -> Self {
        let mut bytes = [0u8; 16];
        bytes[0..4].copy_from_slice(&a.to_le_bytes());
        bytes[4..6].copy_from_slice(&b.to_le_bytes());
        bytes[6..8].copy_from_slice(&c.to_le_bytes());
        bytes[8..16].copy_from_slice(&d);
        Guid(bytes)
    }

    /// Turns 16 random bytes into a version 4 GUID, the kind `Guid.NewGuid`
    /// returns. The caller supplies the randomness, which keeps this crate
    /// free of dependencies and makes callers testable.
    pub fn from_random_bytes(mut bytes: [u8; 16]) -> Self {
        bytes[7] = (bytes[7] & 0x0F) | 0x40;
        bytes[8] = (bytes[8] & 0x3F) | 0x80;
        Guid(bytes)
    }

    /// Reads a GUID at `offset`.
    pub fn read(buf: &[u8], offset: usize) -> Result<Self> {
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(slice(buf, offset, 16)?);
        Ok(Guid(bytes))
    }

    /// Writes the GUID at `offset`.
    pub fn write(self, buf: &mut [u8], offset: usize) -> Result<()> {
        slice_mut(buf, offset, 16)?.copy_from_slice(&self.0);
        Ok(())
    }
}

/// Formats like .NET's default `Guid.ToString()`: lowercase, hyphenated, no braces.
impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = &self.0;
        write!(
            f,
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            b[3],
            b[2],
            b[1],
            b[0],
            b[5],
            b[4],
            b[7],
            b[6],
            b[8],
            b[9],
            b[10],
            b[11],
            b[12],
            b[13],
            b[14],
            b[15]
        )
    }
}

impl fmt::Debug for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Guid({self})")
    }
}

/// Parses the forms .NET accepts for these files: 32 hex digits, optionally
/// hyphenated as 8-4-4-4-12, optionally wrapped in `{}` or `()`.
impl FromStr for Guid {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        let s = s.trim();
        let inner = s
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}'))
            .or_else(|| s.strip_prefix('(').and_then(|rest| rest.strip_suffix(')')))
            .unwrap_or(s);

        let digits: String = if inner.len() == 36 {
            let bytes = inner.as_bytes();
            if [8, 13, 18, 23].iter().any(|&i| bytes[i] != b'-') {
                return Err(Error::InvalidGuid);
            }
            inner.chars().filter(|&c| c != '-').collect()
        } else {
            inner.to_owned()
        };

        if digits.len() != 32 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::InvalidGuid);
        }
        let raw = crate::hex::decode(&digits).map_err(|_| Error::InvalidGuid)?;

        // `raw` is in display order. Swap the first three fields into on-disk order.
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&raw);
        bytes[0..4].reverse();
        bytes[4..6].reverse();
        bytes[6..8].reverse();
        Ok(Guid(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The EFI System Partition type GUID and its on-disk bytes.
    const ESP_TEXT: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
    const ESP_BYTES: [u8; 16] = [
        0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9,
        0x3B,
    ];

    #[test]
    fn formats_like_dotnet() {
        assert_eq!(Guid::from_bytes(ESP_BYTES).to_string(), ESP_TEXT);
        assert_eq!(
            Guid::EMPTY.to_string(),
            "00000000-0000-0000-0000-000000000000"
        );
        assert_eq!(
            Guid::from_bytes([0x74; 16]).to_string(),
            "74747474-7474-7474-7474-747474747474"
        );
    }

    #[test]
    fn parses_accepted_forms() {
        let expected = Guid::from_bytes(ESP_BYTES);
        assert_eq!(ESP_TEXT.parse::<Guid>().unwrap(), expected);
        assert_eq!(ESP_TEXT.to_uppercase().parse::<Guid>().unwrap(), expected);
        assert_eq!(format!("{{{ESP_TEXT}}}").parse::<Guid>().unwrap(), expected);
        assert_eq!(format!("({ESP_TEXT})").parse::<Guid>().unwrap(), expected);
        assert_eq!(
            "c12a7328f81f11d2ba4b00a0c93ec93b".parse::<Guid>().unwrap(),
            expected
        );
    }

    #[test]
    fn rejects_malformed_text() {
        for bad in [
            "",
            "c12a7328-f81f-11d2-ba4b-00a0c93ec93",
            "c12a7328f81f-11d2-ba4b-00a0c93ec93b0",
            "g12a7328-f81f-11d2-ba4b-00a0c93ec93b",
            "{c12a7328-f81f-11d2-ba4b-00a0c93ec93b",
            "c12a7328-f81f-11d2-ba4b-00a0c93ec93b-",
        ] {
            assert_eq!(bad.parse::<Guid>(), Err(Error::InvalidGuid), "{bad:?}");
        }
    }

    #[test]
    fn from_fields_matches_dotnet_constructor() {
        // new Guid(0x540b947e, 0x8b40, 0x45bc, 0xa8, 0xa2, 0x6a, 0x0b, 0x89, 0x4c, 0xbd, 0xa2)
        let guid = Guid::from_fields(
            0x540b_947e,
            0x8b40,
            0x45bc,
            [0xa8, 0xa2, 0x6a, 0x0b, 0x89, 0x4c, 0xbd, 0xa2],
        );
        assert_eq!(guid.to_string(), "540b947e-8b40-45bc-a8a2-6a0b894cbda2");
    }

    #[test]
    fn reads_and_writes_at_an_offset() {
        let mut buf = [0u8; 20];
        Guid::from_bytes(ESP_BYTES).write(&mut buf, 2).unwrap();
        assert_eq!(&buf[2..18], &ESP_BYTES);
        assert_eq!(Guid::read(&buf, 2).unwrap().to_string(), ESP_TEXT);
        assert!(Guid::read(&buf, 5).is_err());
        assert!(Guid::EMPTY.write(&mut buf, 5).is_err());
    }

    #[test]
    fn random_bytes_become_version_4() {
        let text = Guid::from_random_bytes([0xFF; 16]).to_string();
        assert_eq!(text, "ffffffff-ffff-4fff-bfff-ffffffffffff");
        assert!(!Guid::from_random_bytes([0; 16]).is_empty());
        assert!(Guid::EMPTY.is_empty());
    }
}
