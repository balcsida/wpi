//! The assistants that lead through the unlock and the restore of the boot
//! loader: Check, Confirm, Working, and Done or Failed.
//!
//! They decide nothing a second time. The checklist reads what the pages
//! Unlock bootloader and Restore bootloader already know (the
//! [`UnlockFacts`](super::UnlockFacts), the [`FfuCheck`](super::FfuCheck)s
//! of the chosen files, [`AppState::unlock_readiness`]), and the Start
//! button sends the very request that the page sends
//! ([`AppState::unlock_question`], [`AppState::restore_question`]).

use super::event::Outcome;
use super::glossary::Term;
use super::guide::{Button, START_WINDOWS_FIRST, connect_help, mode_in_words};
use super::modes::Target;
use super::prefs::UiMode;
use super::state::{Activity, AppState, Command, Connection, Screen};
use super::unlock::READING_TITLE;
use super::{FileChoice, PageCommand, Request};
use crate::content;
use serde::{Deserialize, Serialize};

/// Which assistant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Task {
    /// Unlock the boot loader.
    #[default]
    Unlock,
    /// Restore the boot loader.
    Restore,
}

impl Task {
    /// The page of the assistant.
    pub fn screen(self) -> Screen {
        match self {
            Task::Unlock => Screen::UnlockAssistant,
            Task::Restore => Screen::RestoreAssistant,
        }
    }

    /// The assistant of a page, if it is one.
    pub fn of(screen: Screen) -> Option<Task> {
        match screen {
            Screen::UnlockAssistant => Some(Task::Unlock),
            Screen::RestoreAssistant => Some(Task::Restore),
            _ => None,
        }
    }

    fn restore(self) -> bool {
        self == Task::Restore
    }
}

/// Where an assistant is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stage {
    /// The checklist.
    #[default]
    Check,
    /// What will happen, and the box to tick.
    Confirm,
    /// The operation runs.
    Working,
    /// The operation ended.
    Finished,
}

impl Stage {
    const ALL: [(Stage, &'static str); 4] = [
        (Stage::Check, "Check"),
        (Stage::Confirm, "Confirm"),
        (Stage::Working, "Working"),
        (Stage::Finished, "Done"),
    ];
}

/// What the assistants keep.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AssistantState {
    /// The assistant that was opened last.
    pub task: Task,
    /// Where it is.
    pub stage: Stage,
    /// Whether "I have read this" is ticked.
    pub read: bool,
    /// The step of the operation that runs, counted from 1; 0 before it
    /// started.
    pub phase: usize,
    /// Whether the phone has Bootloader Spec B, as it was when the
    /// operation started.
    pub spec_b: bool,
    /// How the operation ended.
    pub outcome: Option<Outcome>,
}

/// Whether this program may open the disk of the phone in mass storage
/// mode.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RawAccess {
    /// Not checked yet.
    #[default]
    Unknown,
    /// Being checked.
    Checking,
    /// It may.
    Allowed,
    /// It may not, and why, without what to do about it.
    Refused(String),
}

/// What the user did in an assistant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistantCommand {
    /// From the checklist to the confirmation.
    Continue,
    /// From the confirmation back to the checklist.
    Back,
    /// "I have read this" was ticked or not.
    SetRead(bool),
    /// Start the operation.
    Start,
    /// After the end, back to the checklist.
    Again,
    /// After the end, back to Home.
    Close,
}

/// The state of a line of the checklist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineState {
    /// It is there.
    Done,
    /// It is missing.
    Missing,
    /// This phone does not need it.
    NotNeeded,
    /// It is being checked or fetched.
    Checking,
    /// It cannot be told yet.
    Unknown,
}

impl LineState {
    /// The state in a word or two, next to the line.
    pub fn label(self) -> &'static str {
        match self {
            LineState::Done => "Done",
            LineState::Missing => "Missing",
            LineState::NotNeeded => "Not needed",
            LineState::Checking => "Checking",
            LineState::Unknown => "Not known yet",
        }
    }

    /// Whether the line lets the assistant go on.
    pub fn is_settled(self) -> bool {
        matches!(self, LineState::Done | LineState::NotNeeded)
    }
}

/// What a line of the checklist is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckItem {
    /// A phone is connected.
    Phone,
    /// The phone was looked at in flash mode.
    PhoneRead,
    /// This program may open the disk of the phone.
    DiskAccess,
    /// The stock FFU image of the phone.
    StockFfu,
    /// A donor FFU.
    DonorFfu,
    /// The emergency files.
    EmergencyFiles,
}

/// A line of the checklist.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckLine {
    /// What it is about.
    pub item: CheckItem,
    /// Its state.
    pub state: LineState,
    /// Whether the assistant waits for it. A line that is not required
    /// only makes the work easier.
    pub required: bool,
    /// What is checked, in a few words.
    pub title: &'static str,
    /// One or two plain sentences.
    pub explanation: String,
    /// The term the line is about, for its "?".
    pub term: Option<Term>,
    /// What a download for the line says, while it runs or when it failed.
    pub progress_text: Option<String>,
    /// How much of that download is there, from 0 to 1.
    pub fraction: Option<f32>,
    /// What solves it.
    pub buttons: Vec<Button>,
}

/// One step of what an operation does, in plain words, with the words of
/// the program that tell that it has started.
struct Phase {
    text: &'static str,
    /// Pieces of the status lines of the flows, in lower case. A guess from
    /// the texts of `wpi-unlock`: a line that is not known leaves the step
    /// as it is.
    keys: &'static [&'static str],
}

const PREPARE: Phase = Phase {
    text: "The phone restarts in flash mode, and the files are put together.",
    keys: &["flash mode", "assembling data"],
};

const RESTART: Phase = Phase {
    text: "The phone restarts and starts Windows.",
    // Not "booting phone": "Rebooting phone to Flash mode" comes first.
    keys: &["flashing done", "booting windows"],
};

