//! Changing a hive: keys, values, and the lists and counters that have to
//! follow.
//!
//! What is written here is what Windows writes, where that differs from
//! DiscUtils, which the original code edits hives with: data of up to four
//! bytes lies in the value itself whatever its type, new values go to the end
//! of the list of values, a new list of sub-keys carries hashes from format
//! 1.5 on, a key with very many sub-keys gets several lists, large values are
//! cut into pieces from format 1.4 on, the lengths of the longest names and
//! values are kept up to date, and cells that are no longer needed are given
//! back. Both read the result.

use std::cmp::Ordering;
use std::collections::HashSet;

use wpi_bytes::le;

use crate::cells::{BIG_DATA_PIECE, ListKind, MAX_KEY_NAME, MAX_VALUE_NAME, Storage, nk, sk, vk};
use crate::hive::{Hive, Key, NIL};
use crate::names;
use crate::value::ValueType;
use crate::{Error, Result};

/// The security descriptor of the root key of a new hive: owner and group
/// are the administrators, who have full access like the system, and the
/// keys below inherit that. `O:BAG:BAD:PAI(A;;KA;;;SY)(A;CI;KA;;;BA)` in the
/// notation of Windows, the same that DiscUtils gives a new hive.
const DEFAULT_SECURITY: [u8; 104] = [
    // Revision 1; self-relative, with a protected, automatically inherited access list.
    0x01, 0x00, 0x04, 0x94, //
    // Offsets of owner, group, audit list (none) and access list.
    0x48, 0x00, 0x00, 0x00, 0x58, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x14, 0x00, 0x00, 0x00,
    // Access list: revision 2, 52 bytes, two entries.
    0x02, 0x00, 0x34, 0x00, 0x02, 0x00, 0x00, 0x00, //
    // Allow all access to the key for the system (S-1-5-18).
    0x00, 0x00, 0x14, 0x00, 0x3F, 0x00, 0x0F, 0x00, //
    0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x12, 0x00, 0x00, 0x00,
    // Allow all access for the administrators (S-1-5-32-544), inherited by sub-keys.
    0x00, 0x02, 0x18, 0x00, 0x3F, 0x00, 0x0F, 0x00, //
    0x01, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x20, 0x00, 0x00, 0x00, 0x20, 0x02, 0x00, 0x00,
    // Owner: the administrators.
    0x01, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x20, 0x00, 0x00, 0x00, 0x20, 0x02, 0x00, 0x00,
    // Group: the administrators.
    0x01, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x20, 0x00, 0x00, 0x00, 0x20, 0x02, 0x00, 0x00,
];

/// The entry for a key in a list of sub-keys of this kind.
fn list_entry(kind: ListKind, key: u32, name: &[u16]) -> Vec<u8> {
    let mut entry = key.to_le_bytes().to_vec();
    if let Some(hint) = kind.hint(name.iter().copied()) {
        entry.extend_from_slice(&hint);
    }
    entry
}

fn check_key_name(name: &str) -> Result<()> {
    let len = name.encode_utf16().count();
    if len == 0 || len > MAX_KEY_NAME || name.contains('\\') {
        return Err(Error::InvalidKeyName(name.to_owned()));
    }
    Ok(())
}

impl Hive {
    /// Makes an empty hive of format 1.`minor_version` (3 to 6): a root key
    /// named `ROOT` without sub-keys and values, which the administrators
    /// and the system have full access to.
    ///
    /// Windows writes format 1.3 for hives that an old system has to read
    /// and 1.5 for nearly everything else, the boot configuration data of a
    /// phone included.
    pub fn create(minor_version: u32) -> Result<Self> {
        let mut hive = Hive::blank(minor_version)?;
        let now = hive.now();
        let root = hive.alloc(nk::NAME + 4)?;
        let security = hive.alloc(sk::DESCRIPTOR + DEFAULT_SECURITY.len())?;
        let flags = nk::FLAG_HIVE_ENTRY | nk::FLAG_NO_DELETE | nk::FLAG_COMPRESSED_NAME;
        hive.write_key_node(root, flags, NIL, security, b"ROOT", now)?;

        let mut cell = vec![0u8; sk::DESCRIPTOR + DEFAULT_SECURITY.len()];
        cell[..2].copy_from_slice(b"sk");
        // The descriptors of a hive form a ring. This one is alone in it.
        le::write_u32(&mut cell, sk::NEXT, security)?;
        le::write_u32(&mut cell, sk::PREVIOUS, security)?;
        le::write_u32(&mut cell, sk::REFERENCES, 1)?;
        le::write_u32(&mut cell, sk::DESCRIPTOR_LEN, DEFAULT_SECURITY.len() as u32)?;
        cell[sk::DESCRIPTOR..].copy_from_slice(&DEFAULT_SECURITY);
        hive.put(security, 0, &cell)?;

        hive.set_root(root)?;
        Ok(hive)
    }

    /// Opens the key at `path` below `parent` and creates every key of the
    /// path that does not exist yet. Names are separated by backslashes and
    /// compared without regard to case. The empty path is `parent` itself.
    ///
    /// A new key has no values and no class name, shares the security
    /// descriptor of its parent, and is put into the list of its parent at
    /// the place that the order of names asks for. A name can be up to 256
    /// characters long.
    pub fn create_key(&mut self, parent: Key, path: &str) -> Result<Key> {
        self.node(parent.0)?;
        if path.is_empty() {
            return Ok(parent);
        }
        let names: Vec<&str> = path.split('\\').collect();
        for name in &names {
            check_key_name(name)?;
        }
        self.transact(|hive| {
            let mut current = parent.0;
            for name in names {
                let units: Vec<u16> = name.encode_utf16().collect();
                let existing = hive.find_subkey(&hive.node(current)?, &units)?;
                current = match existing {
                    Some(key) => key,
                    None => hive.add_subkey(current, name, &units)?,
                };
            }
            Ok(Key(current))
        })
    }

    /// Deletes a key with its values and everything below it.
    ///
    /// The root key cannot be deleted.
    pub fn delete_key(&mut self, key: Key) -> Result<()> {
        if key.0 == self.root_offset() {
            return Err(Error::RootKey);
        }
        self.transact(|hive| {
            let parent = hive.node(key.0)?.parent;

            // The key and all keys below it, each of them once: a damaged
            // hive can list a key twice or below itself.
            let mut keys = vec![key.0];
            let mut seen = HashSet::from([key.0]);
            let mut next = 0;
            while let Some(&current) = keys.get(next) {
                next += 1;
                for child in hive.subkey_offsets(&hive.node(current)?)? {
                    if !seen.insert(child) {
                        return Err(Error::corrupt(child, "a key is listed twice"));
                    }
                    keys.push(child);
                }
            }

            hive.unlink_subkey(parent, key.0)?;
            for &key in keys.iter().rev() {
                hive.free_key(key)?;
            }
            let now = hive.now();
            hive.put_u64(parent, nk::WRITTEN, now)
        })
    }

