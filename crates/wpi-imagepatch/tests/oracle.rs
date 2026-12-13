//! Compares the crate with what the original does, on the records of
//! `tools/oracle/usb/wpi-imagepatch.ps1`.
//!
//! Every test is skipped when `WPI_ORACLE_DIR` is not set. The test of the
//! image commands needs the FFU images that the records name, and several
//! GB below the target folder for the MainOS partitions it takes out of
//! them; they are removed again. When `WPI_IMAGEPATCH_KEEP_DIR` names a
//! folder, the images that the port wrote are left there with manifests,
//! for the `-Verify` mode of the script, which reads them with DiscUtils and
//! the patch engine of the original.

mod common;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::BufWriter;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde_json::Value;
use wpi_gpt::Gpt;
use wpi_imagepatch::{
    BCD_PATH, Donor, EfiespProfile, Error, FatVolume, FileVolume, ImageCommand,
    MOBILE_STARTUP_PATH, PayloadPart, ROOT_ACCESS_MAIN_OS, SECURE_BOOT_HACK_MAIN_OS,
    SECURE_BOOT_HACK_V2_EFIESP, default_engine, efiesp_flash_payload, first_efiesp_sector_count,
    has_new_bootloader, has_v11_patches, open_fat_image, open_ntfs_image, patch_efiesp,
    relock_volumes, run_image_command, run_image_command_on_files, undo_efiesp_flash_payload,
    unlock_definition,
};
use wpi_patch::{DirTarget, PatchTarget};
use wpi_storage::{MassStorage, NtfsTarget, StreamDisk};
use wpi_test_oracle::{Oracle, flag, list, local_path, number, sha256, text};

use common::*;

// ---------------------------------------------------------------------------
// Outcomes
// ---------------------------------------------------------------------------

/// Checks that the port failed where the original threw, in the same way
/// where the kind of failure is known.
fn assert_same_outcome<T: std::fmt::Debug>(
    recorded: &Value,
    ours: &wpi_imagepatch::Result<T>,
    context: &str,
) {
    let ok = flag(recorded, "ok");
    match (ok, ours) {
        (true, Ok(_)) => {}
        (true, Err(error)) => panic!("{context}: the original succeeded, the port failed: {error}"),
        (false, Ok(value)) => panic!(
            "{context}: the original failed with {}, the port succeeded: {value:?}",
            recorded["error"]
        ),
        (false, Err(error)) => {
            let kind = text(&recorded["error"], "type").unwrap();
            let message = text(&recorded["error"], "message").unwrap();
            match kind {
                "WPinternals.HelperClasses.WPinternalsException" => match error {
                    Error::Failed { message: ours, .. } => {
                        assert_eq!(*ours, message, "{context}");
                    }
                    other => panic!(
                        "{context}: the original failed with \"{message}\", the port with {other}"
                    ),
                },
                "System.NullReferenceException" => assert!(
                    matches!(error, Error::PartitionNotFound(_)),
                    "{context}: the original met a null reference, the port {error}"
                ),
                "System.DivideByZeroException" => assert!(
                    matches!(error, Error::ChunkSizeTooSmall(_)),
                    "{context}: the original divided by zero, the port {error}"
                ),
                // Out of range of an array or a list: data that does not fit.
                "System.IndexOutOfRangeException"
                | "System.ArgumentException"
                | "System.ArgumentOutOfRangeException" => {
                    assert!(
                        matches!(error, Error::EfiespTooShort(_) | Error::DoesNotFit(_)),
                        "{context}: the original failed with {kind}, the port {error}"
                    )
                }
                other => panic!(
                    "{context}: no rule for the failure {other} of the original ({message}); the port: {error}"
                ),
            }
        }
    }
}

fn parts_json(parts: &[PayloadPart]) -> Vec<(u64, u64, String)> {
    parts
        .iter()
        .map(|part| {
            (
                u64::from(part.start_sector),
                part.data.len() as u64,
                sha256(&part.data),
            )
        })
        .collect()
}

