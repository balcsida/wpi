//! The protocols of a Lumia in the Qualcomm emergency modes.
//!
//! Ported from `QualcommSerial.cs`, `QualcommSahara.cs`,
//! `QualcommSaharaCommand.cs`, `QualcommSaharaMode.cs`, `QualcommFirehose.cs`,
//! `QualcommDownload.cs` and `QualcommFlasher.cs` of WPinternals,
//! Copyright (c) 2018, Rene Lergner - @Heathcliff74xda, MIT licensed.
//!
//! - [`QualcommSerial`] is the connection: it sends commands and reads
//!   answers, in frames ([`frame`]) or as they are.
//! - [`Sahara`] is spoken by the boot ROM of newer phones in emergency
//!   download mode. It loads a programmer into memory and starts it.
//! - [`Firehose`] is spoken by that programmer.
//! - [`Download`] is spoken by the boot ROM of older phones in emergency
//!   download mode. It loads a flash loader into memory and starts it.
//! - [`Flasher`] is spoken by that flash loader.
//!
//! All of them work on a [`wpi_transport::Transport`]. Finding the phone,
//! and waiting for it to come back in another mode after a programmer or a
//! loader was started, is up to the caller. The programmer or loader that
//! fits a phone is picked with the crate `wpi-qcom-image`.
//!
//! The port puts the same bytes on the wire as the original, with the same
//! sizes of reads and the same time limits; its habits that show on the wire
//! are kept and described where they are. Where the original returns `false`
//! or `null`, or crashes on an answer that is too short, the functions here
//! return an [`Error`]. Nothing panics on what a phone sends.

mod download;
mod error;
mod firehose;
mod flasher;
pub mod frame;
mod sahara;
mod serial;

pub use download::{Download, LOADER_ADDRESS};
pub use error::{BadAnswer, Error, Result};
pub use firehose::{
    ED_PAYLOAD_STARTUP_DELAY, EdPayloadInfo, Firehose, RESET_COMMAND, test_mode_hello,
};
pub use flasher::{Flasher, sector_count};
pub use frame::{FrameError, decode_frame, encode_frame};
pub use sahara::{ChipInfo, EndOfImage, Sahara, SaharaCommand, SaharaHello, SaharaMode};
pub use serial::{DEFAULT_RESPONSE_SIZE, QualcommSerial, SERIAL_PORT_TIMEOUT};
