//! Every screen in every state is drawn without a window, and checked for
//! panics and for widgets without an accessible name. The screens are also
//! rendered to PNG files under `target/agent-wpi-gui/screenshots/` when a
//! graphics adapter can be found, to be looked at.

mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use wpi_core::sim::{EndlessWait, SimBus};
use wpi_gui::demo::{DemoConfig, DemoLumia, DemoMode};
use wpi_gui::model::{
    Activity, AppState, Busy, Command, Engine, Event, Outcome, Request, Screen, Severity, Sink,
    UiMode,
};
use wpi_gui::view::{self, Action, ViewState};

struct Shown {
    state: AppState,
    view: ViewState,
    actions: Vec<Action>,
}

fn harness(state: AppState, size: [f32; 2], theme: egui::Theme) -> Harness<'static, Shown> {
    Harness::builder()
        .with_size(size)
        .with_theme(theme)
        .build_ui_state(
            |ui, shown: &mut Shown| {
                let actions = view::show(ui, &shown.state, &mut shown.view);
                shown.actions.extend(actions);
            },
            Shown {
                state,
                view: ViewState {
                    demo: true,
                    ..ViewState::default()
                },
                actions: Vec::new(),
            },
        )
}

fn screenshots() -> PathBuf {
    let folder =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/agent-wpi-gui/screenshots");
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// Draws a state a few frames long, and saves a picture of it when the
/// machine can render one.
/// The graphics driver of the test machine crashed when several tests
/// rendered at the same time, so they take turns.
static RENDERING: Mutex<()> = Mutex::new(());

fn draw(name: &str, state: AppState, size: [f32; 2], theme: egui::Theme) -> Vec<Action> {
    let _turn = RENDERING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut harness = harness(state, size, theme);
    // Spinners ask for frames all the time, so a fixed number is run.
    harness.run_steps(4);
    if std::env::var_os("WPI_GUI_NO_SCREENSHOTS").is_none() {
        match harness.render() {
            Ok(image) => image
                .save(screenshots().join(format!("{name}.png")))
                .unwrap(),
            Err(error) => eprintln!("{name}: no picture, the screen cannot be rendered: {error}"),
        }
    }
    std::mem::take(&mut harness.state_mut().actions)
}

const WIDE: [f32; 2] = [1000.0, 720.0];
const NARROW: [f32; 2] = [460.0, 640.0];
/// For the long pages, so that their buttons at the bottom are in the picture.
const TALL: [f32; 2] = [1000.0, 1800.0];
/// The same for a narrow window, where the pages are longer still.
const NARROW_TALL: [f32; 2] = [460.0, 2400.0];

fn sim_bus() -> SimBus {
    let bus = SimBus::new();
    bus.on_endless_wait(EndlessWait::GiveUp);
    bus
}

/// A state in Advanced mode, with the log: the pages of the original, as
/// they were drawn before Simple mode came.
fn advanced() -> AppState {
    let mut state = AppState::new(true);
    state.command(Command::SetMode(UiMode::Advanced));
    state
}

/// The state that the screens show for a demo phone in `start` mode, built
/// from what the engine really reports about it, in Advanced mode.
fn with_phone(start: Option<DemoMode>, screen: Screen) -> (AppState, SimBus) {
    let bus = sim_bus();
    if let Some(start) = start {
        bus.plug(
            "USB 1",
            DemoLumia::new(DemoConfig {
                start,
                ..DemoConfig::default()
            }),
        );
    }
    let events: Arc<Mutex<Vec<Event>>> = Arc::default();
    let record = Arc::clone(&events);
    let sink: Sink = Arc::new(move |event| record.lock().unwrap().push(event));
    let mut engine = Engine::new(bus.clone(), sink);
    engine.poll();
    let mut state = advanced();
    for event in events.lock().unwrap().drain(..) {
        state.apply(event);
    }
    state.command(Command::Navigate(screen));
    (state, bus)
}

fn phone_state(start: DemoMode, screen: Screen) -> AppState {
    with_phone(Some(start), screen).0
}

fn no_phone(screen: Screen) -> AppState {
    with_phone(None, screen).0
}

fn modes() -> [(DemoMode, &'static str); 6] {
    [
        (DemoMode::Normal, "normal"),
        (DemoMode::Label, "label"),
        (DemoMode::BootManager, "bootmgr"),
        (DemoMode::Flash, "flash"),
        (DemoMode::PhoneInfo, "phoneinfo"),
        (DemoMode::MassStorage, "massstorage"),
    ]
}

/// What the engine says about an FFU image, put into a state.
fn with_image(mut state: AppState, path: PathBuf, flash: bool) -> AppState {
    let command = if flash {
        Command::ChooseFlashImage(path.clone())
    } else {
        Command::ChooseDumpImage(path.clone())
    };
    let request = state.command(command).expect("the image is read");
    let events: Arc<Mutex<Vec<Event>>> = Arc::default();
    let record = Arc::clone(&events);
    let sink: Sink = Arc::new(move |event| record.lock().unwrap().push(event));
    let mut engine = Engine::new(sim_bus(), sink);
    engine.handle(request);
    for event in events.lock().unwrap().drain(..) {
        state.apply(event);
    }
    state
}

#[test]
fn the_disclaimer_comes_first_and_is_answered_with_the_keyboard() {
    let state = AppState::new(false);
    draw("disclaimer", state.clone(), WIDE, egui::Theme::Light);

    let mut harness = harness(state, WIDE, egui::Theme::Light);
    harness.run_steps(2);
    // The focus starts on "Continue".
    harness.key_press(egui::Key::Enter);
    harness.run_steps(2);
    assert!(
        harness
            .state()
            .actions
            .contains(&Action::Command(Command::AcceptDisclaimer)),
        "{:?}",
        harness.state().actions
    );

    let mut harness = harness_with_exit();
    harness.get_by_label("Exit").click();
    harness.run_steps(2);
    assert!(harness.state().actions.contains(&Action::Exit));
}

fn harness_with_exit() -> Harness<'static, Shown> {
    let mut harness = harness(AppState::new(false), WIDE, egui::Theme::Dark);
    harness.run_steps(2);
    harness
}

#[test]
fn the_text_screens_are_drawn() {
    for (screen, name) in [
        (Screen::GettingStarted, "getting-started"),
        (Screen::About, "about"),
    ] {
        draw(name, no_phone(screen), WIDE, egui::Theme::Light);
        draw(
            &format!("{name}-narrow"),
            no_phone(screen),
            NARROW,
            egui::Theme::Dark,
        );
    }
}

#[test]
fn the_info_screen_is_drawn_for_every_mode() {
    draw(
        "info-no-phone",
        no_phone(Screen::Info),
        WIDE,
        egui::Theme::Light,
    );
    for (mode, name) in modes() {
        let state = phone_state(mode, Screen::Info);
        assert!(state.info.is_some(), "{name}");
        draw(&format!("info-{name}"), state, WIDE, egui::Theme::Light);
    }
    draw(
        "info-normal-narrow-dark",
        phone_state(DemoMode::Normal, Screen::Info),
        NARROW,
        egui::Theme::Dark,
    );
}

#[test]
fn the_info_screen_offers_a_choice_of_two_phones_and_a_retry() {
    let bus = sim_bus();
    bus.plug("USB 1", DemoLumia::new(DemoConfig::default()));
    bus.plug(
        "USB 2",
        DemoLumia::new(DemoConfig {
            start: DemoMode::Flash,
            ..DemoConfig::default()
        }),
    );
    let events: Arc<Mutex<Vec<Event>>> = Arc::default();
    let record = Arc::clone(&events);
    let sink: Sink = Arc::new(move |event| record.lock().unwrap().push(event));
    let mut engine = Engine::new(bus.clone(), sink);
    engine.poll();
    let mut state = advanced();
    for event in events.lock().unwrap().drain(..) {
        state.apply(event);
    }
    // The start page is Home now; the list of phones is on Info.
    state.command(Command::Navigate(Screen::Info));
    let actions = draw("info-two-phones", state.clone(), WIDE, egui::Theme::Light);
    assert!(actions.is_empty());

    let mut harness = harness(state.clone(), WIDE, egui::Theme::Light);
    harness.run_steps(2);
    let buttons = harness.get_all_by_label("Use this phone").count();
    assert_eq!(buttons, 2);

    let mut failed = state;
    failed.apply(Event::ConnectFailed {
        device: failed.devices[0].clone(),
        error: "The phone did not answer.".to_owned(),
    });
    draw("info-failed", failed, WIDE, egui::Theme::Light);
}

#[test]
fn the_manual_mode_screen_is_drawn_for_every_mode() {
    draw(
        "manual-no-phone",
        no_phone(Screen::ManualMode),
        WIDE,
        egui::Theme::Light,
    );
    for (mode, name) in modes() {
        draw(
            &format!("manual-{name}"),
            phone_state(mode, Screen::ManualMode),
            WIDE,
            egui::Theme::Light,
        );
    }
}

#[test]
fn a_mode_switch_is_asked_for_with_a_click() {
    let state = phone_state(DemoMode::Normal, Screen::ManualMode);
    let mut harness = harness(state, WIDE, egui::Theme::Light);
    harness.run_steps(2);
    harness.get_by_label("Switch to Flash-mode").click();
    harness.run_steps(2);
    let actions = &harness.state().actions;
    assert!(
        actions.iter().any(|action| matches!(
            action,
            Action::Command(Command::Switch(wpi_gui::model::Target::Mode(
                wpi_core::Mode::Flash
            )))
        )),
        "{actions:?}"
    );
}

#[test]
fn an_operation_shows_its_progress_and_its_result() {
    let mut state = phone_state(DemoMode::Flash, Screen::Flash);
    state.apply(Event::Started {
        title: "Flashing original FFU...".to_owned(),
    });
    state.apply(Event::Step("Flashing original FFU...".to_owned()));
    state.apply(Event::Progress {
        done: 120,
        total: 300,
    });
    assert!(matches!(state.activity, Activity::Busy(Busy { .. })));
    draw("flash-busy", state.clone(), WIDE, egui::Theme::Light);
    draw(
        "flash-busy-narrow",
        state.clone(),
        NARROW,
        egui::Theme::Dark,
    );

    let mut done = state.clone();
    done.apply(Event::Finished(
        Outcome::success("Flash successful!").with_detail("The phone is restarting."),
    ));
    draw("result-success", done, WIDE, egui::Theme::Light);

    let mut failed = state;
    failed.apply(Event::Log(
        Severity::Warning,
        "The phone stopped answering.".to_owned(),
    ));
    failed.apply(Event::Finished(
        Outcome::failure("Flash failed!").with_detail("Hash mismatch (0x1003)"),
    ));
    let mut harness = harness(failed.clone(), WIDE, egui::Theme::Light);
    harness.run_steps(2);
    harness.get_by_label("OK").click();
    harness.run_steps(2);
    assert!(
        harness
            .state()
            .actions
            .contains(&Action::Command(Command::DismissResult))
    );
    draw("result-failure", failed, WIDE, egui::Theme::Dark);
}

#[test]
fn the_flash_screen_is_drawn_in_every_state() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 8);

    draw(
        "flash-no-phone",
        no_phone(Screen::Flash),
        WIDE,
        egui::Theme::Light,
    );
    draw(
        "flash-no-image",
        phone_state(DemoMode::Normal, Screen::Flash),
        WIDE,
        egui::Theme::Light,
    );

    let ready = with_image(
        phone_state(DemoMode::Normal, Screen::Flash),
        path.clone(),
        true,
    );
    assert!(ready.flash_check().can_start, "{:?}", ready.flash_check());
    draw(
        "flash-ready-normal",
        ready.clone(),
        WIDE,
        egui::Theme::Light,
    );
    let ready_flash = with_image(
        phone_state(DemoMode::Flash, Screen::Flash),
        path.clone(),
        true,
    );
    draw("flash-ready-flash", ready_flash, WIDE, egui::Theme::Light);

    // Flash, then the question.
    let mut harness = harness(ready.clone(), WIDE, egui::Theme::Light);
    harness.run_steps(2);
    harness.get_by_label("Flash FFU image").click();
    harness.run_steps(2);
    assert!(
        harness
            .state()
            .actions
            .contains(&Action::Command(Command::StartFlash))
    );
    let mut confirming = ready;
    assert!(confirming.command(Command::StartFlash).is_none());
    assert!(confirming.flash.confirming);
    draw("flash-confirm", confirming, WIDE, egui::Theme::Light);

    // An image that is no FFU.
    let junk = folder.path().join("junk.ffu");
    std::fs::write(&junk, b"not an image").unwrap();
    let failed = with_image(phone_state(DemoMode::Normal, Screen::Flash), junk, true);
    draw("flash-bad-image", failed, WIDE, egui::Theme::Light);

    // A phone of another platform.
    let bus = sim_bus();
    bus.plug(
        "USB 1",
        DemoLumia::new(DemoConfig {
            start: DemoMode::Flash,
            platform_id: "Microsoft.MSM8994.P6211.1.1".to_owned(),
            ..DemoConfig::default()
        }),
    );
    let events: Arc<Mutex<Vec<Event>>> = Arc::default();
    let record = Arc::clone(&events);
    let sink: Sink = Arc::new(move |event| record.lock().unwrap().push(event));
    let mut engine = Engine::new(bus, sink);
    engine.poll();
    let mut other = advanced();
    for event in events.lock().unwrap().drain(..) {
        other.apply(event);
    }
    other.command(Command::Navigate(Screen::Flash));
    let other = with_image(other, path, true);
    assert!(!other.flash_check().can_start);
    draw("flash-other-platform", other, WIDE, egui::Theme::Light);
}

