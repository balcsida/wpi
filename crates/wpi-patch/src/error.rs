use std::io;

/// Errors returned by this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The patch definitions XML could not be read.
    #[error("invalid patch definitions XML at line {line}: {message}")]
    Xml {
        /// Line of the document, counted from 1.
        line: usize,
        /// What is wrong.
        message: String,
    },

    /// No patch definition has this name.
    #[error("there is no patch definition named \"{0}\"")]
    UnknownDefinition(String),

    /// More than one patch definition has this name when case is ignored.
    #[error("more than one patch definition is named \"{0}\"")]
    AmbiguousDefinition(String),

    /// A path is not a relative path that stays inside the target.
    #[error("path \"{path}\" is not accepted: {reason}")]
    InvalidPath {
        /// The path as it was given.
        path: String,
        /// Why it is refused.
        reason: &'static str,
    },

    /// A file that a patch definition names is not in the target.
    #[error("file \"{0}\" was not found in the target")]
    FileNotFound(String),

    /// Several files in the target differ from the path only by case, and none matches it exactly.
    #[error("path \"{0}\" matches more than one file in the target when case is ignored")]
    AmbiguousPath(String),

    /// A write does not fit inside the file. Nothing was written for it.
    #[error(
        "a write of {len} bytes at offset {offset:#x} is outside file \"{path}\" of {size:#x} bytes"
    )]
    OutOfBounds {
        /// The file that would be written.
        path: String,
        /// Offset of the write.
        offset: u64,
        /// Length of the write.
        len: usize,
        /// Size of the file.
        size: u64,
    },

    /// The storage does not hold a file system that can be read, or writing
    /// its last changes failed.
    #[error("cannot use the file system of the target: {0}")]
    FileSystem(#[source] io::Error),

    /// Reading or writing a file of the target failed.
    #[error("cannot access \"{path}\": {source}")]
    Io {
        /// The file that was accessed.
        path: String,
        /// The error of the operating system.
        #[source]
        source: io::Error,
    },
}

impl Error {
    pub(crate) fn io(path: &str, source: io::Error) -> Self {
        Error::Io {
            path: path.to_owned(),
            source,
        }
    }

    pub(crate) fn invalid_path(path: &str, reason: &'static str) -> Self {
        Error::InvalidPath {
            path: path.to_owned(),
            reason,
        }
    }
}

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;
