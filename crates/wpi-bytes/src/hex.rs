//! Hex encoding and decoding, replacing `Converter.cs`.

use crate::{Error, Result};

const UPPER: &[u8; 16] = b"0123456789ABCDEF";

/// Encodes bytes as uppercase hex with `separator` between bytes, as
/// `Converter.ConvertHexToString` does.
pub fn encode_upper(bytes: &[u8], separator: &str) -> String {
    let mut out = String::with_capacity(bytes.len() * (2 + separator.len()));
    for (i, &b) in bytes.iter().enumerate() {
        if i != 0 {
            out.push_str(separator);
        }
        out.push(UPPER[usize::from(b >> 4)] as char);
        out.push(UPPER[usize::from(b & 0x0F)] as char);
    }
    out
}

fn digit(c: u8) -> Result<u8> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        b'A'..=b'F' => Ok(c - b'A' + 10),
        _ => Err(Error::InvalidHex),
    }
}

/// Decodes a hex string without separators, in either case.
///
/// `Converter.ConvertStringToHex` turns an invalid character into a wrong
/// byte without complaint. This returns [`Error::InvalidHex`] instead, so a
/// damaged patch definition is reported and not applied.
pub fn decode(text: &str) -> Result<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(Error::InvalidHex);
    }
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Ok((digit(pair[0])? << 4) | digit(pair[1])?))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_uppercase_with_separator() {
        assert_eq!(encode_upper(&[], " "), "");
        assert_eq!(encode_upper(&[0x00, 0xAB, 0x7F], ""), "00AB7F");
        assert_eq!(encode_upper(&[0x00, 0xAB, 0x7F], " "), "00 AB 7F");
    }

    #[test]
    fn decodes_either_case() {
        assert_eq!(decode("").unwrap(), Vec::<u8>::new());
        assert_eq!(decode("00ab7F").unwrap(), [0x00, 0xAB, 0x7F]);
    }

    #[test]
    fn rejects_bad_input() {
        assert_eq!(decode("ABC"), Err(Error::InvalidHex));
        assert_eq!(decode("ZZ"), Err(Error::InvalidHex));
        assert_eq!(decode("0 "), Err(Error::InvalidHex));
    }
}