const UNLOCK_SPEC_B: [Phase; 4] = [
    PREPARE,
    Phase {
        text: "Secure Boot is turned off: a new boot configuration is written to the phone.",
        keys: &["test signing", "uefi_bs_nv", "flashing"],
    },
    Phase {
        text: "The start files of Windows are patched, with the phone in mass storage mode.",
        keys: &[
            "mass storage",
            "backup partition",
            "boot optimization",
            "patching",
            "applying patches",
        ],
    },
    RESTART,
];

const UNLOCK_SPEC_A: [Phase; 4] = [
    PREPARE,
    Phase {
        text: "Patched boot loaders are written to the phone.",
        keys: &["emergency", "sending loader", "flashing"],
    },
    Phase {
        text: "The start files (EFIESP) are unlocked.",
        keys: &["applying patches", "patching", "efiesp"],
    },
    RESTART,
];

const RESTORE_SPEC_B: [Phase; 4] = [
    PREPARE,
    Phase {
        text: "The original start files are put back, with the phone in mass storage mode.",
        keys: &["mass storage", "patching", "root access", "applying"],
    },
    Phase {
        text: "The original boot configuration is put back.",
        keys: &["uefi_bs_nv", "flashing", "reset"],
    },
    RESTART,
];

const RESTORE_SPEC_A: [Phase; 4] = [
    PREPARE,
    Phase {
        text: "The original boot loaders are written back to the phone.",
        keys: &["emergency", "sending loader", "flashing"],
    },
    Phase {
        text: "The original start files (EFIESP) are put back.",
        keys: &["patching", "efiesp", "mass storage"],
    },
    RESTART,
];

fn phases(task: Task, spec_b: bool) -> &'static [Phase] {
    match (task, spec_b) {
        (Task::Unlock, true) => &UNLOCK_SPEC_B,
        (Task::Unlock, false) => &UNLOCK_SPEC_A,
        (Task::Restore, true) => &RESTORE_SPEC_B,
        (Task::Restore, false) => &RESTORE_SPEC_A,
    }
}

/// The step that a status line of a flow belongs to, counted from 1: the
/// last one it names.
fn phase_of(phases: &[Phase], line: &str) -> Option<usize> {
    let line = line.to_lowercase();
    phases
        .iter()
        .rposition(|phase| phase.keys.iter().any(|key| line.contains(key)))
        .map(|index| index + 1)
}

/// What the Advanced pages Unlock and Restore bootloader write before the
/// link to their assistant.
pub const ASSISTANT_NOTE: &str = "New to this? An assistant checks what is needed and leads you \
                                  through it:";

/// The link to the assistant on those pages.
pub const ASSISTANT_LINK: &str = "Open the step-by-step assistant";

/// What the line about the disk says when this program may not open it.
pub const DISK_REFUSED: &str = "In mass storage mode the phone shows up as a disk, but this \
                                program may not open disks without administrator rights.";

/// What follows when the front end can get those rights.
pub const DISK_ELEVATE: &str = "\"Use administrator rights...\" restarts the part of this program \
                                that talks to the phone with administrator rights.";

/// What the line about the disk says on macOS when the front end cannot get
/// more rights: the backend has those of the administrator then.
pub const DISK_NEEDS_FULL_ACCESS: &str = "In mass storage mode the phone shows up as a disk. This \
                                          program has administrator rights, but macOS lets it \
                                          open disks only with Full Disk Access too. Turn that \
                                          on for this app in System Settings > Privacy & \
                                          Security and start the app again. An entry of an older \
                                          copy of the app does not count: remove it and add this \
                                          one.";

/// The step after which the phone is not simply as it was, counted from 1.
pub const POINT_OF_NO_EASY_RETURN: usize = 2;

/// The headline of the outcome of an unlock or a restore that stopped
/// before the first change, as the operations write it.
const NOTHING_CHANGED: &str = "Nothing was changed on the phone";

/// The step marks above the assistant: the steps and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepMark {
    /// The name of the step.
    pub name: &'static str,
    /// Whether the assistant is at it.
    pub current: bool,
    /// Whether it lies behind.
    pub done: bool,
}

/// The checklist.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckStep {
    /// The lines.
    pub lines: Vec<CheckLine>,
    /// What the list comes to, in one sentence.
    pub summary: String,
    /// Whether everything that is needed is there.
    pub ready: bool,
    /// The button to the next step.
    pub next: Button,
}

/// What will happen, and the box to tick before Start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmStep {
    /// The heading of the list.
    pub happens_title: &'static str,
    /// What will happen, step by step.
    pub happens: Vec<&'static str>,
    /// Which step is the one after which there is no easy way back.
    pub no_return: String,
    /// The heading of the way back.
    pub way_back_title: &'static str,
    /// What the way back is.
    pub way_back: Vec<String>,
    /// A warning that the checks before the start found.
    pub warning: Option<String>,
    /// The heading of the details.
    pub details_title: &'static str,
    /// What the page itself asks, in its own words.
    pub details: Vec<String>,
    /// Whether "I have read this" is ticked.
    pub read: bool,
    /// The text of that box.
    pub read_label: &'static str,
    /// Whether the box about sharing how custom flashes go is ticked.
    /// `None`: the task uses no flashing profile on this phone, so the box
    /// is not there.
    pub share: Option<bool>,
    /// What starts.
    pub start: Button,
    /// Why Start does not work, while it does not.
    pub start_blocked: Option<&'static str>,
    /// Back to the checklist.
    pub back: Button,
}

/// While the operation runs.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkingStep {
    /// Such as "Step 2 of 4".
    pub step_line: String,
    /// What that step does, in plain words.
    pub phase: &'static str,
    /// What the program says it is doing.
    pub said: Option<String>,
    /// A second line of it, such as which attempt it is.
    pub detail: Option<String>,
    /// How far the current part is, from 0 to 1.
    pub fraction: Option<f32>,
    /// What the user has to do now, when the program waits for it.
    pub do_now: Option<String>,
    /// What the user must and must not do meanwhile.
    pub rules: Vec<&'static str>,
    /// Stops the operation, where it can be stopped.
    pub cancel: Option<Button>,
}

