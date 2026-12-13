//! Buffer access with the arithmetic of the C# code.
//!
//! `UEFI.cs` computes every offset as `UInt32` in an unchecked context, so
//! sums and differences wrap, and then hands the value to `BitConverter`,
//! `Buffer.BlockCopy` or an array indexer, which throw when it lies outside
//! the array. The helpers here take the same 32-bit values and return an
//! error where .NET throws.
//!
//! A .NET array holds at most [`MAX_ARRAY_LENGTH`] bytes. Every buffer of this
//! crate is kept within that limit, so an offset of 0x80000000 or more, which
//! is negative after the `(int)` casts of the C# code, is out of bounds here
//! as well.

use wpi_bytes::{checksum, le, slice, slice_mut};

use crate::{Error, Result};

/// `Array.MaxLength` of .NET.
pub(crate) const MAX_ARRAY_LENGTH: usize = 0x7FFF_FFC7;

/// A 32-bit offset as an index.
pub(crate) fn at(offset: u32) -> usize {
    usize::try_from(offset).unwrap_or(usize::MAX)
}

/// `(UInt32)array.Length`. Exact for every buffer within [`MAX_ARRAY_LENGTH`].
pub(crate) fn len_u32(buf: &[u8]) -> u32 {
    u32::try_from(buf.len()).unwrap_or(u32::MAX)
}

/// `array.Length` as the `int` it is in .NET.
pub(crate) fn len_i32(buf: &[u8]) -> i32 {
    i32::try_from(buf.len()).unwrap_or(i32::MAX)
}

/// `array.Length` widened to `long`.
pub(crate) fn len_i64(buf: &[u8]) -> i64 {
    i64::try_from(buf.len()).unwrap_or(i64::MAX)
}

/// `new byte[len]`: a zeroed buffer, or an error when memory runs out.
pub(crate) fn zeroed(len: usize) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(len).map_err(|_| Error::OutOfMemory)?;
    buf.resize(len, 0);
    Ok(buf)
}

/// A copy of `data`, or an error when memory runs out.
pub(crate) fn copy(data: &[u8]) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(data.len())
        .map_err(|_| Error::OutOfMemory)?;
    buf.extend_from_slice(data);
    Ok(buf)
}

/// `ByteOperations.ReadUInt8`.
pub(crate) fn read_u8(buf: &[u8], offset: u32) -> Result<u8> {
    Ok(le::read_u8(buf, at(offset))?)
}

/// `ByteOperations.ReadUInt16`.
pub(crate) fn read_u16(buf: &[u8], offset: u32) -> Result<u16> {
    Ok(le::read_u16(buf, at(offset))?)
}

/// `ByteOperations.ReadUInt24`.
pub(crate) fn read_u24(buf: &[u8], offset: u32) -> Result<u32> {
    Ok(le::read_u24(buf, at(offset))?)
}

/// `ByteOperations.ReadUInt32`.
pub(crate) fn read_u32(buf: &[u8], offset: u32) -> Result<u32> {
    Ok(le::read_u32(buf, at(offset))?)
}

/// `ByteOperations.ReadInt32`.
pub(crate) fn read_i32(buf: &[u8], offset: u32) -> Result<i32> {
    Ok(le::read_i32(buf, at(offset))?)
}

/// `ByteOperations.WriteUInt8`.
pub(crate) fn write_u8(buf: &mut [u8], offset: u32, value: u8) -> Result<()> {
    Ok(le::write_u8(buf, at(offset), value)?)
}

/// `ByteOperations.WriteUInt16`.
pub(crate) fn write_u16(buf: &mut [u8], offset: u32, value: u16) -> Result<()> {
    Ok(le::write_u16(buf, at(offset), value)?)
}

/// `ByteOperations.WriteUInt24`.
pub(crate) fn write_u24(buf: &mut [u8], offset: u32, value: u32) -> Result<()> {
    Ok(le::write_u24(buf, at(offset), value)?)
}

/// `ByteOperations.WriteUInt32`.
pub(crate) fn write_u32(buf: &mut [u8], offset: u32, value: u32) -> Result<()> {
    Ok(le::write_u32(buf, at(offset), value)?)
}

fn index(value: i64) -> Result<usize> {
    usize::try_from(value).map_err(|_| Error::NegativeRange(value))
}

/// `array[index]` with an index that the C# code computes as `long`.
pub(crate) fn get(buf: &[u8], position: i64) -> Result<u8> {
    Ok(le::read_u8(buf, index(position)?)?)
}

/// `array[index] = value` with an index that the C# code computes as `long`.
pub(crate) fn set(buf: &mut [u8], position: i64, value: u8) -> Result<()> {
    Ok(le::write_u8(buf, index(position)?, value)?)
}

