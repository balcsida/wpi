//! What can go wrong in a conversation with a phone in an emergency mode.

use std::io;

use wpi_bytes::hex::encode_upper;
use wpi_transport::TransportError;

use crate::frame::FrameError;
use crate::sahara::SaharaCommand;

/// Why an answer of the phone could not be used.
///
/// The original code reports every one of these as `BadConnectionException`
/// and writes the reason to its log file only.
#[derive(Debug, thiserror::Error)]
pub enum BadAnswer {
    /// Nothing arrived in time, or the read failed.
    #[error("nothing was received: {0}")]
    Receive(#[source] TransportError),
    /// The phone sent a transfer of zero bytes.
    #[error("the phone sent a transfer of zero bytes")]
    Empty,
    /// An answer of zero bytes was asked for, which cannot be read.
    #[error("an answer of zero bytes cannot be read")]
    NoRoom,
    /// The answer is not a frame with a correct checksum.
    #[error("the answer is not a valid frame: {0}")]
    Frame(#[from] FrameError),
    /// The answer does not start with the bytes that answer the command.
    #[error(
        "the answer starts with {}, expected {}",
        encode_upper(.received, " "),
        encode_upper(.expected, " ")
    )]
    Unexpected {
        /// How the answer has to start.
        expected: Vec<u8>,
        /// The first bytes of the answer, at most 16.
        received: Vec<u8>,
    },
    /// The phone sent another Sahara packet than the state of the
    /// conversation allows.
    #[error("the phone sent Sahara packet {received:#04x}, expected {expected:?}")]
    UnexpectedCommand {
        /// The packet that had to come.
        expected: SaharaCommand,
        /// The command number of the packet that came.
        received: u32,
    },
}

/// Errors of this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A transfer towards the phone failed, a time limit could not be set, or
    /// the input could not be thrown away after a bad answer. The original
    /// code lets the exception of its USB library pass here.
    #[error("the connection to the phone failed: {0}")]
    Transport(#[source] TransportError),

    /// The phone gave no answer, or one that cannot be used. This is the
    /// `BadConnectionException` of the original code.
    #[error("no usable answer from the phone: {0}")]
    BadConnection(#[source] BadAnswer),

    /// There is nothing to send: a command or a block of zero bytes.
    #[error("a transfer of zero bytes cannot be sent")]
    EmptyCommand,

    /// The answer came, but it is shorter than the fields that are read from
    /// it. The original code crashes on these.
    #[error("the answer of the phone has {received} bytes, {needed} are needed")]
    ShortAnswer {
        /// Number of bytes that the answer has to have.
        needed: usize,
        /// Number of bytes that it has.
        received: usize,
    },

    /// The phone names a length that no buffer can have.
    #[error("the phone names a length of {0:#x} bytes, which is too large")]
    TooLarge(u32),

    /// There is not enough memory for a buffer of the size the phone named.
    #[error("could not allocate a buffer of {0:#x} bytes")]
    OutOfMemory(usize),

    /// The phone answered the question for its root key hashes with less
    /// than one hash.
    #[error("the phone reported no root key hash")]
    NoRootKeyHash,

    /// The data to send is empty. The original code throws
    /// `ArgumentException("Wrong offset")`.
    #[error("there is no data to send")]
    NoData,

    /// The programmer answered the hello with "Failed to authenticate
    /// Digital Signature.".
    #[error("the programmer failed to authenticate the digital signature")]
    SignatureRejected,

    /// The programmer did not complete the handshake.
    #[error("no handshake with the programmer after {attempts} hello packets: {last}")]
    HandshakeFailed {
        /// Number of hello packets that were sent.
        attempts: u32,
        /// Why the last attempt failed.
        #[source]
        last: Box<Error>,
    },

    /// The data does not start with the text "Emergency Payload", or it is
    /// shorter than its header.
    #[error("this is not an emergency payload")]
    NotAnEdPayload,

    /// The payload holds raw data while the programmer does not expect it, or
    /// a command while the programmer expects raw data.
    #[error(
        "the payload continues with {command} while raw mode is {}",
        if *.raw_mode { "on" } else { "off" }
    )]
    RawModeMismatch {
        /// Name of the message in the payload.
        command: String,
        /// Whether the programmer expects raw data.
        raw_mode: bool,
    },

    /// The programmer answered a message of the payload without "ACK".
    #[error("the programmer did not acknowledge {command}: {response}")]
    NotAcknowledged {
        /// Name of the message in the payload.
        command: String,
        /// The answer of the programmer.
        response: String,
    },

    /// Reading a programmer, a payload or a stream of data failed.
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl Error {
    /// Whether the original code would have thrown `BadConnectionException`:
    /// the phone gave no answer or a wrong one. Some callers of the original
    /// treat exactly this case in a special way, for example to tell the
    /// download mode of an old phone from that of a new one.
    pub fn is_bad_connection(&self) -> bool {
        matches!(self, Self::BadConnection(_))
    }
}

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;