/// After the end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedStep {
    /// Whether it worked.
    pub success: bool,
    /// One sentence.
    pub headline: &'static str,
    /// What the program said at the end.
    pub said: Vec<String>,
    /// What was changed on the phone and what was not.
    pub changed: Option<String>,
    /// The heading of the state of the phone.
    pub phone_title: &'static str,
    /// The state the phone is in now.
    pub phone_now: Vec<String>,
    /// The heading of what to do next.
    pub next_title: &'static str,
    /// What to do next.
    pub next: Vec<&'static str>,
    /// The buttons for it.
    pub buttons: Vec<Button>,
}

/// The step the assistant is at.
#[derive(Debug, Clone, PartialEq)]
pub enum AssistantBody {
    /// The checklist.
    Check(CheckStep),
    /// The confirmation.
    Confirm(ConfirmStep),
    /// The work.
    Working(WorkingStep),
    /// The end.
    Finished(FinishedStep),
}

/// An assistant page.
#[derive(Debug, Clone, PartialEq)]
pub struct AssistantPage {
    /// The heading.
    pub title: &'static str,
    /// What the task is, in plain words.
    pub intro: &'static str,
    /// The term the intro uses.
    pub term: Term,
    /// The steps and where the assistant is.
    pub steps: Vec<StepMark>,
    /// The step.
    pub body: AssistantBody,
    /// For Advanced mode: the page of the original with every choice.
    pub advanced: Option<Button>,
}

fn file_name(path: &std::path::Path) -> String {
    path.display().to_string()
}

impl AppState {
    /// Whether the phone is being read for an unlock.
    fn reading_phone(&self) -> bool {
        matches!(&self.activity, Activity::Busy(busy) if busy.title == READING_TITLE)
    }

    fn phone_check(&self) -> CheckLine {
        let mut line = CheckLine {
            item: CheckItem::Phone,
            state: LineState::Missing,
            required: true,
            title: "A phone is connected",
            explanation: String::new(),
            term: None,
            progress_text: None,
            fraction: None,
            buttons: Vec::new(),
        };
        match &self.connection {
            Connection::Connected { device, mode } => {
                let name = device
                    .product
                    .as_deref()
                    .filter(|name| !name.is_empty())
                    .unwrap_or("A Lumia");
                line.explanation = format!("{name}. It is {}.", mode_in_words(*mode));
                // The assistants start in flash mode.
                if self.no_way_to(wpi_core::Mode::Flash).is_some() {
                    line.explanation.push_str(
                        " This assistant does not start from that mode: start Windows on the \
                         phone first. If Windows does not start, flash the stock FFU file of \
                         the phone on the Flash page, which works in this mode.",
                    );
                    line.buttons.push(
                        Button::command(
                            "Start Windows",
                            Command::Switch(Target::Mode(wpi_core::Mode::Normal)),
                        )
                        .enabled_if(self.can_start()),
                    );
                    line.buttons
                        .push(Button::go("Flash page...", Screen::Flash));
                } else {
                    line.state = LineState::Done;
                }
            }
            Connection::Choose => {
                line.explanation = format!(
                    "{}. Choose the one to work with on Home.",
                    self.choice_reason()
                );
                line.buttons.push(Button::go("Home", Screen::Home));
            }
            Connection::Failed { error, .. } => {
                line.explanation =
                    format!("A phone is connected, but it could not be opened: {error}");
                line.buttons.push(
                    Button::command("Try again", Command::Refresh).enabled_if(self.can_start()),
                );
            }
            Connection::NoPhone => line.explanation = connect_help().join(" "),
        }
        line
    }

    fn read_line(&self) -> CheckLine {
        let mut line = CheckLine {
            item: CheckItem::PhoneRead,
            state: LineState::Missing,
            required: true,
            title: "The phone was looked at",
            explanation: String::new(),
            term: Some(Term::FlashMode),
            progress_text: None,
            fraction: None,
            buttons: Vec::new(),
        };
        if self.reading_phone() {
            line.state = LineState::Checking;
            line.explanation =
                "The phone restarts in flash mode and is read. Nothing on it is changed."
                    .to_owned();
        } else if let Some(facts) = &self.unlock.facts {
            line.state = LineState::Done;
            let boot = if facts.spec_b {
                "Bootloader Spec B"
            } else {
                "Bootloader Spec A"
            };
            line.explanation = format!(
                "{boot}, platform {}.",
                facts.platform_id.as_deref().unwrap_or("not known")
            );
            if facts.unlock_stopped {
                line.explanation
                    .push_str(" An earlier unlock of this phone stopped half way.");
            } else if facts.already_unlocked {
                line.explanation.push_str(" The phone was unlocked before.");
                if !facts.spec_b && !facts.engineering_sbl3 {
                    line.explanation.push(' ');
                    line.explanation
                        .push_str(crate::content::UNLOCKED_WITHOUT_ENGINEERING_SBL3);
                }
            }
            line.buttons.push(
                Button::command("Read again", Command::Page(PageCommand::ReadPhone)).enabled_if(
                    self.can_start()
                        && self.mode().is_some()
                        && self.no_way_to(wpi_core::Mode::Flash).is_none(),
                ),
            );
        } else if self.mode().is_none() {
            line.state = LineState::Unknown;
            line.explanation = "Connect a phone first.".to_owned();
        } else if self.no_way_to(wpi_core::Mode::Flash).is_some() {
            line.state = LineState::Unknown;
            line.explanation = START_WINDOWS_FIRST.to_owned();
        } else {
            line.explanation = "To know what is needed, this program looks at the phone: which \
                                boot loader it has and which firmware fits. The phone restarts in \
                                flash mode for that. Nothing on it is changed."
                .to_owned();
            line.buttons.push(
                Button::command("Read the phone", Command::Page(PageCommand::ReadPhone))
                    .enabled_if(self.can_start()),
            );
        }
        line
    }

