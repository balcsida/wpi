//! GUID partition table reading, editing and rebuilding for Lumia phones.
//!
//! Ported from `GPT.cs` of WPinternals,
//! Copyright (c) 2018, Rene Lergner - @Heathcliff74xda, MIT licensed.
//!
//! [`Gpt`] works on the raw sectors that hold the GPT header and the
//! partition table, as read from a phone or from an FFU image. It keeps the
//! partitions as a list that can be edited, and [`Gpt::rebuild`] writes the
//! list back into the sectors and fixes both checksums.

mod error;
mod merge;
mod partition;
mod xml;

use wpi_bytes::checksum::crc32;
use wpi_bytes::{Guid, le, pattern, slice, slice_mut, text};

pub use error::{Error, Result};
pub use merge::{ArchiveEntry, merge_partitions};
pub use partition::Partition;
pub use xml::{partitions_from_xml, partitions_to_xml};

use partition::names_equal;

/// The partitions that have a `BACKUP_` twin on Bootloader Spec A phones.
const BACKED_UP_PARTITIONS: [&str; 7] = ["SBL1", "SBL2", "SBL3", "UEFI", "TZ", "RPM", "WINSECAPP"];

/// The highest last sector that a Lumia V1 programmer accepts for these partitions.
const BACKUP_SECTOR_LIMIT: u64 = 0xF400;

/// A GUID partition table inside a buffer of raw sectors.
#[derive(Debug, Clone)]
pub struct Gpt {
    buffer: Vec<u8>,
    header_offset: usize,
    header_size: u32,
    table_offset: usize,
    table_size: usize,
    entry_size: usize,
    max_partitions: u32,
    first_usable_sector: u64,
    last_usable_sector: u64,
    /// The partitions in table order. Call [`Gpt::rebuild`] after editing.
    pub partitions: Vec<Partition>,
    /// Set by the editing methods when the table differs from what was read.
    pub has_changed: bool,
}

impl Gpt {
    /// Reads the GPT from `buffer`.
    ///
    /// The buffer has to hold the GPT header and the partition table that
    /// follows it one sector later. It may start at the header (sector 1 of
    /// the disk) or before it (sector 0): the header is found by its
    /// signature. The table ends at the first entry without a name.
    pub fn parse(buffer: Vec<u8>) -> Result<Self> {
        let header_offset =
            pattern::find_ascii(&buffer, "EFI PART").ok_or(Error::SignatureNotFound)?;
        let header_size = le::read_u32(&buffer, header_offset + 0x0C)?;
        let table_offset = header_offset + 0x200;
        let first_usable_sector = le::read_u64(&buffer, header_offset + 0x28)?;
        let last_usable_sector = le::read_u64(&buffer, header_offset + 0x30)?;
        let max_partitions = le::read_u32(&buffer, header_offset + 0x50)?;
        let entry_size = le::read_u32(&buffer, header_offset + 0x54)?;

        let table_size = u64::from(max_partitions) * u64::from(entry_size);
        if table_offset as u64 + table_size > buffer.len() as u64 {
            return Err(Error::TableExceedsBuffer);
        }
        let table_size = table_size as usize;
        let entry_size = entry_size as usize;

        let mut partitions = Vec::new();
        let mut offset = table_offset;
        while offset < table_offset + table_size {
            let name = text::read_utf16le(&buffer, offset + 0x38, 0x48)?;
            let name = name.trim_end_matches(['\0', ' ']);
            if name.is_empty() {
                break;
            }

            let mut partition = Partition::with_sectors(
                name,
                le::read_u64(&buffer, offset + 0x20)?,
                le::read_u64(&buffer, offset + 0x28)?,
            );
            partition.partition_type_guid = Guid::read(&buffer, offset)?;
            partition.partition_guid = Guid::read(&buffer, offset + 0x10)?;
            partition.attributes = le::read_u64(&buffer, offset + 0x30)?;
            partitions.push(partition);

            offset += entry_size;
        }

        Ok(Gpt {
            buffer,
            header_offset,
            header_size,
            table_offset,
            table_size,
            entry_size,
            max_partitions,
            first_usable_sector,
            last_usable_sector,
            partitions,
            has_changed: false,
        })
    }

