//! The flows of the unlock, the relock and the changes in mass storage mode
//! (`wpi_unlock::flow`), each from start to end on a simulated phone, with
//! the disk of the phone in memory where the flow uses it.
//!
//! The flash mode parts use the fake phone of the oracle suites
//! ([`common::FakeLumia`]), which also speaks the emergency protocols of
//! the older phones here; the mass storage parts were ported from the
//! source and are not compared with the original. The whole unlock and
//! relock of a Spec B phone need the records of the imagepatch suite and
//! the FFU image they were made from; without `WPI_ORACLE_DIR` they skip
//! themselves.

mod common;

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use std::collections::BTreeMap;

use common::{FakeLumia, Restart, Settings};
use wpi_core::sim::SimBus;
use wpi_core::sim_lumia::{LumiaProfile, SimLumia, commands};
use wpi_core::{Mode, Session};
use wpi_gpt::Gpt;
use wpi_imagepatch::VolumeAccess;
use wpi_patch::PatchTarget;
use wpi_storage::{Access, Candidate, DiskOpener, StreamDisk};
use wpi_storage::{MassStorage, NtfsTarget};
use wpi_test_oracle::{Oracle, Value, list, number, text};
use wpi_unlock::{
    Activity, Error, Event, Generation, Host, KnownFfu, MemoryStore, RelockFirmware, RelockUefi,
    SwitchHooks, UnlockFirmware, UnlockUefi,
};

/// Hears everything.
#[derive(Default)]
struct Recorder {
    statuses: Vec<(Activity, Option<String>, Option<String>)>,
    progress: Vec<(u64, u64)>,
    log: Vec<String>,
}

impl Host for Recorder {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Status {
                activity,
                message,
                detail,
            } => self.statuses.push((
                activity,
                message.map(str::to_owned),
                detail.map(str::to_owned),
            )),
            Event::Progress { done, total } => self.progress.push((done, total)),
            Event::Log(line) => self.log.push(line.to_owned()),
            _ => {}
        }
    }

    fn update_time(&mut self) -> String {
        "2026-12-13 12:00:00Z".to_owned()
    }
}

impl Recorder {
    fn messages(&self) -> Vec<String> {
        self.statuses
            .iter()
            .filter_map(|(_, message, _)| message.clone())
            .collect()
    }
}

// ---------------------------------------------------------------------------
// The disk of the phone
// ---------------------------------------------------------------------------

type SharedDisk = Arc<Mutex<Vec<u8>>>;

/// A cursor over the shared disk, so that what a flow writes stays.
struct DiskCursor {
    disk: SharedDisk,
    position: u64,
}

impl Read for DiskCursor {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let disk = self.disk.lock().unwrap();
        let start = (self.position as usize).min(disk.len());
        let count = buffer.len().min(disk.len() - start);
        buffer[..count].copy_from_slice(&disk[start..start + count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl Write for DiskCursor {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut disk = self.disk.lock().unwrap();
        let start = self.position as usize;
        if start + data.len() > disk.len() {
            return Err(io::Error::other("beyond the end of the disk"));
        }
        disk[start..start + data.len()].copy_from_slice(data);
        self.position += data.len() as u64;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for DiskCursor {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let len = self.disk.lock().unwrap().len() as i64;
        let position = match to {
            SeekFrom::Start(at) => at as i64,
            SeekFrom::End(by) => len + by,
            SeekFrom::Current(by) => self.position as i64 + by,
        };
        self.position = u64::try_from(position).map_err(io::Error::other)?;
        Ok(self.position)
    }
}

/// The disks of the computer: the one of the phone, while the phone is in
/// mass storage mode.
struct PhoneDisks {
    phone: FakeLumia,
    disk: Option<SharedDisk>,
    opened: Mutex<Vec<Access>>,
}

impl PhoneDisks {
    fn new(phone: &FakeLumia, disk: Option<SharedDisk>) -> Self {
        if let Some(disk) = &disk {
            phone.with_disk(disk.clone());
        }
        PhoneDisks {
            phone: phone.clone(),
            disk,
            opened: Mutex::new(Vec::new()),
        }
    }
}

impl DiskOpener for PhoneDisks {
    type Disk = StreamDisk<DiskCursor>;

    fn candidates(&self) -> io::Result<Vec<Candidate>> {
        Ok(match (&self.disk, self.phone.app()) {
            (Some(_), Some('M')) => vec![Candidate::new("phone")],
            _ => Vec::new(),
        })
    }

    fn open(&self, _candidate: &Candidate, access: Access) -> io::Result<Self::Disk> {
        self.opened.lock().unwrap().push(access);
        let disk = self.disk.clone().ok_or(io::ErrorKind::NotFound)?;
        Ok(StreamDisk::new(DiskCursor { disk, position: 0 }))
    }
}

/// A SimLumia has no disk; the computer has none either.
struct NoDisks;

impl DiskOpener for NoDisks {
    type Disk = StreamDisk<DiskCursor>;

    fn candidates(&self) -> io::Result<Vec<Candidate>> {
        Ok(Vec::new())
    }

    fn open(&self, _candidate: &Candidate, _access: Access) -> io::Result<Self::Disk> {
        Err(io::ErrorKind::NotFound.into())
    }
}

// ---------------------------------------------------------------------------
// Rigs
// ---------------------------------------------------------------------------

fn fake_rig(
    phone: &FakeLumia,
) -> (
    SimBus,
    Session<SimBus>,
    wpi_core::Phone<wpi_core::sim::SimLink>,
) {
    let bus = SimBus::new();
    bus.plug("1", phone.clone());
    let mut session = Session::new(bus.clone());
    let found = session.connect(Duration::from_secs(1)).unwrap();
    (bus, session, found.phone)
}

fn sim_rig(
    profile: LumiaProfile,
    mode: Mode,
) -> (
    SimBus,
    Session<SimBus>,
    wpi_core::Phone<wpi_core::sim::SimLink>,
    wpi_core::sim_lumia::LumiaJournal,
) {
    let bus = SimBus::new();
    let lumia = SimLumia::new(profile, mode);
    let journal = lumia.journal();
    bus.plug("1", lumia);
    let mut session = Session::new(bus.clone());
    let phone = session.connect(Duration::from_secs(1)).unwrap().phone;
    (bus, session, phone, journal)
}

/// A loader for emergency mode that any phone with a root key hash of
/// zeros takes: the header of a Qualcomm image, the marker of a loader and
/// a chain of two certificates.
fn loader_image() -> Vec<u8> {
    let mut image = vec![0u8; 0x28];
    image[0x0C..0x10].copy_from_slice(&0x2A00_0000u32.to_le_bytes());
    image.extend_from_slice(&[0x11; 0x18]);
    image.extend("QHSUSB_ARMPRG".encode_utf16().flat_map(u16::to_le_bytes));
    image.extend_from_slice(&[0x22; 0x08]);
    image.extend_from_slice(&[
        0x30, 0x82, 0x00, 0x08, 0x30, 0x82, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06,
    ]);
    image.extend_from_slice(&[
        0x30, 0x82, 0x00, 0x09, 0x30, 0x82, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10,
    ]);
    image.extend_from_slice(&[0x33; 0x08]);
    image
}

#[test]
fn the_folder_with_a_loader_for_the_phone_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let empty = dir.path().join("RM-1045");
    let other = dir.path().join("RM-820");
    let with_loader = dir.path().join("RM-825");
    for folder in [&empty, &other, &with_loader] {
        std::fs::create_dir(folder).unwrap();
    }
    std::fs::write(other.join("readme.txt"), b"not a loader").unwrap();
    std::fs::write(with_loader.join("RM825_prg_v1.0.bin"), loader_image()).unwrap();
    let folders = [empty.as_path(), other.as_path(), with_loader.as_path()];

    // The root key of the loader of the tests is not one of a phone: a
    // phone with this hash takes none.
    assert_eq!(
        wpi_unlock::find_loaders_folder(folders, Some(&[0x5A; 32])),
        None
    );
    // A blank hash takes any loader.
    assert_eq!(
        wpi_unlock::find_loaders_folder(folders, Some(&[0; 32])),
        Some(with_loader.clone())
    );
    assert_eq!(
        wpi_unlock::find_loaders_folder([empty.as_path()], None),
        None
    );
}

fn emergency_phone(loader_hangs: bool) -> FakeLumia {
    let phone = FakeLumia::new(Settings {
        qualcomm_rkh: Some([0; 32]),
        qualcomm_loader_hangs: loader_hangs,
        ..Settings::default()
    });
    phone.start_in_emergency();
    phone
}

/// The commands of the download protocol and of the loader, by their first
/// byte, with the frames of the download protocol opened.
fn emergency_commands(phone: &FakeLumia) -> Vec<u8> {
    phone
        .journal()
        .into_iter()
        .filter(|entry| entry.emergency)
        .filter_map(|entry| match qcom_edl::frame::decode_frame(&entry.data) {
            Ok(command) => command.first().copied(),
            Err(_) => entry.data.first().copied(),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Mass storage mode
// ---------------------------------------------------------------------------

#[test]
fn a_phone_in_mass_storage_mode_stays_there() {
    let (bus, mut session, phone, journal) = sim_rig(LumiaProfile::legacy(), Mode::MassStorage);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let done = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::switch_to_mass_storage(&mut hooks, &mut session, phone).unwrap()
    };
    assert_eq!(done.message, "Phone is in Mass Storage Mode");
    assert_eq!(host.log, ["Phone is already in Mass Storage Mode"]);
    assert!(commands(&journal).is_empty());
    assert_eq!(bus.now(), Duration::ZERO);
}

#[test]
fn a_phone_in_flash_mode_goes_to_mass_storage_mode() {
    let (bus, mut session, phone, journal) = sim_rig(LumiaProfile::legacy(), Mode::Flash);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let start = bus.now();
    let done = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::switch_to_mass_storage(&mut hooks, &mut session, phone).unwrap()
    };
    assert_eq!(done.message, "Phone is in Mass Storage Mode");
    assert_eq!(
        done.phone.as_ref().map(wpi_core::Phone::mode),
        Some(Mode::MassStorage)
    );
    let sent = commands(&journal);
    assert_eq!(sent.last().map(String::as_str), Some("F:NOKM"), "{sent:?}");
    assert_eq!(
        host.messages(),
        ["Rebooting phone to Mass Storage mode..."; 2]
    );
    // The restart of the simulated phone.
    assert_eq!(bus.now() - start, Duration::from_secs(8));
}

#[test]
fn fix_boot_ends_when_the_disk_never_shows_up() {
    let (bus, mut session, phone, _) = sim_rig(LumiaProfile::legacy(), Mode::MassStorage);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let error = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::fix_boot(
            &mut hooks,
            &mut session,
            phone,
            &NoDisks,
            &VolumeAccess::Partitions,
        )
        .err()
        .unwrap()
    };
    assert!(
        matches!(error, Error::Core(wpi_core::Error::NoDisk { .. })),
        "{error:?}"
    );
    assert_eq!(
        host.log,
        [
            "Command: Fix boot after unlocking bootloader",
            "Phone is already in Mass Storage Mode"
        ]
    );
    assert_eq!(
        host.statuses,
        [(
            Activity::Patching,
            Some("Applying patches...".to_owned()),
            None
        )]
    );
    assert_eq!(bus.now(), wpi_core::DISK_TIMEOUT);
}

#[test]
fn root_access_needs_mass_storage_mode() {
    // A phone of the newer generation with a locked boot loader cannot go to
    // mass storage mode; nothing is written.
    let (bus, mut session, phone, journal) = sim_rig(LumiaProfile::default(), Mode::Flash);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let error = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::enable_root_access(
            &mut hooks,
            &mut session,
            phone,
            &NoDisks,
            &VolumeAccess::Partitions,
        )
        .err()
        .unwrap()
    };
    assert!(
        matches!(error, Error::Core(wpi_core::Error::NotUnlocked)),
        "{error:?}"
    );
    assert!(
        commands(&journal)
            .iter()
            .all(|command| !command.contains("NOKXFS") && !command.contains("NOKM")),
        "{:?}",
        commands(&journal)
    );
}

// ---------------------------------------------------------------------------
// The checks before the unlock
// ---------------------------------------------------------------------------

#[test]
fn inspect_tells_the_generation_and_the_state() {
    let phone = FakeLumia::new(Settings::default());
    let (bus, mut session, found) = fake_rig(&phone);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let (facts, kept) = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::inspect(&mut hooks, &mut session, found).unwrap()
    };
    assert_eq!(facts.generation, Generation::SpecB);
    assert_eq!(facts.mode, Mode::Flash);
    assert_eq!(facts.platform_id.as_deref(), Some("Nokia.TEST.P0001"));
    assert_eq!(
        facts.root_key_hash,
        Some((0..32).map(|i| 0xA0 + i as u8).collect())
    );
    assert!(!facts.already_unlocked);
    assert!(kept.is_some());

