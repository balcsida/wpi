//! States of the program on the simulated phone, by name: every page, every
//! overlay and the states of the controls that differ.
//!
//! The tests of the frames, the fixtures for the front ends in other
//! languages and the pictures of the apps are all made from these. They
//! are built in memory, without a background thread, and they are the same
//! on every run and every system: the paths in them are invented, and
//! nothing in them comes from the clock.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use wpi_core::Mode;
use wpi_core::sim::{EndlessWait, SimBus};
use wpi_core::sim_lumia::{LumiaProfile, SimLumia};
use wpi_lumiadb::search::FoundKind;

use super::{DEMO_PLATFORM, DemoConfig, DemoLumia, DemoMode, firmware};
use crate::model::{
    AppState, AssistantCommand, Command, Connection, DonorSearch, DownloadRow, DownloadState,
    Engine, Event, FfuChoice, FfuPartition, FfuSummary, LumiadbCommand, LumiadbEvent,
    LumiadbRequest, Outcome, PageCommand, RepositoryFile, RepositoryList, Request, Screen,
    Severity, Sink, UiMode, UnlockFacts,
};

/// A state with its name.
#[derive(Debug, Clone)]
pub struct Scene {
    /// A short name, fit for a file name.
    pub name: &'static str,
    /// The state.
    pub state: AppState,
}

/// The state with this name.
pub fn named(name: &str) -> Option<AppState> {
    all()
        .into_iter()
        .find(|scene| scene.name == name)
        .map(|scene| scene.state)
}

fn scene(name: &'static str, mut state: AppState) -> Scene {
    state.demo = true;
    Scene { name, state }
}

fn simple() -> AppState {
    AppState::new(true)
}

/// A state in Advanced mode, with the log.
fn advanced() -> AppState {
    let mut state = AppState::new(true);
    state.command(Command::SetMode(UiMode::Advanced));
    state
}

fn in_mode(mut state: AppState, mode: UiMode) -> AppState {
    state.command(Command::SetMode(mode));
    state
}

fn at(mut state: AppState, screen: Screen) -> AppState {
    state.command(Command::Navigate(screen));
    state
}

/// What the engine reports about demo phones in these modes, put into a
/// state in Advanced mode.
fn with_phones(starts: &[DemoMode], screen: Screen) -> AppState {
    let bus = SimBus::new();
    bus.on_endless_wait(EndlessWait::GiveUp);
    for (index, start) in starts.iter().enumerate() {
        bus.plug(
            &format!("USB {}", index + 1),
            DemoLumia::new(DemoConfig {
                start: *start,
                ..DemoConfig::default()
            }),
        );
    }
    reported(bus, screen)
}

/// The same for a phone in a mode that the demo phone does not have, such as
/// SimpleIO mode.
fn lumia_in(mode: Mode, screen: Screen) -> AppState {
    let bus = SimBus::new();
    bus.on_endless_wait(EndlessWait::GiveUp);
    bus.plug("USB 1", SimLumia::new(LumiaProfile::default(), mode));
    reported(bus, screen)
}

fn reported(bus: SimBus, screen: Screen) -> AppState {
    let events: Arc<Mutex<Vec<Event>>> = Arc::default();
    let record = Arc::clone(&events);
    let sink: Sink = Arc::new(move |event| {
        if let Ok(mut events) = record.lock() {
            events.push(event);
        }
    });
    let mut engine = Engine::new(bus, sink);
    engine.poll();
    let mut state = advanced();
    let reported: Vec<Event> = events
        .lock()
        .map(|mut events| events.drain(..).collect())
        .unwrap_or_default();
    for event in reported {
        state.apply(event);
    }
    at(state, screen)
}

fn phone(start: DemoMode, screen: Screen) -> AppState {
    with_phones(&[start], screen)
}

fn no_phone(screen: Screen) -> AppState {
    with_phones(&[], screen)
}