fn recorded_parts(value: &Value) -> Vec<(u64, u64, String)> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|part| {
            (
                number(part, "start_sector"),
                number(part, "len"),
                text(part, "sha256").unwrap().to_owned(),
            )
        })
        .collect()
}

fn compare_parts(recorded: &Value, ours: &wpi_imagepatch::Result<Vec<PayloadPart>>, context: &str) {
    assert_same_outcome(recorded, ours, context);
    if let Ok(parts) = ours {
        assert_eq!(
            parts_json(parts),
            recorded_parts(&recorded["value"]),
            "{context}"
        );
    }
}

// ---------------------------------------------------------------------------
// The first sector count and the payloads
// ---------------------------------------------------------------------------

#[test]
fn payloads_agree_with_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        eprintln!("WPI_ORACLE_DIR is not set; skipped");
        return;
    };
    let mut cases = 0;
    let mut payloads = 0;
    // The second part depends on the new EFIESP and two counts only, which
    // repeat between the FFU images; its hash is computed once.
    let mut second_parts: HashMap<(usize, usize, usize, usize), String> = HashMap::new();

    for record in records(&oracle, "sector-count") {
        let efiesp = oracle.blob(text(&record, "efiesp_blob").unwrap());
        assert_eq!(sha256(&efiesp), text(&record, "efiesp_sha256").unwrap());
        let profile = EfiespProfile {
            efiesp,
            chunk_size: number(&record, "chunk_size"),
        };
        let gpt_bytes = oracle.blob(text(&record, "gpt_blob").unwrap());
        let name = local_path(text(&record, "ffu").unwrap())
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();

        for case in list(&record, "cases") {
            let size = number(case, "size");
            let spec_b = flag(case, "spec_b");
            let context = format!("{name}: size {size:#x}, Spec B {spec_b}");
            let mut gpt = Gpt::parse(gpt_bytes.clone()).unwrap();
            let efiesp = gpt.partition_mut("EFIESP").unwrap();
            assert_eq!(efiesp.first_sector(), number(case, "first_sector"));
            let first = efiesp.first_sector();
            efiesp.set_last_sector(first + size - 1);

            let count = first_efiesp_sector_count(&gpt, &profile, spec_b);
            assert_same_outcome(&case["count"], &count, &context);
            if let Ok(count) = count {
                assert_eq!(
                    u64::from(count),
                    number(&case["count"], "value"),
                    "{context}"
                );
            }
            compare_parts(
                &case["undo"],
                &undo_efiesp_flash_payload(&gpt, &profile, spec_b),
                &format!("{context}: undo"),
            );

            for payload in list(case, "payloads") {
                let new_len = number(payload, "new_len") as usize;
                let seed = number(payload, "seed") as usize;
                let context = format!("{context}: new EFIESP of {new_len:#x} bytes");
                let new_efiesp = fill(new_len, seed);
                let ours = efiesp_flash_payload(&new_efiesp, &gpt, &profile, spec_b);
                assert_same_outcome(&payload["parts"], &ours, &context);
                let Ok(parts) = ours else { continue };
                let recorded = recorded_parts(&payload["parts"]["value"]);
                assert_eq!(parts.len(), recorded.len(), "{context}");
                assert_eq!(parts.len(), 2, "{context}");
                assert_eq!(
                    (
                        u64::from(parts[0].start_sector),
                        parts[0].data.len() as u64,
                        sha256(&parts[0].data)
                    ),
                    recorded[0],
                    "{context}: first part"
                );
                let reserved = u16::from_le_bytes([profile.efiesp[0x0E], profile.efiesp[0x0F]]);
                let key = (new_len, seed, usize::from(reserved), parts[1].data.len());
                let hash = second_parts
                    .entry(key)
                    .or_insert_with(|| sha256(&parts[1].data))
                    .clone();
                assert_eq!(
                    (
                        u64::from(parts[1].start_sector),
                        parts[1].data.len() as u64,
                        hash
                    ),
                    recorded[1],
                    "{context}: second part"
                );
                payloads += 1;
            }
            cases += 1;
        }

        // A partition table without EFIESP.
        let mut gpt = Gpt::parse(gpt_bytes.clone()).unwrap();
        "EFIESX".clone_into(&mut gpt.partition_mut("EFIESP").unwrap().name);
        let missing = &record["missing_efiesp"];
        assert_same_outcome(
            &missing["count"],
            &first_efiesp_sector_count(&gpt, &profile, true),
            &name,
        );
        compare_parts(
            &missing["undo"],
            &undo_efiesp_flash_payload(&gpt, &profile, true),
            &name,
        );
        compare_parts(
            &missing["parts"],
            &efiesp_flash_payload(&profile.efiesp, &gpt, &profile, true),
            &name,
        );
    }
    println!("{cases} partition sizes, {payloads} payloads agree with the original");
    assert!(cases > 0);
}

