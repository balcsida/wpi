//! The model on the simulated bus: the background engine with the demo
//! phone, from finding the phone to flashing it.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use wpi_app::demo::{DemoConfig, DemoLumia, DemoMode};
use wpi_app::model::{
    AppState, Command, Connection, Does, Engine, Event, InfoPage, Request, Screen, Severity, Sink,
    Target, Worker,
};
use wpi_core::Mode;
use wpi_core::sim::{EndlessWait, Presence, Reaction, SimBus, Stage, StagedPhone};
use wpi_core::sim_lumia::{LumiaJournal, LumiaProfile, SimLumia, commands};

type Events = Arc<Mutex<Vec<Event>>>;

fn bus() -> SimBus {
    let bus = SimBus::new();
    // A test that would wait forever fails instead.
    bus.on_endless_wait(EndlessWait::GiveUp);
    bus
}

fn engine(bus: &SimBus) -> (Engine<SimBus>, Events) {
    let events: Events = Arc::default();
    let record = Arc::clone(&events);
    let sink: Sink = Arc::new(move |event| record.lock().unwrap().push(event));
    (Engine::new(bus.clone(), sink), events)
}

fn phone(start: DemoMode) -> DemoLumia {
    DemoLumia::new(DemoConfig {
        start,
        ..DemoConfig::default()
    })
}

fn take(events: &Events) -> Vec<Event> {
    std::mem::take(&mut *events.lock().unwrap())
}

fn page(events: &[Event]) -> Option<&InfoPage> {
    events.iter().rev().find_map(|event| match event {
        Event::Info(page) => Some(&**page),
        _ => None,
    })
}

/// Every value and paragraph of a page, to look for what the phone said.
fn text_of(page: &InfoPage) -> String {
    let mut text = String::new();
    for section in &page.sections {
        text.push_str(&section.title);
        text.push('\n');
        for row in &section.rows {
            text.push_str(&format!("{}: {}\n", row.label, row.value));
        }
        for line in section.intro.iter().chain(&section.notes) {
            text.push_str(line);
            text.push('\n');
        }
    }
    text
}

fn finished(events: &[Event]) -> &wpi_app::model::Outcome {
    events
        .iter()
        .find_map(|event| match event {
            Event::Finished(outcome) => Some(outcome),
            _ => None,
        })
        .expect("the operation finished")
}

fn connected_mode(events: &[Event]) -> Option<Mode> {
    events.iter().rev().find_map(|event| match event {
        Event::Connected { mode, .. } => Some(*mode),
        _ => None,
    })
}

#[test]
fn the_phone_tells_about_itself_in_every_mode() {
    let cases = [
        (DemoMode::Normal, Mode::Normal, "004999010640000"),
        (DemoMode::Label, Mode::Label, "RM-976"),
        (DemoMode::BootManager, Mode::BootManager, "2.3"),
        (DemoMode::Flash, Mode::Flash, "Nokia.MSM8226.P6036.1.2"),
        (DemoMode::PhoneInfo, Mode::PhoneInfo, "RM-976"),
        (DemoMode::MassStorage, Mode::MassStorage, "Mass Storage"),
    ];
    for (start, mode, expected) in cases {
        let bus = bus();
        bus.plug("1", phone(start));
        let (mut engine, events) = engine(&bus);
        engine.poll();
        let events = take(&events);
        assert_eq!(connected_mode(&events), Some(mode), "{start:?}");
        let page = page(&events).unwrap_or_else(|| panic!("no info in {start:?}"));
        assert_eq!(page.mode, mode);
        assert_eq!(page.incomplete, None, "{start:?}");
        let text = text_of(page);
        assert!(
            text.contains(expected),
            "{start:?}: {expected} is not on the page:\n{text}"
        );
    }
}

