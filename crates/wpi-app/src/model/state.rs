//! What the screens show, and the commands a screen can give.
//!
//! [`AppState`] changes in two ways only: [`AppState::apply`] takes in what
//! the background thread reports, and [`AppState::command`] takes in what
//! the user did and answers with the [`Request`] to send to the background
//! thread, if any. The view draws the state and turns clicks into
//! [`Command`]s; it decides nothing itself.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

use wpi_core::{BusDevice, Mode};

use super::assistant::{AssistantCommand, AssistantState, RawAccess, Task};
use super::download::{LumiadbForm, product_type_in_name};
use super::event::{Event, Outcome, Severity};
use super::ffu::{self, FfuSummary, Fit};
use super::forms::{
    BackupFiles, Confirmation, CustomFlashForm, DownloadForm, ImageForm, PageCommand, UnlockForm,
    with_rights_hint,
};
use super::info::{InfoPage, mode_title, says_no_answer_in_time, silent_phone_advice};
use super::modes::{self, ModeScreen, Target};
use super::operation::{Request, UNLOCKED_WARNING};
use super::phones::KnownPhones;
use super::prefs::{Preferences, UiMode};

/// A page of the program, as the navigation lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Screen {
    /// Home: the phone and the tasks. The first page in both modes.
    Home,
    /// The assistant for the unlock of the boot loader.
    UnlockAssistant,
    /// The assistant for the restore of the boot loader.
    RestoreAssistant,
    /// Help: where to read more, and the glossary.
    Help,
    /// Help → Getting started.
    GettingStarted,
    /// Phone → Info.
    Info,
    /// Phone → Manual mode.
    ManualMode,
    /// Unlock → Unlock bootloader.
    UnlockBootloader,
    /// Unlock → Restore bootloader.
    RestoreBootloader,
    /// Unlock → Enable root access.
    EnableRootAccess,
    /// Unlock → Disable root access.
    DisableRootAccess,
    /// Platform → Backup.
    Backup,
    /// Platform → Flash.
    Flash,
    /// Platform → Dump.
    Dump,
    /// Platform → Download.
    Download,
    /// Help → About.
    About,
}

impl Screen {
    /// Every screen: those of the original in the order of its navigation,
    /// then those for a novice.
    pub const ALL: [Screen; 16] = [
        Screen::GettingStarted,
        Screen::Info,
        Screen::ManualMode,
        Screen::UnlockBootloader,
        Screen::RestoreBootloader,
        Screen::EnableRootAccess,
        Screen::DisableRootAccess,
        Screen::Backup,
        Screen::Flash,
        Screen::Dump,
        Screen::Download,
        Screen::About,
        Screen::Home,
        Screen::UnlockAssistant,
        Screen::RestoreAssistant,
        Screen::Help,
    ];

    /// The name of the page, as the Advanced navigation lists it.
    pub fn title(self) -> &'static str {
        match self {
            Screen::Home => "Home",
            Screen::UnlockAssistant => "Unlock assistant",
            Screen::RestoreAssistant => "Restore assistant",
            Screen::Help => "Help",
            Screen::GettingStarted => "Getting started",
            Screen::Info => "Info",
            Screen::ManualMode => "Manual mode",
            Screen::UnlockBootloader => "Unlock bootloader",
            Screen::RestoreBootloader => "Restore bootloader",
            Screen::EnableRootAccess => "Enable root access",
            Screen::DisableRootAccess => "Disable root access",
            Screen::Backup => "Backup",
            Screen::Flash => "Flash",
            Screen::Dump => "Dump",
            Screen::Download => "Download",
            Screen::About => "About",
        }
    }
}

/// What is known about the phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connection {
    /// No phone is plugged in, or none in a mode this tool knows.
    NoPhone,
    /// Several phones are plugged in and the user has not chosen one, or
    /// the chosen one is away and another one is there.
    Choose,
    /// A phone is connected and its mode is known.
    Connected {
        /// The phone as the bus shows it.
        device: BusDevice,
        /// Its mode.
        mode: Mode,
    },
    /// A phone is plugged in but could not be opened.
    Failed {
        /// The phone as the bus shows it.
        device: BusDevice,
        /// Why.
        error: String,
    },
}

/// An operation that is running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Busy {
    /// What is being done, for example `Flashing original FFU...`.
    pub title: String,
    /// The step it is at.
    pub step: Option<String>,
    /// How far the step is: done and total.
    pub progress: Option<(u64, u64)>,
    /// A second line for the step, such as which attempt it is.
    pub detail: Option<String>,
    /// What the user has to do to restart the phone by hand, while the
    /// operation waits for it.
    pub manual_reset: Option<String>,
    /// Whether the operation can be stopped.
    pub cancellable: bool,
    /// Whether the user asked to stop it.
    pub cancelling: bool,
}

impl Busy {
    /// The progress as a fraction from 0 to 1, when it is known.
    pub fn fraction(&self) -> Option<f32> {
        let (done, total) = self.progress?;
        (total > 0).then(|| (done.min(total) as f64 / total as f64) as f32)
    }
}

/// What the program is doing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Activity {
    /// Nothing. Commands can be given.
    #[default]
    Idle,
    /// An operation runs. Other operations wait until it has ended.
    Busy(Busy),
    /// An operation ended, and its result stays until the user has seen it.
    Done(Outcome),
}

/// One line of the log pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// When it happened, counted from the start of the program.
    pub at: Duration,
    /// How much it matters.
    pub severity: Severity,
    /// What happened.
    pub text: String,
}

impl LogLine {
    /// The time as minutes and seconds, as the log pane shows it.
    pub fn time(&self) -> String {
        let seconds = self.at.as_secs();
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

/// An FFU file that was chosen, and what was found in it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FfuChoice {
    /// None chosen yet.
    #[default]
    None,
    /// The file is being read.
    Reading(PathBuf),
    /// What the file holds.
    Read(Box<FfuSummary>),
    /// The file cannot be used.
    Failed {
        /// The file.
        path: PathBuf,
        /// Why.
        error: String,
    },
}

impl FfuChoice {
    /// The chosen file.
    pub fn path(&self) -> Option<&PathBuf> {
        match self {
            FfuChoice::None => None,
            FfuChoice::Reading(path) | FfuChoice::Failed { path, .. } => Some(path),
            FfuChoice::Read(summary) => Some(&summary.path),
        }
    }

