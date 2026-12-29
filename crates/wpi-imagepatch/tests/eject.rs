//! The part of `SecureBootHack-V2-EFIESP` that the original tool does not
//! have: a phone in mass storage mode restarts when its disk is ejected.
//!
//! Checked on the `mobilestartup.efi` of a real image, which is not in this
//! repository: skipped when `WPI_TEST_FFU` names no FFU image (complete or
//! partial) of a version in [`COVERED`].

use std::fs;
use std::path::Path;

use wpi_bytes::hex;
use wpi_imagepatch::{Donor, SECURE_BOOT_HACK_V2_EFIESP, default_engine};
use wpi_patch::{DirTarget, FileAction, FileDigest};

/// A version whose machine code was read. The hashes are SHA-1.
struct Version {
    name: &'static str,
    original: &'static str,
    /// Patched as the original tool does it, without the eject.
    without_eject: &'static str,
    with_eject: &'static str,
    /// Offset, bytes of Microsoft and bytes of the patch.
    changes: [(usize, &'static str, &'static str); 2],
}

/// The SCSI program answers a command it does not know at the first offset:
///
/// ```text
/// movs r5, #0             ->  b.w  eject
/// movs r3, #3
/// ```
///
/// The second offset is in a function that the patch of the original tool
/// has turned into `return 0`, behind that return:
///
/// ```text
/// eject:  cmp  r4, #0x1B      ; START STOP UNIT?
///         bne  unknown
///         ldrb r3, [r7, #0xC] ; byte 4 of the command
///         cmp  r3, #2         ; LoEj set, Start and the power condition not
///         bne  unknown
///         mov  r5, r2
///         bl   reset          ; what the end of the program calls: a cold reset
///         mov  r2, r5
/// unknown: movs r5, #0        ; the two instructions from above
///         movs r3, #3
///         b.w  back
/// ```
const COVERED: [Version; 1] = [Version {
    name: "10.0.10586.318",
    original: "8E71D1F0255E8C71BDE6F8D3780C4827C244375B",
    without_eject: "619484E25618AFE34A651741921430520CF51DDD",
    with_eject: "BB81DDBE79F1C0E7611F446C4E3CB633117198A3",
    changes: [
        (0x70D02, "00250323", "00F0FBB9"),
        (
            0x710FC,
            "0DF1100B8CB000230393049305938DF8083006933B4B3A4804AA",
            "1B2C06D13B7B022B03D1154690F7CCFF2A4600250323FFF7F8BD",
        ),
    ],
}];

fn sha1(content: &[u8]) -> String {
    hex::encode_upper(&FileDigest::of(content).sha1, "")
}

/// The checksum of a PE file, and the one in its header.
fn pe_checksum(file: &[u8]) -> (u32, u32) {
    let word = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
    let field = word(0x3C) as usize + 0x58;
    let mut sum = 0u32;
    for (index, pair) in file.chunks(2).enumerate() {
        if !(field..field + 4).contains(&(index * 2)) {
            sum += u32::from(pair[0]) | u32::from(*pair.get(1).unwrap_or(&0)) << 8;
            sum = (sum & 0xFFFF) + (sum >> 16);
        }
    }
    (sum + file.len() as u32, word(field))
}

#[test]
fn the_eject_patch_fits_the_real_file() {
    let Some(ffu) = std::env::var_os("WPI_TEST_FFU") else {
        eprintln!("WPI_TEST_FFU is not set; skipping the test with a real mobilestartup.efi");
        return;
    };
    let original = Donor::Ffu(Path::new(&ffu)).mobile_startup().unwrap();
    let Some(version) = COVERED.iter().find(|v| v.original == sha1(&original)) else {
        eprintln!("WPI_TEST_FFU has another mobilestartup.efi; skipping the test");
        return;
    };

    let engine = default_engine().unwrap();
    let file = &engine
        .definition(SECURE_BOOT_HACK_V2_EFIESP)
        .unwrap()
        .target_versions
        .iter()
        .find(|target| target.description == version.name)
        .unwrap()
        .target_files[0];
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(file.path.replace('\\', "/"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut target = DirTarget::new(folder.path());

    fs::write(&path, &original).unwrap();
    let report = engine
        .patch(&mut target, SECURE_BOOT_HACK_V2_EFIESP)
        .unwrap()
        .unwrap();
    assert_eq!(report.description, version.name);
    let patched = fs::read(&path).unwrap();
    assert_eq!(sha1(&patched), version.with_eject);
    for (offset, before, after) in version.changes {
        let place = offset..offset + before.len() / 2;
        assert_eq!(hex::encode_upper(&original[place.clone()], ""), before);
        assert_eq!(hex::encode_upper(&patched[place], ""), after);
    }
    for content in [&original, &patched] {
        let (computed, stored) = pe_checksum(content);
        assert_eq!(computed, stored);
    }

    // A phone that was unlocked before gets the patch by the same step, and
    // both can be put back.
    let mut old = original.clone();
    for patch in &file.obsolete[0].patches {
        let start = patch.address as usize;
        old[start..start + patch.patched_bytes.len()].copy_from_slice(&patch.patched_bytes);
    }
    assert_eq!(sha1(&old), version.without_eject);
    // The two changes, and the checksum of the file, are all that is new.
    let mut added = old.clone();
    for (offset, _, after) in version.changes {
        let after = hex::decode(after).unwrap();
        added[offset..offset + after.len()].copy_from_slice(&after);
    }
    let checksum = pe_checksum(&added).0.to_le_bytes();
    added[0x138..0x13C].copy_from_slice(&checksum);
    assert!(added == patched);

    fs::write(&path, &old).unwrap();
    engine
        .patch(&mut target, SECURE_BOOT_HACK_V2_EFIESP)
        .unwrap()
        .unwrap();
    assert!(fs::read(&path).unwrap() == patched);
    for unlocked in [&old, &patched] {
        fs::write(&path, unlocked).unwrap();
        let report = engine
            .restore(&mut target, SECURE_BOOT_HACK_V2_EFIESP)
            .unwrap()
            .unwrap();
        assert_ne!(report.files[0].action, FileAction::Unchanged);
        assert!(fs::read(&path).unwrap() == original);
    }
}
