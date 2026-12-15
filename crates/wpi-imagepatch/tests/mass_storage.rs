//! The Mass Storage parts of the flows on a phone disk that is put together
//! from real partitions: the partition table, EFIESP and UEFI of an FFU
//! image, and the small MainOS volume that the original made with DiscUtils
//! from the files of the same image.
//!
//! The original cannot run these flows without a phone, so they are checked
//! against what the original source says they do, not against records of
//! it. The parts that come from records (the partitions, and the hashes of
//! the patched MainOS files) are compared.
//!
//! Skipped when `WPI_ORACLE_DIR` is not set.

mod common;

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;

use serde_json::Value;
use wpi_bytes::Guid;
use wpi_gpt::Gpt;
use wpi_imagepatch::{
    Donor, EfiespProfile, EfiespSplit, Error, FatVolume, FileVolume, OriginalEfiesp, PayloadPart,
    ROOT_ACCESS_MAIN_OS, RelockFindings, SECURE_BOOT_HACK_MAIN_OS, SECURE_BOOT_HACK_V2_EFIESP,
    VolumeAccess, command_enable_root_access, default_engine, disable_root_access,
    enable_root_access, first_efiesp_sector_count, fix_boot, has_new_bootloader, has_v11_patches,
    relock_flash_parts, relock_mass_storage, restore_gpt_from_file, rewrite_partitions_from_folder,
    unlock_mass_storage, unlock_old_method_mass_storage,
};
use wpi_patch::{PatchEngine, PatchTarget};
use wpi_storage::{MassStorage, NtfsTarget, StreamDisk, no_progress};
use wpi_test_oracle::{Oracle, list, number, sha256, text};

use common::*;

type MemDisk = StreamDisk<Cursor<Vec<u8>>>;

const MAIN_OS_SECTORS: u64 = 0x10000;

/// The pieces of the phone disk, from the records of one FFU image.
struct Phone {
    disk: Vec<u8>,
    gpt: Gpt,
    profile: EfiespProfile,
    /// The files of the MainOS definitions with their hashes: as they are,
    /// and after each step of the original on the small volume.
    main_os_original: BTreeMap<String, String>,
    main_os_patched: BTreeMap<String, String>,
    main_os_root_access_only: BTreeMap<String, String>,
    main_os_volume: Vec<u8>,
}

fn hashes(value: &Value) -> BTreeMap<String, String> {
    value
        .as_object()
        .unwrap()
        .iter()
        .map(|(path, hash)| (path.clone(), hash.as_str().unwrap().to_owned()))
        .collect()
}

fn phone(oracle: &Oracle) -> Option<Phone> {
    let small = records(oracle, "small-mainos").into_iter().next()?;
    let ffu = text(&small, "ffu").unwrap().to_owned();
    let sector_count = records(oracle, "sector-count")
        .into_iter()
        .find(|record| text(record, "ffu") == Some(&ffu))
        .unwrap();
    let uefi_record = records(oracle, "disk")
        .into_iter()
        .find(|record| {
            text(record, "ffu") == Some(&ffu) && text(record, "variant") == Some("plain")
        })
        .unwrap();

    let profile = EfiespProfile {
        efiesp: oracle.blob(text(&sector_count, "efiesp_blob").unwrap()),
        chunk_size: number(&sector_count, "chunk_size"),
    };
    let mut gpt = Gpt::parse(oracle.blob(text(&sector_count, "gpt_blob").unwrap())).unwrap();
    let main_os = gpt.partition_mut("MainOS").unwrap();
    let main_os_first = main_os.first_sector();
    main_os.set_last_sector(main_os_first + MAIN_OS_SECTORS - 1);
    gpt.rebuild().unwrap();

    let mut disk = vec![0u8; ((main_os_first + MAIN_OS_SECTORS) as usize) * SECTOR];
    let put = |disk: &mut Vec<u8>, sector: u64, data: &[u8]| {
        disk[sector as usize * SECTOR..][..data.len()].copy_from_slice(data);
    };
    put(&mut disk, 1, gpt.buffer());
    put(
        &mut disk,
        gpt.partition("EFIESP").unwrap().first_sector(),
        &profile.efiesp,
    );
    put(
        &mut disk,
        gpt.partition("UEFI").unwrap().first_sector(),
        &payload(oracle, &uefi_record["uefi"]),
    );
    let main_os_volume = payload(oracle, &small["volume"]);
    assert_eq!(
        main_os_volume.len() as u64,
        number(&small, "sector_count") * SECTOR as u64
    );
    put(&mut disk, main_os_first, &main_os_volume);

    let steps = list(&small, "steps");
    let step = |definition: &str| {
        steps
            .iter()
            .find(|step| text(step, "definition") == Some(definition))
            .unwrap()
    };
    Some(Phone {
        disk,
        gpt,
        profile,
        main_os_original: hashes(&small["files"]),
        main_os_root_access_only: hashes(&step(ROOT_ACCESS_MAIN_OS)["files"]),
        main_os_patched: hashes(&step(SECURE_BOOT_HACK_MAIN_OS)["files"]),
        main_os_volume,
    })
}

