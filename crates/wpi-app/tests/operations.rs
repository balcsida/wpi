//! The operations of the unlock, Root Access, the backups, the custom
//! flashes and the repository, run by the engine against phones on a
//! simulated bus and disks in memory: what goes well, what the libraries
//! refuse, a phone that leaves half-way, and a backup that is cancelled.
//!
//! Nothing here opens a disk or the settings of the computer: the disks are
//! [`MemoryDisks`] and the settings live in memory or in a temporary folder.

mod common;

#[path = "../../wpi-unlock/tests/common/mod.rs"]
#[allow(dead_code, clippy::all)]
mod fake;

use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use wpi_app::demo::{self, DemoConfig, DemoLumia, DemoMode};
use wpi_app::model::{
    DiskRetry, Disks, Engine, Environment, Event, ImagePlan, MemoryDisks, Outcome, PartitionPlan,
    PowerAction, RelockPlan, RepoChange, Request, Settings, Sink, Target, UnlockPlan,
};
use wpi_backup::{FileTargets, Job};
use wpi_core::sim::{EndlessWait, Presence, Reaction, SimBus, Stage, StagedPhone};
use wpi_core::{Bus, Mode};
use wpi_repo::{Config, FfuEntry};
use wpi_storage::{Access, Candidate, DiskOpener, StreamDisk};

type Events = Arc<Mutex<Vec<Event>>>;

fn bus() -> SimBus {
    let bus = SimBus::new();
    bus.on_endless_wait(EndlessWait::GiveUp);
    bus
}

/// Whether the simulated phone shows its disk: it is in mass storage mode.
fn in_mass_storage(bus: &SimBus) -> impl Fn() -> bool + Send + Sync + 'static {
    let bus = bus.clone();
    move || {
        bus.clone()
            .devices()
            .is_ok_and(|devices| devices.iter().any(|device| device.product_id == 0x9006))
    }
}

/// The disks and settings of the demo, on a bus of the tests.
fn environment(bus: &SimBus, config: Config) -> (Environment, MemoryDisks) {
    let disks = MemoryDisks::new(demo::disk_image(), in_mass_storage(bus));
    let environment =
        Environment::simulated(bus, Disks::new(disks.clone()), Settings::in_memory(config));
    (environment, disks)
}

/// An engine that records what it says, and calls `also` with every event
/// first, from inside the operation.
fn engine_with(
    bus: &SimBus,
    environment: Environment,
    also: impl Fn(&Event) + Send + Sync + 'static,
) -> (Engine<SimBus>, Events) {
    let events: Events = Arc::default();
    let record = Arc::clone(&events);
    let sink: Sink = Arc::new(move |event| {
        also(&event);
        record.lock().unwrap().push(event);
    });
    let mut engine = Engine::with_environment(bus.clone(), sink, environment);
    engine.poll();
    (engine, events)
}

fn start_engine(bus: &SimBus, environment: Environment) -> (Engine<SimBus>, Events) {
    engine_with(bus, environment, |_| {})
}

fn demo_phone(start: DemoMode, unlocked: bool) -> DemoLumia {
    DemoLumia::new(DemoConfig {
        start,
        unlocked,
        ..DemoConfig::default()
    })
}

fn take(events: &Events) -> Vec<Event> {
    std::mem::take(&mut *events.lock().unwrap())
}

fn finished(events: &[Event]) -> &Outcome {
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            Event::Finished(outcome) => Some(outcome),
            _ => None,
        })
        .expect("the operation ended")
}

fn connected_mode(engine: &Engine<SimBus>) -> Option<Mode> {
    engine.connected().map(|(_, mode)| *mode)
}

/// Unplugs the phone in socket `1` the first time `when` holds.
fn unplug_when(
    bus: &SimBus,
    when: impl Fn(&Event) -> bool + Send + Sync + 'static,
) -> impl Fn(&Event) + Send + Sync + 'static {
    let bus = bus.clone();
    let done = Mutex::new(false);
    move |event| {
        let mut done = done.lock().unwrap();
        if !*done && when(event) {
            *done = true;
            bus.unplug("1");
        }
    }
}

// ---------------------------------------------------------------------------
// Manual mode
// ---------------------------------------------------------------------------

#[test]
fn mass_storage_mode_is_left_through_the_diagnostic_channel() {
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::MassStorage, true));
    let (environment, _) = environment(&bus, Config::default());
    let (mut engine, log) = start_engine(&bus, environment);
    assert_eq!(connected_mode(&engine), Some(Mode::MassStorage));
    take(&log);

    engine.handle(Request::Switch(Target::Mode(Mode::Normal)));
    let events = take(&log);
    let outcome = finished(&events);
    assert!(outcome.success, "{outcome:?}");
    assert_eq!(connected_mode(&engine), Some(Mode::Normal));
}