    // A phone that was unlocked before is unlocked again.
    let phone = FakeLumia::new(Settings {
        gpt_answer: common::gpt_answer(&common::disk_start(&[
            ("UEFI_BS_NV", 0x5100, 0x52FF),
            ("IS_UNLOCKED", 0x5300, 0x5307),
            ("EFIESP", 0x6000, 0x6FFF),
        ])),
        ..Settings::default()
    });
    let (bus, mut session, found) = fake_rig(&phone);
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let (facts, _) = wpi_unlock::inspect(&mut hooks, &mut session, found).unwrap();
    assert!(facts.already_unlocked);
    drop(hooks);

    // The older generation.
    let phone = FakeLumia::new(Settings {
        flash_protocol_major: 1,
        flash_protocol_minor: 15,
        ..Settings::default()
    });
    let (bus, mut session, found) = fake_rig(&phone);
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let (facts, _) = wpi_unlock::inspect(&mut hooks, &mut session, found).unwrap();
    assert_eq!(facts.generation, Generation::SpecA);
    assert!(facts.boot_loader_unlocked);
    assert!(!facts.already_unlocked);
    assert!(!facts.engineering_sbl3);
    drop(hooks);

    // Unlocked by this tool before, with and without an engineering SBL3.
    for engineering in [false, true] {
        let mut partitions = vec![
            ("SBL1", 0x400, 0x4FF),
            ("HACK", 0x500, 0x500),
            ("SBL2", 0x501, 0x5FF),
            ("EFIESP", 0x6000, 0x6FFF),
        ];
        if engineering {
            partitions.push(("IS_UNLOCKED_SBL3", 0x7000, 0x703F));
        }
        let phone = FakeLumia::new(Settings {
            flash_protocol_major: 1,
            flash_protocol_minor: 15,
            gpt_answer: common::gpt_answer(&common::disk_start(&partitions)),
            ..Settings::default()
        });
        let (bus, mut session, found) = fake_rig(&phone);
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        let (facts, _) = wpi_unlock::inspect(&mut hooks, &mut session, found).unwrap();
        assert!(facts.already_unlocked);
        assert_eq!(facts.engineering_sbl3, engineering);
        drop(hooks);
    }

    // A locked one is not asked for its partition table.
    let phone = FakeLumia::new(Settings {
        flash_protocol_major: 1,
        flash_protocol_minor: 15,
        security: [0x03, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x01],
        ..Settings::default()
    });
    let (bus, mut session, found) = fake_rig(&phone);
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let (facts, _) = wpi_unlock::inspect(&mut hooks, &mut session, found).unwrap();
    assert!(!facts.boot_loader_unlocked);
    assert!(!facts.already_unlocked);
    assert!(phone.sent("NOKT").is_empty(), "{:?}", phone.commands());
}

#[test]
fn inspect_of_a_phone_that_stops_answering_ends() {
    let phone = FakeLumia::new(Settings::default());
    phone.silent_from("NOKXFR", 1);
    let (bus, mut session, found) = fake_rig(&phone);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let start = bus.now();
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let result = wpi_unlock::inspect(&mut hooks, &mut session, found);
    assert!(result.is_err());
    // Every wait has its limit.
    assert!(
        bus.now() - start < Duration::from_secs(600),
        "{:?}",
        bus.now() - start
    );
}

#[test]
fn unlock_refuses_an_ffu_of_another_phone() {
    let dir = tempfile::tempdir().unwrap();
    let ffu = dir.path().join("profile.ffu");
    std::fs::write(&ffu, common::synthetic_ffu(&common::uefi_partition(), 4000)).unwrap();
    let phone = FakeLumia::new(Settings {
        platform_id: "Nokia.OTHER.P0002".into(),
        // No R&D certificate: the boot loader is secure.
        security: [0x03, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x01],
        ..Settings::default()
    });
    let (bus, mut session, found) = fake_rig(&phone);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let args = UnlockUefi {
        profile_ffu: &ffu,
        programmer: None,
        donor_ffu: None,
        re_unlock: false,
        volumes: VolumeAccess::Partitions,
    };
    let error = wpi_unlock::unlock_uefi(&mut hooks, &mut session, found, &NoDisks, &args)
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        "Profile FFU has wrong Platform ID for connected phone"
    );
    assert!(phone.sent("NOKXFS").is_empty());
}

