//! Reading keys and values.

use crate::Result;
use crate::hive::{Hive, Key, NIL};
use crate::names;
use crate::value::{Value, ValueType};

/// What a hive records about one key.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct KeyInfo {
    /// The name of the key, without the names of the keys above it.
    pub name: String,
    /// The class name, a text that Windows stores with a key and hardly ever
    /// uses.
    pub class_name: Option<String>,
    /// The flags of the key node, such as 0x20 for a name that is stored with
    /// one byte per character and 0x04 for the root key of a hive.
    pub flags: u16,
    /// When the key was last written, as a Windows file time (100 ns units
    /// since 1601, UTC).
    pub last_written: u64,
    /// The key above this one. `None` for the root key.
    pub parent: Option<Key>,
    /// The number of sub-keys.
    pub subkey_count: u32,
    /// The number of values.
    pub value_count: u32,
    /// The length of the longest name of a sub-key, in bytes of UTF-16, as
    /// the key records it for programs that ask how large a buffer they need.
    ///
    /// Windows and this crate raise the three lengths when something longer
    /// comes and forget them when the last sub-key or value goes, so they can
    /// be larger than what the key holds now. DiscUtils does not keep them.
    pub max_subkey_name_len: u32,
    /// The length of the longest name of a value, in bytes of UTF-16.
    pub max_value_name_len: u32,
    /// The length of the longest data of a value, in bytes.
    pub max_value_data_len: u32,
}

impl Hive {
    /// What the hive records about a key.
    pub fn key_info(&self, key: Key) -> Result<KeyInfo> {
        let node = self.node(key.0)?;
        Ok(KeyInfo {
            name: node.name.to_text(),
            class_name: self.class_name(&node)?,
            flags: node.flags,
            last_written: node.written,
            // Not every hive marks its root key with a flag: the boot
            // configuration data of a Lumia does not.
            parent: (key.0 != self.root_offset()).then_some(Key(node.parent)),
            subkey_count: node.subkeys,
            value_count: node.values,
            // Windows keeps flags of its own in the upper half of this one.
            max_subkey_name_len: node.max_name & 0xFFFF,
            max_value_name_len: node.max_value_name,
            max_value_data_len: node.max_value_data,
        })
    }

    /// The name of a key, without the names of the keys above it.
    pub fn key_name(&self, key: Key) -> Result<String> {
        Ok(self.node(key.0)?.name.to_text())
    }

    /// The sub-keys of a key, in the order in which the hive lists them:
    /// sorted by name without regard to case, as long as the hive is in
    /// order.
    pub fn subkeys(&self, key: Key) -> Result<Vec<Key>> {
        let keys = self.subkey_offsets(&self.node(key.0)?)?;
        for &key in &keys {
            self.node(key)?;
        }
        Ok(keys.into_iter().map(Key).collect())
    }

    /// Follows a path of key names, separated by backslashes, down from
    /// `key`. Names are compared without regard to case. The empty path is
    /// the key itself.
    ///
    /// Returns `None` when a key of the path does not exist.
    pub fn open_key(&self, key: Key, path: &str) -> Result<Option<Key>> {
        let mut current = key.0;
        self.node(current)?;
        if path.is_empty() {
            return Ok(Some(key));
        }
        for name in path.split('\\') {
            let name: Vec<u16> = name.encode_utf16().collect();
            match self.find_subkey(&self.node(current)?, &name)? {
                Some(next) => current = next,
                None => return Ok(None),
            }
        }
        Ok(Some(Key(current)))
    }

    /// The values of a key with their data, in the order in which the hive
    /// lists them.
    pub fn values(&self, key: Key) -> Result<Vec<Value>> {
        let node = self.node(key.0)?;
        self.value_offsets(&node)?
            .into_iter()
            .map(|offset| self.read_value(offset))
            .collect()
    }

    /// The value with this name; the empty name is the default value of the
    /// key. Names are compared without regard to case.
    ///
    /// Returns `None` when the key has no such value.
    pub fn value(&self, key: Key, name: &str) -> Result<Option<Value>> {
        match self.find_value(key.0, name)? {
            Some((_, offset)) => Ok(Some(self.read_value(offset)?)),
            None => Ok(None),
        }
    }

    /// The security descriptor of a key, in the self-relative binary form of
    /// Windows. Keys share descriptors; a new key gets the one of its parent.
    ///
    /// Returns `None` for a key without a descriptor, which Windows does not
    /// accept in a hive.
    pub fn security_descriptor(&self, key: Key) -> Result<Option<Vec<u8>>> {
        let security = self.node(key.0)?.security;
        if security == NIL {
            return Ok(None);
        }
        Ok(Some(self.security_cell(security)?.1.to_vec()))
    }

    /// The position in the list of values and the offset of the value with
    /// this name.
    pub(crate) fn find_value(&self, key: u32, name: &str) -> Result<Option<(usize, u32)>> {
        let offsets = self.value_offsets(&self.node(key)?)?;
        for (index, offset) in offsets.into_iter().enumerate() {
            if names::same(self.value_cell(offset)?.name.units(), name.encode_utf16()) {
                return Ok(Some((index, offset)));
            }
        }
        Ok(None)
    }

    fn read_value(&self, offset: u32) -> Result<Value> {
        let value = self.value_cell(offset)?;
        let storage = self.storage(offset, &value)?;
        Ok(Value {
            name: value.name.to_text(),
            value_type: ValueType(value.value_type),
            data: self.read_storage(&storage)?,
        })
    }
}
