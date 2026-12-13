//! What the two methods send, as plain data: one [`Command`] for every call
//! of `LumiaFlashAppModel` the C# makes.

use crate::payload::{FlashPart, chunk_of};
use crate::{Error, Result};

/// One call of `LumiaFlashAppModel` that sends data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `SendFfuHeaderV1(header, options)`.
    SendFfuHeaderV1 {
        /// The header bytes.
        header: Vec<u8>,
        /// The options byte (see [`crate::flash_options`]).
        options: u8,
    },
    /// `SendFfuHeaderV2(total_header_length, offset, data, options)`.
    SendFfuHeaderV2 {
        /// The size the flash app is told the whole header has.
        total_header_length: u32,
        /// Where `data` goes in that header.
        offset: u32,
        /// The bytes of this part.
        data: Vec<u8>,
        /// The options byte (see [`crate::flash_options`]).
        options: u8,
    },
    /// `SendFfuPayloadV2(data, progress, 0)`, with `length` bytes of the
    /// reference FFU file from `file_offset` as data. Only the full flash of
    /// the older method sends this; the caller reads the bytes from the file.
    SendFullFlashPayload {
        /// Offset in the FFU file.
        file_offset: u64,
        /// Number of bytes.
        length: u32,
        /// The progress value (the byte at 8 of the request).
        progress: i32,
    },
    /// `SendFfuPayloadV1(data, progress)`.
    SendFfuPayloadV1 {
        /// The data.
        data: PayloadData,
        /// The progress value; the request carries its low byte.
        progress: i32,
        /// What the C# counts as done once this is sent (`DestinationChunkIndex`).
        chunks_done: u32,
    },
    /// `SendFfuPayloadV2(data, progress)`.
    SendFfuPayloadV2 {
        /// The data.
        data: PayloadData,
        /// The progress value; the request carries its low byte.
        progress: i32,
        /// What the C# counts as done once this is sent (`DestinationChunkIndex`
        /// for the older method, the number of payloads for the newer one).
        chunks_done: u32,
    },
}

/// The data of a payload command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadData {
    /// Bytes that are known already (the chunk with the partition table).
    Bytes(Vec<u8>),
    /// A buffer of `len` bytes, zero but for chunks of the parts.
    Chunks(ChunkBuffer),
}

impl PayloadData {
    /// Length of the data.
    pub fn len(&self) -> usize {
        match self {
            PayloadData::Bytes(bytes) => bytes.len(),
            PayloadData::Chunks(buffer) => buffer.len,
        }
    }

    /// Whether the data is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The bytes to send, read from the parts where needed.
    pub fn assemble(&self, parts: &[FlashPart<'_>]) -> Result<Vec<u8>> {
        match self {
            PayloadData::Bytes(bytes) => Ok(bytes.clone()),
            PayloadData::Chunks(buffer) => buffer.assemble(parts),
        }
    }
}

/// A payload buffer as the C# fills it: `len` zero bytes with chunks of the
/// parts copied in. Kept as a description, so that a plan for gigabytes of
/// data does not hold the data twice.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChunkBuffer {
    /// Size of the buffer.
    pub len: usize,
    /// The chunks in it, in the order they were copied.
    pub pieces: Vec<Piece>,
}

/// A chunk of a part, copied into a [`ChunkBuffer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    /// Offset in the buffer.
    pub at: usize,
    /// Index of the part.
    pub part: u32,
    /// Offset in the part.
    pub offset: u64,
    /// Number of bytes.
    pub len: u32,
}

impl ChunkBuffer {
    /// A buffer of `len` zero bytes.
    pub fn zeroed(len: usize) -> Self {
        Self {
            len,
            pieces: Vec::new(),
        }
    }

    /// `new byte[len]` followed by `BlockCopy(old, 0, new, 0, keep)`.
    pub(crate) fn resized(&self, len: usize, keep: usize) -> Self {
        let pieces = self
            .pieces
            .iter()
            .filter_map(|piece| {
                let end = (piece.at + piece.len as usize).min(keep);
                (end > piece.at).then(|| Piece {
                    len: (end - piece.at) as u32,
                    ..*piece
                })
            })
            .collect();
        Self { len, pieces }
    }

    /// Copies a chunk of a part in at `at`. Fails where `Stream.Read` into
    /// the C# buffer would.
    pub(crate) fn put(&mut self, at: usize, part: u32, offset: u64, len: u32) -> Result<()> {
        if at as u64 + u64::from(len) > self.len as u64 {
            return Err(Error::range(
                "chunk into a payload buffer",
                at as u64,
                u64::from(len),
                self.len,
            ));
        }
        self.pieces.push(Piece {
            at,
            part,
            offset,
            len,
        });
        Ok(())
    }

    /// The bytes of the buffer.
    pub fn assemble(&self, parts: &[FlashPart<'_>]) -> Result<Vec<u8>> {
        let mut bytes = vec![0u8; self.len];
        for piece in &self.pieces {
            let chunk = chunk_of(parts, piece.part, piece.offset, piece.len)?;
            bytes[piece.at..piece.at + piece.len as usize].copy_from_slice(chunk);
        }
        Ok(bytes)
    }
}
