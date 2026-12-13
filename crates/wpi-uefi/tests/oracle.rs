//! Compares this crate with the original C# code on real UEFI partitions.
//!
//! The inputs are the UEFI partitions of FFU images and of the emergency disk
//! images of Bootloader Spec A phones. See `wpi-test-oracle` for where the
//! reference results come from; without `WPI_ORACLE_DIR` the test skips itself.
//!
//! The LZMA encoder of this crate is not the one of the C# code, so a rebuilt
//! image is compared in two ways. With the compressed stream that the C# code
//! made, the image has to be the same, byte for byte. With the stream of this
//! crate, the image has to read back as the same volume, here and, through
//! `tools/oracle/verify-rust.ps1`, in the C# code.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use wpi_test_oracle::{
    ENV_VAR, Oracle, Value, flag, json, list, number, sha256, text, to_string_pretty,
};
use wpi_uefi::Uefi;

/// Compares the decompressed volume and the list of files with a record.
fn check_state(uefi: &Uefi, expected: &Value, what: &str) {
    assert_eq!(
        uefi.decompressed_image().len() as u64,
        number(expected, "decompressed_len"),
        "{what}: size of the decompressed volume"
    );
    assert_eq!(
        sha256(uefi.decompressed_image()),
        text(expected, "decompressed_sha256").unwrap(),
        "{what}: decompressed volume"
    );

    let files = uefi.files();
    let expected_files = list(expected, "efis");
    assert_eq!(files.len(), expected_files.len(), "{what}: number of files");
    for (file, expected) in files.iter().zip(expected_files) {
        let what = format!("{what}: file {} {:?}", file.guid, file.name);
        assert_eq!(
            file.guid.to_string(),
            text(expected, "guid").unwrap(),
            "{what}"
        );
        assert_eq!(file.name.as_deref(), text(expected, "name"), "{what}");
        assert_eq!(
            u64::from(file.file_type),
            number(expected, "type"),
            "{what}: type"
        );
        assert_eq!(
            u64::from(file.size),
            number(expected, "size"),
            "{what}: size"
        );
        assert_eq!(
            u64::from(file.file_offset),
            number(expected, "file_offset"),
            "{what}"
        );
        assert_eq!(
            u64::from(file.section_offset),
            number(expected, "section_offset"),
            "{what}"
        );
        assert_eq!(
            u64::from(file.binary_offset),
            number(expected, "binary_offset"),
            "{what}"
        );

        // The content as the C# code hands it out, or its failure to do so.
        let content = uefi.file_by_guid(file.guid);
        match text(expected, "sha256") {
            Some(hash) => assert_eq!(sha256(&content.unwrap().unwrap()), hash, "{what}: content"),
            None => assert!(content.is_err(), "{what}: content"),
        }
    }
}

fn check_layout(uefi: &Uefi, expected: &Value, what: &str) {
    let layout = uefi.layout();
    let fields = [
        ("padding_byte", u64::from(layout.padding_byte)),
        (
            "volume_header_offset",
            u64::from(layout.volume_header_offset),
        ),
        ("volume_size", u64::from(layout.volume_size)),
        ("volume_header_size", u64::from(layout.volume_header_size)),
        ("file_header_offset", u64::from(layout.file_header_offset)),
        (
            "section_header_offset",
            u64::from(layout.section_header_offset),
        ),
        (
            "compressed_sub_image_offset",
            u64::from(layout.compressed_offset),
        ),
        (
            "compressed_sub_image_size",
            u64::from(layout.compressed_size),
        ),
        (
            "decompressed_volume_section_header_offset",
            u64::from(layout.decompressed_volume_section_header_offset),
        ),
        (
            "decompressed_volume_header_offset",
            u64::from(layout.decompressed_volume_header_offset),
        ),
    ];
    for (name, value) in fields {
        assert_eq!(value, number(expected, name), "{what}: {name}");
    }
}