#[test]
fn unlock_with_a_missing_profile_ffu_writes_nothing() {
    let phone = FakeLumia::new(Settings::default());
    let (bus, mut session, found) = fake_rig(&phone);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let args = UnlockUefi {
        profile_ffu: Path::new("no such file.ffu"),
        programmer: None,
        donor_ffu: None,
        re_unlock: false,
        volumes: VolumeAccess::Partitions,
    };
    assert!(wpi_unlock::unlock_uefi(&mut hooks, &mut session, found, &NoDisks, &args).is_err());
    assert!(phone.sent("NOKXFS").is_empty());
}

// ---------------------------------------------------------------------------
// The older generation
// ---------------------------------------------------------------------------

#[test]
fn a_relock_does_not_start_while_another_phone_is_a_disk() {
    let phone = FakeLumia::new(Settings::default());
    let (bus, mut session, found) = fake_rig(&phone);
    bus.plug(
        "2",
        SimLumia::new(LumiaProfile::default(), Mode::MassStorage),
    );
    let disks = PhoneDisks::new(&phone, None);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let args = RelockUefi {
        profile_ffu: Path::new("missing.ffu"),
        do_reset_first: true,
        volumes: VolumeAccess::Partitions,
    };
    let error = wpi_unlock::relock_uefi(&mut hooks, &mut session, found, &disks, &args)
        .err()
        .unwrap();
    assert!(
        matches!(error, Error::Core(wpi_core::Error::OtherPhoneDisk)),
        "{error:?}"
    );
    assert!(phone.sent("NOKXFS").is_empty());
}

#[test]
fn the_firmware_unlock_refuses_an_old_flash_application() {
    let dir = tempfile::tempdir().unwrap();
    let ffu = dir.path().join("profile.ffu");
    std::fs::write(&ffu, common::synthetic_ffu(&common::uefi_partition(), 4000)).unwrap();
    let phone = FakeLumia::new(Settings {
        flash_protocol_major: 1,
        flash_protocol_minor: 15,
        flash_app_major: 1,
        flash_app_minor: 27,
        ..Settings::default()
    });
    let (bus, mut session, found) = fake_rig(&phone);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let args = UnlockFirmware {
        ffu: &ffu,
        loaders: None,
        sbl3: None,
        donor_ffu: None,
        volumes: VolumeAccess::Partitions,
    };
    let error = wpi_unlock::unlock_firmware_v1(&mut hooks, &mut session, found, &NoDisks, &args)
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        "Error: The version of the Flash Application on the phone is too old. Update your phone using Windows Updates or flash a newer ROM to your phone. Then try again."
    );
    drop(hooks);
    assert_eq!(host.log, ["Assembling data for unlock"]);
    assert!(phone.sent("NOKXFS").is_empty());
}

#[test]
fn the_firmware_relock_in_emergency_mode_needs_the_loaders() {
    let phone = emergency_phone(false);
    let (bus, mut session, found) = fake_rig(&phone);
    assert_eq!(found.mode(), Mode::QualcommDownload);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let args = RelockFirmware {
        ffu: Path::new("unused.ffu"),
        loaders: None,
        volumes: VolumeAccess::Partitions,
    };
    let error = wpi_unlock::relock_firmware_v1(&mut hooks, &mut session, found, &NoDisks, &args)
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "Error: Path for Loaders is mandatory.");
    assert!(emergency_commands(&phone).is_empty());
}

#[test]
fn the_partition_table_goes_back_through_a_loader() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("loader.bin"), loader_image()).unwrap();
    let gpt: Vec<u8> = (0..0x4200u32).map(|i| (i * 7 % 251) as u8).collect();
    let phone = emergency_phone(false);
    phone.restarts(&[Restart::Back {
        away: Duration::from_secs(5),
        app: 'B',
    }]);
    let (bus, mut session, found) = fake_rig(&phone);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let start = bus.now();
    let done = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::restore_gpt_with_loader(&mut hooks, &mut session, found, &gpt, dir.path())
            .unwrap()
    };
    assert_eq!(done.message, "Partition closed. Flashing ready. Rebooting.");
    // One byte short: the bounds check of the loaders.
    let writes = phone.emergency_writes();
    let written: Vec<u8> = writes.iter().flat_map(|(_, data)| data.clone()).collect();
    assert_eq!(writes.first().map(|(at, _)| *at), Some(0x200));
    assert_eq!(written, gpt[..0x41FF]);
    let loader_len = loader_image().len().div_ceil(0x100);
    let mut expected = vec![0x18, 0x06];
    expected.extend(std::iter::repeat_n(0x0F, loader_len));
    expected.extend([0x05, 0x01, 0x17, 0x1B]);
    expected.extend(std::iter::repeat_n(0x07, 0x41FFusize.div_ceil(0x400)));
    expected.extend([0x15, 0x0B]);
    assert_eq!(emergency_commands(&phone), expected);
    assert_eq!(
        host.log,
        [
            "Sending loader",
            "Attempt 1",
            "Loader sent successfully",
            "Partition opened.",
            "Flash GPT at 0x00000200",
            "Partition closed. Flashing ready. Rebooting.",
        ]
    );
    // The loader starts in a second.
    assert_eq!(bus.now() - start, Duration::from_secs(1));
}

#[test]
fn the_partition_table_is_not_restored_without_a_loader() {
    let dir = tempfile::tempdir().unwrap();
    let phone = emergency_phone(false);
    let (bus, mut session, found) = fake_rig(&phone);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let error = wpi_unlock::restore_gpt_with_loader(
        &mut hooks,
        &mut session,
        found,
        &[0; 0x4200],
        dir.path(),
    )
    .err()
    .unwrap();
    assert_eq!(
        error.to_string(),
        "Error: Unexpected error during scanning for loaders."
    );
    assert_eq!(emergency_commands(&phone), [0x18]);
}

#[test]
fn a_loader_that_never_starts_ends_the_restore() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("loader.bin"), loader_image()).unwrap();
    let phone = emergency_phone(true);
    let (bus, mut session, found) = fake_rig(&phone);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let start = bus.now();
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let error = wpi_unlock::restore_gpt_with_loader(
        &mut hooks,
        &mut session,
        found,
        &[0; 0x4200],
        dir.path(),
    )
    .err()
    .unwrap();
    assert_eq!(
        error.to_string(),
        "Phone failed to switch to emergency flash mode."
    );
    drop(hooks);
    assert!(phone.emergency_writes().is_empty());
    assert_eq!(bus.now() - start, Duration::from_secs(60));
}

// ---------------------------------------------------------------------------
// The relock of a made-up phone
// ---------------------------------------------------------------------------

/// A phone that this tool unlocked, with only a disk in mass storage mode
/// and the original start of EFIESP in the second half of the partition.
struct UnlockedPhone {
    /// The partitions that tell how far the unlock came. With
    /// `IS_UNLOCKED_SBL3` it is a Spec A phone with an old boot manager.
    marks: &'static [&'static str],
    /// MainOS looks encrypted, so no file is restored. Otherwise neither
    /// EFIESP nor MainOS has a file system, and every restore fails.
    encrypted: bool,
    /// When the user holds the power button in mass storage mode.
    button: Option<Duration>,
    /// The repository has the image that the switch to mass storage mode
    /// needs.
    reaches_mass_storage: bool,
}

struct Relocked {
    result: Result<&'static str, Error>,
    log: Vec<String>,
    phone: FakeLumia,
    table: Vec<String>,
    /// Whether the original start of EFIESP was flashed.
    efiesp_put_back: bool,
}

impl Relocked {
    fn says_relocked(&self) -> bool {
        self.result.is_ok() || self.log.iter().any(|line| line == "Phone is relocked")
    }
}