/// What a read of the phone tells, with or without files in the repository.
fn facts(spec_b: bool, repository: bool) -> UnlockFacts {
    UnlockFacts {
        mode: wpi_core::Mode::Flash,
        spec_b,
        platform_id: Some(DEMO_PLATFORM.to_owned()),
        root_key_hash: Some(
            "9CFA9AD01D54360D1DB2579C8C642E1C755A8C247E0692523EA9832F6E9DF818".to_owned(),
        ),
        boot_loader_unlocked: false,
        already_unlocked: false,
        unlock_stopped: false,
        engineering_sbl3: false,
        profile_ffu: repository.then(|| PathBuf::from(r"C:\Firmware\RM976_3058.50000.ffu")),
        profile_supported: repository.then_some(true),
        donor_ffu: None,
        loaders: None,
        programmer: repository.then(|| PathBuf::from(r"C:\Firmware\RM976_ede.hex")),
        recovery_ffu: repository,
    }
}

fn read(start: DemoMode, screen: Screen, facts: UnlockFacts) -> AppState {
    let mut state = phone(start, screen);
    state.apply(Event::UnlockFacts(Box::new(facts)));
    state
}

const IMAGE: &str = r"C:\Firmware\RM976_3058.50000.1425.0005.ffu";

/// What an FFU image for a platform holds, as the engine tells it.
fn image(platform: &str) -> FfuChoice {
    let partition = |name: &str, megabytes: u64, present: bool| FfuPartition {
        name: name.to_owned(),
        size: megabytes << 20,
        present,
    };
    FfuChoice::Read(Box::new(FfuSummary {
        path: PathBuf::from(IMAGE),
        platform_id: platform.to_owned(),
        firmware: Some("3058.50000.1425.0005".to_owned()),
        os_version: Some("10.0.10586.107".to_owned()),
        size: 1_503_238_553,
        partial: false,
        partitions: vec![
            partition("SBL1", 1, true),
            partition("UEFI", 2, true),
            partition("EFIESP", 64, true),
            partition("MainOS", 2816, true),
            partition("Data", 4096, false),
        ],
    }))
}

fn lumiadb(state: &mut AppState, command: LumiadbCommand) -> Option<Request> {
    state.command(Command::Page(PageCommand::Lumiadb(command)))
}