fn storage(disk: &[u8]) -> MassStorage<MemDisk> {
    MassStorage::new(StreamDisk::new(Cursor::new(disk.to_vec())))
}

fn disk_of(storage: MassStorage<MemDisk>) -> Vec<u8> {
    storage.into_inner().into_inner().into_inner()
}

fn main_os_hashes(
    storage: &mut MassStorage<MemDisk>,
    expected: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut target = NtfsTarget::new(storage.partition_stream("MainOS").unwrap()).unwrap();
    expected
        .keys()
        .map(|path| (path.clone(), sha256(&target.read(path).unwrap())))
        .collect()
}

fn partition_bytes(disk: &[u8], gpt: &Gpt, name: &str) -> Vec<u8> {
    let partition = gpt.partition(name).unwrap();
    disk[partition.first_sector() as usize * SECTOR..]
        [..partition.size_in_sectors() as usize * SECTOR]
        .to_vec()
}

/// Writes flash parts to a disk, as the flash application would.
fn flash(disk: &mut [u8], parts: &[PayloadPart]) {
    for part in parts {
        let start = part.start_sector as usize * SECTOR;
        disk[start..start + part.data.len()].copy_from_slice(&part.data);
    }
}

/// The state of the unlock in an EFIESP partition: the patch of the files
/// and the BCD element.
fn assert_unlocked(engine: &PatchEngine, efiesp: &[u8], context: &str) {
    let mut volume = FatVolume::new(Cursor::new(efiesp.to_vec()));
    let report = volume.patch(engine, SECURE_BOOT_HACK_V2_EFIESP).unwrap();
    assert!(
        report.is_some_and(|report| !report.changed()),
        "{context}: not patched"
    );
    assert!(
        is_unlocked(&bcd_tree_of_image(efiesp)),
        "{context}: BCD not unlocked"
    );
}

fn sequential_guids() -> impl FnMut() -> Guid {
    let mut next = 0u8;
    move || {
        next += 1;
        Guid::from_bytes([next; 16])
    }
}

