//! The whole backup on a simulated phone and a disk in memory.

mod common;

use std::cell::Cell;
use std::io::{self, Cursor};
use std::time::Duration;

use common::*;
use wpi_backup::{Error, FileTargets, Job, SUCCESS_MESSAGE, backup_phone};
use wpi_core::sim::SimBus;
use wpi_core::sim_lumia::{LumiaProfile, SimLumia};
use wpi_core::{Lumia, Mode, SwitchOptions};
use wpi_storage::{Access, Candidate, DiskOpener, StreamDisk};

const PHONE: &[(&str, u64)] = &[
    ("DPP", 0x10),
    ("SBL1", 0x10),
    ("TZ", 0x10),
    ("UEFI", 0x10),
    ("EFIESP", 0x90),
    ("MainOS", 0x100),
    ("Data", 0x30),
];

/// The disks of this computer: the phone shows up from the look with the
/// number `from` on.
struct Disks {
    image: Vec<u8>,
    from: usize,
    looks: Cell<usize>,
    opened_for_writing: Cell<bool>,
}

impl DiskOpener for Disks {
    type Disk = StreamDisk<Cursor<Vec<u8>>>;

    fn candidates(&self) -> io::Result<Vec<Candidate>> {
        self.looks.set(self.looks.get() + 1);
        Ok(if self.looks.get() >= self.from {
            vec![Candidate::new("phone0")]
        } else {
            Vec::new()
        })
    }

    fn open(&self, _: &Candidate, access: Access) -> io::Result<Self::Disk> {
        if access != Access::Read {
            self.opened_for_writing.set(true);
        }
        Ok(StreamDisk::new(Cursor::new(self.image.clone())))
    }
}

fn sim_phone(profile: LumiaProfile, mode: Mode) -> (Lumia<SimBus>, SimBus) {
    let bus = SimBus::new();
    bus.plug("port-1", SimLumia::new(profile, mode));
    (Lumia::new(bus.clone()), bus)
}

#[test]
fn a_phone_in_flash_mode_is_backed_up_in_mass_storage_mode() {
    let (image, gpt) = disk(PHONE);
    let disks = Disks {
        image: image.clone(),
        from: 3,
        looks: Cell::new(0),
        opened_for_writing: Cell::new(false),
    };
    let (mut lumia, bus) = sim_phone(LumiaProfile::legacy(), Mode::Flash);
    let folder = tempfile::tempdir().unwrap();
    let job = Job::Files(FileTargets {
        main_os: Some(folder.path().join("mainos.bin")),
        ..FileTargets::default()
    });

    let mut steps = Vec::new();
    let mut say = |step: &str| steps.push(step.to_owned());
    let mut options = SwitchOptions {
        progress: Some(&mut say),
        ..SwitchOptions::default()
    };
    let mut heard = Heard::default();
    let report = backup_phone(
        &mut lumia,
        &disks,
        &job,
        &mut options,
        wpi_core::DISK_TIMEOUT,
        &mut heard.handler(),
    )
    .unwrap();

    assert_eq!(steps, ["Rebooting phone to Mass Storage mode..."]);
    assert_eq!(report.disk.to_string_lossy(), "phone0");
    assert_eq!(report.phone_mode, Mode::MassStorage);
    assert_eq!(report.report.message, SUCCESS_MESSAGE);
    assert_eq!(lumia.mode(), Some(Mode::MassStorage));
    assert_eq!(
        std::fs::read(folder.path().join("mainos.bin")).unwrap(),
        partition_bytes(&image, &gpt, "MainOS")
    );
    assert_eq!(heard.messages[2], "Create backup of partition MainOS (1/1)");
    assert!(disks.looks.get() >= 3);
    assert!(!disks.opened_for_writing.get());
    assert!(bus.now() > Duration::ZERO);
}

#[test]
fn a_phone_already_in_mass_storage_mode_is_not_switched() {
    let (image, _) = disk(PHONE);
    let disks = Disks {
        image,
        from: 1,
        looks: Cell::new(0),
        opened_for_writing: Cell::new(false),
    };
    let (mut lumia, _) = sim_phone(LumiaProfile::default(), Mode::MassStorage);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("backup.zip");
    let report = backup_phone(
        &mut lumia,
        &disks,
        &Job::Archive(path.clone()),
        &mut SwitchOptions::default(),
        wpi_core::DISK_TIMEOUT,
        &mut Heard::default().handler(),
    )
    .unwrap();
    assert_eq!(report.report.files, std::slice::from_ref(&path));
    let names: Vec<String> = unzip(&path).into_iter().map(|(name, _)| name).collect();
    assert_eq!(
        names,
        ["Partitions.xml", "EFIESP.bin", "MainOS.bin", "Data.bin"]
    );
}

#[test]
fn a_locked_phone_and_a_missing_disk_end_the_backup_without_a_file() {
    let (image, _) = disk(PHONE);
    let folder = tempfile::tempdir().unwrap();
    let job = Job::ProvisioningArchive(folder.path().join("p.zip"));

    // A modern phone with a locked boot loader has no way into Mass
    // Storage mode.
    let disks = Disks {
        image: image.clone(),
        from: 1,
        looks: Cell::new(0),
        opened_for_writing: Cell::new(false),
    };
    let (mut lumia, _) = sim_phone(LumiaProfile::default(), Mode::Flash);
    let error = backup_phone(
        &mut lumia,
        &disks,
        &job,
        &mut SwitchOptions::default(),
        wpi_core::DISK_TIMEOUT,
        &mut Heard::default().handler(),
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::Phone(wpi_core::Error::NotUnlocked)),
        "{error}"
    );
    assert_eq!(disks.looks.get(), 0);

    // The disk does not show up.
    let disks = Disks {
        image,
        from: usize::MAX,
        looks: Cell::new(0),
        opened_for_writing: Cell::new(false),
    };
    let (mut lumia, bus) = sim_phone(LumiaProfile::default(), Mode::MassStorage);
    let error = backup_phone(
        &mut lumia,
        &disks,
        &job,
        &mut SwitchOptions::default(),
        Duration::from_secs(10),
        &mut Heard::default().handler(),
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::Phone(wpi_core::Error::NoDisk { .. })),
        "{error}"
    );
    assert!(bus.now() >= Duration::from_secs(10));
    assert!(files_in(folder.path()).is_empty());
}
