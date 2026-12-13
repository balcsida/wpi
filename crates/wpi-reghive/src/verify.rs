//! Checking a whole hive.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use wpi_bytes::le;

use crate::cells::{Storage, sk};
use crate::hive::{Bitmap, Hive, NIL};
use crate::names;
use crate::{Error, Result};

/// What [`Hive::verify`] counted in a hive that is in order.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Summary {
    /// The number of keys, the root key included.
    pub keys: u64,
    /// The number of values.
    pub values: u64,
    /// The number of security descriptors that keys refer to.
    pub security_descriptors: u64,
    /// The number of cells in use.
    pub cells: u64,
    /// The number of cells in use that no key, value or list refers to. They
    /// do no harm and waste space; DiscUtils leaves some behind, Windows and
    /// this crate do not.
    pub unreferenced_cells: u64,
    /// The size of all free cells together.
    pub free_bytes: u64,
}

impl Hive {
    /// Walks every key and value from the root and checks what Windows
    /// relies on when it loads a hive and looks up a key.
    ///
    /// Every reference has to name a cell of the right kind that nothing
    /// else uses. Every key has to refer back to its parent, to have a
    /// security descriptor, and to have as many sub-keys as it says, in the
    /// order of their names and with the right name hash or hint in the
    /// list. A key cannot have two values of one name. The data of every
    /// value has to be where the value says. The reference count of every
    /// security descriptor has to be the number of keys that use it, and the
    /// descriptors have to be linked into a ring.
    ///
    /// [`Hive::from_bytes`] checks the header, the hive bins and the cells
    /// only, and the functions that read or change a key check what they
    /// touch.
    pub fn verify(&self) -> Result<Summary> {
        let mut summary = Summary::default();
        let mut used = Bitmap::default();
        let mut claim = |offset: u32| {
            // Asked first, so that a wild offset in a damaged hive does not
            // make the map of used cells as large as the offset.
            if !self.is_cell(offset) {
                return Err(Error::corrupt(
                    offset,
                    "this is not the start of a cell in use",
                ));
            }
            if used.get(offset) {
                return Err(Error::corrupt(offset, "this cell is used twice"));
            }
            used.set(offset, true);
            Ok(())
        };
        // How many keys refer to each security descriptor.
        let mut security: BTreeMap<u32, u32> = BTreeMap::new();

        // Keys that are still to be checked, each with its parent.
        let mut pending = vec![(self.root_offset(), None)];
        while let Some((key, parent)) = pending.pop() {
            claim(key)?;
            let node = self.node(key)?;
            summary.keys += 1;
            if parent.is_some_and(|parent| parent != node.parent) {
                return Err(Error::corrupt(
                    key,
                    "the key does not refer back to its parent",
                ));
            }
            if parent.is_some() && node.name.is_empty() {
                return Err(Error::corrupt(key, "the key has no name"));
            }

            if node.class != NIL {
                claim(node.class)?;
                self.class_name(&node)?;
            }
            if node.security == NIL {
                return Err(Error::corrupt(key, "the key has no security descriptor"));
            }
            self.security_cell(node.security)?;
            *security.entry(node.security).or_default() += 1;

            let values = self.value_offsets(&node)?;
            if !values.is_empty() {
                claim(node.value_list)?;
            }
            let mut value_names = BTreeSet::new();
            for offset in values {
                claim(offset)?;
                let value = self.value_cell(offset)?;
                match self.storage(offset, &value)? {
                    Storage::Inline(..) | Storage::Empty => {}
                    Storage::Cell(cell, _) => claim(cell)?,
                    Storage::Big {
                        header,
                        list,
                        pieces,
                        ..
                    } => {
                        claim(header)?;
                        claim(list)?;
                        for piece in pieces {
                            claim(piece)?;
                        }
                    }
                }
                let name: Vec<u16> = value.name.units().map(names::upcase).collect();
                if !value_names.insert(name) {
                    return Err(Error::corrupt(
                        offset,
                        "the key has two values of this name",
                    ));
                }
                summary.values += 1;
            }

            let (root, leaves) = self.leaves(&node)?;
            if let Some(root) = root {
                claim(root)?;
            }
            let mut listed = 0u64;
            let mut previous: Option<u32> = None;
            for leaf in leaves {
                claim(leaf)?;
                let list = self.list(leaf)?;
                for index in 0..list.count {
                    let child = list.target(index)?;
                    let child_node = self.node(child)?;
                    if let Some(previous) = previous
                        && names::compare(
                            self.node(previous)?.name.units(),
                            child_node.name.units(),
                        ) != Ordering::Less
                    {
                        return Err(Error::corrupt(
                            child,
                            "the sub-keys of a key are not in the order of their names",
                        ));
                    }
                    if list.kind.entry_size() == 8
                        && !list
                            .kind
                            .accepts(list.hint(index)?, child_node.name.units())
                    {
                        return Err(Error::corrupt(
                            leaf,
                            "a list of sub-keys holds a wrong name hash or hint",
                        ));
                    }
                    previous = Some(child);
                    pending.push((child, Some(key)));
                    listed += 1;
                }
            }
            if listed != u64::from(node.subkeys) {
                return Err(Error::corrupt(
                    key,
                    "the number of sub-keys is not the number in the lists",
                ));
            }
        }

        for (&offset, &keys) in &security {
            claim(offset)?;
            let (references, _) = self.security_cell(offset)?;
            if references != keys {
                return Err(Error::corrupt(
                    offset,
                    "the reference count of a security descriptor is not the number of its keys",
                ));
            }
            let cell = self.cell(offset)?;
            let next = le::read_u32(cell, sk::NEXT)?;
            let previous = le::read_u32(cell, sk::PREVIOUS)?;
            self.security_cell(next)?;
            self.security_cell(previous)?;
            if le::read_u32(self.cell(next)?, sk::PREVIOUS)? != offset
                || le::read_u32(self.cell(previous)?, sk::NEXT)? != offset
            {
                return Err(Error::corrupt(
                    offset,
                    "the ring of security descriptors is broken",
                ));
            }
        }
        summary.security_descriptors = security.len() as u64;

        for offset in self.live_cells() {
            summary.cells += 1;
            if !used.get(offset) {
                summary.unreferenced_cells += 1;
            }
        }
        summary.free_bytes = self.free_bytes();
        Ok(summary)
    }
}
