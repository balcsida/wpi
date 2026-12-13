//! Reads and edits Windows registry hive files, and the boot configuration
//! data (BCD) that Windows keeps in one.
//!
//! A hive is the file format behind the registry: a tree of keys, each with
//! named values. The boot loader of a Windows phone reads its settings from
//! such a file, `EFI\Microsoft\Boot\BCD` on the partition EFIESP, and
//! unlocking or relocking the boot loader of a Lumia changes two settings in
//! it. The original tool does that with the DiscUtils library; this crate
//! does it on its own, on every system, and writes what Windows itself would
//! write.
//!
//! [`Hive`] holds a whole hive in memory. It is made from the bytes of a file
//! ([`Hive::from_bytes`]), from a stream ([`Hive::read_from`]) or from nothing
//! ([`Hive::create`]), is read and edited through [`Key`] handles, and is
//! turned back into bytes ([`Hive::into_bytes`]) or written to a stream as a
//! whole ([`Hive::write_to`]) or in the blocks that changed
//! ([`Hive::write_changes_to`]). The module [`bcd`] reads and changes the
//! objects and elements of a BCD store and has the two edits of the unlock
//! and relock flows.
//!
//! A damaged hive gives an [`Error`], never a panic. Opening checks the
//! header, the hive bins and the cells; each call checks what it touches;
//! [`Hive::verify`] checks everything.
//!
//! What is not here: transaction logs (a hive that Windows did not finish
//! writing is refused, as DiscUtils refuses it), volatile keys and symbolic
//! links (they exist in the memory of a running Windows only and are read as
//! ordinary keys and values), and changing class names or security
//! descriptors.

#![forbid(unsafe_code)]

pub mod bcd;
mod cells;
mod edit;
mod error;
mod hive;
mod names;
mod tree;
mod value;
mod verify;

pub use error::{Error, Result};
pub use hive::{Hive, Key};
pub use tree::KeyInfo;
pub use value::{Value, ValueType, multi_string_data, string_data};
pub use verify::Summary;
