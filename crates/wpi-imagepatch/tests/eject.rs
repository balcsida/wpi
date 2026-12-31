//! The part of `SecureBootHack-V2-EFIESP` that the original tool does not
//! have: a phone in mass storage mode restarts when its disk is ejected, or
//! when the vendor request 40 57 50 49 ("@WPI") arrives on its control pipe.
//!
//! Checked on the `mobilestartup.efi` of a real image, which is not in this
//! repository: skipped when `WPI_TEST_FFU` names no FFU image (complete or
//! partial) of a version in [`COVERED`]. The digest of what was checked is
//! compared always.

use std::fs;
use std::path::Path;

use wpi_bytes::hex;
use wpi_imagepatch::{Donor, SECURE_BOOT_HACK_V2_EFIESP, default_engine};
use wpi_patch::{DirTarget, FileAction, FileDigest, PatchEngine, TargetFile};

/// A version whose machine code was read. The hashes are SHA-1.
struct Version {
    name: &'static str,
    original: &'static str,
    /// Patched as the original tool does it, without the restart.
    without_restart: &'static str,
    with_restart: &'static str,
    /// Of the whole entry in `PatchDefinitions.xml`, see [`entry_digest`].
    entry: &'static str,
}

/// The SCSI program answers a command it does not know at the first offset:
///
/// ```text
/// movs r5, #0             ->  b.w  eject
/// movs r3, #3
/// ```
///
/// The program looks at the class and vendor requests of the control pipe at
/// the second offset, after 0xFE (Get Max LUN), and acknowledges those it
/// does not know:
///
/// ```text
/// cmp  r3, #0xFF          ->  b.w  request
/// bne  acknowledge
/// ```
///
/// The third offset is in a function that the patch of the original tool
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
/// request: cmp r3, #0xFF      ; the first instruction from above
///         beq  reset_request  ; Bulk-Only Reset
///         ldr  r2, [r4]       ; the first four bytes of the request
///         movw r3, #0x5740
///         movt r3, #0x4950
///         cmp  r2, r3
///         bne  other
///         bl   reset
/// other:  b.w  acknowledge
/// reset_request: b.w back_to_it
/// ```
///
/// Each change is an offset, the bytes of Microsoft and the bytes of the
/// patch. The machine code of the covered versions is the same, byte for
/// byte, so the changes are too.
const CHANGES: [(usize, &str, &str); 3] = [
    (0x70D02, "00250323", "00F0FBB9"),
    (0x7021C, "FF2B70D1", "00F07BBF"),
    (
        0x710FC,
        "0DF1100B8CB000230393049305938DF8083006933B4B3A4804AA089349F2CA33ADF8243041F2D213ADF82630AA238DF828300D238DF82930",
        "1B2C06D13B7B022B03D1154690F7CCFF2A4600250323FFF7F8BDFF2B0AD0226845F24073C4F650139A4201D190F7BCFFFFF7E9B8FFF776B8",
    ),
];

const COVERED: [Version; 2] = [
    Version {
        name: "10.0.10586.318",
        original: "8E71D1F0255E8C71BDE6F8D3780C4827C244375B",
        without_restart: "619484E25618AFE34A651741921430520CF51DDD",
        with_restart: "C54070BD82FA40C34231CD71D31A4F6C9D88BC92",
        entry: "EDDE53C76E0DEBF78E1898C89B6D8F8913451B40",
    },
    Version {
        name: "10.0.10586.494",
        original: "B03EA0984975D4025960C87527E8760B58C504F3",
        without_restart: "ED4CE6DD96EF4FA440B6898EFD4AE9EB1025D10A",
        with_restart: "D94AE8C8326CB16724BD07E090AAD620D2B90910",
        entry: "508F23A2070A85E2A6267422D38B2E61028C57EE",
    },
];

fn sha1(content: &[u8]) -> String {
    hex::encode_upper(&FileDigest::of(content).sha1, "")
}

/// The entry of `version` in the patch definitions.
fn entry_of<'a>(engine: &'a PatchEngine, version: &Version) -> &'a TargetFile {
    &engine
        .definition(SECURE_BOOT_HACK_V2_EFIESP)
        .unwrap()
        .target_versions
        .iter()
        .find(|target| target.description == version.name)
        .unwrap()
        .target_files[0]
}

/// The SHA-1 of every hash, offset and byte of an entry, with the older
/// patches it lists.
fn entry_digest(file: &TargetFile) -> String {
    fn add(file: &TargetFile, all: &mut Vec<u8>) {
        all.extend([&file.hash_original[..], &file.hash_patched].concat());
        for patch in &file.patches {
            all.extend(patch.address.to_le_bytes());
            all.extend([&patch.original_bytes[..], &patch.patched_bytes].concat());
        }
        for older in &file.obsolete {
            add(older, all);
        }
    }
    let mut all = Vec::new();
    add(file, &mut all);
    sha1(&all)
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

/// When this fails, the patch is no longer the one that was checked: run the
/// test below with `WPI_TEST_FFU` before the new digest goes in.
#[test]
fn the_restart_patch_is_the_one_that_was_checked() {
    let engine = default_engine().unwrap();
    for version in &COVERED {
        assert_eq!(entry_digest(entry_of(&engine, version)), version.entry);
    }
}

#[test]
fn the_restart_patch_fits_the_real_file() {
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
    let file = entry_of(&engine, version);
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
    assert_eq!(sha1(&patched), version.with_restart);
    for (offset, before, after) in CHANGES {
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
    assert_eq!(sha1(&old), version.without_restart);
    // The three changes, and the checksum of the file, are all that is new.
    let mut added = old.clone();
    for (offset, _, after) in CHANGES {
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
