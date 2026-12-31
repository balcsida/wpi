//! Simple and Advanced mode, Home, and the assistants for the unlock and the
//! restore of the boot loader, without any toolkit.
//!
//! No test makes a network request or opens a disk: the server is the host
//! in memory of the demo, the folders are temporary and the settings are in
//! memory.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wpi_app::demo::firmware;
use wpi_app::demo::{DEMO_PLATFORM, DemoConfig, DemoLumia, DemoMode};
use wpi_app::model::assistant::{DISK_NEEDS_FULL_ACCESS, POINT_OF_NO_EASY_RETURN, RawAccess};
use wpi_app::model::guide::{
    FIND_ON_LUMIADB, START_WINDOWS_FIRST, TAKES_AN_IMAGE_HELP, mode_in_words, nav_label, navigation,
};
use wpi_app::model::unlock::READING_TITLE;
use wpi_app::model::{
    AppState, AssistantBody, AssistantCommand, Button, CheckItem, CheckLine, Command, Connection,
    Disks, Does, DonorSearch, Downloads, Engine, Environment, Event, FfuCheck, FileChoice,
    LineState, LumiadbCommand, LumiadbEvent, LumiadbRequest, Outcome, PageCommand, Preferences,
    PreferencesFile, Request, Screen, Settings, Sink, Stage, Target, Task, UiMode, UnlockFacts,
    Worker,
};
use wpi_core::Mode;
use wpi_core::sim::{EndlessWait, SimBus};
use wpi_core::sim_lumia::{LumiaProfile, SimLumia};
use wpi_lumiadb::http::HttpClient;
use wpi_repo::Config;

fn bus() -> SimBus {
    let bus = SimBus::new();
    bus.on_endless_wait(EndlessWait::GiveUp);
    bus
}

/// The state of the app with the demo phone in `start` mode, from what the
/// engine really reports about it; `None` is no phone.
fn with_phone(start: Option<DemoMode>) -> AppState {
    let bus = bus();
    if let Some(start) = start {
        bus.plug(
            "USB 1",
            DemoLumia::new(DemoConfig {
                start,
                ..DemoConfig::default()
            }),
        );
    }
    let mut state = AppState::new(true);
    for event in engine_events(&bus, |engine| engine.poll()) {
        state.apply(event);
    }
    state
}

/// The state of the app with a phone in `mode`, for the modes that the demo
/// phone does not have.
fn with_lumia_in(mode: Mode) -> AppState {
    let bus = bus();
    bus.plug("USB 1", SimLumia::new(LumiaProfile::default(), mode));
    let mut state = AppState::new(true);
    for event in engine_events(&bus, |engine| engine.poll()) {
        state.apply(event);
    }
    state
}

fn engine_events(bus: &SimBus, work: impl FnOnce(&mut Engine<SimBus>)) -> Vec<Event> {
    let events: Arc<Mutex<Vec<Event>>> = Arc::default();
    let record = Arc::clone(&events);
    let sink: Sink = Arc::new(move |event| record.lock().unwrap().push(event));
    let mut engine = Engine::new(bus.clone(), sink);
    work(&mut engine);
    std::mem::take(&mut *events.lock().unwrap())
}

const ROOT_KEY_HASH: &str = "9CFA9AD01D54360D1DB2579C8C642E1C755A8C247E0692523EA9832F6E9DF818";

/// What reading the demo phone could find: Spec B or A, and the files of a
/// repository or none.
fn facts(spec_b: bool, repository: bool) -> UnlockFacts {
    UnlockFacts {
        mode: wpi_core::Mode::Flash,
        spec_b,
        platform_id: Some(DEMO_PLATFORM.to_owned()),
        root_key_hash: Some(ROOT_KEY_HASH.to_owned()),
        boot_loader_unlocked: false,
        already_unlocked: false,
        unlock_stopped: false,
        engineering_sbl3: false,
        profile_ffu: repository.then(|| PathBuf::from("repo/RM976_3058.50000.ffu")),
        profile_supported: repository.then_some(true),
        donor_ffu: None,
        loaders: None,
        programmer: repository.then(|| PathBuf::from("repo/RM976_ede.hex")),
        recovery_ffu: repository,
    }
}

fn read(facts: UnlockFacts) -> AppState {
    let mut state = with_phone(Some(DemoMode::Flash));
    state.apply(Event::UnlockFacts(Box::new(facts)));
    state
}

fn line(state: &AppState, task: Task, item: CheckItem) -> CheckLine {
    state
        .check_lines(task)
        .into_iter()
        .find(|line| line.item == item)
        .unwrap_or_else(|| panic!("no line {item:?}"))
}

fn button<'a>(line: &'a CheckLine, label: &str) -> &'a Button {
    line.buttons
        .iter()
        .find(|button| button.label == label)
        .unwrap_or_else(|| panic!("no button {label} in {line:#?}"))
}

fn click(state: &mut AppState, button: &Button) -> Option<Request> {
    assert!(button.enabled, "{button:?}");
    match &button.does {
        Does::Command(command) => state.command(command.clone()),
        other => panic!("not a command: {other:?}"),
    }
}

fn assistant(state: &mut AppState, command: AssistantCommand) -> Option<Request> {
    state.command(Command::Assistant(command))
}

#[test]
fn what_was_read_from_one_phone_is_not_used_for_another() {
    let mut state = read(facts(true, true));
    let Connection::Connected { device, mode } = state.connection.clone() else {
        panic!("no phone: {:?}", state.connection);
    };
    let other = wpi_core::BusDevice {
        socket: "USB 2".to_owned(),
        ..device.clone()
    };
    state.apply(Event::Bus(vec![device.clone(), other.clone()]));
    assert!(state.unlock.facts.is_some());
    // The other one is chosen.
    state.apply(Event::Connected {
        device: other.clone(),
        mode,
    });
    assert_eq!(state.unlock.facts, None);

    // The phone leaves while the other one stays. What comes back in its
    // socket can be a third one.
    let mut state = read(facts(true, true));
    state.apply(Event::Bus(vec![other]));
    state.apply(Event::Connected { device, mode });
    assert_eq!(state.unlock.facts, None);
}