#[test]
fn the_dump_and_backup_screens_are_drawn() {
    let folder = tempfile::tempdir().unwrap();
    let path = common::ffu_file(folder.path(), 8);
    draw(
        "dump-empty",
        no_phone(Screen::Dump),
        WIDE,
        egui::Theme::Light,
    );
    let mut chosen = with_image(no_phone(Screen::Dump), path, false);
    chosen.command(Command::ChooseDumpFolder(folder.path().join("dump")));
    assert!(chosen.dump_ready());
    draw("dump-ready", chosen.clone(), WIDE, egui::Theme::Light);
    draw("dump-ready-narrow", chosen, NARROW, egui::Theme::Dark);

    draw(
        "backup-no-phone",
        no_phone(Screen::Backup),
        WIDE,
        egui::Theme::Light,
    );
    let mut backup = phone_state(DemoMode::Normal, Screen::Backup);
    backup.command(Command::ChooseBackupFile(
        folder.path().join("Partitions.xml"),
    ));
    draw("backup-ready", backup, WIDE, egui::Theme::Light);
}

#[test]
fn every_screen_can_be_reached_from_the_navigation() {
    let mut reached = Vec::new();
    for mode in UiMode::ALL {
        let mut state = no_phone(Screen::GettingStarted);
        state.command(Command::SetMode(mode));
        for entry in wpi_gui::model::guide::navigation(mode)
            .into_iter()
            .flat_map(|group| group.entries)
        {
            let mut harness = harness(state.clone(), WIDE, egui::Theme::Light);
            harness.run_steps(2);
            // The list on the left comes first; a page may have a button
            // with the same words.
            harness
                .get_all_by_role_and_label(egui::accesskit::Role::Button, entry.label)
                .next()
                .unwrap_or_else(|| panic!("no {:?} in {mode:?}", entry.label))
                .click();
            harness.run_steps(2);
            assert!(
                harness
                    .state()
                    .actions
                    .contains(&Action::Command(Command::Navigate(entry.screen))),
                "{mode:?} {:?}",
                entry.screen
            );
            reached.push(entry.screen);
        }
    }
    // Nothing is out of reach in both modes together.
    for screen in Screen::ALL {
        assert!(reached.contains(&screen), "{screen:?}");
    }
}