/// The Download page a moment after it was opened: the repository was read
/// and the downloads told their folder.
fn download_page(start: Option<DemoMode>) -> AppState {
    let mut state = match start {
        Some(start) => phone(start, Screen::Download),
        None => no_phone(Screen::Download),
    };
    state.apply(Event::Repository(Box::default()));
    state.apply(Event::Lumiadb(LumiadbEvent::Folder(PathBuf::from(
        r"C:\Firmware",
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
        return;
    };
    let Ok(devices) = wpi_lumiadb::catalog::parse_catalog(firmware::CATALOG) else {
        return;
    };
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
        folder: PathBuf::from(r"C:\Firmware\RM-976"),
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

/// One download done, one on its way, one without a total yet, one being
/// checked and one that waits.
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
    queue(&mut state, download_row(2, FoundKind::Ffu, DEMO_FFU, false));
    progress(&mut state, 2, false, 631_360_192, 1_503_238_553);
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
    queue(
        &mut state,
        download_row(4, FoundKind::Ffu, DEMO_OLD_FFU, false),
    );
    progress(&mut state, 4, true, 966_367_641, 1_288_490_188);
    queue(
        &mut state,
        download_row(5, FoundKind::Sbl3, "RM976_demo_ENG_SBL3.bin", false),
    );
    state
}

/// One download that failed, one that was stopped and one that is being
/// stopped.
fn failed_downloads() -> AppState {
    let mut state = download_page(None);
    queue(&mut state, download_row(1, FoundKind::Ffu, DEMO_FFU, false));
    progress(&mut state, 1, false, 104_857_600, 1_503_238_553);
    ends(
        &mut state,
        1,
        None,
        DownloadState::Failed(
            "The connection to the server was lost. Start the download again to go on.".to_owned(),
        ),
    );
    queue(
        &mut state,
        download_row(2, FoundKind::Ffu, DEMO_OLD_FFU, true),
    );
    progress(&mut state, 2, false, 52_428_800, 1_288_490_188);
    ends(&mut state, 2, None, DownloadState::Stopped);
    queue(
        &mut state,
        download_row(3, FoundKind::Emergency, "RM-976.zip", false),
    );
    progress(&mut state, 3, false, 1_048_576, 5_452_595);
    if let Some(row) = state.lumiadb.downloads.iter_mut().find(|row| row.id == 3) {
        row.stopping = true;
    }
    state
}

fn repository() -> RepositoryList {
    let file = |path: &str, about: &str, exists: bool| RepositoryFile {
        path: path.to_owned(),
        about: about.to_owned(),
        exists,
    };
    RepositoryList {
        ffus: vec![
            file(
                r"C:\Firmware\RM976_3058.50000.1425.0005.ffu",
                "Nokia.MSM8226.P6036.1.2, firmware 3058.50000.1425.0005, OS 10.0.10586.107",
                true,
            ),
            file(
                r"D:\Old\RM976_1028.3562.1407.0001.ffu",
                "Nokia.MSM8226.P6036.1.2, firmware 1028.3562.1407.0001, OS 8.10.12393.890",
                false,
            ),
        ],
        sec_wims: Vec::new(),
        emergency: vec![file(
            r"C:\Firmware\RM-976\MPRG8x26_fh.ede",
            "RM-976, programmer with payload",
            true,
        )],
        file: Some(PathBuf::from(r"C:\Firmware\WPInternals.config")),
        last_change: vec!["Added 1 FFU-file.".to_owned()],
    }
}

/// The unlock assistant with everything there, at its checklist.
fn assistant_ready(screen: Screen) -> AppState {
    let state = in_mode(
        read(DemoMode::Flash, Screen::Home, facts(true, true)),
        UiMode::Simple,
    );
    let mut state = at(state, screen);
    state.apply(Event::RawAccess(Ok(())));
    state
}

fn assistant_working() -> AppState {
    let mut state = assistant_ready(Screen::UnlockAssistant);
    state.command(Command::Assistant(AssistantCommand::Continue));
    state.command(Command::Assistant(AssistantCommand::SetRead(true)));
    state.command(Command::Assistant(AssistantCommand::Start));
    state.apply(Event::Started {
        title: "Unlocking bootloader...".to_owned(),
    });
    state.apply(Event::Step("Enabling Test Signing".to_owned()));
    state.apply(Event::Progress { done: 3, total: 10 });
    state
}

/// A flash that runs, as the Flash page shows it.
fn flashing() -> AppState {
    let mut state = phone(DemoMode::Flash, Screen::Flash);
    state.flash.image = image(DEMO_PLATFORM);
    state.apply(Event::Started {
        title: "Flashing original FFU...".to_owned(),
    });
    state.apply(Event::Step("Flashing partitions...".to_owned()));
    state.apply(Event::Progress {
        done: 412,
        total: 1024,
    });
    state.apply(Event::Cancellable);
    state
}

/// Every scene.
pub fn all() -> Vec<Scene> {
    let mut scenes = vec![
        scene("disclaimer", AppState::new(false)),
        scene("home", simple()),
        scene(
            "home-phone",
            in_mode(phone(DemoMode::Normal, Screen::Home), UiMode::Simple),
        ),
        scene(
            "home-flash-read",
            in_mode(
                read(DemoMode::Flash, Screen::Home, facts(true, true)),
                UiMode::Simple,
            ),
        ),
        scene(
            "home-two-phones",
            in_mode(
                with_phones(&[DemoMode::Normal, DemoMode::Flash], Screen::Home),
                UiMode::Simple,
            ),
        ),
        scene(
            "home-simple-io",
            in_mode(lumia_in(Mode::SimpleIo, Screen::Home), UiMode::Simple),
        ),
        scene("home-advanced", phone(DemoMode::Normal, Screen::Home)),
        scene("help", at(simple(), Screen::Help)),
        scene("getting-started", no_phone(Screen::GettingStarted)),
        scene("about", no_phone(Screen::About)),
        scene("info-no-phone", no_phone(Screen::Info)),
        scene(
            "info-two-phones",
            with_phones(&[DemoMode::Normal, DemoMode::Flash], Screen::Info),
        ),
    ];

    for (start, info, manual) in [
        (DemoMode::Normal, "info-normal", "manual-mode-normal"),
        (DemoMode::Label, "info-label", "manual-mode-label"),
        (DemoMode::BootManager, "info-bootmgr", "manual-mode-bootmgr"),
        (DemoMode::Flash, "info-flash", "manual-mode-flash"),
        (
            DemoMode::PhoneInfo,
            "info-phoneinfo",
            "manual-mode-phoneinfo",
        ),
        (
            DemoMode::MassStorage,
            "info-massstorage",
            "manual-mode-massstorage",
        ),
    ] {
        scenes.push(scene(info, phone(start, Screen::Info)));
        scenes.push(scene(manual, phone(start, Screen::ManualMode)));
    }

    let mut reading = phone(DemoMode::Normal, Screen::Info);
    reading.info = None;
    scenes.push(scene("info-reading", reading));

    let mut failed = phone(DemoMode::Normal, Screen::Info);
    if let Connection::Connected { device, .. } = failed.connection.clone() {
        failed.apply(Event::ConnectFailed {
            device,
            error: "The phone did not answer in time.".to_owned(),
        });
    }
    scenes.push(scene("info-failed", failed.clone()));
    scenes.push(scene(
        "home-failed",
        in_mode(at(failed, Screen::Home), UiMode::Simple),
    ));

    // Flash, Dump, Backup.
    scenes.push(scene("flash", no_phone(Screen::Flash)));
    let mut state = phone(DemoMode::Flash, Screen::Flash);
    state.flash.image = FfuChoice::Reading(PathBuf::from(IMAGE));
    scenes.push(scene("flash-reading", state));
    let mut state = phone(DemoMode::Flash, Screen::Flash);
    state.flash.image = FfuChoice::Failed {
        path: PathBuf::from(r"C:\Firmware\notes.txt"),
        error: "This is not an FFU image: the signature of the security header is missing."
            .to_owned(),
    };
    scenes.push(scene("flash-not-an-image", state));
    let mut state = phone(DemoMode::Flash, Screen::Flash);
    state.flash.image = image(DEMO_PLATFORM);
    scenes.push(scene("flash-ready", state.clone()));
    state.command(Command::StartFlash);
    scenes.push(scene("flash-confirm", state));
    let mut state = phone(DemoMode::Flash, Screen::Flash);
    state.flash.image = image("Nokia.MSM8974.P6077.1.0");
    scenes.push(scene("flash-other-platform", state.clone()));
    state.command(Command::SetFlashAnyway(true));
    scenes.push(scene("flash-anyway", state));

    scenes.push(scene("dump", no_phone(Screen::Dump)));
    let mut state = no_phone(Screen::Dump);
    state.dump.image = image(DEMO_PLATFORM);
    state.command(Command::SetDumpPartition("UEFI".to_owned(), false));
    state.command(Command::SetDumpCompress(true));
    state.command(Command::ChooseDumpFolder(PathBuf::from(r"C:\Dumps")));
    scenes.push(scene("dump-image", state));

    scenes.push(scene("backup", no_phone(Screen::Backup)));
    let mut state = phone(DemoMode::Normal, Screen::Backup);
    state.command(Command::ChooseBackupFile(PathBuf::from(
        r"C:\Backups\Partitions.xml",
    )));
    state.command(Command::Page(PageCommand::ChooseBackupArchive(
        PathBuf::from(r"C:\Backups\Backup.zip"),
    )));
    state.command(Command::Page(PageCommand::ChooseBackupPart(
        crate::model::Part::Efiesp,
        Some(PathBuf::from(r"C:\Backups\EFIESP.bin")),
    )));
    scenes.push(scene("backup-files", state));

    // The pages of the unlock.
    scenes.push(scene("unlock-no-phone", no_phone(Screen::UnlockBootloader)));
    scenes.push(scene(
        "unlock-unread",
        phone(DemoMode::Normal, Screen::UnlockBootloader),
    ));
    scenes.push(scene(
        "unlock-spec-b",
        read(DemoMode::Flash, Screen::UnlockBootloader, facts(true, true)),
    ));
    scenes.push(scene(
        "unlock-spec-b-nothing",
        read(
            DemoMode::Flash,
            Screen::UnlockBootloader,
            facts(true, false),
        ),
    ));
    let mut state = read(
        DemoMode::Flash,
        Screen::UnlockBootloader,
        facts(false, true),
    );
    state.command(Command::Page(PageCommand::ChooseLoaders(PathBuf::from(
        r"C:\Firmware\Loaders",
    ))));
    state.command(Command::Page(PageCommand::ChooseSbl3(Some(PathBuf::from(
        r"C:\Firmware\RM976_ENG_SBL3.bin",
    )))));
    state.command(Command::Page(PageCommand::ChooseMounted(Some(
        PathBuf::from(r"E:\"),
    ))));
    scenes.push(scene("unlock-spec-a", state));
    let mut state = read(DemoMode::Flash, Screen::UnlockBootloader, facts(true, true));
    state.confirmation = state.unlock_question();
    scenes.push(scene("unlock-confirm", state));
    scenes.push(scene(
        "restore-unread",
        phone(DemoMode::Normal, Screen::RestoreBootloader),
    ));
    scenes.push(scene(
        "restore-spec-b",
        read(
            DemoMode::Flash,
            Screen::RestoreBootloader,
            facts(true, true),
        ),
    ));
    scenes.push(scene(
        "restore-spec-a-nothing",
        read(
            DemoMode::Flash,
            Screen::RestoreBootloader,
            facts(false, false),
        ),
    ));
    scenes.push(scene(
        "root-enable",
        phone(DemoMode::MassStorage, Screen::EnableRootAccess),
    ));
    let mut state = no_phone(Screen::EnableRootAccess);
    state.command(Command::Page(PageCommand::ChooseImage(
        crate::model::ImageCard::Root,
        crate::model::ImageFile::Efiesp,
        Some(PathBuf::from(r"C:\Dumps\EFIESP.bin")),
    )));
    scenes.push(scene("root-enable-images", state));
    scenes.push(scene(
        "root-disable",
        phone(DemoMode::MassStorage, Screen::DisableRootAccess),
    ));

    // Download.
    let mut unread = no_phone(Screen::Download);
    unread.download.list = None;
    scenes.push(scene("download-opening", unread));
    scenes.push(scene("download", download_page(None)));
    let mut state = download_page(Some(DemoMode::Normal));
    lumiadb(&mut state, LumiadbCommand::Search);
    scenes.push(scene("download-searching", state));
    let mut state = download_page(Some(DemoMode::Normal));
    searched(&mut state);
    lumiadb(&mut state, LumiadbCommand::Select(0, true));
    scenes.push(scene("download-results", state));
    scenes.push(scene("download-running", running_downloads()));
    scenes.push(scene(
        "download-running-simple",
        in_mode(running_downloads(), UiMode::Simple),
    ));
    scenes.push(scene("download-failed", failed_downloads()));
    let mut state = download_page(None);
    state.apply(Event::Repository(Box::new(repository())));
    scenes.push(scene("download-repository", state));

    // The assistants.
    scenes.push(scene(
        "assistant-check-empty",
        at(simple(), Screen::UnlockAssistant),
    ));
    let state = in_mode(
        read(DemoMode::Flash, Screen::Home, facts(true, false)),
        UiMode::Simple,
    );
    let mut state = at(state, Screen::UnlockAssistant);
    state.apply(Event::RawAccess(Err("Access is denied.".to_owned())));
    state.apply(Event::Lumiadb(LumiadbEvent::Donor(
        DonorSearch::Downloading {
            name: "RM1104_01078.00053.16236.35018_demo.ffu".to_owned(),
            done: 3 << 20,
            total: 8 << 20,
        },
    )));
    scenes.push(scene("assistant-check-missing", state));
    scenes.push(scene(
        "assistant-check",
        assistant_ready(Screen::UnlockAssistant),
    ));
    scenes.push(scene(
        "assistant-check-advanced",
        in_mode(assistant_ready(Screen::UnlockAssistant), UiMode::Advanced),
    ));
    let mut state = assistant_ready(Screen::UnlockAssistant);
    state.command(Command::Assistant(AssistantCommand::Continue));
    scenes.push(scene("assistant-confirm", state.clone()));
    state.command(Command::Assistant(AssistantCommand::SetRead(true)));
    scenes.push(scene("assistant-confirm-read", state));
    scenes.push(scene("assistant-working", assistant_working()));
    let mut state = assistant_working();
    // The words of a real run: what to do first, then why.
    state.apply(Event::ManualReset(crate::model::env::restart_request(
        "The phone is not responding.",
    )));
    scenes.push(scene("assistant-working-reset", state));
    let mut state = assistant_working();
    state.apply(Event::Finished(Outcome::success("Bootloader unlocked!")));
    scenes.push(scene("assistant-done", state));
    let mut state = assistant_working();
    state.apply(Event::Step("Create backup partition...".to_owned()));
    state.apply(Event::Finished(
        Outcome::failure("Failed to unlock the bootloader")
            .with_detail("The phone did not answer."),
    ));
    scenes.push(scene("assistant-failed", state));
    scenes.push(scene(
        "restore-assistant-check",
        assistant_ready(Screen::RestoreAssistant),
    ));
    let mut state = assistant_ready(Screen::RestoreAssistant);
    state.command(Command::Assistant(AssistantCommand::Continue));
    scenes.push(scene("restore-assistant-confirm", state));

    // An operation, how it ends, and the log.
    scenes.push(scene("operation", flashing()));
    scenes.push(scene(
        "operation-other-page",
        in_mode(at(flashing(), Screen::Home), UiMode::Simple),
    ));
    let mut state = flashing();
    state.command(Command::CancelOperation);
    scenes.push(scene("operation-cancelling", state));
    let mut state = phone(DemoMode::Normal, Screen::ManualMode);
    state.apply(Event::Started {
        title: "Switching to Flash mode...".to_owned(),
    });
    state.apply(Event::Detail("Attempt 2 of 3".to_owned()));
    // The words of a real run: what to do first, then why.
    state.apply(Event::ManualReset(crate::model::env::restart_request(
        "The phone is not responding.",
    )));
    scenes.push(scene("operation-reset", state));
    let mut state = flashing();
    state.apply(Event::Finished(Outcome::success(
        "The phone was flashed and restarts now.",
    )));
    scenes.push(scene("result", state));
    let mut state = flashing();
    state.apply(Event::Finished(
        Outcome::failure("The flash failed").with_detail(
            "The phone stopped answering at 40 %. Start it in flash mode and flash the image \
             again.",
        ),
    ));
    scenes.push(scene("result-failed", state));

    let mut state = with_phones(&[DemoMode::Normal, DemoMode::Flash], Screen::Info);
    if let Some(device) = state.devices.first().cloned() {
        state.command(Command::UsePhone(device.socket.clone()));
        state.apply(Event::Connected {
            device,
            mode: wpi_core::Mode::Normal,
        });
    }
    state.apply(Event::BusFailed("Access is denied.".to_owned()));
    state.now = Duration::from_secs(75);
    state.apply(Event::Log(
        Severity::Warning,
        "The phone took long to answer.".to_owned(),
    ));
    state.apply(Event::Log(
        Severity::Error,
        "The answer of the phone is not JSON.".to_owned(),
    ));
    scenes.push(scene("log", state.clone()));
    state.command(Command::SetShowLog(false));
    scenes.push(scene("log-hidden", state));

    let mut state = no_phone(Screen::GettingStarted);
    state.command(Command::ShowDisclaimer);
    scenes.push(scene("disclaimer-again", state));

    scenes
}