impl UnlockedPhone {
    fn relock(&self) -> Relocked {
        const EFIESP: u64 = 0x3000;
        const MAIN_OS: u64 = 0x4000;
        let mut partitions = vec![
            ("DPP", 0x800, 0x8FF),
            ("SBL1", 0x900, 0x9FF),
            ("TZ", 0xA00, 0xAFF),
            ("PLAT", 0xB00, 0xBFF),
            ("UEFI_BS_NV", 0x1000, 0x11FF),
            ("UEFI", 0x2000, 0x2FFF),
            ("EFIESP", EFIESP, MAIN_OS - 1),
            ("MainOS", MAIN_OS, 0x40FF),
        ];
        for (mark, first) in self.marks.iter().zip((0x4200..).step_by(0x200)) {
            partitions.push((mark, first, first + 0x1FF));
        }
        let mut disk = vec![0u8; 0x4800 * 0x200];
        disk[..0x4400].copy_from_slice(&common::disk_start(&partitions));
        let mut backup: Vec<u8> = (0..0x1000).map(|i| (i % 241) as u8).collect();
        backup[3..11].copy_from_slice(b"MSDOS5.0");
        let middle = (EFIESP + MAIN_OS) as usize / 2 * 0x200;
        disk[middle..middle + backup.len()].copy_from_slice(&backup);
        if self.encrypted {
            let main_os = MAIN_OS as usize * 0x200;
            disk[main_os + 3..main_os + 11].copy_from_slice(b"-FVE-FS-");
        }

        let dir = tempfile::tempdir().unwrap();
        let ffu = dir.path().join("profile.ffu");
        let mut efiesp = vec![0u8; common::CHUNK];
        efiesp[0x0E] = 4;
        let images = [
            ("UEFI", &common::uefi_partition()[..]),
            ("EFIESP", &efiesp[..]),
        ];
        std::fs::write(&ffu, common::synthetic_ffu_with(&images, 4000)).unwrap();
        let mut store = MemoryStore::default();
        if self.reaches_mass_storage {
            store.ffus.push(KnownFfu {
                platform_id: "Nokia.TEST.P0001".to_owned(),
                firmware: None,
                os_version: None,
                path: ffu.clone(),
            });
        }

        let mut settings = Settings {
            // No R&D certificate: the boot loader is secure.
            security: [0x03, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x01],
            gpt_answer: common::gpt_answer(&disk[..0x4400]),
            boot_manager_boots_after: Some(Duration::from_secs(4)),
            mass_storage_reset_after: self.button,
            only_a_disk: true,
            follows_nv: true,
            ..Settings::default()
        };
        if self.marks.contains(&"IS_UNLOCKED_SBL3") {
            // The versions of a Lumia 820, which takes unsigned data.
            settings.flash_protocol_major = 1;
            settings.flash_protocol_minor = 18;
            settings.flash_app_minor = 2;
            settings.security = [0; 8];
            settings.old_boot_manager = true;
        }
        let phone = FakeLumia::new(settings);
        let disk: SharedDisk = Arc::new(Mutex::new(disk));
        let disks = PhoneDisks::new(&phone, Some(disk.clone()));
        let (bus, mut session, found) = fake_rig(&phone);
        let mut host = Recorder::default();
        let args = RelockUefi {
            profile_ffu: &ffu,
            do_reset_first: true,
            volumes: VolumeAccess::Partitions,
        };
        let result = {
            let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus);
            wpi_unlock::relock_uefi(&mut hooks, &mut session, found, &disks, &args)
                .map(|done| done.message)
        };
        Relocked {
            result,
            log: host.log,
            table: names(&gpt_of(&disk))
                .into_iter()
                .map(str::to_owned)
                .collect(),
            efiesp_put_back: was_sent(&phone, &backup),
            phone,
        }
    }
}

const UNLOCKED: &[&str] = &["BACKUP_BS_NV", "IS_UNLOCKED"];

#[test]
fn a_relock_keeps_what_it_found_until_the_user_restarts_the_phone() {
    // The wait for the button is 600 s.
    for button in [40, 700] {
        let relocked = UnlockedPhone {
            marks: UNLOCKED,
            encrypted: true,
            button: Some(Duration::from_secs(button)),
            reaches_mass_storage: true,
        }
        .relock();
        assert!(relocked.result.is_ok(), "{button}: {:?}", relocked.result);
        assert!(relocked.efiesp_put_back, "{button}: {:?}", relocked.log);
        assert!(!relocked.table.iter().any(|name| name == "IS_UNLOCKED"));
    }
}

#[test]
fn a_relock_that_nobody_restarts_the_phone_for_ends_unfinished() {
    let relocked = UnlockedPhone {
        marks: UNLOCKED,
        encrypted: true,
        button: None,
        reaches_mass_storage: true,
    }
    .relock();
    assert!(!relocked.says_relocked(), "{:?}", relocked.log);
    assert!(relocked.table.iter().any(|name| name == "IS_UNLOCKED"));
}

#[test]
fn a_relock_stops_before_the_flash_when_a_restore_failed() {
    let relocked = UnlockedPhone {
        marks: UNLOCKED,
        encrypted: false,
        button: Some(Duration::from_secs(40)),
        reaches_mass_storage: true,
    }
    .relock();
    assert!(!relocked.says_relocked(), "{:?}", relocked.log);
    // The first restore is on EFIESP. The one on MainOS would name NTFS.
    let error = relocked.result.unwrap_err().to_string();
    assert!(error.contains("Invalid boot sector signature"), "{error}");
    assert!(relocked.table.iter().any(|name| name == "IS_UNLOCKED"));
    assert_eq!(relocked.phone.app(), Some('M'));
}

#[test]
fn a_relock_of_an_unlocked_phone_stops_when_it_cannot_reach_its_files() {
    let relocked = UnlockedPhone {
        marks: UNLOCKED,
        encrypted: false,
        button: None,
        reaches_mass_storage: false,
    }
    .relock();
    assert!(!relocked.says_relocked(), "{:?}", relocked.log);
    assert!(relocked.phone.sent("NOKXFS").is_empty());
}

#[test]
fn a_half_unlocked_phone_is_put_back_without_mass_storage_mode() {
    let relocked = UnlockedPhone {
        marks: &["BACKUP_BS_NV"],
        encrypted: false,
        button: None,
        reaches_mass_storage: false,
    }
    .relock();
    assert!(
        relocked
            .log
            .contains(&"Skipping Mass Storage mode".to_owned())
    );
    assert!(!relocked.table.iter().any(|name| name == "BACKUP_BS_NV"));
    // Nobody looked at its files.
    assert!(!relocked.says_relocked(), "{:?}", relocked.log);
}

#[test]
fn a_phone_with_an_old_boot_manager_is_relocked() {
    let relocked = UnlockedPhone {
        marks: &["HACK", "IS_UNLOCKED_SBL3", "BACKUP_BS_NV"],
        encrypted: true,
        button: Some(Duration::from_secs(40)),
        reaches_mass_storage: true,
    }
    .relock();
    assert!(relocked.result.is_ok(), "{:?}", relocked.result);
    assert!(!relocked.table.iter().any(|name| name == "BACKUP_BS_NV"));
}

// ---------------------------------------------------------------------------
// The whole unlock and relock of a Spec B phone, on the records
// ---------------------------------------------------------------------------

/// The phone disk of the imagepatch suite: the partition table, EFIESP and
/// UEFI of an FFU image, and the small MainOS volume the original made from
/// the files of the same image; with the FFU image itself and the hashes of
/// the MainOS files before and after each patch of the original.
struct RecordedPhone {
    ffu: std::path::PathBuf,
    disk: Vec<u8>,
    efiesp: Vec<u8>,
    main_os_original: BTreeMap<String, String>,
    main_os_root_access_only: BTreeMap<String, String>,
    main_os_patched: BTreeMap<String, String>,
}