#[test]
fn a_phone_in_mass_storage_mode_is_switched_off() {
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::MassStorage, true));
    let (environment, _) = environment(&bus, Config::default());
    let (mut engine, log) = start_engine(&bus, environment);
    take(&log);

    engine.handle(Request::Switch(Target::Power(PowerAction::Off)));
    let events = take(&log);
    assert!(finished(&events).success, "{:?}", finished(&events));
    engine.poll();
    assert_eq!(connected_mode(&engine), None);
}

/// Windows on a Lumia 730 that has just started: it has no product code the
/// first `without` times it is asked for it. A restart command that comes
/// before that makes it silent for good; a later one is carried out 100
/// seconds later.
fn starting_phone(without: usize) -> StagedPhone {
    let normal = Presence::new(0x0421, 0x0661);
    let mut asked = 0;
    let mut deaf = false;
    let windows = Stage::new(normal.clone(), move |data| {
        let request = String::from_utf8_lossy(data);
        if request.contains("SetDeviceMode") {
            if asked > without {
                return Reaction::silence().and_become(1);
            }
            deaf = true;
        }
        if deaf {
            return Reaction::silence();
        }
        let mut code = "";
        if request.contains("ReadProductCode") {
            asked += 1;
            if asked > without {
                code = "059X2P1";
            }
        }
        let answer = format!(r#"{{"jsonrpc":"2.0","id":0,"result":{{"ProductCode":"{code}"}}}}"#);
        Reaction::answer(answer.into_bytes())
    });
    StagedPhone::new(vec![
        windows,
        Stage::silent(normal).moving_on(Duration::from_secs(100), 2),
        Stage::silent(Presence::new(0x0421, 0x066E)),
    ])
}

#[test]
fn a_restart_may_take_windows_a_while() {
    let bus = bus();
    bus.plug("1", starting_phone(0));
    let (environment, _) = environment(&bus, Config::default());
    let (mut engine, log) = start_engine(&bus, environment);
    take(&log);

    engine.handle(Request::Switch(Target::Power(PowerAction::Restart)));
    let events = take(&log);
    assert!(finished(&events).success, "{:?}", finished(&events));
}

#[test]
fn a_restart_waits_until_windows_has_started() {
    for action in [PowerAction::Restart, PowerAction::Off] {
        let bus = bus();
        bus.plug("1", starting_phone(3));
        let (environment, _) = environment(&bus, Config::default());
        // This reads the info, which asks for the product code once.
        let (mut engine, log) = start_engine(&bus, environment);
        take(&log);

        engine.handle(Request::Switch(Target::Power(action)));
        let events = take(&log);
        assert!(finished(&events).success, "{:?}", finished(&events));
        assert!(
            events.contains(&Event::Step(
                "Waiting for Windows on the phone to finish starting...".to_owned()
            )),
            "{events:#?}"
        );
    }
}

#[test]
fn a_silent_phone_is_not_told_to_restart() {
    for action in [PowerAction::Restart, PowerAction::Off] {
        let bus = bus();
        let phone = StagedPhone::new(vec![Stage::silent(Presence::new(0x0421, 0x0661))]);
        let journal = phone.journal();
        bus.plug("1", phone);
        let (environment, _) = environment(&bus, Config::default());
        let (mut engine, log) = start_engine(&bus, environment);
        take(&log);

        engine.handle(Request::Switch(Target::Power(action)));
        let events = take(&log);
        let outcome = finished(&events);
        assert!(!outcome.success);
        assert_eq!(
            outcome.detail.as_deref(),
            Some("no answer from the phone: the phone did not answer in time")
        );
        let journal = journal.lock().unwrap();
        assert!(
            !journal
                .iter()
                .any(|(_, data)| String::from_utf8_lossy(data).contains("SetDeviceMode"))
        );
    }
}

#[test]
fn a_mode_that_the_phone_refuses_is_reported() {
    // A phone with its boot loader security on does not go to mass storage
    // mode; the library says so and the phone is found again.
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::Normal, false));
    let (environment, _) = environment(&bus, Config::default());
    let (mut engine, log) = start_engine(&bus, environment);
    take(&log);
    engine.handle(Request::Switch(Target::Mode(Mode::MassStorage)));
    let events = take(&log);
    let outcome = finished(&events);
    assert!(!outcome.success);
    assert!(outcome.detail.is_some());
    engine.poll();
    assert!(connected_mode(&engine).is_some());
}

// ---------------------------------------------------------------------------
// Unlock and restore of the boot loader
// ---------------------------------------------------------------------------

fn repository_with(ffu: &Path, platform: &str) -> Config {
    Config {
        ffu_repository: vec![FfuEntry {
            platform_id: Some(platform.to_owned()),
            firmware_version: None,
            os_version: Some("8.10.14234.375".to_owned()),
            path: Some(ffu.display().to_string()),
        }],
        ..Config::default()
    }
}

