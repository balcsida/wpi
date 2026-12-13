//! Compares this crate with the original C# code on real FFU images.
//!
//! See `wpi-test-oracle` for where the reference results come from; without
//! `WPI_ORACLE_DIR` the test skips itself. What the original does with the
//! partition table of each image is compared in the tests of `wpi-gpt`.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use wpi_ffu::{Error, Ffu, FileSource};
use wpi_test_oracle::{Oracle, Value, flag, list, local_path, number, sha256, text};

fn check_reads(ffu: &mut Ffu<FileSource>, record: &Value) {
    let (mut hashed, mut missing, mut sampled) = (0, 0, 0);
    for partition in list(&record["gpt"], "partitions") {
        let name = text(partition, "name").unwrap();

        // The C# code fails with an index error for a partition that starts
        // past the last chunk of the image. Here that is simply "not present".
        let present = ffu.is_partition_present(name).unwrap();
        match partition["present"].as_bool() {
            Some(expected) => assert_eq!(present, expected, "presence of {name}"),
            None => assert!(!present, "presence of {name}"),
        }

        if let Some(expected) = text(partition, "sha256") {
            let data = ffu.get_partition(name).unwrap();
            assert_eq!(sha256(&data), expected, "content of {name}");
            hashed += 1;
        } else if text(partition, "read_error") == Some("WPinternalsException") {
            assert!(
                matches!(ffu.get_partition(name), Err(Error::PartialImage)),
                "{name} should be missing from the partial image"
            );
        }
    }

    for sample in list(record, "samples") {
        let start = number(sample, "start_sector");
        let count = number(sample, "sector_count");
        let result = ffu.get_sectors(start, count);
        match (text(sample, "sha256"), text(sample, "error")) {
            (Some(expected), _) => {
                assert_eq!(
                    sha256(&result.unwrap()),
                    expected,
                    "sectors {start:#x}+{count:#x}"
                );
                sampled += 1;
            }
            (None, Some("WPinternalsException")) => {
                assert!(
                    matches!(result, Err(Error::PartialImage)),
                    "sectors {start:#x}+{count:#x} should be missing"
                );
                missing += 1;
            }
            // An index error in the C# code: sectors past the last chunk of
            // the image. They read as zeros here.
            (None, _) => assert!(result.unwrap().iter().all(|&byte| byte == 0)),
        }
    }
    eprintln!(
        "  {hashed} partitions and {sampled} sector ranges have the same content, {missing} ranges are missing in both"
    );
}

fn check_extents(ffu: &Ffu<FileSource>, record: &Value) {
    let sets = record["extents"].as_object().unwrap();
    assert!(!sets.is_empty());
    for (set, value) in sets {
        let names: Vec<&str> = list(value, "names")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let expected: Vec<(u64, u64)> = list(value, "extents")
            .iter()
            .map(|pair| (pair[0].as_u64().unwrap(), pair[1].as_u64().unwrap()))
            .collect();
        let actual = ffu.file_extents(|p| names.contains(&p.name.as_str()));
        assert_eq!(actual, expected, "extents of set {set}");
    }
}

fn check_hash_table(ffu: &Ffu<FileSource>, path: &Path, record: &Value) {
    let mut source = FileSource::open(path).unwrap();
    let cases = list(record, "verify");
    assert!(!cases.is_empty());
    for case in cases {
        let offset = number(case, "file_offset");
        let len = number(case, "chunk_count") * ffu.chunk_size();
        let mut data = vec![0u8; len as usize];
        source.seek(SeekFrom::Start(offset)).unwrap();
        source.read_exact(&mut data).unwrap();

        assert_eq!(
            ffu.verify_chunks(offset, &data).unwrap(),
            flag(case, "intact")
        );
        let damaged_at = data.len() - 9;
        data[damaged_at] ^= 0x40;
        assert_eq!(
            ffu.verify_chunks(offset, &data).unwrap(),
            flag(case, "damaged")
        );
    }
}

/// Returns whether the image was there to be checked.
fn check_image(record: &Value) -> bool {
    let path = local_path(text(record, "path").unwrap());
    if !path.exists() {
        eprintln!("skipped, file is gone: {}", path.display());
        return false;
    }
    eprintln!("checking {}", path.display());

    assert!(wpi_ffu::is_ffu(&path).unwrap());
    let mut ffu = Ffu::open(&path).unwrap();

    assert_eq!(ffu.is_partial(), flag(record, "is_partial"));
    assert_eq!(ffu.platform_id(), text(record, "platform_id").unwrap());
    assert_eq!(ffu.chunk_size(), number(record, "chunk_size"));
    assert_eq!(
        ffu.security_header().len() as u64,
        number(record, "security_header_len")
    );
    assert_eq!(
        ffu.image_header().len() as u64,
        number(record, "image_header_len")
    );
    assert_eq!(
        ffu.store_header().len() as u64,
        number(record, "store_header_len")
    );
    assert_eq!(
        sha256(ffu.security_header()),
        text(record, "security_header_sha256").unwrap()
    );
    assert_eq!(
        sha256(ffu.image_header()),
        text(record, "image_header_sha256").unwrap()
    );
    assert_eq!(
        sha256(ffu.store_header()),
        text(record, "store_header_sha256").unwrap()
    );
    assert_eq!(ffu.header_size(), number(record, "header_size"));
    assert_eq!(ffu.payload_size(), number(record, "payload_size"));
    assert_eq!(ffu.total_size(), number(record, "total_size"));
    assert_eq!(ffu.total_chunk_count(), number(record, "total_chunk_count"));

    // The partition table as read from the image. What can be done with it
    // is compared in the tests of wpi-gpt, from this same buffer.
    let gpt = &record["gpt"];
    assert_eq!(
        sha256(ffu.gpt().buffer()),
        text(gpt, "buffer_sha256").unwrap()
    );
    assert_eq!(ffu.gpt().to_xml(), text(gpt, "xml").unwrap());

    assert_eq!(
        ffu.firmware_version().unwrap().as_deref(),
        text(record, "firmware_version")
    );
    match text(record, "os_version") {
        Some(expected) => assert_eq!(ffu.os_version().unwrap().to_string(), expected),
        None => assert!(ffu.os_version().is_err()),
    }

    check_reads(&mut ffu, record);
    check_extents(&ffu, record);
    check_hash_table(&ffu, &path, record);
    true
}

#[test]
fn matches_the_original_on_real_images() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };

    let checked = oracle
        .records("ffu")
        .filter(|record| check_image(record))
        .count();
    assert!(checked > 0, "no FFU images to compare");
    eprintln!("{checked} images compared with the original");
}
