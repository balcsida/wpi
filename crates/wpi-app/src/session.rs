//! The running program behind a front end.
//!
//! A [`Session`] owns the state, the background thread with the phone, the
//! downloads and the preferences. A front end starts one, draws its
//! [`Frame`], gives back the [`Action`]s of what the user did, and carries
//! out the [`Effect`]s that come back. Nothing here waits for the phone,
//! except [`Session::finish`], which is there to wait.

use std::path::PathBuf;
use std::time::Instant;

use wpi_core::Bus;

use crate::demo::{self, DemoBus, DemoConfig};
use crate::model::{
    AppState, Command, Environment, Event, KnownPhonesFile, PreferencesFile, Request, Screen,
    Settings, Severity, Worker,
};
use crate::ui::{self, Action, Effect, Frame, Value};

/// What a session works with.
#[derive(Debug, Clone)]
pub struct Options {
    /// A simulated phone in place of the USB bus, and a mark in the header
    /// that says so.
    pub demo: Option<Demo>,
    /// Where Simple or Advanced and the choice about the log are kept. The
    /// acceptance of the disclaimer and what phones told about themselves
    /// are kept in files next to it, or in memory when it is.
    pub preferences: PreferencesFile,
    /// Whether the front end knows that the disclaimer was accepted before,
    /// from a place of its own.
    pub disclaimer_accepted: bool,
    /// Whether the front end can start this program again with
    /// administrator rights when it asks with
    /// [`Effect::UseAdministratorRights`]. A disk that may not be opened
    /// then gets a button for it.
    pub can_elevate: bool,
    /// The page to open on (`--screen`): the copy that the front end
    /// starts with administrator rights opens where the user was.
    pub screen: Option<Screen>,
    /// The socket of the phone to use and no other (`--socket`).
    pub socket: Option<String>,
}

/// The name of a page in `--screen`, such as `enable_root_access`.
fn screen_name(screen: Screen) -> String {
    match serde_json::to_value(screen) {
        Ok(serde_json::Value::String(name)) => name,
        _ => String::new(),
    }
}

/// The page that a name of `--screen` stands for.
fn screen_of(name: &str) -> Option<Screen> {
    serde_json::from_value(serde_json::Value::String(name.to_owned())).ok()
}

/// The arguments for the copy of this program that the front end starts
/// with administrator rights: those of this one, and `--screen` with the
/// page the user is on, so that the new copy opens there.
pub fn arguments_for_restart(arguments: &[String], screen: Screen) -> Vec<String> {
    let mut kept = Vec::new();
    let mut given = arguments.iter();
    while let Some(argument) = given.next() {
        if argument == "--screen" {
            given.next();
        } else if !argument.starts_with("--screen=") {
            kept.push(argument.clone());
        }
    }
    kept.push("--screen".to_owned());
    kept.push(screen_name(screen));
    kept
}

/// The simulated phone of a demo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Demo {
    /// A Lumia whose boot loader security is off, which goes to mass
    /// storage mode.
    pub unlocked: bool,
}

/// Why the arguments of a program do not give [`Options`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArgumentError {
    /// `--help` was given: the program prints its help and ends.
    #[error("help was asked for")]
    Help,
    /// An argument that is not known.
    #[error("Unknown argument: {0}. Try --help.")]
    Unknown(String),
    /// `--socket` was given without a socket.
    #[error("--socket needs a socket, as `wpi devices` shows it.")]
    NoSocket,
}

impl Options {
    /// The phones on the USB bus, the disks of the computer, and the
    /// settings and preferences in their places on this system.
    pub fn system() -> Self {
        Options {
            demo: None,
            preferences: PreferencesFile::system(),
            disclaimer_accepted: false,
            can_elevate: false,
            screen: None,
            socket: None,
        }
    }

    /// A simulated phone. It starts as a first start does, every time:
    /// nothing of it is kept.
    pub fn demo(unlocked: bool) -> Self {
        Options {
            demo: Some(Demo { unlocked }),
            preferences: PreferencesFile::in_memory(),
            disclaimer_accepted: false,
            can_elevate: false,
            screen: None,
            socket: None,
        }
    }

