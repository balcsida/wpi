//! Key and value names: how they are stored, compared and hashed.

use std::cmp::Ordering;

/// The upper case mapping of the Windows kernel for UTF-16 code units, as
/// runs of `(first, last, step, delta)`: every `step`-th unit from `first` to
/// `last` maps to itself plus `delta`.
///
/// The registry sorts and hashes key names with this table and no other. It
/// is older than the Unicode tables of today and maps fewer letters, so the
/// case mapping of the standard library cannot stand in for it. Generated
/// from `RtlUpcaseUnicodeChar` of Windows 11 (build 26300).
#[rustfmt::skip]
const UPCASE: [(u16, u16, u16, i32); 134] = [
    (0x0061, 0x007A, 1, -32), (0x00E0, 0x00F6, 1, -32), (0x00F8, 0x00FE, 1, -32),
    (0x00FF, 0x00FF, 1, 121), (0x0101, 0x012F, 2, -1), (0x0133, 0x0137, 2, -1),
    (0x013A, 0x0148, 2, -1), (0x014B, 0x0177, 2, -1), (0x017A, 0x017E, 2, -1),
    (0x0180, 0x0180, 1, 195), (0x0183, 0x0185, 2, -1), (0x0188, 0x0188, 1, -1),
    (0x018C, 0x018C, 1, -1), (0x0192, 0x0192, 1, -1), (0x0195, 0x0195, 1, 97),
    (0x0199, 0x0199, 1, -1), (0x019A, 0x019A, 1, 163), (0x019E, 0x019E, 1, 130),
    (0x01A1, 0x01A5, 2, -1), (0x01A8, 0x01A8, 1, -1), (0x01AD, 0x01AD, 1, -1),
    (0x01B0, 0x01B0, 1, -1), (0x01B4, 0x01B6, 2, -1), (0x01B9, 0x01B9, 1, -1),
    (0x01BD, 0x01BD, 1, -1), (0x01BF, 0x01BF, 1, 56), (0x01C6, 0x01C6, 1, -2),
    (0x01C9, 0x01C9, 1, -2), (0x01CC, 0x01CC, 1, -2), (0x01CE, 0x01DC, 2, -1),
    (0x01DD, 0x01DD, 1, -79), (0x01DF, 0x01EF, 2, -1), (0x01F3, 0x01F3, 1, -2),
    (0x01F5, 0x01F5, 1, -1), (0x01F9, 0x021F, 2, -1), (0x0223, 0x0233, 2, -1),
    (0x023C, 0x023C, 1, -1), (0x0242, 0x0242, 1, -1), (0x0247, 0x024F, 2, -1),
    (0x0250, 0x0250, 1, 10783), (0x0251, 0x0251, 1, 10780), (0x0253, 0x0253, 1, -210),
    (0x0254, 0x0254, 1, -206), (0x0256, 0x0257, 1, -205), (0x0259, 0x0259, 1, -202),
    (0x025B, 0x025B, 1, -203), (0x0260, 0x0260, 1, -205), (0x0263, 0x0263, 1, -207),
    (0x0268, 0x0268, 1, -209), (0x0269, 0x0269, 1, -211), (0x026B, 0x026B, 1, 10743),
    (0x026F, 0x026F, 1, -211), (0x0271, 0x0271, 1, 10749), (0x0272, 0x0272, 1, -213),
    (0x0275, 0x0275, 1, -214), (0x027D, 0x027D, 1, 10727), (0x0280, 0x0280, 1, -218),
    (0x0283, 0x0283, 1, -218), (0x0288, 0x0288, 1, -218), (0x0289, 0x0289, 1, -69),
    (0x028A, 0x028B, 1, -217), (0x028C, 0x028C, 1, -71), (0x0292, 0x0292, 1, -219),
    (0x0371, 0x0373, 2, -1), (0x0377, 0x0377, 1, -1), (0x037B, 0x037D, 1, 130),
    (0x03AC, 0x03AC, 1, -38), (0x03AD, 0x03AF, 1, -37), (0x03B1, 0x03C1, 1, -32),
    (0x03C3, 0x03CB, 1, -32), (0x03CC, 0x03CC, 1, -64), (0x03CD, 0x03CE, 1, -63),
    (0x03D7, 0x03D7, 1, -8), (0x03D9, 0x03EF, 2, -1), (0x03F2, 0x03F2, 1, 7),
    (0x03F8, 0x03F8, 1, -1), (0x03FB, 0x03FB, 1, -1), (0x0430, 0x044F, 1, -32),
    (0x0450, 0x045F, 1, -80), (0x0461, 0x0481, 2, -1), (0x048B, 0x04BF, 2, -1),
    (0x04C2, 0x04CE, 2, -1), (0x04CF, 0x04CF, 1, -15), (0x04D1, 0x0523, 2, -1),
    (0x0561, 0x0586, 1, -48), (0x1D79, 0x1D79, 1, 35332), (0x1D7D, 0x1D7D, 1, 3814),
    (0x1E01, 0x1E95, 2, -1), (0x1EA1, 0x1EFF, 2, -1), (0x1F00, 0x1F07, 1, 8),
    (0x1F10, 0x1F15, 1, 8), (0x1F20, 0x1F27, 1, 8), (0x1F30, 0x1F37, 1, 8),
    (0x1F40, 0x1F45, 1, 8), (0x1F51, 0x1F57, 2, 8), (0x1F60, 0x1F67, 1, 8),
    (0x1F70, 0x1F71, 1, 74), (0x1F72, 0x1F75, 1, 86), (0x1F76, 0x1F77, 1, 100),
    (0x1F78, 0x1F79, 1, 128), (0x1F7A, 0x1F7B, 1, 112), (0x1F7C, 0x1F7D, 1, 126),
    (0x1F80, 0x1F87, 1, 8), (0x1F90, 0x1F97, 1, 8), (0x1FA0, 0x1FA7, 1, 8),
    (0x1FB0, 0x1FB1, 1, 8), (0x1FB3, 0x1FB3, 1, 9), (0x1FC3, 0x1FC3, 1, 9),
    (0x1FD0, 0x1FD1, 1, 8), (0x1FE0, 0x1FE1, 1, 8), (0x1FE5, 0x1FE5, 1, 7),
    (0x1FF3, 0x1FF3, 1, 9), (0x214E, 0x214E, 1, -28), (0x2170, 0x217F, 1, -16),
    (0x2184, 0x2184, 1, -1), (0x24D0, 0x24E9, 1, -26), (0x2C30, 0x2C5E, 1, -48),
    (0x2C61, 0x2C61, 1, -1), (0x2C65, 0x2C65, 1, -10795), (0x2C66, 0x2C66, 1, -10792),
    (0x2C68, 0x2C6C, 2, -1), (0x2C73, 0x2C73, 1, -1), (0x2C76, 0x2C76, 1, -1),
    (0x2C81, 0x2CE3, 2, -1), (0x2D00, 0x2D25, 1, -7264), (0xA641, 0xA65F, 2, -1),
    (0xA663, 0xA66D, 2, -1), (0xA681, 0xA697, 2, -1), (0xA723, 0xA72F, 2, -1),
    (0xA733, 0xA76F, 2, -1), (0xA77A, 0xA77C, 2, -1), (0xA77F, 0xA787, 2, -1),
    (0xA78C, 0xA78C, 1, -1), (0xFF41, 0xFF5A, 1, -32),
];

