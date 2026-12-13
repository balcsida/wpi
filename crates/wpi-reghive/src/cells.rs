//! The cells that make up the tree: key nodes, lists of sub-keys, values and
//! their data, security descriptors.
//!
//! Everything here reads. Nothing is trusted: an offset has to name a cell in
//! use, a cell has to start with the right signature and has to be long
//! enough for what its fields claim.

use wpi_bytes::le;

use crate::hive::{Hive, NIL};
use crate::names::{self, StoredName};
use crate::{Error, Result};

/// A value of up to this many bytes is stored in one cell. From format 1.4
/// on, a larger one is cut into pieces of this size.
pub(crate) const BIG_DATA_PIECE: usize = 16344;
/// The longest name of a key, in UTF-16 code units.
pub(crate) const MAX_KEY_NAME: usize = 256;
/// The longest name of a value, in UTF-16 code units.
pub(crate) const MAX_VALUE_NAME: usize = 16383;

/// Field offsets of a key node (`nk`).
pub(crate) mod nk {
    pub const FLAGS: usize = 0x02;
    pub const WRITTEN: usize = 0x04;
    pub const PARENT: usize = 0x10;
    pub const SUBKEYS: usize = 0x14;
    pub const SUBKEY_LIST: usize = 0x1C;
    pub const VOLATILE_SUBKEY_LIST: usize = 0x20;
    pub const VALUES: usize = 0x24;
    pub const VALUE_LIST: usize = 0x28;
    pub const SECURITY: usize = 0x2C;
    pub const CLASS: usize = 0x30;
    /// Only the lower half: Windows keeps flags in the upper one.
    pub const MAX_NAME: usize = 0x34;
    pub const MAX_CLASS: usize = 0x38;
    pub const MAX_VALUE_NAME: usize = 0x3C;
    pub const MAX_VALUE_DATA: usize = 0x40;
    pub const NAME_LEN: usize = 0x48;
    pub const CLASS_LEN: usize = 0x4A;
    pub const NAME: usize = 0x4C;

    /// The name is stored with one byte per character.
    pub const FLAG_COMPRESSED_NAME: u16 = 0x0020;
    /// The key is the root of a hive.
    pub const FLAG_HIVE_ENTRY: u16 = 0x0004;
    /// The key cannot be deleted.
    pub const FLAG_NO_DELETE: u16 = 0x0008;
}

/// Field offsets of a value (`vk`).
pub(crate) mod vk {
    pub const NAME_LEN: usize = 0x02;
    pub const DATA_LEN: usize = 0x04;
    pub const DATA: usize = 0x08;
    pub const TYPE: usize = 0x0C;
    pub const FLAGS: usize = 0x10;
    pub const NAME: usize = 0x14;

    /// The name is stored with one byte per character.
    pub const FLAG_COMPRESSED_NAME: u16 = 0x0001;
    /// Set in the length when the data lies in the offset field itself.
    pub const INLINE: u32 = 0x8000_0000;
}

/// Field offsets of a security descriptor (`sk`).
pub(crate) mod sk {
    pub const NEXT: usize = 0x04;
    pub const PREVIOUS: usize = 0x08;
    pub const REFERENCES: usize = 0x0C;
    pub const DESCRIPTOR_LEN: usize = 0x10;
    pub const DESCRIPTOR: usize = 0x14;
}

/// The fields of a key node.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Node<'a> {
    pub flags: u16,
    pub written: u64,
    pub parent: u32,
    pub subkeys: u32,
    pub subkey_list: u32,
    pub values: u32,
    pub value_list: u32,
    pub security: u32,
    pub class: u32,
    pub class_len: u16,
    pub max_name: u32,
    pub max_value_name: u32,
    pub max_value_data: u32,
    pub name: StoredName<'a>,
}

/// The kinds of cells that list the sub-keys of a key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ListKind {
    /// `li`: offsets of keys.
    Index,
    /// `lf`: offsets of keys, each with the first four characters of the name.
    Fast,
    /// `lh`: offsets of keys, each with a hash of the name.
    Hash,
    /// `ri`: offsets of lists of the other kinds, for keys with many sub-keys.
    Root,
}

impl ListKind {
    fn from_signature(signature: &[u8]) -> Option<ListKind> {
        match signature {
            b"li" => Some(ListKind::Index),
            b"lf" => Some(ListKind::Fast),
            b"lh" => Some(ListKind::Hash),
            b"ri" => Some(ListKind::Root),
            _ => None,
        }
    }