// ---------------------------------------------------------------------------
// The unlock of an EFIESP partition
// ---------------------------------------------------------------------------

/// Checks an EFIESP image of the port against the state of the original:
/// the files, the BCD store, and where the two images differ.
/// The BCD store, as the FAT code lists it.
const BCD_FILE: &str = r"EFI\MICROS~1\BOOT\BCD";

fn check_efiesp_state(
    oracle: &Oracle,
    pristine: &[u8],
    ours: &[u8],
    state: &Value,
    replaced: bool,
    context: &str,
) {
    let mut our_files = fat_files(ours);
    let mut their_files = recorded_files(&state["files"]);
    if flag(&state["bcd_tree"], "ok") {
        assert_eq!(
            bcd_tree_of_image(ours),
            recorded_tree(&state["bcd_tree"]["value"]),
            "{context}: BCD"
        );
        // The same tree may be stored in other bytes: the hive writers place
        // new cells differently.
        our_files.remove(BCD_FILE);
        their_files.remove(BCD_FILE);
    }
    assert_eq!(our_files, their_files, "{context}: files");

    // Our changes are in the structures of the file system and in the files
    // whose content changed.
    let pristine_files = fat_files(pristine);
    let our_files = fat_files(ours);
    let layout = FatLayout::read(ours);
    let mut allowed = std::collections::BTreeSet::new();
    for (path, hash) in &our_files {
        if pristine_files.get(path) != Some(hash) {
            allowed.extend(layout.file(path));
        }
    }
    for sector in changed_sectors(pristine, ours) {
        assert!(
            layout.is_metadata(sector) || allowed.contains(&sector),
            "{context}: sector {sector} changed outside the patched files"
        );
    }

    // The image of the original differs from ours only in the structures
    // of the file system (times of modification), and where a replaced file
    // was put into other clusters.
    let theirs = rebuild_image(oracle, pristine, state);
    let their_layout = FatLayout::read(&theirs);
    let mobile_startup = r"WINDOWS\SYSTEM32\BOOT\MOBILE~1.EFI";
    let mut moved = layout.file(mobile_startup);
    moved.extend(their_layout.file(mobile_startup));
    // The store is compared as a tree above.
    let mut store = layout.file(BCD_FILE);
    store.extend(their_layout.file(BCD_FILE));
    let differing = changed_sectors(&theirs, ours);
    for sector in &differing {
        let explained = layout.is_metadata(*sector)
            || store.contains(sector)
            || their_layout.is_metadata(*sector)
            || (replaced
                && (moved.contains(sector)
                    || layout.free_sectors.contains(sector)
                    || their_layout.free_sectors.contains(sector)));
        assert!(
            explained,
            "{context}: sector {sector} differs from the image of the original"
        );
    }
}

