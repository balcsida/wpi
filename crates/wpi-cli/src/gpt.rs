//! Commands that work on partition tables.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use wpi_bytes::Guid;
use wpi_gpt::{Gpt, Partition, merge_partitions, partitions_from_xml, partitions_to_xml};

use crate::{CliResult, archive};

pub(crate) fn write_xml(path: &Path, partitions: &[Partition]) -> CliResult {
    if let Some(folder) = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
    {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, partitions_to_xml(partitions))?;
    Ok(())
}

/// A random version 4 GUID.
fn new_guid() -> Guid {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the operating system has no source of randomness");
    Guid::from_random_bytes(bytes)
}

/// `convert-gpt`: raw GPT sectors to XML.
pub fn convert(gpt_path: &Path, xml_path: &Path) -> CliResult {
    // The protective MBR, the GPT header and 32 sectors of partition entries.
    let mut buffer = Vec::new();
    File::open(gpt_path)?
        .take(34 * 0x200)
        .read_to_end(&mut buffer)?;
    buffer.resize(34 * 0x200, 0);

    let gpt = Gpt::parse(buffer)?;
    write_xml(xml_path, &gpt.partitions)
}

/// `merge-gpt`: merges a partition list or a custom ROM archive into a partition list.
pub fn merge(current_path: &Path, new_path: &Path, output: Option<&Path>) -> CliResult {
    let mut partitions = partitions_from_xml(&fs::read_to_string(current_path)?)?;
    let mut guid_source = new_guid;

    match archive::open(new_path)? {
        Some(mut zip) => {
            let new_partitions = match archive::partitions_xml(&mut zip)? {
                Some(xml) => partitions_from_xml(&xml)?,
                None => Vec::new(),
            };
            let entries = archive::entries(&mut zip)?;
            merge_partitions(
                &mut partitions,
                new_partitions,
                true,
                Some(&entries),
                &mut guid_source,
            )?;
        }
        None => {
            // Not an archive, so it is taken to be a partition list.
            let new_partitions = partitions_from_xml(&fs::read_to_string(new_path)?)?;
            merge_partitions(
                &mut partitions,
                new_partitions,
                true,
                None,
                &mut guid_source,
            )?;
        }
    }

    if let Some(output) = output {
        write_xml(output, &partitions)?;
    }

    for partition in &partitions {
        println!(
            "{:<20}0x{:08X} - 0x{:08X}    {}",
            partition.name,
            partition.first_sector(),
            partition.last_sector(),
            partition.volume()
        );
    }
    Ok(())
}
