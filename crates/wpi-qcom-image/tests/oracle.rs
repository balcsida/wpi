//! Compares this crate with the original C# code on real boot images.
//!
//! The inputs are the boot partitions of FFU images and of the emergency disk
//! images of Bootloader Spec A phones, and the flash programmers that come
//! with them. See `wpi-test-oracle` for where the reference results come
//! from; without `WPI_ORACLE_DIR` the tests skip themselves.

use std::collections::HashSet;
use std::fs;

use wpi_qcom_image::{
    QualcommPartition, QualcommPartitionHeaderType, Sbl1, Sbl2, Sbl3, parse_intel_hex,
    possible_loaders_for_root_key_hash,
};
use wpi_test_oracle::{Oracle, Value, flag, list, local_path, number, sha256, text};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

/// Checks a parsed header against a record. Returns whether the original
/// could parse the input.
fn check_header(result: Option<&QualcommPartition>, expected: &Value, what: &str) -> bool {
    if !flag(expected, "ok") {
        assert!(
            result.is_none(),
            "{what}: the original fails with {}",
            expected["error"]
        );
        return false;
    }
    let parsed = result.unwrap_or_else(|| panic!("{what}: the original can read this"));
    let header_type = match parsed.header_type {
        QualcommPartitionHeaderType::Long => "Long",
        QualcommPartitionHeaderType::Short => "Short",
    };
    assert_eq!(
        header_type,
        text(expected, "header_type").unwrap(),
        "{what}"
    );

    let fields = [
        ("header_offset", parsed.header_offset),
        ("image_offset", parsed.image_offset),
        ("image_address", parsed.image_address),
        ("image_size", parsed.image_size),
        ("code_size", parsed.code_size),
        ("signature_address", parsed.signature_address),
        ("signature_size", parsed.signature_size),
        ("signature_offset", parsed.signature_offset),
        ("certificates_address", parsed.certificates_address),
        ("certificates_size", parsed.certificates_size),
        ("certificates_offset", parsed.certificates_offset),
    ];
    for (name, value) in fields {
        assert_eq!(u64::from(value), number(expected, name), "{what}: {name}");
    }
    assert_eq!(
        parsed.root_key_hash.map(|hash| hex(&hash)).as_deref(),
        text(expected, "root_key_hash"),
        "{what}: root key hash"
    );
    true
}

#[test]
fn boot_partitions_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };

    let mut seen = HashSet::new();
    let (mut headers, mut sbl1s, mut sectors, mut sbl2s, mut sbl3s, mut refused) =
        (0, 0, 0, 0, 0, 0);
    for record in oracle.records("images").chain(oracle.records("disk")) {
        for image in list(record, "images") {
            let name = text(image, "partition").unwrap();
            let hash = text(image, "sha256").unwrap();
            if !seen.insert((name.to_ascii_uppercase(), hash.to_owned())) {
                continue;
            }
            let bytes = oracle.blob(text(image, "blob").unwrap());
            assert_eq!(sha256(&bytes), hash);
            let what = format!("{name} {}", &hash[..8]);

            headers += usize::from(check_header(
                QualcommPartition::parse(&bytes).ok().as_ref(),
                &image["qualcomm"],
                &what,
            ));

            // SBL1 as the Spec A code reads it, with its header at 0x2800.
            if let Some(expected) = image.get("sbl1") {
                let sbl1 = Sbl1::parse(&bytes);
                let partition = sbl1.as_ref().ok().map(|sbl1| &sbl1.partition);
                sbl1s += usize::from(check_header(partition, expected, &what));

                let extra = &image["extra_sector"];
                let header = unhex(text(extra, "header").unwrap());
                let sector = sbl1.and_then(|sbl1| sbl1.generate_extra_sector(&header));
                if flag(extra, "ok") {
                    assert_eq!(
                        hex(&sector.unwrap()),
                        text(extra, "sector").unwrap(),
                        "{what}: extra sector"
                    );
                    sectors += 1;
                } else {
                    assert!(sector.is_err(), "{what}: extra sector");
                    refused += 1;
                }
            }

            // The patches that take the signature checks out of SBL2 and SBL3.
            if let Some(expected) = image.get("patch") {
                let is_sbl2 = name.eq_ignore_ascii_case("SBL2");
                let patched = if is_sbl2 {
                    Sbl2::patch(&bytes)
                } else {
                    Sbl3::patch(&bytes)
                };
                if flag(expected, "ok") {
                    let patched = patched.unwrap_or_else(|error| panic!("{what}: {error}"));
                    assert_eq!(
                        sha256(&patched),
                        text(expected, "sha256").unwrap(),
                        "{what}: patch"
                    );
                    assert_ne!(patched, bytes, "{what}: the patch changes nothing");
                    if is_sbl2 {
                        sbl2s += 1;
                    } else {
                        sbl3s += 1;
                    }
                } else {
                    assert!(patched.is_err(), "{what}: patch");
                    refused += 1;
                }
            }
        }
    }

    assert!(headers > 0, "no boot partitions in the oracle folder");
    eprintln!(
        "{headers} boot partitions read like the original, {sbl1s} as Spec A SBL1; \
         {sectors} extra sectors, {sbl2s} SBL2 patches and {sbl3s} SBL3 patches are identical; \
         {refused} inputs are refused by both"
    );
}