    /// Sets a value of a key, replacing the one of the same name if there is
    /// one. The empty name is the default value of the key. Names are
    /// compared without regard to case, and an existing value keeps the
    /// spelling of its name.
    ///
    /// Data of any size up to 2 GiB is taken. Setting a value to the type and
    /// data that it already has changes nothing, not even a time stamp.
    pub fn set_value(
        &mut self,
        key: Key,
        name: &str,
        value_type: ValueType,
        data: &[u8],
    ) -> Result<()> {
        let name_len = name.encode_utf16().count();
        if name_len > MAX_VALUE_NAME {
            return Err(Error::ValueNameTooLong(name_len));
        }
        let data_len = u32::try_from(data.len())
            .ok()
            .filter(|len| len & vk::INLINE == 0)
            .ok_or(Error::DataTooLarge(data.len()))?;

        self.transact(|hive| {
            match hive.find_value(key.0, name)? {
                Some((_, offset)) => {
                    let value = hive.value_cell(offset)?;
                    let old_type = value.value_type;
                    let storage = hive.storage(offset, &value)?;
                    if old_type == value_type.0 && hive.read_storage(&storage)? == data {
                        return Ok(());
                    }
                    hive.replace_data(offset, &storage, data)?;
                    hive.put_u32(offset, vk::TYPE, value_type.0)?;
                }
                None => hive.add_value(key.0, name, value_type, data)?,
            }

            let node = hive.node(key.0)?;
            if node.max_value_data < data_len {
                hive.put_u32(key.0, nk::MAX_VALUE_DATA, data_len)?;
            }
            let now = hive.now();
            hive.put_u64(key.0, nk::WRITTEN, now)
        })
    }

    /// Deletes a value of a key. Returns whether there was one of this name.
    pub fn delete_value(&mut self, key: Key, name: &str) -> Result<bool> {
        self.transact(|hive| {
            let Some((index, offset)) = hive.find_value(key.0, name)? else {
                return Ok(false);
            };
            let node = hive.node(key.0)?;
            let list = node.value_list;
            let mut offsets = hive.value_offsets(&node)?;
            hive.free_value(offset)?;

            offsets.remove(index);
            if offsets.is_empty() {
                hive.release(list)?;
                hive.put_u32(key.0, nk::VALUE_LIST, NIL)?;
                // Windows forgets the longest name and value with the last one.
                hive.put_u32(key.0, nk::MAX_VALUE_NAME, 0)?;
                hive.put_u32(key.0, nk::MAX_VALUE_DATA, 0)?;
            } else {
                let mut entries: Vec<u8> = offsets.iter().flat_map(|o| o.to_le_bytes()).collect();
                entries.extend_from_slice(&[0; 4]);
                hive.put(list, 0, &entries)?;
            }
            hive.put_u32(key.0, nk::VALUES, offsets.len() as u32)?;
            let now = hive.now();
            hive.put_u64(key.0, nk::WRITTEN, now)?;
            Ok(true)
        })
    }

    /// Fills a new cell with a key node that has no sub-keys and no values.
    fn write_key_node(
        &mut self,
        cell: u32,
        flags: u16,
        parent: u32,
        security: u32,
        name: &[u8],
        now: u64,
    ) -> Result<()> {
        let mut node = vec![0u8; nk::NAME + name.len()];
        node[..2].copy_from_slice(b"nk");
        le::write_u16(&mut node, nk::FLAGS, flags)?;
        le::write_u64(&mut node, nk::WRITTEN, now)?;
        le::write_u32(&mut node, nk::PARENT, parent)?;
        le::write_u32(&mut node, nk::SUBKEY_LIST, NIL)?;
        le::write_u32(&mut node, nk::VOLATILE_SUBKEY_LIST, NIL)?;
        le::write_u32(&mut node, nk::VALUE_LIST, NIL)?;
        le::write_u32(&mut node, nk::SECURITY, security)?;
        le::write_u32(&mut node, nk::CLASS, NIL)?;
        le::write_u16(&mut node, nk::NAME_LEN, name.len() as u16)?;
        node[nk::NAME..].copy_from_slice(name);
        self.put(cell, 0, &node)
    }

    /// Creates a key below `parent`. The caller has made sure that there is
    /// none of this name.
    fn add_subkey(&mut self, parent: u32, name: &str, units: &[u16]) -> Result<u32> {
        let now = self.now();
        let security = self.node(parent)?.security;
        let (stored, compressed) = names::encode(name);
        let flags = if compressed {
            nk::FLAG_COMPRESSED_NAME
        } else {
            0
        };

        let key = self.alloc(nk::NAME + stored.len())?;
        self.write_key_node(key, flags, parent, security, &stored, now)?;
        if security != NIL {
            let (references, _) = self.security_cell(security)?;
            let references = references.checked_add(1).ok_or(Error::corrupt(
                security,
                "the reference count of a security descriptor is at its limit",
            ))?;
            self.put_u32(security, sk::REFERENCES, references)?;
        }
        self.link_subkey(parent, key, units)?;

        let node = self.node(parent)?;
        let (subkeys, longest) = (node.subkeys, node.max_name);
        let subkeys = subkeys.checked_add(1).ok_or(Error::TooManySubkeys)?;
        self.put_u32(parent, nk::SUBKEYS, subkeys)?;
        // At most 512, see `check_key_name`.
        let size = (units.len() * 2) as u16;
        if longest & 0xFFFF < u32::from(size) {
            self.put_u16(parent, nk::MAX_NAME, size)?;
        }
        self.put_u64(parent, nk::WRITTEN, now)?;
        Ok(key)
    }

    /// The kind of list that Windows makes for new sub-keys in a hive of
    /// this format.
    fn new_leaf_kind(&self) -> ListKind {
        if self.minor() >= 5 {
            ListKind::Hash
        } else {
            ListKind::Fast
        }
    }

    /// Makes a list of sub-keys that holds one key.
    fn new_leaf(&mut self, child: u32, name: &[u16]) -> Result<u32> {
        let kind = self.new_leaf_kind();
        let entry = list_entry(kind, child, name);
        let leaf = self.alloc(4 + entry.len())?;
        self.put(leaf, 0, &kind.signature())?;
        self.put_u16(leaf, 2, 1)?;
        self.put(leaf, 4, &entry)?;
        Ok(leaf)
    }

    /// Enters a new key into the lists of its parent.
    fn link_subkey(&mut self, parent: u32, child: u32, name: &[u16]) -> Result<()> {
        let node = self.node(parent)?;
        let (subkeys, top) = (node.subkeys, node.subkey_list);
        if subkeys == 0 {
            // DiscUtils leaves an empty list behind when the last sub-key of
            // a key goes. Windows does not, so the list is given back.
            if self.list(top).is_ok_and(|list| list.count == 0) {
                self.release(top)?;
            }
            let leaf = self.new_leaf(child, name)?;
            return self.put_u32(parent, nk::SUBKEY_LIST, leaf);
        }

        let list = self.list(top)?;
        if list.kind == ListKind::Root {
            return self.link_below_root(parent, top, child, name);
        }
        if list.count < list.kind.full_at() {
            let leaf = self.insert_into_leaf(top, child, name)?;
            if leaf != top {
                self.put_u32(parent, nk::SUBKEY_LIST, leaf)?;
            }
            return Ok(());
        }
        // The one list is full. It becomes the first of several.
        let root = self.alloc(4 + 4)?;
        self.put(root, 0, b"ri")?;
        self.put_u16(root, 2, 1)?;
        self.put_u32(root, 4, top)?;
        self.put_u32(parent, nk::SUBKEY_LIST, root)?;
        self.link_below_root(parent, root, child, name)
    }

