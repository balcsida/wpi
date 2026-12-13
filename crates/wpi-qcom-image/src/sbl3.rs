//! The SBL3 patch of the Secure Boot hack for Bootloader Spec A, and finding
//! SBL3 in a raw image, from `SBL3.cs`.

use std::io::{Read, Seek, SeekFrom};

use wpi_bytes::{le, pattern, slice_mut};

use crate::partition::MAX_DOTNET_ARRAY_LEN;
use crate::sbl2::MOV_R0_0;
use crate::{Error, Result};

/// The function that tells whether security is enabled: `LDR R0, [PC, #4]`,
/// `LDRB R0, [R0, #0x28]`, `BX LR`.
const SECURITY_CHECK_PATTERN: [u8; 12] = [
    0x04, 0x00, 0x9F, 0xE5, 0x28, 0x00, 0xD0, 0xE5, 0x1E, 0xFF, 0x2F, 0xE1,
];

/// Offset in the pattern of the instruction that is replaced.
const PATCH_OFFSET: usize = 4;

/// The start of the header of SBL3: image id 0x18, header version 3, the
/// offset of the image (its first byte is not compared), the address
/// 0x8FF00000 of the image, and the size of the image (not compared).
const HEADER_PATTERN: [u8; 20] = [
    0x18, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF0, 0x8F,
    0xFF, 0xFF, 0xFF, 0xFF,
];
const HEADER_MASK: [u8; 20] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xFF, 0xFF, 0xFF, 0xFF,
];

/// Offset in the header of the size of the image.
const IMAGE_SIZE_OFFSET: usize = 0x10;

/// Size of the header, which the size of the image does not count.
const HEADER_SIZE: u32 = 0x28;

/// The SBL3 partition of a phone with Bootloader Spec A.
///
/// The C# class only wraps the content of the partition, so this type has no
/// fields. It is the place for the functions that work on that content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sbl3;

impl Sbl3 {
    /// Returns a copy of SBL3 in which the security check always answers
    /// that security is off.
    ///
    /// The first occurrence of the check is patched: its `LDRB R0, [R0, #0x28]`
    /// becomes `MOV R0, #0`. Nothing else changes.
    ///
    /// The C# method patches its array in place and returns that same array.
    ///
    /// Returns [`Error::PatternNotFound`] when `binary` does not hold the check.
    pub fn patch(binary: &[u8]) -> Result<Vec<u8>> {
        let offset = pattern::find_pattern(binary, &SECURITY_CHECK_PATTERN, None)
            .ok_or(Error::PatternNotFound("the security check of SBL3"))?;

        let mut patched = binary.to_vec();
        slice_mut(&mut patched, offset + PATCH_OFFSET, MOV_R0_0.len())?.copy_from_slice(&MOV_R0_0);
        Ok(patched)
    }

    /// Finds SBL3 in a raw image, such as a dump of the partition or of the
    /// whole storage, and returns it. Returns `Ok(None)` when the image does
    /// not hold the header of SBL3.
    ///
    /// This is the second half of the C# constructor that takes a file name.
    /// The first half tries to read the file as an FFU, which is up to the
    /// caller here.
    ///
    /// The result starts at the first header that is found. Its length is the
    /// size of the image from that header plus the 0x28 bytes of the header,
    /// in wrapping 32-bit arithmetic. When the image ends before that, the
    /// rest of the result is zero, as in the C# code.
    pub fn from_raw_image(image: &[u8]) -> Result<Option<Vec<u8>>> {
        let Some(offset) = pattern::find_pattern(image, &HEADER_PATTERN, Some(&HEADER_MASK)) else {
            return Ok(None);
        };
        check_offset(u64::try_from(offset).unwrap_or(u64::MAX))?;

        let found = image.get(offset..).unwrap_or_default();
        let length = binary_length(found)?;

        let mut binary = allocate(length)?;
        binary.extend_from_slice(found.get(..length).unwrap_or(found));
        binary.resize(length, 0);
        Ok(Some(binary))
    }

    /// Like [`Self::from_raw_image`], but reads the image from a file or
    /// another stream, so that a large image does not have to be in memory.
    /// The search starts at the beginning of the stream.
    pub fn from_raw_reader<R: Read + Seek>(mut reader: R) -> Result<Option<Vec<u8>>> {
        reader.seek(SeekFrom::Start(0))?;
        let Some((offset, found)) =
            pattern::find_pattern_in_reader(&mut reader, &HEADER_PATTERN, Some(&HEADER_MASK))?
        else {
            return Ok(None);
        };
        check_offset(offset)?;

        let length = binary_length(&found)?;

        let mut binary = allocate(length)?;
        reader.seek(SeekFrom::Start(offset))?;
        reader
            .take(u64::try_from(length).unwrap_or(u64::MAX))
            .read_to_end(&mut binary)?;
        binary.resize(length, 0);
        Ok(Some(binary))
    }
}

