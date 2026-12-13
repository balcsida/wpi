//! Where the bytes of an FFU image come from.

use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::Path;

use crate::partial::{PartialFfuReader, is_partial};

/// A seekable FFU image.
///
/// A plain file or an in-memory buffer holds the complete image. Other
/// sources, such as a partial download, may only hold some ranges of it and
/// say so through [`ImageSource::is_present`]. Reading a range that is not
/// present must fail and never return made-up data.
pub trait ImageSource: Read + Seek {
    /// Whether `len` bytes at `offset` can be read.
    fn is_present(&self, _offset: u64, _len: u64) -> bool {
        true
    }

    /// Whether this source may lack parts of the image.
    fn is_partial(&self) -> bool {
        false
    }
}

impl ImageSource for File {}

impl<T: AsRef<[u8]>> ImageSource for Cursor<T> {}

impl<S: ImageSource + ?Sized> ImageSource for Box<S> {
    fn is_present(&self, offset: u64, len: u64) -> bool {
        (**self).is_present(offset, len)
    }

    fn is_partial(&self) -> bool {
        (**self).is_partial()
    }
}

impl<S: ImageSource + ?Sized> ImageSource for &mut S {
    fn is_present(&self, offset: u64, len: u64) -> bool {
        (**self).is_present(offset, len)
    }

    fn is_partial(&self) -> bool {
        (**self).is_partial()
    }
}

/// An FFU image in a file: either the complete image or a partial download.
#[derive(Debug)]
pub enum FileSource {
    /// The complete image.
    Complete(File),
    /// A partial download, read as if it was the complete image.
    Partial(PartialFfuReader<File>),
}

impl FileSource {
    /// Opens `path` and finds out which of the two it is.
    pub fn open(path: impl AsRef<Path>) -> crate::Result<Self> {
        let mut file = File::open(path)?;
        if is_partial(&mut file)? {
            Ok(FileSource::Partial(PartialFfuReader::new(file)?))
        } else {
            file.seek(SeekFrom::Start(0))?;
            Ok(FileSource::Complete(file))
        }
    }
}

impl Read for FileSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            FileSource::Complete(file) => file.read(buf),
            FileSource::Partial(reader) => reader.read(buf),
        }
    }
}

impl Seek for FileSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            FileSource::Complete(file) => file.seek(pos),
            FileSource::Partial(reader) => reader.seek(pos),
        }
    }
}

impl ImageSource for FileSource {
    fn is_present(&self, offset: u64, len: u64) -> bool {
        match self {
            FileSource::Complete(_) => true,
            FileSource::Partial(reader) => reader.is_present(offset, len),
        }
    }

    fn is_partial(&self) -> bool {
        matches!(self, FileSource::Partial(_))
    }
}
