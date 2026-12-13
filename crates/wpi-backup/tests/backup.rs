//! The three backups on disks in memory, checked against what the original
//! source does (`BackupViewModel.cs`).

mod common;

use std::path::PathBuf;

use common::*;
use wpi_backup::{
    CREATING_MESSAGE, Error, FileTargets, INITIALIZING_MESSAGE, Job, PARTITION_TABLE_MESSAGE, Plan,
    SUCCESS_MESSAGE, backup_archive, backup_archive_provisioning, backup_files, run,
};
use wpi_storage::{MassStorage, SECTOR_SIZE};
use wpi_unlock::RomArchive;

/// A small phone: sizes around the 0x80 sectors that are copied at a time.
const PHONE: &[(&str, u64)] = &[
    ("DPP", 0x20),
    ("MODEM_FSG", 0x81),
    ("SBL1", 0x10),
    ("UEFI_BS_NV", 0x7F),
    ("TZ", 0x10),
    ("UEFI", 0x10),
    ("PLAT", 0x1),
    ("EFIESP", 0x80),
    ("MMOS", 0x40),
    ("MainOS", 0x181),
    ("Data", 0x100),
];

fn targets(folder: &std::path::Path) -> FileTargets {
    FileTargets {
        efiesp: Some(folder.join("efiesp.bin")),
        main_os: Some(folder.join("mainos.bin")),
        data: Some(folder.join("data.bin")),
    }
}

/// Progress that rises to the total, after every 0x80 sectors of each
/// partition.
fn check_progress(progress: &[(u64, u64)], sizes: &[u64]) {
    let total: u64 = sizes.iter().sum();
    let mut expected = Vec::new();
    let mut before = 0;
    for size in sizes {
        let mut done = 0;
        while done < *size {
            done = (done + 0x80).min(*size);
            expected.push((before + done, total));
        }
        before += size;
    }
    assert_eq!(progress, expected);
}

#[test]
fn three_files_hold_the_partitions() {
    let (disk, gpt) = disk(PHONE);
    let folder = tempfile::tempdir().unwrap();
    let targets = targets(folder.path());
    let mut heard = Heard::default();
    let report = backup_files(&mut storage(&disk), &targets, &mut heard.handler()).unwrap();

    for (name, path) in targets.chosen() {
        assert_eq!(
            std::fs::read(path).unwrap(),
            partition_bytes(&disk, &gpt, name),
            "{name}"
        );
    }
    assert_eq!(
        heard.messages,
        [
            INITIALIZING_MESSAGE,
            CREATING_MESSAGE,
            "Create backup of partition EFIESP (1/3)",
            "Create backup of partition MainOS (2/3)",
            "Create backup of partition Data (3/3)",
        ]
    );
    check_progress(&heard.progress, &[0x80, 0x181, 0x100]);
    assert_eq!(heard.written, ["efiesp.bin", "mainos.bin", "data.bin"]);
    assert_eq!(report.message, SUCCESS_MESSAGE);
    assert_eq!(report.plan.total_sectors, 0x80 + 0x181 + 0x100);
    assert_eq!(report.files.len(), 3);
    assert_eq!(
        files_in(folder.path()),
        ["data.bin", "efiesp.bin", "mainos.bin"]
    );
}

#[test]
fn partitions_without_a_file_are_left_out() {
    let (disk, gpt) = disk(PHONE);
    let folder = tempfile::tempdir().unwrap();
    let targets = FileTargets {
        main_os: Some(folder.path().join("m.img")),
        ..FileTargets::default()
    };
    let mut heard = Heard::default();
    backup_files(&mut storage(&disk), &targets, &mut heard.handler()).unwrap();
    assert_eq!(
        heard.messages[2..],
        ["Create backup of partition MainOS (1/1)"]
    );
    assert_eq!(
        std::fs::read(folder.path().join("m.img")).unwrap(),
        partition_bytes(&disk, &gpt, "MainOS")
    );
    assert_eq!(files_in(folder.path()), ["m.img"]);

    let error = backup_files(
        &mut storage(&disk),
        &FileTargets::default(),
        &mut heard.handler(),
    )
    .unwrap_err();
    assert!(matches!(error, Error::NothingChosen), "{error}");
}

