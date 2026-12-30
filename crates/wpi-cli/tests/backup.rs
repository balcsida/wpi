//! The backup commands, run as the built `wpi` binary on an image of a
//! phone disk (`--image`). No phone is involved.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};

use wpi_gpt::{Gpt, Partition};

const SECTOR: usize = 512;

const PHONE: &[(&str, u64)] = &[
    ("DPP", 0x10),
    ("SBL1", 0x10),
    ("UEFI_BS_NV", 0x7F),
    ("TZ", 0x10),
    ("UEFI", 0x10),
    ("EFIESP", 0x80),
    ("MainOS", 0x181),
    ("Data", 0x30),
];

/// An image of a disk with these partitions one after another from sector
/// 0x40, and sectors that tell their number.
fn image(partitions: &[(&str, u64)]) -> (Vec<u8>, Gpt) {
    let sectors = 0x40 + partitions.iter().map(|(_, size)| size).sum::<u64>();
    let mut header = vec![0u8; 33 * SECTOR];
    header[..8].copy_from_slice(b"EFI PART");
    header[0x08..0x0C].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    header[0x0C..0x10].copy_from_slice(&0x5Cu32.to_le_bytes());
    header[0x18..0x20].copy_from_slice(&1u64.to_le_bytes());
    header[0x20..0x28].copy_from_slice(&(sectors - 1).to_le_bytes());
    header[0x28..0x30].copy_from_slice(&34u64.to_le_bytes());
    header[0x30..0x38].copy_from_slice(&(sectors - 1).to_le_bytes());
    header[0x48..0x50].copy_from_slice(&2u64.to_le_bytes());
    header[0x50..0x54].copy_from_slice(&128u32.to_le_bytes());
    header[0x54..0x58].copy_from_slice(&128u32.to_le_bytes());
    let mut gpt = Gpt::parse(header).unwrap();
    let mut first = 0x40;
    for (name, size) in partitions {
        gpt.partitions
            .push(Partition::with_sectors(*name, first, first + size - 1));
        first += size;
    }
    gpt.rebuild().unwrap();

    let mut disk = vec![0u8; sectors as usize * SECTOR];
    for (sector, data) in disk.chunks_mut(SECTOR).enumerate() {
        data.fill(sector as u8 ^ 0xA5);
        data[..8].copy_from_slice(&(sector as u64).to_le_bytes());
    }
    disk[SECTOR..34 * SECTOR].copy_from_slice(gpt.buffer());
    (disk, gpt)
}

fn partition<'a>(disk: &'a [u8], gpt: &Gpt, name: &str) -> &'a [u8] {
    let partition = gpt.partition(name).unwrap();
    &disk[partition.first_sector() as usize * SECTOR
        ..(partition.last_sector() as usize + 1) * SECTOR]
}

