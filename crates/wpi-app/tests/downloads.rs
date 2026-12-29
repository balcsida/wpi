//! The firmware downloads of the Download page, from what the user does to
//! the file in the repository.
//!
//! No test makes a network request: the server is a host in memory with the
//! invented catalog and files of the demo, the folder is a temporary one and
//! the settings are in memory.

use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use wpi_app::demo::firmware::{self, MemoryHost};
use wpi_app::demo::{self, DemoBus, DemoConfig, DemoLumia, DemoMode};
use wpi_app::model::download::{NOTHING_SELECTED, SEARCHING, real_clients_made};
use wpi_app::model::{
    AppState, Command, Context, Disks, DownloadState, Downloads, Environment, Event,
    LumiadbCommand, LumiadbEvent, Operation, Outcome, PageCommand, Request, Screen, Settings,
    Severity, Worker,
};
use wpi_core::sim::{EndlessWait, SimBus};
use wpi_core::{Bus, Mode};
use wpi_lumiadb::catalog::{self, Hosts};
use wpi_lumiadb::http::HttpClient;
use wpi_lumiadb::search::{self, FoundKind};
use wpi_repo::Config;

/// How long a test waits for something before it gives up.
const PATIENCE: Duration = Duration::from_secs(60);

const NEWEST_FFU: &str = "RM976_3058.50000.1425.0005_demo.ffu";
const OLDER_FFU: &str = "RM976_1028.3562.1407.0001_demo.ffu";

fn bus() -> SimBus {
    let bus = SimBus::new();
    bus.on_endless_wait(EndlessWait::GiveUp);
    bus
}

/// The server of a test and the folder its downloads go to.
struct Server {
    host: Arc<MemoryHost>,
    hosts: Hosts,
    folder: tempfile::TempDir,
}

impl Server {
    /// The host of the demo: its catalog and every file in it.
    fn new(pace: Option<(usize, Duration)>) -> Self {
        let (host, hosts) = firmware::host(pace);
        Self::with(host, hosts)
    }

    fn with(host: MemoryHost, hosts: Hosts) -> Self {
        Server {
            host: Arc::new(host),
            hosts,
            folder: tempfile::tempdir().unwrap(),
        }
    }

    fn downloads(&self) -> Downloads {
        let client: Arc<dyn HttpClient> = self.host.clone();
        Downloads::with(client, self.hosts.clone(), self.folder.path())
    }

    /// Where the files of the simulated phone land.
    fn product_folder(&self) -> PathBuf {
        self.folder.path().join("RM-976")
    }
}

/// The state of the app and the worker behind it, joined the way the window
/// joins them.
struct Rig<B: Bus> {
    state: AppState,
    worker: Worker<B>,
    seen: Vec<Event>,
}

impl Rig<SimBus> {
    fn new(bus: &SimBus, server: &Server) -> Self {
        let environment =
            Environment::simulated(bus, Disks::none(), Settings::in_memory(Config::default()))
                .with_downloads(server.downloads());
        Rig::on(Worker::spawn_with(bus.clone(), environment, None, || {}))
    }
}

impl<B: Bus> Rig<B> {
    fn on(worker: Worker<B>) -> Self {
        Rig {
            state: AppState::new(true),
            worker,
            seen: Vec::new(),
        }
    }

    fn take_in(&mut self, event: Event) {
        self.seen.push(event.clone());
        self.state.apply(event);
    }

    /// Takes events in until `done` holds.
    fn until(&mut self, what: &str, done: impl Fn(&AppState) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(&self.state) {
            assert!(
                Instant::now() < deadline,
                "waited too long for {what}: {:#?}",
                self.state.lumiadb
            );
            if let Some(event) = self.worker.next_event(Duration::from_millis(50)) {
                self.take_in(event);
            }
        }
    }

    /// Takes events in until one that is `wanted` arrives, and returns it.
    fn until_event(&mut self, what: &str, wanted: impl Fn(&Event) -> bool) -> Event {
        let deadline = Instant::now() + PATIENCE;
        loop {
            assert!(
                Instant::now() < deadline,
                "waited too long for {what}: {:#?}",
                self.state.lumiadb
            );
            if let Some(event) = self.worker.next_event(Duration::from_millis(50)) {
                self.take_in(event.clone());
                if wanted(&event) {
                    return event;
                }
            }
        }
    }

    /// What the user does on the page.
    fn page(&mut self, command: LumiadbCommand) {
        if let Some(request) = self
            .state
            .command(Command::Page(PageCommand::Lumiadb(command)))
        {
            self.worker.send(request);
        }
    }

    fn phone(&mut self, product_type: &str, product_code: &str) {
        self.page(LumiadbCommand::SetProductType(product_type.to_owned()));
        self.page(LumiadbCommand::SetProductCode(product_code.to_owned()));
    }

