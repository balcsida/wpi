//! The checks before the first write ([`wpi_unlock::preflight`] and the
//! checks inside the flows), and the second look for the disk of the phone
//! when the user asks for it.
//!
//! The disks are images in memory; the rights of the program are an answer
//! of the fake opener. Nothing here opens a disk of the machine.

mod common;

use std::cell::Cell;
use std::io::{self, Cursor};
use std::rc::Rc;
use std::time::Duration;

use wpi_core::sim::SimBus;
use wpi_core::sim_lumia::{LumiaProfile, SimLumia, commands};
use wpi_core::{Mode, Session};
use wpi_imagepatch::VolumeAccess;
use wpi_storage::{Access, Candidate, DiskOpener, StreamDisk};
use wpi_unlock::{Error, Event, Host, KnownFfu, MemoryStore, PreflightPlan, SwitchHooks};

#[derive(Default)]
struct Recorder {
    log: Vec<String>,
}

impl Host for Recorder {
    fn event(&mut self, event: Event<'_>) {
        if let Event::Log(line) = event {
            self.log.push(line.to_owned());
        }
    }
}

/// A disk with the partition table of a phone, which shows up once
/// `shown` is set, and an answer to the check of the rights.
struct Disks {
    shown: Rc<Cell<bool>>,
    rights: bool,
    opened: Cell<usize>,
}

impl Disks {
    fn new(shown: bool, rights: bool) -> Self {
        Disks {
            shown: Rc::new(Cell::new(shown)),
            rights,
            opened: Cell::new(0),
        }
    }
}

fn phone_disk() -> Vec<u8> {
    let mut image = common::disk_start(&[
        ("DPP", 0x40, 0x47),
        ("SBL1", 0x48, 0x4F),
        ("TZ", 0x50, 0x57),
        ("UEFI", 0x58, 0x5F),
        ("EFIESP", 0x60, 0x67),
        ("MainOS", 0x68, 0x6F),
        ("Data", 0x70, 0x77),
    ]);
    image.resize(0x400 * 0x200, 0);
    image
}

impl DiskOpener for Disks {
    type Disk = StreamDisk<Cursor<Vec<u8>>>;

    fn candidates(&self) -> io::Result<Vec<Candidate>> {
        Ok(if self.shown.get() {
            vec![Candidate::new("phone")]
        } else {
            Vec::new()
        })
    }

    fn open(&self, _candidate: &Candidate, access: Access) -> io::Result<Self::Disk> {
        if access == Access::ReadWrite {
            self.opened.set(self.opened.get() + 1);
        }
        Ok(StreamDisk::new(Cursor::new(phone_disk())))
    }

    fn check_raw_access(&self) -> wpi_storage::Result<()> {
        if self.rights {
            Ok(())
        } else {
            Err(wpi_storage::Error::NoRawDiskAccess {
                reason: "access to phone was denied".into(),
                hint: "run it as administrator",
            })
        }
    }
}

fn sim_rig(
    mode: Mode,
) -> (
    SimBus,
    Session<SimBus>,
    wpi_core::Phone<wpi_core::sim::SimLink>,
    wpi_core::sim_lumia::LumiaJournal,
) {
    let bus = SimBus::new();
    let lumia = SimLumia::new(LumiaProfile::legacy(), mode);
    let journal = lumia.journal();
    bus.plug("1", lumia);
    let mut session = Session::new(bus.clone());
    let phone = session.connect(Duration::from_secs(1)).unwrap().phone;
    (bus, session, phone, journal)
}

#[test]
fn a_disk_that_shows_up_after_the_user_asks_again_is_opened() {
    let (bus, mut session, phone, _) = sim_rig(Mode::MassStorage);
    let disks = Disks::new(false, true);
    let shown = Rc::clone(&disks.shown);
    let asked = Rc::new(Cell::new(0));
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let error = {
        let asked = Rc::clone(&asked);
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone()).with_disk_retry(
            move |error| {
                assert!(
                    matches!(error, Error::Core(wpi_core::Error::NoDisk { .. })),
                    "{error:?}"
                );
                asked.set(asked.get() + 1);
                // The user plugged the phone in again.
                shown.set(true);
                true
            },
        );
        wpi_unlock::fix_boot(
            &mut hooks,
            &mut session,
            phone,
            &disks,
            &VolumeAccess::Partitions,
        )
        .err()
        .unwrap()
    };
    assert_eq!(asked.get(), 1);
    // The disk was opened for writing; the patch then finds no MainOS
    // files on the empty volume.
    assert_eq!(disks.opened.get(), 1);
    assert!(
        !matches!(error, Error::Core(wpi_core::Error::NoDisk { .. })),
        "{error:?}"
    );
    assert!(
        host.log
            .contains(&"Looking for the disk of the phone again".to_owned()),
        "{:?}",
        host.log
    );
    assert_eq!(bus.now(), wpi_core::DISK_TIMEOUT);
}

