//! Reading, patching and rebuilding the Qualcomm UEFI firmware volume of Lumia phones.
//!
//! Ported from `UEFI.cs` and from the `LZMA` class in `LZMA.cs` of WPinternals,
//! Copyright (c) 2018, Rene Lergner - @Heathcliff74xda, MIT licensed.
//!
//! The UEFI partition of a Lumia phone holds a Qualcomm image header and a
//! firmware volume. One file of that volume holds an LZMA-compressed inner
//! volume, and the files of the inner volume are the EFI drivers and
//! applications of the boot loader. [`Uefi`] parses such an image, hands out
//! and replaces the EFI files, applies the patches that switch off the
//! signature checks, and builds a new image.
//!
//! This is a port that keeps the behaviour of the C# code, including where
//! that code is wrong, so that both give the same bytes for the same input.
//! The documentation of each method lists what is kept. There are two
//! differences:
//!
//! - Where the C# code runs into a .NET exception, or does not return at all
//!   because an entry of size zero keeps it in a loop, this crate returns an
//!   [`Error`]. No input makes it panic.
//! - The LZMA encoder is another one. See [`lzma::compress`].
//!
//! ```
//! # fn patch(image: &[u8]) -> wpi_uefi::Result<Vec<u8>> {
//! let mut uefi = wpi_uefi::Uefi::parse(image)?;
//! for file in uefi.files() {
//!     println!("{} {:?} {} bytes", file.guid, file.name, file.size);
//! }
//! uefi.patch()
//! # }
//! ```

mod cs;
mod error;
mod uefi;

pub mod lzma;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod testutil;

pub use error::{Error, Image, Result};
pub use uefi::{EfiFile, Layout, Uefi};
pub use wpi_bytes::Guid;
