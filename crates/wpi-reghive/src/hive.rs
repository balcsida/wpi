//! The hive file as a whole: header, hive bins, cells and their allocation.
//!
//! A hive file starts with a header of 4096 bytes (the "base block"). The
//! rest is a row of hive bins, each a multiple of 4096 bytes long with a
//! header of 32 bytes. A bin is filled completely with cells: a 32-bit size
//! (negative while the cell is in use) followed by the content. Everything in
//! a hive refers to cells by their offset from the first bin.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{Read, Seek, SeekFrom, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use wpi_bytes::le;

use crate::{Error, Result};

/// Size of the header in front of the hive bins.
pub(crate) const BASE_BLOCK: usize = 0x1000;
/// The cell offset that stands for "no cell".
pub(crate) const NIL: u32 = u32::MAX;
pub(crate) const PAGE: u32 = 0x1000;
const BIN_HEADER: u32 = 0x20;
/// Cell offsets from here on name volatile cells, which exist only in the
/// memory of a running Windows. A file cannot hold more.
const MAX_LENGTH: u32 = 0x8000_0000;
/// 1 January 1970 as a Windows file time (100 ns units since 1601).
const UNIX_EPOCH_FILETIME: u64 = 116_444_736_000_000_000;

/// Offsets of the fields of the header.
mod header {
    pub const SEQUENCE_1: usize = 0x04;
    pub const SEQUENCE_2: usize = 0x08;
    pub const TIMESTAMP: usize = 0x0C;
    pub const MAJOR: usize = 0x14;
    pub const MINOR: usize = 0x18;
    pub const FILE_TYPE: usize = 0x1C;
    pub const FORMAT: usize = 0x20;
    pub const ROOT: usize = 0x24;
    pub const LENGTH: usize = 0x28;
    pub const CLUSTER: usize = 0x2C;
    pub const CHECKSUM: usize = 0x1FC;
}

/// A key of a hive: a handle that [`Hive`] hands out and takes back.
///
/// It is the offset of the key in the hive and stays valid for as long as the
/// key exists. A handle of a deleted key is refused in most cases, but can
/// come to name another key when the space of the old one is used again.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Key(pub(crate) u32);

impl Key {
    /// The offset of the key node, counted from the first hive bin.
    pub fn offset(self) -> u32 {
        self.0
    }
}

/// One bit per possible cell position.
#[derive(Clone, Default)]
pub(crate) struct Bitmap(Vec<u64>);

impl Bitmap {
    pub(crate) fn get(&self, offset: u32) -> bool {
        let index = (offset / 8) as usize;
        self.0
            .get(index / 64)
            .is_some_and(|word| (word >> (index % 64)) & 1 == 1)
    }

    pub(crate) fn set(&mut self, offset: u32, value: bool) {
        let index = (offset / 8) as usize;
        if index / 64 >= self.0.len() {
            if !value {
                return;
            }
            self.0.resize(index / 64 + 1, 0);
        }
        if let Some(word) = self.0.get_mut(index / 64) {
            if value {
                *word |= 1 << (index % 64);
            } else {
                *word &= !(1 << (index % 64));
            }
        }
    }

    /// The offsets whose bit is set, in rising order.
    pub(crate) fn offsets(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.iter().enumerate().flat_map(|(index, &word)| {
            (0..64u32)
                .filter(move |bit| (word >> bit) & 1 == 1)
                .map(move |bit| (index as u32 * 64 + bit) * 8)
        })
    }
}

#[derive(Clone, Copy)]
struct Bin {
    offset: u32,
    size: u32,
}

/// What has to be undone when an edit fails halfway.
#[derive(Clone)]
enum Undo {
    /// Bytes were overwritten. The old ones are the last `len` of the saved bytes.
    Bytes { at: usize, len: usize },
    /// An entry of the list of free cells changed.
    Free { offset: u32, old: Option<u32> },
    /// A cell was marked as in use or as free.
    Live { offset: u32, old: bool },
    /// A hive bin was added.
    Grow {
        data_len: usize,
        bins: usize,
        length: u32,
    },
}

#[derive(Clone, Default)]
struct Journal {
    steps: Vec<Undo>,
    saved: Vec<u8>,
}