#[test]
fn a_user_who_gives_up_ends_the_flow_as_before() {
    let (bus, mut session, phone, _) = sim_rig(Mode::MassStorage);
    let disks = Disks::new(false, true);
    let asked = Rc::new(Cell::new(0));
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let error = {
        let asked = Rc::clone(&asked);
        let mut hooks =
            SwitchHooks::with_bus(&mut host, &mut store, bus.clone()).with_disk_retry(move |_| {
                asked.set(asked.get() + 1);
                false
            });
        wpi_unlock::fix_boot(
            &mut hooks,
            &mut session,
            phone,
            &disks,
            &VolumeAccess::Partitions,
        )
        .err()
        .unwrap()
    };
    assert_eq!(asked.get(), 1);
    assert!(
        matches!(error, Error::Core(wpi_core::Error::NoDisk { .. })),
        "{error:?}"
    );
    assert_eq!(disks.opened.get(), 0);
    assert_eq!(bus.now(), wpi_core::DISK_TIMEOUT);
}

#[test]
fn without_rights_to_the_disk_nothing_goes_to_the_phone() {
    // Fix boot and root access switch to mass storage mode, which writes
    // to the phone: they do not start.
    for flow in 0..3 {
        let (_bus, mut session, phone, journal) = sim_rig(Mode::Flash);
        let disks = Disks::new(true, false);
        let mut host = Recorder::default();
        let mut store = MemoryStore::default();
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, _bus.clone());
        let volumes = VolumeAccess::Partitions;
        // What the session asked when it found the phone.
        let before = commands(&journal);
        let result = match flow {
            0 => wpi_unlock::fix_boot(&mut hooks, &mut session, phone, &disks, &volumes),
            1 => wpi_unlock::enable_root_access(&mut hooks, &mut session, phone, &disks, &volumes),
            _ => wpi_unlock::disable_root_access(&mut hooks, &mut session, phone, &disks, &volumes),
        };
        let error = result.err().unwrap();
        assert!(matches!(&error, Error::Preflight(problems) if problems.len() == 1));
        let text = error.to_string();
        assert!(text.contains("nothing was changed on the phone"), "{text}");
        assert!(text.contains("run it as administrator"), "{text}");
        assert_eq!(commands(&journal), before);
    }
}

#[test]
fn preflight_takes_files_that_are_there() {
    let dir = tempfile::tempdir().unwrap();
    let ffu = dir.path().join("phone.ffu");
    std::fs::write(&ffu, common::synthetic_ffu(&common::uefi_partition(), 4000)).unwrap();
    let platform = "Nokia.TEST.P0001.P1";

    // A given FFU of the phone serves as the reference: it is added to the
    // repository before the flow; and it is complete.
    let mut store = MemoryStore::default();
    let plan = PreflightPlan {
        platform_id: Some(platform),
        mass_storage: true,
        reference_ffu: true,
        profile_ffu: Some(&ffu),
        given_ffus: vec![&ffu],
        recovery_warning: true,
        ..PreflightPlan::default()
    };
    let found = wpi_unlock::preflight(&mut store, &Disks::new(true, true), &plan);
    assert!(found.is_clear(), "{found:?}");
    assert!(found.warnings.is_empty(), "{found:?}");

    // The same from the repository alone.
    let mut store = MemoryStore {
        ffus: vec![KnownFfu {
            platform_id: "Nokia.TEST.P0001".into(),
            firmware: None,
            os_version: None,
            path: ffu.clone(),
        }],
        ..MemoryStore::default()
    };
    let plan = PreflightPlan {
        given_ffus: Vec::new(),
        ..plan
    };
    let found = wpi_unlock::preflight(&mut store, &Disks::new(true, true), &plan);
    assert!(found.is_clear(), "{found:?}");
    assert!(found.warnings.is_empty(), "{found:?}");

    // An FFU of another phone neither serves as the reference nor brings
    // this phone back.
    let plan = PreflightPlan {
        platform_id: Some("Nokia.MSM8x26.P6018"),
        given_ffus: vec![&ffu],
        ..plan
    };
    let found = wpi_unlock::preflight(&mut MemoryStore::default(), &Disks::new(true, true), &plan);
    assert_eq!(found.problems.len(), 1, "{found:?}");
    assert!(
        found.problems[0]
            .problem
            .contains("no FFU file for this phone")
    );
    assert_eq!(found.warnings.len(), 1, "{found:?}");
    assert!(found.warnings[0].remedy.contains("stock FFU image"));
}