    fn search(&mut self) {
        self.page(LumiadbCommand::Search);
        self.until("the search", |state| !state.lumiadb.searching);
    }

    /// Waits until every found file has its size, so that no request for a
    /// size is on its way when the test changes the server.
    fn sizes(&mut self) {
        self.until("the sizes", |state| {
            state.lumiadb.found.iter().all(|row| row.size.is_some())
        });
    }

    /// Waits for the next time that a download ends, and returns how.
    fn ended(&mut self, id: u64) -> DownloadState {
        let event = self.until_event("the end of the download", |event| {
            matches!(
                event,
                Event::Lumiadb(LumiadbEvent::State { id: of, state })
                    if *of == id && !state.is_active()
            )
        });
        match event {
            Event::Lumiadb(LumiadbEvent::State { state, .. }) => state,
            other => panic!("{other:?}"),
        }
    }

    fn all_ended(&mut self, count: usize) {
        self.until("the downloads", |state| {
            state.lumiadb.downloads.len() == count
                && state
                    .lumiadb
                    .downloads
                    .iter()
                    .all(|row| !row.state.is_active())
        });
    }

    fn found_names(&self) -> Vec<&str> {
        let found = &self.state.lumiadb.found;
        found.iter().map(|row| row.file.name.as_str()).collect()
    }

    fn logged(&self, severity: Severity, text: &str) -> bool {
        self.state
            .log
            .iter()
            .any(|line| line.severity == severity && line.text.contains(text))
    }

    fn config(&self) -> Config {
        self.worker.environment().settings.config()
    }
}

fn ffu_added(name: &str) -> DownloadState {
    DownloadState::Done(format!("\"{name}\" was added to the repository."))
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

#[test]
fn a_search_fills_the_list_and_the_status() {
    let server = Server::new(None);
    let mut rig = Rig::new(&bus(), &server);

    // The downloads tell where they go before anything is asked for.
    rig.until("the folder", |state| state.lumiadb.folder.is_some());
    assert_eq!(
        rig.state.lumiadb.folder.as_deref(),
        Some(server.folder.path())
    );
    // On at the start, as in the original.
    assert!(rig.state.lumiadb.partial);

    // With nothing to look up, the server is not asked.
    rig.page(LumiadbCommand::Search);
    assert_eq!(
        rig.state.lumiadb.status.as_deref(),
        Some("Fill in the product type of the phone, for example RM-1085.")
    );
    assert!(!rig.state.lumiadb.searching);
    assert_eq!(server.host.requests(), 0);

    // The type and the code as a user types them.
    rig.phone(" rm976", "059v1r8 ");
    rig.page(LumiadbCommand::Search);
    assert!(rig.state.lumiadb.searching);
    assert_eq!(rig.state.lumiadb.status.as_deref(), Some(SEARCHING));
    rig.until("the search", |state| !state.lumiadb.searching);
    assert_eq!(rig.state.lumiadb.status, None);
    // The FFU images for the product code with the newest first, then the
    // emergency files.
    assert_eq!(
        rig.found_names(),
        [
            "RM976_3058.50000.1425.0005_demo.ffu  (8.10.14234.375)",
            "RM976_1028.3562.1407.0001_demo.ffu  (8.10.12397.895)",
            "RM-976 emergency-files",
        ]
    );
    let kinds: Vec<FoundKind> = rig
        .state
        .lumiadb
        .found
        .iter()
        .map(|row| row.file.kind)
        .collect();
    assert_eq!(
        kinds,
        [FoundKind::Ffu, FoundKind::Ffu, FoundKind::Emergency]
    );
    assert!(!rig.state.lumiadb.any_selected());

    // The sizes of a short list come after it.
    rig.sizes();
    for row in &rig.state.lumiadb.found {
        let bytes = server
            .host
            .get_bytes(&row.file.url)
            .expect("the host has it");
        assert_eq!(row.size, Some(bytes.len() as u64), "{}", row.file.name);
    }

    // Without a product code: every FFU image of the type.
    rig.phone("RM-976", "");
    rig.search();
    assert_eq!(rig.state.lumiadb.found.len(), 4);
    assert_eq!(rig.state.lumiadb.status, None);
    rig.sizes();

    // A type that LumiaDB does not know. The catalog is not fetched again.
    let requests = server.host.requests();
    rig.phone("RM-999", "");
    rig.search();
    assert_eq!(
        rig.state.lumiadb.status.as_deref(),
        Some("LumiaDB has no files for RM-999.")
    );
    assert!(rig.state.lumiadb.found.is_empty());
    assert_eq!(server.host.requests(), requests);

    // A product code alone finds its phone type, which has an engineering
    // SBL3.
    rig.phone("", "059DEM2");
    rig.search();
    assert_eq!(rig.state.lumiadb.product_type, "RM-821");
    assert_eq!(
        rig.found_names(),
        [
            "RM821_3051.50009.1451.1009_demo.ffu  (8.10.14234.375)",
            "RM-821 emergency-files",
            "Engineering SBL3 (RM821_demo_ENG_SBL3.bin)",
        ]
    );

    // The code of another variant: its FFU images are offered, with a note.
    rig.phone("RM-976", "059XXXX");
    rig.search();
    let status = rig.state.lumiadb.status.clone().unwrap_or_default();
    assert!(
        status.starts_with("LumiaDB has no FFU for product code 059XXXX."),
        "{status}"
    );
    assert_eq!(rig.state.lumiadb.found.len(), 4);
    assert_eq!(real_clients_made(), 0);
}

#[test]
fn a_long_list_is_not_asked_for_its_sizes() {
    // Twelve FFU images: more than the ten that sizes are looked up for.
    let firmwares: Vec<String> = (0..12)
        .map(|number| {
            format!(
                r#"{{ "packageTitle": "RM-1000 VAR {number}", "firmware": "1000.0.0.{number}",
                      "os": "Windows Phone 8.1 - 8.10.{number}", "productCode": "059L{number:03}",
                      "ffuFilename": "RM1000_{number}.ffu" }}"#
            )
        })
        .collect();
    let catalog = format!(
        r#"[{{ "hardwareModel": "RM-1000", "phoneModel": "Long", "variant": "Test",
               "firmwares": [{}] }}]"#,
        firmwares.join(",")
    );
    let hosts = firmware::hosts();
    let host = MemoryHost::new();
    host.put(&hosts.catalog, catalog.into_bytes());
    let server = Server::with(host, hosts);
    let mut rig = Rig::new(&bus(), &server);

    rig.phone("RM-1000", "");
    rig.search();
    assert_eq!(rig.state.lumiadb.found.len(), 12);
    // Newest first.
    assert_eq!(rig.found_names()[0], "RM1000_11.ffu  (8.10.11)");
    // Nothing more comes: the catalog was the only request.
    std::thread::sleep(Duration::from_millis(300));
    while let Some(event) = rig.worker.next_event(Duration::from_millis(50)) {
        rig.take_in(event);
    }
    assert!(rig.state.lumiadb.found.iter().all(|row| row.size.is_none()));
    assert_eq!(server.host.requests(), 1);
}

