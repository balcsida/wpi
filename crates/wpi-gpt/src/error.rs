/// Errors returned by this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The data does not hold the GPT header signature.
    #[error("bad GPT: the text \"EFI PART\" was not found")]
    SignatureNotFound,

    /// The partition table described by the header does not fit in the data.
    #[error("bad GPT: the sizes in the GPT header exceed the size of the data")]
    TableExceedsBuffer,

    /// More partitions than the table has entries for.
    #[error("the partition table has room for {max} partitions, not for {count}")]
    TooManyPartitions {
        /// Number of partitions that had to be written.
        count: usize,
        /// Number of entries in the table.
        max: u32,
    },

    /// The Secure Boot hack for Bootloader Spec A needs both SBL1 and SBL2.
    #[error("the GPT does not include an SBL1 and an SBL2 partition")]
    MissingSbl,

    /// A partition that the operation needs is not in the table.
    #[error("partition \"{0}\" is not in the GPT")]
    MissingPartition(String),

    /// A partition lies too far on the disk for restoring the backup partitions.
    #[error(
        "unsupported partition layout: the last sector of partition \"{0}\" exceeds the limit for restoring backup partitions"
    )]
    BackupLayoutUnsupported(String),

    /// A new partition has no size and does not exist yet.
    #[error(
        "unknown length for partition \"{0}\": the last sector is 0 and the partition does not exist on the device"
    )]
    UnknownLength(String),

    /// A partition was moved, but there is no image to write at the new place.
    #[error(
        "incorrect location for partition \"{0}\": its boundaries changed, but no image for it is provided, so it cannot be relocated"
    )]
    IncorrectLocation(String),

    /// A partition was resized, but there is no image to write at the new place.
    #[error(
        "incorrect length for partition \"{0}\": its boundaries changed, but no image for it is provided, so it cannot be relocated"
    )]
    IncorrectLength(String),

    /// The size in the partition list differs from the size of the image in the archive.
    #[error(
        "inconsistent length for partition \"{0}\": the image in the archive does not match the length in the partition list"
    )]
    InconsistentLength(String),

    /// A partition would be placed before the DPP partition.
    #[error("bad sector alignment for partition \"{0}\": it is located before DPP")]
    BeforeDpp(String),

    /// The image in the archive does not fit in the space of the partition.
    #[error("the image in the archive is too large for partition \"{0}\"")]
    ImageTooLarge(String),

    /// The partition XML could not be read.
    #[error("invalid partition XML: {0}")]
    Xml(String),

    /// An offset from the GPT header points outside the data.
    #[error(transparent)]
    Bytes(#[from] wpi_bytes::Error),
}

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;