#[test]
fn efiesp_unlock_agrees_with_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        eprintln!("WPI_ORACLE_DIR is not set; skipped");
        return;
    };
    let engine = default_engine().unwrap();
    let mut keep = Keep::from_env("patch-efiesp");
    let mut kept = std::collections::BTreeSet::new();
    let mut checked = 0;

    for record in records(&oracle, "patch-efiesp") {
        let pristine = oracle.blob(text(&record, "efiesp_blob").unwrap());
        assert_eq!(sha256(&pristine), text(&record, "efiesp_sha256").unwrap());
        let donor = oracle.blob(text(&record, "donor_efiesp_blob").unwrap());
        let spec_b = flag(&record, "spec_b");
        let name = format!(
            "{} with {}, Spec {}",
            local_path(text(&record, "ffu").unwrap())
                .file_name()
                .unwrap()
                .to_string_lossy(),
            local_path(text(&record, "donor").unwrap())
                .file_name()
                .unwrap()
                .to_string_lossy(),
            if spec_b { "B" } else { "A" }
        );

        let mut image = pristine.clone();
        let first = patch_efiesp(&engine, &mut image, &Donor::Efiesp(&donor), spec_b);
        assert_same_outcome(&record["first"], &first, &name);
        // A failure comes after the donor was tried, which wrote its file.
        let replaced = first.as_ref().map_or(true, |unlock| unlock.used_donor);
        check_efiesp_state(
            &oracle,
            &pristine,
            &image,
            &record["first"]["state"],
            replaced,
            &name,
        );

        // A second run changes nothing.
        let before = image.clone();
        let second = patch_efiesp(&engine, &mut image, &Donor::Efiesp(&donor), spec_b);
        assert_same_outcome(&record["second"], &second, &format!("{name}: second run"));
        // A second run that fails writes the file of the donor again, with
        // the same content. Only the times in its directory entry may
        // change then, in the original too (whether they do depends on the
        // clock), so the content of the files is what is compared.
        assert_eq!(fat_files(&image), fat_files(&before), "{name}: second run");
        let layout = FatLayout::read(&image);
        for sector in changed_sectors(&before, &image) {
            assert!(
                layout.is_metadata(sector),
                "{name}: second run changed sector {sector}"
            );
        }
        if let Ok(second) = &second {
            assert!(
                !second.used_donor && !second.report.changed() && !second.bcd_changed,
                "{name}"
            );
        }
        if first.is_err() {
            continue;
        }

        // The undo: the restores of the relock and its BCD edit.
        let unlocked = image.clone();
        let mut volume = FatVolume::new(std::io::Cursor::new(&mut image));
        let report = relock_volumes(&engine, Some(&mut volume), None).unwrap();
        for step in &report.restores {
            assert!(
                step.outcome.is_ok(),
                "{name}: {}: {:?}",
                step.definition,
                step.outcome
            );
        }
        assert_eq!(report.bcd_changed, Some(true), "{name}");
        assert_eq!(
            bcd_tree_of_image(&image),
            recorded_tree(&record["undo"]["bcd_tree"]["value"]),
            "{name}: BCD after the undo"
        );
        // Every file is back, except the store, whose hive was rewritten,
        // and a file of the donor, which is its own original now.
        let mut expected = fat_files(&pristine);
        let bcd = BCD_FILE.to_owned();
        let mut ours = fat_files(&image);
        assert!(ours.remove(&bcd).is_some() && expected.remove(&bcd).is_some());
        if replaced {
            let path = r"WINDOWS\SYSTEM32\BOOT\MOBILE~1.EFI".to_owned();
            let donor_file = fat_file(&donor, MOBILE_STARTUP_PATH);
            expected.insert(path, sha256(&donor_file));
        }
        assert_eq!(ours, expected, "{name}: files after the undo");

        // One unlocked and one relocked image of each FFU image for the
        // original to read back.
        let ffu = text(&record, "ffu").unwrap().to_owned();
        if keep.enabled() && kept.insert(ffu) {
            let file = format!("efiesp-{checked}");
            keep.efiesp(
                &format!("{file}-unlocked.img"),
                &unlocked,
                true,
                &[(unlock_definition(spec_b), true)],
            );
            keep.efiesp(&format!("{file}-relocked.img"), &image, false, &[]);
        }
        checked += 1;
    }
    keep.finish();
    println!("{checked} unlocks of EFIESP agree with the original, with second runs and undo");
    assert!(checked > 0);
}