    /// What the file holds, once it was read.
    pub fn summary(&self) -> Option<&FfuSummary> {
        match self {
            FfuChoice::Read(summary) => Some(summary),
            _ => None,
        }
    }

    fn take_result(&mut self, path: &PathBuf, result: &Result<Box<FfuSummary>, String>) {
        if self.path() != Some(path) {
            return;
        }
        *self = match result {
            Ok(summary) => FfuChoice::Read(summary.clone()),
            Err(error) => FfuChoice::Failed {
                path: path.clone(),
                error: error.clone(),
            },
        };
    }
}

/// What the Flash screen holds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FlashForm {
    /// The FFU image to flash.
    pub image: FfuChoice,
    /// Whether the user chose to go on although the image looks made for
    /// another phone or the phone looks unlocked.
    pub anyway: bool,
    /// Whether the question "everything on the phone is replaced" is open.
    pub confirming: bool,
}

/// What the Dump screen holds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DumpForm {
    /// The FFU image to take the partitions from.
    pub image: FfuChoice,
    /// The folder to write them to.
    pub folder: Option<PathBuf>,
    /// Whether the partitions are written compressed.
    pub compress: bool,
    /// The partitions that are left out. All others that the image holds
    /// are written.
    pub skipped: Vec<String>,
}

/// What the Backup screen holds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BackupForm {
    /// The file to save the partition table to.
    pub xml: Option<PathBuf>,
}

/// What the user did on a screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    /// Go to a screen.
    Navigate(Screen),
    /// The disclaimer was accepted.
    AcceptDisclaimer,
    /// Show the disclaimer again, from the link on Getting started.
    ShowDisclaimer,
    /// Work with the phone in this socket.
    UsePhone(String),
    /// Read the info of the phone again, or try again to open it.
    Refresh,
    /// Send the phone to another mode, restart it or switch it off.
    Switch(Target),
    /// Save the log files that the phone hands out to this folder.
    SaveDeviceLogs(PathBuf),
    /// Save the log pane, and the log files of the phone when it hands out
    /// some, to this folder.
    ExportLogs(PathBuf),
    /// An FFU file was chosen on the Flash screen.
    ChooseFlashImage(PathBuf),
    /// Go on although the image or the phone look wrong.
    SetFlashAnyway(bool),
    /// The Flash button: asks whether everything may be replaced.
    StartFlash,
    /// The answer "yes" to that question.
    ConfirmFlash,
    /// The answer "no".
    CancelFlash,
    /// An FFU file was chosen on the Dump screen.
    ChooseDumpImage(PathBuf),
    /// The folder for the dump was chosen.
    ChooseDumpFolder(PathBuf),
    /// Whether the dump is compressed.
    SetDumpCompress(bool),
    /// Whether a partition is part of the dump.
    SetDumpPartition(String, bool),
    /// Write the dump.
    StartDump,
    /// The file for the partition table was chosen.
    ChooseBackupFile(PathBuf),
    /// Read the partition table and save it.
    StartBackup,
    /// A command of the pages of the unlock, the backups, the custom
    /// flashes and the repository.
    Page(PageCommand),
    /// The answer "go on" to the open [`Confirmation`].
    Confirm,
    /// The answer "no" to it.
    Decline,
    /// Stop the operation that runs, where it can be stopped.
    CancelOperation,
    /// The result of an operation was seen.
    DismissResult,
    /// Empty the log pane.
    ClearLog,
    /// Use the program in Simple or Advanced mode. The log is shown or
    /// hidden as the mode has it.
    SetMode(UiMode),
    /// Show or hide the log.
    SetShowLog(bool),
    /// Check whether this program may open the disk of the phone.
    CheckDiskAccess,
    /// A command of an assistant.
    Assistant(AssistantCommand),
}

/// What the program knows and what the screens show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppState {
    /// The screen that is shown.
    pub screen: Screen,
    /// Whether the disclaimer was accepted. Until it is, nothing else is shown.
    pub disclaimer_accepted: bool,
    /// Whether the disclaimer is shown again, from the link on Getting
    /// started.
    pub disclaimer_open: bool,
    /// Whether the program runs on the simulated phone. Set by the caller.
    pub demo: bool,
    /// The phones on the bus.
    pub devices: Vec<BusDevice>,
    /// The phone that is worked with.
    pub connection: Connection,
    /// The socket of the phone the user chose; no other is used by itself.
    pub chosen: Option<String>,
    /// What the Info screen shows, once it was read.
    pub info: Option<InfoPage>,
    /// What the program is doing.
    pub activity: Activity,
    /// How often the user was asked to do something with the phone by hand
    /// (to restart it) since the program started. A front end notifies the
    /// user once for each number.
    pub requests_to_user: u64,
    /// The log pane.
    pub log: Vec<LogLine>,
    /// Why the bus cannot be read, while it cannot.
    pub bus_error: Option<String>,
    /// The Flash screen.
    pub flash: FlashForm,
    /// The Dump screen.
    pub dump: DumpForm,
    /// The Backup screen.
    pub backup: BackupForm,
    /// The other backups of the Backup screen.
    pub backup_files: BackupFiles,
    /// The Unlock and Restore bootloader screens.
    pub unlock: UnlockForm,
    /// The ROM images of the Enable Root Access screen.
    pub root_images: ImageForm,
    /// The custom flashes of the Flash screen.
    pub custom_flash: CustomFlashForm,
    /// The repository of the Download screen.
    pub download: DownloadForm,
    /// The firmware downloads of the Download screen.
    pub lumiadb: LumiadbForm,
    /// The Test Mode package for label mode, chosen on Manual mode.
    pub test_mode_package: Option<PathBuf>,
    /// The question before an operation, while it is open.
    pub confirmation: Option<Confirmation>,
    /// The time of the program, for the log. Set by the caller.
    pub now: Duration,
    /// Simple or Advanced, and whether the log is shown.
    pub preferences: Preferences,
    /// The assistants for the unlock and the restore.
    pub assistant: AssistantState,
    /// Whether this program may open the disk of the phone.
    pub raw_access: RawAccess,
    /// Whether the front end can start the part of the program that talks
    /// to the phone again with administrator rights. Set by the caller.
    pub can_elevate: bool,
    /// What phones told about themselves before, for the Download page of
    /// a phone in a mode that does not tell its product type. Set by the
    /// caller from what was saved.
    pub known_phones: KnownPhones,
    /// The socket of the phone that was connected last.
    last_socket: Option<String>,
    /// The preferences changed and are not saved yet.
    preferences_changed: bool,
    /// The known phones changed and are not saved yet.
    known_phones_changed: bool,
    /// Requests that events gave rise to, for the caller to send.
    pending: Vec<Request>,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new(false)
    }
}