// ---------------------------------------------------------------------------
// Modes and preferences
// ---------------------------------------------------------------------------

#[test]
fn simple_is_the_first_start_and_lists_the_tasks() {
    let mut state = AppState::new(true);
    assert_eq!(state.preferences, Preferences::default());
    assert_eq!(state.preferences.mode, UiMode::Simple);
    assert!(!state.preferences.show_log);
    assert_eq!(state.screen, Screen::Home);

    let simple: Vec<&str> = navigation(UiMode::Simple)
        .into_iter()
        .flat_map(|group| group.entries)
        .map(|entry| entry.label)
        .collect();
    assert_eq!(
        simple,
        [
            "Home",
            "Unlock",
            "Restore",
            "Back up",
            "Get firmware",
            "Help"
        ]
    );
    assert_eq!(
        nav_label(UiMode::Simple, Screen::UnlockAssistant),
        Some("Unlock")
    );
    assert_eq!(nav_label(UiMode::Simple, Screen::Flash), None);

    // Advanced lists every page of the original, and Home and Help.
    let advanced: Vec<Screen> = navigation(UiMode::Advanced)
        .into_iter()
        .flat_map(|group| group.entries)
        .map(|entry| entry.screen)
        .collect();
    for screen in Screen::ALL {
        let assistant = matches!(screen, Screen::UnlockAssistant | Screen::RestoreAssistant);
        assert_eq!(advanced.contains(&screen), !assistant, "{screen:?}");
    }
    assert_eq!(advanced[0], Screen::Home);

    // The switch takes the log of the mode with it, and is saved once.
    assert_eq!(state.command(Command::SetMode(UiMode::Advanced)), None);
    assert_eq!(
        state.preferences,
        Preferences {
            mode: UiMode::Advanced,
            show_log: true
        }
    );
    assert_eq!(state.take_preferences_change(), Some(state.preferences));
    assert_eq!(state.take_preferences_change(), None);
    state.command(Command::SetShowLog(false));
    assert!(!state.preferences.show_log);
    // The same mode again keeps the choice about the log.
    state.command(Command::SetMode(UiMode::Advanced));
    assert!(!state.preferences.show_log);
    state.command(Command::SetMode(UiMode::Simple));
    assert!(!state.preferences.show_log);
    state.command(Command::SetShowLog(true));
    assert!(state.preferences.show_log);
    assert!(state.take_preferences_change().is_some());
}

#[test]
fn the_preferences_survive_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("settings").join("wpi-gui.txt");

    let file = PreferencesFile::at(&path);
    assert_eq!(file.load(), Preferences::default());
    let mut state = AppState::with_preferences(true, file.load());
    state.command(Command::SetMode(UiMode::Advanced));
    state.command(Command::SetShowLog(false));
    file.save(state.take_preferences_change().unwrap()).unwrap();

    // A new start reads the same file.
    let again = PreferencesFile::at(&path);
    let restarted = AppState::with_preferences(true, again.load());
    assert_eq!(restarted.preferences.mode, UiMode::Advanced);
    assert!(!restarted.preferences.show_log);
    assert_eq!(restarted.screen, Screen::Home);

    // A damaged file is a first start, not an error.
    std::fs::write(&path, [0xFF, 0x00, 0x41]).unwrap();
    assert_eq!(again.load(), Preferences::default());
}

// ---------------------------------------------------------------------------
// Home
// ---------------------------------------------------------------------------

#[test]
fn home_tells_what_is_connected_and_what_can_start() {
    let none = with_phone(None);
    let page = none.home_page();
    assert_eq!(page.phone.headline, "No phone is connected.");
    assert!(
        page.phone
            .help
            .iter()
            .any(|line| line.contains("hold Volume up"))
    );
    assert!(
        page.phone
            .help
            .iter()
            .any(|line| line.contains("USB cable"))
    );
    let titles: Vec<&str> = page.tasks.iter().map(|task| task.title).collect();
    assert_eq!(
        titles,
        [
            "Unlock the boot loader",
            "Restore the boot loader",
            "Back up the phone",
            "Get firmware",
            "Advanced tools"
        ]
    );
    assert!(!page.tasks[0].ready);
    assert_eq!(page.tasks[0].status, "Connect a phone first.");
    // Firmware can be had without a phone.
    assert!(page.tasks[3].ready);
    assert_eq!(
        page.tasks[4].button.does,
        Does::Command(Command::SetMode(UiMode::Advanced))
    );

    let normal = with_phone(Some(DemoMode::Normal));
    let page = normal.home_page();
    assert_eq!(
        page.phone.headline,
        "Lumia 630 is connected. It is running Windows."
    );
    assert!(page.tasks[0].ready);
    assert_eq!(
        page.tasks[0].button.does,
        Does::Command(Command::Navigate(Screen::UnlockAssistant))
    );

    let flash = read(facts(true, true));
    let page = flash.home_page();
    assert!(page.phone.headline.ends_with("It is in flash mode."));
    assert!(
        page.phone
            .lines
            .contains(&"The boot loader is locked.".to_owned())
    );
    // Nothing more is said about a phone that every task can start with.
    assert!(page.phone.help.is_empty());
    assert!(page.phone.buttons.is_empty());
}

#[test]
fn home_leads_a_phone_that_only_takes_an_image_to_the_flash_page() {
    let to_windows = Command::Switch(Target::Mode(Mode::Normal));
    for mode in [Mode::SimpleIo, Mode::Ufp] {
        let mut state = with_lumia_in(mode);
        let page = state.home_page();
        assert_eq!(page.phone.help, TAKES_AN_IMAGE_HELP, "{mode:?}");
        let buttons: Vec<(&str, &Does)> = page
            .phone
            .buttons
            .iter()
            .map(|button| (button.label.as_str(), &button.does))
            .collect();
        assert_eq!(
            buttons,
            [
                (
                    "Flash page...",
                    &Does::Command(Command::Navigate(Screen::Flash))
                ),
                ("Start Windows", &Does::Command(to_windows.clone())),
            ],
            "{mode:?}"
        );
        // The button is one that the model takes.
        assert_eq!(
            state.command(to_windows.clone()),
            Some(Request::Switch(Target::Mode(Mode::Normal))),
            "{mode:?}"
        );
    }
}