    /// Whether the operation of `task` opens the disk of the phone itself;
    /// `None` while the phone was not read.
    fn needs_disk(&self, task: Task) -> Option<bool> {
        let facts = self.unlock.facts.as_ref()?;
        let through_disk = if task.restore() {
            facts.spec_b
        } else {
            facts.spec_b || self.unlock.sbl3.is_some()
        };
        Some(through_disk && self.unlock.mounted.is_none())
    }

    fn disk_line(&self, task: Task) -> CheckLine {
        let mut line = CheckLine {
            item: CheckItem::DiskAccess,
            state: LineState::Unknown,
            required: true,
            title: "This program may open the disk of the phone",
            explanation: String::new(),
            term: Some(Term::MassStorageMode),
            progress_text: None,
            fraction: None,
            buttons: Vec::new(),
        };
        if self.needs_disk(task) == Some(false) {
            line.state = LineState::NotNeeded;
            line.required = false;
            line.explanation = if self.unlock.mounted.is_some() {
                "Not needed: the volumes of the phone are reached in the folder you chose."
                    .to_owned()
            } else {
                "Not needed: for this phone the work is done without opening its disk.".to_owned()
            };
            return line;
        }
        let check_again = Button::command("Check again", Command::CheckDiskAccess)
            .enabled_if(self.raw_access != RawAccess::Checking);
        match &self.raw_access {
            RawAccess::Unknown => {
                line.explanation = "In mass storage mode the phone shows up as a disk, and this \
                                    program has to open it. That has not been checked yet."
                    .to_owned();
                line.buttons
                    .push(Button::command("Check", Command::CheckDiskAccess));
            }
            RawAccess::Checking => {
                line.state = LineState::Checking;
                line.explanation = "Checking whether this program may open disks...".to_owned();
            }
            RawAccess::Allowed => {
                line.state = LineState::Done;
                line.explanation = "In mass storage mode the phone shows up as a disk, and this \
                                    program may open it."
                    .to_owned();
            }
            RawAccess::Refused(_) => {
                // The reason is in the log: it may name a disk of this
                // computer, which says nothing about the phone.
                line.state = LineState::Missing;
                line.explanation = if self.can_elevate {
                    line.buttons.push(Button::use_administrator_rights());
                    format!("{DISK_REFUSED} {DISK_ELEVATE}")
                } else if cfg!(target_os = "macos") {
                    DISK_NEEDS_FULL_ACCESS.to_owned()
                } else {
                    format!(
                        "{DISK_REFUSED} Close the program and {}.",
                        wpi_storage::access_hint()
                    )
                };
                line.buttons.push(check_again);
            }
        }
        line
    }

    fn stock_line(&self) -> CheckLine {
        let mut line = CheckLine {
            item: CheckItem::StockFfu,
            state: LineState::Unknown,
            required: true,
            title: "The stock firmware of the phone (FFU)",
            explanation: String::new(),
            term: Some(Term::Ffu),
            progress_text: None,
            fraction: None,
            buttons: Vec::new(),
        };
        let Some(facts) = &self.unlock.facts else {
            line.explanation = "Known once the phone was looked at.".to_owned();
            return line;
        };
        let progress = self.stock_progress();
        match (&self.unlock.profile, self.profile_ffu()) {
            (Some(chosen), _) => {
                let check = self
                    .unlock
                    .profile_check
                    .as_ref()
                    .filter(|check| &check.path == chosen);
                match check.map(|check| &check.fits) {
                    None => {
                        line.state = LineState::Checking;
                        line.explanation = format!("Reading {}...", file_name(chosen));
                    }
                    Some(Ok(true)) => {
                        line.state = LineState::Done;
                        line.explanation = format!("{} (chosen by you).", file_name(chosen));
                    }
                    Some(Ok(false)) => {
                        line.state = LineState::Missing;
                        line.explanation = format!(
                            "The file you chose is for another phone; this one has platform {}. \
                             Download the firmware of this phone, or choose another file.",
                            facts.platform_id.as_deref().unwrap_or("not known")
                        );
                    }
                    Some(Err(error)) => {
                        line.state = LineState::Missing;
                        line.explanation = format!("The file you chose cannot be used: {error}");
                    }
                }
            }
            (None, Some(found)) => {
                line.state = LineState::Done;
                line.explanation = format!("{}, found on this computer.", file_name(found));
            }
            (None, None) if progress.running => {
                line.state = LineState::Checking;
                line.explanation =
                    "Downloading the needed part of the firmware from LumiaDB.".to_owned();
            }
            (None, None) => {
                line.state = LineState::Missing;
                line.explanation = "The unlock takes files from the stock firmware of this \
                                    phone. LumiaDB has it; only the part that is needed is \
                                    downloaded."
                    .to_owned();
                if self.lumiadb.product_type.trim().is_empty()
                    && self.lumiadb.product_code.trim().is_empty()
                {
                    line.explanation.push_str(
                        " The phone has not told its product type: type it on the Get firmware \
                         page, or connect the phone while Windows runs.",
                    );
                }
            }
        }
        if line.state != LineState::Done {
            line.progress_text = progress.text;
            line.fraction = progress.fraction;
            let typed = !(self.lumiadb.product_type.trim().is_empty()
                && self.lumiadb.product_code.trim().is_empty());
            line.buttons.push(
                Button::command(
                    "Download from LumiaDB",
                    Command::Page(PageCommand::DownloadStockFfu),
                )
                .enabled_if(typed && !progress.running),
            );
            if !typed {
                line.buttons
                    .push(Button::go("Get firmware...", Screen::Download));
            }
            line.buttons.push(
                Button::choose("Choose a file...", FileChoice::Profile)
                    .enabled_if(self.can_start()),
            );
        }
        line
    }

