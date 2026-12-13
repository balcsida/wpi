//! The flash payloads that put an unlocked EFIESP next to the original one.
//!
//! The unlock of the boot loader does not move EFIESP. It enlarges the
//! number of reserved sectors in the FAT boot sector at the start of the
//! partition, so that the file system starts in the middle of the partition,
//! and writes the unlocked file system there. The original file system stays
//! in the first half, and the undo only has to put the original boot sector
//! back. These are `LumiaGetFirstEFIESPSectorCount`,
//! `LumiaGenerateEFIESPFlashPayload` and `LumiaGenerateUndoEFIESPFlashPayload`
//! of `LumiaUnlockBootloaderViewModel`.

use wpi_ffu::{Ffu, ImageSource};
use wpi_gpt::{Gpt, Partition};

use crate::{Error, Result};

const SECTOR_SIZE: u64 = 512;

/// Offset of the number of reserved sectors in a FAT boot sector.
const RESERVED_SECTORS_OFFSET: usize = 0x0E;

/// Data to write at a sector of the phone: what the original calls a
/// `FlashPart`.
///
/// It converts to `wpi_customflash::payload::FlashPart` without a
/// dependency on that crate:
///
/// ```ignore
/// let part = FlashPart {
///     start_sector: owned.start_sector,
///     data: &owned.data,
///     progress_text: owned.progress_text.as_deref(),
/// };
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadPart {
    /// The first sector to write. The flash application takes 32 bits.
    pub start_sector: u32,
    /// The bytes to write.
    pub data: Vec<u8>,
    /// What the progress display says while this part is flashed, if it is
    /// not the default text.
    pub progress_text: Option<String>,
}

impl PayloadPart {
    /// A part without progress text.
    pub fn new(start_sector: u32, data: Vec<u8>) -> Self {
        PayloadPart {
            start_sector,
            data,
            progress_text: None,
        }
    }
}

/// What the payloads take from the FFU image that matches the phone (the
/// "profile FFU" of the original): its EFIESP partition and its chunk size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EfiespProfile {
    /// The EFIESP partition of the FFU image, as `FFU.GetPartition("EFIESP")`
    /// returns it.
    pub efiesp: Vec<u8>,
    /// The chunk size of the FFU image in bytes.
    pub chunk_size: u64,
}

impl EfiespProfile {
    /// Reads the EFIESP partition and the chunk size of an FFU image.
    pub fn from_ffu<S: ImageSource>(ffu: &mut Ffu<S>) -> Result<Self> {
        Ok(EfiespProfile {
            efiesp: ffu.get_partition("EFIESP")?,
            chunk_size: ffu.chunk_size(),
        })
    }

    /// The number of reserved sectors of the original FAT file system.
    pub fn reserved_sectors(&self) -> Result<u16> {
        read_u16(&self.efiesp, RESERVED_SECTORS_OFFSET)
            .ok_or(Error::EfiespTooShort(self.efiesp.len()))
    }

    /// The size of the first part of the payloads: one chunk for Spec B,
    /// which flashes whole chunks, otherwise the reserved sectors.
    fn first_part_size(&self, spec_b: bool) -> Result<usize> {
        Ok(if spec_b {
            usize::try_from(self.chunk_size).unwrap_or(usize::MAX)
        } else {
            SECTOR_SIZE as usize * usize::from(self.reserved_sectors()?)
        })
    }
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let field = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([field[0], field[1]]))
}

fn efiesp_partition(gpt: &Gpt) -> Result<&Partition> {
    gpt.partition("EFIESP")
        .ok_or(Error::PartitionNotFound("EFIESP"))
}

/// The number of reserved sectors that makes the FAT file system start in
/// the middle of EFIESP: `LumiaGetFirstEFIESPSectorCount`.
///
/// It is the number of sectors in the first half of the partition, less the
/// reserved sectors of the original file system, plus one, and at most
/// 0xFFFF. For Spec B it is rounded down to whole chunks. The arithmetic
/// wraps as in the original, so a partition that is smaller than twice the
/// reserved sectors gives a large count.
///
/// # Errors
///
/// [`Error::PartitionNotFound`] without an EFIESP partition in `gpt`,
/// [`Error::EfiespTooShort`] when the EFIESP of the profile has no boot
/// sector, and [`Error::ChunkSizeTooSmall`] for Spec B with a chunk size
/// below 512, where the original divides by zero.
pub fn first_efiesp_sector_count(gpt: &Gpt, profile: &EfiespProfile, spec_b: bool) -> Result<u16> {
    let efiesp = efiesp_partition(gpt)?;
    let reserved_og = profile.reserved_sectors()?;

    let sectors = efiesp.size_in_sectors();
    let allocated = (sectors / 2)
        .wrapping_sub(u64::from(reserved_og))
        .wrapping_add(1);

    let mut reserved = u16::MAX;
    if allocated < u64::from(reserved) {
        // The original subtracts the difference from 0xFFFF, which is the
        // allocated count itself.
        reserved = allocated as u16;
    }

    if spec_b {
        let sectors_per_chunk = profile.chunk_size / SECTOR_SIZE;
        if sectors_per_chunk == 0 {
            return Err(Error::ChunkSizeTooSmall(profile.chunk_size));
        }
        // The remainder is below `reserved`, so it fits.
        reserved -= (u64::from(reserved) % sectors_per_chunk) as u16;
    }
    Ok(reserved)
}

