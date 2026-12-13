//! The three steps of a mode switch that this crate supplies
//! ([`SwitchHooks`]), each inside a whole switch on a simulated phone: the
//! custom flash on the way to mass storage mode, the packets that end it, and
//! the Test Mode package for label mode.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::{CHUNK, FakeLumia, MASS_STORAGE_RESTART, Restart, Settings};
use wpi_core::sim::SimBus;
use wpi_core::sim_lumia::{LumiaProfile, SimLumia, commands};
use wpi_core::{Mode, Session};
use wpi_unlock::{
    Activity, Event, Host, KnownFfu, KnownTestModePackage, MemoryStore, ProfileStore, SwitchHooks,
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

/// The partitions of a phone whose boot loader this tool unlocked: the
/// partition table has `IS_UNLOCKED` and `BACKUP_BS_NV`, and `UEFI_BS_NV`
/// has room for the image of the switch.
const UNLOCKED_PARTITIONS: &[(&str, u64, u64)] = &[
    ("DPP", 0x1000, 0x4FFF),
    ("PLAT", 0x5000, 0x50FF),
    ("UEFI_BS_NV", 0x5100, 0x52FF),
    ("IS_UNLOCKED", 0x5300, 0x5307),
    ("BACKUP_BS_NV", 0x5400, 0x55FF),
    ("UEFI", 0x6000, 0x6FFF),
    ("Data", 0x100000, 0x03A3DFDE),
];

fn sha256(data: &[u8]) -> String {
    wpi_test_oracle::sha256(data)
}

#[test]
fn an_unlocked_phone_goes_to_mass_storage_through_the_custom_flash_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let ffu = dir.path().join("reference.ffu");
    std::fs::write(&ffu, common::synthetic_ffu(&common::uefi_partition(), 4000)).unwrap();

    let bus = SimBus::new();
    let phone = FakeLumia::new(Settings {
        gpt_answer: common::gpt_answer(&common::disk_start(UNLOCKED_PARTITIONS)),
        ..Settings::default()
    });
    // The restart before the flash comes back in flash mode; the one at the
    // end, which keeps the flashing status, in mass storage mode, as the
    // written image asks. The packet on the diagnostic channel then sends
    // the phone to the boot manager.
    phone.restarts(&[
        Restart::QUICK,
        Restart::Back {
            away: Duration::from_secs(1),
            app: 'M',
        },
        Restart::Back {
            away: Duration::from_secs(8),
            app: 'B',
        },
    ]);
    bus.plug("1", phone.clone());
    let mut session = Session::new(bus.clone());
    let found = session.connect(Duration::from_secs(1)).unwrap();

    let mut host = Recorder::default();
    let mut store = MemoryStore {
        ffus: vec![KnownFfu {
            platform_id: "Nokia.TEST".into(),
            firmware: None,
            os_version: None,
            path: ffu,
        }],
        ..MemoryStore::default()
    };
    let start = bus.now();
    {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        let mut options = hooks.options();
        let phone = wpi_core::switch_to(&mut session, found.phone, Mode::MassStorage, &mut options)
            .unwrap();
        assert_eq!(phone.mode(), Mode::MassStorage);
    }
    let to_mass_storage = bus.now() - start;

    // The image of the switch went out whole, in the NV partition.
    let image = wpi_core::switch::mass_storage_nv_image().unwrap();
    assert_eq!(image.len(), 2 * CHUNK);
    let sent: Vec<Vec<u8>> = phone
        .sent("NOKXFS")
        .into_iter()
        .map(|entry| entry.data)
        .collect();
    for chunk in image.chunks(CHUNK) {
        assert!(
            sent.iter()
                .any(|data| data.windows(CHUNK).any(|window| window == chunk)),
            "a chunk of the image ({}) was not written",
            sha256(chunk)
        );
    }
    // What the switch reads (through the boot manager, as the boot loader
    // is secure), then the older method: the restart first, the search for
    // a profile, the writing, and the crash at the end that keeps the
    // flashing status.
    let mut expected: Vec<&str> = vec![
        "NOKD", "NOKV", "NOKT", "NOKV", "NOKT", "NOKXFR", "NOKXFR", "NOKV", "NOKXCBP", "NOKD",
        "NOKD", "NOKV", "NOKXPHT", "NOKXPHC", "NOKXPHI", "NOKV", "NOKXCBF", "NOKD", "NOKD", "NOKV",
        "NOKT", "NOKR", "NOKD", "NOKXFFS", "NOKXFFE",
    ];
    expected.extend(["NOKXFS"; 17]);
    expected.push("NOKR");
    assert_eq!(phone.commands(), expected);
    // The user saw the message of the switch with its warning, and of the
    // custom flash only the search for a profile, after which the message
    // of the switch comes back; nothing about the writing itself.
    let warning = "When the screen of the phone is black for a while, it could be that the phone is already in Mass Storage Mode, but there is no drive-letter assigned. To resolve this issue, open Device Manager and manually assign a drive-letter to the MainOS partition of your phone, or open a command-prompt and type: diskpart automount enable.";
    let switching = "Rebooting phone to Mass Storage mode...";
    assert_eq!(
        host.statuses,
        [
            (Activity::SwitchingMode, Some(switching.to_owned()), None),
            (
                Activity::SwitchingMode,
                Some(switching.to_owned()),
                Some(warning.to_owned())
            ),
            (
                Activity::Scanning,
                Some("Scanning for flashing-profile".to_owned()),
                Some("Your phone may appear to be in a reboot-loop. This is expected behavior. Don't interfere this process.".to_owned())
            ),
            (
                Activity::SwitchingMode,
                Some(switching.to_owned()),
                Some(warning.to_owned())
            ),
        ]
    );
    assert!(host.progress.is_empty());
    // A profile was found and kept.
    assert_eq!(store.profiles.len(), 1);
    assert_eq!(to_mass_storage, Duration::from_millis(2400));

    // Out of mass storage mode with the packets on the diagnostic channel.
    let found = session.connect(Duration::from_secs(1)).unwrap();
    assert_eq!(found.phone.mode(), Mode::MassStorage);
    let mut host = Recorder::default();
    let start = bus.now();
    {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        let mut options = hooks.options();
        let phone =
            wpi_core::switch_to(&mut session, found.phone, Mode::Flash, &mut options).unwrap();
        assert_eq!(phone.mode(), Mode::Flash);
    }
    assert_eq!(bus.now() - start, Duration::from_secs(8));
    let packets: Vec<Vec<u8>> = phone
        .journal()
        .into_iter()
        .filter(|entry| entry.data.len() < 9 && entry.data.first() != Some(&b'N'))
        .map(|entry| entry.data)
        .collect();
    // The newer phone left after the first packet; the second found it gone.
    assert_eq!(packets, [MASS_STORAGE_RESTART.to_vec()]);
    assert_eq!(
        host.statuses
            .iter()
            .map(|(_, message, _)| message.clone().unwrap_or_default())
            .collect::<Vec<_>>()
            .first()
            .map(String::as_str),
        Some("Rebooting phone to Flash mode...")
    );
}

