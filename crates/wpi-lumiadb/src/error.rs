//! The error type of this crate.

use std::io;
use std::path::PathBuf;

/// What can go wrong while looking up or downloading files on LumiaDB.
///
/// Where the original has a message and a sub-message for a case, the text
/// here is the two joined as the original shows them.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The server could not be reached, or the connection broke or timed
    /// out before an answer came.
    #[error("LumiaDB could not be reached: {message}")]
    Unreachable {
        /// The address that was asked for.
        url: String,
        /// What went wrong.
        message: String,
    },

    /// The server does not have the file (it answered 401, 403 or 404).
    #[error("the server has no such file: {url}")]
    NotFound {
        /// The address that was asked for.
        url: String,
    },

    /// The server answered with a status that is not success.
    #[error("the server answered with status {status} for {url}")]
    Status {
        /// The address that was asked for.
        url: String,
        /// The HTTP status code.
        status: u16,
    },

    /// The server does not send parts of a file.
    #[error(
        "This file cannot be downloaded in part. The server does not send parts of a file. Download the complete file instead."
    )]
    RangesNotSupported,

    /// The server answered a range request with something else than exactly
    /// the range that was asked for.
    #[error("The server did not send the range that was asked for (status {status}).")]
    WrongRange {
        /// The HTTP status code of the answer.
        status: u16,
    },

    /// The connection ended before the range or the file was complete.
    #[error("The connection was closed before the range was complete.")]
    CutOff,

    /// Without MainOS and Data, an FFU image still has far more than the
    /// images that were looked at, so it is probably laid out differently.
    #[error(
        "This FFU-image cannot be downloaded in part. Without the ROM there are still {megabytes} MB left, which is more than expected. Download the complete FFU-image instead."
    )]
    PartialTooLarge {
        /// What is left without the ROM, in MiB.
        megabytes: u64,
    },

    /// What arrived does not match the checksums in the FFU image.
    #[error(
        "The download is damaged. What arrived of \"{file}\" does not match the checksums in the FFU-image. Try again."
    )]
    Damaged {
        /// The name of the file.
        file: String,
    },

    /// The catalog is not the JSON document that was expected.
    #[error("the LumiaDB catalog cannot be read: {0}")]
    Catalog(String),

    /// A file name that comes from the catalog, an address or an archive
    /// would land outside the folder it is meant for.
    #[error("refusing the file name {0:?}: it would land outside the download folder")]
    UnsafeName(String),

    /// An emergency archive could not be read.
    #[error("the archive cannot be read: {0}")]
    Zip(#[from] zip::result::ZipError),

    /// An FFU image could not be read.
    #[error(transparent)]
    Ffu(#[from] wpi_ffu::Error),

    /// The repository or the settings could not be read or written.
    #[error(transparent)]
    Repo(#[from] wpi_repo::Error),

    /// A file or folder could not be read or written.
    #[error("{}: {source}", path.display())]
    Io {
        /// The file or folder.
        path: PathBuf,
        /// What the operating system said.
        #[source]
        source: io::Error,
    },

    /// The download was stopped on request. What arrived is kept, and the
    /// next attempt goes on from there.
    #[error("the download was stopped")]
    Cancelled,
}

impl Error {
    pub(crate) fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Error::Io {
            path: path.into(),
            source,
        }
    }

    /// Whether the server said that it does not have the file.
    pub fn is_not_found(&self) -> bool {
        matches!(self, Error::NotFound { .. })
    }

    /// Takes an error of this crate back out of an [`io::Error`] that
    /// carried it through a [`std::io::Read`] implementation.
    pub(crate) fn from_io(error: io::Error) -> Self {
        if error.get_ref().is_some_and(|inner| inner.is::<Error>()) {
            match error.into_inner().map(|inner| inner.downcast::<Error>()) {
                Some(Ok(inner)) => *inner,
                _ => Error::CutOff,
            }
        } else {
            Error::Unreachable {
                url: String::new(),
                message: error.to_string(),
            }
        }
    }
}

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;