// ---------------------------------------------------------------------------
// The checks of the root access flow
// ---------------------------------------------------------------------------

#[test]
fn root_access_checks_agree_with_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        eprintln!("WPI_ORACLE_DIR is not set; skipped");
        return;
    };
    let mut checked = 0;
    for record in records(&oracle, "disk") {
        let table = payload(&oracle, &record["gpt"]);
        let uefi = payload(&oracle, &record["uefi"]);
        let sectors = number(&record, "sectors") as usize;
        let mut disk = vec![0u8; sectors * SECTOR];
        let table_len = table.len().min(33 * SECTOR);
        disk[SECTOR..SECTOR + table_len].copy_from_slice(&table[..table_len]);
        let gpt = Gpt::parse(table.clone()).unwrap();
        let first = gpt.partition("UEFI").unwrap().first_sector() as usize;
        disk[first * SECTOR..][..uefi.len()].copy_from_slice(&uefi);

        let mut storage = MassStorage::new(StreamDisk::new(std::io::Cursor::new(disk)));
        let context = format!(
            "{} {}",
            text(&record, "ffu").unwrap(),
            text(&record, "variant").unwrap()
        );
        let new = has_new_bootloader(&mut storage);
        assert_same_outcome(&record["has_new_bootloader"], &new, &context);
        assert_eq!(
            new.unwrap(),
            flag(&record["has_new_bootloader"], "value"),
            "{context}"
        );
        let v11 = has_v11_patches(&mut storage);
        assert_same_outcome(&record["has_v11_patches"], &v11, &context);
        assert_eq!(
            v11.unwrap(),
            flag(&record["has_v11_patches"], "value"),
            "{context}"
        );
        checked += 1;
    }
    println!("{checked} disks agree with the original");
    assert!(checked > 0);
}

// ---------------------------------------------------------------------------
// A small MainOS volume
// ---------------------------------------------------------------------------

#[test]
fn small_main_os_agrees_with_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        eprintln!("WPI_ORACLE_DIR is not set; skipped");
        return;
    };
    let engine = default_engine().unwrap();
    let Some(record) = records(&oracle, "small-mainos").into_iter().next() else {
        eprintln!("the records were made with -SkipMainOs; skipped");
        return;
    };
    let volume = payload(&oracle, &record["volume"]);
    let mut target = NtfsTarget::new(std::io::Cursor::new(volume)).unwrap();
    for (path, hash) in record["files"].as_object().unwrap() {
        assert_eq!(&sha256(&target.read(path).unwrap()), hash, "{path}");
    }
    for step in list(&record, "steps") {
        let definition = text(step, "definition").unwrap();
        let result = engine.patch(&mut target, definition).map_err(Error::from);
        assert_same_outcome(step, &result, definition);
        assert_eq!(
            result.unwrap().is_some(),
            flag(step, "patched"),
            "{definition}"
        );
        for (path, hash) in step["files"].as_object().unwrap() {
            assert_eq!(
                &sha256(&target.read(path).unwrap()),
                hash,
                "{definition}: {path}"
            );
        }
    }
    println!("the patches on the small MainOS volume agree with the original");
}

// ---------------------------------------------------------------------------
// The image commands
// ---------------------------------------------------------------------------

fn command_of(name: &str) -> ImageCommand {
    match name {
        "unlockbootloaderonimage" | "unlockbootloaderonmountedimage" => {
            ImageCommand::UnlockBootloader
        }
        "enablerootaccessonimage" | "enablerootaccessonmountedimage" => {
            ImageCommand::EnableRootAccess
        }
        other => panic!("unknown command {other}"),
    }
}

/// The files of the MainOS definitions, as the records list them.
fn main_os_hashes(target: &mut dyn PatchTarget, recorded: &Value) -> BTreeMap<String, String> {
    recorded
        .as_object()
        .unwrap()
        .keys()
        .map(|path| (path.clone(), sha256(&target.read(path).unwrap())))
        .collect()
}

