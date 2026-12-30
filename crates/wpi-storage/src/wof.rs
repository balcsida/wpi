//! Files that Windows stores compressed as a whole ("CompactOS"), which
//! Windows 10 Mobile does with most of its system files.
//!
//! Such a file is a reparse point of the Windows Overlay Filter. Its content
//! has no clusters. The packed content is in a data stream of its own,
//! [`STREAM_NAME`]: a table with the place of every chunk, and then the
//! chunks, each packed by itself. A chunk that did not get smaller is stored
//! as it is, which the size of its place tells.
//!
//! That is what a patch uses here: the chunks that it changes are stored as
//! they are, and all others stay packed. So nothing has to be packed, and
//! Windows and its boot loader read the file as before.

use std::ops::Range;

/// The tag of a reparse point of the Windows Overlay Filter.
const TAG_WOF: u32 = 0x8000_0017;
/// The provider of the filter that packs single files.
const PROVIDER_FILE: u32 = 2;

/// Name of the data stream with the packed content.
pub(crate) const STREAM_NAME: &str = "WofCompressedData";

/// Reads the reparse point of a file. Returns the size of its chunks when it
/// is a file that this module can read: one that is packed by itself, in the
/// XPRESS format. `None` for every other reparse point.
pub(crate) fn chunk_size(reparse_point: &[u8]) -> Option<usize> {
    let field = |offset: usize| {
        let bytes = reparse_point.get(offset..offset + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    // The header of the reparse point, then the version and the provider of
    // the filter, then the version and the algorithm of the provider.
    if field(0)? != TAG_WOF || field(8)? != 1 || field(12)? != PROVIDER_FILE || field(16)? != 1 {
        return None;
    }
    match field(20)? {
        0 => Some(0x1000),
        2 => Some(0x2000),
        3 => Some(0x4000),
        // 1 is LZX, which is not read here.
        _ => None,
    }
}

/// The packed content of a file: the bytes of its stream, cut into chunks.
pub(crate) struct Packed<'a> {
    stream: &'a [u8],
    /// Size of the content in bytes.
    size: usize,
    chunk_size: usize,
    /// Where every chunk starts in the stream, and where the last one ends.
    bounds: Vec<usize>,
}

impl<'a> Packed<'a> {
    /// Reads the table of chunks. Returns `None` when it does not fit the
    /// stream or the size of the content.
    pub(crate) fn parse(stream: &'a [u8], size: u64, chunk_size: usize) -> Option<Self> {
        let size = usize::try_from(size).ok().filter(|size| *size != 0)?;
        let chunks = size.div_ceil(chunk_size);
        // The first chunk starts right after the table, so it has no entry.
        let entry = if size as u64 > u64::from(u32::MAX) {
            8
        } else {
            4
        };
        let table = (chunks - 1).checked_mul(entry)?;
        let mut bounds = vec![table];
        for index in 0..chunks - 1 {
            let bytes = stream.get(index * entry..(index + 1) * entry)?;
            let mut wide = [0u8; 8];
            wide[..entry].copy_from_slice(bytes);
            let offset = usize::try_from(u64::from_le_bytes(wide)).ok()?;
            bounds.push(table.checked_add(offset)?);
        }
        bounds.push(stream.len());
        let ordered = bounds.windows(2).all(|pair| pair[0] < pair[1]);
        ordered.then_some(Packed {
            stream,
            size,
            chunk_size,
            bounds,
        })
    }

    /// How many bytes of content the chunk `index` holds.
    fn unpacked_len(&self, index: usize) -> usize {
        (self.size - index * self.chunk_size).min(self.chunk_size)
    }

    fn chunk(&self, index: usize) -> &'a [u8] {
        &self.stream[self.bounds[index]..self.bounds[index + 1]]
    }

    /// The content. Returns `None` when a chunk is damaged.
    pub(crate) fn unpack(&self) -> Option<Vec<u8>> {
        let mut content = Vec::new();
        content.try_reserve_exact(self.size).ok()?;
        for index in 0..self.bounds.len() - 1 {
            let (chunk, len) = (self.chunk(index), self.unpacked_len(index));
            if chunk.len() == len {
                content.extend_from_slice(chunk);
            } else {
                content.extend_from_slice(&unpack_xpress(chunk, len)?);
            }
        }
        Some(content)
    }

    /// The chunks that hold these bytes of the content.
    fn chunks_of(&self, bytes: &Range<usize>) -> Range<usize> {
        bytes.start / self.chunk_size..bytes.end.div_ceil(self.chunk_size)
    }

    /// The stream for `content`, which differs from the content of this one
    /// only in the bytes of `changed`: the chunks with those bytes are
    /// stored as they are.
    pub(crate) fn repack(&self, content: &[u8], changed: &[Range<usize>]) -> Vec<u8> {
        let chunks = self.bounds.len() - 1;
        let changed = |index| {
            let holds = |bytes| self.chunks_of(bytes).contains(&index);
            changed.iter().any(holds)
        };
        let parts: Vec<&[u8]> = (0..chunks)
            .map(|index| {
                if changed(index) {
                    let from = index * self.chunk_size;
                    &content[from..from + self.unpacked_len(index)]
                } else {
                    self.chunk(index)
                }
            })
            .collect();

        let entry = self.bounds[0] / (chunks - 1).max(1);
        let mut stream = Vec::new();
        let mut offset = 0u64;
        for part in &parts[..chunks - 1] {
            offset += part.len() as u64;
            stream.extend_from_slice(&offset.to_le_bytes()[..entry]);
        }
        for part in parts {
            stream.extend_from_slice(part);
        }
        stream
    }

    /// Whether the chunks with these bytes of the content are stored as
    /// they are. Returns where the first of the bytes is in the stream then.
    pub(crate) fn stored_plain(&self, bytes: &Range<usize>) -> Option<usize> {
        let mut chunks = self.chunks_of(bytes);
        let first = chunks.start;
        let plain = chunks.all(|index| self.chunk(index).len() == self.unpacked_len(index));
        // Chunks that are stored as they are follow each other like the
        // content does.
        plain.then(|| self.bounds[first] + (bytes.start - first * self.chunk_size))
    }
}

