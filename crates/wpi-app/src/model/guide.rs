//! What the pages for a novice show, as plain data: the navigation of each
//! [`UiMode`], the Home page and the Help page.
//!
//! Every text and every decision (what is listed, which button works and
//! why not) is made here, so that any toolkit can draw it. The assistants
//! for the unlock and the restore of the boot loader are in
//! [`assistant`](super::assistant).

use wpi_core::Mode;

use super::glossary::Term;
use super::info::SILENT_PHONE_ADVICE;
use super::modes::Target;
use super::prefs::UiMode;
use super::state::{Activity, AppState, Command, Connection, Screen};
use super::{FileChoice, PageCommand};

/// What a button does when it is clicked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Does {
    /// Gives a command to the model.
    Command(Command),
    /// Asks for a file or folder, which then gives its command.
    Choose(FileChoice),
    /// Copies the whole log to the clipboard.
    CopyLog,
    /// Asks the front end to start the part of the program that talks to
    /// the phone again with administrator rights.
    UseAdministratorRights,
}

/// A button of a page: its text, whether it works now, and what it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    /// The text on the button.
    pub label: String,
    /// Whether it can be clicked now.
    pub enabled: bool,
    /// What it does.
    pub does: Does,
}

impl Button {
    /// A button that gives a command.
    pub fn command(label: impl Into<String>, command: Command) -> Self {
        Button {
            label: label.into(),
            enabled: true,
            does: Does::Command(command),
        }
    }

    /// A button that asks for a file.
    pub fn choose(label: impl Into<String>, choice: FileChoice) -> Self {
        Button {
            label: label.into(),
            enabled: true,
            does: Does::Choose(choice),
        }
    }

    /// A button that copies the log.
    pub fn copy_log() -> Self {
        Button {
            label: "Copy the log".to_owned(),
            enabled: true,
            does: Does::CopyLog,
        }
    }

    /// A button that asks the front end for administrator rights.
    pub fn use_administrator_rights() -> Self {
        Button {
            label: "Use administrator rights...".to_owned(),
            enabled: true,
            does: Does::UseAdministratorRights,
        }
    }

    /// The same button, enabled only when `enabled` holds.
    pub fn enabled_if(mut self, enabled: bool) -> Self {
        self.enabled = self.enabled && enabled;
        self
    }

    /// A button that goes to a page.
    pub fn go(label: impl Into<String>, screen: Screen) -> Self {
        Self::command(label, Command::Navigate(screen))
    }
}

// ----------------------------------------------------------------------
// Navigation
// ----------------------------------------------------------------------

/// One entry of the navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavEntry {
    /// The page it shows.
    pub screen: Screen,
    /// Its name in the navigation.
    pub label: &'static str,
}

/// A group of entries, with a heading or without one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavGroup {
    /// The heading.
    pub title: Option<&'static str>,
    /// The entries.
    pub entries: Vec<NavEntry>,
}

fn group(title: &'static str, screens: &[Screen]) -> NavGroup {
    NavGroup {
        title: Some(title),
        entries: screens
            .iter()
            .map(|&screen| NavEntry {
                screen,
                label: screen.title(),
            })
            .collect(),
    }
}

/// The navigation of a mode. Advanced lists every page of the original
/// program with its name, and Home; Simple lists the tasks.
pub fn navigation(mode: UiMode) -> Vec<NavGroup> {
    match mode {
        UiMode::Simple => vec![NavGroup {
            title: None,
            entries: [
                (Screen::Home, "Home"),
                (Screen::UnlockAssistant, "Unlock"),
                (Screen::RestoreAssistant, "Restore"),
                (Screen::Backup, "Back up"),
                (Screen::Download, "Get firmware"),
                (Screen::Help, "Help"),
            ]
            .into_iter()
            .map(|(screen, label)| NavEntry { screen, label })
            .collect(),
        }],
        UiMode::Advanced => vec![
            group("General", &[Screen::Home]),
            group("Phone", &[Screen::Info, Screen::ManualMode]),
            group(
                "Unlock",
                &[
                    Screen::UnlockBootloader,
                    Screen::RestoreBootloader,
                    Screen::EnableRootAccess,
                    Screen::DisableRootAccess,
                ],
            ),
            group(
                "Platform",
                &[
                    Screen::Backup,
                    Screen::Flash,
                    Screen::Dump,
                    Screen::Download,
                ],
            ),
            group(
                "Help",
                &[Screen::GettingStarted, Screen::Help, Screen::About],
            ),
        ],
    }
}