#[test]
fn root_access_on_a_phone_disk() {
    let Some(oracle) = Oracle::from_env() else {
        eprintln!("WPI_ORACLE_DIR is not set; skipped");
        return;
    };
    let Some(phone) = phone(&oracle) else {
        eprintln!("the records were made with -SkipMainOs; skipped");
        return;
    };
    let engine = default_engine().unwrap();
    let access = VolumeAccess::Partitions;
    let efiesp_before = partition_bytes(&phone.disk, &phone.gpt, "EFIESP");

    // The Root Access page: a phone of Spec B keeps EFIESP as it is.
    let mut storage = storage(&phone.disk);
    assert!(has_new_bootloader(&mut storage).unwrap());
    assert!(!has_v11_patches(&mut storage).unwrap());
    let report = enable_root_access(&mut storage, &access, &engine).unwrap();
    assert!(report.efiesp.is_none());
    assert_eq!(
        report
            .main_os
            .iter()
            .map(|(name, report)| (*name, report.changed()))
            .collect::<Vec<_>>(),
        [
            (ROOT_ACCESS_MAIN_OS, true),
            (SECURE_BOOT_HACK_MAIN_OS, true)
        ]
    );
    assert_eq!(
        main_os_hashes(&mut storage, &phone.main_os_original),
        phone.main_os_patched
    );
    let disk = disk_of(storage);
    assert_eq!(partition_bytes(&disk, &phone.gpt, "EFIESP"), efiesp_before);

    // Disabling it keeps the boot patch of a phone of Spec B.
    let mut storage = self::storage(&disk);
    let steps = disable_root_access(&mut storage, &access, &engine).unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].definition, ROOT_ACCESS_MAIN_OS);
    assert!(
        steps[0]
            .outcome
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .changed()
    );
    let mut expected = phone.main_os_original.clone();
    for (path, hash) in &phone.main_os_patched {
        if phone.main_os_root_access_only.get(path) == phone.main_os_original.get(path) {
            expected.insert(path.clone(), hash.clone());
        }
    }
    assert_eq!(
        main_os_hashes(&mut storage, &phone.main_os_original),
        expected
    );

    // The command enablerootaccess patches EFIESP as well, but leaves the
    // BCD store alone; a second run changes nothing.
    let mut storage = self::storage(&phone.disk);
    let reports = command_enable_root_access(&mut storage, &access, &engine).unwrap();
    assert!(reports.iter().all(|(_, report)| report.changed()));
    assert!(
        command_enable_root_access(&mut storage, &access, &engine)
            .unwrap()
            .iter()
            .all(|(_, report)| !report.changed())
    );
    assert_eq!(
        main_os_hashes(&mut storage, &phone.main_os_original),
        phone.main_os_patched
    );
    let disk = disk_of(storage);
    let efiesp = partition_bytes(&disk, &phone.gpt, "EFIESP");
    assert!(!is_unlocked(&bcd_tree_of_image(&efiesp)));
    let changed: Vec<String> = fat_files(&efiesp)
        .into_iter()
        .filter(|(path, hash)| fat_files(&efiesp_before).get(path) != Some(hash))
        .map(|(path, _)| path)
        .collect();
    assert_eq!(changed, [r"WINDOWS\SYSTEM32\BOOT\MOBILE~1.EFI"]);

    // fixbootafterunlockingbootloader: the boot patch of MainOS only.
    let mut storage = self::storage(&phone.disk);
    assert!(fix_boot(&mut storage, &access, &engine).unwrap().changed());
    let mut expected = phone.main_os_original.clone();
    for (path, hash) in &phone.main_os_patched {
        if phone.main_os_root_access_only.get(path) == phone.main_os_original.get(path) {
            expected.insert(path.clone(), hash.clone());
        }
    }
    assert_eq!(
        main_os_hashes(&mut storage, &phone.main_os_original),
        expected
    );
    println!(
        "root access, its undo, enablerootaccess and fixbootafterunlockingbootloader work on the phone disk"
    );
}

