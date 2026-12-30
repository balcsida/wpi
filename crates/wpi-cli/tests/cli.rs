//! Runs the `wpi` binary the way a user would.

use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;
use std::process::{Command, Output};

use wpi_bytes::checksum::crc32;
use wpi_bytes::{Guid, le, text};

fn wpi(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wpi"))
        .args(args)
        .env("WPI_NO_SHARING", "1")
        .output()
        .expect("the wpi binary runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The first 34 sectors of a disk with three partitions.
fn disk_start() -> Vec<u8> {
    let mut disk = vec![0u8; 34 * 0x200];
    let header = 0x200;
    let table = 0x400;
    disk[header..header + 8].copy_from_slice(b"EFI PART");
    le::write_u32(&mut disk, header + 0x0C, 0x5C).unwrap();
    le::write_u32(&mut disk, header + 0x50, 0x80).unwrap();
    le::write_u32(&mut disk, header + 0x54, 0x80).unwrap();

    let partitions = [
        ("DPP", 0x1000u64, 0x4FFFu64),
        ("MainOS", 0x8000, 0xFFFF),
        ("Data", 0x10000, 0x1FFFF),
    ];
    for (index, (name, first, last)) in partitions.iter().enumerate() {
        let entry = table + index * 0x80;
        Guid::from_bytes([0xA0 + index as u8; 16])
            .write(&mut disk, entry)
            .unwrap();
        Guid::from_bytes([0x10 + index as u8; 16])
            .write(&mut disk, entry + 0x10)
            .unwrap();
        le::write_u64(&mut disk, entry + 0x20, *first).unwrap();
        le::write_u64(&mut disk, entry + 0x28, *last).unwrap();
        text::write_utf16le(&mut disk, entry + 0x38, name, Some(0x48)).unwrap();
    }

    let table_crc = crc32(&disk[table..table + 0x4000]);
    le::write_u32(&mut disk, header + 0x58, table_crc).unwrap();
    let header_crc = crc32(&disk[header..header + 0x5C]);
    le::write_u32(&mut disk, header + 0x10, header_crc).unwrap();
    disk
}

fn convert(dir: &Path) -> std::path::PathBuf {
    let gpt = dir.join("gpt.bin");
    // More than 34 sectors, as when the start of a disk dump is given.
    let mut content = disk_start();
    content.extend_from_slice(&[0xEE; 0x1000]);
    fs::write(&gpt, content).unwrap();

    let xml = dir.join("out").join("partitions.xml");
    let output = wpi(&["convertgpt".as_ref(), gpt.as_os_str(), xml.as_os_str()]);
    assert!(output.status.success(), "{}", stderr(&output));
    xml
}

#[test]
fn convert_gpt_writes_the_partition_list() {
    let dir = tempfile::tempdir().unwrap();
    let xml = fs::read_to_string(convert(dir.path())).unwrap();

    assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<Partitions>\r\n"));
    assert_eq!(xml.matches("<Partition>").count(), 3);
    assert!(xml.contains("<Name>MainOS</Name>"));
    assert!(xml.contains("<PartitionGuid>11111111-1111-1111-1111-111111111111</PartitionGuid>"));
    assert!(xml.contains("<FirstSector>0x0000000000008000</FirstSector>"));
    assert!(xml.contains("<LastSector>0x000000000001FFFF</LastSector>"));
}

#[test]
fn convert_gpt_reports_a_file_without_gpt() {
    let dir = tempfile::tempdir().unwrap();
    let gpt = dir.path().join("zeros.bin");
    fs::write(&gpt, [0u8; 0x800]).unwrap();
    let xml = dir.path().join("partitions.xml");

    let output = wpi(&["convert-gpt".as_ref(), gpt.as_os_str(), xml.as_os_str()]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("EFI PART"), "{}", stderr(&output));
    assert!(!xml.exists());
}

#[test]
fn merge_gpt_with_a_partition_list() {
    let dir = tempfile::tempdir().unwrap();
    let current = convert(dir.path());

    let new = dir.path().join("new.xml");
    fs::write(
        &new,
        "<Partitions><Partition><Name>Extra</Name><FirstSector>0x20000</FirstSector>\
         <LastSector>0x200FF</LastSector></Partition></Partitions>",
    )
    .unwrap();
    let merged = dir.path().join("merged.xml");

    let output = wpi(&[
        "mergegpt".as_ref(),
        current.as_os_str(),
        new.as_os_str(),
        merged.as_os_str(),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));

    let lines: Vec<String> = stdout(&output).lines().map(str::to_owned).collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(
        lines[1],
        r"MainOS              0x00008000 - 0x0000FFFF    \\?\Volume{11111111-1111-1111-1111-111111111111}\"
    );
    assert!(lines[3].starts_with("Extra               0x00020000 - 0x000200FF    "));

    let xml = fs::read_to_string(merged).unwrap();
    assert_eq!(xml.matches("<Partition>").count(), 4);
    // The partitions that were there keep their GUIDs.
    assert!(xml.contains("<PartitionGuid>12121212-1212-1212-1212-121212121212</PartitionGuid>"));
    assert!(
        xml.contains("<PartitionTypeGuid>a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1</PartitionTypeGuid>")
    );
    // The new one got GUIDs.
    assert!(!xml.contains("00000000-0000-0000-0000-000000000000"));
}

#[test]
fn merge_gpt_with_an_archive() {
    let dir = tempfile::tempdir().unwrap();
    let current = convert(dir.path());

    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("MainOS.bin", options).unwrap();
    zip.write_all(&vec![0u8; 0x123 * 0x200]).unwrap();
    zip.start_file("Data.bin", options).unwrap();
    zip.write_all(&vec![0u8; 0x80 * 0x200]).unwrap();
    let archive = dir.path().join("rom.zip");
    fs::write(&archive, zip.finish().unwrap().into_inner()).unwrap();

    let output = wpi(&[
        "merge-gpt".as_ref(),
        current.as_os_str(),
        archive.as_os_str(),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));

    let lines: Vec<String> = stdout(&output).lines().map(str::to_owned).collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].starts_with("DPP                 0x00001000 - 0x00004FFF"));
    // Both images are placed after DPP, each on a 0x100-sector boundary.
    assert!(
        lines[1].starts_with("MainOS              0x00005000 - 0x00005122"),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].starts_with("Data                0x00005200 - 0x0000527F"),
        "{}",
        lines[2]
    );
}

