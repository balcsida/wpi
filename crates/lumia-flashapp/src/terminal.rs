//! The answer of the phone to a terminal challenge.

use std::collections::BTreeMap;

use wpi_bytes::le;

use crate::error::Error;

/// Number of the node that holds all others.
const ROOT_NODE: u32 = 0x1_0000;
/// Number of the node with the public ID of the phone.
const PUBLIC_ID_NODE: u32 = 3;
/// Number of the node with the hash of the root key.
const ROOT_KEY_HASH_NODE: u32 = 7;

/// What the phone says about itself in answer to a terminal challenge.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TerminalResponse {
    /// Every node of the answer by its number.
    pub raw_entries: BTreeMap<u32, Vec<u8>>,
    /// The public ID of the phone, when the answer has it.
    pub public_id: Option<Vec<u8>>,
    /// The hash of the root key of the phone, when the answer has it.
    pub root_key_hash: Option<Vec<u8>>,
}

impl TerminalResponse {
    /// Reads the nodes that start at `offset` of `buffer`.
    ///
    /// A node is a number and a size, both 32 bits little endian, and then
    /// its data. The node at `offset` has to be the root node and holds the
    /// others. Data without a root node gives a response without entries, as
    /// in the original; a node that does not fit in the data, or a number
    /// that comes twice, is an error.
    pub fn parse(buffer: &[u8], offset: usize) -> Result<Self, Error> {
        let mut response = Self::default();

        let root_fits = offset.checked_add(8).is_some_and(|end| buffer.len() >= end);
        if root_fits {
            let number = le::read_u32(buffer, offset)?;
            // The sizes are signed in the original: a negative size of the
            // root gives no entries, a negative size of another node fails.
            let size = i64::from(le::read_i32(buffer, offset + 4)?);
            let mut index = offset as i64 + 8;
            let end = index + size;
            if number == ROOT_NODE && end <= buffer.len() as i64 {
                while index < end {
                    let at = index as usize;
                    let number = le::read_u32(buffer, at)?;
                    let size = usize::try_from(le::read_i32(buffer, at + 4)?)
                        .map_err(|_| Error::BadAnswer)?;
                    let data = wpi_bytes::slice(buffer, at + 8, size)?.to_vec();
                    if response.raw_entries.insert(number, data).is_some() {
                        return Err(Error::BadAnswer);
                    }
                    index += size as i64 + 8;
                }
            }
        }

        response.public_id = response.raw_entries.get(&PUBLIC_ID_NODE).cloned();
        response.root_key_hash = response.raw_entries.get(&ROOT_KEY_HASH_NODE).cloned();
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(number: u32, data: &[u8]) -> Vec<u8> {
        let mut node = number.to_le_bytes().to_vec();
        node.extend_from_slice(&(data.len() as u32).to_le_bytes());
        node.extend_from_slice(data);
        node
    }

    #[test]
    fn reads_the_nodes_under_the_root() {
        let mut inner = node(3, &[0xAA; 20]);
        inner.extend(node(7, &[0xBB; 32]));
        inner.extend(node(0x20, &[]));
        let mut buffer = vec![0xEE; 5];
        buffer.extend(node(ROOT_NODE, &inner));

        let response = TerminalResponse::parse(&buffer, 5).unwrap();
        assert_eq!(response.raw_entries.len(), 3);
        assert_eq!(response.public_id.as_deref(), Some(&[0xAA; 20][..]));
        assert_eq!(response.root_key_hash.as_deref(), Some(&[0xBB; 32][..]));
        assert_eq!(response.raw_entries[&0x20], Vec::<u8>::new());
    }

    #[test]
    fn data_without_a_root_node_has_no_entries() {
        let other_root = node(0x2_0000, &node(3, &[1]));
        for buffer in [
            &[][..],
            &[0; 7][..],
            &other_root[..],
            // A root that claims more than there is.
            &node(ROOT_NODE, &node(3, &[1]))[..16],
        ] {
            let response = TerminalResponse::parse(buffer, 0).unwrap();
            assert_eq!(response, TerminalResponse::default());
        }
        assert_eq!(
            TerminalResponse::parse(&[0; 16], usize::MAX).unwrap(),
            TerminalResponse::default()
        );
    }

    #[test]
    fn broken_nodes_are_errors() {
        // The node inside the root is cut off.
        let mut cut = node(ROOT_NODE, &node(3, &[1, 2, 3, 4]));
        cut[4] = 0x20;
        cut.resize(0x28, 0);
        cut[12] = 0xFF;
        assert!(matches!(
            TerminalResponse::parse(&cut, 0),
            Err(Error::BadAnswer)
        ));

        // The same number twice.
        let mut twice = node(3, &[1]);
        twice.extend(node(3, &[2]));
        assert!(matches!(
            TerminalResponse::parse(&node(ROOT_NODE, &twice), 0),
            Err(Error::BadAnswer)
        ));

        // A negative size.
        let mut negative = node(ROOT_NODE, &node(3, &[1, 2, 3, 4]));
        negative[12..16].copy_from_slice(&(-1i32).to_le_bytes());
        assert!(matches!(
            TerminalResponse::parse(&negative, 0),
            Err(Error::BadAnswer)
        ));
    }
}