fn recorded_bytes(oracle: &Oracle, value: &Value) -> Vec<u8> {
    match value["hex"].as_str() {
        Some(text) => (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
            .collect(),
        None => oracle.blob(text(value, "blob").unwrap()),
    }
}

fn hashes(value: &Value) -> BTreeMap<String, String> {
    value
        .as_object()
        .unwrap()
        .iter()
        .map(|(path, hash)| (path.clone(), hash.as_str().unwrap().to_owned()))
        .collect()
}

fn recorded_phone(oracle: &Oracle) -> Option<RecordedPhone> {
    let records = oracle.suite("usb/wpi-imagepatch");
    let of_kind = |kind: &'static str| {
        records
            .iter()
            .filter(move |record| text(record, "kind") == Some(kind))
    };
    let small = of_kind("small-mainos").next()?.clone();
    let ffu = text(&small, "ffu").unwrap().to_owned();
    if !Path::new(&ffu).exists() {
        return None;
    }
    let sector_count = of_kind("sector-count")
        .find(|record| text(record, "ffu") == Some(&ffu))?
        .clone();
    let uefi_record = of_kind("disk")
        .find(|record| {
            text(record, "ffu") == Some(&ffu) && text(record, "variant") == Some("plain")
        })?
        .clone();
    let mut gpt = Gpt::parse(oracle.blob(text(&sector_count, "gpt_blob").unwrap())).unwrap();
    let main_os = gpt.partition_mut("MainOS").unwrap();
    let main_os_first = main_os.first_sector();
    let main_os_sectors = number(&small, "sector_count");
    main_os.set_last_sector(main_os_first + main_os_sectors - 1);
    gpt.rebuild().unwrap();

    let efiesp = oracle.blob(text(&sector_count, "efiesp_blob").unwrap());
    let mut disk = vec![0u8; ((main_os_first + main_os_sectors) as usize) * 0x200];
    let mut put = |sector: u64, data: &[u8]| {
        disk[sector as usize * 0x200..][..data.len()].copy_from_slice(data);
    };
    let mut image = wpi_ffu::Ffu::open(&ffu).unwrap();
    put(0, &image.get_sectors(0, 1).unwrap());
    put(1, gpt.buffer());
    put(gpt.partition("EFIESP").unwrap().first_sector(), &efiesp);
    put(
        gpt.partition("UEFI").unwrap().first_sector(),
        &recorded_bytes(oracle, &uefi_record["uefi"]),
    );
    put(main_os_first, &recorded_bytes(oracle, &small["volume"]));
    let steps = list(&small, "steps");
    let step = |definition: &str| {
        hashes(
            &steps
                .iter()
                .find(|step| text(step, "definition") == Some(definition))
                .unwrap()["files"],
        )
    };
    Some(RecordedPhone {
        ffu: ffu.into(),
        disk,
        efiesp,
        main_os_original: hashes(&small["files"]),
        main_os_root_access_only: step(wpi_imagepatch::ROOT_ACCESS_MAIN_OS),
        main_os_patched: step(wpi_imagepatch::SECURE_BOOT_HACK_MAIN_OS),
    })
}

fn gpt_of(disk: &SharedDisk) -> Gpt {
    Gpt::parse(disk.lock().unwrap()[..0x4400].to_vec()).unwrap()
}

fn names(gpt: &Gpt) -> Vec<&str> {
    gpt.partitions
        .iter()
        .map(|partition| partition.name.as_str())
        .collect()
}

/// The hashes of the MainOS files on the disk.
fn main_os_hashes(disk: &SharedDisk, files: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let copy = disk.lock().unwrap().clone();
    let mut storage = MassStorage::new(StreamDisk::new(io::Cursor::new(copy)));
    let mut target = NtfsTarget::new(storage.partition_stream("MainOS").unwrap()).unwrap();
    files
        .keys()
        .map(|path| {
            (
                path.clone(),
                wpi_test_oracle::sha256(&target.read(path).unwrap()),
            )
        })
        .collect()
}

/// Inverts the first byte of a file of MainOS and returns what it was.
fn flip_first_byte(disk: &SharedDisk, path: &str) -> u8 {
    let mut bytes = disk.lock().unwrap();
    let mut storage = MassStorage::new(StreamDisk::new(io::Cursor::new(&mut bytes[..])));
    let mut target = NtfsTarget::new(storage.partition_stream("MainOS").unwrap()).unwrap();
    let old = target.read(path).unwrap()[0];
    target.write_at(path, 0, &[old ^ 0xFF]).unwrap();
    old
}

/// Whether some write of the flash application carried these bytes.
fn was_sent(phone: &FakeLumia, data: &[u8]) -> bool {
    phone
        .sent("NOKXFS")
        .iter()
        .any(|entry| entry.data.windows(data.len()).any(|window| window == data))
}

/// The phone was switched off and on by the user, and comes back in flash
/// mode; the session finds it.
fn power_cycle(
    phone: &FakeLumia,
    bus: &SimBus,
    session: &mut Session<SimBus>,
) -> wpi_core::Phone<wpi_core::sim::SimLink> {
    phone.power_cycle();
    let mut bus = bus.clone();
    wpi_core::Bus::pause(&mut bus, Duration::from_secs(2));
    session.connect(Duration::from_secs(1)).unwrap().phone
}

fn compact(host: &Recorder) -> Vec<String> {
    let mut messages: Vec<String> = Vec::new();
    for message in host.messages() {
        if messages.last() != Some(&message) {
            messages.push(message);
        }
    }
    messages
}

/// A Spec B phone with a secure boot loader in flash mode, with the disk of
/// the records, and a store that knows the FFU image.
struct SpecBRig {
    recorded: RecordedPhone,
    original_gpt: Gpt,
    disk: SharedDisk,
    phone: FakeLumia,
    disks: PhoneDisks,
    bus: SimBus,
    session: Session<SimBus>,
    found: Option<wpi_core::Phone<wpi_core::sim::SimLink>>,
    store: MemoryStore,
}

fn spec_b_rig() -> Option<SpecBRig> {
    spec_b_rig_with(None)
}

/// [`spec_b_rig`] with a phone that reconnects once in mass storage mode
/// after `reconnects_after`, if given.
fn spec_b_rig_with(reconnects_after: Option<Duration>) -> Option<SpecBRig> {
    let Some(oracle) = Oracle::from_env() else {
        eprintln!("WPI_ORACLE_DIR is not set; skipped");
        return None;
    };
    let Some(recorded) = recorded_phone(&oracle) else {
        eprintln!("the records or the FFU image are missing; skipped");
        return None;
    };
    let platform_id = wpi_ffu::Ffu::open(&recorded.ffu)
        .unwrap()
        .platform_id()
        .to_owned();
    let original_gpt = Gpt::parse(recorded.disk[..0x4400].to_vec()).unwrap();
    let disk: SharedDisk = Arc::new(Mutex::new(recorded.disk.clone()));
    let phone = FakeLumia::new(Settings {
        platform_id: format!("{platform_id}.P0001"),
        // No R&D certificate: the boot loader is secure.
        security: [0x03, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x01],
        gpt_answer: common::gpt_answer(&disk.lock().unwrap()[..0x4400]),
        boot_manager_boots_after: Some(Duration::from_secs(4)),
        mass_storage_reset_after: Some(Duration::from_secs(20)),
        mass_storage_reconnects_after: reconnects_after,
        follows_nv: true,
        ..Settings::default()
    });
    let disks = PhoneDisks::new(&phone, Some(disk.clone()));
    let (bus, session, found) = fake_rig(&phone);
    let store = MemoryStore {
        ffus: vec![KnownFfu {
            platform_id,
            firmware: None,
            os_version: None,
            path: recorded.ffu.clone(),
        }],
        ..MemoryStore::default()
    };
    Some(SpecBRig {
        recorded,
        original_gpt,
        disk,
        phone,
        disks,
        bus,
        session,
        found: Some(found),
        store,
    })
}

const FROM_BOOT_MANAGER: Restart = Restart::Back {
    away: Duration::from_secs(5),
    app: 'B',
};