#[test]
fn the_unlock_facts_are_read_with_the_files_of_the_repository() {
    let folder = tempfile::tempdir().unwrap();
    let ffu = common::ffu_file(folder.path(), 2);
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::Normal, false));
    let (environment, _) = environment(&bus, repository_with(&ffu, "Nokia.MSM8226.P6036"));
    let (mut engine, log) = start_engine(&bus, environment);
    take(&log);

    engine.handle(Request::ReadUnlockFacts);
    let events = take(&log);
    assert!(finished(&events).success, "{:?}", finished(&events));
    let facts = events
        .iter()
        .find_map(|event| match event {
            Event::UnlockFacts(facts) => Some(facts),
            _ => None,
        })
        .expect("the facts were sent");
    assert_eq!(facts.mode, Mode::Flash);
    assert!(facts.spec_b);
    assert_eq!(facts.platform_id.as_deref(), Some(demo::DEMO_PLATFORM));
    assert_eq!(facts.root_key_hash.as_ref().map(String::len), Some(64));
    assert_eq!(facts.profile_ffu.as_deref(), Some(ffu.as_path()));
    // The phone was switched to flash mode and stays there.
    assert_eq!(connected_mode(&engine), Some(Mode::Flash));
}

#[test]
fn a_phone_that_leaves_while_it_is_read_ends_the_reading() {
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::Normal, false));
    let (environment, _) = environment(&bus, Config::default());
    let unplug = unplug_when(&bus, |event| matches!(event, Event::Step(_)));
    let (mut engine, log) = engine_with(&bus, environment, unplug);
    take(&log);
    engine.handle(Request::ReadUnlockFacts);
    let events = take(&log);
    assert!(!finished(&events).success);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::UnlockFacts(_)))
    );
    engine.poll();
    assert_eq!(connected_mode(&engine), None);
}

fn unlock_plan(profile: PathBuf) -> UnlockPlan {
    UnlockPlan {
        spec_b: true,
        profile_ffu: profile,
        donor_ffu: None,
        programmer: None,
        loaders: None,
        sbl3: None,
        re_unlock: false,
        mounted: None,
    }
}

#[test]
fn an_unlock_with_an_ffu_that_cannot_be_read_is_refused_by_the_library() {
    let folder = tempfile::tempdir().unwrap();
    let junk = folder.path().join("junk.ffu");
    std::fs::write(&junk, b"not an image").unwrap();
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::Flash, false));
    let (environment, disks) = environment(&bus, Config::default());
    let disk_before = disks.image();
    let (mut engine, log) = start_engine(&bus, environment);
    take(&log);

    engine.handle(Request::UnlockBootloader(unlock_plan(junk)));
    let events = take(&log);
    let outcome = finished(&events);
    assert!(!outcome.success);
    assert!(outcome.detail.is_some() || !outcome.message.is_empty());
    assert_eq!(disks.image(), disk_before, "the disk was not touched");
    engine.poll();
    assert!(
        connected_mode(&engine).is_some(),
        "the phone is still there"
    );

    engine.handle(Request::RestoreBootloader(RelockPlan {
        spec_b: true,
        profile_ffu: folder.path().join("missing.ffu"),
        loaders: None,
        mounted: None,
    }));
    let events = take(&log);
    assert!(!finished(&events).success);
}

#[test]
fn an_unlock_is_checked_before_the_phone_is_touched() {
    let folder = tempfile::tempdir().unwrap();
    let junk = folder.path().join("junk.ffu");
    std::fs::write(&junk, b"not an image").unwrap();
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::Flash, false));
    let (environment, disks) = environment(&bus, Config::default());
    let settings = Arc::clone(&environment.settings);
    let disk_before = disks.image();
    let (mut engine, log) = start_engine(&bus, environment);
    take(&log);

    engine.handle(Request::UnlockBootloader(unlock_plan(junk.clone())));
    let events = take(&log);
    // The file the user chose goes to the repository first, as in the
    // original; this one cannot.
    assert!(
        events.iter().any(|event| matches!(
            event,
            Event::Log(_, line) if line.contains("junk.ffu\" was not added")
        )),
        "{events:?}"
    );
    assert!(settings.config().ffu_repository.is_empty());
    let outcome = finished(&events);
    assert!(!outcome.success);
    assert_eq!(outcome.message, "Nothing was changed on the phone");
    let detail = outcome.detail.as_deref().unwrap_or("");
    assert!(detail.contains("cannot be read"), "{detail}");
    // No step of the flow ran.
    assert!(
        !events.iter().any(|event| matches!(event, Event::Step(_))),
        "{events:?}"
    );
    assert_eq!(disks.image(), disk_before);
    assert_eq!(connected_mode(&engine), Some(Mode::Flash));
}

#[test]
fn a_phone_that_leaves_during_an_unlock_ends_it() {
    let folder = tempfile::tempdir().unwrap();
    let ffu = common::ffu_file(folder.path(), 2);
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::Normal, false));
    let (environment, _) = environment(&bus, Config::default());
    let unplug = unplug_when(&bus, |event| matches!(event, Event::Step(_)));
    let (mut engine, log) = engine_with(&bus, environment, unplug);
    take(&log);
    engine.handle(Request::UnlockBootloader(unlock_plan(ffu)));
    let events = take(&log);
    assert!(!finished(&events).success);
    engine.poll();
    assert_eq!(connected_mode(&engine), None);
    // The engine goes on: a phone that is plugged in again is found.
    bus.plug("2", demo_phone(DemoMode::Normal, false));
    engine.poll();
    assert_eq!(connected_mode(&engine), Some(Mode::Normal));
}

