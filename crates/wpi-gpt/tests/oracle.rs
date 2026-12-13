//! Compares this crate with the original C# code on real partition tables.
//!
//! The tables come from FFU images and from the emergency disk images of
//! Bootloader Spec A phones. See `wpi-test-oracle` for where the reference
//! results come from; without `WPI_ORACLE_DIR` the test skips itself.

use wpi_bytes::Guid;
use wpi_gpt::{ArchiveEntry, Error, Gpt, Partition, partitions_from_xml};
use wpi_test_oracle::{Oracle, Value, flag, list, number, sha256, text};

/// Name, first sector, last sector and attributes of every partition.
fn layout(partitions: &[Partition]) -> Vec<(String, u64, u64, u64)> {
    partitions
        .iter()
        .map(|p| {
            (
                p.name.clone(),
                p.first_sector(),
                p.last_sector(),
                p.attributes,
            )
        })
        .collect()
}

fn expected_layout(partitions: &[Value]) -> Vec<(String, u64, u64, u64)> {
    partitions
        .iter()
        .map(|p| {
            (
                text(p, "name").unwrap().to_owned(),
                number(p, "first_sector"),
                number(p, "last_sector"),
                number(p, "attributes"),
            )
        })
        .collect()
}

fn guids(partitions: &[Partition]) -> Vec<(String, String)> {
    partitions
        .iter()
        .map(|p| {
            (
                p.partition_type_guid.to_string(),
                p.partition_guid.to_string(),
            )
        })
        .collect()
}

fn expected_guids(partitions: &[Value]) -> Vec<(String, String)> {
    partitions
        .iter()
        .map(|p| {
            (
                text(p, "type_guid").unwrap().to_owned(),
                text(p, "guid").unwrap().to_owned(),
            )
        })
        .collect()
}

#[derive(Default)]
struct Counts {
    tables: usize,
    hacks_inserted: usize,
    swaps: usize,
    merges: usize,
    merges_refused: usize,
}

fn check_table(buffer: &[u8], gpt_record: &Value) {
    let gpt = Gpt::parse(buffer.to_vec()).unwrap();
    assert_eq!(
        gpt.first_usable_sector(),
        number(gpt_record, "first_usable_sector")
    );
    assert_eq!(
        gpt.last_usable_sector(),
        number(gpt_record, "last_usable_sector")
    );

    let partitions = list(gpt_record, "partitions");
    assert_eq!(layout(&gpt.partitions), expected_layout(partitions));
    assert_eq!(guids(&gpt.partitions), expected_guids(partitions));

    // The XML has to be the same bytes, and reading it has to give the table back.
    let xml = text(gpt_record, "xml").unwrap();
    assert_eq!(gpt.to_xml(), xml);
    assert_eq!(partitions_from_xml(xml).unwrap(), gpt.partitions);
}

fn check_operations(buffer: &[u8], operations: &Value, counts: &mut Counts) {
    // Rebuilding an unchanged table
    let mut gpt = Gpt::parse(buffer.to_vec()).unwrap();
    assert_eq!(
        sha256(gpt.rebuild().unwrap()),
        text(&operations["rebuild"], "value").unwrap()
    );

    // The Secure Boot hack for Spec A, and taking it out again
    let mut gpt = Gpt::parse(buffer.to_vec()).unwrap();
    for (insert, key) in [(true, "insert_hack"), (false, "remove_hack")] {
        let expected = &operations[key];
        let result = if insert {
            gpt.insert_hack().map(sha256)
        } else {
            gpt.remove_hack().map(sha256)
        };
        if flag(expected, "ok") {
            assert_eq!(result.unwrap(), text(expected, "value").unwrap(), "{key}");
            counts.hacks_inserted += usize::from(insert);
        } else {
            assert!(matches!(result, Err(Error::MissingSbl)), "{key}");
        }
        let partitions = list(expected, "partitions");
        assert_eq!(
            layout(&gpt.partitions),
            expected_layout(partitions),
            "{key}"
        );
        assert_eq!(guids(&gpt.partitions), expected_guids(partitions), "{key}");
    }

    // Swapping the boot partitions with their backups
    let mut gpt = Gpt::parse(buffer.to_vec()).unwrap();
    let expected = &operations["restore_backup"];
    let result = gpt.restore_backup_partitions();
    match text(expected, "error") {
        None => result.unwrap(),
        // The C# code dereferences a partition that is not there.
        Some("NullReferenceException") => {
            assert!(matches!(result, Err(Error::MissingPartition(_))))
        }
        Some(_) => assert!(matches!(result, Err(Error::BackupLayoutUnsupported(_)))),
    }
    assert_eq!(
        layout(&gpt.partitions),
        expected_layout(list(expected, "partitions"))
    );
    assert_eq!(gpt.has_changed, flag(expected, "has_changed"));
    counts.swaps += usize::from(gpt.has_changed);
}

