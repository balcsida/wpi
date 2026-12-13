//! What can go wrong in a conversation with the flashing application.

use std::io;

use wpi_transport::TransportError;

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The request could not be sent.
    #[error("cannot send to the phone: {0}")]
    Send(#[source] TransportError),

    /// The request was sent and nothing came back.
    #[error("no answer from the phone: {0}")]
    NoAnswer(#[source] TransportError),

    /// The phone answered `NOKU`: it does not know the command.
    #[error("the phone does not know this command")]
    NotSupported,

    /// The phone answered a parameter query with a message that is too short
    /// to hold a value. The original reads this as "no such value".
    #[error("the phone has no value for this parameter")]
    NoValue,

    /// The answer is cut off or does not have the expected form.
    #[error("the phone gave an answer that makes no sense: {0}")]
    BadAnswer(&'static str),

    /// The phone answered with a result code other than zero.
    #[error("the phone reported error {code:#06X}: {}", status_message(*.code))]
    Rejected {
        /// The result code. See [`status_message`].
        code: u16,
    },

    /// The phone answered a version 2 header message with four bytes, which
    /// means that it does not know that message.
    #[error("the phone does not support version 2 of the flash protocol")]
    FlashProtocolV2NotSupported,

    /// The phone offers neither of the two synchronous flash protocols.
    #[error("the phone supports neither version 1 nor version 2 of the synchronous flash protocol")]
    NoFlashProtocol,

    /// The image was written, but the request to restart could not be sent.
    #[error("the image was written, but the phone could not be told to restart: {0}")]
    ResetAfterFlash(#[source] TransportError),

    /// An argument cannot be put into a request.
    #[error("{0}")]
    InvalidArgument(&'static str),

    /// The partition table that the phone sent cannot be read.
    #[error(transparent)]
    Gpt(#[from] wpi_gpt::Error),

    /// The image to flash cannot be used.
    #[error(transparent)]
    Ffu(#[from] wpi_ffu::Error),

    /// Reading the image to flash failed.
    #[error("cannot read the image: {0}")]
    Io(#[from] io::Error),
}

/// What a result code of the phone means.
///
/// The codes come with the answers to flash messages and to a directory
/// listing. A code that is not in the list reads "Unknown error".
pub fn status_message(code: u16) -> &'static str {
    match code {
        0x0001 => "Couldn't allocate memory",
        0x0002 => "Flash read failed",
        0x0004 => "Flash write failed",
        0x0008 => "Unsupported protocol / Invalid options",
        0x0009 => "Locate protocol failed",
        0x000D => "Flash verify failed",
        0x000E => "Invalid sub block type",
        0x000F => "Invalid sub block count",
        0x0010 => "Invalid sub block length",
        0x0012 => "Authentication required",
        0x0013 => "Failed async message",
        0x1000 => "Invalid header type",
        0x1001 => "FFU header contain unknown extra data",
        0x1003 => "Hash mismatch",
        0x1004 => "Security header import missing / All FFU headers have not been imported",
        0x1005 => "Data not aligned correctly",
        0x1006 => "Couldn't find hash from security header for index",
        0x1007 => "Payload data does not contain all data",
        0x1008 => "Internal error",
        0x100B => "Too much payload data, all data has already been written",
        0x1100 => "Invalid signature",
        0x1101 | 0x1202 => "Invalid struct size",
        0x1102 | 0x1203 => "Unsupported algorithm",
        0x1103 | 0x1204 => "Invalid chunk size",
        0x1104 => "Invalid catalog size",
        0x1105 => "Invalid hash table size",
        0x1106 => "Security header validation failed",
        0x1301 => "Invalid update type",
        0x1302 => "Unsupported struct version",
        0x1303 => "Unsupported FFU version",
        0x1304 => "Invalid platform ID",
        0x1305 => "Invalid block size",
        0x1306 | 0x1307 => "Invalid write descriptor info",
        _ => "Unknown error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rejection_names_the_code_and_its_meaning() {
        assert_eq!(
            Error::Rejected { code: 0x1003 }.to_string(),
            "the phone reported error 0x1003: Hash mismatch"
        );
        assert_eq!(
            Error::Rejected { code: 0x0002 }.to_string(),
            "the phone reported error 0x0002: Flash read failed"
        );
        assert_eq!(status_message(0x7777), "Unknown error");
    }
}
