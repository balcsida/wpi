//! The compressed partition image format of WPinternals.
//!
//! Ported from `CompressedStream.cs` and `DecompressedStream.cs`. A
//! compressed partition is a small header followed by a gzip stream:
//!
//! ```text
//! FF "CompressedPartition" 00   21 bytes
//! format version                u32, 1
//! header size                   u32, 0x25
//! decompressed length           u64
//! gzip data
//! ```
//!
//! Partition dumps and the partition images inside a custom ROM archive are
//! stored either like this or as raw bytes.

use std::io::{self, Chain, Cursor, Read, Write};

use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;

use crate::{Error, Result};

const SIGNATURE: &[u8; 21] = b"\xFFCompressedPartition\0";
const FORMAT_VERSION: u32 = 1;
const HEADER_SIZE: u32 = 0x25;

/// Writes a compressed partition image.
///
/// Call [`CompressedPartitionWriter::finish`] when done; dropping the writer
/// without it may leave the gzip stream without its trailer.
pub struct CompressedPartitionWriter<W: Write> {
    encoder: GzEncoder<W>,
}

impl<W: Write> CompressedPartitionWriter<W> {
    /// Writes the header to `out`. `decompressed_len` is the number of bytes
    /// that will be written through this writer.
    pub fn new(mut out: W, decompressed_len: u64) -> io::Result<Self> {
        out.write_all(SIGNATURE)?;
        out.write_all(&FORMAT_VERSION.to_le_bytes())?;
        out.write_all(&HEADER_SIZE.to_le_bytes())?;
        out.write_all(&decompressed_len.to_le_bytes())?;
        Ok(CompressedPartitionWriter {
            // Level 6 is what .NET uses for CompressionLevel.Optimal.
            encoder: GzEncoder::new(out, Compression::new(6)),
        })
    }

    /// Ends the gzip stream and returns the underlying writer.
    pub fn finish(self) -> io::Result<W> {
        self.encoder.finish()
    }
}

impl<W: Write> Write for CompressedPartitionWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.encoder.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.encoder.flush()
    }
}

enum Inner<R: Read> {
    Raw(Chain<Cursor<Vec<u8>>, R>),
    Gzip(Box<MultiGzDecoder<R>>),
}

/// Reads a partition image that is either compressed or raw, and yields the
/// raw bytes in both cases.
pub struct PartitionImageReader<R: Read> {
    inner: Inner<R>,
    decompressed_len: Option<u64>,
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

fn read_array<R: Read, const N: usize>(reader: &mut R) -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    reader
        .read_exact(&mut bytes)
        .map_err(|_| Error::CompressedPartition("the header is cut short"))?;
    Ok(bytes)
}

impl<R: Read> PartitionImageReader<R> {
    /// Looks at the start of `reader` to see which kind of image it is.
    pub fn new(mut reader: R) -> Result<Self> {
        let mut start = [0u8; 21];
        let filled = read_fully(&mut reader, &mut start)?;

        if filled != start.len() || &start != SIGNATURE {
            return Ok(PartitionImageReader {
                inner: Inner::Raw(Cursor::new(start[..filled].to_vec()).chain(reader)),
                decompressed_len: None,
            });
        }

        if u32::from_le_bytes(read_array(&mut reader)?) > FORMAT_VERSION {
            return Err(Error::CompressedPartition("unsupported format version"));
        }
        let header_size = u32::from_le_bytes(read_array(&mut reader)?);
        if header_size < HEADER_SIZE {
            return Err(Error::CompressedPartition("the header is too small"));
        }
        let decompressed_len = u64::from_le_bytes(read_array(&mut reader)?);

        // A later format version may add fields. Skip them.
        let extra = u64::from(header_size - HEADER_SIZE);
        if io::copy(&mut (&mut reader).take(extra), &mut io::sink())? != extra {
            return Err(Error::CompressedPartition("the header is cut short"));
        }

        Ok(PartitionImageReader {
            inner: Inner::Gzip(Box::new(MultiGzDecoder::new(reader))),
            decompressed_len: Some(decompressed_len),
        })
    }