// ---------------------------------------------------------------------------
// Root Access
// ---------------------------------------------------------------------------

#[test]
fn root_access_on_a_disk_without_its_files_is_refused_by_the_library() {
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::MassStorage, true));
    let (environment, disks) = environment(&bus, Config::default());
    let disk_before = disks.image();
    let (mut engine, log) = start_engine(&bus, environment);
    take(&log);

    for enable in [true, false] {
        engine.handle(Request::RootAccess {
            enable,
            mounted: None,
        });
        let events = take(&log);
        let outcome = finished(&events);
        assert!(!outcome.success, "{outcome:?}");
        assert!(
            outcome.detail.is_some(),
            "the error of the library is shown"
        );
    }
    assert_eq!(disks.image(), disk_before, "nothing was written");
    assert_eq!(connected_mode(&engine), Some(Mode::MassStorage));
}

/// A computer that does not let the program open its disks.
struct Refused;

impl DiskOpener for Refused {
    type Disk = StreamDisk<Cursor<Vec<u8>>>;

    fn candidates(&self) -> io::Result<Vec<Candidate>> {
        Ok(vec![Candidate {
            usb: Some(true),
            vendor: Some("Qualcomm".to_owned()),
            model: Some("MMC Storage".to_owned()),
            ..Candidate::new("Refused disk")
        }])
    }

    fn open(&self, _candidate: &Candidate, _access: Access) -> io::Result<Self::Disk> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

#[test]
fn a_disk_that_may_not_be_opened_is_reported_with_the_hint() {
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::MassStorage, true));
    let environment = Environment::simulated(
        &bus,
        Disks::new(Refused),
        Settings::in_memory(Config::default()),
    );
    let (mut engine, log) = start_engine(&bus, environment);
    take(&log);
    engine.handle(Request::RootAccess {
        enable: true,
        mounted: None,
    });
    let events = take(&log);
    let outcome = finished(&events);
    assert!(!outcome.success);
    let said = format!(
        "{} {}",
        outcome.message,
        outcome.detail.as_deref().unwrap_or("")
    );
    assert!(said.contains(wpi_storage::access_hint()), "{said}");
}

#[test]
fn a_disk_that_may_not_be_opened_is_looked_for_again() {
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::MassStorage, true));
    let environment = Environment::simulated(
        &bus,
        Disks::new(Refused),
        Settings::in_memory(Config::default()),
    )
    .with_disk_retry(DiskRetry {
        tries: 2,
        wait: std::time::Duration::ZERO,
    });
    let (mut engine, log) = start_engine(&bus, environment);
    take(&log);
    engine.handle(Request::RootAccess {
        enable: true,
        mounted: None,
    });
    let events = take(&log);
    let asked = events
        .iter()
        .filter(|event| {
            matches!(event, Event::ManualReset(text) if text.contains("could not be opened"))
        })
        .count();
    assert_eq!(asked, 2, "{events:?}");
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Cancellable))
    );
    assert!(!finished(&events).success);
}

#[test]
fn a_phone_that_leaves_during_root_access_ends_it() {
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::Normal, true));
    let (environment, _) = environment(&bus, Config::default());
    let unplug = unplug_when(&bus, |event| matches!(event, Event::Step(_)));
    let (mut engine, log) = engine_with(&bus, environment, unplug);
    take(&log);
    engine.handle(Request::RootAccess {
        enable: true,
        mounted: None,
    });
    let events = take(&log);
    assert!(!finished(&events).success);
    engine.poll();
    assert_eq!(connected_mode(&engine), None);
}

#[test]
fn images_that_are_not_partitions_are_refused_and_left_alone() {
    let folder = tempfile::tempdir().unwrap();
    let efiesp = folder.path().join("EFIESP.bin");
    let main_os = folder.path().join("MainOS.bin");
    std::fs::write(&efiesp, vec![0u8; 0x10000]).unwrap();
    std::fs::write(&main_os, vec![0u8; 0x10000]).unwrap();
    let bus = bus();
    let (mut engine, log) = start_engine(&bus, Environment::default());
    engine.handle(Request::RootAccessOnImages(ImagePlan {
        root_access: true,
        efiesp: efiesp.clone(),
        main_os: Some(main_os.clone()),
        donor_ffu: None,
    }));
    let events = take(&log);
    let outcome = finished(&events);
    assert!(!outcome.success);
    assert!(outcome.detail.is_some());
    assert_eq!(std::fs::read(&efiesp).unwrap(), vec![0u8; 0x10000]);
    assert_eq!(std::fs::read(&main_os).unwrap(), vec![0u8; 0x10000]);
}

// ---------------------------------------------------------------------------
// Backups
// ---------------------------------------------------------------------------

