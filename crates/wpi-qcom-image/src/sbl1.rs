//! The SBL1 partition of Bootloader Spec A phones, from `SBL1.cs`.

use std::ops::Deref;

use wpi_bytes::{le, pattern, slice, slice_mut};

use crate::{Error, QualcommPartition, Result};

/// Size of the sector that [`Sbl1::generate_extra_sector`] returns.
const SECTOR_SIZE: usize = 0x200;

/// Number of bytes that are copied from the partition loader table.
const LOADER_TABLE_COPY_SIZE: usize = 0x50;

/// The start of the partition loader table in SBL1.
const LOADER_TABLE_PATTERN: [u8; 44] = [
    0x15, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1B, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x05, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

/// The function that tells whether security is enabled. It ends with the
/// address of the shared memory, which is what the wildcard bytes stand for.
const SHARED_MEMORY_PATTERN: [u8; 16] = [
    0x04, 0x00, 0x9F, 0xE5, 0x28, 0x00, 0xD0, 0xE5, 0x1E, 0xFF, 0x2F, 0xE1, 0xFF, 0xFF, 0xFF, 0xFF,
];
const SHARED_MEMORY_MASK: [u8; 16] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF,
];

/// The code to which the generated code returns.
const RETURN_PATTERN: [u8; 20] = [
    0x01, 0xFF, 0xA0, 0xE3, 0xFF, 0xFF, 0xA0, 0xE1, 0x1C, 0xD0, 0x8D, 0xE2, 0xF0, 0x4F, 0xBD, 0xE8,
    0x1E, 0xFF, 0x2F, 0xE1,
];
const RETURN_MASK: [u8; 20] = [
    0x00, 0xFF, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00,
];

/// The partition header and the code of the extra sector, before the values
/// from SBL1 are filled in.
const SECTOR_CONTENT: [u8; 140] = [
    0x16, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x28, 0xBD, 0x02, 0x00,
    0xD8, 0x01, 0x00, 0x00, 0xD8, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xA0, 0xE3, 0x3C, 0x10, 0x9F, 0xE5,
    0x00, 0x00, 0xC1, 0xE5, 0x38, 0x00, 0x9F, 0xE5, 0x38, 0x10, 0x9F, 0xE5, 0x00, 0x00, 0x81, 0xE5,
    0x34, 0x10, 0x9F, 0xE5, 0x00, 0x00, 0x81, 0xE5, 0x30, 0x00, 0x9F, 0xE5, 0x20, 0x10, 0x9F, 0xE5,
    0x2C, 0x30, 0x9F, 0xE5, 0x00, 0x20, 0x90, 0xE5, 0x00, 0x20, 0x81, 0xE5, 0x04, 0x00, 0x80, 0xE2,
    0x04, 0x10, 0x81, 0xE2, 0x03, 0x00, 0x50, 0xE1, 0xF9, 0xFF, 0xFF, 0xBA, 0x14, 0xF0, 0x9F, 0xE5,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x02, 0x00, 0x90, 0xBF, 0x02, 0x00, 0xD0, 0xBF, 0x02, 0x00,
    0xA0, 0xBD, 0x02, 0x00, 0xA0, 0xBE, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00,
];

/// The partition type GUID that the patched GPT gives to the real SBL2.
const PARTITION_TYPE_GUID: [u8; 16] = [0x74; 16];

/// The SBL1 partition of a phone with Bootloader Spec A.
///
/// It dereferences to its [`QualcommPartition`], so the header values and the
/// root key hash can be read from it directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sbl1 {
    /// The parsed partition. Its header is at [`Sbl1::HEADER_OFFSET`].
    pub partition: QualcommPartition,
}

impl Sbl1 {
    /// Offset of the image header in the SBL1 partition.
    pub const HEADER_OFFSET: u32 = 0x2800;

    /// Parses the content of the SBL1 partition.
    pub fn parse(binary: &[u8]) -> Result<Self> {
        Ok(Self {
            partition: QualcommPartition::parse_at(binary, Self::HEADER_OFFSET)?,
        })
    }