#[test]
fn unlock_and_relock_on_a_phone_disk() {
    let Some(oracle) = Oracle::from_env() else {
        eprintln!("WPI_ORACLE_DIR is not set; skipped");
        return;
    };
    let Some(phone) = phone(&oracle) else {
        eprintln!("the records were made with -SkipMainOs; skipped");
        return;
    };
    let engine = default_engine().unwrap();
    let access = VolumeAccess::Partitions;
    let donor = Donor::Efiesp(&phone.profile.efiesp);
    let efiesp = phone.gpt.partition("EFIESP").unwrap().clone();
    let count = first_efiesp_sector_count(&phone.gpt, &phone.profile, true).unwrap();

    // The Mass Storage part of the unlock, then the flash.
    let mut storage = storage(&phone.disk);
    let parts =
        unlock_mass_storage(&mut storage, &access, &engine, &donor, &phone.profile, true).unwrap();
    assert_eq!(
        main_os_hashes(&mut storage, &phone.main_os_original)
            .get(r"Windows\System32\BOOT\winload.efi"),
        phone
            .main_os_patched
            .get(r"Windows\System32\BOOT\winload.efi")
    );
    let mut disk = disk_of(storage);
    assert_eq!(parts.len(), 2);
    assert_eq!(u64::from(parts[0].start_sector), efiesp.first_sector());
    assert_eq!(parts[0].data.len() as u64, phone.profile.chunk_size);
    assert_eq!(&parts[0].data[0x0E..0x10], &count.to_le_bytes());
    assert_eq!(
        u64::from(parts[1].start_sector),
        efiesp.first_sector() + u64::from(count)
    );
    assert!(
        parts.iter().all(|part| part.progress_text.as_deref()
            == Some("Flashing unlocked bootloader (part 2)..."))
    );
    flash(&mut disk, &parts);
    // The file system that starts in the middle is the unlocked one.
    assert_unlocked(
        &engine,
        &partition_bytes(&disk, &phone.gpt, "EFIESP"),
        "after the unlock",
    );

    // The relock: restore in Mass Storage mode, then the flash.
    let mut storage = self::storage(&disk);
    let findings = relock_mass_storage(
        &mut storage,
        &access,
        &engine,
        &phone.gpt,
        &phone.profile,
        true,
    )
    .unwrap();
    let restored = findings.restored.as_ref().unwrap();
    assert!(restored.restores.iter().all(|step| step.outcome.is_ok()));
    assert_eq!(restored.bcd_changed, Some(true));
    assert!(findings.undo_efiesp_padding);
    assert!(findings.efiesp_backup.is_none());
    assert_eq!(
        main_os_hashes(&mut storage, &phone.main_os_original),
        phone.main_os_original
    );
    let chunk = storage.read_sectors(0, 0x100).unwrap();
    let mut disk = disk_of(storage);
    let plan = relock_flash_parts(chunk, &phone.profile, true, &findings, true).unwrap();
    assert_eq!(
        plan.parts,
        wpi_imagepatch::undo_efiesp_flash_payload(&phone.gpt, &phone.profile, true).unwrap()
    );
    assert!(!plan.nv_cleared && !plan.second_flash);
    flash(&mut disk, &plan.parts);
    assert_eq!(
        fat_files(&partition_bytes(&disk, &phone.gpt, "EFIESP")),
        fat_files(&phone.profile.efiesp),
        "the original file system after the relock"
    );

    // Secure Boot off and no NV backup: the NV partition is cleared.
    let plan = relock_flash_parts(
        disk[..0x100 * SECTOR].to_vec(),
        &phone.profile,
        true,
        &RelockFindings::default(),
        false,
    )
    .unwrap();
    assert!(plan.nv_cleared);
    let nv = phone.gpt.partition("UEFI_BS_NV").unwrap();
    assert_eq!(
        plan.parts,
        [PayloadPart::new(nv.first_sector() as u32, vec![0; 0x40000])]
    );
    println!("the unlock and the relock work on the phone disk");
}

/// The partition table of a phone that went through the first, old part of
/// the unlock: EFIESP split into `BACKUP_EFIESP` and `EFIESP`, and
/// `UEFI_BS_NV` backed up.
fn split_gpt(gpt: &Gpt, guids: &mut dyn FnMut() -> Guid) -> Gpt {
    let mut gpt = gpt.clone();
    let efiesp = gpt.partition("EFIESP").unwrap().clone();
    let half = efiesp.size_in_sectors() / 2;
    let backup = gpt.partition_mut("EFIESP").unwrap();
    "BACKUP_EFIESP".clone_into(&mut backup.name);
    backup.set_last_sector(efiesp.first_sector() + half - 1);
    backup.partition_guid = guids();
    backup.partition_type_guid = guids();
    let mut new = wpi_gpt::Partition::with_sectors(
        "EFIESP",
        efiesp.first_sector() + half,
        efiesp.last_sector(),
    );
    new.partition_guid = efiesp.partition_guid;
    new.partition_type_guid = efiesp.partition_type_guid;
    gpt.partitions.push(new);
    gpt.rebuild().unwrap();
    gpt
}