#[test]
fn a_search_without_a_connection_says_what_to_do() {
    let server = Server::new(None);
    server.host.set_offline(true);
    let mut rig = Rig::new(&bus(), &server);
    rig.phone("RM-976", "059V1R8");
    rig.search();
    let said = "LumiaDB could not be reached (the simulated server is offline). Check the \
                internet connection and search again.";
    assert_eq!(rig.state.lumiadb.status.as_deref(), Some(said));
    assert!(rig.state.lumiadb.found.is_empty());
    assert!(rig.logged(Severity::Error, said));

    // "Download all" needs the catalog as well.
    rig.page(LumiadbCommand::DownloadAll);
    rig.until("the answer", |state| !state.lumiadb.searching);
    assert_eq!(rig.state.lumiadb.status.as_deref(), Some(said));
    assert!(rig.state.lumiadb.downloads.is_empty());

    // The catalog is asked for again when the connection is back.
    server.host.set_offline(false);
    rig.search();
    assert_eq!(rig.state.lumiadb.found.len(), 3);
}

#[test]
fn without_a_server_of_its_own_a_run_has_no_network() {
    // What the tests of the screens and of the operations get.
    let worker = Worker::spawn(bus(), || {});
    let mut rig = Rig::on(worker);
    rig.phone("RM-976", "059V1R8");
    rig.search();
    assert_eq!(
        rig.state.lumiadb.status.as_deref(),
        Some(
            "LumiaDB could not be reached (this run of the program makes no network requests). \
             Check the internet connection and search again."
        )
    );
    assert_eq!(real_clients_made(), 0);
}

// ---------------------------------------------------------------------------
// The product type and code of the connected phone
// ---------------------------------------------------------------------------

fn phone_in(mode: DemoMode) -> DemoLumia {
    DemoLumia::new(DemoConfig {
        start: mode,
        ..DemoConfig::default()
    })
}

/// Whether an operation ran or the phone left: what a switch to another
/// mode would show.
fn phone_was_touched(seen: &[Event]) -> bool {
    seen.iter().any(|event| {
        matches!(
            event,
            Event::Started { .. } | Event::Step(_) | Event::Disconnected
        )
    })
}