/// A registry hive, held in memory as a whole.
///
/// Reading functions take a [`Key`] and return what the hive holds for it.
/// Editing functions change the bytes in memory; nothing reaches a file until
/// [`Hive::write_to`] or [`Hive::write_changes_to`] is called, or the bytes
/// are taken with [`Hive::into_bytes`]. An edit that fails leaves the hive as
/// it was before the call.
///
/// A hive that was not edited is given back byte for byte. The first edit
/// raises the two sequence numbers of the header by one, and every edit sets
/// the time stamp and the checksum of the header, so the bytes are a valid
/// hive after each call.
///
/// ```
/// use wpi_reghive::{Hive, ValueType};
///
/// let mut hive = Hive::create(5)?;
/// let key = hive.create_key(hive.root(), r"Software\Example")?;
/// hive.set_value(key, "Answer", ValueType::DWORD, &42u32.to_le_bytes())?;
///
/// let hive = Hive::from_bytes(hive.into_bytes())?;
/// let key = hive.open_key(hive.root(), r"software\example")?.expect("the key was created");
/// assert_eq!(hive.value(key, "answer")?.and_then(|value| value.as_u32()), Some(42));
/// # Ok::<(), wpi_reghive::Error>(())
/// ```
#[derive(Clone)]
pub struct Hive {
    data: Vec<u8>,
    /// Size of all hive bins together.
    length: u32,
    minor: u32,
    root: u32,
    bins: Vec<Bin>,
    /// The free cells: offset and size.
    free: BTreeMap<u32, u32>,
    /// Where cells in use start. A reference to any other place is refused,
    /// so a damaged hive cannot make one structure read into another.
    live: Bitmap,
    journal: Option<Journal>,
    /// The 4 KiB blocks of the file that differ from what was read.
    changed_pages: BTreeSet<usize>,
    sequence_raised: bool,
    fixed_time: Option<u64>,
    /// How many edits changed the hive since it was read or made.
    generation: u64,
}

impl fmt::Debug for Hive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hive")
            .field("version", &self.version())
            .field("length", &self.length)
            .field("root", &self.root)
            .field("modified", &self.is_modified())
            .finish_non_exhaustive()
    }
}

/// The position of a cell offset in the file.
fn position(offset: u32) -> usize {
    BASE_BLOCK + offset as usize
}

/// The size of a cell that holds `len` bytes: the size field in front and
/// rounded up to a multiple of eight.
fn cell_size_for(len: usize) -> Result<u32> {
    len.checked_add(4 + 7)
        .map(|size| (size & !7).max(8))
        .and_then(|size| u32::try_from(size).ok())
        .filter(|&size| size < MAX_LENGTH)
        .ok_or(Error::HiveFull)
}

/// The checksum of the header: all 32-bit words in front of it combined with
/// exclusive or. Windows never stores 0 or 0xFFFFFFFF.
fn header_xor(block: &[u8]) -> u32 {
    block
        .as_chunks::<4>()
        .0
        .iter()
        .take(header::CHECKSUM / 4)
        .fold(0, |sum, word| sum ^ u32::from_le_bytes(*word))
}

fn header_checksum(block: &[u8]) -> u32 {
    match header_xor(block) {
        0 => 1,
        u32::MAX => u32::MAX - 1,
        sum => sum,
    }
}

fn filetime_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(UNIX_EPOCH_FILETIME, |elapsed| {
            UNIX_EPOCH_FILETIME
                + elapsed.as_secs() * 10_000_000
                + u64::from(elapsed.subsec_nanos() / 100)
        })
}

struct Header {
    minor: u32,
    root: u32,
    length: u32,
}

impl Header {
    fn parse(block: &[u8]) -> Result<Header> {
        if block.len() < BASE_BLOCK {
            return Err(Error::Truncated {
                len: block.len() as u64,
                needed: BASE_BLOCK as u64,
            });
        }
        let mut found = [0u8; 4];
        found.copy_from_slice(wpi_bytes::slice(block, 0, 4)?);
        if &found != b"regf" {
            return Err(Error::BadSignature { found });
        }
        let stored = le::read_u32(block, header::CHECKSUM)?;
        let computed = header_checksum(block);
        if stored != computed {
            return Err(Error::BadChecksum { stored, computed });
        }
        let major = le::read_u32(block, header::MAJOR)?;
        let minor = le::read_u32(block, header::MINOR)?;
        if major != 1 || !(3..=6).contains(&minor) {
            return Err(Error::UnsupportedVersion { major, minor });
        }
        let file_type = le::read_u32(block, header::FILE_TYPE)?;
        if file_type != 0 {
            return Err(Error::NotPrimary(file_type));
        }
        let primary = le::read_u32(block, header::SEQUENCE_1)?;
        let secondary = le::read_u32(block, header::SEQUENCE_2)?;
        if primary != secondary {
            return Err(Error::Dirty { primary, secondary });
        }
        let length = le::read_u32(block, header::LENGTH)?;
        if length == 0 {
            return Err(Error::BadHeader("the hive has no hive bins"));
        }
        if !length.is_multiple_of(PAGE) || length > MAX_LENGTH {
            return Err(Error::BadHeader("the size of the hive bins is not valid"));
        }
        Ok(Header {
            minor,
            root: le::read_u32(block, header::ROOT)?,
            length,
        })
    }
}