/// The upper case of one UTF-16 code unit, as the registry sees it.
pub(crate) fn upcase(unit: u16) -> u16 {
    let index = UPCASE.partition_point(|&(_, last, _, _)| last < unit);
    match UPCASE.get(index) {
        Some(&(first, _, step, delta)) if unit >= first && (unit - first).is_multiple_of(step) => {
            u16::try_from(i32::from(unit) + delta).unwrap_or(unit)
        }
        _ => unit,
    }
}

/// A name as it lies in a key or value cell.
///
/// A name whose characters all fit in one byte is stored with one byte per
/// character ("compressed"), any other name as UTF-16LE.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StoredName<'a> {
    bytes: &'a [u8],
    compressed: bool,
}

impl<'a> StoredName<'a> {
    pub(crate) fn new(bytes: &'a [u8], compressed: bool) -> Self {
        StoredName { bytes, compressed }
    }

    /// The UTF-16 code units of the name.
    pub(crate) fn units(self) -> Units<'a> {
        Units {
            bytes: self.bytes,
            compressed: self.compressed,
        }
    }

    /// The name as text. An unpaired surrogate becomes U+FFFD.
    pub(crate) fn to_text(self) -> String {
        char::decode_utf16(self.units())
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
    }

    pub(crate) fn is_empty(self) -> bool {
        self.bytes.is_empty()
    }
}