#[test]
fn the_type_and_code_come_from_the_phone_without_a_mode_switch() {
    let bus = bus();
    bus.plug("1", phone_in(DemoMode::Normal));
    let server = Server::new(None);
    let mut rig = Rig::new(&bus, &server);
    rig.until("the phone", |state| state.info.is_some());
    assert_eq!(rig.state.lumiadb.product_type, "RM-976");
    assert_eq!(rig.state.lumiadb.product_code, "059V1R8");

    // Opening the page asks for the repository only.
    assert_eq!(
        rig.state.command(Command::Navigate(Screen::Download)),
        Some(Request::ListRepository)
    );
    // What the phone told is enough for a search.
    rig.search();
    assert_eq!(rig.state.lumiadb.found.len(), 3);

    // What the user typed stays when the phone is read again.
    let read_again = |rig: &mut Rig<SimBus>| {
        let request = rig.state.command(Command::Refresh).expect("a request");
        rig.worker.send(request);
        rig.until_event("the info", |event| matches!(event, Event::Info(_)));
    };
    rig.page(LumiadbCommand::SetProductType("RM-821".to_owned()));
    read_again(&mut rig);
    assert_eq!(rig.state.lumiadb.product_type, "RM-821");
    assert_eq!(rig.state.lumiadb.product_code, "059V1R8");
    // An emptied field is filled in again.
    rig.page(LumiadbCommand::SetProductType(String::new()));
    read_again(&mut rig);
    assert_eq!(rig.state.lumiadb.product_type, "RM-976");

    // The phone was read in the mode it was in, and is still in it.
    assert_eq!(rig.state.mode(), Some(Mode::Normal));
    assert!(!phone_was_touched(&rig.seen), "{:#?}", rig.seen);
}

#[test]
fn the_type_and_code_are_taken_in_every_mode_that_tells_them() {
    for mode in [DemoMode::Label, DemoMode::PhoneInfo] {
        let bus = bus();
        bus.plug("1", phone_in(mode));
        let server = Server::new(None);
        let mut rig = Rig::new(&bus, &server);
        rig.until("the phone", |state| state.info.is_some());
        assert_eq!(rig.state.lumiadb.product_type, "RM-976", "{mode:?}");
        assert_eq!(rig.state.lumiadb.product_code, "059V1R8", "{mode:?}");
        assert!(!phone_was_touched(&rig.seen), "{mode:?}");
    }
}

#[test]
fn a_phone_that_does_not_tell_its_type_is_left_in_its_mode() {
    // The original restarts a phone in flash mode into the phone info
    // application to ask. This program leaves the fields to the user.
    let bus = bus();
    bus.plug("1", phone_in(DemoMode::Flash));
    let server = Server::new(None);
    let mut rig = Rig::new(&bus, &server);
    rig.until("the phone", |state| state.info.is_some());
    rig.until("the folder", |state| state.lumiadb.folder.is_some());
    assert_eq!(rig.state.lumiadb.product_type, "");
    assert_eq!(rig.state.lumiadb.product_code, "");
    assert_eq!(rig.state.mode(), Some(Mode::Flash));
    assert!(!phone_was_touched(&rig.seen), "{:#?}", rig.seen);
}

// ---------------------------------------------------------------------------
// Downloads
// ---------------------------------------------------------------------------

#[test]
fn download_all_takes_what_the_library_chooses() {
    let server = Server::new(None);
    let mut rig = Rig::new(&bus(), &server);
    rig.phone("RM-976", "059V1R8");
    rig.page(LumiadbCommand::DownloadAll);
    assert!(rig.state.lumiadb.searching);
    rig.all_ended(2);
    assert!(!rig.state.lumiadb.searching);
    assert_eq!(rig.state.lumiadb.status, None);
    // The list of the search is shown as well.
    assert_eq!(rig.state.lumiadb.found.len(), 3);

    // The choice is the one of the library: the emergency files and the
    // newest FFU image for the product code.
    let devices = catalog::parse_catalog(firmware::CATALOG).unwrap();
    let found = search::find_files(&devices, &server.hosts, Some("RM-976"), Some("059V1R8"));
    let chosen = search::choose_download_all(&found, Some("059V1R8"));
    let chosen: Vec<&str> = chosen.files.iter().map(|file| file.url.as_str()).collect();
    assert_eq!(chosen.len(), 2);
    let rows = &rig.state.lumiadb.downloads;
    let urls: Vec<&str> = rows.iter().map(|row| row.url.as_str()).collect();
    assert_eq!(urls, chosen);
    assert_eq!(
        (rows[0].kind, rows[1].kind),
        (FoundKind::Emergency, FoundKind::Ffu)
    );
    // Only an FFU image is downloaded in part.
    assert!(!rows[0].partial);
    assert!(rows[1].partial);
    // Each row ends with the size of its file.
    for row in rows {
        assert!(row.total > 0 && row.done == row.total, "{row:?}");
    }

    // The emergency files were unpacked and imported, the part of the image
    // was added.
    assert_eq!(
        rows[0].state,
        DownloadState::Done("Added emergency files for 1 product type.".to_owned())
    );
    let part = "RM976_3058.50000.1425.0005_demo.ffupart";
    assert_eq!(
        rows[1].state,
        DownloadState::Done(format!(
            "\"{part}\" was added to the repository. It holds the part of the FFU-file that \
             unlocking and Mass Storage mode need."
        ))
    );
    let folder = server.product_folder();
    assert_eq!(rows[1].folder, folder);
    for file in ["RM-976.zip", "MPRG_demo_fh.ede", "RM976_fh.edp", part] {
        assert!(folder.join(file).is_file(), "{file}");
    }
    assert!(!folder.join(NEWEST_FFU).exists());
    let config = rig.config();
    assert_eq!(config.emergency_repository.len(), 1);
    let [entry] = config.ffu_repository.as_slice() else {
        panic!("{:?}", config.ffu_repository);
    };
    assert_eq!(entry.path.as_deref(), folder.join(part).to_str());
    assert_eq!(entry.os_version.as_deref(), Some("8.10.14234.375"));
    // The repository on the page shows both.
    let list = rig.state.download.list.as_ref().expect("the repository");
    assert_eq!((list.ffus.len(), list.emergency.len()), (1, 1));
    assert!(rig.logged(Severity::Info, "was added to the repository"));
    assert!(rig.logged(Severity::Info, "Added emergency files for 1 product type."));
}

