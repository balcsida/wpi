//! The container for an FFU image that was only downloaded in part.
//!
//! Ported from `PartialFfu.cs`. The file holds some byte ranges of the
//! complete image and an index of where they belong:
//!
//! ```text
//! "WPI-PARTIAL-FFU\0"   16 bytes
//! version               u32, 1
//! part count            u32
//! complete size         i64
//! part count times:     offset i64, length i64
//! the data of the parts, in the same order
//! ```

use std::io::{self, Read, Seek, SeekFrom, Write};

use crate::error::NotComplete;
use crate::source::ImageSource;
use crate::{Error, Result};

/// File extension of a partial FFU image.
pub const EXTENSION: &str = ".ffupart";

const MAGIC: &[u8; 16] = b"WPI-PARTIAL-FFU\0";
const VERSION: u32 = 1;
const MAX_PARTS: u32 = 4096;

/// A byte range of the complete image that is stored in a partial FFU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    /// Offset of the range in the complete image.
    pub offset: u64,
    /// Length of the range.
    pub length: u64,
    /// Where the data of the range starts in the partial FFU file.
    pub data_at: u64,
}

fn read_fully<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// Whether the stream starts with the signature of a partial FFU. Reads from
/// the current position, which should be the start.
pub fn is_partial<R: Read>(reader: &mut R) -> io::Result<bool> {
    let mut start = [0u8; 16];
    Ok(read_fully(reader, &mut start)? == start.len() && &start == MAGIC)
}

/// Writes a partial FFU. `parts` are ranges of the complete image, in order
/// and not overlapping.
pub fn write<W: Write>(mut out: W, complete_size: u64, parts: &[(u64, &[u8])]) -> io::Result<()> {
    out.write_all(MAGIC)?;
    out.write_all(&VERSION.to_le_bytes())?;
    let count = u32::try_from(parts.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many parts"))?;
    out.write_all(&count.to_le_bytes())?;
    out.write_all(&complete_size.to_le_bytes())?;

    for (offset, data) in parts {
        out.write_all(&offset.to_le_bytes())?;
        out.write_all(&(data.len() as u64).to_le_bytes())?;
    }
    for (_, data) in parts {
        out.write_all(data)?;
    }
    Ok(())
}

fn read_u32<R: Read>(reader: &mut R) -> Result<u32> {
    let mut bytes = [0u8; 4];
    reader
        .read_exact(&mut bytes)
        .map_err(|_| Error::DamagedPartial("the index is cut short"))?;
    Ok(u32::from_le_bytes(bytes))
}

/// Reads a field that the format stores as a signed 64-bit number.
fn read_i64<R: Read>(reader: &mut R) -> Result<u64> {
    let mut bytes = [0u8; 8];
    reader
        .read_exact(&mut bytes)
        .map_err(|_| Error::DamagedPartial("the index is cut short"))?;
    let value = u64::from_le_bytes(bytes);
    if value > i64::MAX as u64 {
        return Err(Error::DamagedPartial("a negative size or offset"));
    }
    Ok(value)
}

/// Reads and checks the index of a partial FFU. Returns the parts and the
/// size of the complete image.
pub fn read_index<R: Read + Seek>(file: &mut R) -> Result<(Vec<Part>, u64)> {
    let file_len = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(0))?;

    if !is_partial(file)? {
        return Err(Error::DamagedPartial("not a partial FFU"));
    }
    if read_u32(file)? != VERSION {
        return Err(Error::NewerPartial);
    }

    let count = read_u32(file)?;
    let complete_size = read_i64(file)?;
    if count == 0 || count > MAX_PARTS || complete_size == 0 {
        return Err(Error::DamagedPartial("bad part count or image size"));
    }

    let mut parts = Vec::with_capacity(count as usize);
    let mut data_at = 32 + u64::from(count) * 16;
    let mut end = 0u64;
    for _ in 0..count {
        let offset = read_i64(file)?;
        let length = read_i64(file)?;

        // In order, not overlapping, and inside the image.
        let part_end = offset
            .checked_add(length)
            .filter(|&part_end| part_end <= complete_size)
            .ok_or(Error::DamagedPartial("a part lies outside the image"))?;
        if offset < end || length == 0 {
            return Err(Error::DamagedPartial("the parts are empty or out of order"));
        }

        parts.push(Part {
            offset,
            length,
            data_at,
        });
        data_at = data_at
            .checked_add(length)
            .ok_or(Error::DamagedPartial("the parts are larger than the file"))?;
        end = part_end;
    }

    if data_at != file_len {
        return Err(Error::DamagedPartial(
            "the file size does not match the index",
        ));
    }

    Ok((parts, complete_size))
}