    /// Enters a new key into one of the several lists of its parent, chosen
    /// the way Windows chooses.
    fn link_below_root(&mut self, parent: u32, root: u32, child: u32, name: &[u16]) -> Result<()> {
        let leaves: Vec<u32> = self.list(root)?.targets().collect();

        // The first list that does not end in front of the new name, and the
        // last list in front of that one that holds keys.
        let mut target = None;
        let mut before = None;
        for (slot, &leaf) in leaves.iter().enumerate() {
            let list = self.list(leaf)?;
            if list.kind == ListKind::Root {
                return Err(Error::corrupt(
                    leaf,
                    "a list of lists of sub-keys holds another one",
                ));
            }
            let Some(last) = list.count.checked_sub(1) else {
                continue;
            };
            let last = self.node(list.target(last)?)?;
            if names::compare(name.iter().copied(), last.name.units()) != Ordering::Greater {
                target = Some((slot, leaf));
                break;
            }
            before = Some((slot, leaf));
        }

        // A name that lies between two lists, or behind the last one, goes
        // to the end of the list in front of it while that has room.
        if let Some((slot, leaf)) = before
            && self.has_room(leaf)?
        {
            let between = match target {
                Some((_, next)) => {
                    let first = self.node(self.list(next)?.target(0)?)?;
                    names::compare(name.iter().copied(), first.name.units()) == Ordering::Less
                }
                None => true,
            };
            if between {
                return self.insert_below_root(root, slot, leaf, child, name);
            }
        }

        let Some((slot, leaf)) = target else {
            // Behind all other names, with a full list in front: a new list.
            let leaf = self.new_leaf(child, name)?;
            self.add_leaf_to_root(parent, root, leaves.len(), leaf)?;
            return Ok(());
        };
        if self.has_room(leaf)? {
            return self.insert_below_root(root, slot, leaf, child, name);
        }
        // The list is full: its second half moves into a list of its own.
        let upper = self.split_leaf(leaf)?;
        let root = self.add_leaf_to_root(parent, root, slot + 1, upper)?;
        let first = self.node(self.list(upper)?.target(0)?)?;
        if names::compare(name.iter().copied(), first.name.units()) == Ordering::Less {
            self.insert_below_root(root, slot, leaf, child, name)
        } else {
            self.insert_below_root(root, slot + 1, upper, child, name)
        }
    }

    /// Whether a list of keys can take one more.
    fn has_room(&self, leaf: u32) -> Result<bool> {
        let list = self.list(leaf)?;
        Ok(list.count < list.kind.full_at())
    }

    /// Puts a key into the list of keys that is entry `slot` of a list of
    /// lists.
    fn insert_below_root(
        &mut self,
        root: u32,
        slot: usize,
        leaf: u32,
        child: u32,
        name: &[u16],
    ) -> Result<()> {
        let moved = self.insert_into_leaf(leaf, child, name)?;
        if moved != leaf {
            self.put_u32(root, 4 + slot * 4, moved)?;
        }
        Ok(())
    }

    /// Makes a list of keys entry `slot` of the list of lists of a key.
    /// Returns the cell of the list of lists, which moves when it has to
    /// grow.
    fn add_leaf_to_root(&mut self, parent: u32, root: u32, slot: usize, leaf: u32) -> Result<u32> {
        let list = self.list(root)?;
        if list.count >= ListKind::Root.full_at() {
            return Err(Error::TooManySubkeys);
        }
        let mut entries = list.entries.to_vec();
        let at = (slot * 4).min(entries.len());
        entries.splice(at..at, leaf.to_le_bytes());
        let moved = self.rewrite_list(root, ListKind::Root, &entries, at)?;
        if moved != root {
            self.put_u32(parent, nk::SUBKEY_LIST, moved)?;
        }
        Ok(moved)
    }

    /// Puts a key into a list of keys at the place that the order of names
    /// asks for. Returns the cell of the list, which moves when it has to
    /// grow.
    fn insert_into_leaf(&mut self, leaf: u32, child: u32, name: &[u16]) -> Result<u32> {
        let list = self.list(leaf)?;
        let kind = list.kind;

        // The number of keys in front of the new one.
        let (mut low, mut high) = (0, list.count);
        while low < high {
            let middle = low + (high - low) / 2;
            let key = self.node(list.target(middle)?)?;
            if names::compare(key.name.units(), name.iter().copied()) == Ordering::Less {
                low = middle + 1;
            } else {
                high = middle;
            }
        }

        let at = low * kind.entry_size();
        let mut entries = list.entries.to_vec();
        entries.splice(at..at, list_entry(kind, child, name));
        self.rewrite_list(leaf, kind, &entries, at)
    }

    /// Writes the entries of a list of sub-keys: into its cell when they fit,
    /// into a new cell otherwise. `unchanged` bytes at the start of the
    /// entries are known to be in the cell already. Returns the cell.
    fn rewrite_list(
        &mut self,
        cell: u32,
        kind: ListKind,
        entries: &[u8],
        unchanged: usize,
    ) -> Result<u32> {
        let count =
            u16::try_from(entries.len() / kind.entry_size()).map_err(|_| Error::TooManySubkeys)?;
        if 4 + entries.len() <= self.capacity(cell)? {
            self.put_u16(cell, 2, count)?;
            let changed = entries.get(unchanged..).unwrap_or(entries);
            self.put(cell, 4 + unchanged.min(entries.len()), changed)?;
            return Ok(cell);
        }
        // Freed first, so that the list can grow in place when the cell
        // behind it is free.
        self.release(cell)?;
        let moved = self.alloc(4 + entries.len())?;
        self.put(moved, 0, &kind.signature())?;
        self.put_u16(moved, 2, count)?;
        self.put(moved, 4, entries)?;
        Ok(moved)
    }

    /// Moves the second half of a full list of keys into a new list, which
    /// is returned.
    fn split_leaf(&mut self, leaf: u32) -> Result<u32> {
        let list = self.list(leaf)?;
        let kind = list.kind;
        let keep = list.count.div_ceil(2);
        let moved = list
            .entries
            .get(keep * kind.entry_size()..)
            .unwrap_or_default()
            .to_vec();

        let upper = self.alloc(4 + moved.len())?;
        self.put(upper, 0, &kind.signature())?;
        self.put_u16(upper, 2, (moved.len() / kind.entry_size()) as u16)?;
        self.put(upper, 4, &moved)?;

        self.put_u16(leaf, 2, keep as u16)?;
        self.put(leaf, 4 + keep * kind.entry_size(), &vec![0; moved.len()])?;
        Ok(upper)
    }

    /// Takes a key out of the lists of its parent.
    fn unlink_subkey(&mut self, parent: u32, child: u32) -> Result<()> {
        let node = self.node(parent)?;
        let subkeys = node.subkeys;
        let (root, leaves) = self.leaves(&node)?;

        for (slot, &leaf) in leaves.iter().enumerate() {
            let list = self.list(leaf)?;
            let Some(index) = list.targets().position(|key| key == child) else {
                continue;
            };
            let size = list.kind.entry_size();
            if list.count > 1 {
                let mut entries = list.entries.to_vec();
                entries.drain(index * size..(index + 1) * size);
                let count = (entries.len() / size) as u16;
                entries.extend(std::iter::repeat_n(0, size));
                self.put_u16(leaf, 2, count)?;
                self.put(leaf, 4, &entries)?;
            } else {
                // Windows keeps no empty list.
                self.release(leaf)?;
                self.forget_leaf(parent, root, slot)?;
            }

            let subkeys = subkeys.saturating_sub(1);
            self.put_u32(parent, nk::SUBKEYS, subkeys)?;
            if subkeys == 0 {
                // Windows forgets the longest name with the last sub-key.
                self.put_u16(parent, nk::MAX_NAME, 0)?;
                self.put_u32(parent, nk::MAX_CLASS, 0)?;
            }
            return Ok(());
        }
        Err(Error::corrupt(
            child,
            "the key is not in the list of sub-keys of its parent",
        ))
    }

