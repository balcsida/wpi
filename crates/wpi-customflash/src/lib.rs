//! The computation of the custom flash of a Lumia, without any I/O.
//!
//! WPinternals writes data to any place of the disk of a Lumia through its
//! flash application, which normally only takes signed FFU images. It has
//! two ways to do that, both in the C# view models:
//!
//! - The **newer method** ([`v3`], `LumiaV3CustomFlash`) makes an FFU on the
//!   spot with a catalog that is not signed. It works when the flash app
//!   skips the signature check.
//! - The **older method** ([`v2`], `LumiaV2CustomFlashInternal`) sends the
//!   signed headers of a real FFU of the phone and then overflows a pool
//!   allocation of the flash app with an exploit header, so that the headers
//!   in memory get new write descriptors and hashes for the data to write.
//!   Where the allocation lands depends on the phone, so the method searches
//!   for a working setting (a flashing profile), restarting the phone after
//!   every failed attempt. [`memory`] is the model of the memory pool that
//!   the exploit header is cut from.
//!
//! [`dispatch`] holds the choice between them (`LumiaV2CustomFlash`).
//!
//! This crate builds the bytes and the order of the calls. The caller talks
//! to the phone (`LumiaFlashAppModel` in the C#, the `lumia-flashapp` crate
//! in the port) and does the waiting. The documentation of [`dispatch`],
//! [`v3::plan`] and [`v2`] lists, step by step, which call of
//! `LumiaFlashAppModel` each piece goes to and what the C# does around it.

mod command;
pub mod dispatch;
mod error;
pub mod memory;
pub mod payload;
pub mod v2;
pub mod v3;

pub use command::{ChunkBuffer, Command, PayloadData, Piece};
pub use error::{Error, Result};
pub use payload::{FlashPart, FlashingPayload};

/// Size of a sector of the disk of a Lumia.
pub const SECTOR_SIZE: u32 = 0x200;

/// The bits of the options byte of the FFU header commands (`FlashOptions`).
pub mod flash_options {
    /// Do not write (engineering phones only).
    pub const SKIP_WRITE: u8 = 1;
    /// Do not check hashes.
    pub const SKIP_HASH_CHECK: u8 = 2;
    /// Do not check the platform ID.
    pub const SKIP_ID_CHECK: u8 = 4;
    /// Do not check the signature of the catalog.
    pub const SKIP_SIGNATURE_CHECK: u8 = 8;
}

/// The bits of `SecureFfuSupportedProtocolMask` (`FfuProtocol`).
pub mod ffu_protocol {
    /// Synchronous protocol 1.
    pub const SYNC_V1: u16 = 1;
    /// Asynchronous protocol 1.
    pub const ASYNC_V1: u16 = 2;
    /// Synchronous protocol 2: header in parts, payloads of several chunks.
    pub const SYNC_V2: u16 = 4;
    /// Asynchronous protocol 2.
    pub const ASYNC_V2: u16 = 8;
    /// Asynchronous protocol 3.
    pub const ASYNC_V3: u16 = 16;
}

/// What the flash application reported, as far as the custom flash uses it
/// (`LumiaFlashAppPhoneInfo`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhoneFlashInfo {
    /// `PlatformID`.
    pub platform_id: String,
    /// `WriteBufferSize`: the most data the flash app takes in one payload.
    pub write_buffer_size: u32,
    /// `EmmcSizeInSectors`.
    pub emmc_size_in_sectors: u32,
    /// `FlashAppProtocolVersionMajor`.
    pub flash_app_protocol_version_major: u8,
    /// `FlashAppProtocolVersionMinor`.
    pub flash_app_protocol_version_minor: u8,
    /// `SecureFfuSupportedProtocolMask` (see [`ffu_protocol`]).
    pub secure_ffu_supported_protocol_mask: u16,
    /// `UefiSecureBootEnabled`.
    pub uefi_secure_boot_enabled: bool,
    /// `IsBootloaderSecure`. When it is false the header commands carry
    /// [`flash_options::SKIP_SIGNATURE_CHECK`].
    pub is_bootloader_secure: bool,
}

/// What the older method needs of the FFU image it borrows the signed
/// headers from (`FFU` in the C#).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceFfu {
    /// Size of a chunk of the image.
    pub chunk_size: u32,
    /// Security header, catalog and hash table, padded to chunks.
    pub security_header: Vec<u8>,
    /// Image header and manifest, padded to chunks.
    pub image_header: Vec<u8>,
    /// Store header and descriptors, padded to chunks.
    pub store_header: Vec<u8>,
    /// Number of chunks of payload in the file.
    pub total_chunk_count: u64,
    /// Size of the file.
    pub file_len: u64,
    /// Whether the file was only downloaded in part.
    pub is_partial: bool,
    /// Size of the boot manager application in the UEFI partition of the
    /// image (see [`v2::boot_manager_size`]).
    pub boot_manager_size: u32,
}

impl ReferenceFfu {
    /// Takes what is needed from an opened image. Reads the UEFI partition
    /// of the image to find the size of its boot manager.
    pub fn from_ffu<S: wpi_ffu::ImageSource>(ffu: &mut wpi_ffu::Ffu<S>) -> Result<Self> {
        let uefi = ffu
            .get_partition("UEFI")
            .map_err(|error| Error::Uefi(error.to_string()))?;
        let boot_manager_size = v2::boot_manager_size(&uefi)?;
        Ok(Self {
            chunk_size: ffu.chunk_size() as u32,
            security_header: ffu.security_header().to_vec(),
            image_header: ffu.image_header().to_vec(),
            store_header: ffu.store_header().to_vec(),
            total_chunk_count: ffu.total_chunk_count(),
            file_len: ffu.total_size(),
            is_partial: ffu.is_partial(),
            boot_manager_size,
        })
    }

    /// `FFU.HeaderSize`: the three headers together.
    pub fn header_size(&self) -> u64 {
        (self.security_header.len() + self.image_header.len() + self.store_header.len()) as u64
    }

    /// The bytes of the file up to the payload, which the older method sends
    /// with `SendFfuHeaderV1`. They are the three headers one after the other.
    pub fn ffu_header(&self) -> Vec<u8> {
        let mut header = Vec::with_capacity(self.header_size() as usize);
        header.extend_from_slice(&self.security_header);
        header.extend_from_slice(&self.image_header);
        header.extend_from_slice(&self.store_header);
        header
    }

    /// `FFU.RoundUpToChunks`, in 32 bits as in the C#.
    pub fn round_up_to_chunks(&self, size: u32) -> u32 {
        let chunk = self.chunk_size;
        if !size.is_multiple_of(chunk) {
            (size / chunk + 1).wrapping_mul(chunk)
        } else {
            size
        }
    }

    /// `FFU.RoundDownToChunks`.
    pub fn round_down_to_chunks(&self, size: u32) -> u32 {
        size / self.chunk_size * self.chunk_size
    }
}

/// First and last sector of a partition of a partition table, if it is
/// there (for `UEFI_BS_NV` and `PLAT`).
pub fn partition_range(gpt: &wpi_gpt::Gpt, name: &str) -> Option<(u64, u64)> {
    gpt.partition(name)
        .map(|partition| (partition.first_sector(), partition.last_sector()))
}