#[test]
fn download_all_without_a_product_code_takes_the_emergency_files_only() {
    let server = Server::new(None);
    let mut rig = Rig::new(&bus(), &server);
    rig.phone("RM-976", "");
    rig.page(LumiadbCommand::DownloadAll);
    rig.all_ended(1);
    assert_eq!(
        rig.state.lumiadb.status.as_deref(),
        Some(
            "Only the emergency files are downloaded. Fill in the product code to have the FFU \
             picked as well, or use Search and choose one."
        )
    );
    assert_eq!(rig.state.lumiadb.downloads[0].kind, FoundKind::Emergency);
    assert!(rig.config().ffu_repository.is_empty());
}

#[test]
fn a_download_reports_progress_and_adds_the_ffu_to_the_repository() {
    // Slow enough to see the bytes arrive.
    let server = Server::new(Some((1024, Duration::from_millis(25))));
    let mut rig = Rig::new(&bus(), &server);
    rig.phone("RM-976", "059V1R8");
    rig.page(LumiadbCommand::SetPartial(false));
    rig.search();
    rig.sizes();

    // Nothing is ticked yet.
    rig.page(LumiadbCommand::DownloadSelected);
    assert_eq!(rig.state.lumiadb.status.as_deref(), Some(NOTHING_SELECTED));
    assert!(rig.state.lumiadb.downloads.is_empty());

    rig.page(LumiadbCommand::Select(0, true));
    assert!(rig.state.lumiadb.any_selected());
    rig.page(LumiadbCommand::DownloadSelected);
    // The file is on the list of downloads now, not ticked any more.
    assert!(!rig.state.lumiadb.any_selected());
    rig.until("the download", |state| !state.lumiadb.downloads.is_empty());
    assert!(rig.state.lumiadb.is_active());

    // Leaving the page does not stop it.
    rig.state.command(Command::Navigate(Screen::Info));
    rig.all_ended(1);
    assert!(!rig.state.lumiadb.is_active());

    let row = rig.state.lumiadb.downloads[0].clone();
    let image = server.host.get_bytes(&row.url).expect("the host has it");
    let size = image.len() as u64;
    assert_eq!(row.name, NEWEST_FFU);
    assert!(!row.partial);
    assert_eq!(row.state, ffu_added(NEWEST_FFU));
    assert_eq!((row.done, row.total), (size, size));
    assert_eq!(row.fraction(), Some(1.0));

    // On the way, the bytes done went up to the total.
    let downloading: Vec<u64> = rig
        .seen
        .iter()
        .filter_map(|event| match event {
            Event::Lumiadb(LumiadbEvent::Progress {
                id,
                checking: false,
                done,
                total,
                ..
            }) if *id == row.id => {
                assert_eq!(*total, size);
                Some(*done)
            }
            _ => None,
        })
        .collect();
    assert!(
        downloading.iter().any(|done| *done > 0 && *done < size),
        "{downloading:?}"
    );
    assert!(
        downloading.windows(2).all(|pair| pair[0] <= pair[1]),
        "{downloading:?}"
    );

    // The image is in the folder of its product type, and in the repository
    // with what was read from it.
    let path = server.product_folder().join(NEWEST_FFU);
    assert_eq!(std::fs::read(&path).unwrap(), image);
    let config = rig.config();
    let [entry] = config.ffu_repository.as_slice() else {
        panic!("{:?}", config.ffu_repository);
    };
    assert_eq!(entry.path.as_deref(), path.to_str());
    assert_eq!(entry.platform_id.as_deref(), Some("Nokia.MSM8226.P6036"));
    assert_eq!(
        entry.firmware_version.as_deref(),
        Some("3058.50000.1425.0005")
    );
    assert_eq!(entry.os_version.as_deref(), Some("8.10.14234.375"));

    // The page of the repository and the log were told.
    let list = rig.state.download.list.as_ref().expect("the repository");
    assert_eq!(list.ffus.len(), 1);
    assert_eq!(
        list.last_change,
        [format!("\"{NEWEST_FFU}\" was added to the repository.")]
    );
    assert!(rig.logged(Severity::Info, &format!("Downloading {NEWEST_FFU} to ")));
    assert!(rig.logged(
        Severity::Info,
        &format!("\"{NEWEST_FFU}\" was added to the repository.")
    ));

    // The same file again keeps its row, and nothing is fetched: it is there.
    let requests = server.host.requests();
    rig.page(LumiadbCommand::Select(0, true));
    rig.page(LumiadbCommand::DownloadSelected);
    assert_eq!(rig.ended(row.id), ffu_added(NEWEST_FFU));
    assert_eq!(rig.state.lumiadb.downloads.len(), 1);
    assert_eq!(server.host.requests(), requests);
    assert_eq!(rig.config().ffu_repository.len(), 1);

    // The list is cleared of what has ended.
    assert!(rig.state.lumiadb.any_finished());
    rig.page(LumiadbCommand::ClearFinished);
    assert!(rig.state.lumiadb.downloads.is_empty());
}

