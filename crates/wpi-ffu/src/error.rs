use std::fmt;
use std::io;

/// Marker carried inside an [`io::Error`] when a read touches a part of a
/// partial FFU image that was not downloaded.
#[derive(Debug)]
pub(crate) struct NotComplete;

impl fmt::Display for NotComplete {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("this FFU image was only downloaded in part")
    }
}

impl std::error::Error for NotComplete {}

/// Errors returned by this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Reading or writing failed.
    #[error(transparent)]
    Io(io::Error),

    /// The file does not start with an FFU security header.
    #[error("not an FFU image: the \"SignedImage\" signature is missing")]
    NotAnFfu,

    /// A header of the image is damaged or not supported.
    #[error("bad FFU image: {0}")]
    BadHeader(&'static str),

    /// The headers describe an image of another size than the file has.
    #[error("bad FFU image: expected size {expected}, actual size {actual}")]
    SizeMismatch {
        /// Size that follows from the headers.
        expected: u64,
        /// Size of the file.
        actual: u64,
    },

    /// The image was only downloaded in part and the requested data is not in it.
    #[error(
        "this FFU image was only downloaded in part: it holds what unlocking and Mass Storage mode need, but not the complete ROM"
    )]
    PartialImage,

    /// The container of a partial image is damaged.
    #[error("damaged partial FFU: {0}")]
    DamagedPartial(&'static str),

    /// The partial image was written by a newer version of the tool.
    #[error("this partial FFU was made by a newer version")]
    NewerPartial,

    /// The image has no partition with this name.
    #[error("partition \"{0}\" is not in the FFU image")]
    PartitionNotFound(String),

    /// The requested data is too large to hold in memory.
    #[error("{0} sectors are too many to read into memory")]
    TooLarge(u64),

    /// The firmware version text in the PLAT partition has no end.
    #[error("the firmware version in the PLAT partition is not terminated")]
    FirmwareVersionUnterminated,

    /// The hash table of the image does not use SHA-256.
    #[error("unsupported FFU image: the hash table is not SHA-256")]
    UnsupportedHash,

    /// Data to verify has to start and end on a chunk boundary after the security header.
    #[error("the data to verify is not on a chunk boundary")]
    NotOnChunkBoundary,

    /// The EFIESP partition could not be read as a FAT volume.
    #[error("cannot read the EFIESP partition: {0}")]
    Fat(io::Error),

    /// A PE file is damaged or lacks the requested resource.
    #[error("bad PE file: {0}")]
    Pe(&'static str),

    /// A compressed partition image is damaged or not supported.
    #[error("bad compressed partition: {0}")]
    CompressedPartition(&'static str),

    /// The partition table inside the image is damaged.
    #[error(transparent)]
    Gpt(#[from] wpi_gpt::Error),

    /// An offset from a header points outside the data.
    #[error(transparent)]
    Bytes(#[from] wpi_bytes::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        if error
            .get_ref()
            .is_some_and(|inner| inner.is::<NotComplete>())
        {
            Error::PartialImage
        } else {
            Error::Io(error)
        }
    }
}

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;
