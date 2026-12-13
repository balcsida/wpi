/// Errors returned by this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The image starts with the ELF magic, but its class byte is neither 1
    /// (32-bit) nor 2 (64-bit). The C# code reports this as "Invalid programmer".
    #[error(
        "invalid programmer: the type of ELF image could not be determined (class byte {0:#04x})"
    )]
    UnknownElfClass(u8),

    /// The bytes that a patch or the code generator looks for are not in the
    /// image. The C# code throws `BadImageFormatException` here.
    #[error("bad image format: {0} was not found")]
    PatternNotFound(&'static str),

    /// A size or an offset is beyond what the original 32-bit code can handle.
    #[error("{what} is {value:#x}, the limit is {limit:#x}")]
    TooLarge {
        /// What is too large.
        what: &'static str,
        /// The value that was found.
        value: u64,
        /// The largest value that is accepted.
        limit: u64,
    },

    /// The memory for an image of the size named in its header could not be allocated.
    #[error("could not allocate {size:#x} bytes for the image")]
    OutOfMemory {
        /// Number of bytes that were needed.
        size: usize,
    },

    /// An offset from a header or a pattern match points outside the data.
    #[error(transparent)]
    Bytes(#[from] wpi_bytes::Error),

    /// Reading a raw image failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;