#[test]
fn old_unlock_and_relock_on_a_phone_disk() {
    let Some(oracle) = Oracle::from_env() else {
        eprintln!("WPI_ORACLE_DIR is not set; skipped");
        return;
    };
    let Some(phone) = phone(&oracle) else {
        eprintln!("the records were made with -SkipMainOs; skipped");
        return;
    };
    let engine = default_engine().unwrap();
    let access = VolumeAccess::Partitions;
    let donor = Donor::Efiesp(&phone.profile.efiesp);
    let original = OriginalEfiesp::from_gpt(&phone.gpt).unwrap();
    let efiesp = phone.gpt.partition("EFIESP").unwrap().clone();
    let mut guids = sequential_guids();
    let split = split_gpt(&phone.gpt, &mut guids);
    let mut disk = phone.disk.clone();
    disk[SECTOR..][..split.buffer().len()].copy_from_slice(split.buffer());

    // A phone whose unlock stopped here has this table when the unlock is
    // run again. The two halves tell the partition as it was and the way
    // to go on; the original reads the half called EFIESP as the whole
    // partition and goes the way of a phone that was unlocked before.
    let found = EfiespSplit::of(&split).unwrap().unwrap();
    assert_eq!(found.original, original);
    assert!(found.backup_first);
    assert!(!found.re_unlock());
    assert_eq!(EfiespSplit::of(&phone.gpt).unwrap(), None);
    let half = OriginalEfiesp::from_gpt(&split).unwrap();
    assert_eq!(half.size_in_sectors, original.size_in_sectors / 2);
    let mut storage = self::storage(&disk);
    let refused = unlock_old_method_mass_storage(
        &mut storage,
        &access,
        &engine,
        &donor,
        &phone.profile,
        phone.profile.efiesp.len() / 2,
        half,
        true,
        true,
        &mut guids,
    );
    // With those values the backup would end a quarter of the space
    // behind EFIESP, in the partition that follows it: no parts.
    let end = efiesp.last_sector() + 1;
    assert!(
        matches!(
            refused,
            Err(Error::OutsideEfiesp { start, sectors, last, .. })
                if u64::from(start) + sectors == end + u64::from(original.size_in_sectors) / 4
                    && u64::from(last) + 1 == end
        ),
        "{refused:?}"
    );

    let mut storage = self::storage(&disk);
    let parts = unlock_old_method_mass_storage(
        &mut storage,
        &access,
        &engine,
        &donor,
        &phone.profile,
        phone.profile.efiesp.len(),
        found.original,
        found.re_unlock(),
        true,
        &mut guids,
    )
    .unwrap();
    let mut disk = disk_of(storage);
    assert_eq!(parts.len(), 3);
    // The partition table: one EFIESP over the whole space with the GUIDs
    // of the original, and the marker of the unlock.
    let table = Gpt::parse(parts[0].data.clone()).unwrap();
    let joined = table.partition("EFIESP").unwrap();
    assert_eq!(
        (joined.first_sector(), joined.last_sector()),
        (efiesp.first_sector(), efiesp.last_sector())
    );
    assert_eq!(joined.partition_guid, efiesp.partition_guid);
    assert!(table.partition("BACKUP_EFIESP").is_none());
    let marker = table.partition("IS_UNLOCKED").unwrap();
    assert_eq!(
        (
            marker.first_sector(),
            marker.last_sector(),
            marker.attributes
        ),
        (0x40, 0x40, 0)
    );
    assert_eq!(u64::from(parts[1].start_sector), efiesp.first_sector());
    assert_eq!(parts[1].data.len(), phone.profile.efiesp.len());
    assert_eq!(
        u64::from(parts[2].start_sector),
        efiesp.first_sector() + efiesp.size_in_sectors() / 2
    );
    assert_eq!(
        parts[2].data,
        phone.profile.efiesp[..phone.profile.efiesp.len() / 2]
    );
    flash(&mut disk, &parts);
    let table = Gpt::parse(disk[SECTOR..][..33 * SECTOR].to_vec()).unwrap();
    let unlocked = partition_bytes(&disk, &table, "EFIESP");
    assert_unlocked(&engine, &unlocked, "after the old unlock");

    // The relock finds the original in the second half.
    let mut storage = self::storage(&disk);
    let findings =
        relock_mass_storage(&mut storage, &access, &engine, &table, &phone.profile, true).unwrap();
    assert_eq!(
        findings.efiesp_backup.as_deref(),
        Some(&phone.profile.efiesp[..phone.profile.efiesp.len() / 2])
    );
    assert!(!findings.undo_efiesp_padding);
    let chunk = storage.read_sectors(0, 0x100).unwrap();
    let mut disk = disk_of(storage);
    let plan = relock_flash_parts(chunk, &phone.profile, true, &findings, true).unwrap();
    assert_eq!(plan.parts.len(), 2);
    assert_eq!(plan.parts[0].start_sector, 0);
    assert!(
        Gpt::parse(plan.parts[0].data.clone())
            .unwrap()
            .partition("IS_UNLOCKED")
            .is_none()
    );
    flash(&mut disk, &plan.parts);
    assert_eq!(
        fat_files(&partition_bytes(&disk, &phone.gpt, "EFIESP")),
        fat_files(&phone.profile.efiesp)
    );

    // A backup that is no file system: the EFIESP of the profile is taken.
    // The original writes all of it as the third part, over what follows
    // EFIESP; here the third part ends with the space.
    let mut broken = phone.disk.clone();
    broken[SECTOR..][..split.buffer().len()].copy_from_slice(split.buffer());
    let first = efiesp.first_sector() as usize * SECTOR;
    broken[first..first + SECTOR].fill(0);
    let mut storage = self::storage(&broken);
    let parts = unlock_old_method_mass_storage(
        &mut storage,
        &access,
        &engine,
        &donor,
        &phone.profile,
        phone.profile.efiesp.len(),
        original,
        false,
        true,
        &mut guids,
    )
    .unwrap();
    assert_eq!(
        parts[2].data,
        phone.profile.efiesp[..phone.profile.efiesp.len() / 2]
    );
    assert_eq!(
        u64::from(parts[2].start_sector) + (parts[2].data.len() / SECTOR) as u64,
        efiesp.last_sector() + 1
    );
    println!("the old unlock and its relock work on the phone disk");
}

