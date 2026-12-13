//! What the tests of this crate share.

#![allow(dead_code)]

use wpi_reghive::{Hive, Key, Result};

/// Keys are not followed deeper than this, so that a damaged hive whose keys
/// form a circle ends the walk.
pub const MAX_DEPTH: usize = 64;

/// Every key of a hive with its path, in depth-first order, sub-keys in the
/// order of the hive. The root key has the empty path.
pub fn walk(hive: &Hive) -> Result<Vec<(String, Key)>> {
    let mut keys = Vec::new();
    let mut pending = vec![(String::new(), hive.root(), 0)];
    while let Some((path, key, depth)) = pending.pop() {
        assert!(
            depth <= MAX_DEPTH,
            "keys are nested deeper than {MAX_DEPTH} levels"
        );
        for child in hive.subkeys(key)?.into_iter().rev() {
            let name = hive.key_name(child)?;
            let child_path = if path.is_empty() {
                name
            } else {
                format!("{path}\\{name}")
            };
            pending.push((child_path, child, depth + 1));
        }
        keys.push((path, key));
    }
    Ok(keys)
}

/// The checksum that Windows expects in the header of a hive.
pub fn header_checksum(bytes: &[u8]) -> u32 {
    let sum = bytes[..0x1FC]
        .as_chunks::<4>()
        .0
        .iter()
        .fold(0u32, |sum, word| sum ^ u32::from_le_bytes(*word));
    match sum {
        0 => 1,
        u32::MAX => u32::MAX - 1,
        sum => sum,
    }
}

/// Sets the checksum of the header after a test changed a field of it.
pub fn fix_checksum(bytes: &mut [u8]) {
    let sum = header_checksum(bytes);
    bytes[0x1FC..0x200].copy_from_slice(&sum.to_le_bytes());
}

/// Bytes that are easy to recognise: byte `i` is `i * 7 + seed`.
pub fn pattern(len: usize, seed: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 + seed) as u8).collect()
}

/// A small generator of random numbers, the same on every run.
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number from 0 up to, but not including, `limit`.
    pub fn below(&mut self, limit: usize) -> usize {
        (self.next() >> 16) as usize % limit
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}