/// What the Flash screen says about a phone and an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlashCheck {
    /// The line about the phone, as the original writes it.
    pub phone_line: &'static str,
    /// Whether the platform of the image fits the phone.
    pub fit: Option<Fit>,
    /// Reasons the flash cannot start.
    pub blockers: Vec<String>,
    /// Things the user has to accept with "flash anyway".
    pub warnings: Vec<String>,
    /// Whether the Flash button works.
    pub can_start: bool,
}

/// What the original writes when no phone is connected.
pub const CONNECT_FIRST: &str = "You have to connect your phone before you can continue.";

impl AppState {
    /// The state at the start of the program, in the mode of a first start
    /// (Simple). `disclaimer_accepted` comes from what was stored the last
    /// time.
    pub fn new(disclaimer_accepted: bool) -> Self {
        Self::with_preferences(disclaimer_accepted, Preferences::default())
    }

    /// The state at the start of the program, with the preferences that
    /// were saved the last time.
    pub fn with_preferences(disclaimer_accepted: bool, preferences: Preferences) -> Self {
        AppState {
            screen: Screen::Home,
            disclaimer_accepted,
            disclaimer_open: false,
            demo: false,
            devices: Vec::new(),
            connection: Connection::NoPhone,
            chosen: None,
            info: None,
            activity: Activity::Idle,
            requests_to_user: 0,
            log: Vec::new(),
            bus_error: None,
            flash: FlashForm::default(),
            dump: DumpForm::default(),
            backup: BackupForm::default(),
            backup_files: BackupFiles::default(),
            unlock: UnlockForm::default(),
            root_images: ImageForm::default(),
            custom_flash: CustomFlashForm::default(),
            download: DownloadForm::default(),
            lumiadb: LumiadbForm::default(),
            test_mode_package: None,
            confirmation: None,
            now: Duration::ZERO,
            preferences,
            assistant: AssistantState::default(),
            raw_access: RawAccess::Unknown,
            can_elevate: false,
            known_phones: KnownPhones::default(),
            last_socket: None,
            preferences_changed: false,
            known_phones_changed: false,
            pending: Vec::new(),
        }
    }

    /// The preferences, once after each change, for the caller to save.
    pub fn take_preferences_change(&mut self) -> Option<Preferences> {
        std::mem::take(&mut self.preferences_changed).then_some(self.preferences)
    }

    /// The known phones, once after each change, for the caller to save.
    pub fn take_known_phones_change(&mut self) -> Option<KnownPhones> {
        std::mem::take(&mut self.known_phones_changed).then(|| self.known_phones.clone())
    }

    /// Remembers the product type and code of a phone by its Public ID, or
    /// fills them in on the Download page from what the same phone told
    /// before, when this page does not tell them.
    fn take_known_phone(&mut self, page: &InfoPage) {
        let Some(public_id) = &page.public_id else {
            return;
        };
        if let Some(product_type) = &page.product_type {
            if self
                .known_phones
                .remember(public_id, product_type, page.product_code.as_deref())
            {
                self.known_phones_changed = true;
            }
            return;
        }
        let Some(known) = self.known_phones.find(public_id).cloned() else {
            return;
        };
        if self
            .lumiadb
            .fill_from_phone(Some(&known.product_type), known.product_code.as_deref())
        {
            let code = known
                .product_code
                .map(|code| format!(" and product code {code}"))
                .unwrap_or_default();
            self.write_log(
                Severity::Info,
                format!(
                    "Product type {}{code} filled in from when this phone was read before.",
                    known.product_type
                ),
            );
        }
    }