#[test]
fn the_mode_switch_and_the_log_button_are_in_the_header() {
    for size in [WIDE, NARROW] {
        let mut harness = harness(AppState::new(true), size, egui::Theme::Light);
        harness.run_steps(2);
        harness.get_by_label("Advanced").click();
        harness.run_steps(2);
        harness.get_by_label("Show log").click();
        harness.run_steps(2);
        assert_eq!(
            harness.state().actions,
            [
                Action::Command(Command::SetMode(UiMode::Advanced)),
                Action::Command(Command::SetShowLog(true))
            ]
        );
    }
}

#[test]
fn the_log_follows_what_happened() {
    let mut state = phone_state(DemoMode::Normal, Screen::Info);
    for line in 0..40 {
        state.apply(Event::Log(
            Severity::Info,
            format!("Line {line} of the log"),
        ));
    }
    state.apply(Event::Log(Severity::Error, "Something failed.".to_owned()));
    draw("log-long", state, WIDE, egui::Theme::Dark);
}

#[test]
fn the_demo_shows_its_mark() {
    let mut state = phone_state(DemoMode::Normal, Screen::Info);
    state.apply(Event::Bus(Vec::new()));
    state.apply(Event::Disconnected);
    let mut harness = harness(state, WIDE, egui::Theme::Light);
    harness.run_steps(2);
    harness.get_by_label("DEMO: simulated phone");
    let _ = Request::RefreshInfo;
}

// ---------------------------------------------------------------------------
// Unlock, Root Access, the backups in mass storage mode, the custom flashes
// and the repository
// ---------------------------------------------------------------------------

use wpi_gui::model::{
    BackupKind, FfuCheck, ImageCard, ImageFile, PageCommand, Part, RepoChange, RepositoryFile,
    RepositoryList, UnlockFacts,
};

fn facts(spec_b: bool, repository: bool) -> UnlockFacts {
    UnlockFacts {
        mode: wpi_core::Mode::Flash,
        spec_b,
        platform_id: Some(wpi_gui::demo::DEMO_PLATFORM.to_owned()),
        root_key_hash: Some(
            "9CFA9AD01D54360D1DB2579C8C642E1C755A8C247E0692523EA9832F6E9DF818".to_owned(),
        ),
        boot_loader_unlocked: false,
        already_unlocked: false,
        profile_ffu: repository.then(|| PathBuf::from(r"C:\Repository\RM976_3058.50000.ffu")),
        profile_supported: repository.then_some(true),
        donor_ffu: None,
        programmer: repository.then(|| PathBuf::from(r"C:\Repository\RM976_ede.hex")),
        recovery_ffu: repository,
    }
}

fn page(state: &mut AppState, command: PageCommand) -> Option<Request> {
    state.command(Command::Page(command))
}

fn read(start: DemoMode, screen: Screen, facts: UnlockFacts) -> AppState {
    let mut state = phone_state(start, screen);
    state.apply(Event::UnlockFacts(Box::new(facts)));
    state
}

