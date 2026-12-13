//! The data to write, cut into chunks and hashed (`FlashPart`,
//! `FlashingPayload`, `GetNonOptimizedPayloads`, `GetOptimizedPayloads`).

use std::collections::HashMap;

use sha2::{Digest, Sha256};

use crate::{Error, Result, SECTOR_SIZE};

/// A run of data to write to the disk of the phone, starting at a sector
/// (`FlashPart`). The C# holds a seekable stream; here it is the bytes.
#[derive(Debug, Clone, Copy)]
pub struct FlashPart<'a> {
    /// First sector to write.
    pub start_sector: u32,
    /// The data. Only whole chunks of it are written: a rest shorter than a
    /// chunk is left out without a word, as in the C#.
    pub data: &'a [u8],
    /// Text the C# shows while this part is sent.
    pub progress_text: Option<&'a str>,
}

impl<'a> FlashPart<'a> {
    /// A part without progress text.
    pub fn new(start_sector: u32, data: &'a [u8]) -> Self {
        Self {
            start_sector,
            data,
            progress_text: None,
        }
    }

    /// The chunk of the disk this part starts at.
    ///
    /// The C# computes `StartSector * 0x200` in 32 bits, so a part that
    /// starts at or beyond 4 GiB lands at a chunk that wraps around. That
    /// changes where the data is written; it is kept as the C# has it.
    pub fn first_chunk(&self, chunk_size: u32) -> u32 {
        self.start_sector.wrapping_mul(SECTOR_SIZE) / chunk_size
    }
}

/// One write descriptor of a custom flash: chunks of data, their hashes, and
/// where they go (`FlashingPayload`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlashingPayload {
    /// Number of chunks of data.
    pub chunk_count: u32,
    /// SHA-256 of every chunk.
    pub chunk_hashes: Vec<[u8; 32]>,
    /// The chunks of the disk the data goes to.
    pub target_locations: Vec<u32>,
    /// For every chunk, the part it comes from.
    pub stream_indexes: Vec<u32>,
    /// For every chunk, its offset in that part.
    pub stream_locations: Vec<u64>,
}

impl FlashingPayload {
    /// Bytes this payload takes in the hash table (`GetSecurityHeaderSize`).
    pub fn security_header_size(&self) -> u32 {
        0x20 * self.chunk_hashes.len() as u32
    }

    /// Bytes this payload takes in the write descriptors (`GetStoreHeaderSize`).
    pub fn store_header_size(&self) -> u32 {
        0x08 * (self.target_locations.len() as u32 + 1)
    }

    /// The data of chunk `index` of this payload.
    pub fn chunk<'a>(
        &self,
        index: usize,
        parts: &[FlashPart<'a>],
        chunk_size: u32,
    ) -> Result<&'a [u8]> {
        let (Some(&part), Some(&offset)) = (
            self.stream_indexes.get(index),
            self.stream_locations.get(index),
        ) else {
            return Err(Error::range(
                "chunk of a payload",
                index as u64,
                1,
                self.stream_indexes.len(),
            ));
        };
        chunk_of(parts, part, offset, chunk_size)
    }
}

pub(crate) fn chunk_of<'a>(
    parts: &[FlashPart<'a>],
    part: u32,
    offset: u64,
    chunk_size: u32,
) -> Result<&'a [u8]> {
    let data = parts
        .get(part as usize)
        .ok_or(Error::NoSuchPart(part))?
        .data;
    let end = offset + u64::from(chunk_size);
    if end > data.len() as u64 {
        return Err(Error::range(
            "chunk of a part",
            offset,
            u64::from(chunk_size),
            data.len(),
        ));
    }
    Ok(&data[offset as usize..end as usize])
}