#[test]
fn an_engineering_sbl3_is_only_saved() {
    let server = Server::new(None);
    let mut rig = Rig::new(&bus(), &server);
    rig.phone("RM-821", "");
    rig.search();
    let index = rig
        .state
        .lumiadb
        .found
        .iter()
        .position(|row| row.file.kind == FoundKind::Sbl3)
        .expect("an SBL3");
    rig.page(LumiadbCommand::Select(index, true));
    rig.page(LumiadbCommand::DownloadSelected);
    rig.all_ended(1);
    let path = server
        .folder
        .path()
        .join("RM-821")
        .join("RM821_demo_ENG_SBL3.bin");
    assert_eq!(
        rig.state.lumiadb.downloads[0].state,
        DownloadState::Done(format!("Engineering SBL3 saved to {}", path.display()))
    );
    assert!(path.is_file());
    // The repository has no place for it.
    let config = rig.config();
    assert!(config.ffu_repository.is_empty());
    assert!(config.emergency_repository.is_empty());
}

#[test]
fn a_failed_download_tells_why_and_can_be_started_again() {
    let server = Server::new(None);
    let mut rig = Rig::new(&bus(), &server);
    rig.phone("RM-976", "059V1R8");
    rig.page(LumiadbCommand::SetPartial(false));
    rig.search();
    rig.sizes();

    // No connection.
    server.host.set_offline(true);
    rig.page(LumiadbCommand::Select(0, true));
    rig.page(LumiadbCommand::DownloadSelected);
    rig.all_ended(1);
    let first = rig.state.lumiadb.downloads[0].id;
    let no_connection = "No connection to LumiaDB (the simulated server is offline). Check the \
                         internet connection and start the download again: it goes on where it \
                         stopped.";
    assert_eq!(
        rig.state.lumiadb.downloads[0].state,
        DownloadState::Failed(no_connection.to_owned())
    );
    assert!(rig.logged(Severity::Error, no_connection));
    assert!(rig.config().ffu_repository.is_empty());
    // With the connection back, the same download is started again.
    server.host.set_offline(false);
    rig.page(LumiadbCommand::Restart(first));
    assert_eq!(rig.ended(first), ffu_added(NEWEST_FFU));
    assert_eq!(rig.state.lumiadb.downloads.len(), 1);
    // One that is done has nothing to start again.
    assert_eq!(
        rig.state.command(Command::Page(PageCommand::Lumiadb(
            LumiadbCommand::Restart(first)
        ))),
        None
    );

    // LumiaDB does not have the file.
    let url = rig.state.lumiadb.found[1].file.url.clone();
    let image = server.host.get_bytes(&url).expect("the host has it");
    server.host.remove(&url);
    rig.page(LumiadbCommand::Select(1, true));
    rig.page(LumiadbCommand::DownloadSelected);
    rig.all_ended(2);
    let second = rig.state.lumiadb.downloads[1].id;
    assert_eq!(
        rig.state.lumiadb.downloads[1].state,
        DownloadState::Failed(format!(
            "LumiaDB does not have \"{OLDER_FFU}\". Search again and choose another file."
        ))
    );

    // What arrived does not match the checksums in the image.
    let mut damaged = image.clone();
    let last = damaged.len() - 1;
    damaged[last] ^= 1;
    server.host.put(&url, damaged);
    rig.page(LumiadbCommand::Restart(second));
    assert_eq!(
        rig.ended(second),
        DownloadState::Failed(format!(
            "The download is damaged. What arrived of \"{OLDER_FFU}\" does not match the \
             checksums in the FFU-image. Try again."
        ))
    );
    assert!(!server.product_folder().join(OLDER_FFU).exists());
    assert_eq!(rig.config().ffu_repository.len(), 1);

    // And the same download with the right bytes.
    server.host.put(&url, image.clone());
    rig.page(LumiadbCommand::Restart(second));
    assert_eq!(rig.ended(second), ffu_added(OLDER_FFU));
    assert_eq!(
        std::fs::read(server.product_folder().join(OLDER_FFU)).unwrap(),
        image
    );
    assert_eq!(rig.config().ffu_repository.len(), 2);
    assert_eq!(rig.state.lumiadb.downloads.len(), 2);
}

