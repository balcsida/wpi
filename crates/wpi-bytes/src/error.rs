use std::fmt;

/// Errors returned by the helpers in this crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A read or write of `len` bytes at `offset` does not fit in a buffer of `size` bytes.
    OutOfBounds {
        /// Offset of the access.
        offset: usize,
        /// Length of the access.
        len: usize,
        /// Size of the buffer.
        size: usize,
    },
    /// A hex string has an odd number of digits or holds a character that is not a hex digit.
    InvalidHex,
    /// A string is not a GUID in one of the accepted formats.
    InvalidGuid,
}

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::OutOfBounds { offset, len, size } => write!(
                f,
                "access of {len} bytes at offset {offset:#x} is outside the buffer of {size:#x} bytes"
            ),
            Error::InvalidHex => f.write_str("invalid hex string"),
            Error::InvalidGuid => f.write_str("invalid GUID string"),
        }
    }
}

impl std::error::Error for Error {}
