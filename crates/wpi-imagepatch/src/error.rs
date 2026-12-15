use std::io;
use std::path::PathBuf;

/// Errors returned by this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A step of the original failed with a `WPinternalsException`: a patch
    /// definition matched none of its versions where the original stops.
    /// The two texts are the ones of the original.
    #[error("{message}: {sub_message}")]
    Failed {
        /// The short message.
        message: &'static str,
        /// The explanation.
        sub_message: &'static str,
    },

    /// The patch engine failed: a file could not be read or written, or a
    /// definition does not exist.
    #[error(transparent)]
    Patch(#[from] wpi_patch::Error),

    /// The disk or a partition of the phone could not be read or written.
    #[error(transparent)]
    Storage(#[from] wpi_storage::Error),

    /// A partition table could not be read or rebuilt.
    #[error(transparent)]
    Gpt(#[from] wpi_gpt::Error),

    /// An FFU image could not be read.
    #[error(transparent)]
    Ffu(#[from] wpi_ffu::Error),

    /// The UEFI partition could not be read.
    #[error(transparent)]
    Uefi(#[from] wpi_uefi::Error),

    /// The BCD store could not be read or changed.
    #[error("the BCD store {path} could not be edited: {source}")]
    Bcd {
        /// Path of the store in its volume.
        path: &'static str,
        /// What went wrong.
        #[source]
        source: wpi_reghive::Error,
    },

    /// A FAT file system could not be read or written.
    #[error("{what} in the FAT file system failed: {source}")]
    Fat {
        /// What was done.
        what: String,
        /// What went wrong.
        #[source]
        source: io::Error,
    },

    /// A file of the host could not be read or written.
    #[error("{}: {source}", path.display())]
    File {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        #[source]
        source: io::Error,
    },

    /// A partition that the operation needs is not in the partition table.
    #[error("the partition table has no partition {0}")]
    PartitionNotFound(&'static str),

    /// `BACKUP_EFIESP` and `EFIESP` are not the two halves of the space of
    /// EFIESP, as an unlock of the older way leaves them between its two
    /// flashes. The text has the sectors of both.
    #[error("BACKUP_EFIESP and EFIESP are not the two halves of the space of EFIESP: {0}")]
    EfiespSplit(String),

    /// A part of the unlock would be written outside the space of EFIESP,
    /// over what follows it on the disk. Nothing was written.
    #[error(
        "a part of the unlock ({sectors} sectors from sector 0x{start:08X}) does not lie in the space of EFIESP (sectors 0x{first:08X} to 0x{last:08X})"
    )]
    OutsideEfiesp {
        /// The first sector of the part.
        start: u32,
        /// Its length in sectors.
        sectors: u64,
        /// The first sector of the space of EFIESP.
        first: u32,
        /// Its last sector.
        last: u32,
    },

    /// The EFIESP partition of the FFU image is too short for its boot sector.
    #[error("the EFIESP partition of the profile FFU image has only {0} bytes")]
    EfiespTooShort(usize),

    /// The chunk size of the FFU image is smaller than a sector, so the
    /// original divides by zero.
    #[error("the chunk size {0} of the FFU image is smaller than a sector")]
    ChunkSizeTooSmall(u64),

    /// The UEFI partition holds no boot manager or flash application.
    #[error("the UEFI partition holds no file named like BootMgrApp or FlashApp")]
    NoBootManager,

    /// The data does not fit where the original copies it.
    #[error("{0}")]
    DoesNotFit(String),

    /// The MainOS volume of the phone is encrypted with BitLocker, so no
    /// file on it or on EFIESP can be changed.
    #[error(
        "the storage of the phone is encrypted with BitLocker; turn off \"Device encryption\" on the phone first"
    )]
    BitLocker,

    /// A tool of Windows that changes the owner or the access rights of a
    /// file failed.
    #[error("{tool} failed for {}: {message}", path.display())]
    Ownership {
        /// The tool and its main option, like `takeown /f`.
        tool: String,
        /// The file.
        path: PathBuf,
        /// What the tool reported.
        message: String,
    },
}

impl Error {
    pub(crate) fn fat(what: impl Into<String>, source: io::Error) -> Self {
        Error::Fat {
            what: what.into(),
            source,
        }
    }

    pub(crate) fn file(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Error::File {
            path: path.into(),
            source,
        }
    }
}

/// The result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;
