//! Byte-level helpers shared by the WPinternals crates.
//!
//! Ported from `ByteOperations.cs`, `BigEndian.cs`, `Converter.cs` and the
//! `CRC16` class in `QualcommSerial.cs` of WPinternals,
//! Copyright (c) 2018, Rene Lergner - @Heathcliff74xda, MIT licensed.
//!
//! The C# helpers index arrays directly and throw on a bad offset. Here every
//! read and write is bounds-checked and returns [`Error::OutOfBounds`], so a
//! truncated or malformed image never panics.

mod error;
mod guid;

pub mod be;
pub mod checksum;
pub mod hex;
pub mod le;
pub mod pattern;
pub mod text;

pub use error::{Error, Result};
pub use guid::Guid;

/// Rounds `offset` up to the next multiple of `alignment`, counted from `base`.
///
/// Mirrors `ByteOperations.Align`, including its 32-bit wrapping arithmetic.
/// An `alignment` of zero returns `offset` unchanged.
pub fn align(base: u32, offset: u32, alignment: u32) -> u32 {
    if alignment == 0 {
        return offset;
    }
    let distance = offset.wrapping_sub(base);
    if distance.is_multiple_of(alignment) {
        offset
    } else {
        (distance / alignment)
            .wrapping_add(1)
            .wrapping_mul(alignment)
            .wrapping_add(base)
    }
}

/// Returns `buf[offset..offset + len]`, or [`Error::OutOfBounds`].
pub fn slice(buf: &[u8], offset: usize, len: usize) -> Result<&[u8]> {
    offset
        .checked_add(len)
        .and_then(|end| buf.get(offset..end))
        .ok_or(Error::OutOfBounds {
            offset,
            len,
            size: buf.len(),
        })
}

/// Returns `buf[offset..offset + len]` mutably, or [`Error::OutOfBounds`].
pub fn slice_mut(buf: &mut [u8], offset: usize, len: usize) -> Result<&mut [u8]> {
    let size = buf.len();
    offset
        .checked_add(len)
        .and_then(|end| buf.get_mut(offset..end))
        .ok_or(Error::OutOfBounds { offset, len, size })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn align_rounds_up_from_base() {
        assert_eq!(align(0, 0, 8), 0);
        assert_eq!(align(0, 1, 8), 8);
        assert_eq!(align(0, 8, 8), 8);
        assert_eq!(align(0x28, 0x29, 4), 0x2C);
        assert_eq!(align(0x28, 0x2C, 4), 0x2C);
        assert_eq!(align(3, 4, 8), 11);
        assert_eq!(align(0, 5, 0), 5);
    }

    #[test]
    fn slice_checks_bounds() {
        let buf = [1u8, 2, 3, 4];
        assert_eq!(slice(&buf, 1, 2).unwrap(), &[2, 3]);
        assert_eq!(slice(&buf, 4, 0).unwrap(), &[] as &[u8]);
        assert_eq!(
            slice(&buf, 3, 2),
            Err(Error::OutOfBounds {
                offset: 3,
                len: 2,
                size: 4
            })
        );
        assert!(slice(&buf, usize::MAX, 2).is_err());
    }
}