#[test]
fn a_backup_of_a_partition_is_written_in_mass_storage_mode() {
    let folder = tempfile::tempdir().unwrap();
    let target = folder.path().join("EFIESP.bin");
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::Normal, true));
    let (environment, _) = environment(&bus, Config::default());
    let (mut engine, log) = start_engine(&bus, environment);
    take(&log);

    engine.handle(Request::Backup(Job::Files(FileTargets {
        efiesp: Some(target.clone()),
        ..FileTargets::default()
    })));
    let events = take(&log);
    let outcome = finished(&events);
    assert!(outcome.success, "{outcome:?}");
    assert_eq!(outcome.message, wpi_backup::SUCCESS_MESSAGE);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Cancellable))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Progress { .. }))
    );
    // EFIESP of the demo disk: 0x2000 sectors.
    assert_eq!(std::fs::metadata(&target).unwrap().len(), 0x2000 * 0x200);
    assert_eq!(connected_mode(&engine), Some(Mode::MassStorage));
}

/// The operations that use the disk of a phone, on the phone in socket `1`
/// in `mode` with another one in `other` mode next to it: how each ended,
/// and in which mode the phone is then.
fn with_another_phone(mode: DemoMode, other: DemoMode) -> Vec<(Outcome, Option<Mode>)> {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("EFIESP.bin");
    [
        Request::Switch(Target::Mode(Mode::MassStorage)),
        Request::Backup(Job::Files(FileTargets {
            efiesp: Some(file.clone()),
            ..FileTargets::default()
        })),
        Request::RootAccess {
            enable: true,
            mounted: None,
        },
    ]
    .into_iter()
    .map(|request| {
        let bus = bus();
        bus.plug("1", demo_phone(mode, true));
        bus.plug("2", demo_phone(other, true));
        let (environment, disks) = environment(&bus, Config::default());
        let before = disks.image();
        let (mut engine, log) = start_engine(&bus, environment);
        engine.handle(Request::Use("1".to_owned()));
        engine.handle(request);
        assert_eq!(disks.image(), before);
        let outcome = finished(&take(&log)).clone();
        assert_eq!(
            file.exists(),
            outcome.message == wpi_backup::SUCCESS_MESSAGE
        );
        let _ = std::fs::remove_file(&file);
        (outcome, connected_mode(&engine))
    })
    .collect()
}

#[test]
fn no_phone_becomes_a_disk_while_another_one_is_a_disk() {
    for (outcome, mode) in with_another_phone(DemoMode::Normal, DemoMode::MassStorage) {
        let detail = outcome.detail.as_deref().unwrap_or_default();
        assert!(!outcome.success, "{outcome:?}");
        assert!(detail.contains("cannot be told apart"), "{outcome:?}");
        assert!(detail.contains("unplug the other phone"), "{outcome:?}");
        assert_eq!(mode, Some(Mode::Normal), "the phone was left alone");
    }
}

#[test]
fn no_disk_is_used_while_two_phones_are_disks() {
    // The first one asks for the mode that the phone is in already.
    for (outcome, _) in &with_another_phone(DemoMode::MassStorage, DemoMode::MassStorage)[1..] {
        let detail = outcome.detail.as_deref().unwrap_or_default();
        assert!(!outcome.success, "{outcome:?}");
        assert!(detail.contains("cannot be told apart"), "{outcome:?}");
    }
}

#[test]
fn a_second_phone_that_is_no_disk_is_in_nobodys_way() {
    for other in [DemoMode::Normal, DemoMode::Flash] {
        let ended = with_another_phone(DemoMode::Normal, other);
        assert!(ended[0].0.success, "{:?}", ended[0]);
        assert!(ended[1].0.success, "{:?}", ended[1]);
        // The demo disk has no files to patch; it was opened and looked at.
        let detail = ended[2].0.detail.as_deref().unwrap_or_default();
        assert!(!detail.contains("told apart"), "{:?}", ended[2]);
        for (_, mode) in ended {
            assert_eq!(mode, Some(Mode::MassStorage));
        }
    }
}

#[test]
fn a_backup_to_an_archive_is_written() {
    let folder = tempfile::tempdir().unwrap();
    let target = folder.path().join("Backup.zip");
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::MassStorage, true));
    let (environment, _) = environment(&bus, Config::default());
    let (mut engine, log) = start_engine(&bus, environment);
    take(&log);
    engine.handle(Request::Backup(Job::Archive(target.clone())));
    let events = take(&log);
    assert!(finished(&events).success, "{:?}", finished(&events));
    assert!(target.exists());
}