#[test]
fn a_locked_phone_says_so_in_flash_mode() {
    let bus = bus();
    bus.plug("1", phone(DemoMode::Flash));
    let (mut engine, events) = engine(&bus);
    engine.poll();
    let events = take(&events);
    let page = page(&events).unwrap();
    assert_eq!(page.platform_id.as_deref(), Some("Nokia.MSM8226.P6036.1.2"));
    assert_eq!(page.firmware.as_deref(), Some("3058.50000.1425.0005"));
    assert!(!page.looks_unlocked);
}

#[test]
fn the_phone_is_switched_through_the_modes_with_progress() {
    let bus = bus();
    bus.plug("1", phone(DemoMode::Normal));
    let (mut engine, events) = engine(&bus);
    engine.poll();
    take(&events);

    let route = [
        (Mode::Flash, "Rebooting phone to Flash mode..."),
        (Mode::PhoneInfo, "Rebooting phone to Phone Info mode..."),
        (Mode::BootManager, "Rebooting phone to Bootloader mode..."),
        (Mode::Normal, "Rebooting phone to Normal mode..."),
        (Mode::BootManager, "Rebooting phone to Bootloader mode..."),
        (Mode::Flash, "Rebooting phone to Flash mode..."),
        (Mode::Label, "Rebooting phone to Label mode"),
        (Mode::Normal, "Rebooting phone to Normal mode..."),
    ];
    for (target, step) in route {
        engine.handle(Request::Switch(Target::Mode(target)));
        let events = take(&events);
        let outcome = finished(&events);
        assert!(outcome.success, "to {target:?}: {outcome:?}\n{events:#?}");
        assert!(
            events.contains(&Event::Step(step.to_owned())),
            "to {target:?}: no step {step:?} in {events:#?}"
        );
        assert_eq!(connected_mode(&events), Some(target));
        assert_eq!(page(&events).map(|page| page.mode), Some(target));
    }
}

#[test]
fn a_switch_without_a_way_fails_with_a_reason() {
    let bus = bus();
    bus.plug("1", phone(DemoMode::Normal));
    let (mut engine, events) = engine(&bus);
    engine.poll();
    take(&events);
    // A locked phone does not go to mass storage mode.
    engine.handle(Request::Switch(Target::Mode(Mode::MassStorage)));
    let events = take(&events);
    let outcome = finished(&events);
    assert!(!outcome.success);
    assert!(outcome.detail.is_some(), "{outcome:?}");
}

#[test]
fn the_phone_is_switched_off() {
    let bus = bus();
    bus.plug("1", phone(DemoMode::Flash));
    let (mut engine, events) = engine(&bus);
    engine.poll();
    take(&events);
    engine.handle(Request::Switch(Target::Power(
        wpi_app::model::PowerAction::Off,
    )));
    let events = take(&events);
    assert!(finished(&events).success, "{events:#?}");
    assert!(events.contains(&Event::Disconnected));
    assert!(engine.connected().is_none());
}

#[test]
fn an_ffu_image_is_flashed_with_progress() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 200);
    let bus = bus();
    bus.plug("1", phone(DemoMode::Normal));
    let (mut engine, events) = engine(&bus);
    engine.poll();
    take(&events);

    engine.handle(Request::FlashFfu {
        path,
        anyway: false,
    });
    let events = take(&events);
    let outcome = finished(&events);
    assert!(outcome.success, "{outcome:?}\n{events:#?}");
    let progress: Vec<(u64, u64)> = events
        .iter()
        .filter_map(|event| match event {
            Event::Progress { done, total } => Some((*done, *total)),
            _ => None,
        })
        .collect();
    assert!(progress.len() >= 2, "{progress:?}");
    let (done, total) = *progress.last().unwrap();
    assert_eq!(done, total);
    assert!(progress.windows(2).all(|pair| pair[0].0 <= pair[1].0));
    assert!(
        events
            .iter()
            .any(|event| *event == Event::Step("Rebooting phone to Flash mode...".to_owned()))
    );
}

