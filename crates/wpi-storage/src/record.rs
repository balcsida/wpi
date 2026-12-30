//! Records of the NTFS master file table, as far as the `ntfs` crate does not
//! give access to them: the raw bytes with their update sequence, and the
//! fields of an attribute header that tell how much of a file is initialised.

use std::io::{Read, Seek, SeekFrom, Write};

use crate::{Error, Result};

/// NTFS protects a record against a write that was torn by a power loss: the
/// last two bytes of every 512 bytes hold a sequence number, and the bytes
/// that belong there are kept in an array in the record header.
const BLOCK_SIZE: usize = 512;

/// Type of the attribute that holds the content of a file.
pub(crate) const ATTRIBUTE_DATA: u32 = 0x80;
/// Type of the attribute that holds the first node of a directory index.
pub(crate) const ATTRIBUTE_INDEX_ROOT: u32 = 0x90;
/// Type of the attribute that holds the other nodes of a directory index.
pub(crate) const ATTRIBUTE_INDEX_ALLOCATION: u32 = 0xA0;
/// Type of the attribute that makes a file a reparse point.
pub(crate) const ATTRIBUTE_REPARSE_POINT: u32 = 0xC0;

pub(crate) fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

pub(crate) fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

pub(crate) fn u64_at(data: &[u8], offset: usize) -> Option<u64> {
    let bytes = data.get(offset..offset.checked_add(8)?)?;
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}

/// The mask of the compression method in the flags of an attribute.
const FLAG_COMPRESSION_MASK: u16 = 0x00FF;
const FLAG_ENCRYPTED: u16 = 0x4000;
const FLAG_SPARSE: u16 = 0x8000;

/// The places of the update sequence of a record: the offset of the sequence
/// number, and the number of blocks that it protects.
fn update_sequence(record: &[u8], position: u64) -> Result<(usize, usize)> {
    let corrupt = |reason: &str| Error::corrupt(position, reason);

    let offset = u16_at(record, 4).ok_or_else(|| corrupt("the record is too short"))? as usize;
    let count = u16_at(record, 6).ok_or_else(|| corrupt("the record is too short"))? as usize;
    // The first entry is the sequence number itself.
    let blocks = count
        .checked_sub(1)
        .ok_or_else(|| corrupt("the record has no update sequence"))?;
    if blocks * BLOCK_SIZE > record.len() {
        return Err(corrupt("the update sequence covers more than the record"));
    }
    // The array has to lie in the first block, before the two bytes of that
    // block which it protects.
    let limit = if blocks > 0 {
        BLOCK_SIZE - 2
    } else {
        record.len()
    };
    if offset + 2 * count > limit {
        return Err(corrupt("the update sequence array is misplaced"));
    }
    Ok((offset, blocks))
}

/// Turns a record as it is stored into its content: checks the sequence
/// number at the end of every block and puts the original bytes there.
pub(crate) fn remove_fixups(record: &mut [u8], position: u64) -> Result<()> {
    let (offset, blocks) = update_sequence(record, position)?;
    let number = [record[offset], record[offset + 1]];
    for block in 0..blocks {
        let end = (block + 1) * BLOCK_SIZE;
        if record[end - 2..end] != number {
            return Err(Error::corrupt(
                position,
                "a block of the record does not end in its update sequence number: a torn write",
            ));
        }
    }
    for block in 0..blocks {
        let end = (block + 1) * BLOCK_SIZE;
        let entry = offset + 2 + 2 * block;
        record.copy_within(entry..entry + 2, end - 2);
    }
    Ok(())
}

/// Turns the content of a record into what is stored: the reverse of
/// [`remove_fixups`]. The sequence number stays the one of the record.
pub(crate) fn insert_fixups(record: &mut [u8], position: u64) -> Result<()> {
    let (offset, blocks) = update_sequence(record, position)?;
    let number = [record[offset], record[offset + 1]];
    for block in 0..blocks {
        let end = (block + 1) * BLOCK_SIZE;
        let entry = offset + 2 + 2 * block;
        record.copy_within(end - 2..end, entry);
        record[end - 2..end].copy_from_slice(&number);
    }
    Ok(())
}