    /// Like [`Self::parse`], but takes ownership of the data and does not copy it.
    pub fn from_vec(binary: Vec<u8>) -> Result<Self> {
        Ok(Self {
            partition: QualcommPartition::from_vec(binary, Self::HEADER_OFFSET)?,
        })
    }

    /// Generates the sector for the `HACK` partition, which the Secure Boot
    /// hack for Bootloader Spec A places in the last sector of SBL1.
    ///
    /// The sector holds a partition header, code that clears the flag for
    /// enabled security, and two changed copies of the start of the partition
    /// loader table of this SBL1. `partition_header` is written over the start
    /// of the sector. The unlock code passes the first 12 bytes of the patched
    /// SBL2 here.
    ///
    /// The values are written in the order of the C# code. A
    /// `partition_header` of more than 0x70 bytes is therefore overwritten in
    /// part, and one of more than 0x200 bytes is an error.
    ///
    /// Returns [`Error::PatternNotFound`] when SBL1 does not hold the
    /// partition loader table or the code that this depends on.
    pub fn generate_extra_sector(&self, partition_header: &[u8]) -> Result<Vec<u8>> {
        let binary = self.partition.binary.as_slice();

        let loader_table_offset = pattern::find_pattern(binary, &LOADER_TABLE_PATTERN, None)
            .ok_or(Error::PatternNotFound("the partition loader table of SBL1"))?;

        let shared_memory_offset =
            pattern::find_pattern(binary, &SHARED_MEMORY_PATTERN, Some(&SHARED_MEMORY_MASK))
                .ok_or(Error::PatternNotFound("the security check of SBL1"))?;
        let found = slice(binary, shared_memory_offset, SHARED_MEMORY_PATTERN.len())?;
        let shared_memory_address = le::read_u32(found, 0x0C)?;
        let global_is_security_enabled_address = shared_memory_address.wrapping_add(0x28);

        let return_offset = pattern::find_pattern(binary, &RETURN_PATTERN, Some(&RETURN_MASK))
            .ok_or(Error::PatternNotFound("the return code of SBL1"))?;
        let return_offset = u32::try_from(return_offset).map_err(|_| Error::TooLarge {
            what: "the offset of the return code of SBL1",
            value: u64::try_from(return_offset).unwrap_or(u64::MAX),
            limit: u64::from(u32::MAX),
        })?;
        let return_address = return_offset
            .wrapping_sub(self.partition.image_offset)
            .wrapping_add(self.partition.image_address);

        let mut sector = vec![0u8; SECTOR_SIZE];
        slice_mut(&mut sector, 0, SECTOR_CONTENT.len())?.copy_from_slice(&SECTOR_CONTENT);

        // Overwrite the first part of the partition header with the header
        // for this model.
        slice_mut(&mut sector, 0, partition_header.len())?.copy_from_slice(partition_header);

        le::write_u32(&mut sector, 0x70, global_is_security_enabled_address)?;
        le::write_u32(&mut sector, 0x88, return_address)?;

        let loader_table = slice(binary, loader_table_offset, LOADER_TABLE_COPY_SIZE)?;

        slice_mut(&mut sector, 0xA0, LOADER_TABLE_COPY_SIZE)?.copy_from_slice(loader_table);
        le::write_u32(&mut sector, 0xA0 + 0x30, 0)?;

        slice_mut(&mut sector, 0xF0, LOADER_TABLE_COPY_SIZE)?.copy_from_slice(loader_table);
        le::write_u32(&mut sector, 0xF0 + 0x2C, 0)?;
        le::write_u32(&mut sector, 0xF0 + 0x38, 0x0002_10F0)?;

        slice_mut(&mut sector, 0x190, PARTITION_TYPE_GUID.len())?
            .copy_from_slice(&PARTITION_TYPE_GUID);

        le::write_u32(&mut sector, 0x1FC, 0x0002_BD28)?;

        Ok(sector)
    }
}

impl Deref for Sbl1 {
    type Target = QualcommPartition;