/// Reads a partial FFU as if it was the complete image.
///
/// A read that touches a range that is not in the file fails; it never
/// returns made-up data for the missing parts.
#[derive(Debug)]
pub struct PartialFfuReader<R> {
    file: R,
    parts: Vec<Part>,
    complete_size: u64,
    position: u64,
}

impl<R: Read + Seek> PartialFfuReader<R> {
    /// Reads the index of the partial FFU in `file`.
    pub fn new(mut file: R) -> Result<Self> {
        let (parts, complete_size) = read_index(&mut file)?;
        Ok(PartialFfuReader {
            file,
            parts,
            complete_size,
            position: 0,
        })
    }

    /// The ranges of the complete image that are in the file.
    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    /// Size of the complete image.
    pub fn complete_size(&self) -> u64 {
        self.complete_size
    }

    /// Whether `len` bytes at `offset` of the complete image are in the file.
    pub fn is_present(&self, offset: u64, len: u64) -> bool {
        let Some(end) = offset.checked_add(len) else {
            return false;
        };
        let mut at = offset;
        for part in &self.parts {
            if at >= part.offset && at < part.offset + part.length {
                at = part.offset + part.length;
                if at >= end {
                    return true;
                }
            }
        }
        len == 0
    }
}

impl<R: Read + Seek> Read for PartialFfuReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.position >= self.complete_size {
            return Ok(0);
        }

        let wanted = (buf.len() as u64).min(self.complete_size - self.position) as usize;
        if !self.is_present(self.position, wanted as u64) {
            return Err(io::Error::other(NotComplete));
        }

        let mut done = 0;
        while done < wanted {
            let position = self.position;
            let part = self
                .parts
                .iter()
                .find(|p| position >= p.offset && position < p.offset + p.length)
                .ok_or_else(|| io::Error::other(NotComplete))?;
            let now = ((wanted - done) as u64).min(part.offset + part.length - position) as usize;
            self.file
                .seek(SeekFrom::Start(part.data_at + (position - part.offset)))?;
            self.file.read_exact(&mut buf[done..done + now])?;
            self.position += now as u64;
            done += now;
        }
        Ok(done)
    }
}

impl<R: Read + Seek> Seek for PartialFfuReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
            SeekFrom::End(delta) => self.complete_size.checked_add_signed(delta),
        };
        match target {
            Some(target) => {
                self.position = target;
                Ok(target)
            }
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek to a negative or overflowing position",
            )),
        }
    }
}

impl<R: Read + Seek> ImageSource for PartialFfuReader<R> {
    fn is_present(&self, offset: u64, len: u64) -> bool {
        PartialFfuReader::is_present(self, offset, len)
    }