#[test]
fn a_download_is_stopped_and_started_again() {
    // Slow, so that the stop arrives long before the end.
    let server = Server::new(Some((512, Duration::from_millis(40))));
    let mut rig = Rig::new(&bus(), &server);
    rig.phone("RM-976", "059V1R8");
    rig.page(LumiadbCommand::SetPartial(false));
    rig.search();
    rig.sizes();

    // The newest FFU image and the emergency files, one after the other.
    rig.page(LumiadbCommand::Select(0, true));
    rig.page(LumiadbCommand::Select(2, true));
    rig.page(LumiadbCommand::DownloadSelected);
    rig.until("both downloads", |state| state.lumiadb.downloads.len() == 2);
    let (image, files) = (
        rig.state.lumiadb.downloads[0].id,
        rig.state.lumiadb.downloads[1].id,
    );
    assert_eq!(rig.state.lumiadb.downloads[1].state, DownloadState::Waiting);

    // A download that waits is stopped at once.
    rig.page(LumiadbCommand::Stop(files));
    assert!(rig.state.lumiadb.downloads[1].stopping);
    assert_eq!(rig.ended(files), DownloadState::Stopped);
    assert!(!rig.state.lumiadb.downloads[1].stopping);

    // One that runs stops when it notices.
    rig.until("the first bytes", |state| {
        state.lumiadb.downloads[0].done > 0
    });
    rig.page(LumiadbCommand::Stop(image));
    assert!(rig.state.lumiadb.downloads[0].stopping);
    assert_eq!(rig.ended(image), DownloadState::Stopped);
    assert!(!rig.state.lumiadb.is_active());
    assert!(rig.logged(
        Severity::Info,
        &format!("The download of {NEWEST_FFU} was stopped.")
    ));
    // It cannot be stopped twice.
    assert_eq!(
        rig.state
            .command(Command::Page(PageCommand::Lumiadb(LumiadbCommand::Stop(
                image
            )))),
        None
    );

    // The file is not there, but what arrived of it is kept. The emergency
    // files never had their turn.
    let folder = server.product_folder();
    assert!(!folder.join(NEWEST_FFU).exists());
    let kept: Vec<String> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        kept.iter().any(|name| name.starts_with(NEWEST_FFU)),
        "{kept:?}"
    );
    assert!(
        !kept.iter().any(|name| name.starts_with("RM-976")),
        "{kept:?}"
    );
    assert!(rig.config().ffu_repository.is_empty());

    // Both are started again and end.
    server.host.set_pace(None);
    rig.page(LumiadbCommand::Restart(image));
    rig.page(LumiadbCommand::Restart(files));
    assert_eq!(rig.ended(image), ffu_added(NEWEST_FFU));
    assert_eq!(
        rig.ended(files),
        DownloadState::Done("Added emergency files for 1 product type.".to_owned())
    );
    assert_eq!(rig.state.lumiadb.downloads.len(), 2);
    let url = rig.state.lumiadb.downloads[0].url.clone();
    assert_eq!(
        std::fs::read(folder.join(NEWEST_FFU)).unwrap(),
        server.host.get_bytes(&url).unwrap()
    );
}

/// An operation that works on a copy of the settings and writes the copy
/// back at its end, as the unlock does, and waits in between until it is
/// told to go on.
struct WorksOnACopy {
    started: mpsc::Sender<()>,
    go_on: mpsc::Receiver<()>,
}

impl Operation<SimBus> for WorksOnACopy {
    fn title(&self) -> String {
        "Working on a copy of the settings...".to_owned()
    }