    /// Removes the reference to a list of keys that was freed.
    fn forget_leaf(&mut self, parent: u32, root: Option<u32>, slot: usize) -> Result<()> {
        let Some(root) = root else {
            return self.put_u32(parent, nk::SUBKEY_LIST, NIL);
        };
        let list = self.list(root)?;
        if list.count <= 1 {
            self.release(root)?;
            return self.put_u32(parent, nk::SUBKEY_LIST, NIL);
        }
        let mut entries = list.entries.to_vec();
        entries.drain(slot * 4..(slot + 1) * 4);
        let count = (entries.len() / 4) as u16;
        entries.extend_from_slice(&[0; 4]);
        self.put_u16(root, 2, count)?;
        self.put(root, 4, &entries)
    }

    /// Frees everything that belongs to one key except its sub-keys, which
    /// the caller frees.
    fn free_key(&mut self, key: u32) -> Result<()> {
        let node = self.node(key)?;
        let values = self.value_offsets(&node)?;
        let (root, leaves) = self.leaves(&node)?;
        let (value_list, class, security) = (node.value_list, node.class, node.security);

        for &value in &values {
            self.free_value(value)?;
        }
        if !values.is_empty() {
            self.release(value_list)?;
        }
        if class != NIL {
            self.release(class)?;
        }
        for leaf in leaves {
            self.release(leaf)?;
        }
        if let Some(root) = root {
            self.release(root)?;
        }
        if security != NIL {
            self.drop_security_reference(security, key)?;
        }
        self.release(key)
    }

    /// Gives up the reference of `key` to a security descriptor, and the
    /// descriptor with the last one.
    fn drop_security_reference(&mut self, security: u32, key: u32) -> Result<()> {
        let (references, _) = self.security_cell(security)?;
        if references > 1 {
            return self.put_u32(security, sk::REFERENCES, references - 1);
        }
        // The count says that no other key uses the descriptor. It can be
        // wrong: in a hive that DiscUtils created it leaves out the root key,
        // and DiscUtils then frees a descriptor that is still in use, which
        // Windows does not forgive. So the keys are asked before the count
        // is believed.
        let others = self
            .live_cells()
            .filter(|&cell| cell != key)
            .filter(|&cell| self.node(cell).is_ok_and(|node| node.security == security))
            .count();
        if others > 0 {
            let others = u32::try_from(others).unwrap_or(u32::MAX);
            return self.put_u32(security, sk::REFERENCES, others);
        }

        let cell = self.cell(security)?;
        let next = le::read_u32(cell, sk::NEXT)?;
        let previous = le::read_u32(cell, sk::PREVIOUS)?;
        if next != security && previous != security {
            // Close the ring of descriptors around the gap.
            self.security_cell(next)?;
            self.security_cell(previous)?;
            self.put_u32(previous, sk::NEXT, next)?;
            self.put_u32(next, sk::PREVIOUS, previous)?;
        }
        self.release(security)
    }

    /// Adds a value to a key that has none of this name.
    fn add_value(
        &mut self,
        key: u32,
        name: &str,
        value_type: ValueType,
        data: &[u8],
    ) -> Result<()> {
        let (stored, compressed) = names::encode(name);
        let name_len = u16::try_from(stored.len())
            .map_err(|_| Error::ValueNameTooLong(name.encode_utf16().count()))?;
        let (data_len, data_field) = self.store_data(data)?;

        let value = self.alloc(vk::NAME + stored.len())?;
        let mut cell = vec![0u8; vk::NAME + stored.len()];
        cell[..2].copy_from_slice(b"vk");
        le::write_u16(&mut cell, vk::NAME_LEN, name_len)?;
        le::write_u32(&mut cell, vk::DATA_LEN, data_len)?;
        le::write_u32(&mut cell, vk::DATA, data_field)?;
        le::write_u32(&mut cell, vk::TYPE, value_type.0)?;
        // Windows does not set the flag for the default value, which has no name.
        let flags = if compressed && !stored.is_empty() {
            vk::FLAG_COMPRESSED_NAME
        } else {
            0
        };
        le::write_u16(&mut cell, vk::FLAGS, flags)?;
        cell[vk::NAME..].copy_from_slice(&stored);
        self.put(value, 0, &cell)?;

        // Windows appends to the list of values. (DiscUtils keeps it sorted
        // by name, which nothing asks for.)
        let node = self.node(key)?;
        let (count, list, longest) = (node.values, node.value_list, node.max_value_name);
        let mut entries: Vec<u8> = self
            .value_offsets(&node)?
            .iter()
            .flat_map(|offset| offset.to_le_bytes())
            .collect();
        let old_len = entries.len();
        entries.extend_from_slice(&value.to_le_bytes());
        if count != 0 && entries.len() <= self.capacity(list)? {
            self.put(list, old_len, &value.to_le_bytes())?;
        } else {
            if count != 0 {
                self.release(list)?;
            }
            let moved = self.alloc(entries.len())?;
            self.put(moved, 0, &entries)?;
            self.put_u32(key, nk::VALUE_LIST, moved)?;
        }
        let count = count
            .checked_add(1)
            .ok_or(Error::corrupt(key, "the number of values is at its limit"))?;
        self.put_u32(key, nk::VALUES, count)?;

        let name_size = u32::from(name_len) * if compressed { 2 } else { 1 };
        if longest < name_size {
            self.put_u32(key, nk::MAX_VALUE_NAME, name_size)?;
        }
        Ok(())
    }

    /// Stores the data of a value and returns what the value records about
    /// it: the length field and the offset field.
    fn store_data(&mut self, data: &[u8]) -> Result<(u32, u32)> {
        let len = u32::try_from(data.len())
            .ok()
            .filter(|len| len & vk::INLINE == 0)
            .ok_or(Error::DataTooLarge(data.len()))?;

        if data.len() <= 4 {
            // Up to four bytes lie in the offset field itself.
            let mut field = [0u8; 4];
            for (slot, &byte) in field.iter_mut().zip(data) {
                *slot = byte;
            }
            return Ok((len | vk::INLINE, u32::from_le_bytes(field)));
        }
        if !self.is_big(data.len()) {
            let cell = self.alloc(data.len())?;
            self.put(cell, 0, data)?;
            return Ok((len, cell));
        }

        let count = u16::try_from(data.len().div_ceil(BIG_DATA_PIECE))
            .map_err(|_| Error::DataTooLarge(data.len()))?;
        let mut pieces = Vec::with_capacity(usize::from(count) * 4);
        for piece in data.chunks(BIG_DATA_PIECE) {
            // Windows gives every piece a cell of the same size, with four
            // bytes to spare, even the last and shorter one.
            let cell = self.alloc(BIG_DATA_PIECE + 4)?;
            self.put(cell, 0, piece)?;
            pieces.extend_from_slice(&cell.to_le_bytes());
        }
        let list = self.alloc(pieces.len())?;
        self.put(list, 0, &pieces)?;
        let header = self.alloc(8)?;
        self.put(header, 0, b"db")?;
        self.put_u16(header, 2, count)?;
        self.put_u32(header, 4, list)?;
        Ok((len, header))
    }

    /// Gives the data of an existing value a new content.
    fn replace_data(&mut self, value: u32, old: &Storage, data: &[u8]) -> Result<()> {
        if let Storage::Cell(cell, _) = *old
            && data.len() > 4
            && !self.is_big(data.len())
            && data.len() <= self.capacity(cell)?
        {
            // The cell is large enough: keep it, and give back what the new
            // data does not need.
            self.put(cell, 0, data)?;
            self.trim(cell, data.len())?;
            return self.put_u32(value, vk::DATA_LEN, data.len() as u32);
        }
        self.free_storage(old)?;
        let (data_len, data_field) = self.store_data(data)?;
        self.put_u32(value, vk::DATA_LEN, data_len)?;
        self.put_u32(value, vk::DATA, data_field)
    }