#[test]
fn a_backup_is_cancelled_and_its_file_removed() {
    let folder = tempfile::tempdir().unwrap();
    let target = folder.path().join("MainOS.bin");
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::MassStorage, true));
    let (environment, _) = environment(&bus, Config::default());
    let cancel = environment.clone();
    let (mut engine, log) = engine_with(&bus, environment, move |event| {
        if matches!(event, Event::Progress { .. }) {
            cancel.cancel();
        }
    });
    take(&log);
    engine.handle(Request::Backup(Job::Files(FileTargets {
        main_os: Some(target.clone()),
        ..FileTargets::default()
    })));
    let events = take(&log);
    let outcome = finished(&events);
    assert!(!outcome.success);
    assert_eq!(outcome.message, "The backup was cancelled.");
    assert!(!target.exists());
    // The next operation starts with the flag down. The handler above
    // raises it again at the first progress, so this backup is short:
    // EFIESP, written before the flag is looked at again, would be cancelled
    // too; what counts is that it started and read.
    engine.handle(Request::Backup(Job::Files(FileTargets {
        efiesp: Some(folder.path().join("EFIESP.bin")),
        ..FileTargets::default()
    })));
    let again = take(&log);
    assert!(
        again
            .iter()
            .any(|event| matches!(event, Event::Progress { .. }))
    );
}

#[test]
fn a_phone_that_leaves_during_a_backup_ends_it() {
    let folder = tempfile::tempdir().unwrap();
    let target = folder.path().join("MainOS.bin");
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::MassStorage, true));
    let (environment, _) = environment(&bus, Config::default());
    let unplug = unplug_when(&bus, |event| matches!(event, Event::Progress { .. }));
    let (mut engine, log) = engine_with(&bus, environment, unplug);
    take(&log);
    engine.handle(Request::Backup(Job::Files(FileTargets {
        main_os: Some(target),
        ..FileTargets::default()
    })));
    let events = take(&log);
    let outcome = finished(&events);
    assert!(!outcome.success);
    assert_eq!(outcome.message, wpi_backup::FAILURE_MESSAGE);
    engine.poll();
    assert_eq!(connected_mode(&engine), None);
}

// ---------------------------------------------------------------------------
// Custom flashes, on the fake phone of the tests of wpi-unlock
// ---------------------------------------------------------------------------

/// A phone with the partitions that a custom ROM writes.
const ROM_PARTITIONS: &[(&str, u64, u64)] = &[
    ("DPP", 0x1000, 0x4FFF),
    ("PLAT", 0x5000, 0x50FF),
    ("UEFI_BS_NV", 0x5100, 0x51FF),
    ("UEFI", 0x6000, 0x6FFF),
    ("EFIESP", 0x8000, 0x80FF),
    ("MainOS", 0x10000, 0x100FF),
    ("Data", 0x10100, 0x03A3DFDE),
];

fn fake_phone(bus: &SimBus) -> fake::FakeLumia {
    let phone = fake::FakeLumia::new(fake::Settings {
        write_buffer_size: 0x100000,
        gpt_answer: fake::gpt_answer(&fake::disk_start(ROM_PARTITIONS)),
        ..fake::Settings::default()
    });
    bus.plug("1", phone.clone());
    phone
}

fn image(chunks: usize, seed: u8) -> Vec<u8> {
    (0..chunks * fake::CHUNK)
        .map(|index| (index % 251) as u8 ^ seed)
        .collect()
}

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn written(phone: &fake::FakeLumia, data: &[u8]) -> bool {
    let sent: Vec<Vec<u8>> = phone
        .sent("NOKXFS")
        .into_iter()
        .map(|entry| entry.data)
        .collect();
    data.chunks(fake::CHUNK).all(|chunk| {
        sent.iter()
            .any(|data| data.windows(chunk.len()).any(|window| window == chunk))
    })
}

#[test]
fn a_custom_rom_is_flashed() {
    let folder = tempfile::tempdir().unwrap();
    let plat = image(1, 1);
    let archive = folder.path().join("rom.zip");
    std::fs::write(&archive, zip(&[("PLAT.bin", &plat)])).unwrap();
    let bus = bus();
    let phone = fake_phone(&bus);
    let (mut engine, log) = start_engine(&bus, Environment::default());
    assert_eq!(connected_mode(&engine), Some(Mode::Flash));
    take(&log);

    engine.handle(Request::FlashCustomRom(archive));
    let events = take(&log);
    let outcome = finished(&events);
    assert!(outcome.success, "{outcome:?}");
    assert!(written(&phone, &plat));
}

#[test]
fn a_custom_rom_that_is_no_archive_is_refused_before_anything_is_written() {
    let folder = tempfile::tempdir().unwrap();
    let archive = folder.path().join("rom.zip");
    std::fs::write(&archive, b"not an archive").unwrap();
    let bus = bus();
    let phone = fake_phone(&bus);
    let (mut engine, log) = start_engine(&bus, Environment::default());
    take(&log);
    engine.handle(Request::FlashCustomRom(archive));
    let events = take(&log);
    assert!(!finished(&events).success);
    assert!(phone.sent("NOKXFS").is_empty());
}