/// The name of a page in the navigation of a mode, when it is listed there.
pub fn nav_label(mode: UiMode, screen: Screen) -> Option<&'static str> {
    navigation(mode)
        .into_iter()
        .flat_map(|group| group.entries)
        .find(|entry| entry.screen == screen)
        .map(|entry| entry.label)
}

// ----------------------------------------------------------------------
// Home
// ----------------------------------------------------------------------

/// What Home says about the phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneCard {
    /// One sentence: what is connected and in which mode.
    pub headline: String,
    /// What else is known: the boot loader, the firmware.
    pub lines: Vec<String>,
    /// What to do, when there is no phone or it cannot be used.
    pub help: Vec<String>,
    /// Choices, such as which of two phones to use.
    pub buttons: Vec<Button>,
}

/// A task on Home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskCard {
    /// The task, such as "Unlock the boot loader".
    pub title: &'static str,
    /// One line in plain words.
    pub explanation: &'static str,
    /// The term that the explanation uses.
    pub term: Option<Term>,
    /// Whether it can start now, or what is missing.
    pub status: String,
    /// Whether the status is good news.
    pub ready: bool,
    /// What opens the task.
    pub button: Button,
}

/// The Home page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomePage {
    /// The heading of the phone card.
    pub phone_title: &'static str,
    /// The phone.
    pub phone: PhoneCard,
    /// The heading above the tasks.
    pub tasks_title: &'static str,
    /// The tasks.
    pub tasks: Vec<TaskCard>,
}

/// What to do to connect a phone, on the operating system this program was
/// built for.
pub fn connect_help() -> Vec<String> {
    let mut lines = vec!["Connect the phone to this computer with a USB cable.".to_owned()];
    if cfg!(windows) {
        lines.push(
            "Windows needs the Lumia USB driver for the phone. It is installed with the original \
             Windows Phone Internals or with the Windows Device Recovery Tool."
                .to_owned(),
        );
    } else if cfg!(target_os = "linux") {
        lines.push(format!(
            "On Linux, install the udev rules {} that come with this program, so that it may \
             open the phone without root, then plug the phone in again.",
            wpi_storage::UDEV_RULES
        ));
    } else if cfg!(target_os = "macos") {
        lines.push("macOS needs no driver for the phone.".to_owned());
    }
    lines.push(
        "A phone that is switched off can be started in flash mode: hold Volume up while you \
         connect the cable."
            .to_owned(),
    );
    lines.push("The phone is found by itself in every mode this program knows.".to_owned());
    lines
}

/// What Home says to do with a phone whose boot loader only takes an image:
/// SimpleIO mode and the flashing platform (UFP).
pub const TAKES_AN_IMAGE_HELP: [&str; 2] = [
    "The stock FFU file of the phone can be flashed in this mode: use the Flash page. The phone \
     is not switched to another mode for that.",
    "The unlock and the restore of the boot loader do not start from this mode. Start Windows \
     on the phone first.",
];

/// What a task on Home says when the phone has to start Windows before it.
pub const START_WINDOWS_FIRST: &str = "Start Windows on the phone first.";

