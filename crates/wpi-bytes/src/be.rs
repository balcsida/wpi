//! Big-endian reads and writes at a byte offset.
//!
//! The Lumia flash-app and UFP protocols use big-endian fields. This replaces
//! `BigEndian.cs`.

use crate::{Result, slice, slice_mut};

fn array<const N: usize>(buf: &[u8], offset: usize) -> Result<[u8; N]> {
    let mut out = [0u8; N];
    out.copy_from_slice(slice(buf, offset, N)?);
    Ok(out)
}

/// Reads a big-endian `u16`.
pub fn read_u16(buf: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_be_bytes(array(buf, offset)?))
}

/// Reads a big-endian `i16`.
pub fn read_i16(buf: &[u8], offset: usize) -> Result<i16> {
    Ok(i16::from_be_bytes(array(buf, offset)?))
}

/// Reads a big-endian `u32`.
pub fn read_u32(buf: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(array(buf, offset)?))
}

/// Reads a big-endian `i32`.
pub fn read_i32(buf: &[u8], offset: usize) -> Result<i32> {
    Ok(i32::from_be_bytes(array(buf, offset)?))
}

/// Reads a big-endian `u64`.
pub fn read_u64(buf: &[u8], offset: usize) -> Result<u64> {
    Ok(u64::from_be_bytes(array(buf, offset)?))
}

/// Writes a big-endian `u16`.
pub fn write_u16(buf: &mut [u8], offset: usize, value: u16) -> Result<()> {
    slice_mut(buf, offset, 2)?.copy_from_slice(&value.to_be_bytes());
    Ok(())
}

/// Writes a big-endian `u32`.
pub fn write_u32(buf: &mut [u8], offset: usize, value: u32) -> Result<()> {
    slice_mut(buf, offset, 4)?.copy_from_slice(&value.to_be_bytes());
    Ok(())
}

/// Writes a big-endian `u64`.
pub fn write_u64(buf: &mut [u8], offset: usize, value: u64) -> Result<()> {
    slice_mut(buf, offset, 8)?.copy_from_slice(&value.to_be_bytes());
    Ok(())
}

/// Fits big-endian bytes into `width` bytes, as `BigEndian.GetBytes(value, width)` does.
///
/// A value wider than `width` keeps its low-order bytes. A narrower value is
/// padded on the left with zeros, also when it is negative: the C# code does
/// not sign-extend.
pub fn to_width(big_endian: &[u8], width: usize) -> Vec<u8> {
    let len = big_endian.len();
    if len >= width {
        big_endian[len - width..].to_vec()
    } else {
        let mut out = vec![0u8; width];
        out[width - len..].copy_from_slice(big_endian);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_are_big_endian() {
        let data = [0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, 0xF0];
        assert_eq!(read_u16(&data, 0).unwrap(), 0x1234);
        assert_eq!(read_i16(&data, 4).unwrap(), 0x9ABCu16 as i16);
        assert_eq!(read_u32(&data, 0).unwrap(), 0x1234_5678);
        assert_eq!(read_i32(&data, 4).unwrap(), 0x9ABC_DEF0u32 as i32);
        assert_eq!(read_u64(&data, 0).unwrap(), 0x1234_5678_9ABC_DEF0);
        assert!(read_u32(&data, 5).is_err());
    }

    #[test]
    fn writes_are_big_endian() {
        let mut buf = [0u8; 14];
        write_u16(&mut buf, 0, 0x0102).unwrap();
        write_u32(&mut buf, 2, 0x0304_0506).unwrap();
        write_u64(&mut buf, 6, 0x0708_090A_0B0C_0D0E).unwrap();
        assert_eq!(buf, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
        assert!(write_u16(&mut buf, 13, 0).is_err());
    }

    #[test]
    fn to_width_truncates_and_pads() {
        assert_eq!(
            to_width(&0x1234_5678u32.to_be_bytes(), 4),
            [0x12, 0x34, 0x56, 0x78]
        );
        assert_eq!(to_width(&0x1234_5678u32.to_be_bytes(), 2), [0x56, 0x78]);
        assert_eq!(to_width(&0x1234u16.to_be_bytes(), 4), [0, 0, 0x12, 0x34]);
        // The C# helper pads a negative value with zeros.
        assert_eq!(to_width(&(-2i16).to_be_bytes(), 4), [0, 0, 0xFF, 0xFE]);
    }
}