    fn deref(&self) -> &QualcommPartition {
        &self.partition
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QualcommPartitionHeaderType;

    const TABLE_OFFSET: usize = 0x2900;
    const SHARED_MEMORY_OFFSET: usize = 0x2A00;
    const RETURN_OFFSET: usize = 0x2B00;

    /// The first 12 bytes of an SBL2, as the unlock code passes them.
    const PARTITION_HEADER: [u8; 12] = [
        0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xAB, 0xAC,
    ];

    /// What the C# code generates for `sbl1_image()` and `PARTITION_HEADER`.
    const SECTOR_OF_THE_ORIGINAL: [&str; 16] = [
        "A1A2A3A4A5A6A7A8A9AAABAC28BD0200D8010000D80100000000000000000000",
        "00000000000000000000A0E33C109FE50000C1E538009FE538109FE5000081E5",
        "34109FE5000081E530009FE520109FE52C309FE5002090E5002081E5040080E2",
        "041081E2030050E1F9FFFFBA14F09FE528E00F2A0010020090BF0200D0BF0200",
        "A0BD0200A0BE0200B0A202000000000000000000000000000000000000000000",
        "15000000000000001B0000000000000005000000010000000100000000000000",
        "000000000000000000000000C0C1C2C300000000C8C9CACBCCCDCECFD0D1D2D3",
        "D4D5D6D7D8D9DADBDCDDDEDFE0E1E2E315000000000000001B00000000000000",
        "0500000001000000010000000000000000000000000000000000000000000000",
        "C4C5C6C7C8C9CACBF0100200D0D1D2D3D4D5D6D7D8D9DADBDCDDDEDFE0E1E2E3",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000074747474747474747474747474747474",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000000000000028BD0200",
    ];

    fn put(buffer: &mut [u8], offset: usize, data: &[u8]) {
        buffer[offset..offset + data.len()].copy_from_slice(data);
    }

    /// The 0x50 bytes of the partition loader table: the bytes that are
    /// searched for, and 36 bytes that differ for each SBL1.
    fn loader_table() -> Vec<u8> {
        let mut table = vec![
            0x15, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1B, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ];
        table.extend(0xC0..0xC0 + 36);
        table
    }

    /// The security check with the address 0x2A0FE000 of the shared memory.
    const SHARED_MEMORY_CODE: [u8; 16] = [
        0x04, 0x00, 0x9F, 0xE5, 0x28, 0x00, 0xD0, 0xE5, 0x1E, 0xFF, 0x2F, 0xE1, 0x00, 0xE0, 0x0F,
        0x2A,
    ];

    const RETURN_CODE: [u8; 20] = [
        0x01, 0x0A, 0xA0, 0xE3, 0x05, 0x06, 0xA0, 0xE1, 0x1C, 0xD0, 0x8D, 0xE2, 0xF0, 0x4F, 0xBD,
        0xE8, 0x1E, 0xFF, 0x2F, 0xE1,
    ];

    /// An SBL1 partition with a long header at 0x2800 and the image at 0x2850,
    /// loaded at address 0x2A000.
    fn sbl1_image() -> Vec<u8> {
        let mut binary = vec![0u8; 0x2C00];
        put(
            &mut binary,
            0x2800,
            &[
                0xD1, 0xDC, 0x4B, 0x84, 0x34, 0x10, 0xD7, 0x73, 0x0D, 0x00, 0x00, 0x00, 0xFF, 0xFF,
                0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            ],
        );
        let fields: [u32; 8] = [
            0,
            0x0002_A000,
            0x300,
            0x200,
            0x0002_A200,
            0x100,
            0x0002_A300,
            0,
        ];
        for (i, field) in fields.iter().enumerate() {
            put(&mut binary, 0x2814 + 4 * i, &field.to_le_bytes());
        }
        put(&mut binary, TABLE_OFFSET, &loader_table());
        put(&mut binary, SHARED_MEMORY_OFFSET, &SHARED_MEMORY_CODE);
        put(&mut binary, RETURN_OFFSET, &RETURN_CODE);
        binary
    }

    fn sector_of(binary: &[u8]) -> Result<Vec<u8>> {
        Sbl1::parse(binary)?.generate_extra_sector(&PARTITION_HEADER)
    }

    fn u32_at(sector: &[u8], offset: usize) -> u32 {
        le::read_u32(sector, offset).unwrap()
    }

    #[test]
    fn parses_the_header_at_0x2800() {
        let binary = sbl1_image();
        let sbl1 = Sbl1::parse(&binary).unwrap();
        assert_eq!(sbl1.header_type, QualcommPartitionHeaderType::Long);
        assert_eq!(sbl1.header_offset, 0x2814);
        assert_eq!(sbl1.image_offset, 0x2850);
        assert_eq!(sbl1.image_address, 0x0002_A000);
        assert_eq!(sbl1.image_size, 0x300);
        assert_eq!(sbl1.root_key_hash, None);
        assert_eq!(sbl1.binary, binary);
        assert_eq!(
            sbl1.partition,
            QualcommPartition::parse_at(&binary, 0x2800).unwrap()
        );
        assert_eq!(Sbl1::from_vec(binary.clone()).unwrap(), sbl1);

        // The data has to reach to the end of the header.
        assert!(matches!(
            Sbl1::parse(&binary[..0x2833]),
            Err(Error::Bytes(_))
        ));
        assert!(Sbl1::parse(&binary[..0x2834]).is_ok());
    }

    #[test]
    fn generates_the_sector_of_the_original() {
        let sector = sector_of(&sbl1_image()).unwrap();
        assert_eq!(sector.len(), 0x200);
        for (row, expected) in SECTOR_OF_THE_ORIGINAL.iter().enumerate() {
            assert_eq!(
                wpi_bytes::hex::encode_upper(&sector[row * 0x20..(row + 1) * 0x20], ""),
                *expected,
                "offset {:#x}",
                row * 0x20
            );
        }
    }

    #[test]
    fn values_from_sbl1_are_filled_in() {
        let sector = sector_of(&sbl1_image()).unwrap();
        let table = loader_table();

        assert_eq!(sector[..12], PARTITION_HEADER);
        assert_eq!(sector[12..0x70], SECTOR_CONTENT[12..0x70]);
        // The address of the shared memory plus 0x28.
        assert_eq!(u32_at(&sector, 0x70), 0x2A0F_E028);
        assert_eq!(sector[0x74..0x88], SECTOR_CONTENT[0x74..0x88]);
        // The address of the return code: 0x2B00 - 0x2850 + 0x2A000.
        assert_eq!(u32_at(&sector, 0x88), 0x0002_A2B0);

        // Two copies of the table, each with other values replaced.
        assert_eq!(sector[0xA0..0xD0], table[..0x30]);
        assert_eq!(u32_at(&sector, 0xD0), 0);
        assert_eq!(sector[0xD4..0xF0], table[0x34..]);

        assert_eq!(sector[0xF0..0x11C], table[..0x2C]);
        assert_eq!(u32_at(&sector, 0x11C), 0);
        assert_eq!(sector[0x120..0x128], table[0x30..0x38]);
        assert_eq!(u32_at(&sector, 0x128), 0x0002_10F0);
        assert_eq!(sector[0x12C..0x140], table[0x3C..]);

        assert_eq!(sector[0x140..0x190], [0u8; 0x50]);
        assert_eq!(sector[0x190..0x1A0], [0x74u8; 16]);
        assert_eq!(sector[0x1A0..0x1FC], [0u8; 0x5C]);
        assert_eq!(u32_at(&sector, 0x1FC), 0x0002_BD28);
    }

    #[test]
    fn partition_header_replaces_the_start_of_the_sector() {
        let sbl1 = Sbl1::parse(&sbl1_image()).unwrap();

        let without = sbl1.generate_extra_sector(&[]).unwrap();
        assert_eq!(without[..0x70], SECTOR_CONTENT[..0x70]);
        assert_eq!(without[..12], [0x16, 0, 0, 0, 0x03, 0, 0, 0, 0x28, 0, 0, 0]);

        // The values from SBL1 are written after the header, over it.
        let sector = sbl1.generate_extra_sector(&[0xEE; 0x200]).unwrap();
        assert_eq!(sector[..0x70], [0xEE; 0x70]);
        assert_eq!(u32_at(&sector, 0x70), 0x2A0F_E028);
        assert_eq!(sector[0x74..0x88], [0xEE; 0x14]);
        assert_eq!(u32_at(&sector, 0x88), 0x0002_A2B0);
        assert_eq!(sector[0x8C..0xA0], [0xEE; 0x14]);
        assert_eq!(sector[0xA0..0x140], without[0xA0..0x140]);
        assert_eq!(sector[0x140..0x190], [0xEE; 0x50]);
        assert_eq!(sector[0x190..0x1A0], [0x74; 16]);
        assert_eq!(sector[0x1A0..0x1FC], [0xEE; 0x5C]);
        assert_eq!(u32_at(&sector, 0x1FC), 0x0002_BD28);

        assert!(matches!(
            sbl1.generate_extra_sector(&[0xEE; 0x201]),
            Err(Error::Bytes(_))
        ));
    }

    #[test]
    fn every_pattern_has_to_be_there() {
        let missing = |offset: usize| {
            let mut binary = sbl1_image();
            binary[offset] ^= 0x01;
            match sector_of(&binary) {
                Err(Error::PatternNotFound(what)) => what,
                other => panic!("unexpected result: {other:?}"),
            }
        };
        assert_eq!(missing(TABLE_OFFSET), "the partition loader table of SBL1");
        assert_eq!(missing(SHARED_MEMORY_OFFSET), "the security check of SBL1");
        assert_eq!(missing(RETURN_OFFSET), "the return code of SBL1");
    }

    #[test]
    fn only_the_wildcard_bytes_of_a_pattern_may_differ() {
        let wildcards = [
            (TABLE_OFFSET, 44, &[][..]),
            (SHARED_MEMORY_OFFSET, 16, &[12, 13, 14, 15][..]),
            (RETURN_OFFSET, 20, &[1, 4, 5][..]),
        ];
        for (offset, length, wildcards) in wildcards {
            for position in 0..length {
                let mut binary = sbl1_image();
                binary[offset + position] ^= 0x80;
                let result = sector_of(&binary);
                if wildcards.contains(&position) {
                    assert!(result.is_ok(), "offset {offset:#x}, position {position}");
                } else {
                    assert!(
                        matches!(result, Err(Error::PatternNotFound(_))),
                        "offset {offset:#x}, position {position}"
                    );
                }
            }
        }
    }

    #[test]
    fn wildcard_bytes_end_up_in_the_sector() {
        let mut binary = sbl1_image();
        put(
            &mut binary,
            SHARED_MEMORY_OFFSET + 12,
            &0xFFFF_FFF0u32.to_le_bytes(),
        );
        let sector = sector_of(&binary).unwrap();
        // The addition wraps.
        assert_eq!(u32_at(&sector, 0x70), 0x18);
    }

    #[test]
    fn first_occurrence_of_a_pattern_is_used() {
        let mut binary = sbl1_image();
        // Earlier occurrences, before the header.
        let mut table = loader_table();
        table[0x40] = 0x99;
        put(&mut binary, 0x100, &table);
        let mut shared_memory_code = SHARED_MEMORY_CODE;
        shared_memory_code[12..].copy_from_slice(&0x1000_0000u32.to_le_bytes());
        put(&mut binary, 0x200, &shared_memory_code);
        put(&mut binary, 0x300, &RETURN_CODE);

        let sector = sector_of(&binary).unwrap();
        assert_eq!(u32_at(&sector, 0x70), 0x1000_0028);
        // 0x300 - 0x2850 + 0x2A000, in wrapping arithmetic.
        assert_eq!(u32_at(&sector, 0x88), 0x0002_7AB0);
        assert_eq!(sector[0xA0 + 0x40], 0x99);
        assert_eq!(sector[0xF0 + 0x40], 0x99);
    }

    #[test]
    fn table_that_is_cut_off_is_an_error() {
        let mut binary = sbl1_image();
        binary[TABLE_OFFSET] = 0;

        // The bytes that are searched for fit, the 0x50 bytes to copy do not.
        let end = binary.len();
        put(&mut binary, end - 0x4F, &loader_table()[..0x4F]);
        assert!(matches!(sector_of(&binary), Err(Error::Bytes(_))));

        binary.push(0);
        assert!(sector_of(&binary).is_ok());
    }
}