#[test]
fn partition_images_are_flashed_and_a_wrong_size_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let main_os = image(1, 9);
    let main_os_path = folder.path().join("MainOS.bin");
    std::fs::write(&main_os_path, &main_os).unwrap();
    let bus = bus();
    let phone = fake_phone(&bus);
    let (mut engine, log) = start_engine(&bus, Environment::default());
    take(&log);
    engine.handle(Request::FlashPartitions(PartitionPlan {
        main_os: Some(main_os_path),
        ..PartitionPlan::default()
    }));
    let events = take(&log);
    assert!(finished(&events).success, "{:?}", finished(&events));
    assert!(written(&phone, &main_os));

    // EFIESP has 0x100 sectors: two chunks do not fit.
    let bus = self::bus();
    let phone = fake_phone(&bus);
    let efiesp = folder.path().join("EFIESP.bin");
    std::fs::write(&efiesp, image(2, 1)).unwrap();
    let (mut engine, log) = start_engine(&bus, Environment::default());
    take(&log);
    engine.handle(Request::FlashPartitions(PartitionPlan {
        efiesp: Some(efiesp),
        ..PartitionPlan::default()
    }));
    let events = take(&log);
    let outcome = finished(&events);
    assert!(!outcome.success);
    assert!(
        format!("{} {:?}", outcome.message, outcome.detail).contains("too big"),
        "{outcome:?}"
    );
    assert!(phone.sent("NOKXFS").is_empty());
}

#[test]
fn a_phone_that_leaves_during_a_custom_flash_ends_it() {
    let folder = tempfile::tempdir().unwrap();
    let archive = folder.path().join("rom.zip");
    std::fs::write(&archive, zip(&[("PLAT.bin", &image(1, 1))])).unwrap();
    let bus = bus();
    fake_phone(&bus);
    let unplug = unplug_when(&bus, |event| matches!(event, Event::Started { .. }));
    let (mut engine, log) = engine_with(&bus, Environment::default(), unplug);
    take(&log);
    engine.handle(Request::FlashCustomRom(archive));
    let events = take(&log);
    assert!(!finished(&events).success);
    engine.poll();
    assert_eq!(connected_mode(&engine), None);
}

// ---------------------------------------------------------------------------
// The repository
// ---------------------------------------------------------------------------

fn repository_of(events: &[Event]) -> &wpi_app::model::RepositoryList {
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            Event::Repository(list) => Some(&**list),
            _ => None,
        })
        .expect("the repository was listed")
}

#[test]
fn the_repository_is_changed_and_written_to_its_file() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("WPInternals.config");
    let settings = Settings::from_file(&file).unwrap();
    let bus = bus();
    let environment = Environment::simulated(&bus, Disks::none(), settings);
    let (mut engine, log) = start_engine(&bus, environment);

    engine.handle(Request::ListRepository);
    let listed = take(&log);
    assert!(repository_of(&listed).ffus.is_empty());
    assert_eq!(repository_of(&listed).file.as_deref(), Some(file.as_path()));

    let wim = folder.path().join("test.secwim");
    std::fs::write(&wim, b"wim").unwrap();
    engine.handle(Request::ChangeRepository(RepoChange::AddSecWim {
        path: wim.clone(),
        firmware: Some("3058.50000.1425.0005".to_owned()),
    }));
    let changed = take(&log);
    assert!(finished(&changed).success, "{:?}", finished(&changed));
    let list = repository_of(&changed);
    assert_eq!(list.sec_wims.len(), 1);
    assert!(list.sec_wims[0].exists);
    let saved = Config::load(&file).unwrap();
    assert_eq!(saved.sec_wim_repository.len(), 1);

    engine.handle(Request::ChangeRepository(RepoChange::RemoveSecWim(
        wim.display().to_string(),
    )));
    let removed = take(&log);
    assert!(repository_of(&removed).sec_wims.is_empty());
    assert!(Config::load(&file).unwrap().sec_wim_repository.is_empty());
}

#[test]
fn a_file_that_the_repository_cannot_take_is_refused_with_the_reason() {
    let folder = tempfile::tempdir().unwrap();
    // The synthetic image has no EFIESP, so its OS version is not known.
    let ffu = common::ffu_file(folder.path(), 2);
    let bus = bus();
    let environment =
        Environment::simulated(&bus, Disks::none(), Settings::in_memory(Config::default()));
    let (mut engine, log) = start_engine(&bus, environment);
    engine.handle(Request::ChangeRepository(RepoChange::AddFfu(ffu)));
    let events = take(&log);
    let outcome = finished(&events);
    assert!(!outcome.success);
    assert!(
        outcome
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("was not added")),
        "{outcome:?}"
    );
    assert!(repository_of(&events).ffus.is_empty());

    engine.handle(Request::ChangeRepository(RepoChange::ImportEmergency(
        folder.path().to_owned(),
    )));
    let events = take(&log);
    assert!(finished(&events).success, "{:?}", finished(&events));
    assert!(!repository_of(&events).last_change.is_empty());
}