    /// The options that the arguments of a program ask for, without the
    /// name of the program: `--demo`, `--demo-unlocked`, `--socket` and
    /// `--screen`.
    pub fn from_arguments(
        arguments: impl IntoIterator<Item = String>,
    ) -> Result<Self, ArgumentError> {
        let mut options = None;
        let mut screen = None;
        let mut socket = None;
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--demo" => options = Some(Options::demo(false)),
                "--demo-unlocked" => options = Some(Options::demo(true)),
                "--help" | "-h" => return Err(ArgumentError::Help),
                "--screen" => {
                    let name = arguments.next().unwrap_or_default();
                    screen = Some(
                        screen_of(&name)
                            .ok_or_else(|| ArgumentError::Unknown(format!("--screen {name}")))?,
                    );
                }
                "--socket" => socket = Some(arguments.next().unwrap_or_default()),
                _ => {
                    if let Some(name) = argument.strip_prefix("--screen=") {
                        screen = Some(
                            screen_of(name)
                                .ok_or_else(|| ArgumentError::Unknown(argument.clone()))?,
                        );
                    } else if let Some(name) = argument.strip_prefix("--socket=") {
                        socket = Some(name.to_owned());
                    } else {
                        return Err(ArgumentError::Unknown(argument));
                    }
                }
            }
        }
        // `--socket --demo` forgot the socket; it must not open a real phone.
        if socket
            .as_ref()
            .is_some_and(|socket| socket.is_empty() || socket.starts_with("--"))
        {
            return Err(ArgumentError::NoSocket);
        }
        let mut options = options.unwrap_or_else(Options::system);
        options.screen = screen;
        options.socket = socket;
        Ok(options)
    }

    /// The lines of `--help` about these arguments.
    pub fn help() -> &'static str {
        "  --demo           Work with a simulated Lumia instead of the USB bus.\n  \
         --demo-unlocked  The same, with a Lumia whose boot loader security is off, so that it \
         goes to Mass Storage mode.\n  \
         --socket SOCKET  Use only the phone in this socket, when more than one is plugged in. \
         `wpi devices` shows the sockets.\n  \
         --screen PAGE    Open on this page, such as enable_root_access. The copy that is \
         started with administrator rights uses it."
    }
}

/// The background thread, whatever bus it is on.
trait Background {
    fn send(&self, request: Request);
    fn events(&self) -> Vec<Event>;
    /// Waits until the thread has ended, which is after the operation that
    /// runs, and returns what it still had to say.
    fn stop(self: Box<Self>) -> Vec<Event>;
}

impl<B: Bus> Background for Worker<B> {
    fn send(&self, request: Request) {
        Worker::send(self, request);
    }

    fn events(&self) -> Vec<Event> {
        Worker::events(self)
    }

    fn stop(self: Box<Self>) -> Vec<Event> {
        Worker::finish(*self)
    }
}

/// The name of the file next to the preferences that says that the
/// disclaimer was accepted.
const DISCLAIMER_FILE: &str = "wpi-disclaimer.txt";

/// The running program behind a front end.
pub struct Session {
    state: AppState,
    worker: Option<Box<dyn Background>>,
    preferences: PreferencesFile,
    phones: KnownPhonesFile,
    started: Instant,
    frame: Frame,
    revision: u64,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Session")
            .field("revision", &self.revision)
            .field("page", &self.frame.page.id)
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Starts the program. `wake` is called from background threads
    /// whenever there is something new; the front end then calls
    /// [`poll`](Self::poll) on its own thread.
    ///
    /// Without [`Options::demo`] this opens the phone that is plugged in,
    /// or the one in [`Options::socket`].
    pub fn start(options: Options, wake: impl Fn() + Send + Sync + 'static) -> Self {
        match options.demo {
            Some(Demo { unlocked }) => {
                let bus = DemoBus::with(DemoConfig {
                    unlocked,
                    ..DemoConfig::default()
                });
                let environment = demo::environment(&bus);
                Self::start_on(bus, environment, options, wake)
            }
            None => Self::start_on(
                wpi_core::UsbBus::new(),
                Environment::system(system_settings()),
                options,
                wake,
            ),
        }
    }