#[test]
fn a_missing_partition_writes_nothing() {
    let without_data: Vec<_> = PHONE
        .iter()
        .copied()
        .filter(|(name, _)| *name != "Data")
        .collect();
    let (disk, _) = disk(&without_data);
    let folder = tempfile::tempdir().unwrap();
    let mut heard = Heard::default();
    let error = backup_files(
        &mut storage(&disk),
        &targets(folder.path()),
        &mut heard.handler(),
    )
    .unwrap_err();
    assert!(
        matches!(&error, Error::PartitionNotFound(name) if name == "Data"),
        "{error}"
    );
    assert_eq!(heard.messages, [INITIALIZING_MESSAGE, CREATING_MESSAGE]);
    assert!(heard.progress.is_empty());
    assert!(files_in(folder.path()).is_empty());
}

#[test]
fn names_are_compared_exactly() {
    // `GPT.Partitions.First(p => p.Name == "MainOS")` in the original.
    let renamed: Vec<_> = PHONE
        .iter()
        .map(|(name, size)| (if *name == "MainOS" { "MAINOS" } else { *name }, *size))
        .collect();
    let (disk, _) = disk(&renamed);
    let folder = tempfile::tempdir().unwrap();
    let error = backup_files(
        &mut storage(&disk),
        &targets(folder.path()),
        &mut Heard::default().handler(),
    )
    .unwrap_err();
    assert!(
        matches!(&error, Error::PartitionNotFound(name) if name == "MainOS"),
        "{error}"
    );

    let archive = folder.path().join("a.zip");
    backup_archive(
        &mut storage(&disk),
        &archive,
        &mut Heard::default().handler(),
    )
    .unwrap();
    let names: Vec<String> = unzip(&archive).into_iter().map(|(name, _)| name).collect();
    assert!(
        !names
            .iter()
            .any(|name| name.eq_ignore_ascii_case("mainos.bin"))
    );
}

#[test]
fn one_file_for_two_partitions_is_refused() {
    let (disk, _) = disk(PHONE);
    let folder = tempfile::tempdir().unwrap();
    let same = folder.path().join("same.bin");
    let targets = FileTargets {
        efiesp: Some(same.clone()),
        main_os: None,
        data: Some(same),
    };
    let error = backup_files(
        &mut storage(&disk),
        &targets,
        &mut Heard::default().handler(),
    )
    .unwrap_err();
    assert!(matches!(error, Error::SameDestination(_)), "{error}");
    assert!(files_in(folder.path()).is_empty());
}

#[test]
fn the_archive_has_the_layout_of_a_custom_rom() {
    let (disk, gpt) = disk(PHONE);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("backup.zip");
    let mut heard = Heard::default();
    let report = backup_archive(&mut storage(&disk), &path, &mut heard.handler()).unwrap();

    // The partitions of KnownOSPartitions, in the order of the table.
    let expected = ["PLAT", "EFIESP", "MMOS", "MainOS", "Data"];
    let entries = unzip(&path);
    let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Partitions.xml",
            "PLAT.bin",
            "EFIESP.bin",
            "MMOS.bin",
            "MainOS.bin",
            "Data.bin"
        ]
    );
    assert_eq!(entries[0].1, gpt.to_xml().into_bytes());
    for (name, data) in &entries[1..] {
        let partition = name.strip_suffix(".bin").unwrap();
        assert_eq!(data, partition_bytes(&disk, &gpt, partition), "{name}");
    }

    let mut messages = vec![
        INITIALIZING_MESSAGE.to_owned(),
        CREATING_MESSAGE.to_owned(),
        PARTITION_TABLE_MESSAGE.to_owned(),
    ];
    // The original counts from 0 here.
    messages.extend(
        expected
            .iter()
            .enumerate()
            .map(|(index, name)| format!("Create backup of partition {name} ({index}/5)")),
    );
    assert_eq!(heard.messages, messages);
    check_progress(&heard.progress, &[0x1, 0x80, 0x40, 0x181, 0x100]);
    assert_eq!(heard.written, ["backup.zip"]);
    assert_eq!(report.files, std::slice::from_ref(&path));
    assert_eq!(files_in(folder.path()), ["backup.zip"]);

    // The reader of the custom ROM flash takes it, with every image at its
    // full size and the partition list.
    let mut rom = RomArchive::open(&path).unwrap();
    assert_eq!(rom.partitions_xml(), Some(gpt.to_xml().as_str()));
    let partitions: Vec<String> = rom
        .entries()
        .iter()
        .map(|entry| entry.partition.clone())
        .collect();
    assert_eq!(partitions[0], "Partitions");
    assert_eq!(partitions[1..], expected);
    for entry in rom.entries().to_vec().iter().skip(1) {
        assert_eq!(
            rom.read(entry).unwrap(),
            partition_bytes(&disk, &gpt, &entry.partition)
        );
    }
    // A quirk of the original: its custom ROM flash merges Partitions.xml
    // into the table of the phone and refuses every partition up to DPP,
    // which the whole table of a backup has. So it does not take its own
    // backup archive back as it is.
    let mut partitions = gpt.partitions.clone();
    let merged = wpi_gpt::merge_partitions(
        &mut partitions,
        wpi_gpt::partitions_from_xml(rom.partitions_xml().unwrap()).unwrap(),
        false,
        Some(&rom.merge_entries()),
        &mut || panic!("every partition has its GUID"),
    );
    assert!(
        matches!(&merged, Err(wpi_gpt::Error::BeforeDpp(name)) if name == "DPP"),
        "{merged:?}"
    );
}

