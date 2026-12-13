//! The LZMA stream that holds the inner volume, as `LZMA.Compress` and
//! `LZMA.Decompress` of `LZMA.cs` write and read it.
//!
//! The layout is that of a `.lzma` file:
//!
//! | Offset | Size | Content                                             |
//! |--------|------|-----------------------------------------------------|
//! | 0      | 1    | properties: `(pb * 5 + lp) * 9 + lc`                |
//! | 1      | 4    | dictionary size, little-endian                      |
//! | 5      | 8    | uncompressed size, little-endian                    |
//! | 13     |      | range coder output, by default without an end marker |
//!
//! The coding itself is done by the `lzma-rust2` crate. What this module adds
//! is the behaviour of the decoder of the LZMA SDK that the C# code uses, where
//! that decoder accepts more than `lzma-rust2` does. See [`decompress`].

use std::io::{self, Read, Write};

use lzma_rust2::{EncodeMode, LzmaOptions, LzmaReader, LzmaWriter, MfType};
use wpi_bytes::le;

use crate::cs::MAX_ARRAY_LENGTH;
use crate::{Error, Result};

/// Size of the header in front of the range coder output.
pub const HEADER_SIZE: usize = 13;

/// Number of literal context bits that [`compress`] uses, the default of the LZMA SDK.
pub const LC: u32 = 3;

/// Number of literal position bits that [`compress`] uses, the default of the LZMA SDK.
pub const LP: u32 = 0;

/// Number of position bits that [`compress`] uses, the default of the LZMA SDK.
pub const PB: u32 = 2;

/// The properties byte that [`compress`] writes: `(PB * 5 + LP) * 9 + LC`.
pub const PROPERTIES: u8 = 0x5D;

/// The dictionary size that [`compress`] writes, the default of the LZMA SDK encoder.
pub const DICTIONARY_SIZE: u32 = 1 << 22;

/// The "number of fast bytes" of the LZMA SDK encoder, its default.
const NUM_FAST_BYTES: u32 = 32;

/// Number of values of the properties byte that have at most four position bits.
const PROPERTIES_END: u8 = 9 * 5 * 5;

/// Smallest window that the decoder of the LZMA SDK allocates.
const MIN_WINDOW: u32 = 1 << 12;

/// The bytes after the header, as the range decoder of the LZMA SDK sees them.
///
/// That decoder shifts the first byte out of its state without looking at it,
/// and it reads 0xFF for every byte past the end of the data, because it casts
/// the -1 of `Stream.ReadByte` to a byte. `lzma-rust2` wants the first byte to
/// be zero and reports an error at the end of the data. Reading through this
/// type gives it the first byte as zero and no end.
struct Payload<'a> {
    data: &'a [u8],
    position: usize,
}

impl Read for Payload<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let available = self.data.get(self.position..).unwrap_or(&[]);
        let copied = available.len().min(buf.len());
        let (head, tail) = buf.split_at_mut(copied);
        head.copy_from_slice(&available[..copied]);
        tail.fill(0xFF);
        if self.position == 0
            && let Some(first) = buf.first_mut()
        {
            *first = 0;
        }
        self.position = self.position.saturating_add(buf.len());
        Ok(buf.len())
    }
}

/// Decodes until `limit` bytes are out or the decoder reports the end.
///
/// `declared` is the uncompressed size given to the decoder. `u64::MAX` makes
/// it decode until an end marker.
fn decode(
    payload: &[u8],
    properties: u8,
    dictionary_size: u32,
    declared: u64,
    limit: usize,
) -> Result<Vec<u8>> {
    let input = Payload {
        data: payload,
        position: 0,
    };
    let mut reader = LzmaReader::new_with_props(input, declared, properties, dictionary_size, None)
        .map_err(Error::Lzma)?;

    let mut output = Vec::new();
    let mut chunk = [0u8; 0x4000];
    while output.len() < limit {
        let want = chunk.len().min(limit - output.len());
        let read = reader.read(&mut chunk[..want]).map_err(Error::Lzma)?;
        if read == 0 {
            break;
        }
        let decoded = chunk
            .get(..read)
            .ok_or_else(|| Error::Lzma(io::Error::other("the decoder overran its buffer")))?;
        output
            .try_reserve(decoded.len())
            .map_err(|_| Error::OutOfMemory)?;
        output.extend_from_slice(decoded);
    }
    Ok(output)
}

