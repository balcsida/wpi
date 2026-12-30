//! What can go wrong between finding a phone and finishing an operation.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use crate::bus::BusError;
use crate::phone::Mode;

/// What a step that the caller supplies reports when it fails.
pub type HookError = Box<dyn std::error::Error + Send + Sync>;

/// Why an operation on a phone did not finish.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The bus failed.
    #[error(transparent)]
    Bus(#[from] BusError),

    /// No phone showed up in time.
    #[error("no phone appeared within {} s", .waited.as_secs())]
    NoPhone {
        /// How long was waited.
        waited: Duration,
    },

    /// More than one phone is plugged in and nothing says which one is meant.
    #[error("more than one phone is connected ({}); leave only one plugged in", .0.join(", "))]
    SeveralPhones(Vec<String>),

    /// The phone was told to leave its mode but stayed.
    #[error("the phone ({device}) did not leave its mode within {} s", .waited.as_secs())]
    StillThere {
        /// The device that stayed.
        device: String,
        /// How long was waited.
        waited: Duration,
    },

    /// The phone came back, but not in the mode that was asked for.
    #[error("the phone is in {found} mode, not in {wanted} mode")]
    WrongMode {
        /// The mode that was asked for.
        wanted: Mode,
        /// The mode the phone is in.
        found: Mode,
    },

    /// A device in Qualcomm emergency mode reports a name that tells nothing
    /// about what is listening.
    #[error("the phone is in Qualcomm emergency mode under the unknown name \"{0}\"")]
    UnknownEmergencyName(String),

    /// A UEFI application answered with a type number that is not one of the
    /// three known ones.
    #[error("the phone runs an unknown UEFI application (type {0})")]
    UnknownApplication(u8),

    /// There is no way from one mode to another.
    #[error("there is no way to switch the phone from {from} mode to {to} mode")]
    NoRoute {
        /// The mode the phone is in.
        from: Mode,
        /// The mode that was asked for.
        to: Mode,
    },

    /// A connection failed outside of a protocol.
    #[error("the connection to the phone failed: {0}")]
    Transport(#[from] wpi_transport::TransportError),

    /// The boot manager, the flash application or the phone info application
    /// reported a failure.
    #[error(transparent)]
    Uefi(#[from] lumia_flashapp::Error),

    /// The running phone (normal or label mode) reported a failure.
    #[error(transparent)]
    CareSuite(#[from] lumia_ncsd::Error),

    /// Simple IO reported a failure.
    #[error(transparent)]
    SimpleIo(#[from] ms_simpleio::Error),

    /// The flashing platform (UFP) reported a failure.
    #[error(transparent)]
    Ufp(#[from] ms_ufp::Error),

    /// The Qualcomm emergency protocols reported a failure.
    #[error(transparent)]
    Emergency(#[from] qcom_edl::Error),

    /// There is no way to switch the phone off from the mode it is in.
    #[error("there is no way to switch the phone off from {from} mode")]
    CannotSwitchOff {
        /// The mode the phone is in.
        from: Mode,
    },

    /// An operation needs a step that only its caller can do, and the caller
    /// did not supply it.
    #[error("{needed_for} needs {what}, which the caller did not supply")]
    NotSupplied {
        /// What is missing, with the place to supply it.
        what: &'static str,
        /// What it is needed for.
        needed_for: &'static str,
    },

    /// A step that the caller of an operation supplies failed.
    #[error("{0}")]
    Supplied(#[source] HookError),

    /// The phone refused a step of a mode switch. The message is the one
    /// the original shows for it.
    #[error("{message}: {source}")]
    SwitchRefused {
        /// What the original tells the user.
        message: &'static str,
        /// What the phone answered.
        #[source]
        source: Box<Error>,
    },

    /// A file that an operation needs could not be read.
    #[error("cannot read {}: {source}", .path.display())]
    File {
        /// The file.
        path: PathBuf,
        /// Why it could not be read.
        #[source]
        source: io::Error,
    },

    /// Label mode needs a Test Mode package for this phone, and there is
    /// none.
    #[error("label mode needs a Test Mode package (Secure WIM) for this phone")]
    NoTestModePackage,

    /// The boot loader of the phone has to be unlocked for mass storage
    /// mode, and it is not.
    #[error(
        "the boot loader of the phone is not unlocked; unlock it before switching to mass storage mode"
    )]
    NotUnlocked,

    /// A phone with the older boot loader (Spec A) was unlocked by this tool
    /// without an engineering SBL3, and only that SBL3 has mass storage
    /// mode. The original asks for mass storage mode anyway, and such a
    /// phone then stops answering until it is restarted by hand.
    #[error(
        "this phone has the older boot loader (Spec A) and was unlocked without an engineering SBL3, so it has no mass storage mode. Asked for it, the phone stops answering until it is restarted by hand. Unlock it again with an engineering SBL3 first"
    )]
    NoMassStorageMode,

    /// The partition table of the phone lacks a partition that an operation
    /// needs.
    #[error("the phone has no partition {0}")]
    MissingPartition(&'static str),

    /// Another phone is in mass storage mode, so that its disk could be
    /// taken for the disk of the phone that is meant.
    #[error(
        "another phone is in mass storage mode, and the disks of two phones cannot be told apart; unplug the other phone or restart it"
    )]
    OtherPhoneDisk,

    /// The disk of a phone in mass storage mode did not show up on this
    /// computer in time. The source says what the last look found.
    #[error("the disk of the phone did not show up within {} s: {source}", .waited.as_secs())]
    NoDisk {
        /// How long the disk was waited for.
        waited: Duration,
        /// What the last look at the disks of this computer found.
        #[source]
        source: Box<wpi_storage::Error>,
    },

    /// The disks of this computer could not be searched for the disk of the
    /// phone, or more than one disk of a phone was found.
    #[error(transparent)]
    Disk(Box<wpi_storage::Error>),
}
