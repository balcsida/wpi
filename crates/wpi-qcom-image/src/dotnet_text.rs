//! What the Intel HEX reader needs of .NET: the text decoding of
//! `File.ReadAllLines` and the lenient hex conversion of `Converter.cs`.
//!
//! The C# code works on .NET strings, so on UTF-16 code units. A character
//! that is not a hex digit is not rejected there, it becomes a byte with an
//! unintended value. To give the same bytes for such input, the lines are
//! kept as UTF-16 code units here as well.

const CR: u16 = 0x0D;
const LF: u16 = 0x0A;
const REPLACEMENT: u16 = 0xFFFD;

/// Splits the content of a file into lines as `File.ReadAllLines(path)` does.
///
/// The text is UTF-8, unless it starts with the byte order mark of UTF-16 or
/// UTF-32. A byte order mark is left out. Invalid sequences become U+FFFD.
/// Lines end at `\r`, `\n` or `\r\n`, and the terminators are left out.
pub(crate) fn read_all_lines(file: &[u8]) -> Vec<Vec<u16>> {
    split_lines(&decode(file))
}

/// Port of `Converter.ConvertStringToHex`.
///
/// Returns `None` for an odd number of characters, where the C# code throws.
/// Every other input gives bytes, also when it holds characters that are not
/// hex digits.
pub(crate) fn convert_string_to_hex(text: &[u16]) -> Option<Vec<u8>> {
    if text.len() % 2 == 1 {
        return None;
    }
    let (pairs, _) = text.as_chunks::<2>();
    Some(
        pairs
            .iter()
            .map(|&[high, low]| {
                let value = (hex_val(high) << 4) + hex_val(low);
                // The `(byte)` cast of the C# code keeps the low eight bits.
                (value & 0xFF) as u8
            })
            .collect(),
    )
}

/// Port of `Converter.GetHexVal`, which does not check its argument.
fn hex_val(unit: u16) -> i32 {
    let value = i32::from(unit);
    value
        - if value < 58 {
            48
        } else if value < 97 {
            55
        } else {
            87
        }
}

/// Picks the encoding as `StreamReader` does when it is created for UTF-8
/// with detection of byte order marks, and decodes to UTF-16 code units.
fn decode(file: &[u8]) -> Vec<u16> {
    if let Some(text) = file.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        decode_utf8(text)
    } else if let Some(text) = file.strip_prefix(&[0xFE, 0xFF]) {
        decode_utf16(text, u16::from_be_bytes)
    } else if let Some(text) = file.strip_prefix(&[0xFF, 0xFE]) {
        match text.strip_prefix(&[0x00, 0x00]) {
            Some(text) => decode_utf32(text, u32::from_le_bytes),
            None => decode_utf16(text, u16::from_le_bytes),
        }
    } else if let Some(text) = file.strip_prefix(&[0x00, 0x00, 0xFE, 0xFF]) {
        decode_utf32(text, u32::from_be_bytes)
    } else {
        decode_utf8(file)
    }
}

fn decode_utf8(text: &[u8]) -> Vec<u16> {
    String::from_utf8_lossy(text).encode_utf16().collect()
}

fn push_char(units: &mut Vec<u16>, character: char) {
    let mut buffer = [0u16; 2];
    units.extend_from_slice(character.encode_utf16(&mut buffer));
}

fn decode_utf16(text: &[u8], to_unit: fn([u8; 2]) -> u16) -> Vec<u16> {
    let (pairs, odd_byte) = text.as_chunks::<2>();

    let mut units = Vec::with_capacity(text.len() / 2 + 1);
    for decoded in char::decode_utf16(pairs.iter().map(|&pair| to_unit(pair))) {
        match decoded {
            Ok(character) => push_char(&mut units, character),
            // An unpaired surrogate.
            Err(_) => units.push(REPLACEMENT),
        }
    }
    if !odd_byte.is_empty() {
        units.push(REPLACEMENT);
    }
    units
}

fn decode_utf32(text: &[u8], to_scalar: fn([u8; 4]) -> u32) -> Vec<u16> {
    let (quads, partial_character) = text.as_chunks::<4>();

    let mut units = Vec::with_capacity(text.len() / 4 + 1);
    for &quad in quads {
        match char::from_u32(to_scalar(quad)) {
            Some(character) => push_char(&mut units, character),
            // A surrogate, or a value above U+10FFFF.
            None => units.push(REPLACEMENT),
        }
    }
    if !partial_character.is_empty() {
        units.push(REPLACEMENT);
    }
    units
}

