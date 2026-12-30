//! Loads the `PatchDefinitions.xml` of the C# application, with the additions
//! of this port.
//!
//! The numbers below were counted in the file with a separate script, not
//! with this crate.

use std::collections::HashSet;

use wpi_patch::{PatchDefinition, PatchEngine, TargetFile, split_relative_path};

const PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/PatchDefinitions.xml"
);

fn load() -> PatchEngine {
    let xml = std::fs::read_to_string(PATH).unwrap();
    PatchEngine::from_xml(&xml).unwrap()
}

struct Counts {
    versions: usize,
    files: usize,
    patches: usize,
    obsolete_files: usize,
    obsolete_patches: usize,
}

fn count(definition: &PatchDefinition) -> Counts {
    let files = || {
        definition
            .target_versions
            .iter()
            .flat_map(|version| &version.target_files)
    };
    let obsolete = || files().flat_map(|file| &file.obsolete);
    Counts {
        versions: definition.target_versions.len(),
        files: files().count(),
        patches: files().map(|file| file.patches.len()).sum(),
        obsolete_files: obsolete().count(),
        obsolete_patches: obsolete().map(|file| file.patches.len()).sum(),
    }
}

#[test]
fn has_the_counted_definitions() {
    let engine = load();

    // Name, target versions, target files, patches, obsolete target files, patches of those.
    let expected = [
        ("RootAccess-MainOS", 34, 212, 1819, 14, 357),
        ("SecureBootHack-V1-EFIESP", 33, 66, 139, 2, 4),
        ("SecureBootHack-V1.1-EFIESP", 16, 16, 110, 0, 0),
        ("SecureBootHack-V2-EFIESP", 21, 21, 157, 3, 21),
        ("SecureBootHack-MainOS", 38, 76, 156, 0, 0),
    ];
    assert_eq!(engine.definitions().len(), expected.len());

    let mut total = [0; 5];
    for (definition, expected) in engine.definitions().iter().zip(expected) {
        let counts = count(definition);
        let found = (
            definition.name.as_str(),
            counts.versions,
            counts.files,
            counts.patches,
            counts.obsolete_files,
            counts.obsolete_patches,
        );
        assert_eq!(found, expected);
        total[0] += counts.versions;
        total[1] += counts.files;
        total[2] += counts.patches;
        total[3] += counts.obsolete_files;
        total[4] += counts.obsolete_patches;
    }
    assert_eq!(total, [142, 391, 2381, 19, 382]);
}

fn check_file(file: &TargetFile) {
    // Every hex field decoded, to bytes of the expected length.
    assert_eq!(file.hash_original.len(), 20, "{}", file.path);
    assert_eq!(file.hash_patched.len(), 20, "{}", file.path);
    assert_ne!(file.hash_original, file.hash_patched, "{}", file.path);
    assert!(!file.patches.is_empty(), "{}", file.path);
    for patch in &file.patches {
        assert!(!patch.original_bytes.is_empty(), "{}", file.path);
        assert_eq!(
            patch.original_bytes.len(),
            patch.patched_bytes.len(),
            "{}",
            file.path
        );
        assert_ne!(patch.original_bytes, patch.patched_bytes, "{}", file.path);
    }

    // Every path is accepted, and none starts with a backslash.
    let components = split_relative_path(&file.path).unwrap();
    assert_eq!(components.join("\\"), file.path);
}

#[test]
fn every_field_is_usable() {
    let engine = load();
    for definition in engine.definitions() {
        let mut descriptions = HashSet::new();
        for version in &definition.target_versions {
            assert!(
                descriptions.insert(version.description.as_str()),
                "{} lists {} twice",
                definition.name,
                version.description
            );
            assert!(!version.target_files.is_empty());
            for file in &version.target_files {
                check_file(file);
                for obsolete in &file.obsolete {
                    check_file(obsolete);
                    // An obsolete entry is an older patch of the same original file.
                    assert_eq!(obsolete.path, file.path);
                    assert_eq!(obsolete.hash_original, file.hash_original);
                    assert_ne!(obsolete.hash_patched, file.hash_patched);
                    assert!(obsolete.obsolete.is_empty());
                }
            }
        }
    }
}

#[test]
fn finds_the_definitions_that_the_callers_use() {
    let engine = load();
    for name in [
        "SecureBootHack-V1-EFIESP",
        "SecureBootHack-V1.1-EFIESP",
        "SecureBootHack-V2-EFIESP",
        "SecureBootHack-MainOS",
        "RootAccess-MainOS",
    ] {
        assert_eq!(engine.definition(name).unwrap().name, name);
    }

    let first = &engine
        .definition("rootaccess-mainos")
        .unwrap()
        .target_versions[0];
    assert_eq!(first.description, "8.10.12393.890");
    let kernel = &first.target_files[0];
    assert_eq!(kernel.path, r"Windows\System32\NTOSKRNL.EXE");
    assert_eq!(kernel.hash_original[..4], [0x72, 0xAB, 0x4E, 0x2A]);
    assert_eq!(kernel.hash_patched[..4], [0x71, 0xD3, 0xDC, 0x31]);
    assert_eq!(kernel.patches[0].address, 0x0023_F0C4);
    assert_eq!(kernel.patches[0].original_bytes, [0x33, 0xF0, 0xD1, 0xAA]);
    assert_eq!(kernel.patches[0].patched_bytes, [0xF3, 0xF0, 0xD1, 0xBA]);
    // The patches keep the order of the file, which is not the order of the addresses.
    assert_eq!(kernel.patches[1].address, 0x0000_0160);

    assert!(
        engine
            .definition("RootAccess-MainOS")
            .unwrap()
            .supports_version("8.10.12393.890")
    );
    assert!(
        !engine
            .definition("RootAccess-MainOS")
            .unwrap()
            .supports_version("8.10.12393")
    );
}