    /// Whether the image is compressed.
    pub fn is_compressed(&self) -> bool {
        self.decompressed_len.is_some()
    }

    /// The length of the raw image as stated in the header of a compressed
    /// image. `None` for a raw image, whose length is that of the stream.
    pub fn decompressed_len(&self) -> Option<u64> {
        self.decompressed_len
    }
}

impl<R: Read> Read for PartitionImageReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.inner {
            Inner::Raw(reader) => reader.read(buf),
            Inner::Gzip(reader) => reader.read(buf),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compress(data: &[u8]) -> Vec<u8> {
        let mut writer = CompressedPartitionWriter::new(Vec::new(), data.len() as u64).unwrap();
        writer.write_all(data).unwrap();
        writer.finish().unwrap()
    }

    #[test]
    fn header_layout_matches_the_original() {
        let file = compress(&[0u8; 0x1000]);
        assert_eq!(file[0], 0xFF);
        assert_eq!(&file[1..20], b"CompressedPartition");
        assert_eq!(file[20], 0x00);
        assert_eq!(&file[21..25], &1u32.to_le_bytes());
        assert_eq!(&file[25..29], &0x25u32.to_le_bytes());
        assert_eq!(&file[29..37], &0x1000u64.to_le_bytes());
        // Gzip magic and the deflate method.
        assert_eq!(&file[37..40], &[0x1F, 0x8B, 0x08]);
        assert!(file.len() < 0x200);
    }

    #[test]
    fn round_trips() {
        let data: Vec<u8> = (0..50_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let compressed = compress(&data);
        let mut reader = PartitionImageReader::new(&compressed[..]).unwrap();
        assert!(reader.is_compressed());
        assert_eq!(reader.decompressed_len(), Some(50_000));
        let mut out = Vec::new();
        reader.read_to_end(&mut out).unwrap();
        assert_eq!(out, data);
    }

    #[test]
    fn raw_images_pass_through() {
        for len in [0usize, 5, 21, 22, 4096] {
            let data: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let mut reader = PartitionImageReader::new(&data[..]).unwrap();
            assert!(!reader.is_compressed());
            assert_eq!(reader.decompressed_len(), None);
            let mut out = Vec::new();
            reader.read_to_end(&mut out).unwrap();
            assert_eq!(out, data, "length {len}");
        }
    }

    #[test]
    fn extra_header_bytes_are_skipped() {
        let data = b"partition data".to_vec();
        let mut file = compress(&data);
        // Grow the header by four bytes, as a later format version might.
        file[25..29].copy_from_slice(&0x29u32.to_le_bytes());
        file.splice(37..37, [0xAA; 4]);
        let mut out = Vec::new();
        PartitionImageReader::new(&file[..])
            .unwrap()
            .read_to_end(&mut out)
            .unwrap();
        assert_eq!(out, data);
    }

    #[test]
    fn rejects_bad_headers() {
        let good = compress(b"x");

        let mut newer = good.clone();
        newer[21] = 2;
        assert!(matches!(
            PartitionImageReader::new(&newer[..]),
            Err(Error::CompressedPartition(_))
        ));

        let mut small = good.clone();
        small[25] = 0x24;
        assert!(matches!(
            PartitionImageReader::new(&small[..]),
            Err(Error::CompressedPartition(_))
        ));

        assert!(matches!(
            PartitionImageReader::new(&good[..30]),
            Err(Error::CompressedPartition(_))
        ));

        let mut long_header = good.clone();
        long_header[25..29].copy_from_slice(&0x1000u32.to_le_bytes());
        assert!(matches!(
            PartitionImageReader::new(&long_header[..]),
            Err(Error::CompressedPartition(_))
        ));
    }
}