#[test]
fn home_holds_back_the_tasks_that_have_no_way_to_their_mode() {
    for mode in [Mode::SimpleIo, Mode::Ufp] {
        let page = with_lumia_in(mode).home_page();
        // The unlock and the restore look at the phone in flash mode, and
        // there is no way to it from here.
        for task in &page.tasks[..2] {
            assert!(!task.ready, "{mode:?}: {}", task.title);
            assert_eq!(task.status, START_WINDOWS_FIRST);
        }
        // The backup asks for mass storage mode, which the phone is sent to.
        assert!(page.tasks[2].ready, "{mode:?}");
    }
}

// ---------------------------------------------------------------------------
// The checklist
// ---------------------------------------------------------------------------

#[test]
fn a_phone_that_cannot_go_to_flash_mode_is_sent_to_windows_first() {
    for mode in [Mode::SimpleIo, Mode::Ufp] {
        let mut state = with_lumia_in(mode);
        for task in [Task::Unlock, Task::Restore] {
            let lines = state.check_lines(task);
            let phone = &lines[0];
            assert_eq!(phone.item, CheckItem::Phone);
            assert_eq!(phone.state, LineState::Missing, "{mode:?}");
            assert!(
                phone.explanation.contains(&format!(
                    "It is {}. This assistant does not start from that mode",
                    mode_in_words(mode)
                )),
                "{}",
                phone.explanation
            );
            let buttons: Vec<(&str, &Does)> = phone
                .buttons
                .iter()
                .map(|button| (button.label.as_str(), &button.does))
                .collect();
            assert_eq!(
                buttons,
                [
                    (
                        "Start Windows",
                        &Does::Command(Command::Switch(Target::Mode(Mode::Normal)))
                    ),
                    (
                        "Flash page...",
                        &Does::Command(Command::Navigate(Screen::Flash))
                    ),
                ],
                "{mode:?}"
            );
            // The look at the phone waits for that, without the button that
            // reads: the phone could not follow.
            let read = &lines[1];
            assert_eq!(read.item, CheckItem::PhoneRead);
            assert_eq!(read.state, LineState::Unknown, "{mode:?}");
            assert_eq!(read.explanation, START_WINDOWS_FIRST);
            assert!(read.buttons.is_empty(), "{:?}", read.buttons);
        }
        // And nothing is asked of it.
        assert_eq!(state.command(Command::Page(PageCommand::ReadPhone)), None);

        // A phone that was read before and is found in this mode: the first
        // line still holds the work back.
        state.command(Command::Navigate(Screen::UnlockAssistant));
        state.apply(Event::RawAccess(Ok(())));
        state.apply(Event::UnlockFacts(Box::new(facts(true, true))));
        let AssistantBody::Check(check) = state.assistant_page(Task::Unlock).body else {
            panic!("not the check");
        };
        assert!(!check.ready, "{mode:?}: {check:#?}");
        assert_eq!(check.summary, "One line above is not done yet.");
        assert_eq!(check.lines[1].state, LineState::Done, "{mode:?}");
        assert!(!button(&check.lines[1], "Read again").enabled);
    }
    // A phone that has a way is read as before.
    let mut state = with_phone(Some(DemoMode::Normal));
    assert_eq!(
        state.command(Command::Page(PageCommand::ReadPhone)),
        Some(Request::ReadUnlockFacts)
    );
}

#[test]
fn without_a_phone_every_line_waits_for_one() {
    let state = with_phone(None);
    let lines = state.check_lines(Task::Unlock);
    let states: Vec<(CheckItem, LineState)> =
        lines.iter().map(|line| (line.item, line.state)).collect();
    assert_eq!(
        states,
        [
            (CheckItem::Phone, LineState::Missing),
            (CheckItem::PhoneRead, LineState::Unknown),
            (CheckItem::DiskAccess, LineState::Unknown),
            (CheckItem::StockFfu, LineState::Unknown),
            (CheckItem::DonorFfu, LineState::Unknown),
            (CheckItem::EmergencyFiles, LineState::Unknown),
        ]
    );
    assert!(lines[0].explanation.contains("USB cable"));
    // The emergency files are not waited for before it is known whether
    // the phone needs them.
    assert!(!lines[5].required);
    let page = state.assistant_page(Task::Unlock);
    let AssistantBody::Check(check) = page.body else {
        panic!("not the check");
    };
    assert!(!check.ready);
    assert!(!check.next.enabled);
    assert!(page.steps[0].current);
    // Simple mode has no link to the page of the original.
    assert!(page.advanced.is_none());
}

#[test]
fn a_phone_that_appears_is_checked_and_read_on_request() {
    let bus = bus();
    let mut state = AppState::new(true);
    assert_eq!(
        state.command(Command::Navigate(Screen::UnlockAssistant)),
        Some(Request::CheckRawAccess)
    );
    assert_eq!(state.raw_access, RawAccess::Checking);
    assert_eq!(
        line(&state, Task::Unlock, CheckItem::DiskAccess).state,
        LineState::Checking
    );
    // Opening it again does not check again.
    assert_eq!(
        state.command(Command::Navigate(Screen::UnlockAssistant)),
        None
    );

    // The phone is plugged in while the assistant is open.
    bus.plug("USB 1", DemoLumia::new(DemoConfig::default()));
    for event in engine_events(&bus, |engine| engine.poll()) {
        state.apply(event);
    }
    let phone = line(&state, Task::Unlock, CheckItem::Phone);
    assert_eq!(phone.state, LineState::Done);
    assert_eq!(phone.explanation, "Lumia 630. It is running Windows.");

    let read_line = line(&state, Task::Unlock, CheckItem::PhoneRead);
    assert_eq!(read_line.state, LineState::Missing);
    let request = click(&mut state, button(&read_line, "Read the phone"));
    assert_eq!(request, Some(Request::ReadUnlockFacts));

    state.apply(Event::Started {
        title: READING_TITLE.to_owned(),
    });
    assert_eq!(
        line(&state, Task::Unlock, CheckItem::PhoneRead).state,
        LineState::Checking
    );
    state.apply(Event::UnlockFacts(Box::new(facts(true, true))));
    state.apply(Event::Finished(
        Outcome::success("The phone was read.").quietly(),
    ));
    let read_line = line(&state, Task::Unlock, CheckItem::PhoneRead);
    assert_eq!(read_line.state, LineState::Done);
    assert!(
        read_line
            .explanation
            .starts_with("Bootloader Spec B, platform")
    );
}