/// Decompresses a stream in the layout described in the [module](self)
/// documentation. `stream` is the whole stream, header included, which is
/// `Input[Offset..Offset + InputSize]` in terms of `LZMA.Decompress`.
///
/// The result always has the uncompressed size of the header. The cases below
/// are those where the decoder of the LZMA SDK, and with it the C# code,
/// accepts a stream that is not a well-formed one. They are kept:
///
/// - Bytes after the end of the compressed data are ignored.
/// - The first byte of the range coder output is ignored.
/// - Where the compressed data ends too early, decoding goes on as if 0xFF
///   bytes followed.
/// - An end marker before the uncompressed size is reached ends the decoding,
///   and the rest of the output is zero.
///
/// Errors are returned where the C# code throws: a stream shorter than the
/// header, more than four position bits, a dictionary or an uncompressed size
/// beyond the limit of a .NET array (which rules out the "unknown size" of
/// all ones), a match that reaches before the start of the output or past the
/// uncompressed size, and a stream that does not start with a literal.
pub fn decompress(stream: &[u8]) -> Result<Vec<u8>> {
    if stream.len() < HEADER_SIZE {
        return Err(Error::LzmaStreamTooShort(stream.len()));
    }
    let properties = le::read_u8(stream, 0)?;
    let dictionary_size = le::read_u32(stream, 1)?;
    let declared = le::read_u64(stream, 5)?;
    let payload = stream.get(HEADER_SIZE..).unwrap_or(&[]);

    if properties >= PROPERTIES_END {
        return Err(Error::LzmaProperties(properties));
    }
    // The C# decoder allocates its window and the whole output up front.
    let window = usize::try_from(dictionary_size.max(MIN_WINDOW)).map_err(|_| Error::TooLarge)?;
    if window > MAX_ARRAY_LENGTH {
        return Err(Error::TooLarge);
    }
    let size = usize::try_from(declared)
        .ok()
        .filter(|&size| size <= MAX_ARRAY_LENGTH)
        .ok_or(Error::TooLarge)?;
    if size == 0 {
        // Nothing is decoded, so nothing in the payload can be wrong.
        return Ok(Vec::new());
    }

    match decode(payload, properties, dictionary_size, declared, size) {
        Ok(output) if output.len() == size => Ok(output),
        Ok(_) => Err(Error::Lzma(io::Error::other(
            "the decoder stopped before the uncompressed size",
        ))),
        Err(Error::Lzma(error)) => {
            // `lzma-rust2` rejects an end marker in a stream of known size.
            // The C# decoder stops there and leaves the rest of its zeroed
            // output array as it is. Decoding once more, now for a stream of
            // unknown size, tells an end marker from a real error: only an end
            // marker ends that run early without an error. The C# decoder
            // demands a literal first, so a marker with no output before it
            // stays an error.
            match decode(payload, properties, dictionary_size, u64::MAX, size) {
                Ok(mut output) if !output.is_empty() && output.len() < size => {
                    output
                        .try_reserve_exact(size - output.len())
                        .map_err(|_| Error::OutOfMemory)?;
                    output.resize(size, 0);
                    Ok(output)
                }
                _ => Err(Error::Lzma(error)),
            }
        }
        Err(error) => Err(error),
    }
}