#[test]
fn a_spec_b_phone_is_unlocked_and_relocked() {
    let Some(rig) = spec_b_rig() else {
        return;
    };
    let SpecBRig {
        recorded,
        original_gpt,
        disk,
        phone,
        disks,
        bus,
        mut session,
        found,
        mut store,
    } = rig;
    let found = found.unwrap();
    let from_boot_manager = FROM_BOOT_MANAGER;
    // The restarts the plan decides: four of the custom flashes, which keep
    // the flashing status and come back in flash mode, and the last one,
    // which clears it: the phone starts from the boot manager.
    phone.restarts(&[
        Restart::QUICK,
        Restart::QUICK,
        Restart::QUICK,
        Restart::QUICK,
        from_boot_manager,
    ]);
    let mut host = Recorder::default();

    // The unlock.
    let args = UnlockUefi {
        profile_ffu: &recorded.ffu,
        programmer: None,
        donor_ffu: None,
        re_unlock: false,
        volumes: VolumeAccess::Partitions,
    };
    let start = bus.now();
    let done = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::unlock_uefi_and_boot(&mut hooks, &mut session, found, &disks, &args).unwrap()
    };
    let took = bus.now() - start;
    assert_eq!(done.message, "Bootloader unlocked successfully!");
    assert_eq!(
        done.phone.as_ref().map(wpi_core::Phone::mode),
        Some(Mode::Normal)
    );
    assert_eq!(
        compact(&host),
        [
            "Assembling data for unlock",
            "Enabling Test Signing",
            "Initializing flash...",
            "Scanning for flashing-profile",
            "Flash succeeded!",
            "Initializing flash...",
            "Rebooting phone to Mass Storage mode...",
            "Create backup partition...",
            "Boot optimization...",
            "You need to manually reset your phone now!",
            "Rebooting phone...",
            "Initializing flash...",
            "Booting phone...",
        ]
    );
    assert_eq!(
        host.log
            .iter()
            .filter(|line| !line.starts_with("WARNING"))
            .map(String::as_str)
            .collect::<Vec<_>>(),
        [
            "Assembling data for unlock",
            "Enabling Test Signing",
            "No flashing profile found",
            "Custom flash attempt: 1 of 64",
            "Flashing in progress!",
            "Saved flashing profile",
            "Custom flash succeeded!",
            "Phone performs hard exit",
            "Saved flashing profile",
            "Phone performs hard exit",
            "The phone is currently in Mass Storage Mode",
            "To continue the unlock-sequence, the phone needs to be rebooted",
            "Keep the phone connected to the PC",
            "Reboot the phone manually by pressing and holding the power-button of the phone for about 10 seconds until it vibrates",
            "The unlock-sequence will resume automatically",
            "Waiting for manual reset of the phone...",
            "Bootloader unlocked!",
        ]
    );
    // The disk was looked at when it showed up, then opened for writing.
    assert_eq!(
        *disks.opened.lock().unwrap(),
        [Access::Read, Access::ReadWrite]
    );

    // What went to the phone: the policy that turns secure boot off, and
    // the EFIESP that the patch engine unlocks from the one of the image.
    let policy = wpi_unlock::secure_boot_policy().unwrap();
    assert!(was_sent(&phone, &policy[..0x1000]));
    let engine = wpi_imagepatch::default_engine().unwrap();
    let mut unlocked = recorded.efiesp.clone();
    wpi_imagepatch::patch_efiesp(
        &engine,
        &mut unlocked,
        &wpi_imagepatch::Donor::Ffu(&recorded.ffu),
        true,
    )
    .unwrap();
    let middle = unlocked.len() / 4;
    assert!(was_sent(&phone, &unlocked[middle..middle + 0x1000]));
    // The partition table at the end: EFIESP whole again, the unlock flag,
    // and the NV variables in a partition of their own with the original
    // ones kept.
    let gpt = gpt_of(&disk);
    for name in ["IS_UNLOCKED", "BACKUP_BS_NV", "UEFI_BS_NV", "EFIESP"] {
        assert!(names(&gpt).contains(&name), "{name}: {:?}", names(&gpt));
    }
    assert!(gpt.partition("BACKUP_EFIESP").is_none());
    let efiesp = gpt.partition("EFIESP").unwrap();
    let before = original_gpt.partition("EFIESP").unwrap();
    assert_eq!(
        (efiesp.first_sector(), efiesp.last_sector()),
        (before.first_sector(), before.last_sector())
    );
    // MainOS has the boot patch of the original.
    let mut expected = recorded.main_os_original.clone();
    for (path, hash) in &recorded.main_os_patched {
        if recorded.main_os_root_access_only.get(path) == recorded.main_os_original.get(path) {
            expected.insert(path.clone(), hash.clone());
        }
    }
    let boot_patched = expected;
    assert_eq!(
        main_os_hashes(&disk, &recorded.main_os_original),
        boot_patched
    );
    assert_eq!(took, Duration::from_millis(45_800));

    // Root access, on and off, in mass storage mode of the unlocked phone.
    let found = power_cycle(&phone, &bus, &mut session);
    let mut host = Recorder::default();
    let done = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::enable_root_access(
            &mut hooks,
            &mut session,
            found,
            &disks,
            &VolumeAccess::Partitions,
        )
        .unwrap()
    };
    assert_eq!(done.message, "Root Access successfully enabled!");
    assert_eq!(
        compact(&host),
        [
            "Rebooting phone to Mass Storage mode...",
            "Enable Root Access on MainOS...",
        ]
    );
    assert_eq!(
        main_os_hashes(&disk, &recorded.main_os_original),
        recorded.main_os_patched
    );
    // A file that Root Access patched and that is in no known state any
    // more: the restore is not reported as a success.
    let changed = recorded
        .main_os_root_access_only
        .iter()
        .find(|(path, hash)| recorded.main_os_original.get(*path) != Some(*hash))
        .map(|(path, _)| path.clone())
        .unwrap();
    let first_byte = flip_first_byte(&disk, &changed);
    let found = session.connect(Duration::from_secs(1)).unwrap().phone;
    let mut host = Recorder::default();
    let error = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::disable_root_access(
            &mut hooks,
            &mut session,
            found,
            &disks,
            &VolumeAccess::Partitions,
        )
        .err()
        .unwrap()
    };
    assert!(
        error
            .to_string()
            .starts_with("Root Access could not be disabled."),
        "{error}"
    );
    assert!(
        compact(&host)
            .iter()
            .any(|line| line.starts_with("RootAccess-MainOS was not restored: ")),
        "{:?}",
        compact(&host)
    );
    assert_eq!(flip_first_byte(&disk, &changed), first_byte ^ 0xFF);

    let found = session.connect(Duration::from_secs(1)).unwrap().phone;
    assert_eq!(found.mode(), Mode::MassStorage);
    let mut host = Recorder::default();
    let done = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::disable_root_access(
            &mut hooks,
            &mut session,
            found,
            &disks,
            &VolumeAccess::Partitions,
        )
        .unwrap()
    };
    assert_eq!(done.message, "Root Access successfully disabled!");
    assert_eq!(
        main_os_hashes(&disk, &recorded.main_os_original),
        boot_patched
    );
    // fixbootafterunlockingbootloader finds the boot patch in place.
    let found = done.phone.unwrap();
    let mut host = Recorder::default();
    let done = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::fix_boot(
            &mut hooks,
            &mut session,
            found,
            &disks,
            &VolumeAccess::Partitions,
        )
        .unwrap()
    };
    assert_eq!(done.message, "Fixed bootloader!");
    assert_eq!(
        host.log,
        [
            "Command: Fix boot after unlocking bootloader",
            "Phone is already in Mass Storage Mode",
            "Fixed bootloader",
            "The phone is left in Mass Storage mode",
            "Press and hold the power-button of the phone for at least 10 seconds to reset the phone",
        ]
    );
    assert_eq!(
        main_os_hashes(&disk, &recorded.main_os_original),
        boot_patched
    );

    // The relock, from flash mode.
    let found = power_cycle(&phone, &bus, &mut session);
    // The restart before the custom flash of the switch, the end of the
    // first flash and the restart before the second keep flash mode; the
    // end of the second flash clears the flashing status.
    phone.restarts(&[
        Restart::QUICK,
        Restart::QUICK,
        Restart::QUICK,
        from_boot_manager,
    ]);
    let mut host = Recorder::default();
    let args = wpi_unlock::RelockUefi {
        profile_ffu: &recorded.ffu,
        do_reset_first: true,
        volumes: VolumeAccess::Partitions,
    };
    let start = bus.now();
    let result = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::relock_uefi_and_boot(&mut hooks, &mut session, found, &disks, &args)
    };
    let done = result.unwrap();
    let took = bus.now() - start;
    assert_eq!(done.message, "Bootloader restored successfully!");
    assert_eq!(
        done.phone.as_ref().map(wpi_core::Phone::mode),
        Some(Mode::Normal)
    );
    assert_eq!(
        compact(&host),
        [
            "Rebooting phone to Mass Storage mode...",
            "Patching...",
            "Rebooting phone...",
            "Rebooting phone to Flash mode...",
            "Flashing...",
            "Booting phone...",
        ]
    );
    assert_eq!(
        host.log
            .iter()
            .filter(|line| !line.starts_with("WARNING"))
            .map(String::as_str)
            .collect::<Vec<_>>(),
        [
            "Command: Relock phone",
            "Saved flashing profile",
            "Phone performs hard exit",
            "Edit BCD",
            "BS Removed",
            "Saved flashing profile",
            "Phone is relocked",
        ]
    );
    // The original start of EFIESP went back.
    assert!(was_sent(&phone, &recorded.efiesp[0x200..0x1200]));
    assert_eq!(took, Duration::from_millis(20_800));
    assert_eq!(done.message, "Bootloader restored successfully!");
    // MainOS is as it was, and so is the partition table.
    assert_eq!(
        main_os_hashes(&disk, &recorded.main_os_original),
        recorded.main_os_original
    );
    let gpt = gpt_of(&disk);
    assert_eq!(names(&gpt), names(&original_gpt));
}