/// A record of the master file table, with its update sequence removed.
#[derive(Debug, Clone)]
pub(crate) struct FileRecord {
    /// Position of the record on the volume in bytes.
    pub(crate) position: u64,
    /// The content of the record.
    pub(crate) data: Vec<u8>,
}

impl FileRecord {
    /// Reads the record of `size` bytes at `position` of the volume.
    pub(crate) fn read<T: Read + Seek>(fs: &mut T, position: u64, size: usize) -> Result<Self> {
        let mut data = vec![0u8; size];
        fs.seek(SeekFrom::Start(position))
            .and_then(|_| fs.read_exact(&mut data))
            .map_err(|source| Error::volume_io("read", position, source))?;
        if data.get(..4) != Some(b"FILE") {
            return Err(Error::corrupt(
                position,
                "the record does not start with the signature FILE",
            ));
        }
        remove_fixups(&mut data, position)?;
        Ok(FileRecord { position, data })
    }

    /// Writes the record back to its place, with its update sequence.
    pub(crate) fn write<T: Write + Seek>(&self, fs: &mut T) -> Result<()> {
        let mut stored = self.data.clone();
        insert_fixups(&mut stored, self.position)?;
        fs.seek(SeekFrom::Start(self.position))
            .and_then(|_| fs.write_all(&stored))
            .map_err(|source| Error::volume_io("write", self.position, source))
    }

    /// The number of the base record that this record extends, or 0 for a
    /// base record.
    pub(crate) fn base_record_number(&self) -> u64 {
        u64_at(&self.data, 0x20).unwrap_or(0) & 0xFFFF_FFFF_FFFF
    }

    /// Reads the header of the attribute that starts at `offset` of the record.
    pub(crate) fn attribute(&self, offset: usize) -> Result<AttributeHeader> {
        let position = self.position.saturating_add(offset as u64);
        let corrupt = |reason: &str| Error::corrupt(position, reason);
        let data = &self.data;
        let short = || corrupt("the attribute header reaches past its record");
        let at = |field: usize| offset.checked_add(field).ok_or_else(short);

        let ty = u32_at(data, offset).ok_or_else(short)?;
        let length = u32_at(data, at(4)?).ok_or_else(short)? as usize;
        let end = offset
            .checked_add(length)
            .filter(|end| *end <= data.len() && length >= 0x18)
            .ok_or_else(|| corrupt("the attribute has a wrong length"))?;
        let non_resident = *data.get(at(8)?).ok_or_else(short)? != 0;
        let name_length = *data.get(at(9)?).ok_or_else(short)? as usize;
        let name = if name_length == 0 {
            Vec::new()
        } else {
            let name_start = offset + u16_at(data, at(0x0A)?).ok_or_else(short)? as usize;
            data.get(name_start..name_start + 2 * name_length)
                .filter(|_| name_start + 2 * name_length <= end)
                .ok_or_else(|| corrupt("the name of the attribute reaches past it"))?
                .to_vec()
        };
        let flags = u16_at(data, at(0x0C)?).ok_or_else(short)?;
        let instance = u16_at(data, at(0x0E)?).ok_or_else(short)?;

        let form = if non_resident {
            if length < 0x40 {
                return Err(corrupt("the header of the attribute is too short"));
            }
            AttributeForm::NonResident {
                lowest_vcn: u64_at(data, at(0x10)?).ok_or_else(short)?,
                highest_vcn: u64_at(data, at(0x18)?).ok_or_else(short)?,
                compression_unit: u16_at(data, at(0x22)?).ok_or_else(short)?,
                allocated_size: u64_at(data, at(0x28)?).ok_or_else(short)?,
                data_size: u64_at(data, at(0x30)?).ok_or_else(short)?,
                initialized_size: u64_at(data, at(0x38)?).ok_or_else(short)?,
            }
        } else {
            let value_length = u32_at(data, at(0x10)?).ok_or_else(short)? as usize;
            let value_offset = u16_at(data, at(0x14)?).ok_or_else(short)? as usize;
            let value_start = offset + value_offset;
            let inside = value_offset >= 0x18
                && value_start
                    .checked_add(value_length)
                    .is_some_and(|value_end| value_end <= end);
            if !inside {
                return Err(corrupt("the value of the attribute reaches past it"));
            }
            AttributeForm::Resident {
                value_start,
                value_length,
            }
        };

        Ok(AttributeHeader {
            ty,
            name,
            flags,
            instance,
            form,
        })
    }
}