/// The mode of the phone in a few plain words, after "The phone is".
pub fn mode_in_words(mode: Mode) -> &'static str {
    match mode {
        Mode::Normal => "running Windows",
        Mode::Label => "in label mode, a mode for the factory",
        Mode::BootManager => "in its boot manager",
        Mode::Flash => "in flash mode",
        Mode::PhoneInfo => "in phone info mode",
        Mode::Ufp => "in flash mode (Unified Flashing Platform)",
        Mode::SimpleIo => "in SimpleIO mode",
        Mode::QualcommDownload | Mode::QualcommFlash => "in emergency mode",
        Mode::MassStorage => "in mass storage mode",
    }
}

impl AppState {
    /// What the boot loader of the connected phone is, as far as is known.
    pub fn boot_loader_line(&self) -> String {
        if let Some(facts) = &self.unlock.facts {
            return if facts.unlock_stopped && !facts.boot_loader_unlocked {
                "An unlock of the boot loader stopped half way.".to_owned()
            } else if facts.already_unlocked || facts.boot_loader_unlocked {
                "The boot loader is unlocked.".to_owned()
            } else {
                "The boot loader is locked.".to_owned()
            };
        }
        match &self.info {
            Some(page) if page.looks_unlocked => {
                "The boot loader looks unlocked: Secure Boot is off.".to_owned()
            }
            Some(page) if page.bootloader_security == Some(true) => {
                "The boot loader is locked.".to_owned()
            }
            Some(page) if page.bootloader_security == Some(false) => {
                "The security of the boot loader is off.".to_owned()
            }
            _ => "Whether the boot loader is locked is known once the unlock assistant has read \
                  the phone."
                .to_owned(),
        }
    }

    fn phone_card(&self) -> PhoneCard {
        let mut card = PhoneCard {
            headline: String::new(),
            lines: Vec::new(),
            help: Vec::new(),
            buttons: Vec::new(),
        };
        match &self.connection {
            Connection::NoPhone => {
                card.headline = "No phone is connected.".to_owned();
                card.help = connect_help();
                if let Some(error) = &self.bus_error {
                    card.lines
                        .push(format!("The USB devices cannot be listed: {error}"));
                }
            }
            Connection::Choose => {
                card.headline = match self.devices.len() {
                    1 => format!("{}.", self.choice_reason()),
                    count => format!(
                        "{count} phones are connected. This program works with one at a time."
                    ),
                };
                card.lines.push("Choose the one to work with.".to_owned());
                for device in &self.devices {
                    card.buttons.push(
                        Button::command(
                            format!("Use {} (socket {})", device.describe(), device.socket),
                            Command::UsePhone(device.socket.clone()),
                        )
                        .enabled_if(self.can_start()),
                    );
                }
            }
            Connection::Failed { device, error } => {
                card.headline = format!(
                    "A phone is connected ({}), but it could not be opened.",
                    device.describe()
                );
                card.lines.push(format!("The reason: {error}"));
                card.help = connect_help();
                card.buttons.push(
                    Button::command("Try again", Command::Refresh).enabled_if(self.can_start()),
                );
            }
            Connection::Connected { device, mode } => {
                let name = device
                    .product
                    .as_deref()
                    .filter(|name| !name.is_empty())
                    .unwrap_or("A Lumia");
                card.headline = format!("{name} is connected. It is {}.", mode_in_words(*mode));
                card.lines.push(self.boot_loader_line());
                match &self.info {
                    None => card
                        .lines
                        .push("Reading what the phone tells about itself...".to_owned()),
                    Some(page) => {
                        if page.silent {
                            card.lines.push(
                                "It does not answer when this program asks it about itself."
                                    .to_owned(),
                            );
                            card.help = SILENT_PHONE_ADVICE.map(str::to_owned).to_vec();
                        }
                        if let Some(firmware) = &page.firmware {
                            card.lines.push(format!("Firmware: {firmware}"));
                        }
                        match (&page.product_type, &page.product_code) {
                            (Some(product_type), Some(code)) => card
                                .lines
                                .push(format!("Product type {product_type}, product code {code}")),
                            (Some(product_type), None) => {
                                card.lines.push(format!("Product type {product_type}"));
                            }
                            _ => {}
                        }
                    }
                }
                if self.no_way_to(Mode::Flash).is_some() {
                    card.help
                        .extend(TAKES_AN_IMAGE_HELP.iter().map(|line| (*line).to_owned()));
                    card.buttons
                        .push(Button::go("Flash page...", Screen::Flash));
                    card.buttons.push(
                        Button::command(
                            "Start Windows",
                            Command::Switch(Target::Mode(Mode::Normal)),
                        )
                        .enabled_if(self.can_start()),
                    );
                }
            }
        }
        card
    }