    fn run(self: Box<Self>, context: &mut Context<'_, SimBus>) -> Outcome {
        let settings = &context.environment().settings;
        let copy = settings.store();
        let _ = self.started.send(());
        let _ = self.go_on.recv_timeout(PATIENCE);
        settings.keep(copy);
        Outcome::success("The copy was written back.")
    }
}

#[test]
fn a_download_that_ends_during_an_operation_stays_in_the_repository() {
    let server = Server::new(None);
    let mut rig = Rig::new(&bus(), &server);
    rig.phone("RM-976", "059V1R8");
    rig.page(LumiadbCommand::SetPartial(false));
    rig.search();
    rig.sizes();

    let (started, has_started) = mpsc::channel();
    let (go_on, may_go_on) = mpsc::channel();
    rig.worker.run(Box::new(WorksOnACopy {
        started,
        go_on: may_go_on,
    }));
    has_started.recv_timeout(PATIENCE).expect("the operation");

    // The image arrives while the operation runs. It is not added yet: the
    // operation would write its older copy of the repository over it.
    rig.page(LumiadbCommand::Select(0, true));
    rig.page(LumiadbCommand::DownloadSelected);
    rig.until_event("the file", |event| {
        matches!(event, Event::Lumiadb(LumiadbEvent::Saved { .. }))
    });
    std::thread::sleep(Duration::from_millis(300));
    while let Some(event) = rig.worker.next_event(Duration::from_millis(50)) {
        rig.take_in(event);
    }
    assert!(server.product_folder().join(NEWEST_FFU).is_file());
    assert!(rig.state.lumiadb.downloads[0].state.is_active());
    assert!(rig.config().ffu_repository.is_empty());

    // After the operation it is.
    go_on.send(()).unwrap();
    rig.all_ended(1);
    assert_eq!(rig.state.lumiadb.downloads[0].state, ffu_added(NEWEST_FFU));
    assert_eq!(rig.config().ffu_repository.len(), 1);
}

#[test]
fn another_download_folder_is_used_from_then_on() {
    let server = Server::new(None);
    let mut rig = Rig::new(&bus(), &server);
    let other = tempfile::tempdir().unwrap();
    let chosen = other.path().join("firmware");
    rig.page(LumiadbCommand::ChooseFolder(chosen.clone()));
    rig.until("the folder", |state| {
        state.lumiadb.folder.as_deref() == Some(chosen.as_path())
    });
    assert!(chosen.is_dir());

    rig.phone("RM-976", "");
    rig.page(LumiadbCommand::DownloadAll);
    rig.all_ended(1);
    assert!(chosen.join("RM-976").join("RM-976.zip").is_file());
    assert!(!server.product_folder().exists());
}

// ---------------------------------------------------------------------------
// The demo
// ---------------------------------------------------------------------------

#[test]
fn the_demo_downloads_without_a_network() {
    let bus = DemoBus::new();
    let environment = demo::environment(&bus);
    let mut rig = Rig::on(Worker::spawn_with(bus, environment, None, || {}));

    // The simulated phone tells its type and code, and the catalog of the
    // demo has them.
    rig.until("the phone", |state| state.info.is_some());
    assert_eq!(rig.state.lumiadb.product_type, "RM-976");
    assert_eq!(rig.state.lumiadb.product_code, "059V1R8");

    let folder = tempfile::tempdir().unwrap();
    rig.page(LumiadbCommand::ChooseFolder(folder.path().to_path_buf()));
    rig.until("the folder", |state| {
        state.lumiadb.folder.as_deref() == Some(folder.path())
    });

    // "Download all" as the demo starts: the emergency files and the needed
    // part of the newest image, sent slowly enough to watch.
    let started = Instant::now();
    rig.page(LumiadbCommand::DownloadAll);
    rig.all_ended(2);
    assert!(started.elapsed() > Duration::from_secs(1));
    for row in &rig.state.lumiadb.downloads {
        assert!(
            matches!(row.state, DownloadState::Done(_)),
            "{:?}",
            row.state
        );
    }
    // The zip is fetched whole, so its progress was seen on the way.
    let zip = rig.state.lumiadb.downloads[0].clone();
    assert!(rig.seen.iter().any(|event| matches!(
        event,
        Event::Lumiadb(LumiadbEvent::Progress { id, done, total, .. })
            if *id == zip.id && *done > 0 && done < total
    )));
    assert!(folder.path().join("RM-976").join("RM-976.zip").is_file());
    let config = rig.config();
    assert_eq!(config.ffu_repository.len(), 1);
    assert_eq!(config.emergency_repository.len(), 1);

    // All of it without a client that could reach the internet.
    assert_eq!(real_clients_made(), 0);
}