    /// The raw sectors. They reflect the partition list as of the last [`Gpt::rebuild`].
    pub fn buffer(&self) -> &[u8] {
        &self.buffer
    }

    /// Returns the raw sectors, as of the last [`Gpt::rebuild`].
    pub fn into_buffer(self) -> Vec<u8> {
        self.buffer
    }

    /// Offset of the GPT header inside the buffer.
    pub fn header_offset(&self) -> usize {
        self.header_offset
    }

    /// First sector that partitions may use, from the header.
    pub fn first_usable_sector(&self) -> u64 {
        self.first_usable_sector
    }

    /// Last sector that partitions may use, from the header.
    pub fn last_usable_sector(&self) -> u64 {
        self.last_usable_sector
    }

    /// Number of entries the partition table has room for.
    pub fn max_partitions(&self) -> u32 {
        self.max_partitions
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.partitions
            .iter()
            .position(|p| names_equal(&p.name, name))
    }

    fn position_exact(&self, name: &str) -> Option<usize> {
        self.partitions.iter().position(|p| p.name == name)
    }

    /// Finds a partition by name, ignoring case.
    pub fn partition(&self, name: &str) -> Option<&Partition> {
        self.position(name).map(|index| &self.partitions[index])
    }

    /// Finds a partition by name, ignoring case, for editing.
    pub fn partition_mut(&mut self, name: &str) -> Option<&mut Partition> {
        self.position(name).map(|index| &mut self.partitions[index])
    }

    /// Applies the Secure Boot hack for Bootloader Spec A and rebuilds.
    ///
    /// The last sector of SBL1 becomes a partition named HACK that takes over
    /// the GUIDs of SBL2, and SBL2 gets GUIDs that the boot ROM does not look
    /// for. The first-stage loader then loads the HACK sector as if it was SBL2.
    /// Applying it twice changes nothing.
    pub fn insert_hack(&mut self) -> Result<&[u8]> {
        let (Some(sbl1), Some(sbl2)) = (self.position_exact("SBL1"), self.position_exact("SBL2"))
        else {
            return Err(Error::MissingSbl);
        };

        if self.position_exact("HACK").is_none() {
            let sbl1_last = self.partitions[sbl1].last_sector();
            let mut hack = Partition::with_sectors("HACK", sbl1_last, sbl1_last);
            hack.attributes = self.partitions[sbl2].attributes;
            hack.partition_type_guid = self.partitions[sbl2].partition_type_guid;
            hack.partition_guid = self.partitions[sbl2].partition_guid;
            self.partitions.push(hack);

            self.partitions[sbl1].set_last_sector(sbl1_last.wrapping_sub(1));

            let marker = Guid::from_bytes([0x74; 16]);
            self.partitions[sbl2].partition_type_guid = marker;
            self.partitions[sbl2].partition_guid = marker;
        }

        self.has_changed = true;
        self.rebuild()
    }

    /// Undoes [`Gpt::insert_hack`] and rebuilds.
    pub fn remove_hack(&mut self) -> Result<&[u8]> {
        let (Some(sbl1), Some(sbl2)) = (self.position_exact("SBL1"), self.position_exact("SBL2"))
        else {
            return Err(Error::MissingSbl);
        };

        if let Some(hack) = self.position_exact("HACK") {
            self.partitions[sbl2].partition_type_guid = self.partitions[hack].partition_type_guid;
            self.partitions[sbl2].partition_guid = self.partitions[hack].partition_guid;

            let sbl1_last = self.partitions[sbl1].last_sector();
            self.partitions[sbl1].set_last_sector(sbl1_last.wrapping_add(1));

            // Removed last, so that the indexes above stay valid.
            self.partitions.remove(hack);
        }

        self.has_changed = true;
        self.rebuild()
    }

