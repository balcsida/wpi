//! The WPinternals patch engine: patch definitions matched to files by hash and applied as byte overwrites.
//!
//! Ported from `PatchEngine.cs` of WPinternals,
//! Copyright (c) 2018, Rene Lergner - @Heathcliff74xda, MIT licensed.
//!
//! A patch definition lists, for every supported version of the operating
//! system, the files to change, their SHA-1 before and after, and the bytes
//! to overwrite at fixed offsets. [`PatchEngine`] loads the definitions from
//! `PatchDefinitions.xml`, finds the version that the files of a target
//! belong to, and applies or removes the patch.
//!
//! The files are reached through a [`PatchTarget`]. [`DirTarget`] is the
//! target for a directory of the host: a mounted phone volume or an
//! extracted image. [`FatTarget`] is the target for a FAT file system that is
//! read and written directly: the image of an EFIESP partition, or that
//! partition of a phone in Mass Storage mode.
//!
//! ```no_run
//! use wpi_patch::{DirTarget, PatchEngine};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let xml = std::fs::read_to_string("PatchDefinitions.xml")?;
//! let engine = PatchEngine::from_xml(&xml)?;
//!
//! let mut efiesp = DirTarget::new("/mnt/phone/EFIESP");
//! match engine.patch(&mut efiesp, "SecureBootHack-V2-EFIESP")? {
//!     Some(report) => println!("patched for {}", report.description),
//!     None => println!("no supported version found"),
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # What is not ported
//!
//! - Taking ownership of the files and changing their access rights on a
//!   live Windows volume (`FilePatcher.StartPatching` and `Privileges.cs`).
//!   [`PatchTarget::start_patching`] and [`PatchTarget::finish_patching`]
//!   are the hooks for a backend that does it.
//! - `TargetRedirections`, a list that the C# never fills, and
//!   `WriteDefinitions`, which the C# never calls.
//! - The log lines. [`PatchReport`] holds what they said.

mod engine;
mod error;
#[cfg(feature = "fat")]
mod fat;
mod model;
mod target;
mod xml;

#[cfg(test)]
mod tests;

pub use engine::{FileAction, FileOutcome, PatchEngine, PatchReport};
pub use error::{Error, Result};
#[cfg(feature = "fat")]
pub use fat::FatTarget;
pub use model::{Patch, PatchDefinition, TargetFile, TargetVersion};
pub use target::{DirTarget, FileDigest, PatchTarget, split_relative_path};
