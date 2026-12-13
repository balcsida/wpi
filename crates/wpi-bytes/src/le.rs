//! Little-endian reads and writes at a byte offset.
//!
//! The C# code reads through `BitConverter`, which is little-endian on every
//! platform WPinternals ran on. These functions are little-endian everywhere.

use crate::{Result, slice, slice_mut};

fn array<const N: usize>(buf: &[u8], offset: usize) -> Result<[u8; N]> {
    let mut out = [0u8; N];
    out.copy_from_slice(slice(buf, offset, N)?);
    Ok(out)
}

/// Reads a `u8`.
pub fn read_u8(buf: &[u8], offset: usize) -> Result<u8> {
    Ok(array::<1>(buf, offset)?[0])
}

/// Reads a little-endian `u16`.
pub fn read_u16(buf: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(array(buf, offset)?))
}

/// Reads a little-endian `i16`.
pub fn read_i16(buf: &[u8], offset: usize) -> Result<i16> {
    Ok(i16::from_le_bytes(array(buf, offset)?))
}

/// Reads a little-endian 24-bit unsigned value.
pub fn read_u24(buf: &[u8], offset: usize) -> Result<u32> {
    let b = array::<3>(buf, offset)?;
    Ok(u32::from(b[0]) | (u32::from(b[1]) << 8) | (u32::from(b[2]) << 16))
}

/// Reads a little-endian `u32`.
pub fn read_u32(buf: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(array(buf, offset)?))
}

/// Reads a little-endian `i32`.
pub fn read_i32(buf: &[u8], offset: usize) -> Result<i32> {
    Ok(i32::from_le_bytes(array(buf, offset)?))
}

/// Reads a little-endian `u64`.
pub fn read_u64(buf: &[u8], offset: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(array(buf, offset)?))
}

/// Writes a `u8`.
pub fn write_u8(buf: &mut [u8], offset: usize, value: u8) -> Result<()> {
    slice_mut(buf, offset, 1)?[0] = value;
    Ok(())
}

/// Writes a little-endian `u16`.
pub fn write_u16(buf: &mut [u8], offset: usize, value: u16) -> Result<()> {
    slice_mut(buf, offset, 2)?.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

/// Writes a little-endian `i16`.
pub fn write_i16(buf: &mut [u8], offset: usize, value: i16) -> Result<()> {
    slice_mut(buf, offset, 2)?.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

/// Writes the low 24 bits of `value`, little-endian.
pub fn write_u24(buf: &mut [u8], offset: usize, value: u32) -> Result<()> {
    slice_mut(buf, offset, 3)?.copy_from_slice(&value.to_le_bytes()[..3]);
    Ok(())
}

/// Writes a little-endian `u32`.
pub fn write_u32(buf: &mut [u8], offset: usize, value: u32) -> Result<()> {
    slice_mut(buf, offset, 4)?.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

/// Writes a little-endian `i32`.
pub fn write_i32(buf: &mut [u8], offset: usize, value: i32) -> Result<()> {
    slice_mut(buf, offset, 4)?.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

/// Writes a little-endian `u64`.
pub fn write_u64(buf: &mut [u8], offset: usize, value: u64) -> Result<()> {
    slice_mut(buf, offset, 8)?.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Error;

    const DATA: [u8; 8] = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x88];

    #[test]
    fn reads_are_little_endian() {
        assert_eq!(read_u8(&DATA, 7).unwrap(), 0x88);
        assert_eq!(read_u16(&DATA, 0).unwrap(), 0x0201);
        assert_eq!(read_i16(&DATA, 6).unwrap(), 0x8807u16 as i16);
        assert_eq!(read_u24(&DATA, 1).unwrap(), 0x0004_0302);
        assert_eq!(read_u32(&DATA, 0).unwrap(), 0x0403_0201);
        assert_eq!(read_i32(&DATA, 4).unwrap(), 0x8807_0605u32 as i32);
        assert_eq!(read_u64(&DATA, 0).unwrap(), 0x8807_0605_0403_0201);
    }

    #[test]
    fn reads_past_the_end_fail() {
        assert_eq!(
            read_u32(&DATA, 5),
            Err(Error::OutOfBounds {
                offset: 5,
                len: 4,
                size: 8
            })
        );
        assert!(read_u64(&DATA, 1).is_err());
        assert!(read_u8(&DATA, 8).is_err());
    }

    #[test]
    fn writes_round_trip() {
        let mut buf = [0u8; 16];
        write_u8(&mut buf, 0, 0xAB).unwrap();
        write_u16(&mut buf, 1, 0x1234).unwrap();
        write_u24(&mut buf, 3, 0xFF56_789A).unwrap();
        write_u32(&mut buf, 6, 0xDEAD_BEEF).unwrap();
        write_i16(&mut buf, 10, -2).unwrap();
        write_i32(&mut buf, 12, -3).unwrap();
        assert_eq!(
            buf,
            [
                0xAB, 0x34, 0x12, 0x9A, 0x78, 0x56, 0xEF, 0xBE, 0xAD, 0xDE, 0xFE, 0xFF, 0xFD, 0xFF,
                0xFF, 0xFF
            ]
        );
        assert_eq!(read_u24(&buf, 3).unwrap(), 0x0056_789A);

        let mut wide = [0u8; 8];
        write_u64(&mut wide, 0, 0x0102_0304_0506_0708).unwrap();
        assert_eq!(wide, [8, 7, 6, 5, 4, 3, 2, 1]);
        assert!(write_u64(&mut wide, 1, 0).is_err());
    }
}