#[test]
fn the_custom_flash_of_the_switch_fails_without_a_reference_ffu() {
    let bus = SimBus::new();
    let phone = FakeLumia::new(Settings {
        gpt_answer: common::gpt_answer(&common::disk_start(UNLOCKED_PARTITIONS)),
        ..Settings::default()
    });
    bus.plug("1", phone.clone());
    let mut session = Session::new(bus.clone());
    let found = session.connect(Duration::from_secs(1)).unwrap();
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let mut options = hooks.options();
    let error = wpi_core::switch_to(&mut session, found.phone, Mode::MassStorage, &mut options)
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("no valid profile FFU"),
        "{error}"
    );
    // Nothing was written.
    assert!(phone.sent("NOKXFS").is_empty());
}

/// A rig with a simulated Lumia that loads label mode over USB.
fn label_rig() -> (
    SimBus,
    Session<SimBus>,
    wpi_core::Phone<wpi_core::sim::SimLink>,
) {
    let bus = SimBus::new();
    let lumia = SimLumia::new(
        LumiaProfile {
            mmos_over_usb: true,
            ..LumiaProfile::default()
        },
        Mode::Flash,
    );
    bus.plug("1", lumia);
    let mut session = Session::new(bus.clone());
    let phone = session.connect(Duration::from_secs(1)).unwrap().phone;
    (bus, session, phone)
}

