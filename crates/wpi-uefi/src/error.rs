use std::fmt;

/// The buffer that an offset in an [`Error`] refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Image {
    /// The UEFI partition image as it was handed to [`Uefi::parse`](crate::Uefi::parse).
    Binary,
    /// The decompressed inner volume.
    Decompressed,
}

impl fmt::Display for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Image::Binary => "UEFI image",
            Image::Decompressed => "decompressed volume",
        })
    }
}

/// Errors returned by this crate.
///
/// The C# code throws `BadImageFormatException` for every structural problem
/// and lets .NET throw on a bad offset. Here each cause has its own variant.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The text `_FVH` of a firmware volume header is not in the image.
    #[error("bad UEFI image: the text \"_FVH\" was not found")]
    VolumeSignatureNotFound,

    /// The checksum of a firmware volume header is wrong.
    #[error("bad UEFI image: wrong checksum in the volume header at {offset:#x} of the {image}")]
    VolumeChecksum {
        /// The buffer that holds the header.
        image: Image,
        /// Offset of the volume header.
        offset: u32,
    },

    /// The checksum of a file header, or of the file it describes, is wrong.
    #[error("bad UEFI image: wrong checksum in the file at {offset:#x} of the {image}")]
    FileChecksum {
        /// The buffer that holds the file.
        image: Image,
        /// Offset of the file header.
        offset: u32,
    },

    /// The outer volume has no file of the type "firmware volume image".
    #[error("bad UEFI image: the volume has no firmware volume image file")]
    VolumeImageFileNotFound,

    /// The firmware volume image file has no GUID-defined section.
    #[error("bad UEFI image: the firmware volume image file has no compressed section")]
    CompressedSectionNotFound,

    /// The decompressed data has no firmware volume image section.
    #[error("bad UEFI image: the decompressed data has no firmware volume image section")]
    InnerVolumeNotFound,

    /// The header of the inner volume lacks the text `_FVH`.
    #[error("bad UEFI image: the inner volume header lacks the text \"_FVH\"")]
    InnerVolumeSignature,

    /// A file or section has a size that never lets the walk over the image
    /// advance. The C# code does not return for such an image, or only when
    /// its list of files has used up the memory.
    #[error("bad UEFI image: the entry at {offset:#x} of the {image} has no size")]
    EndlessLoop {
        /// The buffer that holds the entry.
        image: Image,
        /// Offset of the entry.
        offset: u32,
    },

    /// No file has this name or GUID.
    #[error("file \"{0}\" is not in the UEFI image")]
    FileNotFound(String),

    /// The code that a patch replaces is not in the file.
    #[error("bad UEFI image: file \"{file}\" does not hold the code of patch {patch}")]
    PatternNotFound {
        /// Name of the file that was searched.
        file: &'static str,
        /// Number of the pattern, counted from 1 in the order of `UEFI.Patch`.
        patch: u8,
    },

    /// An LZMA stream is shorter than its 13-byte header.
    #[error("the LZMA stream of {0} bytes is shorter than its header")]
    LzmaStreamTooShort(usize),

    /// The properties byte of an LZMA stream is out of range.
    #[error("invalid LZMA properties byte {0:#04x}")]
    LzmaProperties(u8),

    /// The LZMA coder reported an error.
    #[error("LZMA: {0}")]
    Lzma(#[source] std::io::Error),

    /// A size is larger than a .NET array can be, so the C# code cannot handle it either.
    #[error("a size exceeds the limit of 0x7FFFFFC7 bytes")]
    TooLarge,

    /// An offset or length computed from the image is negative at a place
    /// where .NET throws for that.
    #[error("an offset or length computed from the image is negative ({0})")]
    NegativeRange(i64),

    /// Memory for a buffer could not be allocated.
    #[error("out of memory")]
    OutOfMemory,

    /// An offset computed from the image points outside the data.
    #[error(transparent)]
    Bytes(#[from] wpi_bytes::Error),
}

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;