    fn donor_line(&self) -> CheckLine {
        let mut line = CheckLine {
            item: CheckItem::DonorFfu,
            state: LineState::Unknown,
            required: true,
            title: "A donor FFU with Windows 10 Mobile",
            explanation: String::new(),
            term: Some(Term::DonorFfu),
            progress_text: None,
            fraction: None,
            buttons: Vec::new(),
        };
        if self.unlock.facts.is_none() {
            line.explanation = "Known once the phone was looked at.".to_owned();
            return line;
        }
        if self.profile_ffu().is_none() || self.profile_supported().is_none() {
            line.explanation = "Known once the stock firmware is there.".to_owned();
            // A search started on the Advanced page is shown all the same.
            let progress = self.donor_progress();
            if progress.running {
                line.state = LineState::Checking;
                line.progress_text = progress.text;
                line.fraction = progress.fraction;
            }
            return line;
        }
        if !self.needs_donor() {
            line.state = LineState::NotNeeded;
            line.required = false;
            line.explanation =
                "Not needed: the firmware of the phone has boot files that the unlock can patch."
                    .to_owned();
            return line;
        }
        let progress = self.donor_progress();
        match (&self.unlock.donor, self.donor_ffu()) {
            (Some(chosen), _) => {
                let check = self
                    .unlock
                    .donor_check
                    .as_ref()
                    .filter(|check| &check.path == chosen);
                match check.map(|check| &check.supported) {
                    None => {
                        line.state = LineState::Checking;
                        line.explanation = format!("Reading {}...", file_name(chosen));
                    }
                    Some(Ok(true)) => {
                        line.state = LineState::Done;
                        line.explanation = format!("{} (chosen by you).", file_name(chosen));
                    }
                    Some(Ok(false)) => {
                        line.state = LineState::Missing;
                        line.explanation = "The file you chose has no Windows version that the \
                                            unlock supports. Choose another one, or download one."
                            .to_owned();
                    }
                    Some(Err(error)) => {
                        line.state = LineState::Missing;
                        line.explanation = format!("The file you chose cannot be used: {error}");
                    }
                }
            }
            (None, Some(found)) => {
                line.state = LineState::Done;
                line.explanation = format!("{}, found on this computer.", file_name(found));
            }
            (None, None) if progress.running => {
                line.state = LineState::Checking;
                line.explanation = "Looking on LumiaDB for firmware with Windows 10 Mobile. \
                                    Only the needed part of each file is downloaded."
                    .to_owned();
            }
            (None, None) => {
                line.state = LineState::Missing;
                line.explanation = "The firmware of this phone is older than Windows 10 Mobile. \
                                    The unlock patches only fit boot files of Windows 10 Mobile, \
                                    so it takes them from the firmware of another phone, the \
                                    donor. Only those files of it are used."
                    .to_owned();
            }
        }
        if line.state != LineState::Done {
            line.progress_text = progress.text;
            line.fraction = progress.fraction;
            line.buttons.push(
                Button::command(
                    "Download from LumiaDB",
                    Command::Page(PageCommand::FindDonor),
                )
                .enabled_if(!progress.running),
            );
            line.buttons.push(
                Button::choose("Choose a file...", FileChoice::Donor).enabled_if(self.can_start()),
            );
        }
        line
    }

    /// The line of the emergency files, when the phone needs them.
    fn emergency_line(&self, task: Task) -> Option<CheckLine> {
        let mut line = CheckLine {
            item: CheckItem::EmergencyFiles,
            state: LineState::Unknown,
            required: true,
            title: "Emergency files",
            explanation: String::new(),
            term: Some(Term::EmergencyFiles),
            progress_text: None,
            fraction: None,
            buttons: Vec::new(),
        };
        let Some(facts) = &self.unlock.facts else {
            line.explanation =
                "Known once the phone was looked at. Only some phones need them.".to_owned();
            line.required = false;
            return Some(line);
        };
        if facts.spec_b {
            // The restore of Bootloader Spec B does not use them.
            if task.restore() {
                return None;
            }
            line.required = false;
            match self.programmer() {
                Some(path) => {
                    line.state = LineState::Done;
                    line.explanation = format!("{}.", file_name(path));
                }
                None => {
                    let progress = self.stock_progress();
                    line.state = if progress.running {
                        LineState::Checking
                    } else {
                        LineState::Missing
                    };
                    line.explanation = "Not required for this phone, but without them it may \
                                        pause for up to 30 seconds between restarts, and you may \
                                        have to restart it by hand. They come with the firmware \
                                        download."
                        .to_owned();
                    line.buttons.push(
                        Button::command(
                            "Download from LumiaDB",
                            Command::Page(PageCommand::DownloadStockFfu),
                        )
                        .enabled_if(!progress.running),
                    );
                    line.buttons.push(
                        Button::choose("Choose a file...", FileChoice::Programmer)
                            .enabled_if(self.can_start()),
                    );
                }
            }
            return Some(line);
        }
        if facts.boot_loader_unlocked {
            return None;
        }
        match (&self.unlock.loaders, self.loaders()) {
            (Some(chosen), _) => {
                line.state = LineState::Done;
                line.explanation = format!("{}.", file_name(chosen));
            }
            (None, Some(found)) => {
                line.state = LineState::Done;
                line.explanation = format!("{}, from the download folder.", file_name(found));
            }
            (None, None) => {
                let progress = self.stock_progress();
                line.state = if progress.running {
                    LineState::Checking
                } else {
                    LineState::Missing
                };
                line.explanation = "This phone needs the emergency flash loaders of its chip. \
                                    They come with the firmware download from LumiaDB. You can \
                                    also choose a folder that holds them."
                    .to_owned();
                line.progress_text = progress.text;
                line.fraction = progress.fraction;
                let typed = !(self.lumiadb.product_type.trim().is_empty()
                    && self.lumiadb.product_code.trim().is_empty());
                line.buttons.push(
                    Button::command(
                        "Download from LumiaDB",
                        Command::Page(PageCommand::DownloadStockFfu),
                    )
                    .enabled_if(typed && !progress.running),
                );
                if !typed {
                    line.buttons
                        .push(Button::go("Get firmware...", Screen::Download));
                }
                line.buttons.push(
                    Button::choose("Choose a folder...", FileChoice::Loaders)
                        .enabled_if(self.can_start()),
                );
            }
        }
        Some(line)
    }