#[test]
fn the_provisioning_archive_takes_backup_bs_nv() {
    let mut partitions = PHONE.to_vec();
    partitions.extend([("SEC", 0x3), ("BACKUP_BS_NV", 0x7F), ("DDR", 0x2)]);
    let (disk, gpt) = disk(&partitions);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("provisioning.zip");
    let mut heard = Heard::default();
    backup_archive_provisioning(&mut storage(&disk), &path, &mut heard.handler()).unwrap();

    // In the order of ProvisioningPartitions, not of the table.
    let entries = unzip(&path);
    let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            "DDR.bin",
            "DPP.bin",
            "MODEM_FSG.bin",
            "SEC.bin",
            "UEFI_BS_NV.bin"
        ]
    );
    for (name, data) in &entries {
        let partition = match name.strip_suffix(".bin").unwrap() {
            "UEFI_BS_NV" => "BACKUP_BS_NV",
            other => other,
        };
        assert_eq!(data, partition_bytes(&disk, &gpt, partition), "{name}");
    }
    assert_eq!(
        heard.messages[2..],
        [
            "Create backup of partition DDR (1/5)",
            "Create backup of partition DPP (2/5)",
            "Create backup of partition MODEM_FSG (3/5)",
            "Create backup of partition SEC (4/5)",
            "Create backup of partition UEFI_BS_NV (5/5)",
        ]
    );
    check_progress(&heard.progress, &[0x2, 0x20, 0x81, 0x3, 0x7F]);

    // Without BACKUP_BS_NV, UEFI_BS_NV itself.
    let (disk, gpt) = common::disk(PHONE);
    backup_archive_provisioning(&mut storage(&disk), &path, &mut Heard::default().handler())
        .unwrap();
    let entries = unzip(&path);
    let (_, nv) = entries
        .iter()
        .find(|(name, _)| name == "UEFI_BS_NV.bin")
        .unwrap();
    assert_eq!(nv, partition_bytes(&disk, &gpt, "UEFI_BS_NV"));
}

#[test]
fn a_phone_without_known_partitions_gives_an_archive_with_the_list_only() {
    let (disk, gpt) = disk(&[("SBL1", 4), ("TZ", 4)]);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.zip");
    backup_archive(&mut storage(&disk), &path, &mut Heard::default().handler()).unwrap();
    let entries = unzip(&path);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].1, gpt.to_xml().into_bytes());

    backup_archive_provisioning(&mut storage(&disk), &path, &mut Heard::default().handler())
        .unwrap();
    assert!(unzip(&path).is_empty());
}