fn recorded_hashes(value: &Value) -> BTreeMap<String, String> {
    value
        .as_object()
        .unwrap()
        .iter()
        .map(|(path, hash)| (path.clone(), hash.as_str().unwrap().to_owned()))
        .collect()
}

fn recorded_ranges(value: &Value) -> Vec<Range<u64>> {
    let flat: Vec<u64> = value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect();
    flat.chunks(2)
        .map(|pair| pair[0]..pair[0] + pair[1])
        .collect()
}

fn scratch_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wpi-imagepatch-oracle");
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Takes MainOS out of an FFU image with the port of the FFU reader.
fn extract_main_os(ffu: &Path, out: &Path) {
    let mut ffu = wpi_ffu::Ffu::open(ffu).unwrap();
    let mut file = BufWriter::new(fs::File::create(out).unwrap());
    ffu.write_partition("MainOS", &mut file, None).unwrap();
    drop(file);
}

fn file_sha256(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = fs::File::open(path).unwrap();
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 4 << 20];
    loop {
        let count = file.read(&mut buffer).unwrap();
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
fn image_commands_agree_with_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        eprintln!("WPI_ORACLE_DIR is not set; skipped");
        return;
    };
    let engine = default_engine().unwrap();
    let scratch = scratch_dir();
    let mut keep = Keep::from_env("image");
    let mounted: Vec<Value> = records(&oracle, "mounted");
    let mut steps_checked = 0;
    let mut volumes = 0;

    for record in records(&oracle, "image") {
        let ffu = local_path(text(&record, "ffu").unwrap());
        let name = ffu.file_stem().unwrap().to_string_lossy().into_owned();
        let short = name.split('_').next().unwrap().to_owned();
        let pristine_efiesp = oracle.blob(text(&record, "efiesp_blob").unwrap());
        let efiesp_path = scratch.join(format!("{short}.EFIESP.img"));

        // EFIESP alone, without and with a donor.
        for step in list(&record, "steps")
            .iter()
            .filter(|step| !flag(step, "main_os"))
        {
            let donor = text(step, "donor").map(local_path);
            let context = format!(
                "{short}: {} with donor {donor:?}",
                text(step, "command").unwrap()
            );
            fs::write(&efiesp_path, &pristine_efiesp).unwrap();
            let result = run_image_command_on_files(
                &engine,
                command_of(text(step, "command").unwrap()),
                &efiesp_path,
                None,
                donor.as_deref().map(Donor::Ffu).as_ref(),
            );
            assert_same_outcome(step, &result, &context);
            let image = fs::read(&efiesp_path).unwrap();
            check_efiesp_state(
                &oracle,
                &pristine_efiesp,
                &image,
                &step["efiesp"],
                donor.is_some(),
                &context,
            );
            steps_checked += 1;
        }

        let main_os = &record["main_os"];
        let mounted_record = mounted
            .iter()
            .find(|candidate| candidate["ffu"] == record["ffu"])
            .unwrap_or_else(|| panic!("no record of the mounted commands for {name}"));
        if main_os.is_null() {
            steps_checked += mounted_commands(
                &engine,
                &oracle,
                mounted_record,
                &pristine_efiesp,
                None,
                &scratch,
                &short,
            );
            continue;
        }

        // The commands with MainOS, one after the other on the same images.
        let pristine = scratch.join(format!("{short}.MainOS.img"));
        let work = scratch.join(format!("{short}.MainOS.work.img"));
        extract_main_os(&ffu, &pristine);
        assert_eq!(
            fs::metadata(&pristine).unwrap().len(),
            number(main_os, "len"),
            "{short}"
        );
        assert_eq!(
            file_sha256(&pristine),
            text(main_os, "sha256").unwrap(),
            "{short}"
        );
        fs::copy(&pristine, &work).unwrap();
        volumes += 1;

        // The files of the definitions and where they lie.
        let (definition_files, definition_ranges) = {
            let mut target = open_ntfs_image(&pristine).unwrap();
            let mut files = BTreeMap::new();
            let mut ranges = Vec::new();
            for path in main_os["files"].as_object().unwrap().keys() {
                files.insert(path.clone(), target.read(path).unwrap());
                ranges.extend(target.layout(path).unwrap().volume_ranges());
            }
            (files, ranges)
        };
        assert_eq!(
            definition_files
                .iter()
                .map(|(path, content)| (path.clone(), sha256(content)))
                .collect::<BTreeMap<_, _>>(),
            recorded_hashes(&main_os["files"]),
            "{short}"
        );

        fs::write(&efiesp_path, &pristine_efiesp).unwrap();
        let mut last_report = None;
        let mut used_donor = false;
        for step in list(&record, "steps")
            .iter()
            .filter(|step| flag(step, "main_os"))
        {
            let donor = text(step, "donor").map(local_path);
            used_donor |= donor.is_some();
            let command = text(step, "command").unwrap();
            let context = format!("{short}: {command} with MainOS and donor {donor:?}");
            let result = run_image_command_on_files(
                &engine,
                command_of(command),
                &efiesp_path,
                Some(&work),
                donor.as_deref().map(Donor::Ffu).as_ref(),
            );
            assert_same_outcome(step, &result, &context);
            let image = fs::read(&efiesp_path).unwrap();
            check_efiesp_state(
                &oracle,
                &pristine_efiesp,
                &image,
                &step["efiesp"],
                used_donor,
                &context,
            );

            let mut target = open_ntfs_image(&work).unwrap();
            assert_eq!(
                main_os_hashes(&mut target, &step["main_os_files"]),
                recorded_hashes(&step["main_os_files"]),
                "{context}"
            );
            drop(target);
            let ours = differing_ranges(&pristine, &work);
            assert!(
                covered(&ours, &definition_ranges),
                "{context}: a write outside the files of the definitions"
            );
            assert!(
                covered(&ours, &recorded_ranges(&step["main_os_changed"])),
                "{context}: a byte changed that the original left alone"
            );
            last_report = Some(result);
            steps_checked += 1;
        }
        // The last step repeats the one before: nothing changed.
        if let Some(Ok(report)) = &last_report {
            assert!(
                !report.changed(),
                "{short}: the second run changed {report:?}"
            );
        }

        // The original reads the unlocked images back.
        if keep.enabled() {
            let image = fs::read(&efiesp_path).unwrap();
            keep.efiesp(
                &format!("image-{short}-EFIESP.img"),
                &image,
                true,
                &[(SECURE_BOOT_HACK_V2_EFIESP, true)],
            );
            let mut target = open_ntfs_image(&work).unwrap();
            let hashes = main_os_hashes(&mut target, &main_os["files"]);
            drop(target);
            let patched = matches!(last_report, Some(Ok(_)));
            let checks: &[(&str, bool)] = if patched {
                &[
                    (SECURE_BOOT_HACK_MAIN_OS, true),
                    (ROOT_ACCESS_MAIN_OS, true),
                ]
            } else {
                &[]
            };
            let kept = scratch.join(format!("{short}.MainOS.kept.img"));
            fs::copy(&work, &kept).unwrap();
            keep.main_os(&format!("image-{short}-MainOS.img"), &kept, &hashes, checks);
        }

        // The undo gives back every byte of MainOS, and EFIESP as the undo
        // of the original leaves it.
        {
            let mut efiesp = open_fat_image(&efiesp_path).unwrap();
            let mut target = open_ntfs_image(&work).unwrap();
            let report = relock_volumes(&engine, Some(&mut efiesp), Some(&mut target)).unwrap();
            for step in &report.restores {
                assert!(
                    step.outcome.is_ok(),
                    "{short}: {}: {:?}",
                    step.definition,
                    step.outcome
                );
            }
        }
        assert!(
            differing_ranges(&pristine, &work).is_empty(),
            "{short}: MainOS after the undo"
        );
        let image = fs::read(&efiesp_path).unwrap();
        assert_eq!(
            bcd_tree_of_image(&image),
            recorded_tree(&main_os["efiesp_undo"]["bcd_tree"]["value"]),
            "{short}: BCD after the undo"
        );

        steps_checked += mounted_commands(
            &engine,
            &oracle,
            mounted_record,
            &pristine_efiesp,
            Some(&definition_files),
            &scratch,
            &short,
        );
        fs::remove_file(&pristine).unwrap();
        fs::remove_file(&work).unwrap();
        let _ = fs::remove_file(&efiesp_path);
    }
    keep.finish();
    println!(
        "{steps_checked} steps of the image commands on {volumes} MainOS volumes agree with the original"
    );
    assert!(steps_checked > 0);
}

