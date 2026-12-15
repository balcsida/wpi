//! What the program knows and does, without anything of the toolkit that
//! draws it.
//!
//! - [`Engine`] follows the phones on a bus and runs operations on the one
//!   that is connected. It is generic over [`wpi_core::Bus`], so the same
//!   code runs on the USB bus and on a bus with simulated phones.
//! - [`Worker`] runs an engine on a background thread.
//! - [`Request`] is what a screen can ask the background thread for, and
//!   [`Event`] is what comes back.
//! - [`AppState`] is what the screens show. It changes only through
//!   [`AppState::apply`] and [`AppState::command`].
//! - [`Operation`] is where further operations plug in.
//! - [`Environment`] is what the operations get besides the phone: the
//!   disks of the computer and the settings with the repository.
//! - [`Downloader`] downloads firmware from LumiaDB on threads of its own,
//!   next to whatever the phone is doing.
//! - [`guide`] and [`assistant`] are the pages for a novice: Home, Help and
//!   the assistants for the unlock and the restore of the boot loader. Every
//!   text and every decision of them is plain data here; the view only
//!   draws it. [`prefs`] remembers Simple or Advanced, and [`phones`] what
//!   phones told about themselves.

pub mod assistant;
pub mod download;
pub mod engine;
pub mod env;
pub mod event;
pub mod ffu;
pub mod forms;
pub mod glossary;
pub mod guide;
pub mod info;
pub mod modes;
pub mod operation;
pub mod phones;
pub mod platform;
pub mod prefs;
pub mod sharing;
pub mod state;
pub mod unlock;
pub mod worker;

pub use assistant::{
    AssistantBody, AssistantCommand, AssistantPage, AssistantState, CheckItem, CheckLine,
    LineState, RawAccess, Stage, Task,
};
pub use download::{
    DonorSearch, DownloadRow, DownloadState, Downloader, Downloads, FoundRow, LumiadbCommand,
    LumiadbEvent, LumiadbForm, LumiadbRequest,
};
pub use engine::Engine;
pub use env::{
    AnyDisk, DiskRetry, Disks, Environment, MEMORY_DISK, MemoryDisks, Settings, SharedImage,
};
pub use event::{Event, Outcome, Severity};
pub use ffu::{FfuPartition, FfuSummary, Fit};
pub use forms::{
    BackupFiles, BackupKind, Confirmation, CustomFlashForm, Dialog, DialogKind, DownloadForm,
    FileChoice, ImageCard, ImageFile, ImageForm, PageCommand, Part, PartFiles, Readiness,
    UnlockForm,
};
pub use glossary::Term;
pub use guide::{Button, Does, FirmwareLink, HelpPage, HomePage, NavEntry, NavGroup};
pub use info::{InfoPage, Row, Section, Tone};
pub use modes::{Choice, ModeScreen, PowerAction, Target};
pub use operation::{Context, Operation, Request, Sink};
pub use phones::{KnownPhone, KnownPhones, KnownPhonesFile};
pub use platform::{PartitionPlan, RepoChange, RepositoryFile, RepositoryList};
pub use prefs::{Preferences, PreferencesFile, UiMode};
pub use state::{
    Activity, AppState, BackupForm, Busy, Command, Connection, DumpForm, FfuChoice, FlashCheck,
    FlashForm, LogLine, Screen,
};
pub use unlock::{FfuCheck, ImagePlan, RelockPlan, UnlockFacts, UnlockPlan};
pub use worker::{Dispatch, Worker};