#[test]
fn the_disk_line_follows_the_check_and_the_mounted_folder() {
    let mut state = read(facts(true, true));
    let disk = line(&state, Task::Unlock, CheckItem::DiskAccess);
    assert_eq!(disk.state, LineState::Unknown);
    assert_eq!(
        click(&mut state, button(&disk, "Check")),
        Some(Request::CheckRawAccess)
    );
    assert_eq!(
        line(&state, Task::Unlock, CheckItem::DiskAccess).state,
        LineState::Checking
    );
    // A second click while it runs asks for nothing.
    assert_eq!(state.command(Command::CheckDiskAccess), None);

    let mut refused = state.clone();
    refused.apply(Event::RawAccess(Err(
        "access to /dev/rdisk0 was denied".to_owned()
    )));
    let disk = line(&refused, Task::Unlock, CheckItem::DiskAccess);
    assert_eq!(disk.state, LineState::Missing);
    // The hint is said once, and the disk of this computer is not named.
    assert_eq!(
        disk.explanation,
        if cfg!(target_os = "macos") {
            // The backend has administrator rights there already.
            DISK_NEEDS_FULL_ACCESS.to_owned()
        } else {
            format!(
                "In mass storage mode the phone shows up as a disk, but this program may not \
                 open disks without administrator rights. Close the program and {}.",
                wpi_storage::access_hint()
            )
        }
    );
    let labels: Vec<&str> = disk.buttons.iter().map(|b| b.label.as_str()).collect();
    assert_eq!(labels, ["Check again"]);
    assert_eq!(
        click(&mut refused, button(&disk, "Check again")),
        Some(Request::CheckRawAccess)
    );

    // A front end that can get administrator rights offers them.
    let mut elevating = state.clone();
    elevating.can_elevate = true;
    elevating.apply(Event::RawAccess(Err(
        "access to /dev/rdisk0 was denied".to_owned()
    )));
    let disk = line(&elevating, Task::Unlock, CheckItem::DiskAccess);
    assert_eq!(disk.state, LineState::Missing);
    assert_eq!(
        disk.explanation,
        "In mass storage mode the phone shows up as a disk, but this program may not open disks \
         without administrator rights. \"Use administrator rights...\" restarts the part of this \
         program that talks to the phone with administrator rights."
    );
    let labels: Vec<&str> = disk.buttons.iter().map(|b| b.label.as_str()).collect();
    assert_eq!(labels, ["Use administrator rights...", "Check again"]);
    assert_eq!(disk.buttons[0].does, Does::UseAdministratorRights);
    assert!(disk.buttons[0].enabled);

    state.apply(Event::RawAccess(Ok(())));
    assert_eq!(
        line(&state, Task::Unlock, CheckItem::DiskAccess).state,
        LineState::Done
    );

    let mut mounted = read(facts(true, true));
    mounted.command(Command::Page(PageCommand::ChooseMounted(Some(
        PathBuf::from("mnt"),
    ))));
    let disk = line(&mounted, Task::Unlock, CheckItem::DiskAccess);
    assert_eq!(disk.state, LineState::NotNeeded);
    assert!(!disk.required);

    // Spec A opens no disk unless an engineering SBL3 is flashed.
    let spec_a = read(facts(false, true));
    assert_eq!(
        line(&spec_a, Task::Unlock, CheckItem::DiskAccess).state,
        LineState::NotNeeded
    );
}