/// Refuses a header that lies 4 GiB or more into the image.
///
/// The C# code counts the position in 32 bits. For such a header it would
/// read SBL3 from a wrong place in the file.
fn check_offset(offset: u64) -> Result<()> {
    if offset > u64::from(u32::MAX) {
        return Err(Error::TooLarge {
            what: "the offset of the SBL3 header",
            value: offset,
            limit: u64::from(u32::MAX),
        });
    }
    Ok(())
}

/// Computes the length of SBL3 from the header that was found.
fn binary_length(header: &[u8]) -> Result<usize> {
    let length = le::read_u32(header, IMAGE_SIZE_OFFSET)?.wrapping_add(HEADER_SIZE);
    usize::try_from(length)
        .ok()
        .filter(|&length| length <= MAX_DOTNET_ARRAY_LEN)
        .ok_or(Error::TooLarge {
            what: "the size of SBL3",
            value: u64::from(length),
            limit: MAX_DOTNET_ARRAY_LEN as u64,
        })
}

/// Returns an empty buffer with room for `length` bytes.
///
/// The length comes from the image, so running out of memory is an error
/// here and does not end the program.
fn allocate(length: usize) -> Result<Vec<u8>> {
    let mut binary = Vec::new();
    binary
        .try_reserve_exact(length)
        .map_err(|_| Error::OutOfMemory { size: length })?;
    Ok(binary)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const SECURITY_CHECK: [u8; 12] = [
        0x04, 0x00, 0x9F, 0xE5, 0x28, 0x00, 0xD0, 0xE5, 0x1E, 0xFF, 0x2F, 0xE1,
    ];

    /// The first 20 bytes of the header of an SBL3 with the given image size.
    /// Byte 8 is the one that is not compared.
    fn header(image_size: u32) -> Vec<u8> {
        let mut header = vec![
            0x18, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x00, 0x00,
            0xF0, 0x8F,
        ];
        header.extend_from_slice(&image_size.to_le_bytes());
        header
    }

    /// Both ways of reading a raw image, which have to agree.
    fn from_raw(image: &[u8]) -> Result<Option<Vec<u8>>> {
        let from_slice = Sbl3::from_raw_image(image);
        let from_reader = Sbl3::from_raw_reader(Cursor::new(image));
        match (&from_slice, &from_reader) {
            (Ok(a), Ok(b)) => assert_eq!(a, b),
            (Err(a), Err(b)) => assert_eq!(a.to_string(), b.to_string()),
            _ => panic!("{from_slice:?} and {from_reader:?} differ"),
        }
        from_slice
    }

    #[test]
    fn replaces_the_load_of_the_flag() {
        let binary = [&[0x11; 6][..], &SECURITY_CHECK, &[0x22; 6]].concat();
        let patched = Sbl3::patch(&binary).unwrap();

        let mut expected = binary.clone();
        expected[6 + 4..6 + 8].copy_from_slice(&[0x00, 0x00, 0xA0, 0xE3]);
        assert_eq!(patched, expected);

        // At the start and at the end of the data.
        let patched = Sbl3::patch(&SECURITY_CHECK).unwrap();
        assert_eq!(
            patched,
            [
                0x04, 0x00, 0x9F, 0xE5, 0x00, 0x00, 0xA0, 0xE3, 0x1E, 0xFF, 0x2F, 0xE1
            ]
        );
    }

    #[test]
    fn every_byte_of_the_check_has_to_match() {
        for position in 0..SECURITY_CHECK.len() {
            let mut check = SECURITY_CHECK;
            check[position] ^= 0x01;
            let binary = [&[0x11; 4][..], &check, &[0x22; 4]].concat();
            assert!(
                matches!(Sbl3::patch(&binary), Err(Error::PatternNotFound(_))),
                "position {position}"
            );
        }
    }

    #[test]
    fn only_the_first_occurrence_is_patched() {
        let binary = [&SECURITY_CHECK[..], &[0x11; 2], &SECURITY_CHECK].concat();
        let patched = Sbl3::patch(&binary).unwrap();
        assert_eq!(patched[4..8], [0x00, 0x00, 0xA0, 0xE3]);
        assert_eq!(patched[14..], SECURITY_CHECK);
    }

    #[test]
    fn image_without_the_check_is_an_error() {
        let inputs: [&[u8]; 4] = [
            &[],
            &[0x11; 64],
            &SECURITY_CHECK[..11],
            // The check of SBL2 is another one.
            &[
                0x12, 0x34, 0x56, 0xE3, 0x01, 0x0E, 0x42, 0xE3, 0x28, 0x00, 0xD0, 0xE5, 0x1E, 0xFF,
                0x2F, 0xE1,
            ],
        ];
        for binary in inputs {
            assert!(matches!(
                Sbl3::patch(binary),
                Err(Error::PatternNotFound("the security check of SBL3"))
            ));
        }
    }

    #[test]
    fn finds_sbl3_in_a_raw_image() {
        // The image size counts the bytes after the 0x28 bytes of the header.
        let mut sbl3 = header(0x10);
        sbl3.extend(0x40..0x40 + 0x24);
        assert_eq!(sbl3.len(), 0x38);

        let image = [&[0x11; 0x33][..], &sbl3, &[0x22; 0x40]].concat();
        assert_eq!(from_raw(&image).unwrap(), Some(sbl3.clone()));

        // The image may start or end with SBL3.
        assert_eq!(from_raw(&sbl3).unwrap(), Some(sbl3.clone()));

        // The first header counts.
        let image = [&sbl3[..], &header(0x1000)].concat();
        assert_eq!(from_raw(&image).unwrap(), Some(sbl3));
    }

    #[test]
    fn raw_image_that_ends_early_is_padded_with_zeros() {
        let mut image = vec![0x11; 5];
        image.extend_from_slice(&header(0x100));
        image.extend_from_slice(&[0x77; 9]);

        let mut expected = header(0x100);
        expected.extend_from_slice(&[0x77; 9]);
        expected.resize(0x128, 0);
        assert_eq!(from_raw(&image).unwrap(), Some(expected));
    }

    #[test]
    fn raw_image_without_the_header_gives_none() {
        assert_eq!(from_raw(&[]).unwrap(), None);
        assert_eq!(from_raw(&[0x11; 0x100]).unwrap(), None);
        assert_eq!(from_raw(&header(0)[..19]).unwrap(), None);

        // Byte 8 and the image size can have any value, the rest is fixed.
        for position in 0..19 {
            let mut image = header(0x10);
            image[position] ^= 0x01;
            image.extend_from_slice(&[0x11; 0x40]);
            let length = from_raw(&image).unwrap().map(|sbl3| sbl3.len());
            let expected = match position {
                8 => Some(0x38),
                16 => Some(0x39),
                17 => Some(0x138),
                18 => Some(0x1_0038),
                _ => None,
            };
            assert_eq!(length, expected, "position {position}");
        }
        // The highest byte of the image size is not compared either. The
        // header is found, and the size is then refused.
        let mut image = header(0x10);
        image[19] ^= 0x80;
        assert!(matches!(from_raw(&image), Err(Error::TooLarge { .. })));
    }

    #[test]
    fn length_of_sbl3_wraps_and_has_a_limit() {
        // 0xFFFFFFE0 + 0x28 is 8 in 32 bits.
        let mut image = header(0xFFFF_FFE0);
        image.extend_from_slice(&[0x11; 0x40]);
        assert_eq!(from_raw(&image).unwrap(), Some(image[..8].to_vec()));

        let image = header(0xFFFF_FFD8);
        assert_eq!(from_raw(&image).unwrap(), Some(Vec::new()));

        // More than a .NET array can hold.
        for image_size in [0x7FFF_FFA0, 0x8000_0000, 0xFFFF_FFD7] {
            assert!(matches!(
                from_raw(&header(image_size)),
                Err(Error::TooLarge { .. })
            ));
        }
    }

    #[test]
    fn reader_finds_a_header_across_its_chunks() {
        let mut sbl3 = header(0x20);
        sbl3.extend_from_slice(&[0x77; 0x34]);

        for offset in [0xFFE0, 0xFFF5, 0x1_0000, 0x1_FFFF, 0x2_0007] {
            let mut image = vec![0x5A; 0x2_1000];
            image[offset..offset + sbl3.len()].copy_from_slice(&sbl3);
            assert_eq!(
                from_raw(&image).unwrap(),
                Some(sbl3.clone()),
                "offset {offset:#x}"
            );
        }
    }

    #[test]
    fn reader_is_searched_from_its_start() {
        let image = [&[0x11; 0x10][..], &header(0), &[0x22; 0x14]].concat();
        let mut reader = Cursor::new(&image);
        reader.set_position(0x30);
        assert_eq!(
            Sbl3::from_raw_reader(reader).unwrap(),
            Some(image[0x10..0x38].to_vec())
        );
    }
}
