use std::io;
use std::path::PathBuf;

/// Errors returned by this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Reading from or writing to the disk failed.
    #[error("cannot {operation} {sector_count} sectors at sector {first_sector:#x}: {source}")]
    Io {
        /// What was tried: `read`, `write` or `flush`.
        operation: &'static str,
        /// First sector of the transfer.
        first_sector: u64,
        /// Number of sectors of the transfer.
        sector_count: u64,
        /// The error of the operating system.
        #[source]
        source: io::Error,
    },

    /// A file on the host (an image, a backup) could not be read or written.
    #[error("cannot access \"{}\": {source}", path.display())]
    File {
        /// The file that was accessed.
        path: PathBuf,
        /// The error of the operating system.
        #[source]
        source: io::Error,
    },

    /// The writer that receives a dump failed.
    #[error("cannot write the sectors that were read: {0}")]
    Output(#[source] io::Error),

    /// The reader that supplies the data for the disk failed or ended early.
    #[error("cannot read the data that should be written: {0}")]
    Input(#[source] io::Error),

    /// A transfer does not consist of whole sectors.
    #[error("{len:#x} bytes are not a whole number of 512-byte sectors")]
    NotWholeSectors {
        /// Length of the data in bytes.
        len: u64,
    },

    /// A sector range lies outside the disk or the partition.
    #[error(
        "sectors {first_sector:#x}..{end:#x} are outside the {what} of {size:#x} sectors",
        end = first_sector.saturating_add(*sector_count)
    )]
    OutOfRange {
        /// What was addressed: `disk` or `partition`.
        what: &'static str,
        /// First sector of the range.
        first_sector: u64,
        /// Number of sectors in the range.
        sector_count: u64,
        /// Number of sectors that exist.
        size: u64,
    },

    /// The disk ended before the requested sectors were read.
    #[error("the disk ended while reading {sector_count} sectors at sector {first_sector:#x}")]
    EndOfDisk {
        /// First sector of the transfer.
        first_sector: u64,
        /// Number of sectors of the transfer.
        sector_count: u64,
    },

    /// A write was tried on a disk that was opened for reading only.
    #[error("the disk is opened for reading only")]
    ReadOnly,

    /// The partition table could not be read or does not allow the operation.
    #[error(transparent)]
    Gpt(#[from] wpi_gpt::Error),

    /// The partition table has no partition of this name.
    #[error("the partition table has no partition named \"{0}\"")]
    PartitionNotFound(String),

    /// An image is larger than the partition it should be written to. Nothing was written.
    #[error(
        "the image of {image_bytes:#x} bytes does not fit in partition \"{partition}\" of {partition_bytes:#x} bytes"
    )]
    ImageTooLarge {
        /// Name of the partition.
        partition: String,
        /// Size of the image in bytes.
        image_bytes: u64,
        /// Size of the partition in bytes.
        partition_bytes: u64,
    },

    /// An entry of the partition table ends before it starts.
    #[error(
        "partition \"{name}\" has a last sector {last_sector:#x} before its first sector {first_sector:#x}"
    )]
    BadPartitionEntry {
        /// Name of the partition.
        name: String,
        /// First sector from the table.
        first_sector: u64,
        /// Last sector from the table.
        last_sector: u64,
    },

    /// A partition table that should be written has a wrong checksum of its
    /// header or of its entries. Nothing was written.
    #[error("the checksums of the partition table are wrong; rebuild it before writing it")]
    GptChecksum,

    /// The sectors of a partition table that should be written do not start
    /// at sector 0 or at sector 1 of a disk.
    #[error(
        "the partition table has its header at offset {header_offset:#x} of the data, not at the place of sector 1"
    )]
    MisplacedGpt {
        /// Offset of the GPT header in the data.
        header_offset: usize,
    },

    /// A device could not be opened because the operating system refused it.
    #[error("access to \"{}\" was denied; {hint}", path.display())]
    AccessDenied {
        /// The device.
        path: PathBuf,
        /// What the user can do about it on this operating system.
        hint: &'static str,
    },

    /// The disks of the machine could not be listed.
    #[error("cannot list the disks of this machine: {0}")]
    Enumeration(#[source] io::Error),

    /// No disk with the partition table of a Windows Phone was found.
    #[error("{}", no_phone_disk_message(*.candidates, .denied))]
    NoPhoneDisk {
        /// Number of disks that were looked at.
        candidates: usize,
        /// Disks that could not be looked at because access was denied.
        denied: Vec<PathBuf>,
    },

    /// More than one disk has the partition table of a Windows Phone. The
    /// caller has to choose one.
    #[error("more than one disk looks like a phone: {}", join_paths(.0))]
    AmbiguousPhoneDisks(Vec<PathBuf>),

    /// The disk at a path is not the disk that was checked before.
    #[error(
        "the disk at \"{}\" changed since it was checked; it may be another disk now",
        .0.display()
    )]
    DiskChanged(PathBuf),

    /// Volumes of the disk are mounted by the operating system. Writing below
    /// a mounted file system corrupts it.
    #[error(
        "volumes of \"{}\" are mounted ({}); unmount them before writing to the disk",
        path.display(),
        mounts.join(", ")
    )]
    VolumesMounted {
        /// The disk.
        path: PathBuf,
        /// The devices or mount points that are in use.
        mounts: Vec<String>,
    },

    /// The volumes of the disk could not be unmounted before writing. Nothing
    /// was written.
    #[error(
        "the volumes of \"{}\" could not be unmounted ({reason}); run `{command}` by hand and try again",
        path.display()
    )]
    UnmountFailed {
        /// The disk.
        path: PathBuf,
        /// The command that unmounts them, for the user to run.
        command: String,
        /// What went wrong.
        reason: String,
    },

    /// The operating system holds the disk (`EBUSY`): most often its volumes
    /// are mounted. On Windows: another program uses a volume of the disk.
    #[error("\"{}\" is in use by the operating system; {hint}", path.display())]
    Busy {
        /// The device.
        path: PathBuf,
        /// What the user can do about it on this operating system.
        hint: String,
    },

    /// This program may not open the raw disks of the machine, so it could
    /// not reach the phone in mass storage mode.
    #[error("this program cannot open raw disks ({reason}); {hint}")]
    NoRawDiskAccess {
        /// What was found.
        reason: String,
        /// What the user can do about it on this operating system.
        hint: &'static str,
    },

    /// Reading from or writing to an NTFS volume failed.
    #[error("cannot {operation} the volume at offset {position:#x}: {source}")]
    VolumeIo {
        /// What was tried: `read`, `write` or `flush`.
        operation: &'static str,
        /// Position on the volume in bytes.
        position: u64,
        /// The error of the stream below the volume.
        #[source]
        source: io::Error,
    },

    /// The volume is encrypted with BitLocker ("Device encryption" of the
    /// phone). No file on it can be read or changed.
    #[error("the volume is encrypted with BitLocker")]
    BitLocker,

    /// The volume does not hold an NTFS file system.
    #[error("the volume does not hold an NTFS file system: {0}")]
    NotNtfs(String),

    /// The NTFS structures on the volume could not be read.
    #[error("cannot read the NTFS file system: {0}")]
    Ntfs(#[from] ntfs::NtfsError),

    /// An NTFS structure is damaged or has a form that this crate does not handle.
    #[error("the NTFS file system is damaged or unusual at offset {position:#x}: {reason}")]
    NtfsCorrupt {
        /// Position on the volume in bytes.
        position: u64,
        /// What is wrong.
        reason: String,
    },

    /// The NTFS volume was not shut down cleanly: its journal holds changes
    /// that are not in the file system yet, or it is marked for a check.
    /// Windows replays the journal at the next mount, which can undo or
    /// misplace a change that is written below the file system.
    #[error(
        "the NTFS volume was not shut down cleanly ({0}); start the phone normally and shut it down, or allow writing explicitly"
    )]
    UncleanVolume(&'static str),

    /// A file is too large to be read into memory as a whole.
    #[error("\"{path}\" has {size:#x} bytes, which is too much to read as a whole")]
    FileTooLarge {
        /// The file.
        path: String,
        /// Its size in bytes.
        size: u64,
    },

    /// A path leads through, or names, a reparse point (a junction, a
    /// symbolic link or a mounted volume). It is not followed. A file that
    /// Windows stores compressed is one too, and only its XPRESS formats are
    /// read.
    #[error(
        "\"{0}\" is a reparse point, which is not followed. A file that Windows stores compressed with LZX is one: mount the volume and give the mounted folder instead"
    )]
    ReparsePoint(String),

    /// A file that Windows stores compressed as a whole cannot get its new
    /// content: nothing of it was written.
    #[error(
        "\"{path}\" is stored compressed and cannot be patched in place: {reason}. Mount the volume and give the mounted folder instead"
    )]
    PackedWrite {
        /// The file.
        path: String,
        /// What is in the way.
        reason: &'static str,
    },

    /// The path names a directory, or a file of the file system itself.
    #[error("\"{0}\" is not a regular file")]
    NotAFile(String),

    /// The data of the file is compressed by NTFS. It can be neither read nor
    /// patched in place.
    #[error("the data of \"{0}\" is compressed by NTFS")]
    Compressed(String),

    /// The data of the file is encrypted by NTFS (EFS).
    #[error("the data of \"{0}\" is encrypted by NTFS")]
    Encrypted(String),

    /// A write touches a part of a sparse file that has no clusters.
    #[error("the write at offset {offset:#x} of \"{path}\" touches a range without clusters")]
    SparseRange {
        /// The file.
        path: String,
        /// Offset in the file of the first byte without clusters.
        offset: u64,
    },

    /// A write passes the initialised size of the file. NTFS reads everything
    /// after that size as zeros, so the written bytes would not be seen.
    #[error(
        "a write of {len} bytes at offset {offset:#x} passes the initialised size {initialized_size:#x} of \"{path}\""
    )]
    BeyondInitializedSize {
        /// The file.
        path: String,
        /// Offset of the write.
        offset: u64,
        /// Length of the write.
        len: usize,
        /// Initialised size of the file.
        initialized_size: u64,
    },
}