#[test]
fn every_state_of_the_firmware_lines() {
    // Everything in the repository.
    let full = read(facts(true, true));
    let stock = line(&full, Task::Unlock, CheckItem::StockFfu);
    assert_eq!(stock.state, LineState::Done);
    assert!(stock.explanation.ends_with("found on this computer."));
    assert!(stock.buttons.is_empty());
    assert_eq!(
        line(&full, Task::Unlock, CheckItem::DonorFfu).state,
        LineState::NotNeeded
    );
    assert_eq!(
        line(&full, Task::Unlock, CheckItem::EmergencyFiles).state,
        LineState::Done
    );

    // Nothing in the repository, and the product type not known.
    let mut empty = read(facts(true, false));
    let stock = line(&empty, Task::Unlock, CheckItem::StockFfu);
    assert_eq!(stock.state, LineState::Missing);
    assert!(!button(&stock, "Download from LumiaDB").enabled);
    assert_eq!(
        button(&stock, "Choose a file...").does,
        Does::Choose(FileChoice::Profile)
    );
    assert!(stock.explanation.contains("product type"));
    assert_eq!(
        line(&empty, Task::Unlock, CheckItem::DonorFfu).state,
        LineState::Unknown
    );
    let emergency = line(&empty, Task::Unlock, CheckItem::EmergencyFiles);
    assert_eq!(emergency.state, LineState::Missing);
    assert!(!emergency.required);

    // With the product type, the partial download of everything the
    // unlock needs.
    empty.command(Command::Page(PageCommand::Lumiadb(
        LumiadbCommand::SetProductType("RM-976".to_owned()),
    )));
    let stock = line(&empty, Task::Unlock, CheckItem::StockFfu);
    let request = click(&mut empty, button(&stock, "Download from LumiaDB"));
    assert!(
        matches!(
            &request,
            Some(Request::Lumiadb(LumiadbRequest::All { partial: true, product_type, .. }))
                if product_type == "RM-976"
        ),
        "{request:?}"
    );
    let stock = line(&empty, Task::Unlock, CheckItem::StockFfu);
    assert_eq!(stock.state, LineState::Checking);
    assert!(!button(&stock, "Download from LumiaDB").enabled);

    // A file the user chose: read, then for this phone or not.
    let mut chosen = read(facts(true, false));
    let path = PathBuf::from("mine.ffu");
    assert!(matches!(
        chosen.command(Command::Page(PageCommand::ChooseProfile(path.clone()))),
        Some(Request::CheckUnlockFfu { .. })
    ));
    assert_eq!(
        line(&chosen, Task::Unlock, CheckItem::StockFfu).state,
        LineState::Checking
    );
    // While the support of its Windows is not known, neither is the donor.
    assert_eq!(
        line(&chosen, Task::Unlock, CheckItem::DonorFfu).state,
        LineState::Unknown
    );
    let mut other = chosen.clone();
    other.apply(Event::UnlockFfu(Box::new(FfuCheck {
        path: path.clone(),
        fits: Ok(false),
        supported: Ok(true),
        complete: false,
    })));
    let stock = line(&other, Task::Unlock, CheckItem::StockFfu);
    assert_eq!(stock.state, LineState::Missing);
    assert!(stock.explanation.contains("another phone"));

    chosen.apply(Event::UnlockFfu(Box::new(FfuCheck {
        path,
        fits: Ok(true),
        supported: Ok(false),
        complete: true,
    })));
    assert_eq!(
        line(&chosen, Task::Unlock, CheckItem::StockFfu).state,
        LineState::Done
    );
    // Windows Phone 8.1 needs a donor.
    let donor = line(&chosen, Task::Unlock, CheckItem::DonorFfu);
    assert_eq!(donor.state, LineState::Missing);
    assert!(donor.explanation.contains("older than Windows 10 Mobile"));
    let request = click(&mut chosen, button(&donor, "Download from LumiaDB"));
    assert_eq!(
        request,
        Some(Request::Lumiadb(LumiadbRequest::Donor { spec_b: true }))
    );
    assert_eq!(
        line(&chosen, Task::Unlock, CheckItem::DonorFfu).state,
        LineState::Checking
    );
    // Only one search at a time.
    assert_eq!(chosen.command(Command::Page(PageCommand::FindDonor)), None);
    chosen.apply(Event::Lumiadb(LumiadbEvent::Donor(
        DonorSearch::Downloading {
            name: "RM1104_demo.ffu".to_owned(),
            done: 1 << 20,
            total: 4 << 20,
        },
    )));
    let donor = line(&chosen, Task::Unlock, CheckItem::DonorFfu);
    assert_eq!(donor.fraction, Some(0.25));
    assert_eq!(
        donor.progress_text.as_deref(),
        Some("Downloading the needed part of RM1104_demo.ffu: 1 of 4 MB")
    );
    chosen.apply(Event::Lumiadb(LumiadbEvent::Donor(DonorSearch::Failed(
        wpi_lumiadb::donor::NONE_FOUND_TEXT.to_owned(),
    ))));
    let donor = line(&chosen, Task::Unlock, CheckItem::DonorFfu);
    assert_eq!(donor.state, LineState::Missing);
    assert_eq!(
        donor.progress_text.as_deref(),
        Some(wpi_lumiadb::donor::NONE_FOUND_TEXT)
    );
    assert!(button(&donor, "Download from LumiaDB").enabled);

    // Spec A: the loaders, unless the boot loader takes unsigned data.
    let mut spec_a = read(facts(false, true));
    let loaders = line(&spec_a, Task::Unlock, CheckItem::EmergencyFiles);
    assert_eq!(loaders.state, LineState::Missing);
    assert!(loaders.required);
    assert_eq!(
        button(&loaders, "Choose a folder...").does,
        Does::Choose(FileChoice::Loaders)
    );
    // They come with the firmware download.
    assert_eq!(
        button(&loaders, "Download from LumiaDB").does,
        Does::Command(Command::Page(PageCommand::DownloadStockFfu))
    );
    // The folder that the download filled is taken, until the user
    // chooses another.
    let found = read(UnlockFacts {
        loaders: Some(PathBuf::from("repo/RM-825")),
        ..facts(false, true)
    });
    let line_found = line(&found, Task::Unlock, CheckItem::EmergencyFiles);
    assert_eq!(line_found.state, LineState::Done);
    assert!(
        line_found
            .explanation
            .ends_with(", from the download folder."),
        "{}",
        line_found.explanation
    );
    assert!(line_found.buttons.is_empty());
    assert_eq!(found.loaders(), Some(&PathBuf::from("repo/RM-825")));
    spec_a.command(Command::Page(PageCommand::ChooseLoaders(PathBuf::from(
        "loaders",
    ))));
    assert_eq!(
        line(&spec_a, Task::Unlock, CheckItem::EmergencyFiles).state,
        LineState::Done
    );
    let open = read(UnlockFacts {
        boot_loader_unlocked: true,
        ..facts(false, true)
    });
    assert!(
        open.check_lines(Task::Unlock)
            .iter()
            .all(|line| line.item != CheckItem::EmergencyFiles)
    );
    // The restore of Spec B neither needs a donor nor emergency files.
    let items: Vec<CheckItem> = full
        .check_lines(Task::Restore)
        .iter()
        .map(|line| line.item)
        .collect();
    assert_eq!(
        items,
        [
            CheckItem::Phone,
            CheckItem::PhoneRead,
            CheckItem::DiskAccess,
            CheckItem::StockFfu
        ]
    );
}