    /// The checklist of an assistant.
    pub fn check_lines(&self, task: Task) -> Vec<CheckLine> {
        let mut lines = vec![
            self.phone_check(),
            self.read_line(),
            self.disk_line(task),
            self.stock_line(),
        ];
        if task == Task::Unlock {
            lines.push(self.donor_line());
        }
        lines.extend(self.emergency_line(task));
        lines
    }

    fn check_step(&self, task: Task) -> CheckStep {
        let lines = self.check_lines(task);
        let open = lines
            .iter()
            .filter(|line| line.required && !line.state.is_settled())
            .count();
        let readiness = self.unlock_readiness(task.restore());
        let ready = open == 0 && readiness.ready();
        let again = task == Task::Unlock && self.unlocked_before();
        let summary = if ready && again {
            let mut summary = content::UNLOCKED_ALREADY.to_owned();
            if self.unlock.sbl3.is_none()
                && !self
                    .unlock
                    .facts
                    .as_ref()
                    .is_some_and(|facts| facts.spec_b || facts.engineering_sbl3)
            {
                summary.push(' ');
                summary.push_str(content::UNLOCK_AGAIN_SAME_SBL3);
            }
            summary
        } else if ready {
            "Everything that is needed is there. Continue to see what will happen.".to_owned()
        } else if open == 1 {
            "One line above is not done yet.".to_owned()
        } else if open > 1 {
            // Lines that are not known yet count too, so not "needed".
            format!("{open} lines above are not done yet.")
        } else {
            // The lines are settled, but the page knows of something more.
            readiness.blockers.join(" ")
        };
        CheckStep {
            lines,
            summary,
            ready,
            next: Button::command(
                if again {
                    "Unlock again anyway"
                } else {
                    "Continue"
                },
                Command::Assistant(AssistantCommand::Continue),
            )
            .enabled_if(ready && self.can_start()),
        }
    }

    /// The phone was unlocked by this tool before, and that unlock was
    /// finished.
    fn unlocked_before(&self) -> bool {
        self.unlock
            .facts
            .as_ref()
            .is_some_and(|facts| facts.already_unlocked && !facts.unlock_stopped)
    }

    fn question_of(&self, task: Task) -> Option<super::Confirmation> {
        match task {
            Task::Unlock => self.unlock_question(),
            Task::Restore => self.restore_question(),
        }
    }

    fn confirm_step(&self, task: Task) -> ConfirmStep {
        let spec_b = self.unlock.facts.as_ref().is_some_and(|facts| facts.spec_b);
        let question = self.question_of(task);
        let details = question
            .as_ref()
            .map(|question| question.lines.clone())
            .unwrap_or_default();
        let warning = details
            .iter()
            .find_map(|line| line.strip_prefix("Warning: "))
            .map(str::to_owned);
        let (no_return, way_back, start) = match task {
            Task::Unlock => (
                format!(
                    "{}Step {POINT_OF_NO_EASY_RETURN} is the point after which there is no easy \
                     way back. If the unlock stops after it, the phone may not start Windows \
                     until its boot loader is restored or its stock firmware is flashed.",
                    if self.unlocked_before() {
                        "The boot loader is unlocked already, and this unlocks it again. "
                    } else {
                        ""
                    }
                ),
                vec![
                    "To undo the unlock later, use Restore the boot loader in this program."
                        .to_owned(),
                    "If the phone does not start any more, flash its complete stock FFU file in \
                     flash mode: on the Flash page in Advanced mode, or with the original \
                     Windows Phone Internals on Windows. Keep that file before you start."
                        .to_owned(),
                    content::NEW_PORT.to_owned(),
                ],
                "Unlock the boot loader",
            ),
            Task::Restore => (
                format!(
                    "Step {POINT_OF_NO_EASY_RETURN} is the point after which there is no easy way \
                     back. If the restore stops after it, the phone may not start Windows until \
                     its stock firmware is flashed."
                ),
                vec![
                    "To unlock the phone again later, use the unlock assistant.".to_owned(),
                    "If the phone does not start any more, flash its complete stock FFU file in \
                     flash mode: on the Flash page in Advanced mode, or with the original \
                     Windows Phone Internals on Windows."
                        .to_owned(),
                    content::NEW_PORT.to_owned(),
                ],
                "Restore the boot loader",
            ),
        };
        let possible = question.is_some() && self.can_start();
        let start_blocked = if !self.assistant.read {
            Some("Tick \"I have read this\" first.")
        } else if !self.can_start() {
            Some("Another task is running. Wait until it has ended.")
        } else if question.is_none() {
            Some("Something that is needed went missing. Go back to the check.")
        } else {
            None
        };
        ConfirmStep {
            happens_title: "What will happen",
            happens: phases(task, spec_b)
                .iter()
                .map(|phase| phase.text)
                .collect(),
            no_return,
            way_back_title: "The way back",
            way_back,
            warning,
            details_title: "In detail",
            details,
            read: self.assistant.read,
            read_label: "I have read this",
            // Only the custom flash of the newer boot loader searches for a
            // flashing profile.
            share: spec_b.then_some(self.lumiadb.share),
            start: Button::command(start, Command::Assistant(AssistantCommand::Start))
                .enabled_if(possible && self.assistant.read),
            start_blocked,
            back: Button::command(
                "Back to the check",
                Command::Assistant(AssistantCommand::Back),
            ),
        }
    }