#[test]
fn encrypted_and_raw_writes_on_a_phone_disk() {
    let Some(oracle) = Oracle::from_env() else {
        eprintln!("WPI_ORACLE_DIR is not set; skipped");
        return;
    };
    let Some(phone) = phone(&oracle) else {
        eprintln!("the records were made with -SkipMainOs; skipped");
        return;
    };
    let engine = default_engine().unwrap();
    let access = VolumeAccess::Partitions;

    // A MainOS that BitLocker encrypts.
    let mut disk = phone.disk.clone();
    let main_os = phone.gpt.partition("MainOS").unwrap().first_sector() as usize * SECTOR;
    disk[main_os + 3..main_os + 11].copy_from_slice(b"-FVE-FS-");
    let mut storage = storage(&disk);
    let donor = Donor::Efiesp(&phone.profile.efiesp);
    assert!(matches!(
        unlock_mass_storage(&mut storage, &access, &engine, &donor, &phone.profile, true),
        Err(Error::BitLocker)
    ));
    let findings = relock_mass_storage(
        &mut storage,
        &access,
        &engine,
        &phone.gpt,
        &phone.profile,
        true,
    )
    .unwrap();
    assert!(findings.restored.is_none());
    assert_eq!(disk_of(storage), disk);

    // rewritepartitionsfrommassstorage and restoregptusingmassstorage.
    let folder = tempfile::tempdir().unwrap();
    let nv = phone.gpt.partition("UEFI_BS_NV").unwrap().first_sector() as usize * SECTOR;
    std::fs::write(folder.path().join("UEFI_BS_NV.img"), vec![0xA5; 4 * SECTOR]).unwrap();
    std::fs::write(folder.path().join("NOSUCHPARTITION.img"), vec![1; SECTOR]).unwrap();
    std::fs::write(folder.path().join("DPP.img"), vec![1; 100]).unwrap();
    let mut storage = self::storage(&phone.disk);
    let steps =
        rewrite_partitions_from_folder(&mut storage, folder.path(), &mut |_, _| {}).unwrap();
    let outcomes: Vec<(&str, bool)> = steps
        .iter()
        .map(|step| (step.partition.as_str(), step.outcome.is_ok()))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("DPP", false),
            ("NOSUCHPARTITION", false),
            ("UEFI_BS_NV", true)
        ]
    );
    let gpt_file = folder.path().join("gpt.bin");
    let mut table = phone.gpt.clone();
    "RENAMED".clone_into(&mut table.partition_mut("UEFI").unwrap().name);
    std::fs::write(&gpt_file, table.rebuild().unwrap()).unwrap();
    restore_gpt_from_file(&mut storage, Path::new(&gpt_file), &mut no_progress).unwrap();
    let disk = disk_of(storage);
    assert!(disk[nv..nv + 4 * SECTOR].iter().all(|byte| *byte == 0xA5));
    assert!(
        Gpt::parse(disk[SECTOR..][..33 * SECTOR].to_vec())
            .unwrap()
            .partition("RENAMED")
            .is_some()
    );
    println!(
        "BitLocker stops the unlock and the restores; partitions and the table are written from files"
    );
}