/// The fields of an attribute header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttributeHeader {
    pub(crate) ty: u32,
    /// The name in UTF-16LE. The content of a file has none.
    pub(crate) name: Vec<u8>,
    pub(crate) flags: u16,
    /// The number that an attribute list refers to the attribute by.
    pub(crate) instance: u16,
    pub(crate) form: AttributeForm,
}

impl AttributeHeader {
    pub(crate) fn is_compressed(&self) -> bool {
        self.flags & FLAG_COMPRESSION_MASK != 0
    }

    pub(crate) fn is_encrypted(&self) -> bool {
        self.flags & FLAG_ENCRYPTED != 0
    }

    pub(crate) fn is_sparse(&self) -> bool {
        self.flags & FLAG_SPARSE != 0
    }
}

/// Where the value of an attribute is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttributeForm {
    /// In the record itself.
    Resident {
        /// Offset of the value in the record.
        value_start: usize,
        value_length: usize,
    },
    /// In clusters of the volume.
    NonResident {
        /// First cluster of the value that this piece of the attribute maps.
        lowest_vcn: u64,
        /// Last cluster of the value that this piece maps.
        highest_vcn: u64,
        /// Not zero when the value is stored compressed or sparse.
        compression_unit: u16,
        allocated_size: u64,
        data_size: u64,
        /// What lies after this size reads as zeros, whatever the clusters hold.
        initialized_size: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record of two blocks whose every byte tells its position.
    fn record() -> Vec<u8> {
        let mut data: Vec<u8> = (0..1024usize).map(|index| (index % 253) as u8).collect();
        data[..4].copy_from_slice(b"FILE");
        data[4..6].copy_from_slice(&0x30u16.to_le_bytes());
        data[6..8].copy_from_slice(&3u16.to_le_bytes());
        data
    }

    #[test]
    fn fixups_are_inserted_and_removed() {
        let mut content = record();
        content[0x30..0x32].copy_from_slice(&[0x07, 0x00]);

        // Stored, the ends of both blocks hold the sequence number, and the
        // array holds what was there.
        let mut stored = content.clone();
        insert_fixups(&mut stored, 0).unwrap();
        let mut expected = content.clone();
        expected[0x32..0x34].copy_from_slice(&content[510..512]);
        expected[0x34..0x36].copy_from_slice(&content[1022..1024]);
        expected[510..512].copy_from_slice(&[0x07, 0x00]);
        expected[1022..1024].copy_from_slice(&[0x07, 0x00]);
        assert_eq!(stored, expected);

        // Read back, the content is there again. The array keeps its copy.
        let mut back = stored.clone();
        remove_fixups(&mut back, 0).unwrap();
        let mut expected = content.clone();
        expected[0x32..0x36].copy_from_slice(&stored[0x32..0x36]);
        assert_eq!(back, expected);

        // Storing it again gives the same bytes.
        insert_fixups(&mut back, 0).unwrap();
        assert_eq!(back, stored);
    }

    #[test]
    fn a_torn_record_is_refused() {
        let mut stored = record();
        stored[0x30..0x32].copy_from_slice(&[0x07, 0x00]);
        insert_fixups(&mut stored, 0x4000).unwrap();

        // The second block is from an older write.
        let mut torn = stored.clone();
        torn[1022] = 0x06;
        let before = torn.clone();
        assert!(matches!(
            remove_fixups(&mut torn, 0x4000),
            Err(Error::NtfsCorrupt {
                position: 0x4000,
                ..
            })
        ));
        // Nothing was changed.
        assert_eq!(torn, before);
    }

    #[test]
    fn a_wrong_update_sequence_is_refused() {
        for (offset, count) in [
            // No sequence number at all.
            (0x30u16, 0u16),
            // More blocks than the record has.
            (0x30, 4),
            (0x30, 0xFFFF),
            // The array in the bytes that it protects, and past the record.
            (0x1FA, 3),
            (0x3FE, 3),
            (0xFFFF, 3),
            (0x3FF, 1),
            (0xFFFF, 1),
        ] {
            let mut data = record();
            data[4..6].copy_from_slice(&offset.to_le_bytes());
            data[6..8].copy_from_slice(&count.to_le_bytes());
            assert!(
                remove_fixups(&mut data.clone(), 0).is_err(),
                "{offset:#x} {count}"
            );
            assert!(insert_fixups(&mut data, 0).is_err(), "{offset:#x} {count}");
        }
        assert!(remove_fixups(&mut [0u8; 4], 0).is_err());

        // A sequence of the number alone protects nothing, and is valid.
        let mut data = record();
        data[6..8].copy_from_slice(&1u16.to_le_bytes());
        let before = data.clone();
        remove_fixups(&mut data, 0).unwrap();
        assert_eq!(data, before);
    }

    #[test]
    fn attribute_headers_are_checked() {
        let mut data = record();
        // A resident attribute of 0x30 bytes at 0x38 with a value of 0x10 bytes.
        let at = 0x38;
        data[at..at + 4].copy_from_slice(&0x80u32.to_le_bytes());
        data[at + 4..at + 8].copy_from_slice(&0x30u32.to_le_bytes());
        data[at + 8] = 0;
        data[at + 9] = 0;
        data[at + 0x0C..at + 0x0E].copy_from_slice(&0u16.to_le_bytes());
        data[at + 0x0E..at + 0x10].copy_from_slice(&3u16.to_le_bytes());
        data[at + 0x10..at + 0x14].copy_from_slice(&0x10u32.to_le_bytes());
        data[at + 0x14..at + 0x16].copy_from_slice(&0x18u16.to_le_bytes());
        let record = FileRecord {
            position: 0x8000,
            data,
        };

        let header = record.attribute(at).unwrap();
        assert_eq!(header.ty, ATTRIBUTE_DATA);
        assert_eq!(header.instance, 3);
        assert_eq!(
            header.form,
            AttributeForm::Resident {
                value_start: at + 0x18,
                value_length: 0x10
            }
        );
        assert!(!header.is_compressed() && !header.is_encrypted() && !header.is_sparse());

        let with = |change: &dyn Fn(&mut Vec<u8>)| {
            let mut changed = record.clone();
            change(&mut changed.data);
            changed.attribute(at)
        };
        // A value that reaches past the attribute.
        assert!(with(&|data| data[at + 0x10] = 0x19).is_err());
        assert!(with(&|data| data[at + 0x14] = 0x28).is_err());
        assert!(with(&|data| data[at + 0x14] = 0x10).is_err());
        // An attribute that reaches past the record, or is shorter than a header.
        assert!(with(&|data| data[at + 5] = 0x04).is_err());
        assert!(with(&|data| data[at + 4] = 0x10).is_err());
        // Past the end of the record.
        assert!(record.attribute(1020).is_err());
        assert!(record.attribute(usize::MAX - 2).is_err());

        // The same bytes as a non-resident attribute are too short for one.
        assert!(with(&|data| data[at + 8] = 1).is_err());
        let non_resident = with(&|data| {
            data[at + 8] = 1;
            data[at + 4] = 0x48;
            data[at + 0x0C..at + 0x0E].copy_from_slice(&0xC001u16.to_le_bytes());
            data[at + 0x10..at + 0x18].copy_from_slice(&5u64.to_le_bytes());
            data[at + 0x18..at + 0x20].copy_from_slice(&9u64.to_le_bytes());
            data[at + 0x22..at + 0x24].copy_from_slice(&4u16.to_le_bytes());
            data[at + 0x28..at + 0x30].copy_from_slice(&0x5000u64.to_le_bytes());
            data[at + 0x30..at + 0x38].copy_from_slice(&0x4321u64.to_le_bytes());
            data[at + 0x38..at + 0x40].copy_from_slice(&0x4000u64.to_le_bytes());
        })
        .unwrap();
        assert!(non_resident.is_compressed());
        assert!(non_resident.is_encrypted());
        assert!(non_resident.is_sparse());
        assert_eq!(
            non_resident.form,
            AttributeForm::NonResident {
                lowest_vcn: 5,
                highest_vcn: 9,
                compression_unit: 4,
                allocated_size: 0x5000,
                data_size: 0x4321,
                initialized_size: 0x4000,
            }
        );
    }
}