    fn is_partial(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn sample() -> Vec<u8> {
        let mut file = Vec::new();
        write(
            &mut file,
            100,
            &[
                (0, &[1u8; 10][..]),
                (10, &[2u8; 5][..]),
                (40, &[3u8; 20][..]),
            ],
        )
        .unwrap();
        file
    }

    #[test]
    fn writes_the_documented_layout() {
        let file = sample();
        assert_eq!(&file[..16], b"WPI-PARTIAL-FFU\0");
        assert_eq!(&file[16..20], &1u32.to_le_bytes());
        assert_eq!(&file[20..24], &3u32.to_le_bytes());
        assert_eq!(&file[24..32], &100u64.to_le_bytes());
        assert_eq!(&file[32..40], &0u64.to_le_bytes());
        assert_eq!(&file[40..48], &10u64.to_le_bytes());
        assert_eq!(file.len(), 32 + 3 * 16 + 35);
        assert!(is_partial(&mut &file[..]).unwrap());
        assert!(!is_partial(&mut &b"SignedImage"[..]).unwrap());
        assert!(!is_partial(&mut &file[..10]).unwrap());
    }

    #[test]
    fn reads_the_index() {
        let (parts, complete) = read_index(&mut Cursor::new(sample())).unwrap();
        assert_eq!(complete, 100);
        assert_eq!(
            parts,
            [
                Part {
                    offset: 0,
                    length: 10,
                    data_at: 80
                },
                Part {
                    offset: 10,
                    length: 5,
                    data_at: 90
                },
                Part {
                    offset: 40,
                    length: 20,
                    data_at: 95
                },
            ]
        );
    }

    #[test]
    fn presence_spans_adjacent_parts() {
        let reader = PartialFfuReader::new(Cursor::new(sample())).unwrap();
        assert!(reader.is_present(0, 15));
        assert!(reader.is_present(3, 4));
        assert!(!reader.is_present(0, 16));
        assert!(!reader.is_present(15, 1));
        assert!(reader.is_present(40, 20));
        assert!(!reader.is_present(59, 2));
        assert!(reader.is_present(20, 0));
        assert!(!reader.is_present(u64::MAX, 2));
    }

    #[test]
    fn reads_across_parts_and_refuses_gaps() {
        let mut reader = PartialFfuReader::new(Cursor::new(sample())).unwrap();
        assert_eq!(reader.seek(SeekFrom::End(0)).unwrap(), 100);

        reader.seek(SeekFrom::Start(8)).unwrap();
        let mut buf = [0u8; 7];
        reader.read_exact(&mut buf).unwrap();
        assert_eq!(buf, [1, 1, 2, 2, 2, 2, 2]);
        assert_eq!(reader.stream_position().unwrap(), 15);

        // The next byte is missing.
        let error = reader.read(&mut buf).unwrap_err();
        assert!(matches!(Error::from(error), Error::PartialImage));

        // A read that starts in a part but runs into a gap fails as a whole.
        reader.seek(SeekFrom::Start(55)).unwrap();
        let error = reader.read(&mut buf).unwrap_err();
        assert!(matches!(Error::from(error), Error::PartialImage));

        reader.seek(SeekFrom::Start(55)).unwrap();
        let mut tail = [0u8; 5];
        reader.read_exact(&mut tail).unwrap();
        assert_eq!(tail, [3; 5]);

        // At and past the end a read returns nothing.
        reader.seek(SeekFrom::Start(100)).unwrap();
        assert_eq!(reader.read(&mut buf).unwrap(), 0);
        assert!(reader.seek(SeekFrom::Current(-200)).is_err());
    }

    fn with_index(count: u32, complete: u64, entries: &[(u64, u64)], data_len: usize) -> Vec<u8> {
        let mut file = MAGIC.to_vec();
        file.extend_from_slice(&VERSION.to_le_bytes());
        file.extend_from_slice(&count.to_le_bytes());
        file.extend_from_slice(&complete.to_le_bytes());
        for (offset, length) in entries {
            file.extend_from_slice(&offset.to_le_bytes());
            file.extend_from_slice(&length.to_le_bytes());
        }
        file.extend(std::iter::repeat_n(0u8, data_len));
        file
    }

    #[test]
    fn rejects_damaged_indexes() {
        let cases: Vec<Vec<u8>> = vec![
            b"SignedImage and more bytes to fill".to_vec(),
            with_index(0, 100, &[], 0),
            with_index(5000, 100, &[], 0),
            with_index(1, 0, &[(0, 10)], 10),
            with_index(1, 100, &[(0, 0)], 0),
            with_index(1, 100, &[(95, 10)], 10),
            with_index(2, 100, &[(10, 10), (15, 10)], 20),
            with_index(1, 100, &[(0, 10)], 9),
            with_index(1, 100, &[(0, 10)], 11),
            with_index(2, 100, &[(0, 10)], 10),
            with_index(1, 100, &[(u64::MAX, 10)], 10),
            with_index(1, u64::MAX, &[(0, 10)], 10),
            with_index(1, 100, &[(1 << 62, 1 << 62)], 10),
        ];
        for (i, case) in cases.into_iter().enumerate() {
            assert!(
                matches!(
                    read_index(&mut Cursor::new(case)),
                    Err(Error::DamagedPartial(_))
                ),
                "case {i}"
            );
        }

        let mut newer = sample();
        newer[16] = 2;
        assert!(matches!(
            read_index(&mut Cursor::new(newer)),
            Err(Error::NewerPartial)
        ));
    }
}