    pub(crate) fn signature(self) -> [u8; 2] {
        match self {
            ListKind::Index => *b"li",
            ListKind::Fast => *b"lf",
            ListKind::Hash => *b"lh",
            ListKind::Root => *b"ri",
        }
    }

    pub(crate) fn entry_size(self) -> usize {
        match self {
            ListKind::Index | ListKind::Root => 4,
            ListKind::Fast | ListKind::Hash => 8,
        }
    }

    /// How many entries Windows lets a list reach before it spreads the
    /// sub-keys over several lists: as many as fit into one hive bin of 4
    /// KiB.
    pub(crate) fn full_at(self) -> usize {
        (0x1000 - 0x20 - 4 - 4) / self.entry_size()
    }

    /// Whether Windows finds a key with this name through an entry with this
    /// second half.
    pub(crate) fn accepts(self, hint: [u8; 4], name: impl Iterator<Item = u16>) -> bool {
        match self {
            ListKind::Index | ListKind::Root => true,
            ListKind::Fast => names::hint_fits(hint, name),
            ListKind::Hash => names::hash(name).to_le_bytes() == hint,
        }
    }

    /// The second half of an entry for a key with this name.
    pub(crate) fn hint(self, name: impl Iterator<Item = u16>) -> Option<[u8; 4]> {
        match self {
            ListKind::Index | ListKind::Root => None,
            ListKind::Fast => Some(names::hint(name)),
            ListKind::Hash => Some(names::hash(name).to_le_bytes()),
        }
    }
}

/// A list of sub-keys.
#[derive(Clone, Copy, Debug)]
pub(crate) struct List<'a> {
    pub kind: ListKind,
    pub count: usize,
    /// The entries, `count` times the entry size of the kind.
    pub entries: &'a [u8],
}

impl List<'_> {
    /// The cell that entry `index` refers to.
    pub(crate) fn target(&self, index: usize) -> Result<u32> {
        Ok(le::read_u32(self.entries, index * self.kind.entry_size())?)
    }

    /// The hint or hash of entry `index` of a fast or hash leaf.
    pub(crate) fn hint(&self, index: usize) -> Result<[u8; 4]> {
        let bytes = wpi_bytes::slice(self.entries, index * self.kind.entry_size() + 4, 4)?;
        let mut hint = [0u8; 4];
        hint.copy_from_slice(bytes);
        Ok(hint)
    }

    pub(crate) fn targets(&self) -> impl Iterator<Item = u32> + '_ {
        self.entries
            .chunks_exact(self.kind.entry_size())
            .filter_map(|entry| entry.first_chunk::<4>())
            .map(|target| u32::from_le_bytes(*target))
    }
}

/// The fields of a value.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ValueCell<'a> {
    pub name: StoredName<'a>,
    /// The length as stored, with the bit for inline data.
    pub data_len: u32,
    pub data: u32,
    pub value_type: u32,
}

/// Where the data of a value lies.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Storage {
    /// Up to four bytes in the offset field of the value.
    Inline([u8; 4], usize),
    /// No data and no cell.
    Empty,
    /// One cell. The length can be zero.
    Cell(u32, usize),
    /// A `db` cell that names a list of cells with one piece each.
    Big {
        header: u32,
        list: u32,
        pieces: Vec<u32>,
        len: usize,
    },
}