#[test]
fn a_flash_of_an_unlocked_phone_ends_with_a_hint() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 4);
    for unlocked in [true, false] {
        let bus = bus();
        bus.plug(
            "1",
            DemoLumia::new(DemoConfig {
                start: DemoMode::Flash,
                unlocked,
                ..DemoConfig::default()
            }),
        );
        let (mut engine, events) = engine(&bus);
        engine.poll();
        take(&events);
        engine.handle(Request::FlashFfu {
            path: path.clone(),
            anyway: unlocked,
        });
        let events = take(&events);
        let outcome = finished(&events);
        assert!(outcome.success, "{outcome:?}\n{events:#?}");
        let detail = outcome.detail.as_deref().unwrap_or_default();
        assert_eq!(detail.contains("once more"), unlocked, "{detail}");
    }
}

#[test]
fn a_phone_that_looks_unlocked_is_only_flashed_anyway() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 4);
    let bus = bus();
    bus.plug(
        "1",
        DemoLumia::new(DemoConfig {
            start: DemoMode::Flash,
            unlocked: true,
            ..DemoConfig::default()
        }),
    );
    let (mut engine, events) = engine(&bus);
    engine.poll();
    take(&events);
    let flash = |anyway| Request::FlashFfu {
        path: path.clone(),
        anyway,
    };
    engine.handle(flash(false));
    let outcome = finished(&take(&events)).clone();
    assert!(!outcome.success);
    let detail = outcome.detail.unwrap_or_default();
    assert!(detail.contains("looks unlocked"), "{detail}");

    engine.handle(flash(true));
    assert!(finished(&take(&events)).success);
}

/// A phone in this mode, and what it is sent.
fn plug_lumia(bus: &SimBus, profile: LumiaProfile, mode: Mode) -> LumiaJournal {
    let phone = SimLumia::new(profile, mode);
    let journal = phone.journal();
    bus.plug("1", phone);
    journal
}

/// A phone that the test image is for.
fn of_the_image() -> LumiaProfile {
    LumiaProfile {
        platform_id: "Nokia.MSM8226.P6036.1.2".to_owned(),
        ..LumiaProfile::default()
    }
}

#[test]
fn a_phone_that_only_takes_an_image_is_told_so_and_started_from_home() {
    for mode in [Mode::SimpleIo, Mode::Ufp] {
        let bus = bus();
        plug_lumia(&bus, LumiaProfile::default(), mode);
        let (mut engine, events) = engine(&bus);
        engine.poll();
        let found = take(&events);
        let text = text_of(page(&found).unwrap());
        assert!(text.contains("see the Flash page"), "{mode:?}:\n{text}");
        let mut state = AppState::new(true);
        for event in found {
            state.apply(event);
        }

        let home = state.home_page();
        let start = home
            .phone
            .buttons
            .iter()
            .find(|button| button.label == "Start Windows")
            .unwrap_or_else(|| panic!("Home offers Windows in {mode:?}"));
        let Does::Command(command) = start.does.clone() else {
            panic!("the button gives a command");
        };
        let request = state.command(command).expect("the model takes it");
        engine.handle(request);
        for event in take(&events) {
            state.apply(event);
        }
        assert_eq!(state.mode(), Some(Mode::Normal), "{mode:?}");
        // From Windows every task has its way.
        let home = state.home_page();
        assert!(home.phone.buttons.is_empty(), "{mode:?}");
        assert!(home.tasks[0].ready, "{mode:?}: {}", home.tasks[0].status);
    }
}

#[test]
fn an_ffu_image_is_flashed_in_simple_io_mode() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 200);
    let bus = bus();
    let journal = plug_lumia(&bus, of_the_image(), Mode::SimpleIo);
    let (mut engine, events) = engine(&bus);
    engine.poll();
    let found = take(&events);
    let page = page(&found).unwrap();
    assert_eq!(page.platform_id.as_deref(), Some("Nokia.MSM8226.P6036.1.2"));

    engine.handle(Request::FlashFfu {
        path,
        anyway: false,
    });
    let events = take(&events);
    let outcome = finished(&events);
    assert!(outcome.success, "{outcome:?}\n{events:#?}");
    let mut progress = events.iter().filter_map(|event| match event {
        Event::Progress { done, total } => Some((*done, *total)),
        _ => None,
    });
    let size = common::synthetic_ffu(200).len() as u64;
    assert_eq!(progress.next_back(), Some((size, size)));
    // It stayed where it was.
    assert!(
        commands(&journal)
            .iter()
            .all(|command| command.starts_with("SIO:"))
    );
}

