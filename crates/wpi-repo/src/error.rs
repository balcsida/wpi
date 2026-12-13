//! The error type of this crate.

use std::io;

/// What can go wrong while reading, changing or writing the settings, the
/// repository or the flashing profiles.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A file or folder could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file or folder.
        path: String,
        /// What the operating system said.
        #[source]
        source: io::Error,
    },

    /// An XML document is not well-formed, or is not the document that was
    /// expected.
    #[error("line {line}: {message}")]
    Xml {
        /// Line of the document, counted from 1.
        line: usize,
        /// What is wrong.
        message: String,
    },

    /// A file is not text in an encoding that is read here. See
    /// [`Config::from_bytes`](crate::Config::from_bytes) and
    /// [`profiles::read_list`](crate::profiles::read_list).
    #[error("the text encoding is not supported: {0}")]
    Encoding(String),

    /// The text of a flashing profile is not Base64.
    #[error("the flashing profile is not valid Base64 text")]
    ProfileBase64,

    /// The text of a flashing profile is Base64, but not of the 10 bytes of
    /// a version 1 profile.
    #[error("unknown flashing profile format")]
    ProfileFormat,

    /// A root key hash in the settings file has an odd number of digits.
    #[error("the binary key cannot have an odd number of digits")]
    RootKeyHashLength,

    /// A text holds a character that XML 1.0 cannot carry, so that the file
    /// would not be read back. Nothing was written.
    #[error(
        "the text {text:?} holds the character U+{character:04X}, which cannot be written to an XML file"
    )]
    UnwritableCharacter {
        /// The text with the character.
        text: String,
        /// The character.
        character: u32,
    },

    /// A file is not an FFU image, or its platform ID, firmware version or
    /// OS version cannot be read.
    #[error("{path} is not an FFU image that can be read: {source}")]
    Ffu {
        /// The file.
        path: String,
        /// What is wrong with it.
        #[source]
        source: wpi_ffu::Error,
    },

    /// A file is not a Qualcomm image, so that it cannot be a programmer.
    #[error("{path} is not a programmer that can be read: {source}")]
    Programmer {
        /// The file.
        path: String,
        /// What is wrong with it.
        #[source]
        source: wpi_qcom_image::Error,
    },

    /// A file from which flashing profiles should be imported could not be
    /// read as a list of flashing profiles.
    #[error("this is not a file with flashing profiles: {0}")]
    NotAProfileList(#[source] Box<Error>),

    /// The folder from which emergency files should be imported is not there.
    #[error("the folder \"{0}\" does not exist")]
    FolderNotFound(String),

    /// A JSON text (the settings file, or an answer of the shared profile
    /// service) could not be read.
    #[error("JSON, offset {offset}: {message}")]
    Json {
        /// Offset in bytes at which the problem was found.
        offset: usize,
        /// What is wrong.
        message: String,
    },

    /// An environment variable that says where the files of this user are is
    /// not set.
    #[error(
        "the environment variable {0} is not set, so that the place of the settings is not known"
    )]
    NoLocation(&'static str),

    /// The HTTP exchange with the shared profile service failed before there
    /// was an answer.
    #[error("the shared profile service could not be reached: {0}")]
    Http(String),

    /// The shared profile service answered with a status that is not a
    /// success.
    #[error("the shared profile service answered {status}: {body}")]
    ServiceStatus {
        /// The HTTP status code.
        status: u16,
        /// The body of the answer as text. The service sends
        /// `{"error": "<message>"}`.
        body: String,
    },

    /// The shared profile service sent an answer that is valid JSON, but not
    /// what its interface promises.
    #[error("the answer of the shared profile service is not understood: {0}")]
    ServiceAnswer(String),

    /// The operating system gave no random bytes for a new install ID.
    #[error("no random numbers are available: {0}")]
    Random(String),
}

impl Error {
    pub(crate) fn io(path: impl AsRef<std::path::Path>, source: io::Error) -> Self {
        Self::Io {
            path: path.as_ref().display().to_string(),
            source,
        }
    }
}

/// The result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;
