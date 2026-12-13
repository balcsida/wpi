//! Compares the patch engine with the original C# code on real EFIESP partitions.
//!
//! The inputs are the EFIESP partitions of FFU images, patched in place with
//! the definitions of `WPinternals/Assets/PatchDefinitions.xml`: by the C#
//! code through the FAT code of DiscUtils, and here through [`FatTarget`].
//! See `wpi-test-oracle` for where the reference results come from; without
//! `WPI_ORACLE_DIR` the test skips itself.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;

use wpi_patch::{FatTarget, PatchEngine};
use wpi_test_oracle::{Oracle, Value, flag, list, number, sha256, text};

/// Every file of a FAT image with the hash of its content, under its 8.3
/// path, which is how the C# side lists the files.
fn files(image: &[u8]) -> BTreeMap<String, String> {
    fn walk<T: fatfs::ReadWriteSeek>(
        dir: fatfs::Dir<'_, T>,
        prefix: &str,
        found: &mut BTreeMap<String, String>,
    ) {
        for entry in dir.iter() {
            let entry = entry.unwrap();
            let name = entry.short_file_name();
            if name == "." || name == ".." {
                continue;
            }
            let path = format!("{prefix}{name}");
            if entry.is_dir() {
                walk(entry.to_dir(), &format!("{path}\\"), found);
            } else {
                let mut content = Vec::new();
                entry.to_file().read_to_end(&mut content).unwrap();
                assert_eq!(content.len() as u64, entry.len(), "{path}");
                found.insert(path.to_uppercase(), sha256(&content));
            }
        }
    }

    // The file system is only read, but the FAT code wants storage that can be written.
    let mut copy = image.to_vec();
    let fs = fatfs::FileSystem::new(Cursor::new(&mut copy), fatfs::FsOptions::new()).unwrap();
    let mut found = BTreeMap::new();
    walk(fs.root_dir(), "", &mut found);
    found
}

fn recorded_files(value: &Value) -> BTreeMap<String, String> {
    value
        .as_object()
        .unwrap()
        .iter()
        .map(|(path, hash)| (path.to_uppercase(), hash.as_str().unwrap().to_owned()))
        .collect()
}

#[test]
fn patches_of_real_partitions_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };

    let definitions =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/PatchDefinitions.xml");
    let xml = fs::read(&definitions).unwrap();
    let engine = PatchEngine::from_xml(
        std::str::from_utf8(&xml)
            .unwrap()
            .trim_start_matches('\u{feff}'),
    )
    .unwrap();

    let (mut images, mut listed, mut patched, mut declined) = (0, 0, 0, 0);
    for record in oracle.records("fat") {
        assert_eq!(
            sha256(&xml),
            text(record, "definitions_sha256").unwrap(),
            "the reference was recorded with other patch definitions; run oracle.ps1 again"
        );
        let image = oracle.blob(text(record, "blob").unwrap());
        assert_eq!(sha256(&image), text(record, "sha256").unwrap());

        // Both sides see the same files with the same content.
        let original = files(&image);
        assert_eq!(original, recorded_files(&record["files"]));
        listed += original.len();
        images += 1;

        for case in list(record, "patches") {
            let name = text(case, "name").unwrap();
            let what = format!("{name} on EFIESP {}", &text(record, "sha256").unwrap()[..8]);

            let mut copy = image.clone();
            let mut target = FatTarget::new(Cursor::new(&mut copy)).unwrap();
            let result = engine.patch(&mut target, name);
            target.unmount().unwrap();

            if !flag(case, "ok") {
                assert!(
                    result.is_err(),
                    "{what}: the original fails with {}",
                    case["error"]
                );
                continue;
            }
            let report = result.unwrap_or_else(|error| panic!("{what}: {error}"));
            assert_eq!(report.is_some(), flag(case, "patched"), "{what}");

            // The same files changed, to the same content, and nothing else.
            let after = files(&copy);
            assert_eq!(after.len() as u64, number(case, "file_count"), "{what}");
            let changed: BTreeMap<String, String> = after
                .iter()
                .filter(|(path, hash)| original.get(*path) != Some(*hash))
                .map(|(path, hash)| (path.clone(), hash.clone()))
                .collect();
            assert_eq!(changed, recorded_files(&case["changed"]), "{what}");

            let Some(report) = report else {
                assert!(changed.is_empty(), "{what}: declined, but files changed");
                declined += 1;
                continue;
            };
            assert!(report.changed(), "{what}");
            assert!(!changed.is_empty(), "{what}");
            patched += 1;

            // A second run finds the partition patched and leaves it alone.
            let before_second_run = copy.clone();
            let mut target = FatTarget::new(Cursor::new(&mut copy)).unwrap();
            let again = engine.patch(&mut target, name).unwrap().unwrap();
            assert!(!again.changed(), "{what}: second run");
            target.unmount().unwrap();
            assert_eq!(
                files(&copy),
                files(&before_second_run),
                "{what}: second run"
            );

            // Restoring gives every file its original content back. The C#
            // code cannot do this on an image, so there is nothing to compare with.
            let mut target = FatTarget::new(Cursor::new(&mut copy)).unwrap();
            let restored = engine.restore(&mut target, name).unwrap().unwrap();
            assert!(restored.changed(), "{what}: restore");
            target.unmount().unwrap();
            assert_eq!(files(&copy), original, "{what}: restore");
        }
    }

    assert!(images > 0, "no FAT partitions in the oracle folder");
    eprintln!(
        "{images} EFIESP partitions with {listed} files read like the original; \
         {patched} patches give the same files, {declined} are declined by both"
    );
}
