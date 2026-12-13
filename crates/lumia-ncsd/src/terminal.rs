//! The answer to a terminal challenge.

use wpi_bytes::{le, slice};

use crate::Error;

/// Number of the node that holds all others.
const ROOT_NODE: i32 = 0x10000;
/// Number of the node with the public id of the phone.
const PUBLIC_ID_NODE: i32 = 3;
/// Number of the node with the hash of the root key.
const ROOT_KEY_HASH_NODE: i32 = 7;
/// A node starts with its number and the size of its data, 32 bits each.
const NODE_HEADER_SIZE: usize = 8;

/// What a phone answers to a terminal challenge: a list of numbered entries,
/// of which the public id and the hash of the root key are known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalResponse {
    entries: Vec<(i32, Vec<u8>)>,
}

impl TerminalResponse {
    /// Reads the entries from the bytes of a response.
    ///
    /// The original returns a response without entries for bytes that are no
    /// terminal response, and fails on an entry that is cut off or that comes
    /// twice. All of that is [`Error::BadTerminalResponse`] here.
    pub fn parse(data: &[u8]) -> Result<Self, Error> {
        let bad = |_| Error::BadTerminalResponse;
        let size_of = |size: i32| usize::try_from(size).map_err(|_| Error::BadTerminalResponse);

        if le::read_i32(data, 0).map_err(bad)? != ROOT_NODE {
            return Err(Error::BadTerminalResponse);
        }
        let end = NODE_HEADER_SIZE + size_of(le::read_i32(data, 4).map_err(bad)?)?;
        if end > data.len() {
            return Err(Error::BadTerminalResponse);
        }

        let mut entries: Vec<(i32, Vec<u8>)> = Vec::new();
        let mut index = NODE_HEADER_SIZE;
        while index < end {
            let number = le::read_i32(data, index).map_err(bad)?;
            let size = size_of(le::read_i32(data, index + 4).map_err(bad)?)?;
            // Like the original, an entry only has to fit the response, not the root node.
            let content = slice(data, index + NODE_HEADER_SIZE, size).map_err(bad)?;
            if entries.iter().any(|(existing, _)| *existing == number) {
                return Err(Error::BadTerminalResponse);
            }
            entries.push((number, content.to_vec()));
            index += NODE_HEADER_SIZE + size;
        }
        Ok(Self { entries })
    }

    /// The data of the entry with this number.
    pub fn entry(&self, number: i32) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|(existing, _)| *existing == number)
            .map(|(_, data)| data.as_slice())
    }

    /// All entries, in the order of the response.
    pub fn entries(&self) -> impl Iterator<Item = (i32, &[u8])> {
        self.entries
            .iter()
            .map(|(number, data)| (*number, data.as_slice()))
    }

    /// The public id of the phone.
    pub fn public_id(&self) -> Option<&[u8]> {
        self.entry(PUBLIC_ID_NODE)
    }

    /// The hash of the root key that the phone trusts.
    pub fn root_key_hash(&self) -> Option<&[u8]> {
        self.entry(ROOT_KEY_HASH_NODE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(number: i32, data: &[u8]) -> Vec<u8> {
        let mut out = number.to_le_bytes().to_vec();
        out.extend(i32::try_from(data.len()).unwrap().to_le_bytes());
        out.extend(data);
        out
    }

    #[test]
    fn entries_are_found_by_number() {
        let body = [
            node(1, &[9]),
            node(3, &[0xA5; 20]),
            node(7, &[0x5A; 32]),
            node(9, &[]),
        ]
        .concat();
        let response = TerminalResponse::parse(&node(ROOT_NODE, &body)).unwrap();
        assert_eq!(response.public_id(), Some(&[0xA5; 20][..]));
        assert_eq!(response.root_key_hash(), Some(&[0x5A; 32][..]));
        assert_eq!(response.entry(9), Some(&[][..]));
        assert_eq!(response.entry(2), None);
        let numbers: Vec<i32> = response.entries().map(|(number, _)| number).collect();
        assert_eq!(numbers, [1, 3, 7, 9]);
    }

    #[test]
    fn an_empty_response_has_no_entries() {
        let response = TerminalResponse::parse(&node(ROOT_NODE, &[])).unwrap();
        assert_eq!(response.public_id(), None);
        assert_eq!(response.root_key_hash(), None);
        assert_eq!(response.entries().count(), 0);
    }

    #[test]
    fn bytes_after_the_root_node_are_ignored() {
        let mut data = node(ROOT_NODE, &node(3, &[1, 2]));
        data.extend([0xFF; 5]);
        let response = TerminalResponse::parse(&data).unwrap();
        assert_eq!(response.public_id(), Some(&[1, 2][..]));
    }

    #[test]
    fn broken_responses_are_errors() {
        let good = node(ROOT_NODE, &node(3, &[1, 2, 3, 4]));
        let mut wrong_root = good.clone();
        wrong_root[0] = 1;
        let mut negative_size = good.clone();
        negative_size[4..8].copy_from_slice(&(-1i32).to_le_bytes());
        let mut entry_too_long = good.clone();
        entry_too_long[12..16].copy_from_slice(&5i32.to_le_bytes());
        let mut entry_negative = good.clone();
        entry_negative[12..16].copy_from_slice(&(-4i32).to_le_bytes());
        let twice = node(ROOT_NODE, &[node(3, &[1]), node(3, &[2])].concat());
        // The root node says that five more bytes follow, which is half an entry.
        let half_header = node(ROOT_NODE, &[3, 0, 0, 0, 0]);
        for data in [
            &[][..],
            &good[..7],
            &good[..good.len() - 1],
            &wrong_root,
            &negative_size,
            &entry_too_long,
            &entry_negative,
            &twice,
            &half_header,
        ] {
            assert!(
                matches!(
                    TerminalResponse::parse(data),
                    Err(Error::BadTerminalResponse)
                ),
                "{data:02X?}"
            );
        }
    }
}