    /// Writes the partition list into the buffer and updates the checksums
    /// of the table and the header. Returns the buffer.
    ///
    /// Only the partition entries and the two checksums are written. Other
    /// header fields, and a backup GPT, are left as they are.
    pub fn rebuild(&mut self) -> Result<&[u8]> {
        if self.partitions.len() > self.max_partitions as usize {
            return Err(Error::TooManyPartitions {
                count: self.partitions.len(),
                max: self.max_partitions,
            });
        }

        slice_mut(&mut self.buffer, self.table_offset, self.table_size)?.fill(0);

        let mut offset = self.table_offset;
        for partition in &self.partitions {
            partition
                .partition_type_guid
                .write(&mut self.buffer, offset)?;
            partition
                .partition_guid
                .write(&mut self.buffer, offset + 0x10)?;
            le::write_u64(&mut self.buffer, offset + 0x20, partition.first_sector())?;
            le::write_u64(&mut self.buffer, offset + 0x28, partition.last_sector())?;
            le::write_u64(&mut self.buffer, offset + 0x30, partition.attributes)?;
            text::write_utf16le(&mut self.buffer, offset + 0x38, &partition.name, Some(0x48))?;
            offset += self.entry_size;
        }

        let table_crc = crc32(slice(&self.buffer, self.table_offset, self.table_size)?);
        le::write_u32(&mut self.buffer, self.header_offset + 0x58, table_crc)?;

        le::write_u32(&mut self.buffer, self.header_offset + 0x10, 0)?;
        let header_crc = crc32(slice(
            &self.buffer,
            self.header_offset,
            self.header_size as usize,
        )?);
        le::write_u32(&mut self.buffer, self.header_offset + 0x10, header_crc)?;

        Ok(&self.buffer)
    }

    /// Merges a partition list into the table and rebuilds. See [`merge_partitions`].
    pub fn merge_partitions(
        &mut self,
        new_partitions: Vec<Partition>,
        round_to_chunks: bool,
        archive: Option<&[ArchiveEntry]>,
        new_guid: &mut dyn FnMut() -> Guid,
    ) -> Result<()> {
        if merge_partitions(
            &mut self.partitions,
            new_partitions,
            round_to_chunks,
            archive,
            new_guid,
        )? {
            self.has_changed = true;
        }
        self.rebuild()?;
        Ok(())
    }

    /// Puts the boot partitions back in front of their `BACKUP_` twins.
    ///
    /// On Bootloader Spec A phones a partition and its backup can have
    /// swapped places. A Lumia V1 programmer only flashes below a fixed
    /// sector, so the partitions that get flashed have to be the ones that lie
    /// first. Does not rebuild.
    ///
    /// Fails when one of SBL1, SBL2, SBL3, UEFI, TZ, RPM and WINSECAPP is
    /// missing or still ends beyond the limit. Swaps that were done before
    /// the failure stay in the list.
    pub fn restore_backup_partitions(&mut self) -> Result<()> {
        for name in BACKED_UP_PARTITIONS {
            let revise = self.position(name);
            let backup = self.position(&format!("BACKUP_{name}"));

            if let (Some(revise), Some(backup)) = (revise, backup)
                && self.partitions[revise].first_sector() > self.partitions[backup].first_sector()
            {
                let original_first = self.partitions[revise].first_sector();
                let original_last = self.partitions[revise].last_sector();
                let backup_first = self.partitions[backup].first_sector();
                let backup_last = self.partitions[backup].last_sector();

                self.partitions[revise].set_first_sector(backup_first);
                self.partitions[revise].set_last_sector(backup_last);
                self.partitions[backup].set_first_sector(original_first);
                self.partitions[backup].set_last_sector(original_last);

                self.has_changed = true;
            }

            // The C# code dereferences the partition here without a check.
            let revise = revise.ok_or_else(|| Error::MissingPartition(name.to_owned()))?;
            if self.partitions[revise].last_sector() >= BACKUP_SECTOR_LIMIT {
                return Err(Error::BackupLayoutUnsupported(name.to_owned()));
            }
        }
        Ok(())
    }