/// The LZMA stream inside an image that the C# code built.
fn compressed_stream(image: &[u8], uefi: &Uefi, size: u64) -> Vec<u8> {
    let start = uefi.layout().compressed_offset as usize;
    image[start..start + size as usize].to_vec()
}

/// New content for a file, made from the old content the way `oracle.ps1` makes it.
fn replacement(old: &[u8], delta: i64) -> Vec<u8> {
    let len = (old.len() as i64 + delta) as usize;
    (0..len)
        .map(|at| old.get(at).copied().unwrap_or(at as u8) ^ 0x5A)
        .collect()
}

#[derive(Default)]
struct Counts {
    images: usize,
    files: usize,
    rebuilt_identical: usize,
    rebuilt_own: usize,
    own_smaller: usize,
    patched_identical: usize,
    patch_refused: usize,
    replaced: usize,
    replace_refused: usize,
}

/// Images built with the encoder of this crate, for the C# code to read back.
struct RustOutput {
    dir: PathBuf,
    manifest: Vec<Value>,
}

impl RustOutput {
    fn save(&mut self, name: &str, image: &[u8], state: &Value) {
        fs::write(self.dir.join(name), image).unwrap();
        self.manifest.push(json!({
            "file": name,
            "sha256": sha256(image),
            "decompressed_sha256": state["decompressed_sha256"],
            "efis": state["efis"],
        }));
    }
}

fn check_image(
    oracle: &Oracle,
    bytes: &[u8],
    expected: &Value,
    what: &str,
    counts: &mut Counts,
    output: &mut RustOutput,
) {
    let parsed = Uefi::parse(bytes);
    if !flag(expected, "ok") {
        assert!(
            parsed.is_err(),
            "{what}: the original fails with {}",
            expected["error"]
        );
        return;
    }
    let uefi = parsed.unwrap_or_else(|error| panic!("{what}: {error}"));
    check_layout(&uefi, expected, what);
    check_state(&uefi, expected, what);
    assert_eq!(uefi.binary(), bytes);
    counts.images += 1;
    counts.files += uefi.files().len();

    // Lookup by name and by GUID text, in another case
    for lookup in list(expected, "lookups") {
        let key = text(lookup, "key").unwrap();
        let found = uefi.file(key).unwrap();
        assert_eq!(
            found.as_deref().map(sha256).as_deref(),
            text(lookup, "sha256"),
            "{what}: lookup of {key}"
        );
    }

    // Rebuilding without a change
    let rebuild = &expected["rebuild"];
    assert!(
        flag(rebuild, "ok"),
        "{what}: the original cannot rebuild its own input"
    );
    let reference = oracle.blob(text(rebuild, "blob").unwrap());
    {
        // With the stream of the C# encoder the image is the same.
        let stream = compressed_stream(
            &reference,
            &uefi,
            number(rebuild, "compressed_sub_image_size"),
        );
        let mut copy = uefi.clone();
        let image = copy.rebuild_with_compressed(&stream).unwrap();
        assert_eq!(
            sha256(&image),
            text(rebuild, "sha256").unwrap(),
            "{what}: rebuilt image"
        );
        assert_eq!(
            u64::from(copy.layout().compressed_size),
            number(rebuild, "compressed_sub_image_size")
        );
        counts.rebuilt_identical += 1;

        // And what the C# code built reads back as the same volume.
        check_state(&Uefi::parse(&reference).unwrap(), rebuild, what);
    }
    {
        // With the encoder of this crate the image reads back as the same volume.
        let mut copy = uefi.clone();
        let image = copy
            .rebuild()
            .unwrap_or_else(|error| panic!("{what}: rebuild: {error}"));
        assert_eq!(image.len(), bytes.len());
        check_state(&Uefi::parse(&image).unwrap(), rebuild, what);
        counts.rebuilt_own += 1;
        if u64::from(copy.layout().compressed_size) <= number(rebuild, "compressed_sub_image_size")
        {
            counts.own_smaller += 1;
        }
        output.save(
            &format!("{}-rebuilt.bin", &sha256(bytes)[..16]),
            &image,
            rebuild,
        );
    }

    // The patch that takes the Secure Boot checks out
    let patch = &expected["patch"];
    if flag(patch, "ok") {
        let reference = oracle.blob(text(patch, "blob").unwrap());
        let mut copy = uefi.clone();
        copy.patch_files()
            .unwrap_or_else(|error| panic!("{what}: patch: {error}"));
        check_state(&copy, patch, what);

        let stream = compressed_stream(
            &reference,
            &uefi,
            number(patch, "compressed_sub_image_size"),
        );
        let image = copy.rebuild_with_compressed(&stream).unwrap();
        assert_eq!(
            sha256(&image),
            text(patch, "sha256").unwrap(),
            "{what}: patched image"
        );
        counts.patched_identical += 1;

        // The whole operation with the encoder of this crate
        let mut copy = uefi.clone();
        let image = copy
            .patch()
            .unwrap_or_else(|error| panic!("{what}: patch: {error}"));
        check_state(&Uefi::parse(&image).unwrap(), patch, what);
        output.save(
            &format!("{}-patched.bin", &sha256(bytes)[..16]),
            &image,
            patch,
        );
    } else {
        assert!(
            uefi.clone().patch().is_err(),
            "{what}: the original refuses to patch this image"
        );
        counts.patch_refused += 1;
    }

    // Replacing files with content of the same size, smaller and larger
    for case in list(expected, "replacements") {
        let name = text(case, "name").unwrap();
        let delta = case["delta"].as_i64().unwrap();
        let what = format!("{what}: {name} replaced, {delta:+} bytes");

        let mut copy = uefi.clone();
        let old = copy.file(name).unwrap().unwrap();
        let result = copy.replace_file(name, &replacement(&old, delta));
        if flag(case, "ok") {
            result.unwrap_or_else(|error| panic!("{what}: {error}"));
            check_state(&copy, case, &what);
            counts.replaced += 1;
        } else {
            assert!(
                result.is_err(),
                "{what}: the original fails with {}",
                case["error"]
            );
            counts.replace_refused += 1;
        }
    }
}