    fn free_storage(&mut self, storage: &Storage) -> Result<()> {
        match storage {
            Storage::Inline(..) | Storage::Empty => Ok(()),
            Storage::Cell(cell, _) => self.release(*cell),
            Storage::Big {
                header,
                list,
                pieces,
                ..
            } => {
                for &piece in pieces {
                    self.release(piece)?;
                }
                self.release(*list)?;
                self.release(*header)
            }
        }
    }

    /// Frees a value and its data.
    fn free_value(&mut self, value: u32) -> Result<()> {
        let cell = self.value_cell(value)?;
        let storage = self.storage(value, &cell)?;
        self.free_storage(&storage)?;
        self.release(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::List;

    /// The kinds and sizes of the lists that hold the sub-keys of a key.
    fn lists(hive: &Hive, key: Key) -> (bool, Vec<(ListKind, usize)>) {
        let node = hive.node(key.0).unwrap();
        let (root, leaves) = hive.leaves(&node).unwrap();
        let leaves = leaves
            .into_iter()
            .map(|leaf| {
                hive.list(leaf)
                    .map(|List { kind, count, .. }| (kind, count))
                    .unwrap()
            })
            .collect();
        (root.is_some(), leaves)
    }

    fn storage(hive: &Hive, key: Key, name: &str) -> Storage {
        let (_, offset) = hive.find_value(key.0, name).unwrap().unwrap();
        hive.storage(offset, &hive.value_cell(offset).unwrap())
            .unwrap()
    }

    fn pattern(len: usize, seed: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 + seed) as u8).collect()
    }

    /// Checks the hive and reads it again from its bytes.
    fn reloaded(hive: &Hive) -> Hive {
        let summary = hive.verify().unwrap();
        assert_eq!(summary.unreferenced_cells, 0);
        let again = Hive::from_bytes(hive.as_bytes().to_vec()).unwrap();
        assert_eq!(again.verify().unwrap(), summary);
        again
    }

    #[test]
    fn a_new_hive_has_a_root_key_with_a_descriptor_of_its_own() {
        for minor in 3..=6 {
            let hive = Hive::create(minor).unwrap();
            assert_eq!(hive.version(), (1, minor));
            let root = hive.key_info(hive.root()).unwrap();
            assert_eq!(root.name, "ROOT");
            assert_eq!(root.flags, 0x2C);
            assert_eq!(
                (root.parent, root.subkey_count, root.value_count),
                (None, 0, 0)
            );
            assert_eq!(root.class_name, None);
            assert_eq!(
                hive.security_descriptor(hive.root()).unwrap().as_deref(),
                Some(&DEFAULT_SECURITY[..])
            );
            let summary = reloaded(&hive).verify().unwrap();
            assert_eq!((summary.keys, summary.values, summary.cells), (1, 0, 2));
            assert_eq!(summary.security_descriptors, 1);
            assert_eq!(hive.as_bytes().len(), 0x2000);
        }
        for minor in [0, 2, 7] {
            assert!(matches!(
                Hive::create(minor),
                Err(Error::UnsupportedVersion { major: 1, minor: found }) if found == minor
            ));
        }
    }

    #[test]
    fn the_descriptor_of_a_new_hive_is_a_valid_one() {
        // Owner and group lie where the header says, and the access list
        // fills the space in front of them.
        let owner = le::read_u32(&DEFAULT_SECURITY, 4).unwrap() as usize;
        let group = le::read_u32(&DEFAULT_SECURITY, 8).unwrap() as usize;
        let dacl = le::read_u32(&DEFAULT_SECURITY, 16).unwrap() as usize;
        let dacl_size = usize::from(le::read_u16(&DEFAULT_SECURITY, dacl + 2).unwrap());
        assert_eq!((dacl, dacl + dacl_size), (20, owner));
        assert_eq!(group, owner + 16);
        assert_eq!(group + 16, DEFAULT_SECURITY.len());
        let administrators = [1, 2, 0, 0, 0, 0, 0, 5, 0x20, 0, 0, 0, 0x20, 2, 0, 0];
        assert_eq!(DEFAULT_SECURITY[owner..owner + 16], administrators);
        assert_eq!(DEFAULT_SECURITY[group..], administrators);
        // The two entries of the access list add up to its size.
        let first = usize::from(le::read_u16(&DEFAULT_SECURITY, dacl + 8 + 2).unwrap());
        let second = usize::from(le::read_u16(&DEFAULT_SECURITY, dacl + 8 + first + 2).unwrap());
        assert_eq!(8 + first + second, dacl_size);
    }

    #[test]
    fn new_lists_of_sub_keys_carry_hashes_from_format_1_5_on() {
        for (minor, kind) in [
            (3, ListKind::Fast),
            (4, ListKind::Fast),
            (5, ListKind::Hash),
            (6, ListKind::Hash),
        ] {
            let mut hive = Hive::create(minor).unwrap();
            let root = hive.root();
            for name in ["delta", "Alpha", "charlie", "BRAVO"] {
                hive.create_key(root, name).unwrap();
            }
            assert_eq!(lists(&hive, root), (false, vec![(kind, 4)]));
            let names: Vec<String> = hive
                .subkeys(root)
                .unwrap()
                .into_iter()
                .map(|key| hive.key_name(key).unwrap())
                .collect();
            assert_eq!(names, ["Alpha", "BRAVO", "charlie", "delta"]);

            let node = hive.node(root.0).unwrap();
            let list = hive.list(node.subkey_list).unwrap();
            let expected: [u8; 4] = match kind {
                ListKind::Fast => *b"Alph",
                _ => names::hash("Alpha".encode_utf16()).to_le_bytes(),
            };
            assert_eq!(list.hint(0).unwrap(), expected);
            reloaded(&hive);
        }
    }

    #[test]
    fn a_new_key_is_like_one_that_windows_makes() {
        let mut hive = Hive::create(5).unwrap();
        hive.set_time(Some(0x01D0_30AF_3578_5AA1));
        let root = hive.root();
        let plain = hive.create_key(root, "Plain").unwrap();
        let wide = hive.create_key(root, "Ωmega").unwrap();

        let info = hive.key_info(plain).unwrap();
        assert_eq!(info.flags, 0x20);
        assert_eq!(info.parent, Some(root));
        assert_eq!(info.last_written, 0x01D0_30AF_3578_5AA1);
        // The node and the five bytes of the name, in a cell of 88 bytes.
        assert_eq!(hive.capacity(plain.0).unwrap(), 84);
        // A name that does not fit into one byte per character is stored as
        // UTF-16, and the flag says so.
        let node = hive.node(wide.0).unwrap();
        assert_eq!(node.flags, 0);
        assert_eq!(
            hive.cell(wide.0).unwrap()[nk::NAME..nk::NAME + 4],
            [0xA9, 0x03, b'm', 0]
        );
        assert_eq!(
            le::read_u16(hive.cell(wide.0).unwrap(), nk::NAME_LEN).unwrap(),
            10
        );

        // The parent knows its number of sub-keys, the longest name among
        // them in bytes of UTF-16, and when it changed.
        let node = hive.node(root.0).unwrap();
        assert_eq!((node.subkeys, node.max_name), (2, 10));
        assert_eq!(node.written, 0x01D0_30AF_3578_5AA1);
        assert_eq!(hive.timestamp(), 0x01D0_30AF_3578_5AA1);

        // All three keys share one descriptor, which counts them.
        let security = node.security;
        assert_eq!(hive.node(plain.0).unwrap().security, security);
        assert_eq!(hive.security_cell(security).unwrap().0, 3);
        hive.delete_key(wide).unwrap();
        assert_eq!(hive.security_cell(security).unwrap().0, 2);
        reloaded(&hive);
    }