    /// Whether a task can start now, or what is missing. `starts_in` is the
    /// mode it first switches the phone to.
    fn task_status(&self, needs_phone: bool, starts_in: Mode) -> (String, bool) {
        if matches!(self.activity, Activity::Busy(_)) {
            return (
                "Another task is running. Wait until it has ended.".to_owned(),
                false,
            );
        }
        if needs_phone && self.mode().is_none() {
            return ("Connect a phone first.".to_owned(), false);
        }
        if self.no_way_to(starts_in).is_some() {
            return (START_WINDOWS_FIRST.to_owned(), false);
        }
        ("Can start now.".to_owned(), true)
    }

    /// What Home shows.
    pub fn home_page(&self) -> HomePage {
        let mut tasks = Vec::new();

        let (mut status, ready) = self.task_status(true, Mode::Flash);
        if ready {
            status = match &self.unlock.facts {
                Some(facts) if facts.unlock_stopped => {
                    "An earlier unlock stopped half way. Run it again to finish it.".to_owned()
                }
                Some(facts) if facts.already_unlocked => {
                    "The boot loader is unlocked already. It can be unlocked again.".to_owned()
                }
                _ => "Can start now. The assistant first checks what is needed.".to_owned(),
            };
        }
        tasks.push(TaskCard {
            title: "Unlock the boot loader",
            explanation: "Lets the phone start software that Microsoft did not sign, such as a \
                          changed Windows. Needed for root access and other systems.",
            term: Some(Term::BootLoader),
            status,
            ready,
            button: Button::go("Unlock...", Screen::UnlockAssistant),
        });

        let (status, ready) = self.task_status(true, Mode::Flash);
        tasks.push(TaskCard {
            title: "Restore the boot loader",
            explanation: "Puts the original boot loader back after an unlock, so that the phone \
                          checks Windows again as it did when it was new.",
            term: Some(Term::BootLoader),
            status,
            ready,
            button: Button::go("Restore...", Screen::RestoreAssistant),
        });

        let (mut status, ready) = self.task_status(true, Mode::MassStorage);
        if ready {
            status = "Can start now. A full backup needs an unlocked boot loader.".to_owned();
        }
        tasks.push(TaskCard {
            title: "Back up the phone",
            explanation: "Copies the system, the apps and the data of the phone into files on \
                          this computer.",
            term: Some(Term::MassStorageMode),
            status,
            ready,
            button: Button::go("Back up...", Screen::Backup),
        });

        tasks.push(TaskCard {
            title: "Get firmware",
            explanation: "Downloads the stock firmware of a Lumia and its emergency files from \
                          LumiaDB. Works without a phone.",
            term: Some(Term::Ffu),
            status: "Can start now.".to_owned(),
            ready: true,
            button: Button::go("Get firmware...", Screen::Download),
        });

        let button = match self.preferences.mode {
            UiMode::Simple => Button::command(
                "Switch to Advanced mode",
                Command::SetMode(UiMode::Advanced),
            ),
            UiMode::Advanced => Button::go("Phone info...", Screen::Info),
        };
        tasks.push(TaskCard {
            title: "Advanced tools",
            explanation: "Every page of the original program: phone info, modes, flashing, \
                          dumps, root access and the log.",
            term: None,
            status: match self.preferences.mode {
                UiMode::Simple => "In Advanced mode.".to_owned(),
                UiMode::Advanced => "Listed in the navigation.".to_owned(),
            },
            ready: true,
            button,
        });

        HomePage {
            phone_title: "Your phone",
            phone: self.phone_card(),
            tasks_title: "What do you want to do?",
            tasks,
        }
    }
}

