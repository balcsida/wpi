//! Byte-pattern search with an optional wildcard mask.
//!
//! The mask follows `ByteOperations.FindPattern`: a zero mask byte means the
//! position must match, any other value makes it a wildcard. A position past
//! the end of the mask must match.

use std::io::{self, Read};

use crate::text::{ascii_bytes, utf16le_bytes};

fn matches(window: &[u8], pattern: &[u8], mask: Option<&[u8]>) -> bool {
    window
        .iter()
        .zip(pattern)
        .enumerate()
        .all(|(i, (a, b))| a == b || mask.is_some_and(|m| m.get(i).is_some_and(|&wild| wild != 0)))
}

/// Finds the first occurrence of `pattern` in `source`.
pub fn find_pattern(source: &[u8], pattern: &[u8], mask: Option<&[u8]>) -> Option<usize> {
    find_pattern_in(source, 0, None, pattern, mask)
}

/// Finds the first occurrence of `pattern` that lies entirely inside
/// `source[offset..offset + size]`, or inside `source[offset..]` when `size`
/// is `None`. The returned position is relative to the start of `source`.
pub fn find_pattern_in(
    source: &[u8],
    offset: usize,
    size: Option<usize>,
    pattern: &[u8],
    mask: Option<&[u8]>,
) -> Option<usize> {
    let end = match size {
        Some(size) => source.len().min(offset.checked_add(size)?),
        None => source.len(),
    };
    let last_start = end.checked_sub(pattern.len())?;
    (offset..=last_start).find(|&pos| matches(&source[pos..pos + pattern.len()], pattern, mask))
}

/// Finds ASCII text.
pub fn find_ascii(source: &[u8], text: &str) -> Option<usize> {
    find_pattern(source, &ascii_bytes(text), None)
}

/// Finds UTF-16LE text.
pub fn find_utf16le(source: &[u8], text: &str) -> Option<usize> {
    find_pattern(source, &utf16le_bytes(text), None)
}

/// Finds a little-endian `u32`.
pub fn find_u32(source: &[u8], value: u32) -> Option<usize> {
    find_pattern(source, &value.to_le_bytes(), None)
}