/// A phone whose unlock stopped between its two flashes has BACKUP_EFIESP,
/// which the original takes for a phone that was unlocked before. The check
/// says what it is, and the boot loader does not count as unlocked.
#[test]
fn an_unlock_that_stopped_half_way_is_named_in_the_check() {
    let stopped = read(UnlockFacts {
        already_unlocked: true,
        unlock_stopped: true,
        ..facts(true, true)
    });
    let phone = line(&stopped, Task::Unlock, CheckItem::PhoneRead);
    assert!(
        phone
            .explanation
            .ends_with("An earlier unlock of this phone stopped half way."),
        "{}",
        phone.explanation
    );
    assert!(!phone.explanation.contains("unlocked before"));
    assert_eq!(
        stopped.boot_loader_line(),
        "An unlock of the boot loader stopped half way."
    );

    let before = read(UnlockFacts {
        already_unlocked: true,
        ..facts(true, true)
    });
    let phone = line(&before, Task::Unlock, CheckItem::PhoneRead);
    assert!(
        phone
            .explanation
            .ends_with("The phone was unlocked before."),
        "{}",
        phone.explanation
    );
    assert_eq!(before.boot_loader_line(), "The boot loader is unlocked.");

    // An older phone that this tool unlocked with its own SBL3: the check
    // says that it has no root access, and the root access page does not
    // start (the Lumia 820 of 2026-12-15).
    let mut older = read(UnlockFacts {
        already_unlocked: true,
        boot_loader_unlocked: true,
        ..facts(false, true)
    });
    let phone = line(&older, Task::Unlock, CheckItem::PhoneRead);
    assert!(
        phone.explanation.ends_with(&format!(
            "The phone was unlocked before. {}",
            wpi_app::content::UNLOCKED_WITHOUT_ENGINEERING_SBL3
        )),
        "{}",
        phone.explanation
    );
    let root_start = |state: &AppState| {
        let mut state = state.clone();
        state.command(Command::Navigate(Screen::EnableRootAccess));
        wpi_app::ui::frame(&state)
            .page
            .cards
            .iter()
            .flat_map(|card| &card.items)
            .filter_map(|item| match item {
                wpi_app::ui::Item::Buttons(row) => Some(row.buttons.clone()),
                _ => None,
            })
            .flatten()
            .find(|button| button.label == "Unlock phone")
            .expect("the start button")
    };
    let start = root_start(&older);
    assert!(!start.enabled);
    assert_eq!(
        start.why_disabled.as_deref(),
        Some(wpi_app::content::NO_ROOT_ON_THIS_PHONE)
    );
    // With an engineering SBL3 it has root access.
    older.unlock.facts.as_mut().unwrap().engineering_sbl3 = true;
    let phone = line(&older, Task::Unlock, CheckItem::PhoneRead);
    assert!(
        phone
            .explanation
            .ends_with("The phone was unlocked before.")
    );
    assert_ne!(
        root_start(&older).why_disabled.as_deref(),
        Some(wpi_app::content::NO_ROOT_ON_THIS_PHONE)
    );
}

// ---------------------------------------------------------------------------
// Downloads that end
// ---------------------------------------------------------------------------

/// The state and a worker with the demo host, joined the way the window
/// joins them, the requests that events give rise to included.
struct Rig {
    state: AppState,
    worker: Worker<SimBus>,
    _folder: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let (host, hosts) = firmware::host(None);
        let client: Arc<dyn HttpClient> = Arc::new(host);
        let bus = bus();
        let environment =
            Environment::simulated(&bus, Disks::none(), Settings::in_memory(Config::default()))
                .with_downloads(Downloads::with(client, hosts, folder.path()));
        Rig {
            state: AppState::new(true),
            worker: Worker::spawn_with(bus, environment, None, || {}),
            _folder: folder,
        }
    }

    fn send(&mut self, request: Option<Request>) {
        if let Some(request) = request {
            self.worker.send(request);
        }
    }

    fn until(&mut self, what: &str, done: impl Fn(&AppState) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !done(&self.state) {
            assert!(Instant::now() < deadline, "waited too long for {what}");
            if let Some(event) = self.worker.next_event(Duration::from_millis(50)) {
                self.state.apply(event);
                for request in self.state.take_requests() {
                    self.worker.send(request);
                }
            }
        }
    }
}

#[test]
fn the_checklist_follows_the_downloads_it_started() {
    let mut rig = Rig::new();
    rig.state
        .apply(Event::UnlockFacts(Box::new(facts(true, false))));
    rig.state.command(Command::Page(PageCommand::Lumiadb(
        LumiadbCommand::SetProductType("RM-976".to_owned()),
    )));
    rig.state.command(Command::Page(PageCommand::Lumiadb(
        LumiadbCommand::SetProductCode("059V1R8".to_owned()),
    )));
    let request = rig
        .state
        .command(Command::Page(PageCommand::DownloadStockFfu));
    rig.send(request);

    // The partial FFU lands in the repository, which is looked at again
    // for the phone: the line is done by itself.
    rig.until("the stock firmware", |state| {
        line(state, Task::Unlock, CheckItem::StockFfu).state == LineState::Done
    });
    let facts = rig.state.unlock.facts.clone().unwrap();
    assert!(
        facts
            .profile_ffu
            .as_ref()
            .is_some_and(|path| path.to_string_lossy().contains("RM976_3058"))
    );
    // Windows Phone 8.1: a donor is needed.
    assert_eq!(facts.profile_supported, Some(false));
    assert_eq!(
        line(&rig.state, Task::Unlock, CheckItem::DonorFfu).state,
        LineState::Missing
    );

    let request = rig.state.command(Command::Page(PageCommand::FindDonor));
    rig.send(request);
    rig.until("the donor", |state| {
        line(state, Task::Unlock, CheckItem::DonorFfu).state == LineState::Done
    });
    assert!(matches!(rig.state.lumiadb.donor, DonorSearch::Found(_)));
    let donor = rig.state.unlock.facts.as_ref().unwrap().donor_ffu.clone();
    assert!(
        donor.is_some_and(|path| path.to_string_lossy().contains("RM1104")),
        "{:?}",
        rig.state.unlock.facts
    );
    rig.worker.stop();
}