#[test]
fn uefi_partitions_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };

    let dir = PathBuf::from(std::env::var_os(ENV_VAR).unwrap()).join("rust-out");
    fs::create_dir_all(&dir).unwrap();
    let mut output = RustOutput {
        dir,
        manifest: Vec::new(),
    };

    let mut seen = HashSet::new();
    let mut counts = Counts::default();
    for record in oracle.records("images").chain(oracle.records("disk")) {
        for image in list(record, "images") {
            let Some(expected) = image.get("uefi") else {
                continue;
            };
            let hash = text(image, "sha256").unwrap();
            if !seen.insert(hash.to_owned()) {
                continue;
            }
            let bytes = oracle.blob(text(image, "blob").unwrap());
            assert_eq!(sha256(&bytes), hash);
            check_image(
                &oracle,
                &bytes,
                expected,
                &format!("UEFI {}", &hash[..8]),
                &mut counts,
                &mut output,
            );
        }
    }

    assert!(counts.images > 0, "no UEFI partitions in the oracle folder");
    let manifest = to_string_pretty(&output.manifest).unwrap();
    fs::write(output.dir.join("uefi-manifest.json"), manifest).unwrap();

    eprintln!(
        "{} UEFI images with {} files read like the original; {} rebuilt and {} patched images are identical \
         given the same compressed stream; {} rebuilt with the encoder of this crate read back the same, \
         {} of them not larger than from the original encoder; {} patches refused by both; \
         {} file replacements identical and {} refused by both",
        counts.images,
        counts.files,
        counts.rebuilt_identical,
        counts.patched_identical,
        counts.rebuilt_own,
        counts.own_smaller,
        counts.patch_refused,
        counts.replaced,
        counts.replace_refused
    );
}