    #[test]
    fn a_path_is_created_as_a_whole_or_not_at_all() {
        let mut hive = Hive::create(5).unwrap();
        let root = hive.root();
        let deep = hive.create_key(root, r"One\Two\Three").unwrap();
        assert_eq!(hive.create_key(root, r"ONE\two\THREE").unwrap(), deep);
        assert_eq!(hive.create_key(deep, "").unwrap(), deep);
        assert_eq!(hive.open_key(root, r"one\TWO\three").unwrap(), Some(deep));
        assert_eq!(hive.open_key(root, r"one\TWO\four").unwrap(), None);
        assert_eq!(hive.open_key(root, r"one\\three").unwrap(), None);

        let before = hive.as_bytes().to_vec();
        let longest = "x".repeat(256);
        let too_long = "x".repeat(257);
        for path in [
            r"New\\Key".to_owned(),
            r"\New".to_owned(),
            r"New\".to_owned(),
            format!(r"New\{too_long}"),
        ] {
            assert!(
                matches!(hive.create_key(root, &path), Err(Error::InvalidKeyName(_))),
                "{path}"
            );
            assert_eq!(hive.as_bytes(), before);
        }
        let key = hive.create_key(root, &format!(r"New\{longest}")).unwrap();
        assert_eq!(hive.key_name(key).unwrap(), longest);
        let new = hive.open_key(root, "new").unwrap().unwrap();
        assert_eq!(hive.node(new.0).unwrap().max_name, 512);
        reloaded(&hive);

        // A handle that names no key is refused.
        assert!(hive.create_key(Key(0x18), "a").is_err());
        assert!(hive.create_key(Key(0xFFFF_0000), "a").is_err());
    }

    #[test]
    fn sub_keys_in_rising_order_fill_one_list_after_the_other() {
        let mut hive = Hive::create(5).unwrap();
        let root = hive.root();
        let parent = hive.create_key(root, "Many").unwrap();
        let full = ListKind::Hash.full_at();
        assert_eq!(full, 507);
        for index in 0..full {
            hive.create_key(parent, &format!("n{index:05}")).unwrap();
        }
        assert_eq!(lists(&hive, parent), (false, vec![(ListKind::Hash, 507)]));
        for index in full..2300 {
            hive.create_key(parent, &format!("n{index:05}")).unwrap();
        }
        // What the Windows library makes of the same keys.
        let hash = |count| (ListKind::Hash, count);
        assert_eq!(
            lists(&hive, parent),
            (
                true,
                vec![hash(507), hash(507), hash(507), hash(507), hash(272)]
            )
        );
        let hive = reloaded(&hive);
        let parent = hive.open_key(hive.root(), "many").unwrap().unwrap();
        assert_eq!(hive.subkeys(parent).unwrap().len(), 2300);
        assert!(hive.open_key(parent, "N02299").unwrap().is_some());
    }

    #[test]
    fn a_full_list_is_cut_in_two_when_a_key_belongs_into_it() {
        let mut hive = Hive::create(3).unwrap();
        let root = hive.root();
        let parent = hive.create_key(root, "Many").unwrap();
        for index in (0..1100).rev() {
            hive.create_key(parent, &format!("n{index:05}")).unwrap();
        }
        let (has_root, leaves) = lists(&hive, parent);
        assert!(has_root);
        assert!(leaves.len() >= 3, "{leaves:?}");
        assert!(
            leaves
                .iter()
                .all(|&(kind, count)| kind == ListKind::Fast && (1..=507).contains(&count))
        );
        assert_eq!(leaves.iter().map(|&(_, count)| count).sum::<usize>(), 1100);
        // The upper halves are left as the cut made them: 253 keys each.
        assert_eq!(leaves.last(), Some(&(ListKind::Fast, 253)));

        // A name between two lists goes to the end of the one in front, and
        // a name inside a list into it.
        let between = hive.create_key(parent, "n00253x").unwrap();
        let hive = reloaded(&hive);
        let names: Vec<String> = hive
            .subkeys(parent)
            .unwrap()
            .into_iter()
            .map(|key| hive.key_name(key).unwrap())
            .collect();
        assert_eq!(names.len(), 1101);
        assert!(names.is_sorted());
        assert_eq!(hive.key_name(between).unwrap(), "n00253x");
    }

    #[test]
    fn deleting_keys_shrinks_and_removes_the_lists() {
        let mut hive = Hive::create(5).unwrap();
        let root = hive.root();
        let empty = Hive::create(5).unwrap().verify().unwrap();
        let parent = hive.create_key(root, "Many").unwrap();
        for index in 0..1200 {
            hive.create_key(parent, &format!("n{index:05}")).unwrap();
        }
        assert_eq!(lists(&hive, parent).1.len(), 3);

        // The whole second list goes, then the first.
        for index in 507..1014 {
            let key = hive
                .open_key(parent, &format!("n{index:05}"))
                .unwrap()
                .unwrap();
            hive.delete_key(key).unwrap();
        }
        let hash = |count| (ListKind::Hash, count);
        assert_eq!(lists(&hive, parent), (true, vec![hash(507), hash(186)]));
        for index in 0..507 {
            let key = hive
                .open_key(parent, &format!("n{index:05}"))
                .unwrap()
                .unwrap();
            hive.delete_key(key).unwrap();
        }
        assert_eq!(lists(&hive, parent), (true, vec![hash(186)]));
        reloaded(&hive);

        // With the last key the lists go, and the longest name is forgotten.
        for index in 1014..1200 {
            let key = hive
                .open_key(parent, &format!("n{index:05}"))
                .unwrap()
                .unwrap();
            hive.delete_key(key).unwrap();
        }
        let node = hive.node(parent.0).unwrap();
        assert_eq!((node.subkeys, node.subkey_list, node.max_name), (0, NIL, 0));
        hive.delete_key(parent).unwrap();
        let summary = reloaded(&hive).verify().unwrap();
        assert_eq!((summary.keys, summary.cells), (empty.keys, empty.cells));
        assert!(matches!(hive.delete_key(root), Err(Error::RootKey)));
    }

    #[test]
    fn a_key_goes_with_everything_below_it() {
        let mut hive = Hive::create(5).unwrap();
        let root = hive.root();
        let keep = hive.create_key(root, "Keep").unwrap();
        hive.set_value(keep, "v", ValueType::BINARY, &pattern(100, 1))
            .unwrap();
        let before = hive.verify().unwrap();

        let top = hive.create_key(root, "Top").unwrap();
        for path in [r"A\B\C", r"A\D", "E"] {
            let key = hive.create_key(top, path).unwrap();
            hive.set_value(key, "", ValueType::SZ, &pattern(40, 2))
                .unwrap();
            hive.set_value(key, "big", ValueType::BINARY, &pattern(40_000, 3))
                .unwrap();
        }
        let below = hive.open_key(top, r"A\B").unwrap().unwrap();
        hive.delete_key(top).unwrap();

        // Nothing of it is left, and its handles name nothing.
        assert_eq!(hive.open_key(root, "Top").unwrap(), None);
        assert!(hive.key_info(top).is_err());
        assert!(hive.delete_key(top).is_err());
        assert!(hive.set_value(below, "v", ValueType::BINARY, &[1]).is_err());
        let after = reloaded(&hive).verify().unwrap();
        assert_eq!(
            (after.keys, after.values, after.cells),
            (before.keys, before.values, before.cells)
        );
        assert_eq!(
            hive.value(keep, "v").unwrap().unwrap().data,
            pattern(100, 1)
        );
    }