#[test]
fn an_image_for_another_phone_is_not_flashed_in_simple_io_mode() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 4);
    let bus = bus();
    let journal = plug_lumia(&bus, LumiaProfile::default(), Mode::SimpleIo);
    let (mut engine, events) = engine(&bus);
    engine.poll();
    take(&events);
    let flash = |anyway| Request::FlashFfu {
        path: path.clone(),
        anyway,
    };
    engine.handle(flash(false));
    let outcome = finished(&take(&events)).clone();
    assert!(!outcome.success);
    let detail = outcome.detail.unwrap_or_default();
    assert!(detail.contains("Microsoft.MSM8994.P6211.1.1"), "{detail}");
    let start = "SIO:02".to_owned();
    assert!(!commands(&journal).contains(&start));

    // The user may know better.
    engine.handle(flash(true));
    assert!(finished(&take(&events)).success);
    assert!(commands(&journal).contains(&start));
}

#[test]
fn an_ffu_image_is_flashed_in_ufp_mode() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 200);
    let bus = bus();
    let journal = plug_lumia(&bus, of_the_image(), Mode::Ufp);
    let (mut engine, events) = engine(&bus);
    engine.poll();
    let found = take(&events);
    let page = page(&found).unwrap();
    assert_eq!(page.platform_id.as_deref(), Some("Nokia.MSM8226.P6036.1.2"));
    assert!(!page.looks_unlocked);

    engine.handle(Request::FlashFfu {
        path,
        anyway: false,
    });
    let events = take(&events);
    let outcome = finished(&events);
    assert!(outcome.success, "{outcome:?}\n{events:#?}");
    let mut progress = events.iter().filter_map(|event| match event {
        Event::Progress { done, total } => Some((*done, *total)),
        _ => None,
    });
    // Two chunks hold the partition table.
    assert_eq!(progress.next_back(), Some((202, 202)));
    // It stayed where it was.
    assert!(
        commands(&journal)
            .iter()
            .all(|command| command.starts_with("UFP:"))
    );
}

#[test]
fn a_flash_in_ufp_mode_needs_a_fitting_image_and_a_phone_that_looks_locked() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 4);
    let unlocked = LumiaProfile {
        unlocked: true,
        ..of_the_image()
    };
    for (profile, reason) in [
        (LumiaProfile::default(), "Microsoft.MSM8994.P6211.1.1"),
        (unlocked, "looks unlocked"),
    ] {
        let bus = bus();
        let looks_unlocked = profile.unlocked;
        let journal = plug_lumia(&bus, profile, Mode::Ufp);
        let (mut engine, events) = engine(&bus);
        engine.poll();
        let found = take(&events);
        // The Flash page asks for the choice below only when it knows.
        assert_eq!(page(&found).unwrap().looks_unlocked, looks_unlocked);
        let flash = |anyway| Request::FlashFfu {
            path: path.clone(),
            anyway,
        };
        engine.handle(flash(false));
        let outcome = finished(&take(&events)).clone();
        assert!(!outcome.success);
        let detail = outcome.detail.unwrap_or_default();
        assert!(detail.contains(reason), "{detail}");
        let start = "UFP:NOKXFS".to_owned();
        assert!(!commands(&journal).contains(&start));

        // The user may know better.
        engine.handle(flash(true));
        assert!(finished(&take(&events)).success);
        assert!(commands(&journal).contains(&start));
    }
}