#[test]
fn the_advanced_page_links_start_the_same_downloads() {
    let mut state = read(facts(true, false));
    let link = state.firmware_link(false);
    assert_eq!(link.button.label, FIND_ON_LUMIADB);
    assert_eq!(
        link.button.does,
        Does::Command(Command::Page(PageCommand::DownloadStockFfu))
    );
    let donor = state.firmware_link(true);
    assert_eq!(
        click(&mut state, &donor.button),
        Some(Request::Lumiadb(LumiadbRequest::Donor { spec_b: true }))
    );
    let donor = state.firmware_link(true);
    assert!(!donor.button.enabled);
    assert_eq!(
        donor.status.as_deref(),
        Some("Looking on LumiaDB for an FFU-image with a supported OS-version...")
    );
    // Without a phone that was read, the donor cannot be chosen.
    assert!(!AppState::new(true).firmware_link(true).button.enabled);
}

// ---------------------------------------------------------------------------
// Confirm, Working, Done and Failed
// ---------------------------------------------------------------------------

fn ready() -> AppState {
    let mut state = read(facts(true, true));
    state.command(Command::Navigate(Screen::UnlockAssistant));
    state.apply(Event::RawAccess(Ok(())));
    state
}

#[test]
fn a_phone_unlocked_before_is_unlocked_again_only_on_purpose() {
    // The Lumia 820 of 2026-12-15: Spec A, unlocked with its own SBL3.
    let mut state = read(UnlockFacts {
        already_unlocked: true,
        boot_loader_unlocked: true,
        ..facts(false, true)
    });
    state.command(Command::Navigate(Screen::UnlockAssistant));
    state.apply(Event::RawAccess(Ok(())));
    let AssistantBody::Check(check) = state.assistant_page(Task::Unlock).body else {
        panic!("not the check");
    };
    assert!(check.ready, "{check:#?}");
    assert_eq!(
        check.summary,
        format!(
            "{} {}",
            wpi_app::content::UNLOCKED_ALREADY,
            wpi_app::content::UNLOCK_AGAIN_SAME_SBL3
        )
    );
    assert_eq!(check.next.label, "Unlock again anyway");
    assert!(check.next.enabled);

    // With an engineering SBL3 chosen, unlocking again changes something.
    let mut with_sbl3 = state.clone();
    with_sbl3.unlock.sbl3 = Some(PathBuf::from("engineering-sbl3.bin"));
    let AssistantBody::Check(check) = with_sbl3.assistant_page(Task::Unlock).body else {
        panic!("not the check");
    };
    assert_eq!(check.summary, wpi_app::content::UNLOCKED_ALREADY);

    // The confirmation says it at the top.
    assistant(&mut state, AssistantCommand::Continue);
    let AssistantBody::Confirm(confirm) = state.assistant_page(Task::Unlock).body else {
        panic!("not the confirmation");
    };
    assert!(
        confirm
            .no_return
            .starts_with("The boot loader is unlocked already, and this unlocks it again. Step"),
        "{}",
        confirm.no_return
    );

    // A first unlock reads as before.
    let AssistantBody::Check(check) = ready().assistant_page(Task::Unlock).body else {
        panic!("not the check");
    };
    assert_eq!(check.next.label, "Continue");
}

#[test]
fn the_confirmation_wants_the_tick_and_sends_what_the_page_sends() {
    let mut state = ready();
    let AssistantBody::Check(check) = state.assistant_page(Task::Unlock).body else {
        panic!("not the check");
    };
    assert!(check.ready, "{check:#?}");
    assert_eq!(assistant(&mut state, AssistantCommand::Continue), None);
    assert_eq!(state.assistant.stage, Stage::Confirm);

    let AssistantBody::Confirm(confirm) = state.assistant_page(Task::Unlock).body else {
        panic!("not the confirmation");
    };
    assert_eq!(confirm.happens.len(), 4);
    assert!(
        confirm
            .no_return
            .starts_with(&format!("Step {POINT_OF_NO_EASY_RETURN} is the point"))
    );
    assert!(
        confirm
            .way_back
            .iter()
            .any(|line| line.contains("only a few real phones"))
    );
    assert!(!confirm.start.enabled);
    assert_eq!(
        confirm.start_blocked,
        Some("Tick \"I have read this\" first.")
    );

    // Unticked, Start does nothing.
    assert_eq!(assistant(&mut state, AssistantCommand::Start), None);
    assert_eq!(state.assistant.stage, Stage::Confirm);

    // The request of the page, through its own question.
    let mut page = state.clone();
    page.command(Command::Page(PageCommand::StartUnlock));
    let from_page = page.command(Command::Confirm).expect("the page unlocks");

    assistant(&mut state, AssistantCommand::SetRead(true));
    let AssistantBody::Confirm(confirm) = state.assistant_page(Task::Unlock).body else {
        panic!("not the confirmation");
    };
    assert!(confirm.start.enabled);
    let from_assistant = assistant(&mut state, AssistantCommand::Start).expect("it starts");
    assert_eq!(from_assistant, from_page);
    assert!(matches!(from_assistant, Request::UnlockBootloader(_)));
    assert_eq!(state.assistant.stage, Stage::Working);
    // No question of the page is left open.
    assert!(state.confirmation.is_none());

    // The restore assistant sends what the Restore page sends.
    let mut restore = read(facts(true, true));
    restore.command(Command::Navigate(Screen::RestoreAssistant));
    restore.apply(Event::RawAccess(Ok(())));
    let mut page = restore.clone();
    page.command(Command::Page(PageCommand::StartRestore));
    let from_page = page.command(Command::Confirm).expect("the page restores");
    assistant(&mut restore, AssistantCommand::Continue);
    assistant(&mut restore, AssistantCommand::SetRead(true));
    assert_eq!(
        assistant(&mut restore, AssistantCommand::Start),
        Some(from_page)
    );
}

fn working() -> AppState {
    let mut state = ready();
    assistant(&mut state, AssistantCommand::Continue);
    assistant(&mut state, AssistantCommand::SetRead(true));
    assistant(&mut state, AssistantCommand::Start).expect("it starts");
    state.apply(Event::Started {
        title: "Unlocking bootloader...".to_owned(),
    });
    state
}

