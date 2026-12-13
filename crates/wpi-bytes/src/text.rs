//! Fixed-width ASCII and UTF-16LE strings inside binary structures.
//!
//! These follow the .NET encoders the C# code used, so that names read from
//! and written to images come out byte-identical.

use crate::{Result, slice, slice_mut};

/// Encodes text the way .NET's `Encoding.ASCII.GetBytes` does: every UTF-16
/// code unit above 0x7F becomes `?`.
pub fn ascii_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .map(|unit| if unit < 0x80 { unit as u8 } else { b'?' })
        .collect()
}

/// Encodes text as UTF-16LE without a terminator.
pub fn utf16le_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// Reads `len` bytes as ASCII. Bytes above 0x7F become `?`, as in .NET.
/// Embedded NUL bytes are kept; callers trim them.
pub fn read_ascii(buf: &[u8], offset: usize, len: usize) -> Result<String> {
    Ok(slice(buf, offset, len)?
        .iter()
        .map(|&b| if b < 0x80 { b as char } else { '?' })
        .collect())
}

/// Reads `byte_len` bytes as UTF-16LE. Unpaired surrogates and a trailing odd
/// byte become U+FFFD, as in .NET. Embedded NULs are kept; callers trim them.
pub fn read_utf16le(buf: &[u8], offset: usize, byte_len: usize) -> Result<String> {
    let bytes = slice(buf, offset, byte_len)?;
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let mut text = String::from_utf16_lossy(&units);
    if byte_len % 2 == 1 {
        text.push(char::REPLACEMENT_CHARACTER);
    }
    Ok(text)
}

fn write_encoded(
    buf: &mut [u8],
    offset: usize,
    encoded: &[u8],
    max_len: Option<usize>,
) -> Result<()> {
    let write_len = match max_len {
        Some(max) => {
            slice_mut(buf, offset, max)?.fill(0);
            encoded.len().min(max)
        }
        None => encoded.len(),
    };
    slice_mut(buf, offset, write_len)?.copy_from_slice(&encoded[..write_len]);
    Ok(())
}

/// Writes text as ASCII at `offset`.
///
/// With `max_len`, the field of `max_len` bytes is zeroed first and the text
/// is cut to fit. Without it the whole text is written and nothing is cleared.
pub fn write_ascii(
    buf: &mut [u8],
    offset: usize,
    text: &str,
    max_len: Option<usize>,
) -> Result<()> {
    write_encoded(buf, offset, &ascii_bytes(text), max_len)
}

/// Writes text as UTF-16LE at `offset`.
///
/// With `max_len` (in bytes), the field is zeroed first and the text is cut to
/// fit. Without it the whole text is written and nothing is cleared.
pub fn write_utf16le(
    buf: &mut [u8],
    offset: usize,
    text: &str,
    max_len: Option<usize>,
) -> Result<()> {
    write_encoded(buf, offset, &utf16le_bytes(text), max_len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_round_trip_keeps_nuls() {
        let buf = *b"SWVERSION=1\0\0\xFF";
        assert_eq!(read_ascii(&buf, 0, 9).unwrap(), "SWVERSION");
        assert_eq!(read_ascii(&buf, 10, 4).unwrap(), "1\0\0?");
        assert!(read_ascii(&buf, 10, 5).is_err());
    }

    #[test]
    fn ascii_encoding_replaces_non_ascii() {
        assert_eq!(ascii_bytes("aé\u{1F600}b"), b"a???b");
    }

    #[test]
    fn utf16_round_trip() {
        let mut buf = [0xEEu8; 16];
        write_utf16le(&mut buf, 2, "EFI", Some(10)).unwrap();
        assert_eq!(
            buf,
            [
                0xEE, 0xEE, b'E', 0, b'F', 0, b'I', 0, 0, 0, 0, 0, 0xEE, 0xEE, 0xEE, 0xEE
            ]
        );
        assert_eq!(read_utf16le(&buf, 2, 6).unwrap(), "EFI");
        assert_eq!(read_utf16le(&buf, 2, 10).unwrap(), "EFI\0\0");
    }

    #[test]
    fn utf16_lossy_decoding() {
        // An unpaired high surrogate followed by 'A', then one stray byte.
        let buf = [0x00, 0xD8, b'A', 0x00, 0x7F];
        assert_eq!(read_utf16le(&buf, 0, 5).unwrap(), "\u{FFFD}A\u{FFFD}");
    }

    #[test]
    fn write_with_max_clears_and_truncates() {
        let mut buf = [0xEEu8; 8];
        write_ascii(&mut buf, 1, "ABCDEFGH", Some(4)).unwrap();
        assert_eq!(buf, [0xEE, b'A', b'B', b'C', b'D', 0xEE, 0xEE, 0xEE]);

        write_ascii(&mut buf, 1, "Z", Some(4)).unwrap();
        assert_eq!(buf, [0xEE, b'Z', 0, 0, 0, 0xEE, 0xEE, 0xEE]);
    }

    #[test]
    fn write_without_max_does_not_clear() {
        let mut buf = [0xEEu8; 6];
        write_ascii(&mut buf, 0, "AB", None).unwrap();
        assert_eq!(buf, [b'A', b'B', 0xEE, 0xEE, 0xEE, 0xEE]);
        assert!(write_ascii(&mut buf, 5, "AB", None).is_err());
        assert!(write_ascii(&mut buf, 4, "A", Some(3)).is_err());
    }
}