#[test]
fn a_phone_in_ufp_mode_that_tells_nothing_about_itself_is_not_flashed() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 4);
    let bus = bus();
    let ufp = Presence::new(0x045E, 0x0658);
    let phone = StagedPhone::new(vec![Stage::new(ufp, |_| Reaction::answer(*b"NOKU"))]);
    let journal = phone.journal();
    bus.plug("1", phone);
    let (mut engine, events) = engine(&bus);
    engine.poll();
    take(&events);
    engine.handle(Request::FlashFfu { path, anyway: true });
    let events = take(&events);
    let outcome = finished(&events);
    assert!(!outcome.success, "{outcome:?}");
    assert!(outcome.detail.is_some());
    // No line says that the phone checks an image that it does not get.
    let warned = |event: &Event| matches!(event, Event::Log(Severity::Warning, _));
    assert!(!events.iter().any(warned), "{events:#?}");
    let heard = journal.lock().unwrap();
    assert!(!heard.iter().any(|(_, data)| data.starts_with(b"NOKXFS")));
}

#[test]
fn a_phone_in_ufp_mode_goes_to_mass_storage_mode_if_its_boot_loader_lets_it() {
    for mass_storage_command in [true, false] {
        let profile = LumiaProfile {
            mass_storage_command,
            ..LumiaProfile::default()
        };
        let bus = bus();
        let journal = plug_lumia(&bus, profile, Mode::Ufp);
        let (mut engine, events) = engine(&bus);
        engine.poll();
        take(&events);
        engine.handle(Request::Switch(Target::Mode(Mode::MassStorage)));
        let events = take(&events);
        let outcome = finished(&events);
        assert_eq!(outcome.success, mass_storage_command, "{outcome:?}");
        assert!(commands(&journal).contains(&"UFP:NOKM".to_owned()));
        if mass_storage_command {
            assert_eq!(connected_mode(&events), Some(Mode::MassStorage));
        } else {
            let detail = outcome.detail.as_deref().unwrap_or_default();
            assert!(detail.contains("in normal mode"), "{detail}");
            assert_eq!(connected_mode(&events), Some(Mode::Normal));
        }
    }
}

#[test]
fn a_flash_that_the_phone_refuses_is_reported() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 200);
    let bus = bus();
    bus.plug(
        "1",
        DemoLumia::new(DemoConfig {
            start: DemoMode::Flash,
            fail_flash_after: Some(1),
            ..DemoConfig::default()
        }),
    );
    let (mut engine, events) = engine(&bus);
    engine.poll();
    take(&events);

    engine.handle(Request::FlashFfu {
        path,
        anyway: false,
    });
    let events = take(&events);
    let outcome = finished(&events);
    assert!(!outcome.success);
    assert_eq!(outcome.message, "Flash failed!");
    let detail = outcome.detail.as_deref().unwrap_or_default();
    assert!(detail.contains("Hash mismatch"), "{detail}");
}

#[test]
fn an_image_for_another_phone_is_not_flashed() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 4);
    let bus = bus();
    bus.plug(
        "1",
        DemoLumia::new(DemoConfig {
            start: DemoMode::Flash,
            platform_id: "Microsoft.MSM8994.P6211.1.1".to_owned(),
            ..DemoConfig::default()
        }),
    );
    let (mut engine, events) = engine(&bus);
    engine.poll();
    take(&events);
    engine.handle(Request::FlashFfu {
        path,
        anyway: false,
    });
    let events = take(&events);
    assert!(!finished(&events).success);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::Progress { .. }))
    );
}