#[test]
fn root_access_on_mounted_folders() {
    let Some(oracle) = Oracle::from_env() else {
        eprintln!("WPI_ORACLE_DIR is not set; skipped");
        return;
    };
    let Some(phone) = phone(&oracle) else {
        eprintln!("the records were made with -SkipMainOs; skipped");
        return;
    };
    let engine = default_engine().unwrap();

    // MainOS as Windows mounts it: the files of the definitions, and EFIESP
    // in its folder.
    let root = tempfile::tempdir().unwrap();
    let mut volume = NtfsTarget::new(Cursor::new(phone.main_os_volume.clone())).unwrap();
    for path in phone.main_os_original.keys() {
        let target = host_path(root.path(), path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, volume.read(path).unwrap()).unwrap();
    }
    let mut efiesp = FatVolume::new(Cursor::new(phone.profile.efiesp.clone()));
    for path in [
        wpi_imagepatch::MOBILE_STARTUP_PATH,
        wpi_imagepatch::BCD_PATH,
    ] {
        let target = host_path(&root.path().join("EFIESP"), path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, efiesp.read_file(path).unwrap()).unwrap();
    }

    let access = VolumeAccess::Mounted(root.path().to_owned());
    let mut storage = storage(&phone.disk);
    let reports = command_enable_root_access(&mut storage, &access, &engine).unwrap();
    assert!(reports.iter().all(|(_, report)| report.changed()));
    let on_disk: BTreeMap<String, String> = phone
        .main_os_original
        .keys()
        .map(|path| {
            (
                path.clone(),
                sha256(&std::fs::read(host_path(root.path(), path)).unwrap()),
            )
        })
        .collect();
    assert_eq!(on_disk, phone.main_os_patched);
    // The disk itself was not written.
    assert_eq!(disk_of(storage), phone.disk);
    println!("enablerootaccess works on mounted folders");
}