/// `Buffer.BlockCopy` between two arrays. Like .NET it rejects a negative
/// argument and a range outside either array, also when `count` is zero.
pub(crate) fn block_copy(
    src: &[u8],
    src_offset: i32,
    dst: &mut [u8],
    dst_offset: i32,
    count: i32,
) -> Result<()> {
    let src_offset = index(i64::from(src_offset))?;
    let dst_offset = index(i64::from(dst_offset))?;
    let count = index(i64::from(count))?;
    let from = slice(src, src_offset, count)?;
    slice_mut(dst, dst_offset, count)?.copy_from_slice(from);
    Ok(())
}

/// `ByteOperations.CalculateChecksum8`.
///
/// The C# loop runs while `i < Offset + Size`, with a sum that wraps. A range
/// that wraps to an end at or before its start is therefore empty and gives
/// zero, whatever the offset is.
pub(crate) fn checksum8(buf: &[u8], offset: u32, size: u32) -> Result<u8> {
    let end = offset.wrapping_add(size);
    if offset >= end {
        return Ok(0);
    }
    Ok(checksum::checksum8(slice(
        buf,
        at(offset),
        at(end - offset),
    )?))
}

/// `ByteOperations.CalculateChecksum16`.
///
/// The C# loop reads a word at `i` and steps by two while
/// `i < Offset + Size - 1`, again with wrapping arithmetic.
pub(crate) fn checksum16(buf: &[u8], offset: u32, size: u32) -> Result<u16> {
    let bound = offset.wrapping_add(size).wrapping_sub(1);
    let mut sum = 0u16;
    let mut position = offset;
    while position < bound {
        sum = sum.wrapping_add(read_u16(buf, position)?);
        position = position.wrapping_add(2);
    }
    Ok(0u16.wrapping_sub(sum))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum8_of_a_wrapped_range_is_zero() {
        let buf = [1u8, 2, 3, 4];
        assert_eq!(checksum8(&buf, 0, 4).unwrap(), 0xF6);
        assert_eq!(checksum8(&buf, 1, 2).unwrap(), 0xFB);
        // FileSize - 0x18 for a file smaller than its header.
        assert_eq!(checksum8(&buf, 0x18, 0u32.wrapping_sub(0x18)).unwrap(), 0);
        // An empty range does not look at the offset.
        assert_eq!(checksum8(&buf, 100, 0).unwrap(), 0);
        assert!(checksum8(&buf, 2, 3).is_err());
        assert!(checksum8(&buf, 100, 1).is_err());
    }

    #[test]
    fn checksum16_follows_the_loop_bound() {
        let buf = [0x01u8, 0x00, 0x02, 0x00, 0x55];
        assert_eq!(checksum16(&buf, 0, 4).unwrap(), 0xFFFD);
        // A trailing odd byte is not read.
        assert_eq!(checksum16(&buf, 0, 5).unwrap(), 0xFFFD);
        assert_eq!(checksum16(&buf, 2, 2).unwrap(), 0xFFFE);
        // Size zero at a non-zero offset: the bound lies before the start.
        assert_eq!(checksum16(&buf, 2, 0).unwrap(), 0);
        // Size zero at offset zero: the bound wraps to the top and the loop
        // runs off the end of the array.
        assert!(checksum16(&buf, 0, 0).is_err());
        assert!(checksum16(&buf, 2, 4).is_err());
    }

    #[test]
    fn block_copy_checks_like_dotnet() {
        let src = [1u8, 2, 3, 4];
        let mut dst = [0u8; 4];
        block_copy(&src, 1, &mut dst, 2, 2).unwrap();
        assert_eq!(dst, [0, 0, 2, 3]);
        block_copy(&src, 4, &mut dst, 4, 0).unwrap();
        assert!(matches!(
            block_copy(&src, -1, &mut dst, 0, 0),
            Err(Error::NegativeRange(-1))
        ));
        assert!(matches!(
            block_copy(&src, 0, &mut dst, 0, -4),
            Err(Error::NegativeRange(-4))
        ));
        assert!(block_copy(&src, 5, &mut dst, 0, 0).is_err());
        assert!(block_copy(&src, 0, &mut dst, 3, 2).is_err());
        assert_eq!(dst, [0, 0, 2, 3]);
    }

    #[test]
    fn long_indices_reject_negative_and_far_positions() {
        let mut buf = [0u8; 2];
        set(&mut buf, 1, 7).unwrap();
        assert_eq!(get(&buf, 1).unwrap(), 7);
        assert!(get(&buf, 2).is_err());
        assert!(matches!(get(&buf, -1), Err(Error::NegativeRange(-1))));
        assert!(set(&mut buf, 1 << 40, 0).is_err());
    }
}