    /// Starts the program on a bus and an environment of the caller's
    /// choice, such as a simulated bus with a download server on this
    /// machine. `options.demo` only decides about the mark in the header.
    pub fn start_on<B: Bus + Send + 'static>(
        bus: B,
        environment: Environment,
        options: Options,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let accepted = options.disclaimer_accepted
            || disclaimer_file(&options.preferences).is_some_and(|file| file.exists());
        let mut state = AppState::with_preferences(accepted, options.preferences.load());
        state.demo = options.demo.is_some();
        state.can_elevate = options.can_elevate;
        let phones = KnownPhonesFile::next_to(&options.preferences);
        state.known_phones = phones.load();
        state.chosen = options.socket.clone();
        let worker = Worker::spawn_with(bus, environment, options.socket, wake);
        if let Some(screen) = options.screen
            && let Some(request) = state.command(Command::Navigate(screen))
        {
            worker.send(request);
        }
        let frame = ui::frame(&state);
        Session {
            state,
            worker: Some(Box::new(worker)),
            preferences: options.preferences,
            phones,
            started: Instant::now(),
            frame,
            revision: 0,
        }
    }

    /// Takes in what the background threads sent. `true` when the frame
    /// changed by it.
    pub fn poll(&mut self) -> bool {
        self.state.now = self.started.elapsed();
        let events = self
            .worker
            .as_ref()
            .map(|worker| worker.events())
            .unwrap_or_default();
        for event in events {
            self.state.apply(event);
        }
        self.follow_up()
    }

    /// What the front end shows now.
    pub fn frame(&self) -> Frame {
        self.frame.clone()
    }

    /// A number that grows whenever the frame changes: a front end that
    /// remembers it knows when to draw again.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The state behind the frame.
    pub fn state(&self) -> &AppState {
        &self.state
    }

    /// Whether an operation on the phone runs. [`finish`](Self::finish)
    /// waits for it.
    pub fn is_busy(&self) -> bool {
        self.state.is_busy()
    }

    /// Whether something goes on in the background, an operation or a
    /// download, so that the frame will change soon without the user.
    pub fn is_active(&self) -> bool {
        self.state.is_busy() || self.state.lumiadb.is_active()
    }

    /// Carries out what the user did, with the value of the control when
    /// it has one, and returns what only the front end can do about it.
    /// The frame is up to date afterwards.
    ///
    /// An action whose value is missing or of the wrong kind does nothing;
    /// [`Action::to_command`] tells beforehand.
    pub fn act(&mut self, action: Action, value: Option<Value>) -> Vec<Effect> {
        self.state.now = self.started.elapsed();
        match action {
            Action::Command { .. } | Action::Input { .. } => {
                if let Ok(Some(command)) = action.to_command(value.as_ref()) {
                    let request = self.state.command(command);
                    if let (Some(request), Some(worker)) = (request, &self.worker) {
                        worker.send(request);
                    }
                    self.follow_up();
                }
                Vec::new()
            }
            Action::OpenUrl { url } => vec![Effect::OpenUrl { url }],
            Action::PickFile { dialog, then } => vec![Effect::PickFile {
                dialog,
                then: *then,
            }],
            Action::Copy { text } => vec![Effect::Copy { text }],
            Action::CopyLog => vec![Effect::Copy {
                text: self.state.log_text(),
            }],
            Action::UseAdministratorRights => vec![Effect::UseAdministratorRights],
            Action::Quit => vec![Effect::Quit],
        }
    }

    /// Sends what the state asks for after events and commands, keeps what
    /// has to outlast the run, and builds the frame again. `true` when the
    /// frame changed.
    fn follow_up(&mut self) -> bool {
        for request in self.state.take_requests() {
            if let Some(worker) = &self.worker {
                worker.send(request);
            }
        }
        if let Some(preferences) = self.state.take_preferences_change()
            && let Err(error) = self.preferences.save(preferences)
        {
            // The choice still holds for this run.
            self.state.note(
                Severity::Warning,
                format!("The choice of Simple or Advanced could not be saved: {error}"),
            );
        }
        if let Some(phones) = self.state.take_known_phones_change()
            && let Err(error) = self.phones.save(&phones)
        {
            // The phone is still known for this run.
            self.state.note(
                Severity::Warning,
                format!("What the phone told about itself could not be saved: {error}"),
            );
        }
        if self.state.disclaimer_accepted
            && let Some(file) = disclaimer_file(&self.preferences)
            && !file.exists()
        {
            // Without the file the disclaimer comes again at the next
            // start, which does no harm.
            if let Some(folder) = file.parent() {
                let _ = std::fs::create_dir_all(folder);
            }
            let _ = std::fs::write(&file, "accepted\n");
        }
        let frame = ui::frame(&self.state);
        let changed = frame != self.frame;
        if changed {
            self.frame = frame;
            self.revision += 1;
        }
        changed
    }

    /// Ends the session. An operation that runs is not cut off: this waits
    /// until it has ended, however long it takes, because an operation may
    /// be writing to the phone. Nothing new is started meanwhile.
    ///
    /// Returns the last frame, which shows how that operation ended.
    pub fn finish(mut self) -> Frame {
        self.wait_for_the_phone();
        self.frame.clone()
    }

    fn wait_for_the_phone(&mut self) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        let events = worker.stop();
        self.state.now = self.started.elapsed();
        for event in events {
            self.state.apply(event);
        }
        // What the events ask for is not sent any more: the thread is gone.
        self.state.take_requests();
        self.follow_up();
    }
}

impl Drop for Session {
    /// A session that is dropped without [`finish`](Session::finish) waits
    /// for the operation as well: a front end that forgets to finish must
    /// not leave a phone half written. A panic does not wait, so that it
    /// can be seen.
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.wait_for_the_phone();
        }
    }
}

fn disclaimer_file(preferences: &PreferencesFile) -> Option<PathBuf> {
    preferences
        .path()
        .map(|path| path.with_file_name(DISCLAIMER_FILE))
}

/// The settings file that the original uses, shared with it. When it cannot
/// be found or read, the program goes on with settings in memory and says
/// why.
fn system_settings() -> Settings {
    let found = wpi_repo::Locations::find()
        .map_err(|error| error.to_string())
        .and_then(|places| {
            Settings::from_file(&places.config_file)
                .map(|settings| settings.with_wdrt_folder(places.wdrt_ffu_folder))
                .map_err(|error| error.to_string())
        });
    found.unwrap_or_else(|error| {
        eprintln!("The settings file cannot be used, so the repository is empty: {error}");
        Settings::in_memory(wpi_repo::Config::default())
    })
}