/// The first part of both payloads: the start of the EFIESP of the profile.
fn first_part(gpt: &Gpt, profile: &EfiespProfile, spec_b: bool) -> Result<(u32, Vec<u8>)> {
    let efiesp = efiesp_partition(gpt)?;
    let size = profile.first_part_size(spec_b)?;
    let data = profile.efiesp[..size.min(profile.efiesp.len())].to_vec();
    // The flash application takes 32-bit sector numbers; the original casts.
    Ok((efiesp.first_sector() as u32, data))
}

/// The payload that writes an unlocked EFIESP into the second half of the
/// EFIESP partition: `LumiaGenerateEFIESPFlashPayload`.
///
/// `new_efiesp` is the unlocked partition, as [`patch_efiesp`] leaves it.
/// The payload has two parts:
///
/// 1. the start of the EFIESP of the profile (one chunk for Spec B,
///    otherwise its reserved sectors), with the number of reserved sectors
///    set to [`first_efiesp_sector_count`], at the first sector of EFIESP;
/// 2. `new_efiesp` without its reserved sectors, at that many sectors into
///    the partition.
///
/// Part 2 skips the reserved sectors of the original file system, but its
/// length is that of `new_efiesp` less the new count of reserved sectors, as
/// in the original. It is empty when that is not positive.
///
/// [`patch_efiesp`]: crate::patch_efiesp
pub fn efiesp_flash_payload(
    new_efiesp: &[u8],
    gpt: &Gpt,
    profile: &EfiespProfile,
    spec_b: bool,
) -> Result<Vec<PayloadPart>> {
    let efiesp = efiesp_partition(gpt)?;
    let reserved_og = profile.reserved_sectors()?;
    let reserved = first_efiesp_sector_count(gpt, profile, spec_b)?;

    let (start, mut first) = first_part(gpt, profile, spec_b)?;
    // `ByteOperations.WriteUInt16` throws when the field is not there.
    let field = first
        .get_mut(RESERVED_SECTORS_OFFSET..RESERVED_SECTORS_OFFSET + 2)
        .ok_or(Error::EfiespTooShort(profile.efiesp.len()))?;
    field.copy_from_slice(&reserved.to_le_bytes());

    // `Skip(512 * ReservedOGSectors).Take(Length - 512 * ReservedSectors)`.
    let skip = (SECTOR_SIZE as usize * usize::from(reserved_og)).min(new_efiesp.len());
    let take = new_efiesp.len() as i64 - i64::from(reserved) * SECTOR_SIZE as i64;
    let take = usize::try_from(take.max(0)).unwrap_or(usize::MAX);
    let end = skip.saturating_add(take).min(new_efiesp.len());
    let second = new_efiesp[skip..end].to_vec();

    Ok(vec![
        PayloadPart::new(start, first),
        PayloadPart::new(
            efiesp.first_sector().wrapping_add(u64::from(reserved)) as u32,
            second,
        ),
    ])
}