impl Hive {
    /// The key node at `offset`.
    pub(crate) fn node(&self, offset: u32) -> Result<Node<'_>> {
        let cell = self.cell(offset)?;
        if cell.len() < nk::NAME || !cell.starts_with(b"nk") {
            return Err(Error::corrupt(offset, "this is not a key"));
        }
        let flags = le::read_u16(cell, nk::FLAGS)?;
        let name_len = usize::from(le::read_u16(cell, nk::NAME_LEN)?);
        let name = cell
            .get(nk::NAME..nk::NAME + name_len)
            .ok_or(Error::corrupt(offset, "the name of the key is cut off"))?;
        Ok(Node {
            flags,
            written: le::read_u64(cell, nk::WRITTEN)?,
            parent: le::read_u32(cell, nk::PARENT)?,
            subkeys: le::read_u32(cell, nk::SUBKEYS)?,
            subkey_list: le::read_u32(cell, nk::SUBKEY_LIST)?,
            values: le::read_u32(cell, nk::VALUES)?,
            value_list: le::read_u32(cell, nk::VALUE_LIST)?,
            security: le::read_u32(cell, nk::SECURITY)?,
            class: le::read_u32(cell, nk::CLASS)?,
            class_len: le::read_u16(cell, nk::CLASS_LEN)?,
            max_name: le::read_u32(cell, nk::MAX_NAME)?,
            max_value_name: le::read_u32(cell, nk::MAX_VALUE_NAME)?,
            max_value_data: le::read_u32(cell, nk::MAX_VALUE_DATA)?,
            name: StoredName::new(name, flags & nk::FLAG_COMPRESSED_NAME != 0),
        })
    }

    /// The list of sub-keys at `offset`.
    pub(crate) fn list(&self, offset: u32) -> Result<List<'_>> {
        let cell = self.cell(offset)?;
        let kind = cell
            .get(..2)
            .and_then(ListKind::from_signature)
            .ok_or(Error::corrupt(offset, "this is not a list of sub-keys"))?;
        let count = usize::from(le::read_u16(cell, 2)?);
        let entries = cell
            .get(4..4 + count * kind.entry_size())
            .ok_or(Error::corrupt(offset, "the list of sub-keys is cut off"))?;
        Ok(List {
            kind,
            count,
            entries,
        })
    }

    /// The lists that hold the sub-keys of a key: the list of lists, if the
    /// key has one, and the lists of keys in their order.
    pub(crate) fn leaves(&self, node: &Node<'_>) -> Result<(Option<u32>, Vec<u32>)> {
        if node.subkeys == 0 {
            // Windows clears the reference with the last sub-key; other
            // software leaves an empty list behind.
            return Ok((None, Vec::new()));
        }
        let top = self.list(node.subkey_list)?;
        if top.kind != ListKind::Root {
            return Ok((None, vec![node.subkey_list]));
        }
        let leaves: Vec<u32> = top.targets().collect();
        for &leaf in &leaves {
            if self.list(leaf)?.kind == ListKind::Root {
                return Err(Error::corrupt(
                    leaf,
                    "a list of lists of sub-keys holds another one",
                ));
            }
        }
        Ok((Some(node.subkey_list), leaves))
    }

    /// The sub-keys of a key, in the order of its lists.
    pub(crate) fn subkey_offsets(&self, node: &Node<'_>) -> Result<Vec<u32>> {
        let (_, leaves) = self.leaves(node)?;
        let mut keys = Vec::new();
        for leaf in leaves {
            keys.extend(self.list(leaf)?.targets());
        }
        Ok(keys)
    }

    /// The sub-key with this name, compared the way the registry does.
    ///
    /// Every sub-key is looked at, without relying on the order of the lists
    /// or on their hashes, so that a key is found in a hive that another
    /// program left unsorted.
    pub(crate) fn find_subkey(&self, node: &Node<'_>, name: &[u16]) -> Result<Option<u32>> {
        for key in self.subkey_offsets(node)? {
            if names::same(self.node(key)?.name.units(), name.iter().copied()) {
                return Ok(Some(key));
            }
        }
        Ok(None)
    }

    /// The values of a key, in the order of its list.
    pub(crate) fn value_offsets(&self, node: &Node<'_>) -> Result<Vec<u32>> {
        if node.values == 0 {
            return Ok(Vec::new());
        }
        let list = self.cell(node.value_list)?;
        let count = usize::try_from(node.values).unwrap_or(usize::MAX);
        let entries =
            count
                .checked_mul(4)
                .and_then(|len| list.get(..len))
                .ok_or(Error::corrupt(
                    node.value_list,
                    "the list of values is shorter than the number of values",
                ))?;
        Ok(entries
            .as_chunks::<4>()
            .0
            .iter()
            .map(|entry| u32::from_le_bytes(*entry))
            .collect())
    }

    /// The value at `offset`.
    pub(crate) fn value_cell(&self, offset: u32) -> Result<ValueCell<'_>> {
        let cell = self.cell(offset)?;
        if cell.len() < vk::NAME || !cell.starts_with(b"vk") {
            return Err(Error::corrupt(offset, "this is not a value"));
        }
        let name_len = usize::from(le::read_u16(cell, vk::NAME_LEN)?);
        let flags = le::read_u16(cell, vk::FLAGS)?;
        let name = cell
            .get(vk::NAME..vk::NAME + name_len)
            .ok_or(Error::corrupt(offset, "the name of the value is cut off"))?;
        Ok(ValueCell {
            name: StoredName::new(name, flags & vk::FLAG_COMPRESSED_NAME != 0),
            data_len: le::read_u32(cell, vk::DATA_LEN)?,
            data: le::read_u32(cell, vk::DATA)?,
            value_type: le::read_u32(cell, vk::TYPE)?,
        })
    }

    /// Whether a value of `len` bytes is stored in pieces in this hive.
    pub(crate) fn is_big(&self, len: usize) -> bool {
        self.minor() >= 4 && len > BIG_DATA_PIECE
    }

    /// Finds the cells that hold the data of the value at `offset`.
    pub(crate) fn storage(&self, offset: u32, value: &ValueCell<'_>) -> Result<Storage> {
        if value.data_len & vk::INLINE != 0 {
            let len = (value.data_len & !vk::INLINE) as usize;
            if len > 4 {
                return Err(Error::corrupt(
                    offset,
                    "more than four bytes of data are said to lie in the value itself",
                ));
            }
            return Ok(Storage::Inline(value.data.to_le_bytes(), len));
        }
        let len = value.data_len as usize;
        if len == 0 {
            // DiscUtils gives even an empty value a cell.
            return Ok(if self.is_cell(value.data) {
                Storage::Cell(value.data, 0)
            } else {
                Storage::Empty
            });
        }
        if value.data == NIL {
            return Err(Error::corrupt(offset, "the value has a length but no data"));
        }
        let cell = self.cell(value.data)?;
        // DiscUtils does not know the pieces and puts data of any size into
        // one cell. Windows cannot read that, but it is plain what was meant
        // when the cell is large enough, so that is the fallback.
        if self.is_big(len)
            && let Some(big) = self.big_storage(value.data, cell, len)
        {
            return Ok(big);
        }
        if cell.len() < len {
            return Err(Error::corrupt(
                value.data,
                "the data of a value is longer than its cell",
            ));
        }
        Ok(Storage::Cell(value.data, len))
    }

    /// Reads a `db` cell and checks that its pieces can hold `len` bytes.
    fn big_storage(&self, header: u32, cell: &[u8], len: usize) -> Option<Storage> {
        if cell.len() < 8 || !cell.starts_with(b"db") {
            return None;
        }
        let count = usize::from(le::read_u16(cell, 2).ok()?);
        if count != len.div_ceil(BIG_DATA_PIECE) {
            return None;
        }
        let list = le::read_u32(cell, 4).ok()?;
        let entries = self.cell(list).ok()?.get(..count * 4)?;
        let pieces: Vec<u32> = entries
            .as_chunks::<4>()
            .0
            .iter()
            .map(|entry| u32::from_le_bytes(*entry))
            .collect();
        let mut left = len;
        for &piece in &pieces {
            let part = left.min(BIG_DATA_PIECE);
            if self.cell(piece).ok()?.len() < part {
                return None;
            }
            left -= part;
        }
        Some(Storage::Big {
            header,
            list,
            pieces,
            len,
        })
    }

    /// Reads the data that `storage` describes.
    pub(crate) fn read_storage(&self, storage: &Storage) -> Result<Vec<u8>> {
        match storage {
            Storage::Inline(bytes, len) => Ok(bytes.get(..*len).unwrap_or(bytes).to_vec()),
            Storage::Empty => Ok(Vec::new()),
            Storage::Cell(cell, len) => Ok(wpi_bytes::slice(self.cell(*cell)?, 0, *len)?.to_vec()),
            Storage::Big { pieces, len, .. } => {
                let mut data = Vec::with_capacity(*len);
                for &piece in pieces {
                    let part = (*len - data.len()).min(BIG_DATA_PIECE);
                    data.extend_from_slice(wpi_bytes::slice(self.cell(piece)?, 0, part)?);
                }
                Ok(data)
            }
        }
    }

    /// The class name of a key, if it has one.
    pub(crate) fn class_name(&self, node: &Node<'_>) -> Result<Option<String>> {
        if node.class == NIL {
            return Ok(None);
        }
        let cell = self.cell(node.class)?;
        let len = usize::from(node.class_len);
        if cell.len() < len {
            return Err(Error::corrupt(
                node.class,
                "the class name of a key is longer than its cell",
            ));
        }
        Ok(Some(wpi_bytes::text::read_utf16le(cell, 0, len)?))
    }

    /// The security descriptor cell at `offset`: number of references and
    /// the descriptor.
    pub(crate) fn security_cell(&self, offset: u32) -> Result<(u32, &[u8])> {
        let cell = self.cell(offset)?;
        if cell.len() < sk::DESCRIPTOR || !cell.starts_with(b"sk") {
            return Err(Error::corrupt(offset, "this is not a security descriptor"));
        }
        let len = le::read_u32(cell, sk::DESCRIPTOR_LEN)? as usize;
        let descriptor = sk::DESCRIPTOR
            .checked_add(len)
            .and_then(|end| cell.get(sk::DESCRIPTOR..end))
            .ok_or(Error::corrupt(offset, "the security descriptor is cut off"))?;
        Ok((le::read_u32(cell, sk::REFERENCES)?, descriptor))
    }
}