#[test]
fn the_unlock_page_is_drawn_in_every_state() {
    draw(
        "unlock-no-phone",
        no_phone(Screen::UnlockBootloader),
        WIDE,
        egui::Theme::Light,
    );
    let unread = phone_state(DemoMode::Normal, Screen::UnlockBootloader);
    assert_eq!(
        unread
            .clone()
            .command(Command::Page(PageCommand::ReadPhone)),
        Some(Request::ReadUnlockFacts)
    );
    draw("unlock-not-read", unread, TALL, egui::Theme::Light);

    // Spec B, with everything from the repository.
    let ready = read(DemoMode::Flash, Screen::UnlockBootloader, facts(true, true));
    assert!(
        ready.unlock_readiness(false).ready(),
        "{:?}",
        ready.unlock_readiness(false)
    );
    draw(
        "unlock-spec-b-ready",
        ready.clone(),
        TALL,
        egui::Theme::Light,
    );
    draw(
        "unlock-spec-b-ready-narrow",
        ready.clone(),
        NARROW,
        egui::Theme::Dark,
    );

    // The question, then the request.
    let mut asking = ready.clone();
    assert_eq!(page(&mut asking, PageCommand::StartUnlock), None);
    let question = asking.confirmation.clone().expect("the user is asked");
    assert!(
        question
            .lines
            .iter()
            .any(|line| line.contains("IS_UNLOCKED"))
    );
    assert!(
        question
            .lines
            .iter()
            .any(|line| line.contains(wpi_storage::access_hint()))
    );
    // The point after which the phone is not simply as it was is named;
    // the repository has an image to bring it back, so no warning.
    assert!(
        question
            .lines
            .iter()
            .any(|line| line == wpi_gui::model::forms::NO_EASY_RETURN)
    );
    assert!(
        !question
            .lines
            .iter()
            .any(|line| line.starts_with("Warning"))
    );
    let mut bare = read(
        DemoMode::Flash,
        Screen::UnlockBootloader,
        UnlockFacts {
            recovery_ffu: false,
            ..facts(true, true)
        },
    );
    page(&mut bare, PageCommand::StartUnlock);
    let warned = bare.confirmation.expect("the user is asked");
    assert!(
        warned
            .lines
            .iter()
            .any(|line| line.starts_with("Warning: No complete FFU image")),
        "{:?}",
        warned.lines
    );
    draw("unlock-confirm", asking.clone(), TALL, egui::Theme::Light);
    assert!(matches!(
        asking.clone().command(Command::Confirm),
        Some(Request::UnlockBootloader(plan)) if plan.spec_b && plan.programmer.is_some()
    ));
    let mut declined = asking;
    assert_eq!(declined.command(Command::Decline), None);
    assert!(declined.confirmation.is_none());

    // Nothing in the repository.
    let empty = read(
        DemoMode::Flash,
        Screen::UnlockBootloader,
        facts(true, false),
    );
    assert!(!empty.unlock_readiness(false).ready());
    draw(
        "unlock-spec-b-no-files",
        empty.clone(),
        TALL,
        egui::Theme::Light,
    );

    // An image the user chose, whose OS needs a donor.
    let mut chosen = empty.clone();
    let path = PathBuf::from(r"D:\Images\RM976.ffu");
    assert!(matches!(
        page(&mut chosen, PageCommand::ChooseProfile(path.clone())),
        Some(Request::CheckUnlockFfu { .. })
    ));
    draw("unlock-checking", chosen.clone(), TALL, egui::Theme::Light);
    chosen.apply(Event::UnlockFfu(Box::new(FfuCheck {
        path,
        fits: Ok(true),
        supported: Ok(false),
        complete: true,
    })));
    assert!(chosen.needs_donor());
    draw(
        "unlock-needs-donor",
        chosen.clone(),
        TALL,
        egui::Theme::Light,
    );

    // An image for another phone.
    let mut other = empty;
    let path = PathBuf::from(r"D:\Images\RM1085.ffu");
    page(&mut other, PageCommand::ChooseProfile(path.clone()));
    other.apply(Event::UnlockFfu(Box::new(FfuCheck {
        path,
        fits: Ok(false),
        supported: Ok(true),
        complete: false,
    })));
    assert!(!other.unlock_readiness(false).ready());
    draw("unlock-other-phone", other, TALL, egui::Theme::Light);

    // Spec A: the loaders and the engineering SBL3.
    let mut spec_a = read(
        DemoMode::Flash,
        Screen::UnlockBootloader,
        facts(false, true),
    );
    assert!(!spec_a.unlock_readiness(false).ready());
    draw("unlock-spec-a", spec_a.clone(), TALL, egui::Theme::Light);
    page(
        &mut spec_a,
        PageCommand::ChooseLoaders(PathBuf::from(r"D:\Loaders")),
    );
    page(
        &mut spec_a,
        PageCommand::ChooseSbl3(Some(PathBuf::from(r"D:\Engineering\SBL3.bin"))),
    );
    page(
        &mut spec_a,
        PageCommand::ChooseMounted(Some(PathBuf::from(r"E:\"))),
    );
    assert!(spec_a.unlock_readiness(false).ready());
    draw("unlock-spec-a-ready", spec_a, TALL, egui::Theme::Light);

    // While it runs: a step, a second line, and a restart by hand.
    let mut busy = ready;
    busy.apply(Event::Started {
        title: "Unlocking bootloader...".to_owned(),
    });
    busy.apply(Event::Step("Flashing unlocked bootloader...".to_owned()));
    busy.apply(Event::Detail("Attempt 2 of 8".to_owned()));
    busy.apply(Event::Progress { done: 3, total: 10 });
    busy.apply(Event::ManualReset(
        "Reboot the phone by pressing and holding the power-button until the phone vibrates."
            .to_owned(),
    ));
    draw("unlock-busy", busy, TALL, egui::Theme::Light);
}

#[test]
fn the_restore_page_is_drawn_in_every_state() {
    draw(
        "restore-not-read",
        phone_state(DemoMode::Normal, Screen::RestoreBootloader),
        WIDE,
        egui::Theme::Light,
    );
    let ready = read(
        DemoMode::Flash,
        Screen::RestoreBootloader,
        facts(true, true),
    );
    assert!(ready.unlock_readiness(true).ready());
    draw(
        "restore-spec-b-ready",
        ready.clone(),
        TALL,
        egui::Theme::Light,
    );
    let mut asking = ready;
    page(&mut asking, PageCommand::StartRestore);
    assert!(asking.confirmation.is_some());
    draw("restore-confirm", asking, TALL, egui::Theme::Dark);

    let missing = read(
        DemoMode::Flash,
        Screen::RestoreBootloader,
        facts(true, false),
    );
    assert!(!missing.unlock_readiness(true).ready());
    draw("restore-no-profile", missing, TALL, egui::Theme::Light);
    draw(
        "restore-spec-a",
        read(
            DemoMode::Flash,
            Screen::RestoreBootloader,
            facts(false, true),
        ),
        WIDE,
        egui::Theme::Light,
    );
}

#[test]
fn the_root_access_pages_are_drawn_in_every_state() {
    for (screen, name) in [
        (Screen::EnableRootAccess, "root-enable"),
        (Screen::DisableRootAccess, "root-disable"),
    ] {
        draw(
            &format!("{name}-no-phone"),
            no_phone(screen),
            TALL,
            egui::Theme::Light,
        );
        draw(
            &format!("{name}-normal"),
            phone_state(DemoMode::Normal, screen),
            WIDE,
            egui::Theme::Light,
        );
        let mut mounted = phone_state(DemoMode::MassStorage, screen);
        page(
            &mut mounted,
            PageCommand::ChooseMounted(Some(PathBuf::from(r"E:\"))),
        );
        draw(
            &format!("{name}-mass-storage-mounted"),
            mounted,
            TALL,
            egui::Theme::Dark,
        );
    }

    let mut asking = phone_state(DemoMode::Normal, Screen::EnableRootAccess);
    page(&mut asking, PageCommand::EnableRoot);
    assert!(asking.confirmation.is_some());
    draw(
        "root-enable-confirm",
        asking.clone(),
        TALL,
        egui::Theme::Light,
    );
    assert!(matches!(
        asking.command(Command::Confirm),
        Some(Request::RootAccess {
            enable: true,
            mounted: None
        })
    ));

    // ROM images: files, then a mix of a file and a folder.
    let folder = tempfile::tempdir().unwrap();
    let mut images = no_phone(Screen::EnableRootAccess);
    for (file, name) in [
        (ImageFile::Efiesp, "EFIESP.bin"),
        (ImageFile::MainOs, "MainOS.bin"),
    ] {
        page(
            &mut images,
            PageCommand::ChooseImage(ImageCard::Root, file, Some(folder.path().join(name))),
        );
    }
    assert!(images.image_readiness(ImageCard::Root).ready());
    draw(
        "root-images-ready",
        images.clone(),
        TALL,
        egui::Theme::Light,
    );
    let mut mixed = images.clone();
    page(
        &mut mixed,
        PageCommand::ChooseImage(
            ImageCard::Root,
            ImageFile::MainOs,
            Some(folder.path().to_owned()),
        ),
    );
    assert!(!mixed.image_readiness(ImageCard::Root).ready());
    draw("root-images-mixed", mixed, TALL, egui::Theme::Light);
    page(&mut images, PageCommand::StartImages(ImageCard::Root));
    assert!(images.confirmation.is_some());
    draw("root-images-confirm", images, TALL, egui::Theme::Light);
}

#[test]
fn the_backup_page_is_drawn_in_every_state() {
    let folder = tempfile::tempdir().unwrap();
    let mut state = phone_state(DemoMode::Normal, Screen::Backup);
    page(
        &mut state,
        PageCommand::ChooseBackupArchive(folder.path().join("Backup.zip")),
    );
    page(
        &mut state,
        PageCommand::ChooseBackupPart(Part::MainOs, Some(folder.path().join("MainOS.bin"))),
    );
    page(
        &mut state,
        PageCommand::ChooseBackupPart(Part::Data, Some(folder.path().join("Data.bin"))),
    );
    assert!(state.backup_readiness(BackupKind::Files).ready());
    assert!(!state.backup_readiness(BackupKind::Provisioning).ready());
    draw(
        "backup-files-chosen",
        state.clone(),
        TALL,
        egui::Theme::Light,
    );
    draw(
        "backup-mass-storage",
        phone_state(DemoMode::MassStorage, Screen::Backup),
        WIDE,
        egui::Theme::Dark,
    );

    let mut asking = state.clone();
    page(&mut asking, PageCommand::StartBackup(BackupKind::Files));
    draw("backup-confirm", asking.clone(), TALL, egui::Theme::Light);
    assert!(matches!(
        asking.command(Command::Confirm),
        Some(Request::Backup(_))
    ));

    // Running, with the button that stops it, and after it was pressed.
    let mut running = state;
    running.apply(Event::Started {
        title: "Creating backup...".to_owned(),
    });
    running.apply(Event::Cancellable);
    running.apply(Event::Step(
        "Create backup of partition MainOS (1/2)".to_owned(),
    ));
    running.apply(Event::Progress {
        done: 0x30000,
        total: 0x80000,
    });
    draw("backup-running", running.clone(), TALL, egui::Theme::Light);
    let mut harness = harness(running.clone(), WIDE, egui::Theme::Light);
    harness.run_steps(2);
    harness.get_by_label("Cancel").click();
    harness.run_steps(2);
    assert!(
        harness
            .state()
            .actions
            .contains(&Action::Command(Command::CancelOperation))
    );
    assert_eq!(
        running.command(Command::CancelOperation),
        Some(Request::Cancel)
    );
    draw("backup-cancelling", running, TALL, egui::Theme::Light);
}

#[test]
fn the_custom_flashes_are_drawn_in_every_state() {
    let folder = tempfile::tempdir().unwrap();
    let mut state = phone_state(DemoMode::Flash, Screen::Flash);
    page(
        &mut state,
        PageCommand::ChooseRom(folder.path().join("CustomROM.zip")),
    );
    page(
        &mut state,
        PageCommand::ChooseFlashPart(Part::Efiesp, Some(folder.path().join("EFIESP.bin"))),
    );
    assert!(state.custom_flash_readiness(true).ready());
    assert!(state.custom_flash_readiness(false).ready());
    draw(
        "flash-custom-chosen",
        state.clone(),
        [1000.0, 1500.0],
        egui::Theme::Light,
    );
    let mut rom = state.clone();
    page(&mut rom, PageCommand::StartRom);
    draw(
        "flash-custom-confirm",
        rom.clone(),
        TALL,
        egui::Theme::Light,
    );
    assert!(matches!(
        rom.command(Command::Confirm),
        Some(Request::FlashCustomRom(_))
    ));
    let mut parts = state;
    page(&mut parts, PageCommand::StartPartitions);
    assert!(matches!(
        parts.command(Command::Confirm),
        Some(Request::FlashPartitions(_))
    ));
    draw(
        "flash-custom-no-phone",
        no_phone(Screen::Flash),
        [1000.0, 1500.0],
        egui::Theme::Dark,
    );
}

#[test]
fn the_download_page_shows_the_repository() {
    let mut state = no_phone(Screen::GettingStarted);
    assert_eq!(
        state.command(Command::Navigate(Screen::Download)),
        Some(Request::ListRepository)
    );
    draw("download-reading", state.clone(), TALL, egui::Theme::Light);
    let mut harness = harness(state.clone(), TALL, egui::Theme::Light);
    harness.run_steps(2);
    // The downloads come first, the repository under them.
    harness.get_by_label_contains("Files provided by LumiaDB");
    harness.get_by_label("Reading the repository...");

    state.apply(Event::Repository(Box::default()));
    draw("download-empty", state.clone(), TALL, egui::Theme::Light);

    let file = |path: &str, about: &str, exists: bool| RepositoryFile {
        path: path.to_owned(),
        about: about.to_owned(),
        exists,
    };
    state.apply(Event::Repository(Box::new(RepositoryList {
        ffus: vec![
            file(
                r"C:\Repository\RM976_3058.50000.ffu",
                "Nokia.MSM8226.P6036, firmware 3058.50000.1425.0005, OS 8.10.14234.375",
                true,
            ),
            file(
                r"D:\Gone\RM1085.ffu",
                "Microsoft.MSM8994.P6211, firmware ?, OS 10.0.15063.297",
                false,
            ),
        ],
        sec_wims: vec![file(
            r"C:\Repository\RM976.secwim",
            "firmware 3058.50000.1425.0005",
            true,
        )],
        emergency: vec![file(r"C:\Repository\RM976_ede.hex", "RM-976", true)],
        file: Some(PathBuf::from(
            r"C:\ProgramData\WPInternals\WPInternals.config",
        )),
        last_change: vec!["File \"RM976.secwim\" was added to the repository.".to_owned()],
    })));
    draw("download-list", state.clone(), TALL, egui::Theme::Light);
    // Tall, so that the repository under the downloads is in the picture.
    draw(
        "download-list-narrow",
        state.clone(),
        NARROW_TALL,
        egui::Theme::Dark,
    );
    assert_eq!(
        page(
            &mut state,
            PageCommand::ChangeRepository(RepoChange::RemoveFfu(r"D:\Gone\RM1085.ffu".to_owned()))
        ),
        Some(Request::ChangeRepository(RepoChange::RemoveFfu(
            r"D:\Gone\RM1085.ffu".to_owned()
        )))
    );
}

#[test]
fn manual_mode_takes_a_test_mode_package_for_label_mode() {
    let mut state = phone_state(DemoMode::Flash, Screen::ManualMode);
    page(
        &mut state,
        PageCommand::ChooseTestModePackage(Some(PathBuf::from(r"C:\Repository\RM976.secwim"))),
    );
    draw(
        "manual-flash-test-mode-package",
        state.clone(),
        [1000.0, 1300.0],
        egui::Theme::Light,
    );
    assert!(matches!(
        state.command(Command::Switch(wpi_gui::model::Target::Mode(
            wpi_core::Mode::Label
        ))),
        Some(Request::SwitchUsing { .. })
    ));
    assert!(matches!(
        state.command(Command::Switch(wpi_gui::model::Target::Mode(
            wpi_core::Mode::Normal
        ))),
        Some(Request::Switch(_))
    ));
    draw(
        "manual-massstorage-tall",
        phone_state(DemoMode::MassStorage, Screen::ManualMode),
        [1000.0, 1100.0],
        egui::Theme::Dark,
    );
}

// ---------------------------------------------------------------------------
// The firmware downloads of the Download page
// ---------------------------------------------------------------------------

use wpi_gui::demo::firmware;
use wpi_gui::model::{
    DownloadRow, DownloadState, FileChoice, LumiadbCommand, LumiadbEvent, LumiadbRequest,
};
use wpi_lumiadb::search::FoundKind;

fn lumiadb(state: &mut AppState, command: LumiadbCommand) -> Option<Request> {
    page(state, PageCommand::Lumiadb(command))
}

fn lumiadb_action(command: LumiadbCommand) -> Action {
    Action::Command(Command::Page(PageCommand::Lumiadb(command)))
}

/// The Download page a moment after it was opened: the repository was read
/// and the downloads told their folder.
fn download_page(start: Option<DemoMode>) -> AppState {
    let (mut state, _) = with_phone(start, Screen::Download);
    state.apply(Event::Repository(Box::default()));
    state.apply(Event::Lumiadb(LumiadbEvent::Folder(PathBuf::from(
        r"C:\ProgramData\WPinternals\Repository",
    ))));
    state
}

/// Searches, and answers with what the catalog of the demo has and with
/// sizes as real files have them.
fn searched(state: &mut AppState) {
    let Some(Request::Lumiadb(LumiadbRequest::Search {
        serial,
        product_type,
        product_code,
    })) = lumiadb(state, LumiadbCommand::Search)
    else {
        panic!("the search was not asked for");
    };
    let devices = wpi_lumiadb::catalog::parse_catalog(firmware::CATALOG).unwrap();
    let found = wpi_lumiadb::search::find_files(
        &devices,
        &firmware::hosts(),
        Some(&product_type),
        Some(&product_code),
    );
    let urls: Vec<String> = found.files.iter().map(|file| file.url.clone()).collect();
    state.apply(Event::Lumiadb(LumiadbEvent::Found {
        serial,
        status: found.status.clone(),
        search: Box::new(found),
    }));
    let sizes = [1_503_238_553u64, 1_288_490_188, 5_452_595, 1_610_612_736];
    for (url, size) in urls.into_iter().zip(sizes) {
        state.apply(Event::Lumiadb(LumiadbEvent::Size {
            serial,
            url,
            size: Some(size),
        }));
    }
}

fn download_row(id: u64, kind: FoundKind, name: &str, partial: bool) -> DownloadRow {
    DownloadRow {
        id,
        kind,
        name: name.to_owned(),
        url: format!("demo://lumiadb.invalid/files/RM-976/{name}"),
        folder: PathBuf::from(r"C:\ProgramData\WPinternals\Repository\RM-976"),
        partial,
        state: DownloadState::Waiting,
        done: 0,
        total: 0,
        speed: None,
        stopping: false,
    }
}

fn queue(state: &mut AppState, row: DownloadRow) {
    state.apply(Event::Lumiadb(LumiadbEvent::Queued(Box::new(row))));
}

fn progress(state: &mut AppState, id: u64, checking: bool, done: u64, total: u64) {
    state.apply(Event::Lumiadb(LumiadbEvent::Progress {
        id,
        checking,
        done,
        total,
        speed: (!checking).then_some(2_621_440),
    }));
}

fn ends(state: &mut AppState, id: u64, bytes: Option<u64>, end: DownloadState) {
    if let Some(bytes) = bytes {
        state.apply(Event::Lumiadb(LumiadbEvent::Saved { id, bytes }));
    }
    state.apply(Event::Lumiadb(LumiadbEvent::State { id, state: end }));
}

const DEMO_FFU: &str = "RM976_3058.50000.1425.0005_demo.ffu";
const DEMO_OLD_FFU: &str = "RM976_1028.3562.1407.0001_demo.ffu";

#[test]
fn the_download_page_is_drawn_before_a_search() {
    // Without a phone the fields are empty, and nothing is listed.
    let state = download_page(None);
    assert_eq!(state.lumiadb.product_type, "");
    draw(
        "download-firmware-empty",
        state.clone(),
        TALL,
        egui::Theme::Light,
    );
    draw(
        "download-firmware-empty-narrow",
        state.clone(),
        NARROW_TALL,
        egui::Theme::Dark,
    );
    let mut harness = harness(state, TALL, egui::Theme::Light);
    harness.run_steps(2);
    assert_eq!(
        harness.get_by_label("Product type").value().as_deref(),
        Some("")
    );
    harness.get_by_label("Product code");
    harness.get_by_label_contains(r"C:\ProgramData\WPinternals\Repository");
    assert!(harness.query_by_label("Search results").is_none());
    assert!(harness.query_by_label("Downloads").is_none());

    // Every control tells the model what was done.
    harness.get_by_label("Product type").focus();
    harness.run_steps(2);
    harness.get_by_label("Product type").type_text("RM-1085");
    harness.run_steps(2);
    harness
        .get_by_label("Download only the needed part of an FFU-file")
        .click();
    harness.run_steps(2);
    harness.get_by_label("Choose another folder...").click();
    harness.run_steps(2);
    harness.get_by_label("Search").click();
    harness.run_steps(2);
    harness.get_by_label("Download all").click();
    harness.run_steps(2);
    let actions = &harness.state().actions;
    for wanted in [
        lumiadb_action(LumiadbCommand::SetProductType("RM-1085".to_owned())),
        // It is on at the start, so the click takes it off.
        lumiadb_action(LumiadbCommand::SetPartial(false)),
        Action::Pick(FileChoice::DownloadFolder),
        lumiadb_action(LumiadbCommand::Search),
        lumiadb_action(LumiadbCommand::DownloadAll),
    ] {
        assert!(
            actions.contains(&wanted),
            "{wanted:?} is not in {actions:?}"
        );
    }

    // With a phone that told them, the type and the code are filled in.
    let state = download_page(Some(DemoMode::Normal));
    draw(
        "download-firmware-phone",
        state.clone(),
        TALL,
        egui::Theme::Dark,
    );
    let mut harness = self::harness(state, TALL, egui::Theme::Light);
    harness.run_steps(2);
    assert_eq!(
        harness.get_by_label("Product type").value().as_deref(),
        Some("RM-976")
    );
    assert_eq!(
        harness.get_by_label("Product code").value().as_deref(),
        Some("059V1R8")
    );
}

#[test]
fn the_search_results_are_listed() {
    let mut state = download_page(Some(DemoMode::Normal));

    // While the answer is on its way.
    let mut searching = state.clone();
    assert!(lumiadb(&mut searching, LumiadbCommand::Search).is_some());
    draw(
        "download-searching",
        searching.clone(),
        WIDE,
        egui::Theme::Light,
    );
    let mut harness = harness(searching, TALL, egui::Theme::Light);
    harness.run_steps(2);
    harness.get_by_label("Searching LumiaDB...");

    searched(&mut state);
    draw("download-results", state.clone(), TALL, egui::Theme::Light);
    draw(
        "download-results-narrow",
        state.clone(),
        NARROW_TALL,
        egui::Theme::Dark,
    );
    let mut harness = self::harness(state.clone(), TALL, egui::Theme::Light);
    harness.run_steps(2);
    harness.get_by_label("Search results");
    harness.get_by_label("FFU-files, newest first");
    harness.get_by_label("Emergency files");
    assert!(harness.query_by_label("Engineering SBL3").is_none());
    harness.get_by_label("1.3 GB");
    harness.get_by_label("5.1 MB");
    // Nothing is ticked, so there is nothing to download yet.
    assert!(
        harness
            .get_by_label("Download selected")
            .accesskit_node()
            .is_disabled()
    );
    harness
        .get_by_label(format!("{DEMO_FFU}  (8.10.14234.375)").as_str())
        .click();
    harness.run_steps(2);
    assert!(
        harness
            .state()
            .actions
            .contains(&lumiadb_action(LumiadbCommand::Select(0, true)))
    );

    // With a file ticked, the button asks for its download.
    lumiadb(&mut state, LumiadbCommand::Select(0, true));
    lumiadb(&mut state, LumiadbCommand::Select(2, true));
    draw(
        "download-results-ticked",
        state.clone(),
        TALL,
        egui::Theme::Dark,
    );
    let mut harness = self::harness(state.clone(), TALL, egui::Theme::Light);
    harness.run_steps(2);
    harness.get_by_label("Download selected").click();
    harness.run_steps(2);
    assert!(
        harness
            .state()
            .actions
            .contains(&lumiadb_action(LumiadbCommand::DownloadSelected))
    );
    assert!(matches!(
        lumiadb(&mut state, LumiadbCommand::DownloadSelected),
        Some(Request::Lumiadb(LumiadbRequest::Start { files, partial: true, .. }))
            if files.len() == 2
    ));

    // A search that found nothing says so in the place of the list.
    let mut nothing = download_page(None);
    lumiadb(
        &mut nothing,
        LumiadbCommand::SetProductType("RM-999".to_owned()),
    );
    let Some(Request::Lumiadb(LumiadbRequest::Search { serial, .. })) =
        lumiadb(&mut nothing, LumiadbCommand::Search)
    else {
        panic!("the search was not asked for");
    };
    nothing.apply(Event::Lumiadb(LumiadbEvent::SearchFailed {
        serial,
        text: "LumiaDB could not be reached (no route to the server). Check the internet \
               connection and search again."
            .to_owned(),
    }));
    draw(
        "download-search-failed",
        nothing.clone(),
        WIDE,
        egui::Theme::Light,
    );
    // Tall, so that the text under the buttons is in the picture.
    draw(
        "download-search-failed-narrow",
        nothing.clone(),
        NARROW_TALL,
        egui::Theme::Dark,
    );
    // And the window as small as it gets.
    draw(
        "download-firmware-small",
        nothing,
        NARROW,
        egui::Theme::Dark,
    );
}

/// The list of downloads with one of every kind that waits or runs.
fn running_downloads() -> AppState {
    let mut state = download_page(Some(DemoMode::Normal));
    searched(&mut state);
    queue(
        &mut state,
        download_row(1, FoundKind::Emergency, "RM-976.zip", false),
    );
    progress(&mut state, 1, false, 5_452_595, 5_452_595);
    ends(
        &mut state,
        1,
        Some(5_452_595),
        DownloadState::Done("Added emergency files for 1 product type.".to_owned()),
    );
    // A complete image on its way.
    queue(&mut state, download_row(2, FoundKind::Ffu, DEMO_FFU, false));
    progress(&mut state, 2, false, 631_360_192, 1_503_238_553);
    // The part of an image, before the server told how much it is.
    queue(
        &mut state,
        download_row(
            3,
            FoundKind::Ffu,
            "RM976_3058.50000.1425.0003_demo_global.ffu",
            true,
        ),
    );
    state.apply(Event::Lumiadb(LumiadbEvent::State {
        id: 3,
        state: DownloadState::Downloading,
    }));
    // An image that is being checked.
    queue(
        &mut state,
        download_row(4, FoundKind::Ffu, DEMO_OLD_FFU, false),
    );
    progress(&mut state, 4, true, 966_367_641, 1_288_490_188);
    // And one that waits for its turn.
    queue(
        &mut state,
        download_row(5, FoundKind::Sbl3, "RM976_demo_ENG_SBL3.bin", false),
    );
    state
}

#[test]
fn a_running_download_is_drawn() {
    let state = running_downloads();
    assert!(state.lumiadb.is_active());
    draw("download-running", state.clone(), TALL, egui::Theme::Light);
    draw(
        "download-running-narrow",
        state.clone(),
        NARROW_TALL,
        egui::Theme::Dark,
    );
    let mut harness = harness(state.clone(), TALL, egui::Theme::Light);
    harness.run_steps(2);
    harness.get_by_label("Downloads");
    harness.get_by_label(DEMO_FFU);
    // Bytes done of the total, and the speed.
    harness.get_by_label("602.1 MB of 1.3 GB, 2.5 MB/s");
    harness.get_by_label("(needed part only)");
    harness.get_by_label("Checking");
    harness.get_by_label("Waiting");
    harness.get_by_label("Added emergency files for 1 product type.");
    // Every download that waits or runs can be stopped.
    let stops: Vec<_> = harness.get_all_by_label("Stop").collect();
    assert_eq!(stops.len(), 4);
    stops[0].click();
    harness.run_steps(2);
    assert!(
        harness
            .state()
            .actions
            .contains(&lumiadb_action(LumiadbCommand::Stop(2)))
    );

    // Asked to stop, it says so until it has noticed.
    let mut stopping = state;
    assert_eq!(
        lumiadb(&mut stopping, LumiadbCommand::Stop(2)),
        Some(Request::Lumiadb(LumiadbRequest::Stop(2)))
    );
    draw(
        "download-stopping",
        stopping.clone(),
        TALL,
        egui::Theme::Light,
    );
    let mut harness = self::harness(stopping, TALL, egui::Theme::Light);
    harness.run_steps(2);
    assert!(
        harness
            .get_by_label("Stopping...")
            .accesskit_node()
            .is_disabled()
    );

    // The downloads go on while another page is looked at, next to an
    // operation on the phone.
    let mut elsewhere = running_downloads();
    elsewhere.command(Command::Navigate(Screen::Info));
    elsewhere.apply(Event::Started {
        title: "Switching to Flash mode...".to_owned(),
    });
    progress(&mut elsewhere, 2, false, 900_000_000, 1_503_238_553);
    assert!(elsewhere.lumiadb.is_active());
    elsewhere.command(Command::Navigate(Screen::Download));
    // The page does not wait for the phone: a search is asked for at once.
    assert!(!elsewhere.can_start());
    assert!(matches!(
        lumiadb(&mut elsewhere, LumiadbCommand::Search),
        Some(Request::Lumiadb(LumiadbRequest::Search { .. }))
    ));
    draw(
        "download-running-during-operation",
        elsewhere,
        TALL,
        egui::Theme::Dark,
    );
}

#[test]
fn a_failed_download_is_drawn() {
    let mut state = download_page(Some(DemoMode::Normal));
    searched(&mut state);
    queue(&mut state, download_row(1, FoundKind::Ffu, DEMO_FFU, false));
    progress(&mut state, 1, false, 631_360_192, 1_503_238_553);
    ends(
        &mut state,
        1,
        None,
        DownloadState::Failed(
            "No connection to LumiaDB (the server did not answer). Check the internet \
             connection and start the download again: it goes on where it stopped."
                .to_owned(),
        ),
    );
    queue(
        &mut state,
        download_row(2, FoundKind::Ffu, DEMO_OLD_FFU, false),
    );
    ends(
        &mut state,
        2,
        None,
        DownloadState::Failed(format!(
            "The download is damaged. What arrived of \"{DEMO_OLD_FFU}\" does not match the \
             checksums in the FFU-image. Try again."
        )),
    );
    queue(
        &mut state,
        download_row(3, FoundKind::Emergency, "RM-976.zip", false),
    );
    progress(&mut state, 3, false, 2_097_152, 5_452_595);
    ends(&mut state, 3, None, DownloadState::Stopped);
    queue(
        &mut state,
        download_row(
            4,
            FoundKind::Ffu,
            "RM976_3058.50000.1425.0005_demo.ffupart",
            true,
        ),
    );
    ends(
        &mut state,
        4,
        Some(27_262_976),
        DownloadState::Done(
            "\"RM976_3058.50000.1425.0005_demo.ffupart\" was added to the repository. It holds \
             the part of the FFU-file that unlocking and Mass Storage mode need."
                .to_owned(),
        ),
    );
    // Nothing waits or runs any more.
    assert!(!state.lumiadb.is_active());
    draw("download-failed", state.clone(), TALL, egui::Theme::Light);
    draw(
        "download-failed-narrow",
        state.clone(),
        NARROW_TALL,
        egui::Theme::Dark,
    );

    let mut harness = harness(state.clone(), TALL, egui::Theme::Light);
    harness.run_steps(2);
    // The reason, and what is left of what arrived.
    harness.get_by_label_contains("No connection to LumiaDB (the server did not answer).");
    harness.get_by_label_contains("The download is damaged.");
    harness.get_by_label("Stopped");
    harness.get_by_label("602.1 MB of 1.3 GB");
    harness.get_by_label("26 MB");
    assert!(harness.query_by_label("Stop").is_none());
    // The two that failed and the one that was stopped can be started again.
    let again: Vec<_> = harness.get_all_by_label("Start again").collect();
    assert_eq!(again.len(), 3);
    again[0].click();
    harness.run_steps(2);
    harness.get_by_label("Clear finished").click();
    harness.run_steps(2);
    let actions = &harness.state().actions;
    assert!(
        actions.contains(&lumiadb_action(LumiadbCommand::Restart(1))),
        "{actions:?}"
    );
    assert!(
        actions.contains(&lumiadb_action(LumiadbCommand::ClearFinished)),
        "{actions:?}"
    );

    // Starting again is asked of the downloader, and clearing empties the list.
    assert_eq!(
        lumiadb(&mut state, LumiadbCommand::Restart(1)),
        Some(Request::Lumiadb(LumiadbRequest::Restart(1)))
    );
    assert_eq!(
        lumiadb(&mut state, LumiadbCommand::ClearFinished),
        Some(Request::Lumiadb(LumiadbRequest::Forget(vec![1, 2, 3, 4])))
    );
    assert!(state.lumiadb.downloads.is_empty());
}

// ---------------------------------------------------------------------------
// Simple mode: Home, Help and the assistants
// ---------------------------------------------------------------------------

use wpi_gui::model::{AssistantCommand, DonorSearch, Stage};

fn simple(mut state: AppState) -> AppState {
    state.command(Command::SetMode(UiMode::Simple));
    state
}

/// Wide and narrow, with the narrow window tall enough for the whole page.
fn draw_both(name: &str, state: &AppState) {
    draw(name, state.clone(), TALL, egui::Theme::Light);
    draw(
        &format!("{name}-narrow"),
        state.clone(),
        NARROW_TALL,
        egui::Theme::Dark,
    );
}

#[test]
fn home_is_drawn_with_and_without_a_phone() {
    // A first start: Simple, no log.
    let first = AppState::new(true);
    assert_eq!(first.screen, Screen::Home);
    draw(
        "home-simple-no-phone",
        first.clone(),
        WIDE,
        egui::Theme::Light,
    );
    draw(
        "home-simple-no-phone-narrow",
        first,
        NARROW,
        egui::Theme::Dark,
    );
    let normal = simple(phone_state(DemoMode::Normal, Screen::Home));
    draw(
        "home-simple-phone",
        normal.clone(),
        WIDE,
        egui::Theme::Light,
    );
    draw(
        "home-simple-phone-narrow",
        normal,
        NARROW,
        egui::Theme::Dark,
    );
    let flash = simple(read(DemoMode::Flash, Screen::Home, facts(true, true)));
    draw("home-simple-flash", flash, WIDE, egui::Theme::Light);

    draw(
        "home-advanced-no-phone",
        no_phone(Screen::Home),
        WIDE,
        egui::Theme::Light,
    );
    let advanced = phone_state(DemoMode::Normal, Screen::Home);
    draw(
        "home-advanced-phone",
        advanced.clone(),
        WIDE,
        egui::Theme::Dark,
    );
    draw(
        "home-advanced-phone-narrow",
        advanced,
        NARROW,
        egui::Theme::Light,
    );

    // The card of the unlock opens the assistant.
    let mut harness = harness(
        simple(phone_state(DemoMode::Normal, Screen::Home)),
        WIDE,
        egui::Theme::Light,
    );
    harness.run_steps(2);
    harness.get_by_label("Unlock...").click();
    harness.run_steps(2);
    assert_eq!(
        harness.state().actions,
        [Action::Command(Command::Navigate(Screen::UnlockAssistant))]
    );
}

#[test]
fn help_lists_the_glossary() {
    let help = simple(no_phone(Screen::Help));
    draw_both("help", &help);
    let mut harness = harness(help, WIDE, egui::Theme::Light);
    harness.run_steps(2);
    harness.get_by_label("Getting started");
}

fn in_assistant(mut state: AppState, screen: Screen) -> AppState {
    state.command(Command::Navigate(screen));
    state
}

#[test]
fn the_unlock_assistant_is_drawn_at_every_step() {
    // Nothing yet: no phone, the disk being checked.
    let empty = in_assistant(simple(AppState::new(true)), Screen::UnlockAssistant);
    draw_both("assistant-check-no-phone", &empty);

    // A phone in flash mode that was read, with nothing in the repository,
    // a stock FFU being downloaded and the donor search failed.
    let mut missing = simple(read(DemoMode::Flash, Screen::Home, facts(true, false)));
    missing = in_assistant(missing, Screen::UnlockAssistant);
    missing.apply(Event::RawAccess(Err("Access is denied.".to_owned())));
    missing.apply(Event::Lumiadb(LumiadbEvent::Donor(
        DonorSearch::Downloading {
            name: "RM1104_01078.00053.16236.35018_demo.ffu".to_owned(),
            done: 3 << 20,
            total: 8 << 20,
        },
    )));
    draw_both("assistant-check-missing", &missing);

    // Everything there.
    let mut ready = simple(read(DemoMode::Flash, Screen::Home, facts(true, true)));
    ready = in_assistant(ready, Screen::UnlockAssistant);
    ready.apply(Event::RawAccess(Ok(())));
    draw_both("assistant-check-ready", &ready);

    // Advanced mode links to the page of the original.
    let advanced = in_assistant(
        read(DemoMode::Flash, Screen::Home, facts(true, true)),
        Screen::UnlockAssistant,
    );
    draw(
        "assistant-check-advanced",
        advanced,
        TALL,
        egui::Theme::Dark,
    );

    let mut confirm = ready.clone();
    confirm.command(Command::Assistant(AssistantCommand::Continue));
    assert_eq!(confirm.assistant.stage, Stage::Confirm);
    draw_both("assistant-confirm", &confirm);

    // The tick is a checkbox the user can reach.
    let mut harness = harness(confirm.clone(), TALL, egui::Theme::Light);
    harness.run_steps(2);
    harness.get_by_label("I have read this").click();
    harness.run_steps(2);
    assert!(
        harness
            .state()
            .actions
            .contains(&Action::Command(Command::Assistant(
                AssistantCommand::SetRead(true)
            )))
    );

    let mut working = confirm;
    working.command(Command::Assistant(AssistantCommand::SetRead(true)));
    working
        .command(Command::Assistant(AssistantCommand::Start))
        .expect("it starts");
    working.apply(Event::Started {
        title: "Unlocking bootloader...".to_owned(),
    });
    working.apply(Event::Step("Enabling Test Signing".to_owned()));
    working.apply(Event::Progress { done: 3, total: 10 });
    draw_both("assistant-working", &working);

    let mut done = working.clone();
    done.apply(Event::Finished(Outcome::success("Bootloader unlocked!")));
    draw_both("assistant-done", &done);

    let mut failed = working;
    failed.apply(Event::Step("Create backup partition...".to_owned()));
    failed.apply(Event::Finished(
        Outcome::failure("Failed to unlock the bootloader")
            .with_detail("The phone did not answer."),
    ));
    draw_both("assistant-failed", &failed);
}

#[test]
fn the_restore_assistant_is_drawn() {
    let mut ready = simple(read(DemoMode::Flash, Screen::Home, facts(true, true)));
    ready = in_assistant(ready, Screen::RestoreAssistant);
    ready.apply(Event::RawAccess(Ok(())));
    draw_both("restore-assistant-check", &ready);
    let mut confirm = ready;
    confirm.command(Command::Assistant(AssistantCommand::Continue));
    draw(
        "restore-assistant-confirm",
        confirm,
        TALL,
        egui::Theme::Dark,
    );
}

#[test]
fn the_unlock_page_links_to_lumiadb_and_the_assistant() {
    // A stock FFU with Windows Phone 8.1: the donor field shows, with a
    // search on LumiaDB that runs.
    let mut state = read(
        DemoMode::Flash,
        Screen::UnlockBootloader,
        UnlockFacts {
            profile_supported: Some(false),
            ..facts(true, true)
        },
    );
    assert!(page(&mut state, PageCommand::FindDonor).is_some());
    state.apply(Event::Lumiadb(LumiadbEvent::Donor(
        DonorSearch::Downloading {
            name: "RM1104_01078.00053.16236.35018_demo.ffu".to_owned(),
            done: 3 << 20,
            total: 8 << 20,
        },
    )));
    draw("unlock-links", state.clone(), TALL, egui::Theme::Light);
    draw(
        "unlock-links-narrow",
        state.clone(),
        NARROW_TALL,
        egui::Theme::Dark,
    );
    let mut harness = harness(state, TALL, egui::Theme::Light);
    harness.run_steps(2);
    harness
        .get_by_label("Open the step-by-step assistant")
        .click();
    harness.run_steps(2);
    assert_eq!(
        harness.state().actions,
        [Action::Command(Command::Navigate(Screen::UnlockAssistant))]
    );
}