/// The payload that undoes [`efiesp_flash_payload`]: the start of the EFIESP
/// of the profile at the first sector of EFIESP, as it is, so that the
/// original file system is used again. `LumiaGenerateUndoEFIESPFlashPayload`.
///
/// The original computes the first sector count here as well and does not
/// use it; its errors are kept.
pub fn undo_efiesp_flash_payload(
    gpt: &Gpt,
    profile: &EfiespProfile,
    spec_b: bool,
) -> Result<Vec<PayloadPart>> {
    first_efiesp_sector_count(gpt, profile, spec_b)?;
    let (start, first) = first_part(gpt, profile, spec_b)?;
    Ok(vec![PayloadPart::new(start, first)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpt_with_efiesp(first: u64, sectors: u64) -> Gpt {
        // A protective MBR, a GPT header and one sector of entries is all
        // that `Gpt::parse` needs; `rebuild` writes the entries.
        let mut buffer = vec![0u8; 34 * 512];
        buffer[512..520].copy_from_slice(b"EFI PART");
        buffer[512 + 8..512 + 12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        buffer[512 + 12..512 + 16].copy_from_slice(&92u32.to_le_bytes());
        buffer[512 + 0x48..512 + 0x50].copy_from_slice(&2u64.to_le_bytes());
        buffer[512 + 0x50..512 + 0x54].copy_from_slice(&128u32.to_le_bytes());
        buffer[512 + 0x54..512 + 0x58].copy_from_slice(&128u32.to_le_bytes());
        let mut gpt = Gpt::parse(buffer).unwrap();
        gpt.partitions.push(Partition::with_sectors(
            "EFIESP",
            first,
            first + sectors - 1,
        ));
        gpt
    }

    fn profile(reserved: u16, chunk_size: u64) -> EfiespProfile {
        let mut efiesp = vec![0u8; 0x10000];
        efiesp[0x0E..0x10].copy_from_slice(&reserved.to_le_bytes());
        EfiespProfile { efiesp, chunk_size }
    }

    #[test]
    fn the_count_is_the_middle_of_the_partition() {
        let gpt = gpt_with_efiesp(1000, 0x10000);
        assert_eq!(
            first_efiesp_sector_count(&gpt, &profile(4, 0x20000), false).unwrap(),
            0x7FFD
        );
        // Rounded down to whole chunks of 0x100 sectors.
        assert_eq!(
            first_efiesp_sector_count(&gpt, &profile(4, 0x20000), true).unwrap(),
            0x7F00
        );
        // At most 0xFFFF.
        let large = gpt_with_efiesp(1000, 0x40000);
        assert_eq!(
            first_efiesp_sector_count(&large, &profile(4, 0x20000), false).unwrap(),
            0xFFFF
        );
    }

    #[test]
    fn the_arithmetic_wraps_as_in_the_original() {
        // Half of 6 is 3, less 4 reserved sectors plus one is zero.
        let gpt = gpt_with_efiesp(1000, 6);
        assert_eq!(
            first_efiesp_sector_count(&gpt, &profile(4, 0x20000), false).unwrap(),
            0
        );
        // Below zero it wraps around to a huge number, so 0xFFFF stays.
        let gpt = gpt_with_efiesp(1000, 2);
        assert_eq!(
            first_efiesp_sector_count(&gpt, &profile(4, 0x20000), false).unwrap(),
            0xFFFF
        );
    }

    #[test]
    fn a_chunk_below_a_sector_is_an_error() {
        let gpt = gpt_with_efiesp(1000, 0x10000);
        assert!(matches!(
            first_efiesp_sector_count(&gpt, &profile(4, 100), true),
            Err(Error::ChunkSizeTooSmall(100))
        ));
        assert!(first_efiesp_sector_count(&gpt, &profile(4, 100), false).is_ok());
    }

    #[test]
    fn the_payload_skips_the_old_and_takes_the_new_reserved_sectors() {
        let gpt = gpt_with_efiesp(1000, 0x10000);
        let profile = profile(4, 0x20000);
        let new: Vec<u8> = (0..0x10000 * 512).map(|i| (i / 512) as u8).collect();
        let parts = efiesp_flash_payload(&new, &gpt, &profile, false).unwrap();
        assert_eq!(parts[0].start_sector, 1000);
        assert_eq!(parts[0].data.len(), 4 * 512);
        assert_eq!(&parts[0].data[0x0E..0x10], &0x7FFDu16.to_le_bytes());
        assert_eq!(parts[1].start_sector, 1000 + 0x7FFD);
        assert_eq!(parts[1].data.len(), (0x10000 - 0x7FFD) * 512);
        assert_eq!(parts[1].data[0], 4);

        let undo = undo_efiesp_flash_payload(&gpt, &profile, false).unwrap();
        assert_eq!(
            undo,
            vec![PayloadPart::new(1000, profile.efiesp[..4 * 512].to_vec())]
        );
    }

    #[test]
    fn a_short_new_partition_gives_an_empty_second_part() {
        let gpt = gpt_with_efiesp(1000, 0x10000);
        let parts = efiesp_flash_payload(&[1; 4096], &gpt, &profile(4, 0x20000), true).unwrap();
        assert_eq!(parts[0].data.len(), 0x10000);
        assert!(parts[1].data.is_empty());
    }

    #[test]
    fn missing_pieces_are_errors() {
        let mut gpt = gpt_with_efiesp(1000, 0x10000);
        assert!(matches!(
            efiesp_flash_payload(
                &[],
                &gpt,
                &EfiespProfile {
                    efiesp: vec![0; 8],
                    chunk_size: 0x20000
                },
                false
            ),
            Err(Error::EfiespTooShort(8))
        ));
        // No reserved sectors: the first part is empty and has no field.
        assert!(matches!(
            efiesp_flash_payload(&[], &gpt, &profile(0, 0x20000), false),
            Err(Error::EfiespTooShort(_))
        ));
        gpt.partitions.clear();
        assert!(matches!(
            undo_efiesp_flash_payload(&gpt, &profile(4, 0x20000), false),
            Err(Error::PartitionNotFound("EFIESP"))
        ));
    }
}