/// The commands for mounted images, on folders with the files that they
/// use. Returns the number of steps.
fn mounted_commands(
    engine: &wpi_patch::PatchEngine,
    oracle: &Oracle,
    record: &Value,
    pristine_efiesp: &[u8],
    main_os_files: Option<&BTreeMap<String, Vec<u8>>>,
    scratch: &Path,
    short: &str,
) -> usize {
    const EFIESP_FILES: [&str; 3] = [r"efi\boot\bootarm.efi", MOBILE_STARTUP_PATH, BCD_PATH];
    let _ = oracle;
    let mut steps = 0;
    for step in list(record, "steps") {
        let with_main_os = flag(step, "main_os");
        if with_main_os && main_os_files.is_none() {
            continue;
        }
        let folder = scratch.join(format!("{short}.mounted"));
        let _ = fs::remove_dir_all(&folder);
        let efiesp_dir = folder.join("efiesp");
        let main_os_dir = folder.join("mainos");
        let mut source = FatVolume::new(std::io::Cursor::new(pristine_efiesp.to_vec()));
        for path in EFIESP_FILES {
            let target = host_path(&efiesp_dir, path);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, source.read_file(path).unwrap()).unwrap();
        }
        if with_main_os {
            for (path, content) in main_os_files.unwrap() {
                let target = host_path(&main_os_dir, path);
                fs::create_dir_all(target.parent().unwrap()).unwrap();
                fs::write(target, content).unwrap();
            }
        }

        let donor = text(step, "donor").map(local_path);
        let command = text(step, "command").unwrap();
        let context =
            format!("{short}: {command} on folders, donor {donor:?}, MainOS {with_main_os}");
        let mut efiesp = wpi_imagepatch::DirVolume::new(&efiesp_dir);
        let mut main_os = DirTarget::new(&main_os_dir);
        let result = run_image_command(
            engine,
            command_of(command),
            &mut efiesp,
            with_main_os.then_some(&mut main_os as &mut dyn PatchTarget),
            donor.as_deref().map(Donor::Ffu).as_ref(),
        );
        assert_same_outcome(step, &result, &context);

        let ours: BTreeMap<String, String> = EFIESP_FILES
            .iter()
            .map(|path| {
                (
                    path.to_uppercase(),
                    sha256(&fs::read(host_path(&efiesp_dir, path)).unwrap()),
                )
            })
            .collect();
        let mut ours = ours;
        let mut theirs = recorded_files(&step["efiesp_files"]);
        if flag(&step["bcd_tree"], "ok") {
            let store = fs::read(host_path(&efiesp_dir, BCD_PATH)).unwrap();
            assert_eq!(
                tree_of(&wpi_reghive::Hive::from_bytes(store).unwrap()),
                recorded_tree(&step["bcd_tree"]["value"]),
                "{context}: BCD"
            );
            // The tree is the same; the bytes of the hive may differ.
            let store_key = BCD_PATH.to_uppercase();
            ours.remove(&store_key);
            theirs.remove(&store_key);
        }
        assert_eq!(ours, theirs, "{context}");
        if with_main_os {
            assert_eq!(
                main_os_hashes(&mut main_os, &step["main_os_files"]),
                recorded_hashes(&step["main_os_files"]),
                "{context}"
            );
        }
        fs::remove_dir_all(&folder).unwrap();
        steps += 1;
    }
    steps
}
