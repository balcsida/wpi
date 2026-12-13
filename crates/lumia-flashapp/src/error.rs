//! What can go wrong in a conversation with a UEFI application.

use std::fmt;
use std::io;

use wpi_transport::TransportError;

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The phone did not answer, or the connection broke.
    #[error("no answer from the phone: {0}")]
    BadConnection(#[source] TransportError),

    /// The answer of the phone is too short or makes no sense.
    #[error("the phone gave an answer that makes no sense")]
    BadAnswer,

    /// The phone answered that it does not know the command.
    #[error("the phone does not know this command")]
    NotSupported,

    /// The phone knows the command and answered it with an error code.
    #[error("the phone refused {command} with error 0x{code:04X}")]
    Refused {
        /// What was asked of the phone.
        command: &'static str,
        /// The code from the answer.
        code: u16,
    },

    /// The phone reported that a flash operation failed.
    #[error("flash failed: {0}")]
    Flash(FlashError),

    /// The phone only takes this operation with an unlocked boot loader.
    #[error("the boot loader of the phone is not unlocked")]
    BootloaderLocked,

    /// The phone reports that it lacks what the operation needs.
    #[error("the phone does not support {0}")]
    Unsupported(&'static str),

    /// A flash needs the whole image, and this one was only downloaded in part.
    #[error("this FFU image was only downloaded in part and cannot be flashed")]
    PartialFfu,

    /// The partition table has no partition with this name.
    #[error("partition \"{0}\" is not in the partition table")]
    PartitionNotFound(String),

    /// The image is larger than the partition it has to go to.
    #[error("the image is too large for partition \"{0}\"")]
    ImageTooLarge(String),

    /// The caller asked for something that cannot be put in a request.
    #[error("{0}")]
    InvalidArgument(&'static str),

    /// The partition table is damaged.
    #[error(transparent)]
    Gpt(#[from] wpi_gpt::Error),

    /// The image to flash is damaged or cannot be read.
    #[error(transparent)]
    Ffu(#[from] wpi_ffu::Error),

    /// The data to send could not be read.
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl From<wpi_bytes::Error> for Error {
    /// Every read through `wpi-bytes` in this crate is a read of an answer
    /// of the phone, so an offset outside the data means a short answer.
    fn from(_: wpi_bytes::Error) -> Self {
        Self::BadAnswer
    }
}

/// An error code of the flash application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashError {
    /// The code from the answer of the phone.
    pub code: u32,
}

impl FlashError {
    /// What the code means, as far as it is known.
    pub fn description(&self) -> &'static str {
        match self.code {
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
            0x1101 => "Invalid struct size",
            0x1102 => "Unsupported algorithm",
            0x1103 => "Invalid chunk size",
            0x1104 => "Invalid catalog size",
            0x1105 => "Invalid hash table size",
            0x1106 => "Security header validation failed",
            0x1202 => "Invalid struct size",
            0x1203 => "Unsupported algorithm",
            0x1204 => "Invalid chunk size",
            0x1301 => "Invalid update type",
            0x1302 => "Unsupported struct version",
            0x1303 => "Unsupported FFU version",
            0x1304 => "Invalid platform ID",
            0x1305 => "Invalid block size",
            0x1306 | 0x1307 => "Invalid write descriptor info",
            _ => "Unknown error",
        }
    }
}

impl fmt::Display for FlashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Error 0x{:04X}: {}", self.code, self.description())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flash_errors_read_like_the_original() {
        assert_eq!(
            FlashError { code: 0x0008 }.to_string(),
            "Error 0x0008: Unsupported protocol / Invalid options"
        );
        assert_eq!(
            FlashError { code: 0x1307 }.to_string(),
            "Error 0x1307: Invalid write descriptor info"
        );
        assert_eq!(
            FlashError { code: 0x0800_0000 }.to_string(),
            "Error 0x8000000: Unknown error"
        );
        assert_eq!(
            Error::Flash(FlashError { code: 0x1003 }).to_string(),
            "flash failed: Error 0x1003: Hash mismatch"
        );
    }

    #[test]
    fn a_read_outside_an_answer_is_a_bad_answer() {
        let error: Error = wpi_bytes::be::read_u16(&[0; 7], 6).unwrap_err().into();
        assert!(matches!(error, Error::BadAnswer));
        assert_eq!(
            Error::Refused {
                command: "the mode switch",
                code: 5
            }
            .to_string(),
            "the phone refused the mode switch with error 0x0005"
        );
    }
}
