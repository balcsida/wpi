//! What the background thread tells the interface.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use wpi_core::{BusDevice, Mode};

use super::download::LumiadbEvent;
use super::ffu::FfuSummary;
use super::info::InfoPage;
use super::platform::RepositoryList;
use super::unlock::{FfuCheck, UnlockFacts};

/// How much a log line matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// What happened.
    Info,
    /// Something the user should know before going on.
    Warning,
    /// Something that failed.
    Error,
}

/// How an operation ended, as the result page shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Whether the operation did what it was started for.
    pub success: bool,
    /// The headline, for example `Flash successful!`.
    pub message: String,
    /// More about it, for example the reason of a failure.
    pub detail: Option<String>,
    /// Whether the result stays on the screen until the user has seen it.
    /// A mode switch that worked needs no such page: the screen of the new
    /// mode says it all.
    pub stays: bool,
}

impl Outcome {
    /// An operation that worked.
    pub fn success(message: impl Into<String>) -> Self {
        Outcome {
            success: true,
            message: message.into(),
            detail: None,
            stays: true,
        }
    }

    /// An operation that failed.
    pub fn failure(message: impl Into<String>) -> Self {
        Outcome {
            success: false,
            message: message.into(),
            detail: None,
            stays: true,
        }
    }

    /// The same outcome with a second line.
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// The same outcome, written to the log only.
    pub fn quietly(mut self) -> Self {
        self.stays = false;
        self
    }
}

/// One thing that happened on the background thread.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The phones on the bus. Sent when the list changes.
    Bus(Vec<BusDevice>),
    /// The bus could not be read.
    BusFailed(String),
    /// A phone was opened and its mode is known.
    Connected {
        /// The phone as the bus shows it.
        device: BusDevice,
        /// The mode it is in.
        mode: Mode,
    },
    /// A phone is on the bus, but it could not be opened or recognised.
    ConnectFailed {
        /// The phone as the bus shows it.
        device: BusDevice,
        /// Why.
        error: String,
    },
    /// The phone that was connected is gone: unplugged, off, or restarting.
    Disconnected,
    /// What the Info screen shows for the connected phone.
    Info(Box<InfoPage>),
    /// A line for the log pane.
    Log(Severity, String),
    /// An operation started.
    Started {
        /// What is being done, for example `Flashing original FFU...`.
        title: String,
    },
    /// The step an operation is at, for example
    /// `Rebooting phone to Flash mode...`.
    Step(String),
    /// How far the current step is.
    Progress {
        /// Units done.
        done: u64,
        /// Units in all.
        total: u64,
    },
    /// The operation ended.
    Finished(Outcome),
    /// An FFU file was looked at.
    Ffu {
        /// The file.
        path: PathBuf,
        /// What it holds, or why it cannot be used.
        result: Result<Box<FfuSummary>, String>,
    },
    /// A second line for the step, such as which attempt the switch is at.
    Detail(String),
    /// The phone has to be restarted by hand: the busy screen says how.
    ManualReset(String),
    /// The operation that runs can be stopped with [`Request::Cancel`](super::Request::Cancel).
    Cancellable,
    /// What the unlock and the restore of the boot loader need to know of
    /// the phone, with the files the repository has for it.
    UnlockFacts(Box<UnlockFacts>),
    /// An FFU image chosen for an unlock or a restore was looked at.
    UnlockFfu(Box<FfuCheck>),
    /// The files of the repository for the phone that was read, looked up
    /// again after the repository changed. The phone was not asked.
    UnlockFiles(Box<UnlockFacts>),
    /// Whether this program may open the disk of the phone in mass storage
    /// mode, or why not, without what to do about it.
    RawAccess(Result<(), String>),
    /// What the repository holds.
    Repository(Box<RepositoryList>),
    /// What a search on LumiaDB found, or how far a download is.
    Lumiadb(LumiadbEvent),
}
