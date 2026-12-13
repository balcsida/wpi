//! Base64, as far as the log files of the phone need it.

fn sextet(character: u8) -> Option<u32> {
    match character {
        b'A'..=b'Z' => Some(u32::from(character - b'A')),
        b'a'..=b'z' => Some(u32::from(character - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(character - b'0') + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Decodes base64 the way .NET's `Convert.FromBase64String` does: white space
/// is skipped, the padding has to be there, and anything else is refused.
pub(crate) fn decode(text: &str) -> Option<Vec<u8>> {
    let characters: Vec<u8> = text
        .bytes()
        .filter(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        .collect();
    let (groups, rest) = characters.as_chunks::<4>();
    if !rest.is_empty() {
        return None;
    }

    let mut out = Vec::with_capacity(groups.len() * 3);
    for (index, group) in groups.iter().enumerate() {
        let padding = group.iter().rev().take_while(|byte| **byte == b'=').count();
        // Padding only ends the last group, and at most two characters of it.
        if padding > 2 || (padding > 0 && index + 1 != groups.len()) {
            return None;
        }
        let mut bits = 0u32;
        for character in &group[..4 - padding] {
            bits = (bits << 6) | sextet(*character)?;
        }
        bits <<= 6 * padding;
        let bytes = bits.to_be_bytes();
        out.extend_from_slice(&bytes[1..4 - padding]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn decodes_with_and_without_padding() {
        assert_eq!(decode("").unwrap(), b"");
        assert_eq!(decode("TG9n").unwrap(), b"Log");
        assert_eq!(decode("TG9nIQ==").unwrap(), b"Log!");
        assert_eq!(decode("TG9nISE=").unwrap(), b"Log!!");
        assert_eq!(decode("AAECA/7/").unwrap(), [0, 1, 2, 3, 0xFE, 0xFF]);
        assert_eq!(decode("+/+/").unwrap(), [0xFB, 0xFF, 0xBF]);
    }

    #[test]
    fn white_space_is_skipped() {
        assert_eq!(decode(" TG9n\r\nIQ==\t").unwrap(), b"Log!");
    }

    #[test]
    fn anything_else_is_refused() {
        for text in [
            "TG9",
            "TG9nIQ",
            "TG=n",
            "=G9n",
            "TG9nIQ==TG9n",
            "T===",
            "TG9-",
            "TG9n\0",
            "TG9\u{e9}",
        ] {
            assert!(decode(text).is_none(), "{text:?}");
        }
    }
}