    /// The partition list as `Partitions.xml` text.
    pub fn to_xml(&self) -> String {
        partitions_to_xml(&self.partitions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECTOR: usize = 0x200;

    struct Entry {
        name: &'static str,
        first: u64,
        last: u64,
        id: u8,
    }

    /// Builds sectors 1..=0x21 of a disk: the GPT header and a 128-entry table.
    fn build(entries: &[Entry]) -> Vec<u8> {
        let mut buf = vec![0u8; 0x21 * SECTOR];
        buf[..8].copy_from_slice(b"EFI PART");
        le::write_u32(&mut buf, 0x08, 0x0001_0000).unwrap();
        le::write_u32(&mut buf, 0x0C, 0x5C).unwrap();
        le::write_u64(&mut buf, 0x18, 1).unwrap();
        le::write_u64(&mut buf, 0x28, 0x22).unwrap();
        le::write_u64(&mut buf, 0x30, 0xE7_2FDE).unwrap();
        le::write_u64(&mut buf, 0x48, 2).unwrap();
        le::write_u32(&mut buf, 0x50, 0x80).unwrap();
        le::write_u32(&mut buf, 0x54, 0x80).unwrap();

        for (i, entry) in entries.iter().enumerate() {
            let offset = SECTOR + i * 0x80;
            Guid::from_bytes([entry.id | 0x80; 16])
                .write(&mut buf, offset)
                .unwrap();
            Guid::from_bytes([entry.id; 16])
                .write(&mut buf, offset + 0x10)
                .unwrap();
            le::write_u64(&mut buf, offset + 0x20, entry.first).unwrap();
            le::write_u64(&mut buf, offset + 0x28, entry.last).unwrap();
            le::write_u64(&mut buf, offset + 0x30, u64::from(entry.id) << 48).unwrap();
            text::write_utf16le(&mut buf, offset + 0x38, entry.name, Some(0x48)).unwrap();
        }

        let table_crc = crc32(&buf[SECTOR..SECTOR + 0x4000]);
        le::write_u32(&mut buf, 0x58, table_crc).unwrap();
        let header_crc = crc32(&buf[..0x5C]);
        le::write_u32(&mut buf, 0x10, header_crc).unwrap();
        buf
    }

    fn spec_a() -> Vec<u8> {
        build(&[
            Entry {
                name: "DPP",
                first: 0x1000,
                last: 0x4FFF,
                id: 1,
            },
            Entry {
                name: "SBL1",
                first: 0x5000,
                last: 0x5BFF,
                id: 2,
            },
            Entry {
                name: "SBL2",
                first: 0x5C00,
                last: 0x67FF,
                id: 3,
            },
            Entry {
                name: "SBL3",
                first: 0x6800,
                last: 0x77FF,
                id: 4,
            },
            Entry {
                name: "UEFI",
                first: 0x7800,
                last: 0x8BFF,
                id: 5,
            },
            Entry {
                name: "RPM",
                first: 0x8C00,
                last: 0x8FFF,
                id: 6,
            },
            Entry {
                name: "TZ",
                first: 0x9000,
                last: 0x97FF,
                id: 7,
            },
            Entry {
                name: "WINSECAPP",
                first: 0x9800,
                last: 0x9FFF,
                id: 8,
            },
            Entry {
                name: "BACKUP_SBL1",
                first: 0xA000,
                last: 0xABFF,
                id: 9,
            },
            Entry {
                name: "BACKUP_SBL2",
                first: 0xAC00,
                last: 0xB7FF,
                id: 10,
            },
            Entry {
                name: "MainOS",
                first: 0x10_0000,
                last: 0x50_0000,
                id: 11,
            },
        ])
    }

    #[test]
    fn parses_header_and_entries() {
        let gpt = Gpt::parse(spec_a()).unwrap();
        assert_eq!(gpt.header_offset(), 0);
        assert_eq!(gpt.first_usable_sector(), 0x22);
        assert_eq!(gpt.last_usable_sector(), 0xE7_2FDE);
        assert_eq!(gpt.max_partitions(), 0x80);
        assert_eq!(gpt.partitions.len(), 11);
        assert!(!gpt.has_changed);

        let sbl2 = gpt.partition("sbl2").unwrap();
        assert_eq!(sbl2.name, "SBL2");
        assert_eq!(sbl2.first_sector(), 0x5C00);
        assert_eq!(sbl2.last_sector(), 0x67FF);
        assert_eq!(sbl2.partition_guid, Guid::from_bytes([3; 16]));
        assert_eq!(sbl2.partition_type_guid, Guid::from_bytes([0x83; 16]));
        assert_eq!(sbl2.attributes, 3 << 48);
        assert!(gpt.partition("HACK").is_none());
    }

    #[test]
    fn finds_the_header_after_a_protective_mbr() {
        let mut disk = vec![0u8; SECTOR];
        disk.extend_from_slice(&spec_a());
        let gpt = Gpt::parse(disk).unwrap();
        assert_eq!(gpt.header_offset(), SECTOR);
        assert_eq!(gpt.partitions.len(), 11);
    }

    #[test]
    fn rejects_bad_data() {
        assert!(matches!(
            Gpt::parse(vec![0u8; 0x4200]),
            Err(Error::SignatureNotFound)
        ));

        // Header says 128 entries, but the table is cut short.
        let mut short = spec_a();
        short.truncate(0x2000);
        assert!(matches!(Gpt::parse(short), Err(Error::TableExceedsBuffer)));

        // A header right at the end of the data.
        let mut tail = vec![0u8; 0x100];
        tail.extend_from_slice(b"EFI PART");
        assert!(matches!(Gpt::parse(tail), Err(Error::Bytes(_))));

        // Entry size and count that overflow 32 bits.
        let mut huge = spec_a();
        le::write_u32(&mut huge, 0x50, u32::MAX).unwrap();
        le::write_u32(&mut huge, 0x54, u32::MAX).unwrap();
        assert!(matches!(Gpt::parse(huge), Err(Error::TableExceedsBuffer)));
    }

    #[test]
    fn rebuild_of_an_unchanged_table_is_identical() {
        let original = spec_a();
        let mut gpt = Gpt::parse(original.clone()).unwrap();
        assert_eq!(gpt.rebuild().unwrap(), &original[..]);
    }

    #[test]
    fn rebuild_writes_entries_and_checksums() {
        let mut gpt = Gpt::parse(spec_a()).unwrap();
        gpt.partition_mut("MainOS")
            .unwrap()
            .set_last_sector(0x60_0000);
        gpt.partitions.retain(|p| p.name != "RPM");
        let rebuilt = gpt.rebuild().unwrap().to_vec();

        assert_eq!(
            le::read_u32(&rebuilt, 0x58).unwrap(),
            crc32(&rebuilt[SECTOR..SECTOR + 0x4000])
        );
        let mut header = rebuilt[..0x5C].to_vec();
        header[0x10..0x14].fill(0);
        assert_eq!(le::read_u32(&rebuilt, 0x10).unwrap(), crc32(&header));

        let reparsed = Gpt::parse(rebuilt).unwrap();
        assert_eq!(reparsed.partitions, gpt.partitions);
        assert_eq!(reparsed.partitions.len(), 10);
        assert_eq!(
            reparsed.partition("MainOS").unwrap().last_sector(),
            0x60_0000
        );
    }

    #[test]
    fn rebuild_refuses_more_partitions_than_the_table_holds() {
        let mut gpt = Gpt::parse(spec_a()).unwrap();
        for i in 0..200u64 {
            gpt.partitions
                .push(Partition::with_sectors(format!("P{i}"), i, i));
        }
        assert!(matches!(
            gpt.rebuild(),
            Err(Error::TooManyPartitions {
                count: 211,
                max: 128
            })
        ));
    }

    #[test]
    fn hack_moves_the_sbl2_guids_to_the_last_sector_of_sbl1() {
        let original = spec_a();
        let mut gpt = Gpt::parse(original.clone()).unwrap();
        let patched = gpt.insert_hack().unwrap().to_vec();
        assert!(gpt.has_changed);

        let reparsed = Gpt::parse(patched.clone()).unwrap();
        assert_eq!(reparsed.partitions.len(), 12);
        let hack = reparsed.partitions.last().unwrap();
        assert_eq!(hack.name, "HACK");
        assert_eq!(hack.first_sector(), 0x5BFF);
        assert_eq!(hack.last_sector(), 0x5BFF);
        assert_eq!(hack.partition_guid, Guid::from_bytes([3; 16]));
        assert_eq!(hack.partition_type_guid, Guid::from_bytes([0x83; 16]));
        assert_eq!(hack.attributes, 3 << 48);
        assert_eq!(reparsed.partition("SBL1").unwrap().last_sector(), 0x5BFE);
        let sbl2 = reparsed.partition("SBL2").unwrap();
        assert_eq!(sbl2.partition_guid, Guid::from_bytes([0x74; 16]));
        assert_eq!(sbl2.partition_type_guid, Guid::from_bytes([0x74; 16]));

        // A second insert changes nothing.
        assert_eq!(gpt.insert_hack().unwrap(), &patched[..]);

        // Removing it restores the original bytes.
        assert_eq!(gpt.remove_hack().unwrap(), &original[..]);
        assert_eq!(gpt.partitions.len(), 11);
        // And removing it again changes nothing.
        assert_eq!(gpt.remove_hack().unwrap(), &original[..]);
    }

    #[test]
    fn hack_needs_sbl1_and_sbl2() {
        let mut gpt = Gpt::parse(build(&[Entry {
            name: "SBL1",
            first: 1,
            last: 2,
            id: 1,
        }]))
        .unwrap();
        assert!(matches!(gpt.insert_hack(), Err(Error::MissingSbl)));
        assert!(matches!(gpt.remove_hack(), Err(Error::MissingSbl)));
    }

    #[test]
    fn backup_partitions_are_swapped_back() {
        let mut gpt = Gpt::parse(spec_a()).unwrap();
        // Simulate a phone where SBL1 and its backup have changed places.
        gpt.partition_mut("SBL1").unwrap().set_first_sector(0xA000);
        gpt.partition_mut("SBL1").unwrap().set_last_sector(0xABFF);
        gpt.partition_mut("BACKUP_SBL1")
            .unwrap()
            .set_first_sector(0x5000);
        gpt.partition_mut("BACKUP_SBL1")
            .unwrap()
            .set_last_sector(0x5BFF);

        gpt.restore_backup_partitions().unwrap();
        assert!(gpt.has_changed);
        assert_eq!(gpt.partition("SBL1").unwrap().first_sector(), 0x5000);
        assert_eq!(gpt.partition("SBL1").unwrap().last_sector(), 0x5BFF);
        assert_eq!(gpt.partition("BACKUP_SBL1").unwrap().first_sector(), 0xA000);
        assert_eq!(gpt.partition("BACKUP_SBL1").unwrap().last_sector(), 0xABFF);
        // SBL2 was already in front of its backup.
        assert_eq!(gpt.partition("SBL2").unwrap().first_sector(), 0x5C00);
    }

    #[test]
    fn backup_restore_reports_what_it_cannot_handle() {
        let mut gpt = Gpt::parse(spec_a()).unwrap();
        gpt.restore_backup_partitions().unwrap();
        assert!(!gpt.has_changed);

        gpt.partition_mut("TZ").unwrap().set_last_sector(0xF400);
        assert!(matches!(
            gpt.restore_backup_partitions(),
            Err(Error::BackupLayoutUnsupported(name)) if name == "TZ"
        ));

        let mut gpt = Gpt::parse(spec_a()).unwrap();
        gpt.partitions.retain(|p| p.name != "SBL3");
        assert!(matches!(
            gpt.restore_backup_partitions(),
            Err(Error::MissingPartition(name)) if name == "SBL3"
        ));
    }

    #[test]
    fn merge_rebuilds_the_buffer() {
        let mut gpt = Gpt::parse(spec_a()).unwrap();
        let mut moved = Partition::named("MainOS");
        moved.partition_guid = Guid::from_bytes([0xAA; 16]);
        gpt.merge_partitions(vec![moved], false, None, &mut || unreachable!())
            .unwrap();
        assert!(gpt.has_changed);

        let reparsed = Gpt::parse(gpt.into_buffer()).unwrap();
        assert_eq!(
            reparsed.partition("MainOS").unwrap().partition_guid,
            Guid::from_bytes([0xAA; 16])
        );
    }

    #[test]
    fn names_are_trimmed_and_cut_to_the_field() {
        let mut gpt = Gpt::parse(spec_a()).unwrap();
        let long_name = "N".repeat(40);
        gpt.partitions[0].name = long_name.clone();
        gpt.partitions[1].name = "Padded  ".to_owned();
        let reparsed = Gpt::parse(gpt.rebuild().unwrap().to_vec()).unwrap();
        assert_eq!(reparsed.partitions[0].name, long_name[..36]);
        assert_eq!(reparsed.partitions[1].name, "Padded");
    }
}
