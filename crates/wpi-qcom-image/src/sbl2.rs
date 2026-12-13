//! The SBL2 patch of the Secure Boot hack for Bootloader Spec A, from `SBL2.cs`.

use wpi_bytes::{pattern, slice_mut};

use crate::{Error, Result};

/// The function that tells whether security is enabled: `MOVW R0, #...`,
/// `MOVT R0, #...`, `LDRB R0, [R0, #0x28]`, `BX LR`. The first three bytes
/// belong to the address and are not compared.
const SECURITY_CHECK_PATTERN: [u8; 16] = [
    0xFF, 0xFF, 0xFF, 0xE3, 0x01, 0x0E, 0x42, 0xE3, 0x28, 0x00, 0xD0, 0xE5, 0x1E, 0xFF, 0x2F, 0xE1,
];
const SECURITY_CHECK_MASK: [u8; 16] = [
    0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

/// Offset in the pattern of the instruction that is replaced.
const PATCH_OFFSET: usize = 8;

/// `MOV R0, #0`
pub(crate) const MOV_R0_0: [u8; 4] = [0x00, 0x00, 0xA0, 0xE3];

/// The SBL2 partition of a phone with Bootloader Spec A.
///
/// The C# class only wraps the content of the partition, so this type has no
/// fields. It is the place for the functions that work on that content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sbl2;

impl Sbl2 {
    /// Returns a copy of SBL2 in which the security check always answers
    /// that security is off.
    ///
    /// The first occurrence of the check is patched: its `LDRB R0, [R0, #0x28]`
    /// becomes `MOV R0, #0`. Nothing else changes.
    ///
    /// The C# method patches its array in place and returns that same array.
    /// The caller there reads the patched content from the `Binary` field
    /// afterwards. Here the returned copy is the only patched content.
    ///
    /// Returns [`Error::PatternNotFound`] when `binary` does not hold the check.
    pub fn patch(binary: &[u8]) -> Result<Vec<u8>> {
        let offset =
            pattern::find_pattern(binary, &SECURITY_CHECK_PATTERN, Some(&SECURITY_CHECK_MASK))
                .ok_or(Error::PatternNotFound("the security check of SBL2"))?;

        let mut patched = binary.to_vec();
        slice_mut(&mut patched, offset + PATCH_OFFSET, MOV_R0_0.len())?.copy_from_slice(&MOV_R0_0);
        Ok(patched)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The security check as it could be in an SBL2. The first three bytes
    /// are the ones that are not compared.
    const SECURITY_CHECK: [u8; 16] = [
        0x12, 0x34, 0x56, 0xE3, 0x01, 0x0E, 0x42, 0xE3, 0x28, 0x00, 0xD0, 0xE5, 0x1E, 0xFF, 0x2F,
        0xE1,
    ];

    fn image(parts: &[&[u8]]) -> Vec<u8> {
        parts.concat()
    }

    #[test]
    fn replaces_the_load_of_the_flag() {
        let binary = image(&[&[0x11; 7], &SECURITY_CHECK, &[0x22; 5]]);
        let patched = Sbl2::patch(&binary).unwrap();

        let mut expected = binary.clone();
        expected[7 + 8..7 + 12].copy_from_slice(&[0x00, 0x00, 0xA0, 0xE3]);
        assert_eq!(patched, expected);
        // The first eight bytes and the last four of the check stay.
        assert_eq!(patched[7..7 + 8], SECURITY_CHECK[..8]);
        assert_eq!(patched[7 + 12..7 + 16], SECURITY_CHECK[12..]);
    }

    #[test]
    fn check_can_be_at_the_start_or_at_the_end() {
        let patched = Sbl2::patch(&SECURITY_CHECK).unwrap();
        assert_eq!(patched[..8], SECURITY_CHECK[..8]);
        assert_eq!(patched[8..12], [0x00, 0x00, 0xA0, 0xE3]);
        assert_eq!(patched[12..], SECURITY_CHECK[12..]);

        let binary = image(&[&[0x11; 3], &SECURITY_CHECK]);
        let patched = Sbl2::patch(&binary).unwrap();
        assert_eq!(patched[3 + 8..3 + 12], [0x00, 0x00, 0xA0, 0xE3]);
        assert_eq!(patched.len(), binary.len());
    }

    #[test]
    fn only_the_first_three_bytes_may_differ() {
        for position in 0..SECURITY_CHECK.len() {
            for flip in [0x01, 0x80, 0xFF] {
                let mut check = SECURITY_CHECK;
                check[position] ^= flip;
                let result = Sbl2::patch(&image(&[&[0x11; 4], &check, &[0x22; 4]]));
                if position < 3 {
                    let patched = result.unwrap();
                    assert_eq!(patched[4..12], check[..8]);
                    assert_eq!(patched[12..16], [0x00, 0x00, 0xA0, 0xE3]);
                } else {
                    assert!(
                        matches!(result, Err(Error::PatternNotFound(_))),
                        "position {position}"
                    );
                }
            }
        }
    }

    #[test]
    fn only_the_first_occurrence_is_patched() {
        let binary = image(&[&SECURITY_CHECK, &[0x11; 2], &SECURITY_CHECK]);
        let patched = Sbl2::patch(&binary).unwrap();
        assert_eq!(patched[8..12], [0x00, 0x00, 0xA0, 0xE3]);
        assert_eq!(patched[18..], SECURITY_CHECK);
    }

    #[test]
    fn image_without_the_check_is_an_error() {
        let inputs: [&[u8]; 4] = [
            &[],
            &[0x11; 64],
            &SECURITY_CHECK[..15],
            // The check of SBL3 is another one.
            &[
                0x04, 0x00, 0x9F, 0xE5, 0x28, 0x00, 0xD0, 0xE5, 0x1E, 0xFF, 0x2F, 0xE1, 0, 0, 0, 0,
            ],
        ];
        for binary in inputs {
            assert!(matches!(
                Sbl2::patch(binary),
                Err(Error::PatternNotFound("the security check of SBL2"))
            ));
        }
    }
}