    fn working_step(&self, task: Task) -> WorkingStep {
        let phases = phases(task, self.assistant.spec_b);
        let number = self.assistant.phase.clamp(1, phases.len());
        let busy = match &self.activity {
            Activity::Busy(busy) => Some(busy),
            _ => None,
        };
        WorkingStep {
            step_line: format!("Step {number} of {}", phases.len()),
            phase: phases[number - 1].text,
            said: Some(
                busy.and_then(|busy| busy.step.clone().or_else(|| Some(busy.title.clone())))
                    .unwrap_or_else(|| "Starting...".to_owned()),
            ),
            detail: busy.and_then(|busy| busy.detail.clone()),
            fraction: busy.and_then(|busy| busy.fraction()),
            do_now: busy.and_then(|busy| busy.manual_reset.clone()),
            rules: vec![
                "Keep the phone connected until this page says that the work has ended. Do not \
                 unplug it.",
                "Do not press keys on the phone unless this page asks you to.",
                "The phone restarts several times. That is expected.",
            ],
            cancel: busy.filter(|busy| busy.cancellable).map(|busy| {
                Button::command(
                    if busy.cancelling {
                        "Stopping..."
                    } else {
                        "Stop"
                    },
                    Command::CancelOperation,
                )
                .enabled_if(!busy.cancelling)
            }),
        }
    }

    fn finished_step(&self, task: Task) -> FinishedStep {
        let outcome = self
            .assistant
            .outcome
            .clone()
            .unwrap_or_else(|| Outcome::failure("The work ended without a result."));
        let mut said = vec![outcome.message.clone()];
        said.extend(outcome.detail.clone());
        let home = Button::command("Back to Home", Command::Assistant(AssistantCommand::Close));
        if outcome.success {
            let windows = self
                .mode_screen()
                .is_some_and(|screen| {
                    screen
                        .choices
                        .iter()
                        .any(|choice| choice.target == Target::Mode(wpi_core::Mode::Normal))
                })
                .then(|| {
                    Button::command(
                        "Start Windows",
                        Command::Switch(Target::Mode(wpi_core::Mode::Normal)),
                    )
                    .enabled_if(self.can_start())
                });
            // Root access needs mass storage mode, which a phone with the
            // older boot loader only has with an engineering SBL3.
            let root_possible = self.assistant.spec_b || self.unlock.sbl3.is_some();
            return match task {
                Task::Unlock => FinishedStep {
                    success: true,
                    headline: "The boot loader is unlocked.",
                    said,
                    changed: None,
                    phone_title: "The phone now",
                    phone_now: vec![
                        "The boot loader of the phone is unlocked. The phone restarts and starts \
                         Windows; that can take a few minutes."
                            .to_owned(),
                    ],
                    next_title: "What next",
                    next: if root_possible {
                        vec![
                            "Wait until Windows has started on the phone.",
                            "To change system files of Windows, enable root access next.",
                            "Keep the stock FFU file of the phone: you need it to go back.",
                        ]
                    } else {
                        vec![
                            "Wait until Windows has started on the phone.",
                            crate::content::ROOT_NEEDS_ENGINEERING_SBL3,
                            "Keep the stock FFU file of the phone: you need it to go back.",
                        ]
                    },
                    buttons: windows
                        .into_iter()
                        .chain(root_possible.then(|| {
                            Button::go("Enable root access...", Screen::EnableRootAccess)
                                .enabled_if(self.can_start())
                        }))
                        .chain([home])
                        .collect(),
                },
                Task::Restore => FinishedStep {
                    success: true,
                    headline: "The boot loader is restored.",
                    said,
                    changed: None,
                    phone_title: "The phone now",
                    phone_now: vec![
                        "The phone has its original boot loader again. It restarts and starts \
                         Windows; that can take a few minutes."
                            .to_owned(),
                    ],
                    next_title: "What next",
                    next: vec![
                        "Wait until Windows has started on the phone.",
                        "To bring everything back to how it came from the factory, flash its \
                         stock FFU file on the Flash page in Advanced mode.",
                    ],
                    buttons: windows.into_iter().chain([home]).collect(),
                },
            };
        }

        let phases = phases(task, self.assistant.spec_b);
        let number = self.assistant.phase.clamp(1, phases.len());
        let untouched = outcome.message == NOTHING_CHANGED || number < POINT_OF_NO_EASY_RETURN;
        let what = if task.restore() { "restore" } else { "unlock" };
        let changed = if outcome.message == NOTHING_CHANGED {
            "Nothing on the phone was changed: the checks before the first change found a \
             problem."
                .to_owned()
        } else if untouched {
            format!(
                "The {what} stopped in step {number} of {}, before the first change. Most \
                 likely nothing on the phone was changed.",
                phases.len()
            )
        } else {
            format!(
                "The {what} stopped in step {number} of {}: {} The phone was changed, so it may \
                 not start Windows now.",
                phases.len(),
                phases[number - 1].text
            )
        };
        let phone_now = vec![match &self.connection {
            Connection::Connected { mode, .. } => {
                format!("The phone is connected. It is {}.", mode_in_words(*mode))
            }
            _ => "The phone is not connected, or it is restarting.".to_owned(),
        }];
        let next = if untouched {
            vec![
                "Read what the program said above, and solve it.",
                "Then check again: the checklist shows what is missing.",
            ]
        } else {
            vec![
                "Copy the log and keep it: it tells what was done.",
                "Start the work again from the check. A phone that was changed half way is \
                 often fixed by a second run.",
                "If the phone does not start Windows any more, flash its stock FFU file in \
                 flash mode: on the Flash page in Advanced mode, or with the original Windows \
                 Phone Internals on Windows.",
            ]
        };
        let mut buttons = vec![
            Button::copy_log(),
            Button::command("Check again", Command::Assistant(AssistantCommand::Again)),
        ];
        if !untouched && self.preferences.mode == UiMode::Advanced {
            buttons.push(Button::go("Flash page...", Screen::Flash));
        }
        buttons.push(home);
        FinishedStep {
            success: false,
            headline: if task.restore() {
                "The restore did not finish."
            } else {
                "The unlock did not finish."
            },
            said,
            changed: Some(changed),
            phone_title: "The phone now",
            phone_now,
            next_title: "What to do",
            next,
            buttons,
        }
    }

