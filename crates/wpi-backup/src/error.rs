//! The error type of this crate.

use std::io;
use std::path::PathBuf;

/// Why a backup did not come about.
///
/// The original shows "Failed to create backup!" ([`crate::FAILURE_MESSAGE`])
/// for all of these and writes the reason to its log.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The partition table of the phone has no partition of this name, which
    /// the backup asked for. Nothing was written.
    #[error("the partition table has no partition named \"{0}\"")]
    PartitionNotFound(String),

    /// A backup to image files was asked for without any file.
    #[error("no partition was chosen for the backup")]
    NothingChosen,

    /// Two partitions were to be written to the same file, so that the
    /// second would replace the first.
    #[error("\"{}\" is given for more than one partition", .0.display())]
    SameDestination(PathBuf),

    /// The disk could not be read, or its partition table is not usable.
    #[error(transparent)]
    Storage(#[from] wpi_storage::Error),

    /// A partition could not be copied.
    #[error("the backup of partition {partition} failed: {source}")]
    Partition {
        /// The partition that was being read.
        partition: String,
        /// What went wrong.
        #[source]
        source: wpi_storage::Error,
    },

    /// A file of the backup could not be created, written or put in place.
    #[error("cannot write \"{}\": {source}", path.display())]
    File {
        /// The file.
        path: PathBuf,
        /// What the operating system said.
        #[source]
        source: io::Error,
    },

    /// The ZIP archive could not be written.
    #[error("cannot write the archive \"{}\": {message}", path.display())]
    Archive {
        /// The archive.
        path: PathBuf,
        /// What went wrong.
        message: String,
    },

    /// The caller stopped the backup. The file that was being written was
    /// removed.
    #[error("the backup was cancelled")]
    Cancelled,

    /// The phone could not be brought into Mass Storage mode, or its disk
    /// did not show up.
    #[error(transparent)]
    Phone(#[from] wpi_core::Error),
}

/// The result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub(crate) fn file(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Error::File {
            path: path.into(),
            source,
        }
    }
}