fn check_merges(buffer: &[u8], merges: &[Value], counts: &mut Counts) {
    assert!(!merges.is_empty());
    for merge in merges {
        let name = text(merge, "name").unwrap();
        let new_partitions = match text(merge, "xml") {
            Some(xml) => partitions_from_xml(xml).unwrap(),
            None => Vec::new(),
        };
        let archive: Option<Vec<ArchiveEntry>> = merge["archive"].as_array().map(|entries| {
            entries
                .iter()
                .map(|entry| ArchiveEntry {
                    name: text(entry, "name").unwrap().to_owned(),
                    size: number(entry, "size"),
                })
                .collect()
        });

        let mut gpt = Gpt::parse(buffer.to_vec()).unwrap();
        let mut counter = 0u8;
        let mut new_guid = || {
            counter += 1;
            Guid::from_bytes([counter; 16])
        };
        let result = gpt.merge_partitions(
            new_partitions,
            flag(merge, "round"),
            archive.as_deref(),
            &mut new_guid,
        );

        if flag(merge, "ok") {
            result.unwrap_or_else(|error| panic!("merge {name} failed: {error}"));
            counts.merges += 1;
        } else {
            let message = text(merge, "message").unwrap();
            let error = result.expect_err(name);
            let same = match &error {
                Error::UnknownLength(_) => message.starts_with("Unknown length"),
                Error::IncorrectLocation(_) => message.starts_with("Incorrect location"),
                Error::IncorrectLength(_) => {
                    message.starts_with("Incorrect length") && message.contains("relocate")
                }
                Error::ImageTooLarge(_) => {
                    message.starts_with("Incorrect length") && !message.contains("relocate")
                }
                Error::InconsistentLength(_) => message.starts_with("Inconsistent length"),
                Error::BeforeDpp(_) => message.starts_with("Bad sector alignment"),
                _ => false,
            };
            assert!(same, "merge {name}: {error} instead of {message}");
            counts.merges_refused += 1;
        }

        // The C# code replaces GUIDs with random ones in a merge, so only
        // names, sectors and attributes are compared.
        assert_eq!(
            layout(&gpt.partitions),
            expected_layout(list(merge, "partitions")),
            "merge {name}"
        );

        if flag(merge, "ok") {
            // The rebuilt buffer has to read back as the same table.
            let reread = Gpt::parse(gpt.buffer().to_vec()).unwrap();
            assert_eq!(reread.partitions, gpt.partitions, "merge {name}");
        }
    }
}

#[test]
fn matches_the_original_on_real_partition_tables() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };

    let mut counts = Counts::default();
    for record in oracle.records("ffu").chain(oracle.records("disk")) {
        let gpt_record = &record["gpt"];
        let buffer = oracle.blob(text(gpt_record, "buffer_blob").unwrap());
        assert_eq!(sha256(&buffer), text(gpt_record, "buffer_sha256").unwrap());

        check_table(&buffer, gpt_record);
        check_operations(&buffer, &record["gpt_operations"], &mut counts);
        check_merges(&buffer, list(record, "merges"), &mut counts);
        counts.tables += 1;
    }

    assert!(
        counts.tables > 0,
        "no partition tables in the oracle folder"
    );
    eprintln!(
        "{} partition tables compared with the original: {} with the Spec A hack inserted and removed, \
         {} with backup partitions swapped, {} merges done and {} refused the same way",
        counts.tables, counts.hacks_inserted, counts.swaps, counts.merges, counts.merges_refused
    );
}