/// Searches a stream for `pattern` without loading it into memory.
///
/// Returns the position of the first match and the bytes that matched, which
/// differ from `pattern` at wildcard positions. Replaces
/// `ByteOperations.FindPatternInFile`.
pub fn find_pattern_in_reader<R: Read>(
    mut reader: R,
    pattern: &[u8],
    mask: Option<&[u8]>,
) -> io::Result<Option<(u64, Vec<u8>)>> {
    const CHUNK: usize = 0x10000;

    if pattern.is_empty() {
        return Ok(Some((0, Vec::new())));
    }

    let keep = pattern.len() - 1;
    let mut buf = vec![0u8; CHUNK + keep];
    let mut filled = 0usize;
    let mut buf_pos = 0u64;

    loop {
        let mut at_end = false;
        while filled < buf.len() {
            match reader.read(&mut buf[filled..]) {
                Ok(0) => {
                    at_end = true;
                    break;
                }
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }

        if let Some(pos) = find_pattern(&buf[..filled], pattern, mask) {
            let matched = buf[pos..pos + pattern.len()].to_vec();
            return Ok(Some((buf_pos + pos as u64, matched)));
        }
        if at_end {
            return Ok(None);
        }

        // Keep the tail that could still be the start of a match.
        let drop = filled - keep;
        buf.copy_within(drop..filled, 0);
        buf_pos += drop as u64;
        filled = keep;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_exact_patterns() {
        let data = b"..EFI PART....EFI PART";
        assert_eq!(find_pattern(data, b"EFI PART", None), Some(2));
        assert_eq!(find_ascii(data, "EFI PART"), Some(2));
        assert_eq!(find_pattern(data, b"_FVH", None), None);
        assert_eq!(find_pattern(b"abc", b"abcd", None), None);
        assert_eq!(find_pattern(b"abc", b"", None), Some(0));
    }

    #[test]
    fn mask_zero_must_match_and_nonzero_is_wildcard() {
        // The SBL2 pattern: MOVW/MOVT with three unknown leading bytes.
        let data = [0x00, 0x11, 0x22, 0x33, 0xE3, 0x01, 0x0E, 0x42, 0xE3];
        let pattern = [0xFF, 0xFF, 0xFF, 0xE3, 0x01, 0x0E, 0x42, 0xE3];
        let mask = [0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00];
        assert_eq!(find_pattern(&data, &pattern, Some(&mask)), Some(1));
        assert_eq!(find_pattern(&data, &pattern, None), None);

        // Any non-zero mask byte is a wildcard, and a short mask means "must match".
        assert_eq!(find_pattern(&data, &pattern, Some(&[1, 2, 3])), Some(1));
        assert_eq!(find_pattern(&data, &pattern, Some(&[1, 2])), None);
    }

    #[test]
    fn region_limits_where_a_match_may_lie() {
        let data = b"AB..AB..AB";
        assert_eq!(find_pattern_in(data, 1, None, b"AB", None), Some(4));
        assert_eq!(find_pattern_in(data, 5, Some(4), b"AB", None), None);
        assert_eq!(find_pattern_in(data, 5, Some(5), b"AB", None), Some(8));
        assert_eq!(find_pattern_in(data, 8, Some(100), b"AB", None), Some(8));
        assert_eq!(find_pattern_in(data, 9, None, b"AB", None), None);
        assert_eq!(find_pattern_in(data, 100, None, b"AB", None), None);
        assert_eq!(find_pattern_in(data, 0, Some(1), b"AB", None), None);
    }

    #[test]
    fn finds_encoded_values() {
        let mut data = vec![0u8; 16];
        data[3..7].copy_from_slice(&0xC000_0022u32.to_le_bytes());
        data[8..12].copy_from_slice(&[b'O', 0, b'K', 0]);
        assert_eq!(find_u32(&data, 0xC000_0022), Some(3));
        assert_eq!(find_utf16le(&data, "OK"), Some(8));
    }

    /// A reader that returns at most `step` bytes per call.
    struct Trickle<'a> {
        data: &'a [u8],
        step: usize,
    }

    impl Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.step.min(buf.len()).min(self.data.len());
            buf[..n].copy_from_slice(&self.data[..n]);
            self.data = &self.data[n..];
            Ok(n)
        }
    }

    #[test]
    fn stream_search_finds_matches_across_chunk_boundaries() {
        let pattern = [0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x42];
        let mask = [0, 0, 0, 0, 0xFF, 0];
        for position in [0usize, 5, 0x10000 - 3, 0x10000, 0x10005, 0x2FFFD, 0x30000] {
            let mut data = vec![0x11u8; 0x30000 + pattern.len()];
            data[position..position + pattern.len()]
                .copy_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF, 0x77, 0x42]);

            for step in [1usize << 20, 4099] {
                let found =
                    find_pattern_in_reader(Trickle { data: &data, step }, &pattern, Some(&mask))
                        .unwrap();
                assert_eq!(
                    found,
                    Some((position as u64, vec![0xDE, 0xAD, 0xBE, 0xEF, 0x77, 0x42])),
                    "position {position:#x}, step {step}"
                );
            }
        }
    }

    #[test]
    fn stream_search_reports_no_match() {
        let data = vec![0x11u8; 0x20001];
        assert_eq!(
            find_pattern_in_reader(&data[..], &[0x11, 0x22], None).unwrap(),
            None
        );
        assert_eq!(
            find_pattern_in_reader(&data[..2], &[1, 2, 3], None).unwrap(),
            None
        );
        assert_eq!(
            find_pattern_in_reader(&data[..], &[], None).unwrap(),
            Some((0, Vec::new()))
        );
    }
}