/// The UTF-16 code units of a [`StoredName`].
#[derive(Clone, Debug)]
pub(crate) struct Units<'a> {
    bytes: &'a [u8],
    compressed: bool,
}

impl Iterator for Units<'_> {
    type Item = u16;

    fn next(&mut self) -> Option<u16> {
        if self.compressed {
            let (&first, rest) = self.bytes.split_first()?;
            self.bytes = rest;
            Some(u16::from(first))
        } else {
            // A trailing odd byte is not a character.
            let (pair, rest) = self.bytes.split_first_chunk::<2>()?;
            self.bytes = rest;
            Some(u16::from_le_bytes(*pair))
        }
    }
}

/// Encodes a name for a new cell. Returns the bytes and whether they are in
/// the compressed form.
pub(crate) fn encode(name: &str) -> (Vec<u8>, bool) {
    if name.encode_utf16().all(|unit| unit <= 0xFF) {
        (name.encode_utf16().map(|unit| unit as u8).collect(), true)
    } else {
        (
            name.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            false,
        )
    }
}

/// Orders two names the way the registry orders the sub-keys of a key: by
/// their upper-cased code units, a prefix before the longer name.
pub(crate) fn compare(
    left: impl Iterator<Item = u16>,
    right: impl Iterator<Item = u16>,
) -> Ordering {
    left.map(upcase).cmp(right.map(upcase))
}

/// Whether two names are the same to the registry, which ignores case.
pub(crate) fn same(left: impl Iterator<Item = u16>, right: impl Iterator<Item = u16>) -> bool {
    compare(left, right) == Ordering::Equal
}

/// The hash of a key name in a hash leaf (`lh`).
pub(crate) fn hash(name: impl Iterator<Item = u16>) -> u32 {
    name.fold(0u32, |hash, unit| {
        hash.wrapping_mul(37).wrapping_add(u32::from(upcase(unit)))
    })
}

/// The name hint of a key in a fast leaf (`lf`): its first four characters,
/// as they are.
pub(crate) fn hint(name: impl Iterator<Item = u16>) -> [u8; 4] {
    let mut hint = [0u8; 4];
    for (slot, unit) in name.take(4).enumerate() {
        match u8::try_from(unit) {
            Ok(byte) => hint[slot] = byte,
            Err(_) => {
                // Windows gives up on a character that needs two bytes and
                // marks the hint as unusable by clearing its first byte only.
                hint[0] = 0;
                break;
            }
        }
    }
    hint
}