impl Error {
    pub(crate) fn file(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Error::File {
            path: path.into(),
            source,
        }
    }

    pub(crate) fn volume_io(operation: &'static str, position: u64, source: io::Error) -> Self {
        Error::VolumeIo {
            operation,
            position,
            source,
        }
    }

    pub(crate) fn corrupt(position: u64, reason: impl Into<String>) -> Self {
        Error::NtfsCorrupt {
            position,
            reason: reason.into(),
        }
    }

    /// Returns the error of this crate that is wrapped inside an error of the
    /// patch engine, if there is one.
    ///
    /// [`NtfsTarget`](crate::NtfsTarget) reports through the error type of
    /// `wpi-patch`. What that type has no variant for, like
    /// [`Error::Compressed`], travels inside the `io::Error` of its `Io` and
    /// `FileSystem` variants.
    pub fn from_patch_error(error: &wpi_patch::Error) -> Option<&Error> {
        let source = match error {
            wpi_patch::Error::Io { source, .. } | wpi_patch::Error::FileSystem(source) => source,
            _ => return None,
        };
        source.get_ref()?.downcast_ref::<Error>()
    }
}

/// An error of this crate as an `io::Error`, for the `Read`, `Write` and
/// `Seek` implementations. The kind of a wrapped `io::Error` is kept.
impl From<Error> for io::Error {
    fn from(error: Error) -> Self {
        let kind = match &error {
            Error::Io { source, .. }
            | Error::File { source, .. }
            | Error::VolumeIo { source, .. } => source.kind(),
            Error::EndOfDisk { .. } => io::ErrorKind::UnexpectedEof,
            Error::ReadOnly | Error::AccessDenied { .. } | Error::NoRawDiskAccess { .. } => {
                io::ErrorKind::PermissionDenied
            }
            Error::Busy { .. } => io::ErrorKind::ResourceBusy,
            Error::OutOfRange { .. } | Error::NotWholeSectors { .. } => io::ErrorKind::InvalidInput,
            _ => io::ErrorKind::Other,
        };
        io::Error::new(kind, error)
    }
}

fn join_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn no_phone_disk_message(candidates: usize, denied: &[PathBuf]) -> String {
    let mut message =
        format!("none of the {candidates} disks has the partition table of a Windows Phone");
    if !denied.is_empty() {
        message.push_str(&format!(
            "; access was denied to {} ({})",
            join_paths(denied),
            crate::discovery::access_hint()
        ));
    }
    message
}

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;