#[test]
fn merge_gpt_reports_what_cannot_be_merged() {
    let dir = tempfile::tempdir().unwrap();
    let current = convert(dir.path());
    let new = dir.path().join("new.xml");
    fs::write(
        &new,
        "<Partitions><Partition><Name>NoSize</Name></Partition></Partitions>",
    )
    .unwrap();

    let output = wpi(&["merge-gpt".as_ref(), current.as_os_str(), new.as_os_str()]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("NoSize"), "{}", stderr(&output));
}

#[test]
fn show_ffu_reports_a_file_that_is_not_an_image() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("readme.txt");
    fs::write(
        &file,
        "This is not a firmware image, only text of some length.",
    )
    .unwrap();

    let output = wpi(&["showffu".as_ref(), file.as_os_str()]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("not an FFU image"),
        "{}",
        stderr(&output)
    );
}

/// With the reference results of the original tool at hand, `show-ffu` has to
/// print the same facts about the real images.
#[test]
fn show_ffu_matches_the_original_on_real_images() {
    let Some(oracle) = wpi_test_oracle::Oracle::from_env() else {
        return;
    };

    let mut checked = 0;
    for record in oracle.records("ffu") {
        let image = wpi_test_oracle::local_path(record["path"].as_str().unwrap());
        if !image.exists() {
            continue;
        }
        checked += 1;

        let output = wpi(&["show-ffu".as_ref(), image.as_os_str()]);
        assert!(output.status.success(), "{}", stderr(&output));
        let shown = stdout(&output);
        assert!(shown.contains(&format!(
            "Platform ID: {}\n",
            record["platform_id"].as_str().unwrap()
        )));
        assert!(shown.contains(&format!(
            "Firmware version: {}\n",
            record["firmware_version"].as_str().unwrap()
        )));
        assert!(shown.contains(&format!(
            "OS version: {}\n",
            record["os_version"].as_str().unwrap()
        )));

        for partition in record["gpt"]["partitions"].as_array().unwrap() {
            let line = format!(
                "{:<20}{:<20}{:<20}{}\n",
                partition["name"].as_str().unwrap(),
                format!("0x{:016X}", partition["first_sector"].as_u64().unwrap()),
                format!("0x{:016X}", partition["last_sector"].as_u64().unwrap()),
                if partition["present"].as_bool().unwrap_or(false) {
                    "Yes"
                } else {
                    "No"
                }
            );
            assert!(shown.contains(&line), "missing line: {line}");
        }
    }
    eprintln!("{checked} images shown and compared with the original");
}