    /// The assistant page of `task`.
    pub fn assistant_page(&self, task: Task) -> AssistantPage {
        // Another assistant that runs or ended is shown as it is; the other
        // one starts at the check.
        let stage = if self.assistant.task == task {
            self.assistant.stage
        } else {
            Stage::Check
        };
        let position = Stage::ALL
            .iter()
            .position(|(known, _)| *known == stage)
            .unwrap_or(0);
        let steps = Stage::ALL
            .iter()
            .enumerate()
            .map(|(index, (_, name))| StepMark {
                name,
                current: index == position,
                done: index < position,
            })
            .collect();
        let body = match stage {
            Stage::Check => AssistantBody::Check(self.check_step(task)),
            Stage::Confirm => AssistantBody::Confirm(self.confirm_step(task)),
            Stage::Working => AssistantBody::Working(self.working_step(task)),
            Stage::Finished => AssistantBody::Finished(self.finished_step(task)),
        };
        let (title, intro, advanced) = match task {
            Task::Unlock => (
                "Unlock the boot loader",
                "The boot loader is the first program that runs when the phone starts. Unlocked, \
                 it also starts software that Microsoft did not sign. This assistant checks what \
                 is needed, tells you what will happen, and then does it.",
                Button::go("Open the Unlock bootloader page", Screen::UnlockBootloader),
            ),
            Task::Restore => (
                "Restore the boot loader",
                "This puts the original boot loader back after an unlock, so that the phone \
                 checks Windows again as it did when it was new. Apps and data stay.",
                Button::go(
                    "Open the Restore bootloader page",
                    Screen::RestoreBootloader,
                ),
            ),
        };
        AssistantPage {
            title,
            intro,
            term: Term::BootLoader,
            steps,
            body,
            advanced: (self.preferences.mode == UiMode::Advanced).then_some(advanced),
        }
    }

    /// Takes in a command of an assistant.
    pub(crate) fn assistant_command(&mut self, command: AssistantCommand) -> Option<Request> {
        let task = self.assistant.task;
        match command {
            AssistantCommand::Continue => {
                if self.assistant.stage == Stage::Check && self.check_step(task).ready {
                    self.assistant.stage = Stage::Confirm;
                    self.assistant.read = false;
                }
                None
            }
            AssistantCommand::Back => {
                if self.assistant.stage == Stage::Confirm {
                    self.assistant.stage = Stage::Check;
                }
                None
            }
            AssistantCommand::SetRead(read) => {
                self.assistant.read = read;
                None
            }
            AssistantCommand::Start => {
                if self.assistant.stage != Stage::Confirm
                    || !self.assistant.read
                    || !self.can_start()
                {
                    return None;
                }
                let question = self.question_of(task)?;
                self.assistant.stage = Stage::Working;
                self.assistant.phase = 0;
                self.assistant.outcome = None;
                self.assistant.spec_b =
                    self.unlock.facts.as_ref().is_some_and(|facts| facts.spec_b);
                Some(question.request)
            }
            AssistantCommand::Again => {
                if self.assistant.stage == Stage::Finished {
                    self.assistant = AssistantState {
                        task,
                        ..AssistantState::default()
                    };
                }
                None
            }
            AssistantCommand::Close => {
                if self.assistant.stage != Stage::Working {
                    self.assistant = AssistantState {
                        task,
                        ..AssistantState::default()
                    };
                    self.screen = Screen::Home;
                }
                None
            }
        }
    }

    /// Opens the assistant of `task`. Returns the check whether disks may
    /// be opened, when it was not done yet.
    pub(crate) fn open_assistant(&mut self, task: Task) -> Option<Request> {
        if self.assistant.task != task && self.assistant.stage != Stage::Working {
            self.assistant = AssistantState {
                task,
                ..AssistantState::default()
            };
        }
        (self.raw_access == RawAccess::Unknown).then(|| {
            self.raw_access = RawAccess::Checking;
            Request::CheckRawAccess
        })
    }

    /// What an assistant takes from the events of the operation it started.
    pub(crate) fn assistant_follows(&mut self, event: &super::Event) {
        if self.assistant.stage != Stage::Working {
            return;
        }
        match event {
            super::Event::Started { .. } => self.assistant.phase = 1,
            super::Event::Step(line) => {
                let phases = phases(self.assistant.task, self.assistant.spec_b);
                if let Some(found) = phase_of(phases, line) {
                    self.assistant.phase = self.assistant.phase.max(found);
                }
            }
            super::Event::Finished(outcome) => {
                self.assistant.stage = Stage::Finished;
                self.assistant.outcome = Some(outcome.clone());
                // The assistant shows the result itself; elsewhere the
                // window shows it as for every operation.
                if self.screen == self.assistant.task.screen()
                    && matches!(self.activity, Activity::Done(_))
                {
                    self.activity = Activity::Idle;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_lines_find_their_step_and_unknown_ones_none() {
        let unlock = phases(Task::Unlock, true);
        assert_eq!(
            phase_of(unlock, "Rebooting phone to Flash mode..."),
            Some(1)
        );
        assert_eq!(phase_of(unlock, "Enabling Test Signing"), Some(2));
        assert_eq!(phase_of(unlock, "Create backup partition..."), Some(3));
        // A line that names a later step as well belongs to the later one.
        assert_eq!(phase_of(unlock, "Flashing done. Rebooting..."), Some(4));
        assert_eq!(phase_of(unlock, "Something else"), None);
        for task in [Task::Unlock, Task::Restore] {
            for spec_b in [true, false] {
                assert!(phases(task, spec_b).len() > POINT_OF_NO_EASY_RETURN);
            }
        }
    }
}
