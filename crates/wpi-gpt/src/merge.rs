//! Merging a partition list into an existing partition table.
//!
//! This is `GPT.MergePartitions` of the C# code. It is used when a custom ROM
//! or a `Partitions.xml` changes the layout of the phone.

use wpi_bytes::Guid;

use crate::partition::names_equal;
use crate::{Error, Partition, Result};

/// A partition image inside the archive that is going to be flashed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// File name of the entry without its folder, for example `MainOS.bin`.
    /// An entry belongs to a partition when the name equals the partition
    /// name or starts with the partition name and a dot, ignoring case.
    pub name: String,
    /// Size in bytes of the image once it is decompressed.
    pub size: u64,
}

impl ArchiveEntry {
    fn sectors(&self) -> u64 {
        self.size / 0x200
    }
}

fn find_entry<'a>(archive: &'a [ArchiveEntry], partition_name: &str) -> Option<&'a ArchiveEntry> {
    let prefix = format!("{partition_name}.").to_lowercase();
    archive.iter().find(|entry| {
        names_equal(&entry.name, partition_name) || entry.name.to_lowercase().starts_with(&prefix)
    })
}

fn position(partitions: &[Partition], name: &str) -> Option<usize> {
    partitions.iter().position(|p| names_equal(&p.name, name))
}

fn round_up_to_chunk(sector: u64, round_to_chunks: bool) -> u64 {
    if round_to_chunks {
        sector.checked_next_multiple_of(0x100).unwrap_or(sector)
    } else {
        sector
    }
}

/// A partition that is in the list but has no image: it keeps its place.
fn pin_to_current(new: &mut Partition, current: &[Partition]) -> Result<()> {
    match position(current, &new.name) {
        None => {
            if new.last_sector() == 0 {
                return Err(Error::UnknownLength(new.name.clone()));
            }
        }
        Some(index) => {
            let old = &current[index];
            if new.first_sector() != 0 && new.first_sector() != old.first_sector() {
                return Err(Error::IncorrectLocation(new.name.clone()));
            }
            if new.last_sector() != 0 && new.last_sector() != old.last_sector() {
                return Err(Error::IncorrectLength(new.name.clone()));
            }
            new.set_first_sector(old.first_sector());
            new.set_last_sector(old.last_sector());
        }
    }
    Ok(())
}