    #[test]
    fn small_data_lies_in_the_value_and_large_data_in_pieces() {
        let mut hive = Hive::create(5).unwrap();
        let root = hive.root();
        for len in 0..=4usize {
            let name = format!("s{len}");
            // Whatever the type: Windows asks for the length only.
            hive.set_value(root, &name, ValueType::SZ, &pattern(len, 9))
                .unwrap();
            let mut field = [0u8; 4];
            field[..len].copy_from_slice(&pattern(len, 9));
            assert_eq!(storage(&hive, root, &name), Storage::Inline(field, len));
        }
        hive.set_value(root, "s5", ValueType::DWORD, &pattern(5, 9))
            .unwrap();
        assert!(matches!(storage(&hive, root, "s5"), Storage::Cell(_, 5)));

        hive.set_value(root, "limit", ValueType::BINARY, &pattern(16344, 1))
            .unwrap();
        let Storage::Cell(cell, 16344) = storage(&hive, root, "limit") else {
            panic!("16344 bytes are one cell");
        };
        assert_eq!(hive.capacity(cell).unwrap(), 16344 + 4);

        hive.set_value(root, "over", ValueType::BINARY, &pattern(16345, 2))
            .unwrap();
        hive.set_value(root, "huge", ValueType::BINARY, &pattern(40_000, 3))
            .unwrap();
        for (name, count) in [("over", 2usize), ("huge", 3)] {
            let Storage::Big {
                header,
                list,
                pieces,
                ..
            } = storage(&hive, root, name)
            else {
                panic!("{name} is stored in pieces");
            };
            assert_eq!(
                hive.cell(header).unwrap()[..4],
                [b'd', b'b', count as u8, 0]
            );
            assert_eq!(hive.capacity(header).unwrap(), 12);
            assert_eq!(pieces.len(), count);
            assert!(hive.capacity(list).unwrap() >= count * 4);
            // Every piece has a cell of the full size, as in Windows.
            for piece in pieces {
                assert_eq!(hive.capacity(piece).unwrap(), 16344 + 4);
            }
        }
        let hive = reloaded(&hive);
        assert_eq!(
            hive.value(root, "over").unwrap().unwrap().data,
            pattern(16345, 2)
        );
        assert_eq!(
            hive.value(root, "HUGE").unwrap().unwrap().data,
            pattern(40_000, 3)
        );
        assert_eq!(hive.node(root.0).unwrap().max_value_data, 40_000);

        // Formats before 1.4 know no pieces: one cell of any size.
        let mut old = Hive::create(3).unwrap();
        let root = old.root();
        old.set_value(root, "huge", ValueType::BINARY, &pattern(40_000, 3))
            .unwrap();
        assert!(matches!(
            storage(&old, root, "huge"),
            Storage::Cell(_, 40_000)
        ));
        assert_eq!(
            reloaded(&old).value(root, "huge").unwrap().unwrap().data,
            pattern(40_000, 3)
        );
    }

    #[test]
    fn replacing_data_gives_back_what_is_no_longer_needed() {
        for minor in [3, 5] {
            let mut hive = Hive::create(minor).unwrap();
            let root = hive.root();
            hive.set_value(root, "other", ValueType::BINARY, &pattern(10, 0))
                .unwrap();
            let sizes = [
                1usize, 3000, 4, 12_000, 5, 0, 40_000, 16, 12, 16_345, 16_344, 70_000, 3,
            ];
            let mut cells = Vec::new();
            for (round, &len) in sizes.iter().enumerate() {
                let data = pattern(len, round);
                hive.set_value(root, "Value", ValueType(round as u32), &data)
                    .unwrap();
                let value = hive.value(root, "value").unwrap().unwrap();
                assert_eq!(
                    (value.value_type, &value.data),
                    (ValueType(round as u32), &data)
                );
                let summary = reloaded(&hive).verify().unwrap();
                cells.push(summary.cells);
            }
            // Root, descriptor, list of values, two values and the data of
            // the other value: nothing of the larger ones is left behind.
            assert_eq!(cells.last(), Some(&6));
            assert_eq!(hive.values(root).unwrap().len(), 2);
            // The spelling of the name is the one of the first time.
            hive.set_value(root, "VALUE", ValueType::NONE, &[]).unwrap();
            assert_eq!(hive.values(root).unwrap()[1].name, "Value");
        }
    }

    #[test]
    fn data_that_shrinks_stays_in_its_cell() {
        let mut hive = Hive::create(5).unwrap();
        let root = hive.root();
        hive.set_value(root, "v", ValueType::BINARY, &pattern(100, 1))
            .unwrap();
        let Storage::Cell(cell, 100) = storage(&hive, root, "v") else {
            panic!("one cell");
        };
        let free = hive.free_bytes();
        hive.set_value(root, "v", ValueType::BINARY, &pattern(20, 2))
            .unwrap();
        assert_eq!(storage(&hive, root, "v"), Storage::Cell(cell, 20));
        assert_eq!(hive.capacity(cell).unwrap(), 20);
        assert_eq!(hive.free_bytes(), free + 80);
        reloaded(&hive);
    }

    #[test]
    fn setting_what_is_there_already_changes_nothing() {
        let mut hive = Hive::create(5).unwrap();
        let root = hive.root();
        hive.set_value(root, "v", ValueType::BINARY, &pattern(100, 1))
            .unwrap();
        let mut hive = Hive::from_bytes(hive.into_bytes()).unwrap();
        hive.set_value(root, "V", ValueType::BINARY, &pattern(100, 1))
            .unwrap();
        assert!(!hive.delete_value(root, "missing").unwrap());
        assert_eq!(hive.create_key(root, "").unwrap(), root);
        assert!(!hive.is_modified());
        // Another type with the same data is a change.
        hive.set_value(root, "V", ValueType::NONE, &pattern(100, 1))
            .unwrap();
        assert!(hive.is_modified());
    }

    #[test]
    fn values_are_listed_in_the_order_they_were_made() {
        let mut hive = Hive::create(5).unwrap();
        hive.set_time(Some(77));
        let root = hive.root();
        let key = hive.create_key(root, "Key").unwrap();
        for (name, len) in [
            ("zulu", 2usize),
            ("", 7),
            ("Größe", 3),
            ("日本語", 30),
            ("alpha", 9),
        ] {
            hive.set_value(key, name, ValueType::BINARY, &pattern(len, 0))
                .unwrap();
        }
        let names = |hive: &Hive| -> Vec<String> {
            hive.values(key)
                .unwrap()
                .into_iter()
                .map(|value| value.name)
                .collect()
        };
        assert_eq!(names(&hive), ["zulu", "", "Größe", "日本語", "alpha"]);
        // The longest name counts in bytes of UTF-16, also for a name that
        // is stored with one byte per character.
        let node = hive.node(key.0).unwrap();
        assert_eq!(
            (node.values, node.max_value_name, node.max_value_data),
            (5, 10, 30)
        );

        // The flag for one byte per character, which Windows leaves out for
        // the value without a name.
        let flags = |name: &str| {
            let (_, offset) = hive.find_value(key.0, name).unwrap().unwrap();
            le::read_u16(hive.cell(offset).unwrap(), vk::FLAGS).unwrap()
        };
        assert_eq!(
            (
                flags("zulu"),
                flags(""),
                flags("GRÖSSE".replace("SS", "ß").as_str())
            ),
            (1, 0, 1)
        );
        assert_eq!(flags("日本語"), 0);

        hive.set_time(Some(99));
        assert!(hive.delete_value(key, "GRÖßE").unwrap());
        assert!(hive.delete_value(key, "").unwrap());
        assert!(!hive.delete_value(key, "").unwrap());
        assert_eq!(names(&hive), ["zulu", "日本語", "alpha"]);
        assert_eq!(hive.node(key.0).unwrap().written, 99);
        reloaded(&hive);

        // The longest name and value are forgotten with the last value only.
        for name in ["zulu", "日本語"] {
            assert!(hive.delete_value(key, name).unwrap());
        }
        let node = hive.node(key.0).unwrap();
        assert_eq!(
            (node.values, node.max_value_name, node.max_value_data),
            (1, 10, 30)
        );
        assert!(hive.delete_value(key, "ALPHA").unwrap());
        let node = hive.node(key.0).unwrap();
        assert_eq!((node.values, node.value_list), (0, NIL));
        assert_eq!((node.max_value_name, node.max_value_data), (0, 0));
        let summary = reloaded(&hive).verify().unwrap();
        assert_eq!((summary.keys, summary.values, summary.cells), (2, 0, 4));
    }