/// A Lumia 640 that waited in mass storage mode for the user to restart it
/// dropped off the bus for a second and was back as the same disk. That is
/// not the restart: the unlock waits on for it, and ends well.
#[test]
fn a_reconnect_in_mass_storage_mode_is_not_taken_for_the_restart() {
    let Some(rig) = spec_b_rig_with(Some(Duration::from_secs(5))) else {
        return;
    };
    let SpecBRig {
        recorded,
        phone,
        disks,
        bus,
        mut session,
        found,
        mut store,
        ..
    } = rig;
    phone.restarts(&[
        Restart::QUICK,
        Restart::QUICK,
        Restart::QUICK,
        Restart::QUICK,
        FROM_BOOT_MANAGER,
    ]);
    let mut host = Recorder::default();
    let args = UnlockUefi {
        profile_ffu: &recorded.ffu,
        programmer: None,
        donor_ffu: None,
        re_unlock: false,
        volumes: VolumeAccess::Partitions,
    };
    let done = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::unlock_uefi_and_boot(&mut hooks, &mut session, found.unwrap(), &disks, &args)
            .unwrap()
    };
    assert_eq!(done.message, "Bootloader unlocked successfully!");

    // The user is asked a second time after the reconnect, and the log
    // says why.
    let asked = host
        .statuses
        .iter()
        .filter(|(activity, _, _)| *activity == Activity::WaitingForManualReset)
        .count();
    assert_eq!(asked, 2);
    let reconnects: Vec<&String> = host
        .log
        .iter()
        .filter(|line| line.starts_with("The phone reconnected in Mass Storage Mode"))
        .collect();
    assert_eq!(reconnects.len(), 1, "{:?}", host.log);
    assert!(!host.log.iter().any(|line| line.contains("wrong mode")));
    assert_eq!(
        host.log.last().map(String::as_str),
        Some("Bootloader unlocked!")
    );
}

/// The restarts of an unlock of the Spec B rig (see
/// [`a_spec_b_phone_is_unlocked_and_relocked`]).
const UNLOCK_RESTARTS: [Restart; 5] = [
    Restart::QUICK,
    Restart::QUICK,
    Restart::QUICK,
    Restart::QUICK,
    FROM_BOOT_MANAGER,
];

/// Where the partitions are, without their GUIDs (new ones are random).
fn layout(gpt: &Gpt) -> Vec<(String, u64, u64, u64)> {
    gpt.partitions
        .iter()
        .map(|partition| {
            (
                partition.name.clone(),
                partition.first_sector(),
                partition.last_sector(),
                partition.attributes,
            )
        })
        .collect()
}

/// What happened to a Lumia 640: the unlock stopped after the first flash
/// of EFIESP, because the wait for the restart out of mass storage mode
/// ended, the user restarted the phone, and the unlock was to be run again.
/// The original, and this port before, then take the half called EFIESP for
/// the whole partition and write the backup over the start of MainOS. Now
/// the second run ends exactly where an unlock that ran through ends.
#[test]
fn an_unlock_that_stopped_half_way_is_finished_by_a_second_run() {
    // An unlock that runs through, to compare with.
    let Some(rig) = spec_b_rig() else {
        return;
    };
    let through = {
        let SpecBRig {
            recorded,
            disk,
            phone,
            disks,
            bus,
            mut session,
            found,
            mut store,
            ..
        } = rig;
        phone.restarts(&UNLOCK_RESTARTS);
        let mut host = Recorder::default();
        let args = UnlockUefi {
            profile_ffu: &recorded.ffu,
            programmer: None,
            donor_ffu: None,
            re_unlock: false,
            volumes: VolumeAccess::Partitions,
        };
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::unlock_uefi_and_boot(&mut hooks, &mut session, found.unwrap(), &disks, &args)
            .unwrap();
        let disk = disk.lock().unwrap();
        disk.clone()
    };

    let Some(rig) = spec_b_rig() else {
        return;
    };
    let SpecBRig {
        recorded,
        original_gpt,
        disk,
        phone,
        disks,
        bus,
        mut session,
        found,
        mut store,
    } = rig;
    let original = disk.lock().unwrap().clone();

    // The first run: nobody restarts the phone in mass storage mode, and
    // the unlock ends when its time for that is over.
    phone.reset_mass_storage_after(None);
    phone.restarts(&UNLOCK_RESTARTS);
    let mut host = Recorder::default();
    let args = UnlockUefi {
        profile_ffu: &recorded.ffu,
        programmer: None,
        donor_ffu: None,
        re_unlock: false,
        volumes: VolumeAccess::Partitions,
    };
    let error = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::unlock_uefi(&mut hooks, &mut session, found.unwrap(), &disks, &args)
            .err()
            .unwrap()
    };
    assert!(
        matches!(
            error,
            Error::Timeout {
                what: wpi_unlock::Wait::ManualResetLeave,
                ..
            }
        ),
        "{error:?}"
    );

    // The phone as it is left: the original EFIESP is the first half and
    // is called BACKUP_EFIESP, the unlocked one is the second half, and the
    // mark of a finished unlock is missing.
    let stopped = gpt_of(&disk);
    let before = original_gpt.partition("EFIESP").unwrap();
    let half = before.size_in_sectors() / 2;
    let backup = stopped.partition("BACKUP_EFIESP").unwrap();
    let efiesp = stopped.partition("EFIESP").unwrap();
    assert_eq!(
        (backup.first_sector(), backup.last_sector()),
        (before.first_sector(), before.first_sector() + half - 1)
    );
    assert_eq!(
        (efiesp.first_sector(), efiesp.last_sector()),
        (before.first_sector() + half, before.last_sector())
    );
    assert!(stopped.partition("IS_UNLOCKED").is_none());

    // The user restarts the phone and runs the unlock again. A phone with
    // BACKUP_EFIESP counts as unlocked before, for the original and for the
    // screens of this program, so that is what the second run is told.
    phone.forget_restarts();
    let found = power_cycle(&phone, &bus, &mut session);
    phone.reset_mass_storage_after(Some(Duration::from_secs(20)));
    phone.restarts(&UNLOCK_RESTARTS);
    let mut host = Recorder::default();
    let args = UnlockUefi {
        re_unlock: true,
        ..args
    };
    let done = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::unlock_uefi_and_boot(&mut hooks, &mut session, found, &disks, &args).unwrap()
    };
    assert_eq!(done.message, "Bootloader unlocked successfully!");
    assert!(
        host.log
            .iter()
            .any(|line| line.starts_with("An earlier unlock of this phone stopped half way")),
        "{:?}",
        host.log
    );

    // The same partitions, and the same bytes on the whole disk behind the
    // partition table, as after the unlock that ran through.
    let finished = disk.lock().unwrap().clone();
    assert_eq!(
        layout(&gpt_of(&disk)),
        layout(&Gpt::parse(through[..0x4400].to_vec()).unwrap())
    );
    let differing = finished[0x4400..]
        .chunks(0x200)
        .zip(through[0x4400..].chunks(0x200))
        .enumerate()
        .filter(|(_, (ours, theirs))| ours != theirs)
        .map(|(index, _)| index as u64 + 0x22)
        .collect::<Vec<_>>();
    assert!(
        differing.is_empty(),
        "{} sectors differ, from 0x{:X} to 0x{:X}",
        differing.len(),
        differing[0],
        differing[differing.len() - 1]
    );
    assert_eq!(finished.len(), through.len());
    // And it is not the disk of the start.
    assert_ne!(finished[0x4400..], original[0x4400..]);
}

/// A Lumia 640 that started Windows after its unlock was on the bus a moment
/// before Windows had loaded its drivers, and could not be opened. The
/// unlock was done by then: it ends well and says that the phone could not
/// be watched, instead of "Failed to unlock the bootloader".
#[test]
fn a_phone_that_cannot_be_opened_in_windows_does_not_fail_a_finished_unlock() {
    let Some(rig) = spec_b_rig() else {
        return;
    };
    let SpecBRig {
        recorded,
        disk,
        phone,
        disks,
        bus,
        mut session,
        found,
        mut store,
        ..
    } = rig;
    phone.restarts(&UNLOCK_RESTARTS);
    bus.refuse_to_open_in_windows(Some("the driver is not loaded yet"));
    let mut host = Recorder::default();
    let args = UnlockUefi {
        profile_ffu: &recorded.ffu,
        programmer: None,
        donor_ffu: None,
        re_unlock: false,
        volumes: VolumeAccess::Partitions,
    };
    let done = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::unlock_uefi_and_boot(&mut hooks, &mut session, found.unwrap(), &disks, &args)
            .unwrap()
    };
    assert_eq!(done.message, "Bootloader unlocked successfully!");
    assert_eq!(done.detail, Some(wpi_unlock::NOT_WATCHED));
    assert!(
        host.log.iter().any(|line| line
            .starts_with("The work on the phone is done, but the phone could not be followed")
            && line.contains("the driver is not loaded yet")),
        "{:?}",
        host.log
    );
    assert!(gpt_of(&disk).partition("IS_UNLOCKED").is_some());
}