/// Checks the parts the way both methods do before they use them: every
/// part starts at a chunk boundary, and with `check_sector_alignment` every
/// part is a whole number of chunks. The part that fails first is named.
pub fn validate_parts(
    parts: &[FlashPart<'_>],
    chunk_size: u32,
    check_sector_alignment: bool,
) -> Result<()> {
    for (index, part) in parts.iter().enumerate() {
        if part.start_sector.wrapping_mul(SECTOR_SIZE) % chunk_size != 0 {
            return Err(Error::StartSectorAlignment { index });
        }
        if check_sector_alignment && !(part.data.len() as u64).is_multiple_of(u64::from(chunk_size))
        {
            return Err(Error::DataLength { index });
        }
    }
    Ok(())
}

fn hash(chunk: &[u8]) -> [u8; 32] {
    Sha256::digest(chunk).into()
}

/// `GetNonOptimizedPayloads`: one payload of one chunk for every whole chunk
/// of every part, in order. This is what both methods use.
pub fn non_optimized_payloads(parts: &[FlashPart<'_>], chunk_size: u32) -> Vec<FlashingPayload> {
    let mut payloads = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let first = part.first_chunk(chunk_size);
        for (i, chunk) in part.data.chunks_exact(chunk_size as usize).enumerate() {
            payloads.push(FlashingPayload {
                chunk_count: 1,
                chunk_hashes: vec![hash(chunk)],
                target_locations: vec![first.wrapping_add(i as u32)],
                stream_indexes: vec![index as u32],
                stream_locations: vec![i as u64 * u64::from(chunk_size)],
            });
        }
    }
    payloads
}

/// `GetOptimizedPayloads`: like [`non_optimized_payloads`], but a chunk with
/// the same data as an earlier one adds its location to that payload
/// instead of making a new one. Nothing in the C# calls it.
pub fn optimized_payloads(parts: &[FlashPart<'_>], chunk_size: u32) -> Vec<FlashingPayload> {
    let mut payloads: Vec<FlashingPayload> = Vec::new();
    let mut by_hash: HashMap<[u8; 32], usize> = HashMap::new();
    for (index, part) in parts.iter().enumerate() {
        let first = part.first_chunk(chunk_size);
        for (i, chunk) in part.data.chunks_exact(chunk_size as usize).enumerate() {
            let digest = hash(chunk);
            let location = first.wrapping_add(i as u32);
            match by_hash.get(&digest) {
                Some(&existing) => payloads[existing].target_locations.push(location),
                None => {
                    by_hash.insert(digest, payloads.len());
                    payloads.push(FlashingPayload {
                        chunk_count: 1,
                        chunk_hashes: vec![digest],
                        target_locations: vec![location],
                        stream_indexes: vec![index as u32],
                        stream_locations: vec![i as u64 * u64::from(chunk_size)],
                    });
                }
            }
        }
    }
    payloads
}

/// Orders payloads by their number of locations, keeping the order among
/// equals (`OrderBy(x => x.TargetLocations.Length)`). The flash app takes
/// the payloads with one location first; both methods send them in this
/// order.
pub fn order_by_location_count(mut payloads: Vec<FlashingPayload>) -> Vec<FlashingPayload> {
    payloads.sort_by_key(|payload| payload.target_locations.len());
    payloads
}

/// The payloads both methods send for these parts: [`non_optimized_payloads`]
/// in the order of [`order_by_location_count`].
pub fn payloads_for(parts: &[FlashPart<'_>], chunk_size: u32) -> Vec<FlashingPayload> {
    order_by_location_count(non_optimized_payloads(parts, chunk_size))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHUNK: u32 = 0x400;

    fn data(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
            .collect()
    }

    #[test]
    fn one_payload_per_whole_chunk() {
        let a = data(3 * CHUNK as usize + 5, 1);
        let b = data(CHUNK as usize, 2);
        let parts = [FlashPart::new(4, &a), FlashPart::new(40, &b)];
        let payloads = non_optimized_payloads(&parts, CHUNK);
        assert_eq!(payloads.len(), 4);
        assert_eq!(payloads[0].target_locations, vec![2]);
        assert_eq!(payloads[2].target_locations, vec![4]);
        assert_eq!(payloads[2].stream_locations, vec![2 * u64::from(CHUNK)]);
        assert_eq!(payloads[3].target_locations, vec![20]);
        assert_eq!(payloads[3].stream_indexes, vec![1]);
        assert_eq!(payloads[1].chunk_hashes[0], hash(&a[0x400..0x800]));
        assert_eq!(payloads[0].security_header_size(), 0x20);
        assert_eq!(payloads[0].store_header_size(), 0x10);
    }

    #[test]
    fn optimized_payloads_merge_equal_chunks() {
        let mut a = vec![0u8; 4 * CHUNK as usize];
        a[CHUNK as usize] = 1;
        let parts = [FlashPart::new(0, &a)];
        let payloads = optimized_payloads(&parts, CHUNK);
        assert_eq!(payloads.len(), 2);
        assert_eq!(payloads[0].target_locations, vec![0, 2, 3]);
        assert_eq!(payloads[1].target_locations, vec![1]);
        let ordered = order_by_location_count(payloads);
        assert_eq!(ordered[0].target_locations, vec![1]);
        assert_eq!(ordered[1].store_header_size(), 0x20);
    }

    #[test]
    fn start_sector_wraps_at_four_gib() {
        let part = FlashPart::new(0x0080_0002, &[]);
        assert_eq!(part.first_chunk(CHUNK), 1);
    }

    #[test]
    fn validation_names_the_first_bad_part() {
        let good = vec![0u8; CHUNK as usize];
        let short = vec![0u8; 10];
        assert_eq!(
            validate_parts(&[FlashPart::new(2, &good)], CHUNK, true),
            Ok(())
        );
        assert_eq!(
            validate_parts(
                &[FlashPart::new(2, &good), FlashPart::new(3, &good)],
                CHUNK,
                true
            ),
            Err(Error::StartSectorAlignment { index: 1 })
        );
        assert_eq!(
            validate_parts(&[FlashPart::new(0, &short)], CHUNK, true),
            Err(Error::DataLength { index: 0 })
        );
        assert_eq!(
            validate_parts(&[FlashPart::new(0, &short)], CHUNK, false),
            Ok(())
        );
    }
}