    #[test]
    fn names_and_data_have_limits() {
        let mut hive = Hive::create(5).unwrap();
        let root = hive.root();
        let longest = "v".repeat(MAX_VALUE_NAME);
        hive.set_value(root, &longest, ValueType::BINARY, &[1])
            .unwrap();
        assert_eq!(hive.value(root, &longest).unwrap().unwrap().data, [1]);
        assert!(matches!(
            hive.set_value(root, &format!("{longest}v"), ValueType::BINARY, &[1]),
            Err(Error::ValueNameTooLong(16384))
        ));
        // A name of that length that needs two bytes per character does not
        // fit into the 16 bits of its length field.
        let wide = "日".repeat(MAX_VALUE_NAME);
        hive.set_value(root, &wide, ValueType::BINARY, &[2])
            .unwrap();
        assert_eq!(hive.value(root, &wide).unwrap().unwrap().data, [2]);
        reloaded(&hive);
    }

    #[test]
    fn a_descriptor_that_counts_too_few_keys_is_not_given_up() {
        // DiscUtils makes a hive whose descriptor does not count the root key.
        let mut hive = Hive::create(3).unwrap();
        let root = hive.root();
        let security = hive.node(root.0).unwrap().security;
        hive.transact(|hive| hive.put_u32(security, sk::REFERENCES, 0))
            .unwrap();
        assert!(hive.verify().is_err());

        let key = hive.create_key(root, r"A\B").unwrap();
        assert_eq!(hive.security_cell(security).unwrap().0, 2);
        let top = hive.open_key(root, "A").unwrap().unwrap();
        hive.delete_key(key).unwrap();
        hive.delete_key(top).unwrap();
        // The root key still uses the descriptor, so it stays, with the
        // number of keys that it really has.
        assert_eq!(hive.security_cell(security).unwrap().0, 1);
        reloaded(&hive);
        hive.create_key(root, "After").unwrap();
        reloaded(&hive);
    }

    #[test]
    fn a_descriptor_that_no_key_uses_any_more_leaves_the_ring() {
        let mut hive = Hive::create(5).unwrap();
        let root = hive.root();
        let first = hive.node(root.0).unwrap().security;
        let key = hive.create_key(root, "Own").unwrap();
        // Give the key a descriptor of its own, as Windows does for a key
        // with other rights.
        let second = hive
            .transact(|hive| {
                let second = hive.alloc(sk::DESCRIPTOR + DEFAULT_SECURITY.len())?;
                let mut cell = hive.cell(first)?.to_vec();
                le::write_u32(&mut cell, sk::NEXT, first)?;
                le::write_u32(&mut cell, sk::PREVIOUS, first)?;
                le::write_u32(&mut cell, sk::REFERENCES, 1)?;
                hive.put(second, 0, &cell)?;
                hive.put_u32(first, sk::NEXT, second)?;
                hive.put_u32(first, sk::PREVIOUS, second)?;
                hive.put_u32(first, sk::REFERENCES, 1)?;
                hive.put_u32(key.0, nk::SECURITY, second)?;
                Ok(second)
            })
            .unwrap();
        assert_eq!(reloaded(&hive).verify().unwrap().security_descriptors, 2);

        // A key below it shares the descriptor of its own parent.
        let below = hive.create_key(key, "Below").unwrap();
        assert_eq!(hive.node(below.0).unwrap().security, second);
        assert_eq!(hive.security_cell(second).unwrap().0, 2);

        hive.delete_key(key).unwrap();
        assert!(!hive.is_cell(second));
        let cell = hive.cell(first).unwrap();
        assert_eq!(le::read_u32(cell, sk::NEXT).unwrap(), first);
        assert_eq!(le::read_u32(cell, sk::PREVIOUS).unwrap(), first);
        assert_eq!(reloaded(&hive).verify().unwrap().security_descriptors, 1);
    }

    #[test]
    fn an_empty_list_that_another_program_left_is_given_back() {
        let mut hive = Hive::create(3).unwrap();
        let root = hive.root();
        let parent = hive.create_key(root, "Parent").unwrap();
        let child = hive.create_key(parent, "Child").unwrap();
        // What DiscUtils leaves when the last sub-key of a key goes: a list
        // without entries that the key still refers to.
        let list = hive.node(parent.0).unwrap().subkey_list;
        hive.transact(|hive| {
            hive.put_u16(list, 2, 0)?;
            hive.put_u32(parent.0, nk::SUBKEYS, 0)?;
            let security = hive.node(child.0)?.security;
            hive.drop_security_reference(security, child.0)?;
            hive.release(child.0)
        })
        .unwrap();
        assert_eq!(hive.subkeys(parent).unwrap(), []);
        assert_eq!(hive.verify().unwrap().unreferenced_cells, 1);

        hive.create_key(parent, "Other").unwrap();
        assert!(!hive.is_cell(list) || hive.node(parent.0).unwrap().subkey_list == list);
        reloaded(&hive);
    }

    #[test]
    fn a_hive_that_is_out_of_order_is_still_read_and_edited() {
        // A list that is not sorted and has wrong hashes, as a careless
        // program could leave it.
        let mut hive = Hive::create(5).unwrap();
        let root = hive.root();
        for name in ["a", "b", "c"] {
            hive.create_key(root, name).unwrap();
        }
        let list = hive.node(root.0).unwrap().subkey_list;
        hive.transact(|hive| {
            let mut entries = hive.list(list)?.entries.to_vec();
            let (first, rest) = entries.split_at_mut(8);
            first.swap_with_slice(&mut rest[8..16]);
            entries[4..8].fill(0xEE);
            hive.put(list, 4, &entries)
        })
        .unwrap();
        assert!(hive.verify().is_err());

        let names = |hive: &Hive| -> Vec<String> {
            let keys = hive.subkeys(root).unwrap();
            keys.into_iter()
                .map(|key| hive.key_name(key).unwrap())
                .collect()
        };
        assert_eq!(names(&hive), ["c", "b", "a"]);
        for name in ["A", "B", "C"] {
            assert!(hive.open_key(root, name).unwrap().is_some());
        }
        let b = hive.open_key(root, "b").unwrap().unwrap();
        hive.delete_key(b).unwrap();
        assert_eq!(
            hive.create_key(root, "C").unwrap(),
            hive.open_key(root, "c").unwrap().unwrap()
        );
        assert_eq!(names(&hive), ["c", "a"]);
    }
}