#[test]
fn the_fake_boot_manager_goes_on_to_windows() {
    let phone = FakeLumia::new(Settings {
        boot_manager_boots_after: Some(Duration::from_secs(4)),
        ..Settings::default()
    });
    phone.start_in('B');
    let bus = SimBus::new();
    bus.plug("1", phone.clone());
    let mut pause = bus.clone();
    wpi_core::Bus::pause(&mut pause, Duration::from_secs(5));
    assert_eq!(phone.app(), None);
    wpi_core::Bus::pause(&mut pause, Duration::from_secs(10));
    assert_eq!(phone.app(), Some('N'));
}

#[test]
fn an_unlock_that_could_not_reach_mass_storage_mode_does_not_start() {
    let Some(rig) = spec_b_rig() else {
        return;
    };
    let SpecBRig {
        recorded,
        original_gpt,
        disk,
        phone: _,
        disks,
        bus,
        mut session,
        found,
        ..
    } = rig;
    // Without a profile FFU in the repository the switch to mass storage
    // mode cannot write its image.
    let mut store = MemoryStore::default();
    let mut host = Recorder::default();
    let args = UnlockUefi {
        profile_ffu: &recorded.ffu,
        programmer: None,
        donor_ffu: None,
        re_unlock: false,
        volumes: VolumeAccess::Partitions,
    };
    let start = bus.now();
    let error = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::unlock_uefi(&mut hooks, &mut session, found.unwrap(), &disks, &args)
            .err()
            .unwrap()
    };
    // The original finds out after its first step and rolls back ("It is
    // not possible to unlock the bootloader straight after flashing"); the
    // port checks before that step and changes nothing.
    let said = error.to_string();
    assert!(
        said.starts_with("nothing was changed on the phone")
            && said.contains("The repository has no FFU file for this phone"),
        "{said}"
    );
    assert!(
        !host
            .statuses
            .iter()
            .any(|(_, message, _)| message.as_deref() == Some("Problem detected, rolling back...")),
        "{:?}",
        host.statuses
    );
    // The partition table is the one from before, and the disk was never
    // opened.
    assert_eq!(names(&gpt_of(&disk)), names(&original_gpt));
    assert!(disks.opened.lock().unwrap().is_empty());
    assert!(bus.now() - start < Duration::from_secs(120));
}

#[test]
fn an_unlock_does_not_start_while_another_phone_is_a_disk() {
    let Some(rig) = spec_b_rig() else {
        return;
    };
    let SpecBRig {
        recorded,
        phone,
        disks,
        bus,
        mut session,
        found,
        mut store,
        ..
    } = rig;
    bus.plug(
        "2",
        SimLumia::new(LumiaProfile::default(), Mode::MassStorage),
    );
    let mut host = Recorder::default();
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let args = UnlockUefi {
        profile_ffu: &recorded.ffu,
        programmer: None,
        donor_ffu: None,
        re_unlock: false,
        volumes: VolumeAccess::Partitions,
    };
    let error = wpi_unlock::unlock_uefi(&mut hooks, &mut session, found.unwrap(), &disks, &args)
        .err()
        .unwrap();
    assert!(
        matches!(error, Error::Core(wpi_core::Error::OtherPhoneDisk)),
        "{error:?}"
    );
    assert!(phone.sent("NOKXFS").is_empty());
}

#[test]
fn an_unlock_of_an_encrypted_phone_puts_it_back() {
    let Some(rig) = spec_b_rig() else {
        return;
    };
    let SpecBRig {
        recorded,
        original_gpt,
        disk,
        phone: _,
        disks,
        bus,
        mut session,
        found,
        mut store,
    } = rig;
    // MainOS looks encrypted with BitLocker.
    {
        let mut disk = disk.lock().unwrap();
        let main_os = original_gpt.partition("MainOS").unwrap().first_sector() as usize * 0x200;
        disk[main_os + 3..main_os + 11].copy_from_slice(b"-FVE-FS-");
    }
    let mut host = Recorder::default();
    let args = UnlockUefi {
        profile_ffu: &recorded.ffu,
        programmer: None,
        donor_ffu: None,
        re_unlock: false,
        volumes: VolumeAccess::Partitions,
    };
    let error = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::unlock_uefi(&mut hooks, &mut session, found.unwrap(), &disks, &args)
            .err()
            .unwrap()
    };
    assert_eq!(
        error.to_string(),
        "Failed to unlock the bootloader The storage of this phone is encrypted, so the changes for the unlock cannot be made. Turn off \"Device encryption\" in the settings of the phone, wait until the phone is done decrypting, and then unlock again. The phone was put back as it was."
    );
    assert_eq!(
        compact(&host)[7..],
        [
            "Create backup partition...",
            "Problem detected, rolling back...",
            "Rebooting phone...",
            "Rebooting phone to Flash mode...",
            "Flashing...",
        ]
    );
    assert!(host.log.contains(&"Phone is relocked".to_owned()));
    // The partition table is the one from before.
    assert_eq!(names(&gpt_of(&disk)), names(&original_gpt));
}

#[test]
fn an_unlock_ends_when_the_phone_does_not_come_back() {
    let Some(rig) = spec_b_rig() else {
        return;
    };
    let SpecBRig {
        recorded,
        original_gpt,
        disk,
        phone,
        disks,
        bus,
        mut session,
        found,
        mut store,
    } = rig;
    // The restart before the first custom flash is the last one.
    phone.restarts(&[Restart::Never]);
    let mut host = Recorder::default();
    let args = UnlockUefi {
        profile_ffu: &recorded.ffu,
        programmer: None,
        donor_ffu: None,
        re_unlock: false,
        volumes: VolumeAccess::Partitions,
    };
    let start = bus.now();
    let error = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::unlock_uefi(&mut hooks, &mut session, found.unwrap(), &disks, &args)
            .err()
            .unwrap()
    };
    let took = bus.now() - start;
    // The custom flash asks the user to restart the phone, and gives up
    // when it does not come back in the time for that.
    assert!(
        matches!(
            error,
            Error::Timeout {
                what: wpi_unlock::Wait::ManualResetReturn,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(took, Duration::from_secs(640));
    assert!(phone.sent("NOKXFS").is_empty());
    assert_eq!(names(&gpt_of(&disk)), names(&original_gpt));
}

/// The disks of [`PhoneDisks`], on a computer where this program may not
/// open raw disks.
struct NoRights<'a>(&'a PhoneDisks);

impl DiskOpener for NoRights<'_> {
    type Disk = StreamDisk<DiskCursor>;

    fn candidates(&self) -> io::Result<Vec<Candidate>> {
        self.0.candidates()
    }

    fn open(&self, candidate: &Candidate, access: Access) -> io::Result<Self::Disk> {
        self.0.open(candidate, access)
    }

    fn check_raw_access(&self) -> wpi_storage::Result<()> {
        Err(wpi_storage::Error::NoRawDiskAccess {
            reason: "access to the disks was denied".into(),
            hint: "run the program as administrator",
        })
    }
}

#[test]
fn a_spec_b_unlock_that_could_not_finish_does_not_start() {
    let Some(rig) = spec_b_rig() else {
        return;
    };
    let SpecBRig {
        recorded,
        original_gpt,
        disk,
        phone,
        disks,
        bus,
        mut session,
        found,
        ..
    } = rig;
    // No rights to the disk, and a repository without the FFU image that
    // the switch to mass storage mode borrows from.
    let mut store = MemoryStore::default();
    let mut host = Recorder::default();
    let args = UnlockUefi {
        profile_ffu: &recorded.ffu,
        programmer: None,
        donor_ffu: None,
        re_unlock: false,
        volumes: VolumeAccess::Partitions,
    };
    let error = {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        wpi_unlock::unlock_uefi(
            &mut hooks,
            &mut session,
            found.unwrap(),
            &NoRights(&disks),
            &args,
        )
        .err()
        .unwrap()
    };
    match &error {
        Error::Preflight(problems) => {
            assert_eq!(problems.len(), 2, "{problems:#?}");
            assert!(
                problems[0]
                    .problem
                    .contains("access to the disks was denied")
            );
            assert!(problems[1].problem.contains("no FFU file for this phone"));
        }
        other => panic!("unexpected error {other:?}"),
    }
    assert!(phone.sent("NOKXFS").is_empty());
    assert_eq!(names(&gpt_of(&disk)), names(&original_gpt));
    assert!(disks.opened.lock().unwrap().is_empty());
}
