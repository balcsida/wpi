use std::io;

use wpi_bytes::Guid;

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// What can go wrong when a hive is read or edited.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file ends before the hive does.
    #[error("the file is too short for a registry hive: {len} bytes, {needed} needed")]
    Truncated {
        /// Size of the file.
        len: u64,
        /// Size that the header asks for.
        needed: u64,
    },

    /// The file does not start with `regf`.
    #[error("not a registry hive: the file starts with {found:02X?}, not with \"regf\"")]
    BadSignature {
        /// The first four bytes of the file.
        found: [u8; 4],
    },

    /// The checksum of the header is wrong.
    #[error(
        "the checksum of the hive header is {stored:#010X}, its content gives {computed:#010X}"
    )]
    BadChecksum {
        /// The checksum in the header.
        stored: u32,
        /// The checksum of what the header holds.
        computed: u32,
    },

    /// The two sequence numbers of the header differ: Windows did not finish
    /// writing the hive, and its log files would have to be replayed first.
    /// The original (DiscUtils) refuses such a hive as well.
    #[error(
        "the hive was not written completely (sequence numbers {primary} and {secondary}); \
         its log would have to be replayed first"
    )]
    Dirty {
        /// The number that is raised before a write.
        primary: u32,
        /// The number that is raised after a write.
        secondary: u32,
    },

    /// The hive has a format that this crate does not know.
    #[error("hive format {major}.{minor} is not supported (1.3 to 1.6 are)")]
    UnsupportedVersion {
        /// Major version of the format.
        major: u32,
        /// Minor version of the format.
        minor: u32,
    },

    /// The file is a transaction log or another kind of hive file.
    #[error("not a primary hive file (file type {0})")]
    NotPrimary(u32),

    /// A field of the header has a value that cannot be right.
    #[error("the hive header is damaged: {0}")]
    BadHeader(&'static str),

    /// The structure of the hive is damaged.
    #[error("the hive is damaged at cell offset {offset:#X}: {problem}")]
    Corrupt {
        /// Offset of the cell or hive bin, counted from the first hive bin.
        offset: u32,
        /// What is wrong.
        problem: &'static str,
    },

    /// A structure is shorter than its fields say. A damaged hive gives
    /// [`Error::Corrupt`] in most places; this is what is left.
    #[error("the hive is damaged: {0}")]
    OutOfBounds(#[from] wpi_bytes::Error),

    /// A key name is empty, too long or holds a backslash.
    #[error("{0:?} cannot be the name of a key")]
    InvalidKeyName(String),

    /// A value name is too long.
    #[error("a value name of {0} characters is too long (16383 at most)")]
    ValueNameTooLong(usize),

    /// The data of a value is larger than a hive can store.
    #[error("{0} bytes are too much for one value")]
    DataTooLarge(usize),

    /// The root key cannot be deleted.
    #[error("the root key of a hive cannot be deleted")]
    RootKey,

    /// A key has as many sub-keys as its lists can hold.
    #[error("the key cannot have more sub-keys")]
    TooManySubkeys,

    /// The hive would grow beyond the two gigabytes that the format allows.
    #[error("the hive cannot grow any further")]
    HiveFull,

    /// Reading from or writing to the stream failed.
    #[error("cannot access the hive file: {0}")]
    Io(#[from] io::Error),

    /// The hive is not a store of boot configuration data.
    #[error("not a boot configuration store: the key {0:?} is missing")]
    NotBcd(&'static str),

    /// The boot configuration store has no object with this identifier.
    #[error("the boot configuration store has no object {{{0}}}")]
    BcdObjectNotFound(Guid),

    /// An object of the boot configuration store does not say what it is: its
    /// key `Description` has no value `Type` that is a number.
    #[error("object {{{0}}} of the boot configuration store has no type")]
    BcdObjectType(Guid),

    /// A key of the boot configuration store does not have the name of an
    /// object or element.
    #[error("{0:?} is not the name of a boot configuration {1}")]
    BcdName(String, &'static str),

    /// The value given for an element is not of the kind that the identifier
    /// of the element asks for.
    #[error("element {element:#010X} takes a value of another kind than the one given")]
    BcdFormatMismatch {
        /// Identifier of the element.
        element: u32,
    },

    /// An element of the boot configuration store cannot be decoded.
    #[error("element {element:#010X} of object {{{object}}}: {problem}")]
    BcdElement {
        /// The object that holds the element.
        object: Guid,
        /// Identifier of the element.
        element: u32,
        /// What is wrong.
        problem: &'static str,
    },
}

impl Error {
    pub(crate) fn corrupt(offset: u32, problem: &'static str) -> Self {
        Error::Corrupt { offset, problem }
    }
}
