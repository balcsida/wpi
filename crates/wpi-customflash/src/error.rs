use thiserror::Error;

/// What can go wrong while the data of a custom flash is put together.
///
/// The C# code throws for most of these, some of them by accident (an index
/// out of range, a null reference, an array that is too short). Each variant
/// names the C# exception it stands for where there is one.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum Error {
    /// A part does not start at a chunk boundary of the disk.
    /// `ArgumentException("Invalid StartSector alignment")` in the C#.
    #[error("part {index}: invalid StartSector alignment")]
    StartSectorAlignment {
        /// Position of the part in the list.
        index: usize,
    },
    /// The data of a part is not a whole number of chunks.
    /// `ArgumentException("Invalid Data length")` in the C#.
    #[error("part {index}: invalid data length")]
    DataLength {
        /// Position of the part in the list.
        index: usize,
    },
    /// The reference FFU is not a full flash image (the update type in its
    /// store header is not 0).
    #[error("only full flash images are supported (update type {0})")]
    NotFullFlash(u32),
    /// A full flash was asked for with an image that was only downloaded in part.
    #[error("the reference FFU is only partly downloaded and cannot be sent as a full flash")]
    PartialFfu,
    /// The phone does not report the synchronous V2 FFU protocol.
    #[error("the phone reports that it does not support the Protocol Sync V2")]
    ProtocolSyncV2NotSupported,
    /// The flash application speaks a protocol older than 2.
    #[error("the flash app communication protocol is lower than 2 (reported: {0})")]
    FlashProtocolTooOld(u8),
    /// UEFI Secure Boot is enabled; the newer method cannot work then.
    #[error("UEFI Secure Boot must be disabled for the newer flash method")]
    UefiSecureBootEnabled,
    /// The partition table has no partition of this name, where the C# code
    /// would dereference null.
    #[error("the partition table has no partition {0}")]
    MissingPartition(&'static str),
    /// The UEFI partition has no file whose name contains `BootMgrApp`.
    /// `InvalidOperationException` from `First` in the C#.
    #[error("the UEFI partition has no BootMgrApp")]
    NoBootManager,
    /// The UEFI partition could not be read.
    #[error("the UEFI partition cannot be read: {0}")]
    Uefi(String),
    /// A buffer is shorter than the C# code assumes, or an offset that it
    /// computes points outside a buffer. The C# throws an
    /// `ArgumentException` or `IndexOutOfRangeException` there.
    #[error(
        "{what}: access of {len:#x} bytes at {offset:#x} is outside a buffer of {size:#x} bytes"
    )]
    OutOfRange {
        /// Which access.
        what: &'static str,
        /// Offset of the access.
        offset: u64,
        /// Length of the access.
        len: u64,
        /// Size of the buffer.
        size: u64,
    },
    /// The memory model refuses an allocation size.
    /// `NotSupportedException` in the C#.
    #[error("{0}")]
    AllocationNotSupported(&'static str),
    /// The memory model would grow past what a .NET array can hold.
    /// `OutOfMemoryException` or `OverflowException` in the C#.
    #[error("the memory model cannot grow to {0:#x} bytes")]
    MemoryModelTooLarge(u64),
    /// The free-range bookkeeping of `FreePool` indexes past its list. The
    /// C# throws `ArgumentOutOfRangeException`; the list has been changed up
    /// to that point, as in the C#.
    #[error("FreePool indexes the free ranges at {index}, there are {count}")]
    FreeRangeIndex {
        /// Index the C# code uses.
        index: i64,
        /// Number of free ranges at that moment.
        count: usize,
    },
    /// The write buffer size reported by the phone makes the C# code loop
    /// forever or send payloads that cannot hold a chunk.
    #[error(
        "the write buffer size {write_buffer_size:#x} cannot carry chunks of {chunk_size:#x} bytes"
    )]
    WriteBufferTooSmall {
        /// The write buffer size the phone reported.
        write_buffer_size: u32,
        /// The chunk size.
        chunk_size: u32,
    },
    /// A flashing phase has room for no payload at all, so the C# code
    /// would start the same phase again forever.
    #[error("the headers of the reference FFU have no room for payload {0}")]
    NoRoomForPayload(u32),
    /// A payload refers to a part that is not in the list.
    #[error("a payload refers to part {0}, which does not exist")]
    NoSuchPart(u32),
    /// A method was called on a flash attempt in the wrong order.
    #[error("{0}")]
    Sequence(&'static str),
}

impl Error {
    pub(crate) fn range(what: &'static str, offset: u64, len: u64, size: usize) -> Self {
        Error::OutOfRange {
            what,
            offset,
            len,
            size: size as u64,
        }
    }
}

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;