#[test]
fn the_worker_stops_a_backup_on_cancel() {
    use std::time::Duration;
    use wpi_app::model::Worker;

    let folder = tempfile::tempdir().unwrap();
    let target = folder.path().join("Data.bin");
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::MassStorage, true));
    let (environment, _) = environment(&bus, Config::default());
    let worker = Worker::spawn_with(bus.clone(), environment, None, || {});
    let mut connected = false;
    while let Some(event) = worker.next_event(Duration::from_secs(5)) {
        if matches!(event, Event::Info(_)) {
            connected = true;
            break;
        }
    }
    assert!(connected);
    worker.send(Request::Backup(Job::Files(FileTargets {
        data: Some(target.clone()),
        ..FileTargets::default()
    })));
    let mut outcome = None;
    while let Some(event) = worker.next_event(Duration::from_secs(30)) {
        match event {
            Event::Progress { .. } => worker.send(Request::Cancel),
            Event::Finished(done) => {
                outcome = Some(done);
                break;
            }
            _ => {}
        }
    }
    let outcome = outcome.expect("the backup ended");
    assert!(!outcome.success);
    assert_eq!(outcome.message, "The backup was cancelled.");
    assert!(!target.exists());
    worker.stop();
}

// ---------------------------------------------------------------------------
// Root Access on the disk of a recorded phone (needs WPI_ORACLE_DIR)
// ---------------------------------------------------------------------------

fn recorded_bytes(oracle: &wpi_test_oracle::Oracle, value: &wpi_test_oracle::Value) -> Vec<u8> {
    match value["hex"].as_str() {
        Some(digits) => (0..digits.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&digits[at..at + 2], 16).unwrap())
            .collect(),
        None => oracle.blob(wpi_test_oracle::text(value, "blob").unwrap()),
    }
}

/// The disk of the phone of the imagepatch suite, as the tests of
/// wpi-unlock build it: the partition table, EFIESP and UEFI of an FFU
/// image, and the small MainOS volume that the original made from the
/// files of the same image. `None` when the records or the image are not
/// on this machine.
fn recorded_disk(oracle: &wpi_test_oracle::Oracle) -> Option<Vec<u8>> {
    use wpi_test_oracle::{number, text};
    let records = oracle.suite("usb/wpi-imagepatch");
    let of_kind = |kind: &'static str| {
        records
            .iter()
            .filter(move |record| text(record, "kind") == Some(kind))
    };
    let small = of_kind("small-mainos").next()?.clone();
    let ffu = text(&small, "ffu")?.to_owned();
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
    let mut gpt = wpi_gpt::Gpt::parse(oracle.blob(text(&sector_count, "gpt_blob")?)).ok()?;
    let main_os = gpt.partition_mut("MainOS")?;
    let main_os_first = main_os.first_sector();
    let main_os_sectors = number(&small, "sector_count");
    main_os.set_last_sector(main_os_first + main_os_sectors - 1);
    gpt.rebuild().ok()?;

    let efiesp = oracle.blob(text(&sector_count, "efiesp_blob")?);
    let mut disk = vec![0u8; ((main_os_first + main_os_sectors) as usize) * 0x200];
    let mut put = |sector: u64, data: &[u8]| {
        disk[sector as usize * 0x200..][..data.len()].copy_from_slice(data);
    };
    // The image is only read.
    let mut image = wpi_ffu::Ffu::open(&ffu).ok()?;
    put(0, &image.get_sectors(0, 1).ok()?);
    put(1, gpt.buffer());
    put(gpt.partition("EFIESP")?.first_sector(), &efiesp);
    put(
        gpt.partition("UEFI")?.first_sector(),
        &recorded_bytes(oracle, &uefi_record["uefi"]),
    );
    put(main_os_first, &recorded_bytes(oracle, &small["volume"]));
    Some(disk)
}

#[test]
fn root_access_is_enabled_and_disabled_on_the_disk_of_a_recorded_phone() {
    let Some(oracle) = wpi_test_oracle::Oracle::from_env() else {
        eprintln!("WPI_ORACLE_DIR is not set; skipped");
        return;
    };
    let Some(disk) = recorded_disk(&oracle) else {
        eprintln!("the records of the imagepatch suite or their FFU image are missing; skipped");
        return;
    };
    let bus = bus();
    bus.plug("1", demo_phone(DemoMode::MassStorage, true));
    let disks = MemoryDisks::new(disk.clone(), in_mass_storage(&bus));
    let environment = Environment::simulated(
        &bus,
        Disks::new(disks.clone()),
        Settings::in_memory(Config::default()),
    );
    let (mut engine, log) = start_engine(&bus, environment);
    take(&log);

    engine.handle(Request::RootAccess {
        enable: true,
        mounted: None,
    });
    let events = take(&log);
    let outcome = finished(&events);
    assert!(outcome.success, "{outcome:?}");
    let enabled = disks.image();
    assert_ne!(enabled, disk, "the files were patched");

    engine.handle(Request::RootAccess {
        enable: false,
        mounted: None,
    });
    let events = take(&log);
    let outcome = finished(&events);
    assert!(outcome.success, "{outcome:?}");
    assert_ne!(disks.image(), enabled, "the patches were taken back");
    assert_eq!(connected_mode(&engine), Some(Mode::MassStorage));
}