#[test]
fn unplugging_during_a_flash_ends_it_with_an_error() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 200);
    let bus = bus();
    bus.plug("1", phone(DemoMode::Flash));

    let events: Events = Arc::default();
    let record = Arc::clone(&events);
    let cable = bus.clone();
    // The cable is pulled when the first part has been written.
    let sink: Sink = Arc::new(move |event| {
        if matches!(event, Event::Progress { done, .. } if done > 0) {
            cable.unplug("1");
        }
        record.lock().unwrap().push(event);
    });
    let mut engine = Engine::new(bus.clone(), sink);
    engine.poll();
    take(&events);

    engine.handle(Request::FlashFfu {
        path,
        anyway: false,
    });
    let events = take(&events);
    let outcome = finished(&events);
    assert!(!outcome.success, "{outcome:?}");
    assert!(events.contains(&Event::Disconnected), "{events:#?}");
    assert!(engine.connected().is_none());

    // The state that the screens show follows.
    let mut state = AppState::new(true);
    for event in events {
        state.apply(event);
    }
    assert_eq!(state.connection, Connection::NoPhone);
}

#[test]
fn unplugging_during_a_switch_ends_it_with_an_error() {
    let bus = bus();
    bus.plug("1", phone(DemoMode::Normal));
    let events: Events = Arc::default();
    let record = Arc::clone(&events);
    let cable = bus.clone();
    let sink: Sink = Arc::new(move |event| {
        if matches!(event, Event::Step(_)) {
            cable.unplug("1");
        }
        record.lock().unwrap().push(event);
    });
    let mut engine = Engine::new(bus.clone(), sink);
    engine.poll();
    take(&events);
    engine.handle(Request::Switch(Target::Mode(Mode::Flash)));
    let events = take(&events);
    assert!(!finished(&events).success);
    assert!(engine.connected().is_none());
}

#[test]
fn of_two_phones_the_chosen_one_is_used() {
    let bus = bus();
    bus.plug("1", phone(DemoMode::Normal));
    bus.plug("2", phone(DemoMode::Flash));
    let (mut engine, events) = engine(&bus);
    engine.poll();
    let first = take(&events);
    assert!(matches!(&first[0], Event::Bus(devices) if devices.len() == 2));
    assert_eq!(connected_mode(&first), None);

    let mut state = AppState::new(true);
    for event in first {
        state.apply(event);
    }
    assert_eq!(state.connection, Connection::Choose);
    let request = state.command(Command::UsePhone("2".to_owned())).unwrap();
    engine.handle(request);
    let second = take(&events);
    assert_eq!(connected_mode(&second), Some(Mode::Flash));

    // The other phone is chosen; the first one is let go.
    engine.handle(Request::Use("1".to_owned()));
    let third = take(&events);
    assert_eq!(connected_mode(&third), Some(Mode::Normal));
}

#[test]
fn the_chosen_phone_is_waited_for_when_it_leaves() {
    let bus = bus();
    bus.plug("1", phone(DemoMode::Normal));
    bus.plug("2", phone(DemoMode::Normal));
    let (mut engine, events) = engine(&bus);
    engine.handle(Request::Use("2".to_owned()));
    assert_eq!(connected_mode(&take(&events)), Some(Mode::Normal));

    bus.unplug("2");
    engine.poll();
    engine.poll();
    let gone = take(&events);
    assert!(gone.contains(&Event::Disconnected));
    assert_eq!(connected_mode(&gone), None);

    bus.plug("2", phone(DemoMode::Flash));
    engine.poll();
    assert_eq!(connected_mode(&take(&events)), Some(Mode::Flash));
}

#[test]
fn an_operation_does_not_take_another_phone_than_the_chosen_one() {
    let bus = bus();
    bus.plug("1", phone(DemoMode::Normal));
    let (mut engine, events) = engine(&bus);
    engine.handle(Request::Use("2".to_owned()));
    engine.handle(Request::Switch(Target::Mode(Mode::Flash)));
    let events = take(&events);
    assert!(!finished(&events).success);
    assert_eq!(connected_mode(&events), None);
    assert_eq!(bus.connections_opened(), 0);
}

