//! Qualcomm boot image parsing: MBN and ELF partitions, root key hashes,
//! emergency programmers and the SBL patches.
//!
//! Ported from `QualcommPartition.cs`, `QualcommLoader.cs`, `SBL1.cs`,
//! `SBL2.cs` and `SBL3.cs` of WPinternals,
//! Copyright (c) 2018, Rene Lergner - @Heathcliff74xda, MIT licensed.
//!
//! - [`QualcommPartition`] reads the header of a boot image and computes the
//!   root key hash from its certificate chain.
//! - [`parse_loader`] and [`possible_loaders_for_root_key_hash`] pick the
//!   emergency programmers that a phone accepts. [`parse_intel_hex`] decodes
//!   the programmers that are stored as Intel HEX.
//! - [`Sbl1`], [`Sbl2`] and [`Sbl3`] hold the Secure Boot hack for Bootloader
//!   Spec A: the generated sector and the two patches.
//!
//! The output of these functions ends up in the boot chain of a phone, so the
//! port follows the C# code to the byte, including its 32-bit wrapping
//! arithmetic and its quirks. The quirks are named in the documentation of
//! each function. Where the C# code throws on malformed data, the functions
//! here return an [`Error`] or `None`. They do not panic.

mod dotnet_text;
mod error;
mod loader;
mod partition;
mod sbl1;
mod sbl2;
mod sbl3;

pub use error::{Error, Result};
pub use loader::{
    MAX_LOADER_FILE_SIZE, parse_intel_hex, parse_loader, possible_loaders_for_root_key_hash,
};
pub use partition::{QualcommPartition, QualcommPartitionHeaderType};
pub use sbl1::Sbl1;
pub use sbl2::Sbl2;
pub use sbl3::Sbl3;