/// Walks all hive bins and their cells.
fn scan(data: &[u8], length: u32) -> Result<(Vec<Bin>, BTreeMap<u32, u32>, Bitmap)> {
    let mut bins = Vec::new();
    let mut free = BTreeMap::new();
    let mut live = Bitmap::default();

    let mut offset = 0u32;
    while offset < length {
        let bin = wpi_bytes::slice(data, position(offset), BIN_HEADER as usize)?;
        if !bin.starts_with(b"hbin") {
            return Err(Error::corrupt(
                offset,
                "a hive bin does not start with \"hbin\"",
            ));
        }
        if le::read_u32(bin, 4)? != offset {
            return Err(Error::corrupt(
                offset,
                "a hive bin records another offset than its own",
            ));
        }
        let size = le::read_u32(bin, 8)?;
        if size == 0 || !size.is_multiple_of(PAGE) || size > length - offset {
            return Err(Error::corrupt(
                offset,
                "the size of a hive bin is not valid",
            ));
        }

        let end = offset + size;
        let mut cell = offset + BIN_HEADER;
        while cell < end {
            let raw = le::read_i32(data, position(cell))?;
            let cell_size = raw.unsigned_abs();
            if cell_size < 8 || !cell_size.is_multiple_of(8) || cell_size > end - cell {
                return Err(Error::corrupt(cell, "the size of a cell is not valid"));
            }
            if raw < 0 {
                live.set(cell, true);
            } else {
                free.insert(cell, cell_size);
            }
            cell += cell_size;
        }

        bins.push(Bin { offset, size });
        offset = end;
    }
    Ok((bins, free, live))
}

