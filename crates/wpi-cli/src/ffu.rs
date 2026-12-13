//! Commands that read FFU images.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;

use wpi_ffu::partition_image::CompressedPartitionWriter;
use wpi_ffu::{Ffu, FileSource, SECTOR_SIZE};

use crate::CliResult;

/// `show-ffu`: prints what the original `-ShowFFU` printed.
pub fn show(path: &Path) -> CliResult {
    println!("FFU: {}", path.display());
    let mut ffu = Ffu::open(path)?;
    if ffu.is_partial() {
        println!("This image was only downloaded in part.");
    }

    println!("Platform ID: {}", ffu.platform_id());
    if let Some(firmware) = ffu.firmware_version()? {
        println!("Firmware version: {firmware}");
    }
    println!("OS version: {}", ffu.os_version()?);

    println!();
    println!("Partition table:");
    println!(
        "{:<20}{:<20}{:<20}Present in FFU",
        "Name", "Start-sector", "End-sector"
    );
    for partition in &ffu.gpt().partitions {
        let present = ffu.is_partition_present(&partition.name)?;
        println!(
            "{:<20}{:<20}{:<20}{}",
            partition.name,
            format!("0x{:016X}", partition.first_sector()),
            format!("0x{:016X}", partition.last_sector()),
            if present { "Yes" } else { "No" }
        );
    }
    Ok(())
}

fn dump_partition(
    ffu: &mut Ffu<FileSource>,
    name: &str,
    destination: &Path,
    compress: bool,
) -> CliResult {
    let target = destination.join(format!("{name}.bin"));
    let sectors = ffu
        .gpt()
        .partition(name)
        .map(|partition| partition.size_in_sectors())
        .unwrap_or(0);
    eprint!("{name} ({} MiB)", sectors * SECTOR_SIZE / (1024 * 1024));

    // Write to a temporary name first, so that a failure never leaves
    // something behind that looks like a complete partition.
    let temporary = destination.join(format!("{name}.bin.part"));
    let result = (|| -> CliResult {
        let file = BufWriter::new(File::create(&temporary)?);
        let mut last_percent = 0;
        let mut progress = |done: u64, total: u64| {
            let percent = done * 100 / total.max(1);
            if percent >= last_percent + 10 {
                last_percent = percent - percent % 10;
                eprint!(" {last_percent}%");
            }
        };
        if compress {
            let mut writer = CompressedPartitionWriter::new(file, sectors * SECTOR_SIZE)?;
            ffu.write_partition(name, &mut writer, Some(&mut progress))?;
            writer.finish()?.flush()?;
        } else {
            let mut writer = file;
            ffu.write_partition(name, &mut writer, Some(&mut progress))?;
            writer.flush()?;
        }
        Ok(())
    })();
    eprintln!();

    match result {
        Ok(()) => {
            fs::rename(&temporary, &target)?;
            Ok(())
        }
        Err(error) => {
            // Best effort: the error that matters is the one from the dump.
            let _ = fs::remove_file(&temporary);
            Err(error)
        }
    }
}

/// `dump-ffu`: writes one partition, or every partition that is in the image.
pub fn dump(path: &Path, destination: &Path, partition: Option<&str>, compress: bool) -> CliResult {
    let mut ffu = Ffu::open(path)?;
    fs::create_dir_all(destination)?;

    match partition {
        Some(wanted) => {
            let name = ffu
                .gpt()
                .partition(wanted)
                .map(|partition| partition.name.clone())
                .filter(|name| ffu.is_partition_present(name).unwrap_or(false))
                .ok_or("Partition not found in FFU!")?;
            dump_partition(&mut ffu, &name, destination, compress)
        }
        None => {
            let names: Vec<String> = ffu
                .gpt()
                .partitions
                .iter()
                .map(|partition| partition.name.clone())
                .collect();
            for name in names {
                if ffu.is_partition_present(&name)? {
                    dump_partition(&mut ffu, &name, destination, compress)?;
                }
            }
            Ok(())
        }
    }
}