/// Merges `new_partitions` into `partitions`.
///
/// `archive` lists the partition images that will be flashed along, if any.
/// With `round_to_chunks`, partitions that are placed at the end start on a
/// 0x100-sector boundary. `new_guid` supplies a GUID for a partition that
/// ends up without one.
///
/// Returns whether the table changed.
///
/// # Difference from the C# code
///
/// Since the conversion to .NET 5, `GPT.MergePartitions` replaces the unique
/// GUID and the type GUID of every merged partition with a random GUID,
/// because two `== null` tests became `!= Guid.Empty`. That loses the type
/// GUIDs that boot loaders use to find partitions. This function does what
/// the original code meant: a GUID from the new list is taken over when it is
/// set, and only a partition that still has no GUID gets a new one.
pub fn merge_partitions(
    partitions: &mut Vec<Partition>,
    mut new_partitions: Vec<Partition>,
    round_to_chunks: bool,
    archive: Option<&[ArchiveEntry]>,
    new_guid: &mut dyn FnMut() -> Guid,
) -> Result<bool> {
    let mut changed = false;

    // Give every new partition a location and a length.
    for new in &mut new_partitions {
        match archive.and_then(|archive| find_entry(archive, &new.name)) {
            None => pin_to_current(new, partitions)?,
            Some(entry) => {
                if new.last_sector() == 0 {
                    new.set_size_in_sectors(entry.sectors());
                } else if new.size_in_sectors() != entry.sectors() {
                    return Err(Error::InconsistentLength(new.name.clone()));
                }
            }
        }
    }

    // Partitions at the end of the disk that have an image and no fixed place
    // in the new list are taken out and appended again later.
    let mut dynamic: Vec<Partition> = Vec::new();
    if let Some(archive) = archive {
        let mut order: Vec<usize> = (0..partitions.len()).collect();
        order.sort_by_key(|&index| partitions[index].first_sector());

        let mut removed: Vec<usize> = Vec::new();
        for &index in order.iter().rev() {
            let old = &partitions[index];
            if find_entry(archive, &old.name).is_none() {
                break;
            }
            match position(&new_partitions, &old.name) {
                Some(new_index) if new_partitions[new_index].first_sector() != 0 => break,
                _ => {
                    dynamic.insert(0, old.clone());
                    removed.push(index);
                }
            }
        }
        removed.sort_unstable();
        for index in removed.into_iter().rev() {
            partitions.remove(index);
        }
    }

    let lowest_sector = position(partitions, "DPP")
        .map(|index| partitions[index].last_sector().wrapping_add(1))
        .unwrap_or(0);

    for new in &new_partitions {
        if dynamic.iter().any(|p| names_equal(&p.name, &new.name)) {
            continue;
        }

        if new.first_sector() < lowest_sector {
            return Err(Error::BeforeDpp(new.name.clone()));
        }

        let mut index = match position(partitions, &new.name) {
            Some(index) => index,
            None => {
                partitions.push(Partition::named(new.name.clone()));
                changed = true;
                partitions.len() - 1
            }
        };

        {
            let current = &mut partitions[index];
            if new.first_sector() != 0 && new.first_sector() != current.first_sector() {
                current.set_first_sector(new.first_sector());
                changed = true;
            }
            if new.last_sector() != 0 && new.last_sector() != current.last_sector() {
                current.set_last_sector(new.last_sector());
                changed = true;
            }
            if new.attributes != 0 && new.attributes != current.attributes {
                current.attributes = new.attributes;
                changed = true;
            }

            if !new.partition_guid.is_empty() && new.partition_guid != current.partition_guid {
                current.partition_guid = new.partition_guid;
                changed = true;
            }
            if current.partition_guid.is_empty() {
                current.partition_guid = new_guid();
                changed = true;
            }

            if !new.partition_type_guid.is_empty()
                && new.partition_type_guid != current.partition_type_guid
            {
                current.partition_type_guid = new.partition_type_guid;
                changed = true;
            }
            if current.partition_type_guid.is_empty() {
                current.partition_type_guid = new_guid();
                changed = true;
            }
        }

        // Existing partitions that the merged partition now overlaps are dropped.
        let first = partitions[index].first_sector();
        let last = partitions[index].last_sector();
        let mut other = partitions.len();
        while other > 0 {
            other -= 1;
            if other != index
                && first <= partitions[other].last_sector()
                && last >= partitions[other].first_sector()
            {
                partitions.remove(other);
                if other < index {
                    index -= 1;
                }
                changed = true;
            }
        }
    }

    if let Some(archive) = archive {
        // An image may be smaller than its partition, but it must not run
        // into the next partition.
        for index in 0..partitions.len() {
            let Some(entry) = find_entry(archive, &partitions[index].name) else {
                continue;
            };
            let sectors = entry.sectors();

            let first = partitions[index].first_sector();
            let next_first = partitions
                .iter()
                .map(Partition::first_sector)
                .filter(|&other| other > first)
                .min();
            let max_sectors = match next_first {
                Some(next_first) => next_first - first,
                None => partitions[index].size_in_sectors(),
            };

            if sectors > max_sectors {
                return Err(Error::ImageTooLarge(partitions[index].name.clone()));
            }
            if partitions[index].size_in_sectors() != sectors {
                partitions[index].set_size_in_sectors(sectors);
                changed = true;
            }
        }

        let mut first_free = match partitions.iter().map(Partition::last_sector).max() {
            Some(last) => round_up_to_chunk(last.wrapping_add(1), round_to_chunks),
            None => 0x5000,
        };

        for mut partition in dynamic {
            if partition.first_sector() != first_free {
                partition.set_first_sector(first_free);
                changed = true;
            }
            let sectors = find_entry(archive, &partition.name)
                .map(ArchiveEntry::sectors)
                .ok_or_else(|| Error::MissingPartition(partition.name.clone()))?;
            if partition.size_in_sectors() != sectors {
                partition.set_size_in_sectors(sectors);
                changed = true;
            }
            partitions.push(partition);
            first_free = round_up_to_chunk(first_free.wrapping_add(sectors), round_to_chunks);
        }
    }

    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guid(n: u8) -> Guid {
        Guid::from_bytes([n; 16])
    }

    fn partition(name: &str, first: u64, last: u64, id: u8) -> Partition {
        let mut p = Partition::with_sectors(name, first, last);
        p.partition_guid = guid(id);
        p.partition_type_guid = guid(id | 0x80);
        p
    }

    fn table() -> Vec<Partition> {
        vec![
            partition("DPP", 0x1000, 0x4FFF, 1),
            partition("SBL1", 0x5000, 0x57FF, 2),
            partition("EFIESP", 0x8000, 0x27FFF, 3),
            partition("MainOS", 0x28000, 0x527FFF, 4),
            partition("Data", 0x528000, 0xE72FFF, 5),
        ]
    }

    fn no_guid() -> impl FnMut() -> Guid {
        || panic!("no new GUID expected")
    }

    fn entry(name: &str, sectors: u64) -> ArchiveEntry {
        ArchiveEntry {
            name: name.to_owned(),
            size: sectors * 0x200,
        }
    }

    #[test]
    fn empty_merge_changes_nothing() {
        let mut partitions = table();
        let changed =
            merge_partitions(&mut partitions, Vec::new(), true, None, &mut no_guid()).unwrap();
        assert!(!changed);
        assert_eq!(partitions, table());
    }

    #[test]
    fn same_layout_keeps_guids_and_reports_no_change() {
        // The C# code would hand out random GUIDs here. See the function docs.
        let mut partitions = table();
        let unchanged: Vec<Partition> = table().into_iter().skip(1).collect();
        let changed =
            merge_partitions(&mut partitions, unchanged, false, None, &mut no_guid()).unwrap();
        assert!(!changed);
        assert_eq!(partitions, table());
    }

    #[test]
    fn dpp_itself_cannot_be_part_of_a_merge() {
        // As in the C# code: everything up to the end of DPP is off limits,
        // and that includes an unchanged DPP entry.
        let mut partitions = table();
        assert!(matches!(
            merge_partitions(&mut partitions, table(), false, None, &mut no_guid()),
            Err(Error::BeforeDpp(name)) if name == "DPP"
        ));
    }

    #[test]
    fn unspecified_fields_are_taken_from_the_current_table() {
        let mut partitions = table();
        let changed = merge_partitions(
            &mut partitions,
            vec![Partition::named("mainos")],
            false,
            None,
            &mut no_guid(),
        )
        .unwrap();
        assert!(!changed);
        assert_eq!(partitions, table());
    }

    #[test]
    fn guids_from_the_new_list_are_taken_over() {
        let mut partitions = table();
        let mut new = Partition::named("EFIESP");
        new.partition_guid = guid(0x33);
        let changed =
            merge_partitions(&mut partitions, vec![new], false, None, &mut no_guid()).unwrap();
        assert!(changed);
        assert_eq!(partitions[2].partition_guid, guid(0x33));
        assert_eq!(partitions[2].partition_type_guid, guid(0x83));
    }

    #[test]
    fn a_new_partition_gets_guids_and_removes_what_it_overlaps() {
        let mut partitions = table();
        let mut next = 0x40u8;
        let mut new_guid = || {
            next += 1;
            guid(next)
        };
        // Covers the end of MainOS and the start of Data.
        let new = Partition::with_sectors("Custom", 0x500000, 0x5FFFFF);
        let changed =
            merge_partitions(&mut partitions, vec![new], false, None, &mut new_guid).unwrap();
        assert!(changed);

        let names: Vec<&str> = partitions.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["DPP", "SBL1", "EFIESP", "Custom"]);
        let custom = &partitions[3];
        assert_eq!(custom.partition_guid, guid(0x41));
        assert_eq!(custom.partition_type_guid, guid(0x42));
        assert_eq!(custom.first_sector(), 0x500000);
        assert_eq!(custom.last_sector(), 0x5FFFFF);
    }

    #[test]
    fn a_new_partition_without_length_is_refused() {
        let mut partitions = table();
        let result = merge_partitions(
            &mut partitions,
            vec![Partition::named("Unknown")],
            false,
            None,
            &mut no_guid(),
        );
        assert!(matches!(result, Err(Error::UnknownLength(name)) if name == "Unknown"));
    }

    #[test]
    fn moving_a_partition_without_an_image_is_refused() {
        let mut partitions = table();
        let moved = Partition::with_sectors("EFIESP", 0x9000, 0x27FFF);
        assert!(matches!(
            merge_partitions(&mut partitions, vec![moved], false, None, &mut no_guid()),
            Err(Error::IncorrectLocation(_))
        ));

        let resized = Partition::with_sectors("EFIESP", 0x8000, 0x26FFF);
        assert!(matches!(
            merge_partitions(&mut partitions, vec![resized], false, None, &mut no_guid()),
            Err(Error::IncorrectLength(_))
        ));
    }

    #[test]
    fn a_partition_before_dpp_is_refused() {
        let mut partitions = table();
        let new = Partition::with_sectors("Early", 0x800, 0xFFF);
        assert!(matches!(
            merge_partitions(&mut partitions, vec![new], false, None, &mut no_guid()),
            Err(Error::BeforeDpp(_))
        ));
    }

    #[test]
    fn images_at_the_end_are_packed_on_chunk_boundaries() {
        let mut partitions = table();
        // MainOS shrinks and Data follows directly after it.
        let archive = [entry("MainOS.bin", 0x1234), entry("DATA", 0x1000)];
        let changed = merge_partitions(
            &mut partitions,
            Vec::new(),
            true,
            Some(&archive),
            &mut no_guid(),
        )
        .unwrap();
        assert!(changed);

        let names: Vec<&str> = partitions.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["DPP", "SBL1", "EFIESP", "MainOS", "Data"]);

        // EFIESP ends at 0x27FFF, so MainOS starts where it was.
        assert_eq!(partitions[3].first_sector(), 0x28000);
        assert_eq!(partitions[3].last_sector(), 0x28000 + 0x1234 - 1);
        // 0x28000 + 0x1234 rounded up to a multiple of 0x100.
        assert_eq!(partitions[4].first_sector(), 0x29300);
        assert_eq!(partitions[4].last_sector(), 0x29300 + 0x1000 - 1);
        // GUIDs are kept.
        assert_eq!(partitions[3].partition_guid, guid(4));
        assert_eq!(partitions[4].partition_type_guid, guid(0x85));
    }

    #[test]
    fn without_rounding_images_follow_each_other() {
        let mut partitions = table();
        let archive = [entry("MainOS.bin", 0x1234), entry("Data.bin", 0x1000)];
        merge_partitions(
            &mut partitions,
            Vec::new(),
            false,
            Some(&archive),
            &mut no_guid(),
        )
        .unwrap();
        assert_eq!(partitions[4].first_sector(), 0x28000 + 0x1234);
    }

    #[test]
    fn an_image_in_the_middle_must_fit_before_the_next_partition() {
        let mut partitions = table();
        // EFIESP has room for 0x20000 sectors until MainOS. Data keeps its place
        // because it has no image, so MainOS and EFIESP are not dynamic.
        let fits = [entry("efiesp.bin", 0x10000)];
        let changed = merge_partitions(
            &mut partitions,
            Vec::new(),
            true,
            Some(&fits),
            &mut no_guid(),
        )
        .unwrap();
        assert!(changed);
        assert_eq!(partitions[2].first_sector(), 0x8000);
        assert_eq!(partitions[2].last_sector(), 0x17FFF);

        let mut partitions = table();
        let too_large = [entry("efiesp.bin", 0x20001)];
        assert!(matches!(
            merge_partitions(
                &mut partitions,
                Vec::new(),
                true,
                Some(&too_large),
                &mut no_guid()
            ),
            Err(Error::ImageTooLarge(name)) if name == "EFIESP"
        ));
    }

    #[test]
    fn a_listed_size_must_match_the_image() {
        let mut partitions = table();
        let archive = [entry("Data.bin", 0x1000)];
        let new = Partition::with_sectors("Data", 0x528000, 0x528FFE);
        assert!(matches!(
            merge_partitions(
                &mut partitions,
                vec![new],
                true,
                Some(&archive),
                &mut no_guid()
            ),
            Err(Error::InconsistentLength(_))
        ));
    }

    #[test]
    fn a_fixed_first_sector_stops_the_dynamic_placement() {
        let mut partitions = table();
        let archive = [entry("MainOS.bin", 0x1000), entry("Data.bin", 0x1000)];
        // MainOS is pinned by the list, Data is dynamic.
        let mut pinned = Partition::named("MainOS");
        pinned.set_first_sector(0x28000);
        merge_partitions(
            &mut partitions,
            vec![pinned],
            true,
            Some(&archive),
            &mut no_guid(),
        )
        .unwrap();

        let names: Vec<&str> = partitions.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["DPP", "SBL1", "EFIESP", "MainOS", "Data"]);
        assert_eq!(partitions[3].first_sector(), 0x28000);
        assert_eq!(partitions[3].last_sector(), 0x28FFF);
        assert_eq!(partitions[4].first_sector(), 0x29000);
        assert_eq!(partitions[4].last_sector(), 0x29FFF);
    }

    #[test]
    fn entry_names_match_by_name_or_by_prefix_with_a_dot() {
        let archive = [
            entry("MainOS2.bin", 1),
            entry("mainos.BIN.gz", 2),
            entry("MainOS", 3),
        ];
        assert_eq!(find_entry(&archive, "MainOS").unwrap().size, 2 * 0x200);
        assert_eq!(find_entry(&archive, "MainOS2").unwrap().size, 0x200);
        assert!(find_entry(&archive, "Main").is_none());
    }
}