/// Compresses `data` into a stream in the layout described in the
/// [module](self) documentation, with the header that `LZMA.Compress` writes:
/// properties [`PROPERTIES`], dictionary size [`DICTIONARY_SIZE`], the length
/// of `data` as uncompressed size, and no end marker.
///
/// The encoder runs with the settings of the LZMA SDK defaults that
/// `lzma-rust2` has a counterpart for: 32 fast bytes ("nice length"), the BT4
/// match finder with a search depth of 32, and optimal parsing. The compressed
/// bytes are still not those of the LZMA SDK encoder, and the length of the
/// result can differ from that of the C# code.
pub fn compress(data: &[u8]) -> Result<Vec<u8>> {
    if data.len() > MAX_ARRAY_LENGTH {
        return Err(Error::TooLarge);
    }
    let size = u64::try_from(data.len()).map_err(|_| Error::TooLarge)?;

    // A depth limit of zero selects `16 + nice_len / 2`, which is the cut
    // value of the binary tree match finder in the LZMA SDK.
    let options = LzmaOptions::new(
        DICTIONARY_SIZE,
        LC,
        LP,
        PB,
        EncodeMode::Normal,
        NUM_FAST_BYTES,
        MfType::Bt4,
        0,
    );
    let mut writer =
        LzmaWriter::new_use_header(Vec::new(), &options, Some(size)).map_err(Error::Lzma)?;
    writer.write_all(data).map_err(Error::Lzma)?;
    writer.finish().map_err(Error::Lzma)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Hello, world!" as compressed by the example in the documentation of
    /// `lzma-rust2`: unknown size in the header and an end marker at the end.
    const HELLO: [u8; 37] = [
        93, 0, 0, 128, 0, 255, 255, 255, 255, 255, 255, 255, 255, 0, 36, 25, 73, 152, 111, 22, 2,
        140, 232, 230, 91, 177, 71, 198, 206, 183, 99, 255, 255, 60, 172, 0, 0,
    ];

    fn hello_with_size(size: u64) -> Vec<u8> {
        let mut stream = HELLO.to_vec();
        stream[5..13].copy_from_slice(&size.to_le_bytes());
        stream
    }

    /// Bytes that compress, but not to nothing.
    fn sample(len: usize) -> Vec<u8> {
        let mut state = 0x1234_5678u32;
        (0..len)
            .map(|i| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                if (i / 64) % 2 == 0 {
                    (i % 7) as u8
                } else {
                    (state >> 24) as u8
                }
            })
            .collect()
    }

    #[test]
    fn compress_writes_the_header_of_the_csharp_encoder() {
        let data = sample(5000);
        let stream = compress(&data).unwrap();
        assert_eq!(stream[0], 0x5D);
        assert_eq!(stream[0], ((PB * 5 + LP) * 9 + LC) as u8);
        assert_eq!(&stream[1..5], &[0x00, 0x00, 0x40, 0x00]);
        assert_eq!(&stream[5..13], &5000u64.to_le_bytes());
        // The range coder starts its output with a zero byte.
        assert_eq!(stream[13], 0);
        assert!(stream.len() < data.len());
    }

    #[test]
    fn round_trip() {
        for len in [0usize, 1, 2, 13, 4095, 4096, 4097, 70_000] {
            let data = sample(len);
            let stream = compress(&data).unwrap();
            assert_eq!(decompress(&stream).unwrap(), data, "length {len}");
        }
    }

    #[test]
    fn round_trip_of_data_larger_than_the_dictionary() {
        // Matches at a distance beyond 4 MiB must not be produced or needed.
        let block = sample(0x10_0000);
        let mut data = Vec::new();
        for _ in 0..5 {
            data.extend_from_slice(&block);
        }
        let stream = compress(&data).unwrap();
        assert!(decompress(&stream).unwrap() == data);
    }

    #[test]
    fn empty_input_gives_a_header_and_the_flushed_range_coder() {
        let stream = compress(&[]).unwrap();
        assert_eq!(
            &stream[..13],
            &[0x5D, 0, 0, 0x40, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        // Five bytes, as the flush of the LZMA SDK range encoder writes.
        assert_eq!(&stream[13..], &[0, 0, 0, 0, 0]);
        assert_eq!(decompress(&stream).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn size_zero_ignores_the_payload() {
        let mut stream = vec![0x5D, 0, 0, 0x40, 0];
        stream.extend_from_slice(&0u64.to_le_bytes());
        assert_eq!(decompress(&stream).unwrap(), Vec::<u8>::new());
        stream.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        assert_eq!(decompress(&stream).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn decodes_a_foreign_stream_of_known_size() {
        assert_eq!(decompress(&hello_with_size(13)).unwrap(), b"Hello, world!");
        // The end marker is never reached when the size says to stop earlier,
        // as long as the size falls between two symbols.
        assert_eq!(decompress(&hello_with_size(5)).unwrap(), b"Hello");
    }

    #[test]
    fn unknown_size_is_rejected() {
        // The C# code allocates the output from the size in the header.
        assert!(matches!(decompress(&HELLO), Err(Error::TooLarge)));
        assert!(matches!(
            decompress(&hello_with_size(0x7FFF_FFC8)),
            Err(Error::TooLarge)
        ));
    }

    #[test]
    fn early_end_marker_leaves_zeroes() {
        let mut expected = b"Hello, world!".to_vec();
        expected.resize(40, 0);
        assert_eq!(decompress(&hello_with_size(40)).unwrap(), expected);
    }

    #[test]
    fn end_marker_as_first_symbol_is_an_error() {
        let options = LzmaOptions::new(
            DICTIONARY_SIZE,
            LC,
            LP,
            PB,
            EncodeMode::Normal,
            NUM_FAST_BYTES,
            MfType::Bt4,
            0,
        );
        // No header, an end marker, no data: the payload is the marker alone.
        let writer = LzmaWriter::new(Vec::new(), &options, false, true, None).unwrap();
        let payload = writer.finish().unwrap();

        let mut stream = vec![0x5D, 0, 0, 0x40, 0];
        stream.extend_from_slice(&8u64.to_le_bytes());
        stream.extend_from_slice(&payload);
        assert!(matches!(decompress(&stream), Err(Error::Lzma(_))));
    }

    #[test]
    fn trailing_bytes_are_ignored() {
        let data = sample(3000);
        let mut stream = compress(&data).unwrap();
        stream.extend_from_slice(&[0xAB; 37]);
        assert_eq!(decompress(&stream).unwrap(), data);
    }

    #[test]
    fn first_payload_byte_is_ignored() {
        let data = sample(3000);
        let mut stream = compress(&data).unwrap();
        stream[13] = 0x7E;
        assert_eq!(decompress(&stream).unwrap(), data);
    }

    #[test]
    fn missing_input_reads_as_ff() {
        let data = sample(3000);
        let stream = compress(&data).unwrap();
        for cut in [1usize, 2, 5, 40, 400] {
            let truncated = &stream[..stream.len() - cut];
            let mut padded = truncated.to_vec();
            padded.extend_from_slice(&[0xFF; 1024]);
            match (decompress(truncated), decompress(&padded)) {
                (Ok(a), Ok(b)) => {
                    assert_eq!(a.len(), data.len());
                    assert!(a == b, "cut {cut}");
                }
                (Err(_), Err(_)) => {}
                (a, b) => panic!("cut {cut}: {:?} against {:?}", a.is_ok(), b.is_ok()),
            }
        }
        // Not even the range coder's first five bytes are needed.
        let header_only = &stream[..13];
        let mut padded = header_only.to_vec();
        padded.extend_from_slice(&[0xFF; 1024]);
        match (decompress(header_only), decompress(&padded)) {
            (Ok(a), Ok(b)) => assert!(a == b),
            (Err(_), Err(_)) => {}
            (a, b) => panic!("{:?} against {:?}", a.is_ok(), b.is_ok()),
        }
    }

    #[test]
    fn bad_headers_are_errors() {
        assert!(matches!(decompress(&[]), Err(Error::LzmaStreamTooShort(0))));
        assert!(matches!(
            decompress(&HELLO[..12]),
            Err(Error::LzmaStreamTooShort(12))
        ));

        // 225 is the first properties byte with five position bits.
        let mut stream = hello_with_size(13);
        stream[0] = 224;
        let _ = decompress(&stream);
        stream[0] = 225;
        assert!(matches!(
            decompress(&stream),
            Err(Error::LzmaProperties(225))
        ));

        // A dictionary that .NET cannot allocate.
        let mut stream = hello_with_size(13);
        stream[1..5].copy_from_slice(&0x7FFF_FFC8u32.to_le_bytes());
        assert!(matches!(decompress(&stream), Err(Error::TooLarge)));
        stream[1..5].copy_from_slice(&0x7FFF_FFC7u32.to_le_bytes());
        assert_eq!(decompress(&stream).unwrap(), b"Hello, world!");
    }

    #[test]
    fn a_match_past_the_declared_size_is_an_error() {
        // 100 equal bytes are one literal and matches. Cutting the size to 50
        // ends inside a match, which makes the C# code write past its output.
        let stream = compress(&[0x41; 100]).unwrap();
        let mut cut = stream.clone();
        cut[5..13].copy_from_slice(&50u64.to_le_bytes());
        assert!(matches!(decompress(&cut), Err(Error::Lzma(_))));
        assert_eq!(decompress(&stream).unwrap(), [0x41; 100]);
    }

    #[test]
    fn garbage_never_panics() {
        let mut state = 0xC0FF_EE11u32;
        for round in 0..300 {
            let len = 13 + (round % 61);
            let mut stream: Vec<u8> = (0..len)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 24) as u8
                })
                .collect();
            stream[0] %= 225;
            stream[1..5].copy_from_slice(&(1u32 << (12 + round % 12)).to_le_bytes());
            stream[5..13].copy_from_slice(&((round as u64 * 37) % 5000).to_le_bytes());
            if let Ok(output) = decompress(&stream) {
                assert_eq!(output.len() as u64, (round as u64 * 37) % 5000);
            }
        }
    }
}