/// Unpacks one chunk of `size` bytes in the XPRESS format with Huffman codes
/// ([MS-XCA], "LZ77+Huffman"). Returns `None` when the chunk is damaged.
fn unpack_xpress(input: &[u8], size: usize) -> Option<Vec<u8>> {
    const SYMBOLS: usize = 512;
    const MAX_BITS: u32 = 15;

    // The chunk starts with the lengths of the codes, four bits for each
    // symbol. The codes follow from the lengths: shorter ones first, and
    // among those of one length the smaller symbols first.
    let lengths: Vec<u32> = input
        .get(..SYMBOLS / 2)?
        .iter()
        .flat_map(|byte| [u32::from(byte & 0xF), u32::from(byte >> 4)])
        .collect();
    // For every pattern of 15 bits: the symbol whose code it starts with.
    let mut symbols = Vec::with_capacity(1 << MAX_BITS);
    for bits in 1..=MAX_BITS {
        for (symbol, _) in lengths.iter().enumerate().filter(|(_, len)| **len == bits) {
            symbols.resize(symbols.len() + (1 << (MAX_BITS - bits)), symbol);
        }
    }
    if symbols.len() > 1 << MAX_BITS {
        return None;
    }

    // The bits come in words of 16 bits. The bytes of a long match length
    // lie between those words, where the next word would be read.
    let mut position = SYMBOLS / 2;
    let word = |position: &mut usize| {
        // A chunk may end in the middle of the last word.
        let low = input.get(*position).copied().unwrap_or(0);
        let high = input.get(*position + 1).copied().unwrap_or(0);
        *position += 2;
        u32::from(u16::from_le_bytes([low, high]))
    };
    let mut next = word(&mut position) << 16;
    next |= word(&mut position);
    let mut spare = 16i32;
    let mut take = |next: &mut u32, position: &mut usize, bits: u32| {
        let value = if bits == 0 { 0 } else { *next >> (32 - bits) };
        *next = next.checked_shl(bits).unwrap_or(0);
        spare -= bits as i32;
        if spare < 0 {
            *next |= word(position) << -spare;
            spare += 16;
        }
        value
    };

    let mut output = Vec::with_capacity(size);
    while output.len() < size {
        let symbol = *symbols.get((next >> (32 - MAX_BITS)) as usize)?;
        take(&mut next, &mut position, lengths[symbol]);
        let Some(code) = symbol.checked_sub(256) else {
            output.push(symbol as u8);
            continue;
        };

        // A match: the length, and how many bits the distance has.
        let mut length = code % 16;
        if length == 15 {
            length = usize::from(*input.get(position)?);
            position += 1;
            if length == 255 {
                let bytes = input.get(position..position + 2)?;
                length = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
                position += 2;
                length = length.checked_sub(15)?;
            }
            length += 15;
        }
        length += 3;
        let distance_bits = (code / 16) as u32;
        let distance =
            (1usize << distance_bits) + take(&mut next, &mut position, distance_bits) as usize;
        let from = output.len().checked_sub(distance)?;
        if length > size - output.len() {
            return None;
        }
        // The bytes can overlap, so they are copied one by one.
        for index in from..from + length {
            output.push(output[index]);
        }
    }
    Some(output)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text
            .bytes()
            .filter(u8::is_ascii_hexdigit)
            .map(|digit| (digit as char).to_digit(16).unwrap() as u8)
            .collect();
        digits
            .chunks(2)
            .map(|pair| pair[0] << 4 | pair[1])
            .collect()
    }

    /// Chunks that Windows packed (`RtlCompressBuffer` with the format
    /// XPRESS_HUFF), and what it packed.
    pub(crate) fn samples() -> Vec<(Vec<u8>, Vec<u8>)> {
        let text = (0..700usize)
            .map(|i| 97 + ((((i * i) >> 5) + (i >> 7)) % 23) as u8)
            .collect();
        let runs = (0..4096usize)
            .map(|i| match i {
                0..300 => 0x41,
                300..310 => i as u8,
                _ => 0,
            })
            .collect();
        let short = b"abcabcabcabcabcabc the end of the file, the end.".to_vec();
        let packed = include_str!("wof_samples.txt");
        let packed = packed.lines().filter(|line| !line.starts_with('#'));
        packed.map(hex).zip([text, runs, short]).collect()
    }

    /// The stream of a file with these chunks: the table that tells where
    /// every chunk but the first one starts, and the chunks.
    pub(crate) fn stream(chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut stream = Vec::new();
        let mut offset = 0u32;
        for chunk in &chunks[..chunks.len() - 1] {
            offset += chunk.len() as u32;
            stream.extend_from_slice(&offset.to_le_bytes());
        }
        stream.extend(chunks.concat());
        stream
    }

    #[test]
    fn chunks_that_windows_packed_are_unpacked() {
        let samples = samples();
        assert_eq!(samples.len(), 3);
        for (packed, content) in samples {
            assert_eq!(unpack_xpress(&packed, content.len()), Some(content));
        }
    }

    #[test]
    fn a_damaged_chunk_is_refused() {
        let (packed, content) = samples().swap_remove(0);
        // Too short for the table of code lengths.
        assert_eq!(unpack_xpress(&packed[..200], content.len()), None);
        // No symbol has a code.
        assert_eq!(unpack_xpress(&[0; 300], 16), None);
        // More codes than there can be.
        assert_eq!(unpack_xpress(&[0x11; 300], 16), None);
        // A match that starts before the content.
        let mut early = vec![0u8; 256];
        early[128] = 0x01;
        early.extend_from_slice(&[0; 8]);
        assert_eq!(unpack_xpress(&early, 16), None);
    }
}