// ----------------------------------------------------------------------
// Help
// ----------------------------------------------------------------------

/// The Help page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpPage {
    /// The heading.
    pub title: &'static str,
    /// Where else to read.
    pub links: Vec<Button>,
    /// The heading of the glossary.
    pub glossary_title: &'static str,
    /// The terms, in order.
    pub terms: Vec<Term>,
}

/// What the Help page shows.
pub fn help_page() -> HelpPage {
    HelpPage {
        title: "Help",
        links: vec![
            Button::go("Getting started", Screen::GettingStarted),
            Button::go("About this program", Screen::About),
        ],
        glossary_title: "Glossary",
        terms: Term::ALL.to_vec(),
    }
}

/// A link of the Advanced pages to LumiaDB: its text, whether it works
/// now, and what the download it started says.
#[derive(Debug, Clone, PartialEq)]
pub struct FirmwareLink {
    /// The link.
    pub button: Button,
    /// How far its download is, or how it ended.
    pub status: Option<String>,
    /// The part that is there, from 0 to 1, while it downloads.
    pub fraction: Option<f32>,
}

/// The text of the LumiaDB links next to the FFU fields, as the original
/// writes it.
pub const FIND_ON_LUMIADB: &str = "Find and download one from LumiaDB...";

impl AppState {
    /// The link next to the field of the profile FFU (`false`) or of the
    /// donor FFU (`true`).
    pub fn firmware_link(&self, donor: bool) -> FirmwareLink {
        let line = if donor {
            self.donor_progress()
        } else {
            self.stock_progress()
        };
        let command = if donor {
            PageCommand::FindDonor
        } else {
            PageCommand::DownloadStockFfu
        };
        let usable = if donor {
            self.unlock.facts.is_some()
        } else {
            true
        };
        FirmwareLink {
            button: Button::command(FIND_ON_LUMIADB, Command::Page(command))
                .enabled_if(usable && !line.running),
            status: line.text,
            fraction: line.fraction,
        }
    }
}

/// How far a download of the assistants and links is.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Progress {
    pub(crate) running: bool,
    pub(crate) text: Option<String>,
    pub(crate) fraction: Option<f32>,
}

impl AppState {
    /// How far the download of the stock FFU image is.
    pub(crate) fn stock_progress(&self) -> Progress {
        use wpi_lumiadb::search::FoundKind;
        let form = &self.lumiadb;
        if form.searching {
            return Progress {
                running: true,
                text: form.status.clone(),
                fraction: None,
            };
        }
        if let Some(row) = form.active_download(FoundKind::Ffu) {
            let progress = row.progress_text();
            return Progress {
                running: true,
                text: Some(if progress.is_empty() {
                    format!("{}: {}", row.name, row.state.name())
                } else {
                    format!("{}: {}, {progress}", row.name, row.state.name())
                }),
                fraction: row.fraction(),
            };
        }
        if let Some(row) = form.failed_download(FoundKind::Ffu)
            && let super::DownloadState::Failed(reason) = &row.state
        {
            return Progress {
                running: false,
                text: Some(format!("The download failed: {reason}")),
                fraction: None,
            };
        }
        Progress {
            running: false,
            // What the last search said, such as that the product type is
            // missing.
            text: form.status.clone().filter(|_| form.downloads.is_empty()),
            fraction: None,
        }
    }

    /// How far the search for a donor FFU is.
    pub(crate) fn donor_progress(&self) -> Progress {
        let search = &self.lumiadb.donor;
        Progress {
            running: search.is_active(),
            text: search.text(),
            fraction: search.fraction(),
        }
    }
}
