//! What can go wrong.

use std::path::PathBuf;
use std::time::Duration;

use wpi_core::Mode;

use crate::flow::Finding;

/// What the operation waited for when it ran out of time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// The phone to come back in another of its applications.
    AppSwitch,
    /// The phone to come back after the emergency programmer restarted it.
    AfterProgrammer,
    /// The phone to leave for a manual restart.
    ManualResetLeave,
    /// The phone to come back after a manual restart.
    ManualResetReturn,
    /// The phone to leave after the newer method told it to restart.
    LeaveAfterFlash,
    /// The boot manager to hand over to the flash application after a
    /// manual restart (15 s in the original as well).
    FlashAfterBootManager,
    /// The phone to come back in the boot manager or the flash application
    /// after it was written to and restarted.
    AfterFlash,
    /// The phone to come back in emergency download mode, or with the
    /// loader in emergency flash mode.
    Emergency,
    /// The phone to boot Windows.
    Boot,
}

/// Why an operation did not finish.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Finding, opening or following the phone failed.
    #[error(transparent)]
    Core(#[from] wpi_core::Error),

    /// The boot manager, the flash application or the phone info application
    /// reported a failure, or the connection to it failed.
    #[error(transparent)]
    Uefi(#[from] lumia_flashapp::Error),

    /// The emergency programmer could not be started.
    #[error(transparent)]
    Emergency(#[from] qcom_edl::Error),

    /// The data to write does not fit the rules of the custom flash, or the
    /// phone cannot take it.
    #[error(transparent)]
    Plan(#[from] wpi_customflash::Error),

    /// The FFU image could not be read.
    #[error(transparent)]
    Ffu(#[from] wpi_ffu::Error),

    /// The partition table could not be read or changed.
    #[error(transparent)]
    Gpt(#[from] wpi_gpt::Error),

    /// A file could not be read.
    #[error("cannot read {}: {source}", path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// Why.
        source: std::io::Error,
    },

    /// The phone is not in the mode the step needs ("Unexpected Mode").
    #[error("unexpected mode: the phone is {}, {wanted} mode was expected", found.map_or("gone".to_owned(), |mode| format!("in {mode} mode")))]
    UnexpectedMode {
        /// The mode the step needs.
        wanted: Mode,
        /// The mode the phone is in; `None` when it is not connected.
        found: Option<Mode>,
    },

    /// After its restart the phone came back in a mode other than flash or
    /// boot manager ("Phone is in wrong mode").
    #[error("phone is in wrong mode: it should have come back in boot manager or flash mode, it is {}", found.map_or("gone".to_owned(), |mode| format!("in {mode} mode")))]
    WrongMode {
        /// The mode the phone is in.
        found: Option<Mode>,
    },

    /// A wait that has no time limit in the original ran out of the limit
    /// that was set for it (see [`crate::Limits`]).
    #[error("waited {} s in vain for {what:?}", waited.as_secs())]
    Timeout {
        /// What was waited for.
        what: Wait,
        /// How long.
        waited: Duration,
    },

    /// The older method needs an FFU image of the phone to borrow its
    /// signed headers, and none was given or found.
    #[error(
        "no valid profile FFU found in repository: an FFU file for this phone model is needed before anything can be written to the phone"
    )]
    NoReferenceFfu,

    /// The phone stopped answering the newer method
    /// (`FlashNotAnsweredException`). The dispatcher falls back to the older
    /// method on this; it only comes out of [`crate::Flasher::newer_method`].
    #[error("the phone stopped answering during the flash")]
    NotAnswered(#[source] Box<Error>),

    /// The custom flash did not get the data written ("Custom flash
    /// failed"). `cause` is the error behind it, when there is one; the
    /// older method fails without one when its search gave up.
    #[error("custom flash failed{}", cause.as_ref().map_or(String::new(), |cause| format!(": {cause}")))]
    CustomFlashFailed {
        /// What went wrong.
        cause: Option<Box<Error>>,
    },

    /// A partition that the operation needs is not in the partition table of
    /// the phone ("Target partition not found!").
    #[error("partition {0} not found in the partition table of the phone")]
    PartitionNotFound(String),

    /// A partition image does not have the size of its partition.
    #[error("raw partition has wrong size: 0x{size:X} bytes, 0x{expected:X} expected")]
    WrongSize {
        /// The size of the image.
        size: u64,
        /// The size of the partition.
        expected: u64,
    },

    /// An argument cannot be used.
    #[error("{0}")]
    InvalidArgument(String),

    /// The custom ROM archive cannot be read, or something in it cannot be
    /// trusted.
    #[error("bad custom ROM archive: {0}")]
    BadArchive(String),

    /// The images do not fit the phone, or there is nothing to flash
    /// ("Flash failed!"); the text is the one of the original, such as
    /// "Size of partition 'MainOS' is too big.".
    #[error("flash failed! {0}")]
    FlashRefused(String),

    /// An unlock, relock or patch on the phone stopped with a message of
    /// the original (the `ExitFailure` of its view models, or a
    /// `WPinternalsException`), such as "Failed to unlock the bootloader".
    #[error("{message}{}", detail.as_ref().map_or(String::new(), |detail| format!(" {detail}")))]
    Failed {
        /// The headline.
        message: String,
        /// The line below it, when the original has one.
        detail: Option<String>,
    },

    /// Patching the files or partitions of the phone failed.
    #[error(transparent)]
    Patch(#[from] wpi_imagepatch::Error),

    /// The disk of the phone in mass storage mode could not be read or
    /// written.
    #[error(transparent)]
    Storage(#[from] wpi_storage::Error),

    /// A boot image of the phone (SBL1, SBL2, SBL3 or a loader) could not
    /// be read or patched.
    #[error(transparent)]
    BootImage(#[from] wpi_qcom_image::Error),

    /// The UEFI partition could not be read or patched.
    #[error(transparent)]
    UefiImage(#[from] wpi_uefi::Error),

    /// The checks before the first write found problems; nothing was
    /// written to the phone (see [`crate::preflight`]).
    #[error(
        "nothing was changed on the phone, because: {}",
        .0.iter().map(ToString::to_string).collect::<Vec<_>>().join(" Also: ")
    )]
    Preflight(Vec<Finding>),
}

impl Error {
    /// [`Error::Failed`] from the texts of the original.
    pub(crate) fn failed(message: impl Into<String>, detail: Option<&str>) -> Self {
        Error::Failed {
            message: message.into(),
            detail: detail.map(str::to_owned),
        }
    }
}

impl Error {
    /// Whether this is a lost connection or a phone that gave no answer
    /// (`BadConnectionException` of the original).
    pub fn is_bad_connection(&self) -> bool {
        matches!(
            self,
            Error::Uefi(lumia_flashapp::Error::BadConnection(_))
                | Error::Emergency(qcom_edl::Error::BadConnection(_))
                | Error::Core(wpi_core::Error::Uefi(lumia_flashapp::Error::BadConnection(
                    _
                )))
        )
    }
}

/// The result of an operation.
pub type Result<T, E = Error> = std::result::Result<T, E>;