#[test]
fn programmers_and_loader_lookup_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };

    let (mut files, mut hex_files, mut lookups, mut found) = (0, 0, 0, 0);
    for record in oracle.records("files") {
        for file in list(record, "files") {
            let path = local_path(text(file, "path").unwrap());
            let Ok(bytes) = fs::read(&path) else {
                eprintln!("skipped, file is gone: {}", path.display());
                continue;
            };
            assert_eq!(sha256(&bytes), text(file, "sha256").unwrap());
            let what = path.display().to_string();

            // The file as it is
            check_header(
                QualcommPartition::parse(&bytes).ok().as_ref(),
                &file["qualcomm"],
                &what,
            );
            files += 1;

            // And as Intel HEX text, which is how the loaders of Spec A phones come
            let decoded = parse_intel_hex(&bytes);
            assert_eq!(
                decoded.as_deref().map(sha256).as_deref(),
                text(file, "hex_sha256"),
                "{what}: hex decoding"
            );
            if let Some(decoded) = decoded {
                assert_eq!(decoded.len() as u64, number(file, "hex_len"));
                check_header(
                    QualcommPartition::parse(&decoded).ok().as_ref(),
                    &file["hex_qualcomm"],
                    &what,
                );
                hex_files += 1;
            }
        }

        for lookup in list(record, "loader_lookups") {
            let folder = local_path(text(lookup, "folder").unwrap());
            if !folder.is_dir() {
                continue;
            }
            let root_key_hash = text(lookup, "root_key_hash").map(unhex);
            let loaders = possible_loaders_for_root_key_hash(&folder, root_key_hash.as_deref());

            let mut actual: Vec<String> = loaders
                .iter()
                .map(|loader| sha256(&loader.binary))
                .collect();
            let mut expected: Vec<String> = list(lookup, "loaders")
                .iter()
                .map(|hash| hash.as_str().unwrap().to_owned())
                .collect();
            // The order is that of the directory listing, which differs
            // between file systems.
            if cfg!(not(windows)) {
                actual.sort();
                expected.sort();
            }
            assert_eq!(
                actual,
                expected,
                "loaders in {} for {:?}",
                folder.display(),
                lookup["root_key_hash"]
            );
            lookups += 1;
            found += actual.len();
        }
    }

    assert!(files > 0, "no programmer files to compare");
    eprintln!(
        "{files} files read like the original, {hex_files} of them decoded from Intel HEX; \
         {lookups} loader lookups give the same answer, {found} loaders found in total"
    );
}