/// `dump-uefi` has to write the files that the original hands out, from an
/// FFU image as well as from the image of a UEFI partition.
#[test]
fn dump_uefi_matches_the_original_on_real_images() {
    use wpi_test_oracle::{flag, list, local_path, number, sha256, text};

    let Some(oracle) = wpi_test_oracle::Oracle::from_env() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();

    let (mut images, mut files) = (0, 0);
    let mut seen = std::collections::HashSet::new();
    for record in oracle.records("images").chain(oracle.records("disk")) {
        let from_ffu = record["kind"] == "images";
        for image in list(record, "images") {
            let Some(uefi) = image.get("uefi").filter(|uefi| flag(uefi, "ok")) else {
                continue;
            };
            // An FFU image is read as a whole, the others from the saved partition.
            let source = if from_ffu {
                local_path(text(record, "path").unwrap())
            } else {
                let blob = dir.path().join("uefi.bin");
                fs::write(&blob, oracle.blob(text(image, "blob").unwrap())).unwrap();
                blob
            };
            if !source.exists()
                || !seen.insert((from_ffu, text(image, "sha256").unwrap().to_owned()))
            {
                continue;
            }

            let destination = dir.path().join(format!("efi-{images}"));
            let output = wpi(&[
                "dump-uefi".as_ref(),
                source.as_os_str(),
                destination.as_os_str(),
            ]);
            assert!(output.status.success(), "{}", stderr(&output));
            let written: Vec<String> = stdout(&output).lines().map(str::to_owned).collect();

            // One file for each GUID, in the order of the volume.
            let mut guids = std::collections::HashSet::new();
            let expected: Vec<_> = list(uefi, "efis")
                .iter()
                .filter(|efi| guids.insert(text(efi, "guid").unwrap()))
                .collect();
            assert_eq!(written.len(), expected.len());

            for (name, efi) in written.iter().zip(expected) {
                let content = fs::read(destination.join(name)).unwrap();
                assert_eq!(sha256(&content), text(efi, "sha256").unwrap(), "{name}");

                // The name the original gives the file
                let mut original = text(efi, "name")
                    .unwrap_or(text(efi, "guid").unwrap())
                    .to_owned();
                if !original.contains('.') {
                    original += match number(efi, "type") {
                        5 | 7 => ".dll",
                        9 => ".exe",
                        _ => ".bin",
                    };
                }
                assert!(
                    name.replace('/', "\\") == original || name.ends_with(&format!("-{original}")),
                    "{name} for {original}"
                );
                files += 1;
            }
            images += 1;
        }
    }
    assert!(images > 0, "no UEFI images to compare");
    eprintln!("{images} UEFI images dumped: {files} files are those of the original");
}