/// A read error in the middle of a partition, after part of it was
/// written: no file under the name, no file left behind, and an earlier
/// file with the name as it was.
#[test]
fn a_backup_that_fails_half_way_leaves_no_file() {
    let (disk, gpt) = disk(PHONE);
    let main_os = gpt.partition("MainOS").unwrap().first_sector();
    let failing = || {
        MassStorage::new(FailingDisk {
            inner: storage(&disk).into_inner(),
            fail_from: main_os + 0x100,
        })
    };
    let folder = tempfile::tempdir().unwrap();
    let targets = targets(folder.path());
    std::fs::write(targets.main_os.as_ref().unwrap(), b"older backup").unwrap();

    let mut heard = Heard::default();
    let error = backup_files(&mut failing(), &targets, &mut heard.handler()).unwrap_err();
    assert!(
        matches!(&error, Error::Partition { partition, .. } if partition == "MainOS"),
        "{error}"
    );
    // EFIESP was done and stays, as in the original.
    assert_eq!(heard.written, ["efiesp.bin"]);
    assert_eq!(files_in(folder.path()), ["efiesp.bin", "mainos.bin"]);
    assert_eq!(
        std::fs::read(targets.main_os.as_ref().unwrap()).unwrap(),
        b"older backup"
    );
    // Two chunks of MainOS got through before the error.
    assert_eq!(
        heard.progress.last(),
        Some(&(0x80 + 0x100, 0x80 + 0x181 + 0x100))
    );

    for job in [
        Job::Archive(folder.path().join("a.zip")),
        Job::ProvisioningArchive(folder.path().join("a.zip")),
    ] {
        let failing_provisioning = || {
            MassStorage::new(FailingDisk {
                inner: storage(&disk).into_inner(),
                fail_from: gpt.partition("MODEM_FSG").unwrap().first_sector() + 0x80,
            })
        };
        let mut storage = match job {
            Job::Archive(_) => failing(),
            _ => failing_provisioning(),
        };
        let error = run(&mut storage, &job, &mut Heard::default().handler()).unwrap_err();
        assert!(matches!(error, Error::Partition { .. }), "{error}");
        assert_eq!(files_in(folder.path()), ["efiesp.bin", "mainos.bin"]);
    }
}

#[test]
fn a_cancelled_backup_leaves_no_file() {
    let (disk, _) = disk(PHONE);
    let folder = tempfile::tempdir().unwrap();
    let main_os_only = FileTargets {
        main_os: Some(folder.path().join("mainos.bin")),
        ..FileTargets::default()
    };
    for job in [
        Job::Files(main_os_only),
        Job::Archive(folder.path().join("a.zip")),
        Job::ProvisioningArchive(folder.path().join("p.zip")),
    ] {
        let mut heard = Heard {
            stop_at_progress: Some(1),
            ..Heard::default()
        };
        let error = run(&mut storage(&disk), &job, &mut heard.handler()).unwrap_err();
        assert!(matches!(error, Error::Cancelled), "{error}");
        assert_eq!(heard.progress.len(), 2, "{job:?}");
        assert!(heard.written.is_empty(), "{job:?}");
        assert!(files_in(folder.path()).is_empty(), "{job:?}");
    }

    // Stopped at a message.
    let mut stop = |event: wpi_backup::Event<'_>| match event {
        wpi_backup::Event::Message(text) if text.contains("Data") => {
            std::ops::ControlFlow::Break(())
        }
        _ => std::ops::ControlFlow::Continue(()),
    };
    let error = run(
        &mut storage(&disk),
        &Job::Files(targets(folder.path())),
        &mut stop,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Cancelled), "{error}");
    assert_eq!(files_in(folder.path()), ["efiesp.bin", "mainos.bin"]);
}

#[test]
fn a_folder_that_does_not_exist_is_an_error() {
    let (disk, _) = disk(PHONE);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("no-such-folder").join("a.zip");
    let error =
        backup_archive(&mut storage(&disk), &path, &mut Heard::default().handler()).unwrap_err();
    assert!(
        matches!(&error, Error::File { path: named, .. } if *named == path),
        "{error}"
    );
}

#[test]
fn an_encrypted_partition_is_copied_as_it_is() {
    let (mut disk, gpt) = disk(PHONE);
    let main_os = gpt.partition("MainOS").unwrap().first_sector() as usize * SECTOR_SIZE;
    disk[main_os + 3..main_os + 11].copy_from_slice(b"-FVE-FS-");
    let folder = tempfile::tempdir().unwrap();
    let targets = targets(folder.path());
    backup_files(
        &mut storage(&disk),
        &targets,
        &mut Heard::default().handler(),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(targets.main_os.as_ref().unwrap()).unwrap(),
        partition_bytes(&disk, &gpt, "MainOS")
    );

    let plan = Plan::files(&gpt, &targets).unwrap();
    assert_eq!(
        plan.encrypted_partitions(&mut storage(&disk)).unwrap(),
        ["MainOS"]
    );
}

#[test]
fn an_existing_file_is_replaced() {
    let (disk, gpt) = disk(PHONE);
    let folder = tempfile::tempdir().unwrap();
    let path: PathBuf = folder.path().join("efiesp.bin");
    std::fs::write(&path, vec![0xEE; 0x30000]).unwrap();
    let targets = FileTargets {
        efiesp: Some(path.clone()),
        ..FileTargets::default()
    };
    backup_files(
        &mut storage(&disk),
        &targets,
        &mut Heard::default().handler(),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        partition_bytes(&disk, &gpt, "EFIESP")
    );
}