#[test]
fn the_work_is_told_in_steps() {
    let mut state = working();
    let AssistantBody::Working(step) = state.assistant_page(Task::Unlock).body else {
        panic!("not working");
    };
    assert_eq!(step.step_line, "Step 1 of 4");
    state.apply(Event::Step("Enabling Test Signing".to_owned()));
    state.apply(Event::Progress { done: 1, total: 4 });
    state.apply(Event::ManualReset(
        "Reboot the phone by pressing and holding the power-button.".to_owned(),
    ));
    let AssistantBody::Working(step) = state.assistant_page(Task::Unlock).body else {
        panic!("not working");
    };
    assert_eq!(step.step_line, "Step 2 of 4");
    assert_eq!(step.said.as_deref(), Some("Enabling Test Signing"));
    assert_eq!(step.fraction, Some(0.25));
    assert!(step.do_now.is_some());
    assert!(step.rules.iter().any(|rule| rule.contains("Do not unplug")));
    // A line that is not known keeps the step.
    state.apply(Event::Step("Something new".to_owned()));
    assert_eq!(state.assistant.phase, 2);
}

#[test]
fn the_end_says_what_the_phone_is_and_what_to_do() {
    let mut done = working();
    done.apply(Event::Finished(Outcome::success("Bootloader unlocked!")));
    assert_eq!(done.assistant.stage, Stage::Finished);
    // The assistant shows the result: no window over it.
    assert_eq!(done.activity, wpi_app::model::Activity::Idle);
    let AssistantBody::Finished(end) = done.assistant_page(Task::Unlock).body else {
        panic!("not finished");
    };
    assert!(end.success);
    assert_eq!(end.headline, "The boot loader is unlocked.");
    assert_eq!(end.said, ["Bootloader unlocked!"]);
    assert!(end.changed.is_none());
    assert!(end.next.iter().any(|line| line.contains("root access")));
    let labels: Vec<&str> = end.buttons.iter().map(|b| b.label.as_str()).collect();
    assert!(labels.contains(&"Enable root access..."));
    assert!(labels.contains(&"Back to Home"));

    // An older phone unlocked with its own SBL3 has no mass storage mode,
    // so it is not sent to root access.
    let mut spec_a = done.clone();
    spec_a.assistant.spec_b = false;
    spec_a.unlock.sbl3 = None;
    let AssistantBody::Finished(end) = spec_a.assistant_page(Task::Unlock).body else {
        panic!("not finished");
    };
    assert!(
        end.next
            .contains(&wpi_app::content::ROOT_NEEDS_ENGINEERING_SBL3)
    );
    assert!(
        !end.buttons
            .iter()
            .any(|button| button.label == "Enable root access...")
    );
    // With an engineering SBL3 it has.
    spec_a.unlock.sbl3 = Some(PathBuf::from("engineering-sbl3.bin"));
    let AssistantBody::Finished(end) = spec_a.assistant_page(Task::Unlock).body else {
        panic!("not finished");
    };
    assert!(
        end.buttons
            .iter()
            .any(|button| button.label == "Enable root access...")
    );

    // Stopped before the first change.
    let mut early = working();
    early.apply(Event::Finished(
        Outcome::failure("Nothing was changed on the phone").with_detail("No access"),
    ));
    let AssistantBody::Finished(end) = early.assistant_page(Task::Unlock).body else {
        panic!("not finished");
    };
    assert!(!end.success);
    assert_eq!(end.headline, "The unlock did not finish.");
    assert!(
        end.changed
            .as_deref()
            .is_some_and(|text| text.starts_with("Nothing on the phone was changed"))
    );
    assert_eq!(end.said, ["Nothing was changed on the phone", "No access"]);

    // Stopped after it.
    let mut late = working();
    late.apply(Event::Step("Create backup partition...".to_owned()));
    late.apply(Event::Finished(Outcome::failure(
        "Failed to unlock the bootloader",
    )));
    let AssistantBody::Finished(end) = late.assistant_page(Task::Unlock).body else {
        panic!("not finished");
    };
    let changed = end.changed.unwrap();
    assert!(changed.contains("step 3 of 4"), "{changed}");
    assert!(changed.contains("The phone was changed"));
    assert!(end.next.iter().any(|line| line.contains("stock FFU")));
    let labels: Vec<&str> = end.buttons.iter().map(|b| b.label.as_str()).collect();
    assert_eq!(labels, ["Copy the log", "Check again", "Back to Home"]);
    assert_eq!(end.buttons[0].does, Does::CopyLog);

    // Back to the check, then Home.
    assistant(&mut late, AssistantCommand::Again);
    assert_eq!(late.assistant.stage, Stage::Check);
    assistant(&mut done, AssistantCommand::Close);
    assert_eq!(done.screen, Screen::Home);
    assert_eq!(done.assistant.stage, Stage::Check);

    // On another page the result is shown as for every operation.
    let mut elsewhere = working();
    elsewhere.command(Command::Navigate(Screen::Home));
    elsewhere.apply(Event::Finished(Outcome::failure("Failed")));
    assert!(matches!(
        elsewhere.activity,
        wpi_app::model::Activity::Done(_)
    ));
    assert_eq!(elsewhere.assistant.stage, Stage::Finished);

    // The texts of the restore.
    let mut restore = read(facts(true, true));
    restore.command(Command::Navigate(Screen::RestoreAssistant));
    restore.apply(Event::RawAccess(Ok(())));
    assistant(&mut restore, AssistantCommand::Continue);
    assistant(&mut restore, AssistantCommand::SetRead(true));
    assistant(&mut restore, AssistantCommand::Start).unwrap();
    restore.apply(Event::Started {
        title: "Restoring bootloader...".to_owned(),
    });
    restore.apply(Event::Finished(Outcome::success("Bootloader restored")));
    let AssistantBody::Finished(end) = restore.assistant_page(Task::Restore).body else {
        panic!("not finished");
    };
    assert_eq!(end.headline, "The boot loader is restored.");
}