/// Whether Windows finds a key of this name through this hint of a fast
/// leaf: it skips a hint that starts with a zero byte, and compares any other
/// with the start of the name without regard to case.
pub(crate) fn hint_fits(hint: [u8; 4], mut name: impl Iterator<Item = u16>) -> bool {
    if hint[0] == 0 {
        return true;
    }
    hint.iter()
        .take_while(|&&byte| byte != 0)
        .all(|&byte| name.next().map(upcase) == Some(upcase(u16::from(byte))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> impl Iterator<Item = u16> + '_ {
        text.encode_utf16()
    }

    #[test]
    fn upper_case_follows_the_windows_table() {
        assert_eq!(upcase(u16::from(b'a')), u16::from(b'A'));
        assert_eq!(upcase(u16::from(b'z')), u16::from(b'Z'));
        assert_eq!(upcase(u16::from(b'{')), u16::from(b'{'));
        assert_eq!(upcase(u16::from(b'0')), u16::from(b'0'));
        assert_eq!(upcase(0x00E4), 0x00C4); // ä
        assert_eq!(upcase(0x00F7), 0x00F7); // ÷ lies between two runs
        assert_eq!(upcase(0x00FF), 0x0178); // ÿ
        assert_eq!(upcase(0x0101), 0x0100); // every second unit of a run
        assert_eq!(upcase(0x0100), 0x0100);
        assert_eq!(upcase(0x0102), 0x0102);
        assert_eq!(upcase(0x0450), 0x0400);
        assert_eq!(upcase(0xFF5A), 0xFF3A);
        assert_eq!(upcase(0xFFFF), 0xFFFF);
        // Letters that newer Unicode tables map and Windows does not.
        assert_eq!(upcase(0x00B5), 0x00B5); // µ
        assert_eq!(upcase(0x017F), 0x017F); // ſ
        assert_eq!(upcase(0x00DF), 0x00DF); // ß
        assert_eq!(upcase(0x0131), 0x0131); // ı
        assert_eq!(upcase(0x10D0), 0x10D0); // Georgian
    }

    #[test]
    fn the_table_is_sorted_and_stays_in_range() {
        let mut previous_last = 0u16;
        for &(first, last, step, delta) in &UPCASE {
            assert!(first > previous_last && first <= last, "{first:#X}");
            assert!(step == 1 || step == 2);
            assert!((last - first).is_multiple_of(step));
            assert!(u16::try_from(i32::from(first) + delta).is_ok());
            assert!(u16::try_from(i32::from(last) + delta).is_ok());
            previous_last = last;
        }
    }

    #[test]
    fn names_compare_without_case() {
        assert!(same(units("Elements"), units("ELEMENTS")));
        assert!(same(units("ärger"), units("ÄRGER")));
        assert!(!same(units("Element"), units("Elements")));
        assert_eq!(compare(units("abc"), units("ABD")), Ordering::Less);
        assert_eq!(compare(units("abc"), units("ab")), Ordering::Greater);
        // Upper-cased, so `_` (0x5F) sorts after the letters and not between
        // the upper and the lower case ones.
        assert_eq!(compare(units("a_"), units("aZ")), Ordering::Greater);
        assert_eq!(compare(units(""), units("a")), Ordering::Less);
    }

    #[test]
    fn hash_and_hint_match_what_windows_stores() {
        // Taken from the boot configuration data of a Lumia.
        assert_eq!(hash(units("Description")), 0xCEC5_3364);
        assert_eq!(hash(units("Objects")), 0x4AAE_45EE);
        assert_eq!(hash(units("objects")), 0x4AAE_45EE);
        assert_eq!(hash(units("")), 0);

        assert_eq!(hint(units("Description")), *b"Desc");
        assert_eq!(hint(units("ab")), [b'a', b'b', 0, 0]);
        assert_eq!(hint(units("é")), [0xE9, 0, 0, 0]);
        assert_eq!(hint(units("ab\u{65E5}d")), [0, b'b', 0, 0]);

        assert!(hint_fits(*b"Desc", units("description")));
        assert!(hint_fits([b'a', b'b', 0, 0], units("AB")));
        assert!(hint_fits([b'a', b'b', 0, 0], units("abc")));
        assert!(hint_fits([0, b'x', 0, 0], units("abc")));
        assert!(!hint_fits(*b"Desc", units("Des")));
        assert!(!hint_fits(*b"?rge", units("\u{C4}rger")));
    }

    #[test]
    fn names_are_stored_compressed_when_they_fit() {
        assert_eq!(encode("Element"), (b"Element".to_vec(), true));
        assert_eq!(encode("Ärger"), (vec![0xC4, b'r', b'g', b'e', b'r'], true));
        assert_eq!(encode("\u{17D}"), (vec![0x7D, 0x01], false));
        assert_eq!(encode(""), (Vec::new(), true));

        let compressed = StoredName::new(&[0xC4, b'r'], true);
        assert_eq!(compressed.to_text(), "Är");
        let wide = StoredName::new(&[0x7D, 0x01, b'l', 0, 0xFF], false);
        assert_eq!(wide.to_text(), "\u{17D}l");
        let unpaired = StoredName::new(&[0x00, 0xD8, b'x', 0], false);
        assert_eq!(unpaired.to_text(), "\u{FFFD}x");
    }
    /// With the reference data at hand: every UTF-16 code unit against the
    /// table that Windows itself gave out.
    #[test]
    fn the_table_is_the_one_of_windows() {
        let Some(oracle) = wpi_test_oracle::Oracle::from_env() else {
            return;
        };
        let records = oracle.suite("usb/wpi-reghive");
        let record = records
            .iter()
            .find(|record| record["kind"] == "upcase")
            .expect("the suite records the table");
        let table = oracle.blob(record["table"]["blob"].as_str().unwrap());
        assert_eq!(table.len(), 0x2_0000);
        let mut mapped = 0u64;
        for (unit, expected) in (0..=u16::MAX).zip(table.as_chunks::<2>().0) {
            let expected = u16::from_le_bytes(*expected);
            assert_eq!(upcase(unit), expected, "{unit:#06X}");
            mapped += u64::from(expected != unit);
        }
        assert_eq!(Some(mapped), record["mapped"].as_u64());
    }
}