#[test]
fn the_partition_table_is_saved() {
    let folder = tempfile::tempdir().unwrap();
    let xml = folder.path().join("Partitions.xml");
    let bus = bus();
    bus.plug("1", phone(DemoMode::Normal));
    let (mut engine, events) = engine(&bus);
    engine.poll();
    take(&events);
    engine.handle(Request::BackupPartitionTable { xml: xml.clone() });
    let events = take(&events);
    assert!(finished(&events).success, "{events:#?}");
    let written = std::fs::read_to_string(&xml).unwrap();
    assert!(written.contains("MainOS"), "{written}");
    assert!(written.contains("EFIESP"));
}

#[test]
fn the_logs_of_the_phone_are_saved() {
    let folder = tempfile::tempdir().unwrap();
    let bus = bus();
    bus.plug("1", phone(DemoMode::Normal));
    let (mut engine, events) = engine(&bus);
    engine.poll();
    take(&events);
    engine.handle(Request::SaveLogs {
        folder: folder.path().to_owned(),
    });
    let events = take(&events);
    assert!(finished(&events).success, "{events:#?}");
    let boot = std::fs::read_to_string(folder.path().join("Boot.log")).unwrap();
    assert!(boot.contains("Windows Phone"));
}

#[test]
fn all_logs_are_exported_and_an_earlier_export_stays() {
    let folder = tempfile::tempdir().unwrap();
    let read = |name: &str| std::fs::read_to_string(folder.path().join(name));
    let bus = bus();
    let (mut engine, events) = engine(&bus);
    let mut state = AppState::new(true);
    let mut export = |engine: &mut Engine<_>| {
        for event in take(&events) {
            state.apply(event);
        }
        let log = state.log_text();
        let request = state.command(Command::ExportLogs(folder.path().to_owned()));
        engine.handle(request.expect("nothing else runs"));
        let events = take(&events);
        assert!(finished(&events).success, "{events:#?}");
        log
    };

    // Without a phone there is the log of the program.
    engine.poll();
    let first = export(&mut engine);
    assert_eq!(read("wpi-log-1.txt").unwrap(), first);
    assert!(read("Boot.log").is_err());

    // A phone that runs gives its own log files too.
    bus.plug("1", phone(DemoMode::Normal));
    engine.poll();
    let second = export(&mut engine);
    assert!(second.contains("Connected device: Lumia"), "{second}");
    assert_eq!(read("wpi-log-2.txt").unwrap(), second);
    assert_eq!(read("wpi-log-1.txt").unwrap(), first);
    assert!(read("Boot.log").unwrap().contains("Windows Phone"));
}

#[test]
fn an_ffu_image_is_dumped() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 4);
    let out = folder.path().join("dump");
    std::fs::create_dir(&out).unwrap();
    let bus = bus();
    let (mut engine, events) = engine(&bus);
    engine.handle(Request::InspectFfu(path.clone()));
    let inspected = take(&events);
    let mut state = AppState::new(true);
    for event in inspected {
        state.apply(event);
    }
    state.command(Command::Navigate(Screen::Dump));
    let request = state.command(Command::ChooseDumpImage(path.clone()));
    assert!(matches!(request, Some(Request::InspectFfu(_))));
    engine.handle(request.unwrap());
    for event in take(&events) {
        state.apply(event);
    }
    state.command(Command::ChooseDumpFolder(out.clone()));
    let request = state
        .command(Command::StartDump)
        .expect("the dump can start");
    engine.handle(request);
    let events = take(&events);
    assert!(finished(&events).success, "{events:#?}");
    let data = std::fs::metadata(out.join("DATA.bin")).unwrap();
    assert!(data.len() >= (4 * common::CHUNK) as u64);
}

#[test]
fn the_worker_thread_reports_the_phone() {
    let bus = bus();
    bus.plug("1", phone(DemoMode::Normal));
    let worker = Worker::spawn(bus.clone(), || {});
    let mut state = AppState::new(true);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while state.info.is_none() && std::time::Instant::now() < deadline {
        if let Some(event) = worker.next_event(Duration::from_millis(100)) {
            state.apply(event);
        }
    }
    assert_eq!(state.mode(), Some(Mode::Normal));
    assert!(state.info.is_some());
    worker.stop();
}