fn wpi(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_wpi"))
        .args(args)
        .env("WPI_NO_SHARING", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the wpi binary runs");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn files_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn setup(partitions: &[(&str, u64)]) -> (tempfile::TempDir, Vec<u8>, Gpt, String) {
    let folder = tempfile::tempdir().unwrap();
    let (disk, gpt) = image(partitions);
    let path = folder.path().join("phone.img");
    std::fs::write(&path, &disk).unwrap();
    (folder, disk, gpt, path.to_str().unwrap().to_owned())
}

#[test]
fn backup_writes_the_three_partitions() {
    let (folder, disk, gpt, image) = setup(PHONE);
    let out = |name: &str| folder.path().join(name).to_str().unwrap().to_owned();
    let output = wpi(
        &[
            "backup",
            "--image",
            &image,
            "--efiesp",
            &out("efiesp.bin"),
            "--main-os",
            &out("mainos.bin"),
            "--data",
            &out("data.bin"),
            "--yes",
        ],
        "",
    );
    assert!(output.status.success(), "{}", stderr(&output));
    for (name, file) in [
        ("EFIESP", "efiesp.bin"),
        ("MainOS", "mainos.bin"),
        ("Data", "data.bin"),
    ] {
        assert_eq!(
            std::fs::read(folder.path().join(file)).unwrap(),
            partition(&disk, &gpt, name)
        );
    }
    let text = stdout(&output);
    for line in [
        "Initializing backup...\n",
        "Create backup...\n",
        "Create backup of partition EFIESP (1/3)\n",
        "Create backup of partition MainOS (2/3)\n",
        "Create backup of partition Data (3/3)\n",
        "Successfully created a backup!\n",
    ] {
        assert!(text.contains(line), "{line:?} in {text}");
    }
    assert!(text.contains("100%"), "{text}");
}

#[test]
fn backup_archive_writes_a_custom_rom() {
    let (folder, disk, gpt, image) = setup(PHONE);
    let archive = folder.path().join("backup.zip");
    let output = wpi(
        &[
            "backup-archive",
            archive.to_str().unwrap(),
            "--image",
            &image,
            "--yes",
        ],
        "",
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(
        text.contains("Create backup of partition tablle\n"),
        "{text}"
    );
    assert!(
        text.contains("Create backup of partition MainOS (1/3)\n"),
        "{text}"
    );

    let mut zip = zip::ZipArchive::new(std::fs::File::open(&archive).unwrap()).unwrap();
    let mut names = Vec::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        match name.strip_suffix(".bin") {
            Some(partition_name) => assert_eq!(data, partition(&disk, &gpt, partition_name)),
            None => assert_eq!(data, gpt.to_xml().into_bytes()),
        }
        names.push(name);
    }
    assert_eq!(
        names,
        ["Partitions.xml", "EFIESP.bin", "MainOS.bin", "Data.bin"]
    );
}

#[test]
fn backup_archive_provisioning_writes_the_provisioning_partitions() {
    let (folder, _, _, image) = setup(PHONE);
    let archive = folder.path().join("provisioning.zip");
    let output = wpi(
        &[
            "backup-archive-provisioning",
            archive.to_str().unwrap(),
            "--image",
            &image,
            "--yes",
        ],
        "",
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let zip = zip::ZipArchive::new(std::fs::File::open(&archive).unwrap()).unwrap();
    let names: Vec<String> = zip
        .file_names()
        .map(|name| name.unwrap().into_owned())
        .collect();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&"DPP.bin".to_owned()) && names.contains(&"UEFI_BS_NV.bin".to_owned()));
}

#[test]
fn the_backup_says_what_it_writes_and_asks_first() {
    let (folder, _, _, image) = setup(PHONE);
    let archive = folder.path().join("backup.zip");
    let output = wpi(
        &[
            "backup-archive",
            archive.to_str().unwrap(),
            "--image",
            &image,
        ],
        "n\n",
    );
    assert!(!output.status.success());
    let text = stdout(&output);
    assert!(
        text.contains("backup.zip: written with the partition table"),
        "{text}"
    );
    assert!(text.contains("MainOS.bin: MainOS (192.5 KiB)"), "{text}");
    assert!(text.contains("Continue? [y/N]"), "{text}");
    assert!(!text.contains("Failed to create backup!"), "{text}");
    assert_eq!(files_in(folder.path()), ["phone.img"]);
}

#[test]
fn a_missing_partition_fails_without_a_file() {
    let without_data: Vec<_> = PHONE
        .iter()
        .copied()
        .filter(|(name, _)| *name != "Data")
        .collect();
    let (folder, _, _, image) = setup(&without_data);
    let data = folder.path().join("data.bin");
    let output = wpi(
        &[
            "backup",
            "--image",
            &image,
            "--data",
            data.to_str().unwrap(),
            "--yes",
        ],
        "",
    );
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("no partition named \"Data\""),
        "{}",
        stderr(&output)
    );
    assert_eq!(files_in(folder.path()), ["phone.img"]);

    // Without any partition, nothing is even read.
    let output = wpi(&["backup", "--image", &image, "--yes"], "");
    assert!(!output.status.success());
    assert!(stderr(&output).contains("--efiesp"), "{}", stderr(&output));
}
