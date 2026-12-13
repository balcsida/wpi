//! The port against the original: the three backup tasks of
//! `BackupViewModel` were run on images of a phone disk by
//! `rust/tools/oracle/usb/wpi-backup.ps1`, and recorded. The same images go through
//! the port here.
//!
//! Skipped when `WPI_ORACLE_DIR` is not set.

mod common;

use std::ops::ControlFlow;
use std::path::Path;

use common::*;
use serde_json::Value;
use wpi_backup::{Error, FAILURE_MESSAGE, FileTargets, Job, SUCCESS_MESSAGE, run};
use wpi_gpt::Gpt;
use wpi_test_oracle::{Oracle, list, sha256, text};

/// What the port shows, as the script writes down what the original shows.
struct Shown {
    lines: Vec<String>,
    last_progress: Option<(u64, u64)>,
}

fn run_like_the_original(
    image: &[u8],
    record: &Value,
    folder: &Path,
) -> (Shown, Result<(), Error>) {
    let file = |key: &str| text(&record["files"], key).map(|name| folder.join(name));
    let job = match text(record, "task").unwrap() {
        "BackupTask" => Job::Files(FileTargets {
            efiesp: file("efiesp"),
            main_os: file("main_os"),
            data: file("data"),
        }),
        "BackupArchiveTask" => Job::Archive(folder.join("backup.zip")),
        "BackupArchiveProvisioningTask" => Job::ProvisioningArchive(folder.join("backup.zip")),
        other => panic!("there is no test for the task {other}"),
    };
    let mut shown = Shown {
        lines: Vec::new(),
        last_progress: None,
    };
    let result = run(&mut storage(image), &job, &mut |event| {
        match event {
            wpi_backup::Event::Message(message) => {
                shown.lines.push(format!("BusyViewModel: {message}"))
            }
            wpi_backup::Event::Progress {
                sectors_done,
                sectors_total,
            } => shown.last_progress = Some((sectors_done, sectors_total)),
            wpi_backup::Event::Written(_) => {}
        }
        ControlFlow::Continue(())
    });
    let closing = if result.is_ok() {
        SUCCESS_MESSAGE
    } else {
        FAILURE_MESSAGE
    };
    shown.lines.push(format!("MessageViewModel: {closing}"));
    (shown, result.map(|_| ()))
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    list(value, key)
        .iter()
        .map(|line| line.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn backups_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let records = oracle.suite("usb/wpi-backup");
    assert!(
        !records.is_empty(),
        "no records; run rust/tools/oracle/usb-oracle.ps1 -Suite wpi-backup"
    );
    let mut names = Vec::new();
    for record in &records {
        let name = text(record, "name").unwrap();
        let image = oracle.blob(text(record, "image").unwrap());
        let folder = tempfile::tempdir().unwrap();
        let (shown, result) = run_like_the_original(&image, record, folder.path());
        let original = strings(record, "shown");

        if name.ends_with("broken-table") {
            // The original swallows the error of the partition table in the
            // archive tasks and reports success without writing anything.
            assert_eq!(
                original,
                [
                    "BusyViewModel: Initializing backup...",
                    "MessageViewModel: Successfully created a backup!"
                ],
                "{name}"
            );
            assert!(
                matches!(result, Err(Error::Storage(wpi_storage::Error::Gpt(_)))),
                "{name}: {result:?}"
            );
            assert_eq!(
                shown.lines,
                [
                    "BusyViewModel: Initializing backup...",
                    "MessageViewModel: Failed to create backup!"
                ]
            );
            assert!(list(record, "written").is_empty());
            assert!(files_in(folder.path()).is_empty(), "{name}");
            names.push(name);
            continue;
        }

        assert_eq!(shown.lines, original, "{name}: messages");
        if result.is_ok() {
            let progress = record["progress"].as_u64().unwrap();
            let maximum = record["maximum"].as_u64().unwrap();
            assert_eq!(
                shown.last_progress,
                Some((progress, maximum)),
                "{name}: progress"
            );
        } else {
            assert_eq!(record["progress"].as_u64(), Some(0), "{name}");
            assert_eq!(shown.last_progress, None, "{name}");
        }

        // The same files, with the same content; an archive is compared by
        // its entries, since the compressor and the times differ.
        let written: Vec<&str> = list(record, "written")
            .iter()
            .map(|file| text(file, "name").unwrap())
            .collect();
        assert_eq!(files_in(folder.path()), written, "{name}: files");
        match record["archive"].as_array() {
            None => {
                for file in list(record, "written") {
                    let data =
                        std::fs::read(folder.path().join(text(file, "name").unwrap())).unwrap();
                    assert_eq!(sha256(&data), text(file, "sha256").unwrap(), "{name}");
                }
            }
            Some(entries) => {
                let ours = unzip(&folder.path().join("backup.zip"));
                let ours: Vec<(String, u64, String)> = ours
                    .iter()
                    .map(|(entry, data)| (entry.clone(), data.len() as u64, sha256(data)))
                    .collect();
                let theirs: Vec<(String, u64, String)> = entries
                    .iter()
                    .map(|entry| {
                        (
                            text(entry, "name").unwrap().to_owned(),
                            entry["len"].as_u64().unwrap(),
                            text(entry, "sha256").unwrap().to_owned(),
                        )
                    })
                    .collect();
                assert_eq!(ours, theirs, "{name}: entries");
                for entry in entries {
                    assert!(
                        entry["compressed_len"].as_u64() < entry["len"].as_u64(),
                        "{name}: the original compresses"
                    );
                }
                // The archive is one the custom ROM flash of the port takes.
                let rom = wpi_unlock::RomArchive::open(&folder.path().join("backup.zip")).unwrap();
                assert_eq!(rom.entries().len(), entries.len(), "{name}");
            }
        }
        names.push(name);
    }
    eprintln!("compared with the original: {}", names.join(", "));
}

/// `Partitions.xml` of an archive is `GPT.WritePartitions(Stream)` of the
/// original; the records of the FFU images carry its text for the tables of
/// real phones.
#[test]
fn the_partition_list_is_written_as_the_original_writes_it() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let mut count = 0;
    for record in oracle.all() {
        let (Some(blob), Some(xml)) = (
            text(&record["gpt"], "buffer_blob"),
            text(&record["gpt"], "xml"),
        ) else {
            continue;
        };
        let gpt = Gpt::parse(oracle.blob(blob)).unwrap();
        assert_eq!(gpt.to_xml(), xml, "{}", text(record, "path").unwrap_or("?"));
        count += 1;
    }
    assert!(count > 0, "no records of partition tables");
    eprintln!("partition lists compared: {count}");
}