impl Hive {
    /// Takes the bytes of a hive file and checks its header, its hive bins
    /// and the chain of cells in every bin.
    ///
    /// Bytes behind the last hive bin are kept and given back unchanged.
    /// [`Hive::verify`] checks the keys and values as well.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        let header = Header::parse(&bytes)?;
        let needed = BASE_BLOCK as u64 + u64::from(header.length);
        if (bytes.len() as u64) < needed {
            return Err(Error::Truncated {
                len: bytes.len() as u64,
                needed,
            });
        }
        let (bins, free, live) = scan(&bytes, header.length)?;
        let hive = Hive {
            data: bytes,
            length: header.length,
            minor: header.minor,
            root: header.root,
            bins,
            free,
            live,
            journal: None,
            changed_pages: BTreeSet::new(),
            sequence_raised: false,
            fixed_time: None,
            generation: 0,
        };
        // Everything hangs off the root key, so a hive without one is of no use.
        hive.node(hive.root)?;
        Ok(hive)
    }

    /// Reads a hive from the start of a stream: the header, and as many bytes
    /// as the header says the hive bins take. What follows them in the stream
    /// is not read.
    pub fn read_from<R: Read + Seek>(stream: &mut R) -> Result<Self> {
        stream.seek(SeekFrom::Start(0))?;
        let mut data = Vec::new();
        stream
            .by_ref()
            .take(BASE_BLOCK as u64)
            .read_to_end(&mut data)?;
        let header = Header::parse(&data)?;
        // Read up to the size that the header names, without trusting it
        // with an allocation before the bytes are there.
        stream
            .by_ref()
            .take(u64::from(header.length))
            .read_to_end(&mut data)?;
        Self::from_bytes(data)
    }

    /// The bytes of the hive file.
    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    /// Gives up the hive for the bytes of its file.
    pub fn into_bytes(self) -> Vec<u8> {
        self.data
    }

    /// Writes the whole hive to the start of a stream.
    pub fn write_to<W: Write + Seek>(&self, stream: &mut W) -> Result<()> {
        stream.seek(SeekFrom::Start(0))?;
        stream.write_all(&self.data)?;
        stream.flush()?;
        Ok(())
    }

    /// Writes the 4 KiB blocks that changed since the hive was read, or since
    /// the last call of this function, to the stream that the hive was read
    /// from. Blocks are written in rising order and the header last, so that
    /// a file that grows does so without gaps and an interrupted write leaves
    /// the old header in place.
    ///
    /// This keeps the writes to a phone in mass storage mode small: setting
    /// one value touches the header and one or two blocks. The stream must
    /// hold what the hive was read from; for any other target use
    /// [`Hive::write_to`].
    pub fn write_changes_to<W: Write + Seek>(&mut self, stream: &mut W) -> Result<()> {
        let pages = self.changed_pages.iter().copied();
        for page in pages
            .clone()
            .filter(|&page| page != 0)
            .chain(pages.filter(|&page| page == 0))
        {
            let start = page * PAGE as usize;
            let end = (start + PAGE as usize).min(self.data.len());
            let Some(block) = self.data.get(start..end) else {
                continue;
            };
            stream.seek(SeekFrom::Start(start as u64))?;
            stream.write_all(block)?;
        }
        stream.flush()?;
        self.changed_pages.clear();
        // What is in the file now is a state of its own, so the next edit
        // starts a new one.
        self.sequence_raised = false;
        Ok(())
    }

    /// Whether the hive differs from what was read, or from what
    /// [`Hive::write_changes_to`] wrote last.
    pub fn is_modified(&self) -> bool {
        !self.changed_pages.is_empty()
    }

    /// The version of the hive format, such as `(1, 5)`.
    ///
    /// Versions 1.3 to 1.6 are read and written. From 1.4 on, values of more
    /// than 16344 bytes are stored in pieces; from 1.5 on, new lists of
    /// sub-keys carry name hashes.
    pub fn version(&self) -> (u32, u32) {
        (1, self.minor)
    }

    pub(crate) fn minor(&self) -> u32 {
        self.minor
    }

    /// The sequence number of the header. Windows raises it with every write
    /// of the hive; this crate raises it with the first edit after reading.
    pub fn sequence(&self) -> u32 {
        le::read_u32(&self.data, header::SEQUENCE_1).unwrap_or(0)
    }

    /// The time of the last write in the header, as a Windows file time (100
    /// ns units since 1601, UTC).
    pub fn timestamp(&self) -> u64 {
        le::read_u64(&self.data, header::TIMESTAMP).unwrap_or(0)
    }

    /// Sets the time that edits record in the header and in the keys they
    /// change, as a Windows file time. With `None`, the default, edits use
    /// the clock of the system.
    pub fn set_time(&mut self, filetime: Option<u64>) {
        self.fixed_time = filetime;
    }

    pub(crate) fn now(&self) -> u64 {
        self.fixed_time.unwrap_or_else(filetime_now)
    }

    /// The root key.
    pub fn root(&self) -> Key {
        Key(self.root)
    }

    /// A number that every edit that changes the hive raises.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn root_offset(&self) -> u32 {
        self.root
    }

    #[cfg(test)]
    pub(crate) fn length(&self) -> u32 {
        self.length
    }

    /// The offsets of all cells in use, in rising order.
    pub(crate) fn live_cells(&self) -> impl Iterator<Item = u32> + '_ {
        self.live.offsets()
    }

    pub(crate) fn free_bytes(&self) -> u64 {
        self.free.values().map(|&size| u64::from(size)).sum()
    }

    /// The size of a cell in use, with its size field.
    fn cell_size(&self, offset: u32) -> Result<u32> {
        if !offset.is_multiple_of(8) || offset >= self.length || !self.live.get(offset) {
            return Err(Error::corrupt(
                offset,
                "this is not the start of a cell in use",
            ));
        }
        Ok(le::read_i32(&self.data, position(offset))?.unsigned_abs())
    }

    /// The content of a cell in use.
    pub(crate) fn cell(&self, offset: u32) -> Result<&[u8]> {
        let size = self.cell_size(offset)? as usize;
        Ok(wpi_bytes::slice(
            &self.data,
            position(offset) + 4,
            size.saturating_sub(4),
        )?)
    }

    /// Whether `offset` is the start of a cell in use.
    pub(crate) fn is_cell(&self, offset: u32) -> bool {
        offset.is_multiple_of(8) && offset < self.length && self.live.get(offset)
    }

    /// Where the cells of the hive bin that holds `offset` start and end.
    fn bin_bounds(&self, offset: u32) -> Result<(u32, u32)> {
        let index = self.bins.partition_point(|bin| bin.offset <= offset);
        index
            .checked_sub(1)
            .and_then(|index| self.bins.get(index))
            .map(|bin| (bin.offset + BIN_HEADER, bin.offset + bin.size))
            .filter(|&(_, end)| offset < end)
            .ok_or(Error::corrupt(offset, "this offset lies in no hive bin"))
    }

    /// Overwrites bytes of the file. Every change of the file goes through
    /// here, so that it can be undone and is known as a change.
    fn write_at(&mut self, at: usize, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let target = wpi_bytes::slice_mut(&mut self.data, at, bytes.len())?;
        if let Some(journal) = &mut self.journal {
            journal.saved.extend_from_slice(target);
            journal.steps.push(Undo::Bytes {
                at,
                len: bytes.len(),
            });
        }
        target.copy_from_slice(bytes);
        let pages = at / PAGE as usize..=(at + bytes.len() - 1) / PAGE as usize;
        self.changed_pages.extend(pages);
        Ok(())
    }

    fn set_free(&mut self, offset: u32, size: Option<u32>) {
        let old = match size {
            Some(size) => self.free.insert(offset, size),
            None => self.free.remove(&offset),
        };
        if let Some(journal) = &mut self.journal {
            journal.steps.push(Undo::Free { offset, old });
        }
    }

    fn set_live(&mut self, offset: u32, live: bool) {
        let old = self.live.get(offset);
        self.live.set(offset, live);
        if let Some(journal) = &mut self.journal {
            journal.steps.push(Undo::Live { offset, old });
        }
    }

    /// Writes into the content of a cell in use.
    pub(crate) fn put(&mut self, cell: u32, at: usize, bytes: &[u8]) -> Result<()> {
        let capacity = self.capacity(cell)?;
        if at.checked_add(bytes.len()).is_none_or(|end| end > capacity) {
            return Err(Error::corrupt(cell, "a write does not fit into its cell"));
        }
        self.write_at(position(cell) + 4 + at, bytes)
    }

    pub(crate) fn put_u16(&mut self, cell: u32, at: usize, value: u16) -> Result<()> {
        self.put(cell, at, &value.to_le_bytes())
    }

    pub(crate) fn put_u32(&mut self, cell: u32, at: usize, value: u32) -> Result<()> {
        self.put(cell, at, &value.to_le_bytes())
    }

    pub(crate) fn put_u64(&mut self, cell: u32, at: usize, value: u64) -> Result<()> {
        self.put(cell, at, &value.to_le_bytes())
    }

    /// How many bytes the content of a cell can take.
    pub(crate) fn capacity(&self, cell: u32) -> Result<usize> {
        Ok(self.cell(cell)?.len())
    }

    /// Takes a cell for `len` bytes of content, filled with zeros. The first
    /// free cell that is large enough is used, and a hive bin is added when
    /// there is none.
    pub(crate) fn alloc(&mut self, len: usize) -> Result<u32> {
        let size = cell_size_for(len)?;
        let found = self
            .free
            .iter()
            .find(|&(_, &free)| free >= size)
            .map(|(&offset, &free)| (offset, free));
        let (offset, free) = match found {
            Some(found) => found,
            None => self.add_bin(size)?,
        };

        self.set_free(offset, None);
        let rest = free - size;
        if rest > 0 {
            self.set_free(offset + size, Some(rest));
            self.write_at(position(offset + size), &rest.cast_signed().to_le_bytes())?;
        }
        let mut cell = vec![0u8; size as usize];
        cell[..4].copy_from_slice(&(-size.cast_signed()).to_le_bytes());
        self.write_at(position(offset), &cell)?;
        self.set_live(offset, true);
        Ok(offset)
    }

    /// Appends a hive bin that can hold a cell of `size` bytes. Returns its
    /// one free cell.
    fn add_bin(&mut self, size: u32) -> Result<(u32, u32)> {
        let bin_size = (u64::from(size) + u64::from(BIN_HEADER)).next_multiple_of(u64::from(PAGE));
        let offset = self.length;
        let bin_size = u32::try_from(bin_size)
            .ok()
            .filter(|&bin_size| bin_size <= MAX_LENGTH - offset)
            .ok_or(Error::HiveFull)?;

        if let Some(journal) = &mut self.journal {
            journal.steps.push(Undo::Grow {
                data_len: self.data.len(),
                bins: self.bins.len(),
                length: self.length,
            });
        }
        let start = position(offset);
        let end = start + bin_size as usize;
        if self.data.len() < end {
            self.data.resize(end, 0);
        }
        let mut bin = vec![0u8; bin_size as usize];
        bin[..4].copy_from_slice(b"hbin");
        bin[4..8].copy_from_slice(&offset.to_le_bytes());
        bin[8..12].copy_from_slice(&bin_size.to_le_bytes());
        let free = bin_size - BIN_HEADER;
        bin[BIN_HEADER as usize..BIN_HEADER as usize + 4].copy_from_slice(&free.to_le_bytes());
        self.write_at(start, &bin)?;

        self.length = offset + bin_size;
        self.write_at(header::LENGTH, &self.length.to_le_bytes())?;
        self.bins.push(Bin {
            offset,
            size: bin_size,
        });
        self.set_free(offset + BIN_HEADER, Some(free));
        Ok((offset + BIN_HEADER, free))
    }

    /// Gives a cell back and joins it with free cells next to it in the same
    /// hive bin.
    pub(crate) fn release(&mut self, offset: u32) -> Result<()> {
        let size = self.cell_size(offset)?;
        let (first, end) = self.bin_bounds(offset)?;
        let mut start = offset;
        let mut total = size;

        let before = self
            .free
            .range(..offset)
            .next_back()
            .map(|(&before, &size)| (before, size));
        if let Some((before, before_size)) = before
            && before >= first
            && before + before_size == offset
        {
            self.set_free(before, None);
            start = before;
            total += before_size;
        }
        let after = offset + size;
        if after < end
            && let Some(&after_size) = self.free.get(&after)
        {
            self.set_free(after, None);
            total += after_size;
        }

        self.set_live(offset, false);
        self.set_free(start, Some(total));
        self.write_at(position(start), &total.cast_signed().to_le_bytes())
    }

    /// Cuts a cell down to what `len` bytes of content need and frees the
    /// rest.
    pub(crate) fn trim(&mut self, offset: u32, len: usize) -> Result<()> {
        let size = self.cell_size(offset)?;
        let wanted = cell_size_for(len)?;
        if wanted >= size {
            return Ok(());
        }
        let (_, end) = self.bin_bounds(offset)?;
        let tail = offset + wanted;
        let mut tail_size = size - wanted;
        let after = offset + size;
        if after < end
            && let Some(&after_size) = self.free.get(&after)
        {
            self.set_free(after, None);
            tail_size += after_size;
        }
        self.write_at(position(offset), &(-wanted.cast_signed()).to_le_bytes())?;
        self.write_at(position(tail), &tail_size.cast_signed().to_le_bytes())?;
        self.set_free(tail, Some(tail_size));
        Ok(())
    }

    /// Runs an edit so that it happens as a whole or not at all, and brings
    /// the header up to date when it changed something.
    pub(crate) fn transact<T>(&mut self, edit: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.journal.is_some() {
            // Part of an edit that is already running.
            return edit(self);
        }
        self.journal = Some(Journal::default());
        let result = edit(self);
        let journal = self.journal.take().unwrap_or_default();
        match result {
            Ok(value) => {
                if !journal.steps.is_empty() {
                    self.stamp()?;
                }
                Ok(value)
            }
            Err(error) => {
                self.roll_back(journal);
                Err(error)
            }
        }
    }

    fn roll_back(&mut self, journal: Journal) {
        let mut saved = journal.saved;
        for step in journal.steps.into_iter().rev() {
            match step {
                Undo::Bytes { at, len } => {
                    let from = saved.len().saturating_sub(len);
                    if let (Some(target), Some(old)) =
                        (self.data.get_mut(at..at + len), saved.get(from..))
                        && target.len() == old.len()
                    {
                        target.copy_from_slice(old);
                    }
                    saved.truncate(from);
                }
                Undo::Free { offset, old } => {
                    match old {
                        Some(size) => self.free.insert(offset, size),
                        None => self.free.remove(&offset),
                    };
                }
                Undo::Live { offset, old } => self.live.set(offset, old),
                Undo::Grow {
                    data_len,
                    bins,
                    length,
                } => {
                    self.data.truncate(data_len);
                    self.bins.truncate(bins);
                    self.length = length;
                }
            }
        }
    }

    /// Brings the header up to date after a change: sequence numbers, time
    /// stamp and checksum.
    fn stamp(&mut self) -> Result<()> {
        self.generation += 1;
        if !self.sequence_raised {
            let sequence = self.sequence().wrapping_add(1);
            self.write_at(header::SEQUENCE_1, &sequence.to_le_bytes())?;
            self.write_at(header::SEQUENCE_2, &sequence.to_le_bytes())?;
            self.sequence_raised = true;
        }
        let mut time = self.now();
        loop {
            self.write_at(header::TIMESTAMP, &time.to_le_bytes())?;
            // Windows stores 1 for a sum of 0 and 0xFFFFFFFE for 0xFFFFFFFF.
            // DiscUtils does not know that and would refuse the hive, so
            // such a sum is avoided by moving the time by 100 ns.
            let sum = header_xor(&self.data);
            if sum != 0 && sum != u32::MAX {
                return self.write_at(header::CHECKSUM, &sum.to_le_bytes());
            }
            time = time.wrapping_add(1);
        }
    }

    /// The bytes of an empty hive of format 1.`minor`: a header and one hive
    /// bin that is one free cell.
    pub(crate) fn blank(minor: u32) -> Result<Self> {
        if !(3..=6).contains(&minor) {
            return Err(Error::UnsupportedVersion { major: 1, minor });
        }
        let mut data = vec![0u8; BASE_BLOCK + PAGE as usize];
        data[..4].copy_from_slice(b"regf");
        le::write_u32(&mut data, header::SEQUENCE_1, 1)?;
        le::write_u32(&mut data, header::SEQUENCE_2, 1)?;
        le::write_u32(&mut data, header::MAJOR, 1)?;
        le::write_u32(&mut data, header::MINOR, minor)?;
        le::write_u32(&mut data, header::FILE_TYPE, 0)?;
        le::write_u32(&mut data, header::FORMAT, 1)?;
        le::write_u32(&mut data, header::ROOT, BIN_HEADER)?;
        le::write_u32(&mut data, header::LENGTH, PAGE)?;
        le::write_u32(&mut data, header::CLUSTER, 1)?;
        data[BASE_BLOCK..BASE_BLOCK + 4].copy_from_slice(b"hbin");
        le::write_u32(&mut data, BASE_BLOCK + 8, PAGE)?;
        le::write_u32(&mut data, position(BIN_HEADER), PAGE - BIN_HEADER)?;

        let (bins, free, live) = scan(&data, PAGE)?;
        let mut hive = Hive {
            data,
            length: PAGE,
            minor,
            root: BIN_HEADER,
            bins,
            free,
            live,
            journal: None,
            // Nothing of a new hive is in any file yet.
            changed_pages: BTreeSet::from([0, 1]),
            // And its first state is number one.
            sequence_raised: true,
            fixed_time: None,
            generation: 0,
        };
        hive.stamp()?;
        Ok(hive)
    }

    /// Records the root key of a hive that is being built.
    pub(crate) fn set_root(&mut self, root: u32) -> Result<()> {
        self.root = root;
        self.write_at(header::ROOT, &root.to_le_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_sizes_include_the_size_field_and_are_multiples_of_eight() {
        assert_eq!(cell_size_for(0).unwrap(), 8);
        assert_eq!(cell_size_for(4).unwrap(), 8);
        assert_eq!(cell_size_for(5).unwrap(), 16);
        assert_eq!(cell_size_for(12).unwrap(), 16);
        assert_eq!(cell_size_for(13).unwrap(), 24);
        assert!(matches!(cell_size_for(usize::MAX), Err(Error::HiveFull)));
        assert!(matches!(cell_size_for(0x8000_0000), Err(Error::HiveFull)));
    }

    #[test]
    fn the_checksum_avoids_the_two_values_windows_never_stores() {
        let mut block = vec![0u8; BASE_BLOCK];
        assert_eq!(header_checksum(&block), 1);
        block[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(header_checksum(&block), u32::MAX - 1);
        block[4..8].copy_from_slice(&0x1234u32.to_le_bytes());
        assert_eq!(header_checksum(&block), !0x1234);
        // The checksum field itself and what follows it do not count.
        block[header::CHECKSUM..].fill(0xFF);
        assert_eq!(header_checksum(&block), !0x1234);
    }

    #[test]
    fn the_bitmap_grows_on_demand() {
        let mut bitmap = Bitmap::default();
        assert!(!bitmap.get(0x20));
        bitmap.set(0x4000, false);
        assert!(bitmap.0.is_empty());
        bitmap.set(0x20, true);
        bitmap.set(0x4000, true);
        assert!(bitmap.get(0x20) && bitmap.get(0x4000) && !bitmap.get(0x28));
        assert_eq!(bitmap.offsets().collect::<Vec<_>>(), [0x20, 0x4000]);
        bitmap.set(0x20, false);
        assert_eq!(bitmap.offsets().collect::<Vec<_>>(), [0x4000]);
    }

    #[test]
    fn cells_are_taken_split_joined_and_trimmed() {
        let mut hive = Hive::blank(5).unwrap();
        let free_at_start = hive.free_bytes();
        assert_eq!(free_at_start, u64::from(PAGE - BIN_HEADER));

        let a = hive.alloc(12).unwrap();
        let b = hive.alloc(100).unwrap();
        let c = hive.alloc(4).unwrap();
        assert_eq!((a, b, c), (0x20, 0x30, 0x98));
        assert_eq!(hive.capacity(a).unwrap(), 12);
        assert_eq!(hive.capacity(b).unwrap(), 100);
        assert_eq!(hive.capacity(c).unwrap(), 4);
        assert_eq!(hive.free_bytes(), free_at_start - 16 - 104 - 8);

        // A freed cell is used again, and what is left of it stays free.
        hive.put(b, 0, &[0xAA; 100]).unwrap();
        hive.release(b).unwrap();
        assert!(hive.cell(b).is_err());
        let d = hive.alloc(20).unwrap();
        assert_eq!(d, b);
        assert_eq!(hive.cell(d).unwrap(), [0u8; 20]);
        assert_eq!(hive.free.get(&(b + 24)), Some(&80));

        // Trimming frees the tail and joins it with the free cell behind it.
        hive.trim(d, 4).unwrap();
        assert_eq!(hive.capacity(d).unwrap(), 4);
        assert_eq!(hive.free.get(&(b + 8)), Some(&96));

        // Freeing joins with the free cells on both sides.
        hive.release(d).unwrap();
        assert_eq!(hive.free.get(&b), Some(&104));
        hive.release(c).unwrap();
        hive.release(a).unwrap();
        assert_eq!(hive.free.len(), 1);
        assert_eq!(hive.free_bytes(), free_at_start);
        assert_eq!(hive.live_cells().count(), 0);

        // The bytes are a hive whose cells add up again.
        let (bins, free, _) = scan(hive.as_bytes(), hive.length()).unwrap();
        assert_eq!(bins.len(), 1);
        assert_eq!(free, hive.free);
    }

    #[test]
    fn a_cell_that_fits_nowhere_gets_a_hive_bin_of_its_own() {
        let mut hive = Hive::blank(5).unwrap();
        let small = hive.alloc(4000).unwrap();
        let large = hive.alloc(10_000).unwrap();
        assert_eq!(small, 0x20);
        assert_eq!(large, PAGE + BIN_HEADER);
        assert_eq!(hive.length(), PAGE + 3 * PAGE);
        assert_eq!(hive.as_bytes().len(), BASE_BLOCK + 4 * PAGE as usize);
        assert_eq!(
            le::read_u32(hive.as_bytes(), header::LENGTH).unwrap(),
            4 * PAGE
        );

        // Free cells of different hive bins are not joined.
        let tail = hive.alloc(52).unwrap();
        assert_eq!(tail, 0x20 + 4008);
        hive.release(tail).unwrap();
        hive.release(large).unwrap();
        assert_eq!(hive.free.len(), 2);

        let (bins, free, _) = scan(hive.as_bytes(), hive.length()).unwrap();
        assert_eq!(bins.len(), 2);
        assert_eq!(free, hive.free);
    }

    #[test]
    fn a_failed_edit_is_undone() {
        let mut hive = Hive::blank(5).unwrap();
        hive.set_time(Some(1234));
        let kept = hive.alloc(40).unwrap();
        hive.put(kept, 0, b"kept").unwrap();
        let before = hive.as_bytes().to_vec();
        let free_before = hive.free.clone();

        let result: Result<()> = hive.transact(|hive| {
            let cell = hive.alloc(100)?;
            hive.put(cell, 0, &[1; 100])?;
            hive.put(kept, 0, b"gone")?;
            hive.release(kept)?;
            hive.alloc(50_000)?;
            Err(Error::RootKey)
        });
        assert!(matches!(result, Err(Error::RootKey)));
        assert_eq!(hive.as_bytes(), before);
        assert_eq!(hive.free, free_before);
        assert_eq!(hive.cell(kept).unwrap()[..4], *b"kept");
        assert_eq!(hive.bins.len(), 1);
        assert_eq!(hive.length(), PAGE);
    }

    #[test]
    fn an_edit_raises_the_sequence_once_and_sets_time_and_checksum() {
        let mut hive = Hive::blank(5).unwrap();
        assert_eq!(hive.sequence(), 1);
        let first = hive.alloc(4000).unwrap();
        hive.alloc(4000).unwrap();
        let mut file = std::io::Cursor::new(Vec::new());
        hive.write_changes_to(&mut file).unwrap();
        assert!(!hive.is_modified());
        assert_eq!(file.get_ref(), hive.as_bytes());

        hive.set_time(Some(0x01D0_30AF_3578_5AA1));
        hive.transact(|hive| hive.put(first, 0, b"one")).unwrap();
        hive.transact(|hive| hive.put(first, 0, b"two")).unwrap();
        assert_eq!(hive.sequence(), 2);
        assert_eq!(hive.timestamp(), 0x01D0_30AF_3578_5AA1);
        assert!(hive.is_modified());
        let bytes = hive.as_bytes();
        assert_eq!(
            le::read_u32(bytes, header::CHECKSUM).unwrap(),
            header_checksum(bytes)
        );
        assert_eq!(le::read_u32(bytes, header::SEQUENCE_2).unwrap(), 2);

        // Only the blocks that changed are written: the header and the first
        // hive bin, not the second, where the file is made to differ.
        let untouched = BASE_BLOCK + PAGE as usize + 0x800;
        file.get_mut()[untouched] ^= 0xFF;
        hive.write_changes_to(&mut file).unwrap();
        assert_ne!(file.get_ref()[untouched], hive.as_bytes()[untouched]);
        file.get_mut()[untouched] ^= 0xFF;
        assert_eq!(file.get_ref(), hive.as_bytes());

        // What was written is a state of its own: the next edit is a new one.
        hive.transact(|hive| hive.put(first, 0, b"three")).unwrap();
        assert_eq!(hive.sequence(), 3);

        // An edit that changes nothing leaves the header alone.
        hive.write_changes_to(&mut file).unwrap();
        hive.transact(|_| Ok(())).unwrap();
        assert!(!hive.is_modified());
        assert_eq!(hive.sequence(), 3);
    }
}