    /// Requests that events gave rise to, such as looking up the files of
    /// the repository again after a download added one. The caller sends
    /// them to the background thread.
    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.pending)
    }

    /// The log as plain text: the time and the text of each line.
    pub fn log_text(&self) -> String {
        self.log
            .iter()
            .map(|line| format!("{}  {}\n", line.time(), line.text))
            .collect()
    }

    fn set_preferences(&mut self, preferences: Preferences) {
        if self.preferences != preferences {
            self.preferences = preferences;
            self.preferences_changed = true;
        }
    }

    /// Whether an operation runs.
    pub fn is_busy(&self) -> bool {
        matches!(self.activity, Activity::Busy(_))
    }

    /// Whether a new operation can be started now.
    pub fn can_start(&self) -> bool {
        matches!(self.activity, Activity::Idle)
    }

    /// The mode of the connected phone.
    pub fn mode(&self) -> Option<Mode> {
        match &self.connection {
            Connection::Connected { mode, .. } => Some(*mode),
            _ => None,
        }
    }

    /// Writes a line to the log pane.
    pub(crate) fn note(&mut self, severity: Severity, text: impl Into<String>) {
        self.write_log(severity, text);
    }

    fn write_log(&mut self, severity: Severity, text: impl Into<String>) {
        self.log.push(LogLine {
            at: self.now,
            severity,
            text: text.into(),
        });
    }

    /// Takes in what the background thread reports.
    pub fn apply(&mut self, event: Event) {
        // A text that says how to get the right to open disks says it the
        // way this front end can do it.
        let event = match event {
            Event::Log(severity, text) => {
                Event::Log(severity, with_rights_hint(text, self.can_elevate))
            }
            Event::Finished(mut outcome) => {
                outcome.message = with_rights_hint(outcome.message, self.can_elevate);
                outcome.detail = outcome
                    .detail
                    .map(|detail| with_rights_hint(detail, self.can_elevate));
                // A phone that runs Windows and takes no request: say what
                // helps, the reason alone does not.
                if !outcome.success
                    && self.mode() == Some(Mode::Normal)
                    && (says_no_answer_in_time(&outcome.message)
                        || outcome
                            .detail
                            .as_deref()
                            .is_some_and(says_no_answer_in_time))
                {
                    let advice = silent_phone_advice();
                    outcome.detail = Some(match outcome.detail.take() {
                        Some(detail) if detail.ends_with('.') => format!("{detail} {advice}"),
                        Some(detail) => format!("{detail}. {advice}"),
                        None => advice,
                    });
                }
                Event::Finished(outcome)
            }
            other => other,
        };
        let followed = matches!(
            event,
            Event::Started { .. } | Event::Step(_) | Event::Finished(_)
        )
        .then(|| event.clone());
        self.take_event(event);
        if let Some(event) = followed {
            self.assistant_follows(&event);
        }
    }

    /// The connection while no phone is used.
    fn without_a_phone(&self) -> Connection {
        let others_only = self
            .chosen
            .as_ref()
            .is_some_and(|chosen| self.devices.iter().any(|device| device.socket != *chosen));
        if self.devices.len() > 1 || others_only {
            Connection::Choose
        } else {
            Connection::NoPhone
        }
    }

    /// Why a phone has to be chosen, for [`Connection::Choose`].
    pub(crate) fn choice_reason(&self) -> &'static str {
        if self.devices.len() > 1 {
            "Several phones are connected"
        } else {
            "The chosen phone is not connected, another one is"
        }
    }

    fn take_event(&mut self, event: Event) {
        match event {
            Event::Bus(devices) => {
                self.bus_error = None;
                self.devices = devices;
                // Facts of a phone that left may be of another phone when one
                // comes back in its socket.
                let last = self.last_socket.as_ref();
                if !self
                    .devices
                    .iter()
                    .any(|device| last == Some(&device.socket))
                {
                    self.unlock.facts = None;
                }
                match &self.connection {
                    Connection::Connected { device, .. } | Connection::Failed { device, .. }
                        if self
                            .devices
                            .iter()
                            .any(|other| other.is_same_connection(device)) => {}
                    _ => self.connection = self.without_a_phone(),
                }
            }
            Event::BusFailed(error) => {
                self.write_log(
                    Severity::Error,
                    format!("The list of USB devices cannot be read: {error}"),
                );
                self.bus_error = Some(error);
            }
            Event::Connected { device, mode } => {
                self.write_log(Severity::Info, "Connected device: Lumia");
                self.write_log(Severity::Info, format!("Mode: {}", mode_title(mode)));
                // The name the phone gives over USB often carries its
                // product type. What the phone reads out later wins.
                if let Some(product_type) = device.product.as_deref().and_then(product_type_in_name)
                {
                    self.lumiadb.fill_from_phone(Some(&product_type), None);
                }
                // What decides about an unlock was read from another phone.
                let before = self.last_socket.replace(device.socket.clone());
                if before.is_some_and(|before| before != device.socket) {
                    self.unlock.facts = None;
                }
                self.connection = Connection::Connected { device, mode };
                self.info = None;
            }
            Event::ConnectFailed { device, error } => {
                self.write_log(
                    Severity::Error,
                    format!(
                        "The phone ({}) could not be opened: {error}",
                        device.describe()
                    ),
                );
                self.connection = Connection::Failed { device, error };
                self.info = None;
            }
            Event::Disconnected => {
                self.write_log(Severity::Info, "Phone disconnected");
                self.connection = self.without_a_phone();
                self.info = None;
            }
            Event::Info(page) => {
                if self.mode() == Some(page.mode) {
                    // The Download page looks the phone up by these. It
                    // takes them from here and never switches the phone to
                    // another mode to learn them.
                    self.lumiadb.fill_from_phone(
                        page.product_type.as_deref(),
                        page.product_code.as_deref(),
                    );
                    self.take_known_phone(&page);
                    self.info = Some(*page);
                }
            }
            Event::Log(severity, text) => self.write_log(severity, text),
            Event::Started { title } => {
                self.write_log(Severity::Info, title.clone());
                self.activity = Activity::Busy(Busy {
                    title,
                    step: None,
                    progress: None,
                    detail: None,
                    manual_reset: None,
                    cancellable: false,
                    cancelling: false,
                });
            }
            Event::Step(line) => {
                self.write_log(Severity::Info, line.clone());
                if let Activity::Busy(busy) = &mut self.activity {
                    busy.step = Some(line);
                    busy.progress = None;
                    busy.detail = None;
                    busy.manual_reset = None;
                }
            }
            Event::Progress { done, total } => {
                if let Activity::Busy(busy) = &mut self.activity {
                    busy.progress = Some((done, total));
                }
            }
            Event::Finished(outcome) => {
                let severity = if outcome.success {
                    Severity::Info
                } else {
                    Severity::Error
                };
                self.write_log(severity, outcome.message.clone());
                if let Some(detail) = &outcome.detail {
                    self.write_log(severity, detail.clone());
                }
                self.activity = if outcome.stays {
                    Activity::Done(outcome)
                } else {
                    Activity::Idle
                };
            }
            Event::Ffu { path, result } => {
                if let Err(error) = &result {
                    self.write_log(Severity::Error, format!("{}: {error}", path.display()));
                }
                self.flash.image.take_result(&path, &result);
                self.dump.image.take_result(&path, &result);
            }
            Event::Detail(detail) => {
                if let Activity::Busy(busy) = &mut self.activity {
                    busy.detail = Some(detail);
                }
            }
            Event::ManualReset(text) => {
                self.write_log(Severity::Warning, text.clone());
                if let Activity::Busy(busy) = &mut self.activity {
                    // A request that is repeated while it is shown (the disk
                    // that is looked for again) is not a new one.
                    if busy.manual_reset.as_ref() != Some(&text) {
                        self.requests_to_user += 1;
                    }
                    busy.manual_reset = Some(text);
                }
            }
            Event::Cancellable => {
                if let Activity::Busy(busy) = &mut self.activity {
                    busy.cancellable = true;
                }
            }
            Event::UnlockFacts(facts) => {
                self.unlock.facts = Some(*facts);
                // The files were checked against the phone that was read
                // before; they are chosen again for this one.
                self.unlock.profile = None;
                self.unlock.profile_check = None;
                self.unlock.donor = None;
                self.unlock.donor_check = None;
            }
            Event::UnlockFfu(check) => self.take_ffu_check(*check),
            Event::UnlockFiles(found) => {
                // Files found for a phone that was read before; a phone that
                // was read since keeps its own.
                if let Some(facts) = &mut self.unlock.facts
                    && facts.platform_id == found.platform_id
                    && facts.root_key_hash == found.root_key_hash
                {
                    facts.profile_ffu = found.profile_ffu;
                    facts.profile_supported = found.profile_supported;
                    facts.donor_ffu = found.donor_ffu;
                    facts.programmer = found.programmer;
                    facts.loaders = found.loaders;
                    facts.recovery_ffu = found.recovery_ffu;
                }
            }
            Event::RawAccess(result) => {
                self.raw_access = match result {
                    Ok(()) => RawAccess::Allowed,
                    Err(reason) => {
                        // The line of the assistants does not repeat it:
                        // it may name a disk of this computer.
                        self.write_log(
                            Severity::Warning,
                            format!("This program may not open disks: {reason}"),
                        );
                        RawAccess::Refused(reason)
                    }
                };
            }
            Event::Repository(list) => {
                self.download.list = Some(*list);
                // A download or a change may have brought a file that the
                // unlock was missing.
                if let Some(facts) = &self.unlock.facts {
                    let request = Request::FindUnlockFiles(Box::new(facts.clone()));
                    if !self.pending.contains(&request) {
                        self.pending.push(request);
                    }
                }
            }
            Event::Lumiadb(event) => self.lumiadb.apply(event),
        }
    }

    /// Takes in what the user did. Returns the request for the background
    /// thread, when there is one. A command that would start an operation
    /// while another runs is ignored.
    pub fn command(&mut self, command: Command) -> Option<Request> {
        match command {
            Command::Navigate(screen) => {
                self.screen = screen;
                if let Some(task) = Task::of(screen) {
                    return self.open_assistant(task);
                }
                // The repository may have changed on another page.
                (screen == Screen::Download).then_some(Request::ListRepository)
            }
            Command::SetMode(mode) => {
                self.set_preferences(Preferences {
                    mode,
                    show_log: if mode == self.preferences.mode {
                        self.preferences.show_log
                    } else {
                        mode.shows_log()
                    },
                });
                None
            }
            Command::SetShowLog(show_log) => {
                self.set_preferences(Preferences {
                    show_log,
                    ..self.preferences
                });
                None
            }
            Command::CheckDiskAccess => {
                if self.raw_access == RawAccess::Checking {
                    return None;
                }
                self.raw_access = RawAccess::Checking;
                Some(Request::CheckRawAccess)
            }
            Command::Assistant(command) => self.assistant_command(command),
            Command::AcceptDisclaimer => {
                self.disclaimer_accepted = true;
                self.disclaimer_open = false;
                None
            }
            Command::ShowDisclaimer => {
                self.disclaimer_open = true;
                None
            }
            Command::UsePhone(socket) => {
                self.chosen = Some(socket.clone());
                Some(Request::Use(socket))
            }
            Command::Refresh => Some(Request::RefreshInfo),
            Command::Switch(target) => {
                let offered = self.mode_screen().is_some_and(|screen| {
                    screen.choices.iter().any(|choice| choice.target == target)
                });
                if !(self.can_start() && offered) {
                    return None;
                }
                match (&self.test_mode_package, target) {
                    (Some(package), Target::Mode(Mode::Label)) => Some(Request::SwitchUsing {
                        target,
                        test_mode_package: package.clone(),
                    }),
                    _ => Some(Request::Switch(target)),
                }
            }
            Command::SaveDeviceLogs(folder) => {
                let has_logs = self
                    .info
                    .as_ref()
                    .is_some_and(|page| !page.log_files.is_empty());
                (self.can_start() && has_logs).then_some(Request::SaveLogs { folder })
            }
            Command::ExportLogs(folder) => self.can_start().then(|| Request::ExportLogs {
                folder,
                log: self.log_text(),
            }),
            Command::ChooseFlashImage(path) => {
                self.flash = FlashForm {
                    image: FfuChoice::Reading(path.clone()),
                    ..FlashForm::default()
                };
                Some(Request::InspectFfu(path))
            }
            Command::SetFlashAnyway(anyway) => {
                self.flash.anyway = anyway;
                None
            }
            Command::StartFlash => {
                self.flash.confirming = self.can_start() && self.flash_check().can_start;
                None
            }
            Command::ConfirmFlash => {
                let confirming = std::mem::take(&mut self.flash.confirming);
                let path = self.flash.image.path().cloned()?;
                (confirming && self.can_start() && self.flash_check().can_start).then_some(
                    Request::FlashFfu {
                        path,
                        anyway: self.flash.anyway,
                    },
                )
            }
            Command::CancelFlash => {
                self.flash.confirming = false;
                None
            }
            Command::ChooseDumpImage(path) => {
                self.dump.image = FfuChoice::Reading(path.clone());
                self.dump.skipped.clear();
                Some(Request::InspectFfu(path))
            }
            Command::ChooseDumpFolder(folder) => {
                self.dump.folder = Some(folder);
                None
            }
            Command::SetDumpCompress(compress) => {
                self.dump.compress = compress;
                None
            }
            Command::SetDumpPartition(name, included) => {
                self.dump.skipped.retain(|skipped| *skipped != name);
                if !included {
                    self.dump.skipped.push(name);
                }
                None
            }
            Command::StartDump => {
                if !self.can_start() || !self.dump_ready() {
                    return None;
                }
                let summary = self.dump.image.summary()?;
                let partitions = self.dump_partitions();
                Some(Request::DumpFfu {
                    ffu: summary.path.clone(),
                    folder: self.dump.folder.clone()?,
                    compress: self.dump.compress,
                    partitions,
                })
            }
            Command::ChooseBackupFile(xml) => {
                self.backup.xml = Some(xml);
                None
            }
            Command::StartBackup => {
                let xml = self.backup.xml.clone()?;
                // The table is read in the boot manager.
                (self.can_start()
                    && self.mode().is_some()
                    && self.no_way_to(Mode::BootManager).is_none())
                .then_some(Request::BackupPartitionTable { xml })
            }
            Command::Page(command) => self.page_command(command),
            Command::Confirm => {
                let confirmation = self.confirmation.take()?;
                self.can_start().then_some(confirmation.request)
            }
            Command::Decline => {
                self.confirmation = None;
                None
            }
            Command::CancelOperation => match &mut self.activity {
                Activity::Busy(busy) if busy.cancellable => {
                    busy.cancelling = true;
                    Some(Request::Cancel)
                }
                _ => None,
            },
            Command::DismissResult => {
                if matches!(self.activity, Activity::Done(_)) {
                    self.activity = Activity::Idle;
                }
                None
            }
            Command::ClearLog => {
                self.log.clear();
                None
            }
        }
    }

    /// What the Manual mode screen offers for the connected phone.
    pub fn mode_screen(&self) -> Option<ModeScreen> {
        let mode = self.mode()?;
        let security = self.info.as_ref().and_then(|page| page.bootloader_security);
        Some(modes::screen(mode, security))
    }

    /// What the Flash screen says about the chosen image and the phone.
    pub fn flash_check(&self) -> FlashCheck {
        let phone_line = match self.mode() {
            None => CONNECT_FIRST,
            Some(Mode::Flash) => {
                "The phone is in Flash mode. You can continue to flash the FFU image."
            }
            Some(Mode::SimpleIo) => {
                "The phone is in SimpleIO mode. You can continue to flash the FFU image."
            }
            Some(Mode::Ufp) => {
                "The phone is in Unified Flashing Platform mode. You can continue to flash the \
                 FFU image."
            }
            Some(_) => {
                "When you continue, the phone will be switched to Flash mode and then the FFU image \
                 will be flashed."
            }
        };
        let mut blockers = Vec::new();
        let mut warnings = Vec::new();
        let mut fit = None;
        match &self.flash.image {
            FfuChoice::None => {
                blockers.push("Select the FFU-file to flash to the phone.".to_owned())
            }
            FfuChoice::Reading(_) => blockers.push("The FFU-file is being read.".to_owned()),
            FfuChoice::Failed { error, .. } => {
                blockers.push(format!("This file cannot be flashed: {error}"));
            }
            FfuChoice::Read(summary) => {
                if summary.partial {
                    blockers.push(
                        "The FFU image was only downloaded in part. It cannot be flashed."
                            .to_owned(),
                    );
                }
                let page_platform = self
                    .info
                    .as_ref()
                    .and_then(|page| page.platform_id.as_deref());
                let found = ffu::fit(&summary.platform_id, page_platform);
                if let Fit::Differs { phone, image } = &found {
                    warnings.push(format!(
                        "The FFU image is made for platform {image}, and the phone is {phone}."
                    ));
                }
                fit = Some(found);
            }
        }
        if self.info.as_ref().is_some_and(|page| page.looks_unlocked) {
            warnings.push(UNLOCKED_WARNING.to_owned());
        }
        if self.mode().is_none() {
            blockers.push(CONNECT_FIRST.to_owned());
        }
        let can_start = blockers.is_empty() && (warnings.is_empty() || self.flash.anyway);
        FlashCheck {
            phone_line,
            fit,
            blockers,
            warnings,
            can_start,
        }
    }

    /// The partitions the dump writes.
    pub fn dump_partitions(&self) -> Vec<String> {
        self.dump
            .image
            .summary()
            .map(|summary| {
                summary
                    .partitions
                    .iter()
                    .filter(|partition| {
                        partition.present && !self.dump.skipped.contains(&partition.name)
                    })
                    .map(|partition| partition.name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether the dump has all it needs.
    pub fn dump_ready(&self) -> bool {
        self.dump
            .image
            .summary()
            .is_some_and(|summary| !summary.partial)
            && self.dump.folder.is_some()
            && !self.dump_partitions().is_empty()
    }

    /// A short line about the phone for the top of the window.
    pub fn phone_summary(&self) -> String {
        match &self.connection {
            Connection::NoPhone => "No phone connected".to_owned(),
            Connection::Choose if self.devices.len() == 1 => self.choice_reason().to_owned(),
            Connection::Choose => format!(
                "{} phones connected: choose the one to work with",
                self.devices.len()
            ),
            Connection::Connected { device, mode } => {
                let name = device
                    .product
                    .as_deref()
                    .filter(|name| !name.is_empty())
                    .unwrap_or("Lumia");
                format!("{name} in {} mode", mode_title(*mode))
            }
            Connection::Failed { device, .. } => {
                format!("{} could not be opened", device.describe())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LumiadbCommand;
    use crate::model::ffu::FfuPartition;

    fn device(socket: &str, product_id: u16) -> BusDevice {
        BusDevice {
            vendor_id: 0x0421,
            product_id,
            mode: wpi_usb::PhoneMode::Uefi,
            product: Some("Lumia 630".to_owned()),
            serial_number: None,
            socket: socket.to_owned(),
            connection: format!("c{socket}"),
        }
    }

    fn summary(platform: &str) -> Box<FfuSummary> {
        Box::new(FfuSummary {
            path: PathBuf::from("image.ffu"),
            platform_id: platform.to_owned(),
            firmware: None,
            os_version: None,
            size: 1 << 30,
            partial: false,
            partitions: vec![
                FfuPartition {
                    name: "EFIESP".to_owned(),
                    size: 1 << 20,
                    present: true,
                },
                FfuPartition {
                    name: "Data".to_owned(),
                    size: 1 << 20,
                    present: false,
                },
            ],
        })
    }

    #[test]
    fn a_flash_needs_an_image_a_phone_and_a_confirmation() {
        let mut state = AppState::new(true);
        assert!(!state.flash_check().can_start);
        assert_eq!(
            state.command(Command::ChooseFlashImage(PathBuf::from("image.ffu"))),
            Some(Request::InspectFfu(PathBuf::from("image.ffu")))
        );
        state.apply(Event::Ffu {
            path: PathBuf::from("image.ffu"),
            result: Ok(summary("Nokia.MSM8226.P6036")),
        });
        assert_eq!(state.flash_check().blockers, [CONNECT_FIRST]);

        state.apply(Event::Connected {
            device: device("1", 0x066E),
            mode: Mode::Flash,
        });
        assert!(state.flash_check().can_start);
        // Only a phone in one of these modes is not switched first.
        for (mode, stays) in [
            (Mode::Normal, false),
            (Mode::SimpleIo, true),
            (Mode::Ufp, true),
            (Mode::Flash, true),
        ] {
            state.apply(Event::Connected {
                device: device("1", 0x066E),
                mode,
            });
            let line = state.flash_check().phone_line;
            assert_eq!(line.contains("will be switched"), !stays, "{line}");
        }
        assert_eq!(state.command(Command::ConfirmFlash), None);
        assert_eq!(state.command(Command::StartFlash), None);
        assert!(state.flash.confirming);
        assert!(matches!(
            state.command(Command::ConfirmFlash),
            Some(Request::FlashFfu { anyway: false, .. })
        ));
        assert!(!state.flash.confirming);
    }

    #[test]
    fn an_image_for_another_platform_needs_the_choice_to_go_on_anyway() {
        let mut state = AppState::new(true);
        state.apply(Event::Connected {
            device: device("1", 0x066E),
            mode: Mode::Flash,
        });
        let mut page = InfoPage::new(Mode::Flash);
        page.platform_id = Some("Nokia.MSM8926.P6211.1.1".to_owned());
        state.apply(Event::Info(Box::new(page)));
        state.command(Command::ChooseFlashImage(PathBuf::from("image.ffu")));
        state.apply(Event::Ffu {
            path: PathBuf::from("image.ffu"),
            result: Ok(summary("Nokia.MSM8226.P6036")),
        });
        let check = state.flash_check();
        assert!(matches!(check.fit, Some(Fit::Differs { .. })));
        assert!(!check.can_start);
        state.command(Command::SetFlashAnyway(true));
        assert!(state.flash_check().can_start);
    }

    #[test]
    fn progress_belongs_to_the_step_and_a_result_stays_until_it_was_seen() {
        let mut state = AppState::new(true);
        state.apply(Event::Started {
            title: "Flashing original FFU...".to_owned(),
        });
        assert!(state.is_busy());
        assert_eq!(state.command(Command::StartBackup), None);
        state.apply(Event::Progress { done: 5, total: 10 });
        let Activity::Busy(busy) = &state.activity else {
            panic!("not busy");
        };
        assert_eq!(busy.fraction(), Some(0.5));
        state.apply(Event::Step("Rebooting phone to Flash mode...".to_owned()));
        let Activity::Busy(busy) = &state.activity else {
            panic!("not busy");
        };
        assert_eq!(busy.progress, None);
        state.apply(Event::Finished(Outcome::failure("Flash failed!")));
        assert!(matches!(state.activity, Activity::Done(_)));
        state.command(Command::DismissResult);
        assert_eq!(state.activity, Activity::Idle);
        assert!(state.log.iter().any(|line| line.text == "Flash failed!"));
    }

    #[test]
    fn two_phones_ask_for_a_choice_and_a_phone_that_left_is_forgotten() {
        let mut state = AppState::new(true);
        state.apply(Event::Bus(vec![device("1", 0x0661), device("2", 0x0661)]));
        assert_eq!(state.connection, Connection::Choose);
        assert_eq!(
            state.command(Command::UsePhone("2".to_owned())),
            Some(Request::Use("2".to_owned()))
        );
        state.apply(Event::Connected {
            device: device("2", 0x0661),
            mode: Mode::Normal,
        });
        assert_eq!(state.mode(), Some(Mode::Normal));
        // The other phone is not taken by itself, so it is offered.
        state.apply(Event::Bus(vec![device("1", 0x0661)]));
        assert_eq!(state.connection, Connection::Choose);
        assert_eq!(
            state.phone_summary(),
            "The chosen phone is not connected, another one is"
        );
        // The chosen one is back, or nothing is there.
        state.apply(Event::Bus(vec![device("2", 0x0661)]));
        assert_eq!(state.connection, Connection::NoPhone);
        state.apply(Event::Bus(Vec::new()));
        assert_eq!(state.connection, Connection::NoPhone);
    }

    fn named(product: &str, mode: Mode) -> Event {
        Event::Connected {
            device: BusDevice {
                product: Some(product.to_owned()),
                ..device("1", 0x066E)
            },
            mode,
        }
    }

    fn told(mode: Mode, public_id: &[u8], product_type: Option<&str>, code: Option<&str>) -> Event {
        let mut page = InfoPage::new(mode);
        page.public_id = Some(public_id.to_vec());
        page.product_type = product_type.map(str::to_owned);
        page.product_code = code.map(str::to_owned);
        Event::Info(Box::new(page))
    }

    const PUBLIC_ID: [u8; 20] = [0x5A; 20];

    #[test]
    fn a_failure_of_a_phone_that_does_not_answer_says_what_helps() {
        let no_answer = "no answer from the phone: the phone did not answer in time";
        let failed = || Outcome::failure("Failed to switch to Flash mode").with_detail(no_answer);
        let detail_after = |mode, outcome: Outcome| {
            let mut state = AppState::new(true);
            state.apply(named("Lumia 640 Dual SIM (RM-1077)", mode));
            state.apply(Event::Finished(outcome));
            match &state.activity {
                Activity::Done(outcome) => outcome.detail.clone(),
                other => panic!("no result: {other:?}"),
            }
        };
        let advice = silent_phone_advice();
        assert_eq!(
            detail_after(Mode::Normal, failed()),
            Some(format!("{no_answer}. {advice}"))
        );
        // Other modes, other reasons and what worked stay as they are.
        assert_eq!(
            detail_after(Mode::Flash, failed()).as_deref(),
            Some(no_answer)
        );
        let refused = "the phone refused the transfer";
        assert_eq!(
            detail_after(
                Mode::Normal,
                Outcome::failure("Flash failed!").with_detail(refused)
            )
            .as_deref(),
            Some(refused)
        );
        assert_eq!(
            detail_after(
                Mode::Normal,
                Outcome::success("Done").with_detail(no_answer)
            )
            .as_deref(),
            Some(no_answer)
        );
    }

    #[test]
    fn a_connected_phone_gives_the_product_type_in_its_name() {
        let mut state = AppState::new(true);
        state.apply(named("Lumia 640 Dual SIM (RM-1077)", Mode::Flash));
        assert_eq!(state.lumiadb.product_type, "RM-1077");
        assert_eq!(state.lumiadb.product_code, "");
        // What the phone reads out later wins.
        state.apply(told(Mode::Flash, &[1], Some("RM-1078"), Some("059V1R8")));
        assert_eq!(state.lumiadb.product_type, "RM-1078");

        let mut plain = AppState::new(true);
        plain.apply(named("Lumia 630", Mode::Flash));
        assert_eq!(plain.lumiadb.product_type, "");
    }

    #[test]
    fn a_phone_read_before_fills_in_its_type_and_code_in_flash_mode() {
        let mut state = AppState::new(true);
        state.apply(named("Lumia 630", Mode::Normal));
        state.apply(told(
            Mode::Normal,
            &PUBLIC_ID,
            Some("RM-976"),
            Some("059V1R8"),
        ));
        let saved = state
            .take_known_phones_change()
            .expect("the phone is remembered");
        assert_eq!(saved.phones()[0].product_type, "RM-976");
        assert_eq!(state.take_known_phones_change(), None);

        // The next start, with the phone in flash mode.
        let mut next = AppState::new(true);
        next.known_phones = saved;
        next.apply(named("Lumia 630", Mode::Flash));
        assert_eq!(next.lumiadb.product_type, "");
        next.apply(told(Mode::Flash, &PUBLIC_ID, None, None));
        assert_eq!(next.lumiadb.product_type, "RM-976");
        assert_eq!(next.lumiadb.product_code, "059V1R8");
        assert_eq!(
            next.log.last().map(|line| line.text.as_str()),
            Some(
                "Product type RM-976 and product code 059V1R8 filled in from when this phone was \
                 read before."
            )
        );
        assert_eq!(next.take_known_phones_change(), None);

        // Another phone in flash mode is not filled in.
        let mut other = AppState::new(true);
        other.known_phones = next.known_phones.clone();
        other.apply(named("Lumia 630", Mode::Flash));
        other.apply(told(Mode::Flash, &[7; 20], None, None));
        assert_eq!(other.lumiadb.product_type, "");
    }

    #[test]
    fn what_was_typed_is_never_overwritten_by_the_phone() {
        let mut state = AppState::new(true);
        state
            .known_phones
            .remember(&PUBLIC_ID, "RM-976", Some("059V1R8"));
        state.command(Command::Page(PageCommand::Lumiadb(
            LumiadbCommand::SetProductType("RM-821".to_owned()),
        )));
        state.command(Command::Page(PageCommand::Lumiadb(
            LumiadbCommand::SetProductCode("CODE".to_owned()),
        )));
        state.apply(named("Lumia 640 (RM-1077)", Mode::Flash));
        state.apply(told(Mode::Flash, &PUBLIC_ID, None, None));
        assert_eq!(state.lumiadb.product_type, "RM-821");
        assert_eq!(state.lumiadb.product_code, "CODE");
        assert!(
            !state
                .log
                .iter()
                .any(|line| line.text.contains("filled in from")),
            "nothing was used"
        );
    }

    #[test]
    fn a_public_id_of_zeros_remembers_nothing() {
        let mut state = AppState::new(true);
        state.apply(named("Lumia 630", Mode::Normal));
        state.apply(told(
            Mode::Normal,
            &[0; 20],
            Some("RM-976"),
            Some("059V1R8"),
        ));
        assert_eq!(state.take_known_phones_change(), None);
        assert_eq!(state.known_phones, KnownPhones::default());
    }

    #[test]
    fn a_refused_disk_is_logged_with_its_reason() {
        let mut state = AppState::new(true);
        state.apply(Event::RawAccess(Err(
            "access to /dev/rdisk0 was denied".to_owned()
        )));
        assert_eq!(
            state.raw_access,
            RawAccess::Refused("access to /dev/rdisk0 was denied".to_owned())
        );
        assert_eq!(
            state.log.last().map(|line| line.text.as_str()),
            Some("This program may not open disks: access to /dev/rdisk0 was denied")
        );
    }

    #[test]
    fn the_hint_about_disks_is_worded_for_a_front_end_that_can_get_rights() {
        use crate::model::forms::{ELEVATE_HINT, raw_disk_note, raw_disk_write_note};
        let hint = wpi_storage::access_hint();
        for note in [raw_disk_note, raw_disk_write_note] {
            assert!(note(false).contains(&format!("open disks: {hint}.")));
            assert!(note(true).contains(&format!("open disks: {ELEVATE_HINT}.")));
            assert!(!note(true).contains(hint));
        }
        assert_eq!(
            raw_disk_note(true),
            "The disk of the phone is opened directly in Mass Storage mode. That needs the right \
             to open disks: choose \"Use administrator rights...\", which restarts the part of \
             this program that talks to the phone with administrator rights. When it is \
             refused, the error says so and nothing is changed."
        );

        let failure = || {
            let mut outcome = Outcome::failure("Unlock failed");
            outcome.detail = Some(format!(
                "this program cannot open raw disks (access to disk was denied); {hint}"
            ));
            Event::Finished(outcome)
        };
        let mut plain = AppState::new(true);
        plain.apply(failure());
        let Activity::Done(outcome) = &plain.activity else {
            panic!("the result stays");
        };
        assert!(outcome.detail.as_deref().unwrap().ends_with(hint));

        let mut elevating = AppState::new(true);
        elevating.can_elevate = true;
        elevating.apply(failure());
        elevating.apply(Event::Log(Severity::Error, format!("no; {hint}")));
        let Activity::Done(outcome) = &elevating.activity else {
            panic!("the result stays");
        };
        assert!(outcome.detail.as_deref().unwrap().ends_with(ELEVATE_HINT));
        assert!(elevating.log.iter().all(|line| !line.text.contains(hint)));
    }

    #[test]
    fn the_dump_writes_the_partitions_that_are_present_and_chosen() {
        let mut state = AppState::new(true);
        state.command(Command::ChooseDumpImage(PathBuf::from("image.ffu")));
        state.apply(Event::Ffu {
            path: PathBuf::from("image.ffu"),
            result: Ok(summary("Nokia.MSM8226.P6036")),
        });
        assert_eq!(state.dump_partitions(), ["EFIESP"]);
        assert_eq!(state.command(Command::StartDump), None);
        state.command(Command::ChooseDumpFolder(PathBuf::from("out")));
        assert!(matches!(
            state.command(Command::StartDump),
            Some(Request::DumpFfu { ref partitions, .. }) if partitions == &["EFIESP"]
        ));
        state.command(Command::SetDumpPartition("EFIESP".to_owned(), false));
        assert!(!state.dump_ready());
    }
}