/// Splits text into lines as `StreamReader.ReadLine` does.
fn split_lines(text: &[u16]) -> Vec<Vec<u16>> {
    let mut lines = Vec::new();
    let mut line = Vec::new();
    let mut units = text.iter().copied().peekable();

    while let Some(unit) = units.next() {
        match unit {
            CR => {
                // "\r\n" is one terminator.
                units.next_if_eq(&LF);
                lines.push(std::mem::take(&mut line));
            }
            LF => lines.push(std::mem::take(&mut line)),
            _ => line.push(unit),
        }
    }
    // Text after the last terminator is a line. Nothing after it is not.
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn lines(file: &[u8]) -> Vec<String> {
        read_all_lines(file)
            .iter()
            .map(|line| String::from_utf16(line).unwrap())
            .collect()
    }

    #[test]
    fn splits_lines_like_read_line() {
        assert_eq!(lines(b""), Vec::<String>::new());
        assert_eq!(lines(b"a"), ["a"]);
        assert_eq!(lines(b"a\n"), ["a"]);
        assert_eq!(lines(b"a\r\nb\rc\nd"), ["a", "b", "c", "d"]);
        assert_eq!(lines(b"a\n\nb\n"), ["a", "", "b"]);
        assert_eq!(lines(b"\n"), [""]);
        assert_eq!(lines(b"\r\r\n\n"), ["", "", ""]);
        assert_eq!(lines(b"a\n\rb"), ["a", "", "b"]);
    }

    #[test]
    fn utf8_is_the_default_and_its_byte_order_mark_is_skipped() {
        assert_eq!(lines(b"\xEF\xBB\xBF:00\n"), [":00"]);
        assert_eq!(lines("é\u{1F600}".as_bytes()), ["é\u{1F600}"]);
        // A byte order mark that is not at the start is text.
        assert_eq!(lines(b"a\xEF\xBB\xBF"), ["a\u{FEFF}"]);
        // After the UTF-8 mark nothing else is detected.
        assert_eq!(lines(b"\xEF\xBB\xBF\xFF\xFEa"), ["\u{FFFD}\u{FFFD}a"]);
    }

    #[test]
    fn invalid_utf8_becomes_replacement_characters() {
        assert_eq!(lines(b"a\xFFb"), ["a\u{FFFD}b"]);
        // A cut-off sequence is one replacement character.
        assert_eq!(lines(b"a\xE2\x82"), ["a\u{FFFD}"]);
        assert_eq!(lines(b"\xE2\x82z"), ["\u{FFFD}z"]);
        // An encoded surrogate is three.
        assert_eq!(lines(b"\xED\xA0\x80"), ["\u{FFFD}\u{FFFD}\u{FFFD}"]);
        assert_eq!(lines(b"\xC0\x80"), ["\u{FFFD}\u{FFFD}"]);
        assert_eq!(lines(b"\xEF\xBB"), ["\u{FFFD}"]);
    }

    #[test]
    fn utf16_is_detected_by_its_byte_order_mark() {
        assert_eq!(lines(b"\xFF\xFE:\x000\x00\r\x00\n\x00A\x00"), [":0", "A"]);
        assert_eq!(lines(b"\xFE\xFF\x00:\x000\x00\n\x00A"), [":0", "A"]);
        assert_eq!(lines(b"\xFF\xFE"), Vec::<String>::new());
        // An unpaired surrogate and an odd last byte.
        assert_eq!(lines(b"\xFF\xFE\x00\xD8A\x00B"), ["\u{FFFD}A\u{FFFD}"]);
        // A surrogate pair stays.
        assert_eq!(
            read_all_lines(b"\xFF\xFE\x3D\xD8\x00\xDE"),
            [utf16("\u{1F600}")]
        );
    }

    #[test]
    fn utf32_is_detected_by_its_byte_order_mark() {
        assert_eq!(
            lines(b"\xFF\xFE\x00\x00:\x00\x00\x00\x00\xF6\x01\x00"),
            [":\u{1F600}"]
        );
        assert_eq!(
            lines(b"\x00\x00\xFE\xFF\x00\x00\x00:\x00\x00\x00\n\x00\x00\x00A"),
            [":", "A"]
        );
        // A value that is not a character and a cut-off last character.
        assert_eq!(
            lines(b"\xFF\xFE\x00\x00\x00\xD8\x00\x00\x00\x00\x11\x00A\x00"),
            ["\u{FFFD}\u{FFFD}\u{FFFD}"]
        );
        // Three bytes are not enough for the UTF-32 mark.
        assert_eq!(lines(b"\xFF\xFE\x00"), ["\u{FFFD}"]);
    }

    #[test]
    fn hex_conversion_accepts_either_case() {
        assert_eq!(convert_string_to_hex(&utf16("")).unwrap(), []);
        assert_eq!(
            convert_string_to_hex(&utf16("00aB7f")).unwrap(),
            [0x00, 0xAB, 0x7F]
        );
        assert_eq!(convert_string_to_hex(&utf16("ABC")), None);
    }

    #[test]
    fn hex_conversion_does_not_reject_other_characters() {
        // 'G' counts as 16 and 'g' as 16, so the high digit overflows the byte.
        assert_eq!(convert_string_to_hex(&utf16("G1g2")).unwrap(), [0x01, 0x02]);
        // ' ' is 32 - 48 = -16, ':' is 58 - 55 = 3, '`' is 96 - 55 = 41.
        assert_eq!(
            convert_string_to_hex(&utf16(" 5:0`1")).unwrap(),
            [0x05, 0x30, 0x91]
        );
        // U+FFFD is 65533 - 87 = 65446, of which the low four bits are 6.
        assert_eq!(
            convert_string_to_hex(&[REPLACEMENT, u16::from(b'1')]).unwrap(),
            [0x61]
        );
        assert_eq!(
            convert_string_to_hex(&[u16::from(b'1'), REPLACEMENT]).unwrap(),
            [0xB6]
        );
    }
}