fn package() -> PathBuf {
    // Any file serves as the package; this one is small and always there.
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")
}

#[test]
fn label_mode_takes_the_test_mode_package_of_the_repository() {
    let (bus, mut session, phone) = label_rig();
    let mut host = Recorder::default();
    let mut store = MemoryStore {
        test_mode_packages: vec![KnownTestModePackage {
            firmware: Some("01078.00053.16236.35020".into()),
            path: package(),
        }],
        ..MemoryStore::default()
    };
    {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone())
            .with_test_mode_package_choice(|_, _| panic!("the repository has it"));
        let mut options = hooks.options();
        let phone = wpi_core::switch_to(&mut session, phone, Mode::Label, &mut options).unwrap();
        assert_eq!(phone.mode(), Mode::Label);
    }
    assert_eq!(
        host.log,
        [format!("Test Mode package: {}", package().display())]
    );
    // The package was sent in parts, which the host heard of.
    assert!(!host.progress.is_empty());
    let (done, total) = *host.progress.last().unwrap();
    assert_eq!(done, total);
    assert_eq!(store.test_mode_packages.len(), 1);
}

#[test]
fn label_mode_asks_for_the_package_and_remembers_it() {
    let (bus, mut session, phone) = label_rig();
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut asked = Vec::new();
    {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone())
            .with_test_mode_package_choice(|phone_type, firmware| {
                asked.push((phone_type.to_owned(), firmware.to_owned()));
                Some(package())
            });
        let mut options = hooks.options();
        let phone = wpi_core::switch_to(&mut session, phone, Mode::Label, &mut options).unwrap();
        assert_eq!(phone.mode(), Mode::Label);
    }
    assert_eq!(
        asked,
        [("RM-1085".to_owned(), "01078.00053.16236.35020".to_owned())]
    );
    assert_eq!(
        store.test_mode_packages,
        [KnownTestModePackage {
            firmware: Some("01078.00053.16236.35020".into()),
            path: package(),
        }]
    );
    assert_eq!(
        store.test_mode_package(Some("01078.00053.16236.35020")),
        Some(package())
    );
}

#[test]
fn label_mode_without_a_package_ends_the_switch() {
    let (bus, mut session, phone) = label_rig();
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    // Nobody to ask: the switch ends as it does when the user cancels the
    // dialog of the original.
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
    let mut options = hooks.options();
    let error = wpi_core::switch_to(&mut session, phone, Mode::Label, &mut options)
        .err()
        .unwrap();
    assert!(
        matches!(error, wpi_core::Error::NoTestModePackage),
        "{error:?}"
    );
    drop(hooks);

    let (bus, mut session, phone) = label_rig();
    let mut host = Recorder::default();
    let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone())
        .with_test_mode_package_choice(|_, _| None);
    let mut options = hooks.options();
    let error = wpi_core::switch_to(&mut session, phone, Mode::Label, &mut options)
        .err()
        .unwrap();
    assert!(
        matches!(error, wpi_core::Error::NoTestModePackage),
        "{error:?}"
    );
    drop(hooks);
    assert!(store.test_mode_packages.is_empty());
    // The phone was brought back to flash mode before.
    assert_eq!(session.last_mode(), Some(Mode::Flash));
}

#[test]
fn a_simulated_lumia_leaves_mass_storage_mode_through_the_hooks() {
    let bus = SimBus::new();
    let lumia = SimLumia::new(LumiaProfile::legacy(), Mode::MassStorage);
    let journal = lumia.journal();
    bus.plug("1", lumia);
    let mut session = Session::new(bus.clone());
    let phone = session.connect(Duration::from_secs(1)).unwrap().phone;
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let start = bus.now();
    {
        let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus.clone());
        let mut options = hooks.options();
        let phone =
            wpi_core::switch_to(&mut session, phone, Mode::BootManager, &mut options).unwrap();
        assert_eq!(phone.mode(), Mode::BootManager);
    }
    assert_eq!(
        commands(&journal),
        [
            "MS:0700000008000000",
            "MS:7E0A0000B6B57E",
            "BM:NOKV",
            "BM:NOKD"
        ]
    );
    assert_eq!(bus.now() - start, Duration::from_secs(8));
}
