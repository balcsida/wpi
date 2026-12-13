//! The newer method (`LumiaV3CustomFlash` in `LumiaV3FlashRomViewModel.cs`):
//! an FFU is made on the spot for the data to write, with a catalog that is
//! not signed, and sent with the V1 header command and V2 payload commands.
//! It needs a flash app that skips the signature check (UEFI Secure Boot
//! off) and that speaks flash protocol 2.
//!
//! [`plan`] makes everything the C# sends.
//!
//! # How the C# drives it
//!
//! 1. The parts are checked ([`crate::payload::validate_parts`] with 128 KiB
//!    chunks); this fails before anything is asked of the phone.
//! 2. `ReadPhoneInfo`, then [`check_phone`]. In the C# a failure from here on
//!    becomes a generic "Custom flash failed", except where noted.
//! 3. `GetGptChunkFromFlashOrBootMgr(0x20000)`: on a phone whose bootloader
//!    is not secure this is `NOKT` in flash mode; otherwise a switch to the
//!    boot manager (`SwitchToBootManagerContext`, wait for it to arrive),
//!    `GetGptChunk`, and back (`SwitchToFlashAppContext` or
//!    `ResetPhoneToFlashMode`, wait for it to arrive). Only the last sector
//!    of `PLAT` is used ([`V3Input::plat_last_sector`]).
//! 4. `SendFfuHeaderV1` with [`V3Plan::header`]. Any error, a timeout
//!    included, becomes `FlashNotAnsweredException`: nothing was written,
//!    and the dispatcher falls back to the older method.
//! 5. `SendFfuPayloadV2` for each of [`V3Plan::sends`], in order, with the
//!    default time limit of 30 s. Any error becomes
//!    `FlashNotAnsweredException` as well (the older method then writes the
//!    same data again).
//! 6. `ResetPhone`, then a wait without a time limit for the phone to leave.

use sha1::Sha1;
use sha2::{Digest, Sha256};
use wpi_bytes::{le, text};

use crate::command::{ChunkBuffer, Command, PayloadData};
use crate::payload::{FlashPart, FlashingPayload, payloads_for, validate_parts};
use crate::{Error, PhoneFlashInfo, Result, ffu_protocol, flash_options};

/// The chunk size of the made FFU (128 KiB, fixed in the C#).
pub const CHUNK_SIZE: u32 = 0x20000;

const IMAGE_SIGNATURE: &str = "ImageFlash  ";
const SECURITY_SIGNATURE: &str = "SignedImage ";
/// `CALG_SHA_256`.
const HASH_ALGORITHM: u32 = 0x800C;

const CATALOG_FIRST_PART: [u8; 0xCE] = [
    0x30, 0x82, 0x01, 0x44, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x02, 0xA0,
    0x82, 0x01, 0x35, 0x30, 0x82, 0x01, 0x31, 0x02, 0x01, 0x01, 0x31, 0x00, 0x30, 0x82, 0x01, 0x26,
    0x06, 0x09, 0x2B, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x0A, 0x01, 0xA0, 0x82, 0x01, 0x17, 0x30,
    0x82, 0x01, 0x13, 0x30, 0x0C, 0x06, 0x0A, 0x2B, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x0C, 0x01,
    0x01, 0x04, 0x10, 0xA8, 0xCA, 0xD9, 0x7D, 0xBF, 0x6D, 0x67, 0x4D, 0xB1, 0x4D, 0x62, 0xFB, 0xE6,
    0x26, 0x22, 0xD4, 0x17, 0x0D, 0x32, 0x30, 0x30, 0x31, 0x31, 0x30, 0x31, 0x32, 0x31, 0x32, 0x32,
    0x37, 0x5A, 0x30, 0x0E, 0x06, 0x0A, 0x2B, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x0C, 0x01, 0x02,
    0x05, 0x00, 0x30, 0x81, 0xD1, 0x30, 0x81, 0xCE, 0x04, 0x1E, 0x48, 0x00, 0x61, 0x00, 0x73, 0x00,
    0x68, 0x00, 0x54, 0x00, 0x61, 0x00, 0x62, 0x00, 0x6C, 0x00, 0x65, 0x00, 0x2E, 0x00, 0x62, 0x00,
    0x6C, 0x00, 0x6F, 0x00, 0x62, 0x00, 0x00, 0x00, 0x31, 0x81, 0xAB, 0x30, 0x45, 0x06, 0x0A, 0x2B,
    0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x02, 0x01, 0x04, 0x31, 0x37, 0x30, 0x35, 0x30, 0x10, 0x06,
    0x0A, 0x2B, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x02, 0x01, 0x19, 0xA2, 0x02, 0x80, 0x00, 0x30,
    0x21, 0x30, 0x09, 0x06, 0x05, 0x2B, 0x0E, 0x03, 0x02, 0x1A, 0x05, 0x00, 0x04, 0x14,
];

const CATALOG_SECOND_PART: [u8; 0x66] = [
    0x30, 0x62, 0x06, 0x0A, 0x2B, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x0C, 0x02, 0x02, 0x31, 0x54,
    0x30, 0x52, 0x1E, 0x4C, 0x00, 0x7B, 0x00, 0x44, 0x00, 0x45, 0x00, 0x33, 0x00, 0x35, 0x00, 0x31,
    0x00, 0x41, 0x00, 0x34, 0x00, 0x32, 0x00, 0x2D, 0x00, 0x38, 0x00, 0x45, 0x00, 0x35, 0x00, 0x39,
    0x00, 0x2D, 0x00, 0x31, 0x00, 0x31, 0x00, 0x44, 0x00, 0x30, 0x00, 0x2D, 0x00, 0x38, 0x00, 0x43,
    0x00, 0x34, 0x00, 0x37, 0x00, 0x2D, 0x00, 0x30, 0x00, 0x30, 0x00, 0x43, 0x00, 0x30, 0x00, 0x34,
    0x00, 0x46, 0x00, 0x43, 0x00, 0x32, 0x00, 0x39, 0x00, 0x35, 0x00, 0x45, 0x00, 0x45, 0x00, 0x7D,
    0x02, 0x02, 0x02, 0x00, 0x31, 0x00,
];

/// `GenerateCatalogFile`: a catalog that lists `HashTable.blob` with the
/// SHA-1 of `hash_data`. It is not signed.
pub fn generate_catalog(hash_data: &[u8]) -> Vec<u8> {
    let mut catalog = Vec::with_capacity(CATALOG_FIRST_PART.len() + 20 + CATALOG_SECOND_PART.len());
    catalog.extend_from_slice(&CATALOG_FIRST_PART);
    catalog.extend_from_slice(&Sha1::digest(hash_data));
    catalog.extend_from_slice(&CATALOG_SECOND_PART);
    catalog
}

/// `RoundUpToChunks(Stream, chunkSize)`: pads `buffer` with zeros to a
/// whole number of chunks.
pub fn round_up_to_chunks(buffer: &mut Vec<u8>, chunk_size: u32) {
    let rest = buffer.len() as u64 % u64::from(chunk_size);
    if rest > 0 {
        buffer.resize(buffer.len() + (u64::from(chunk_size) - rest) as usize, 0);
    }
}

/// The values of the `[FullFlash]` section of the manifest (`FullFlash`).
/// An empty value leaves its line out, as a null or empty string does in the C#.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullFlash {
    /// `AntiTheftVersion`.
    pub anti_theft_version: String,
    /// `OSVersion`.
    pub os_version: String,
    /// `Description`.
    pub description: String,
    /// `Version`.
    pub version: String,
    /// `DevicePlatformId0`.
    pub device_platform_id0: String,
}

impl FullFlash {
    /// The values the newer method uses: anti-theft version 1.1, OS version
    /// 10.0.11111.0, version 2.0, the description made by [`description`].
    pub fn for_custom_flash(platform_id: &str, update_time: &str) -> Self {
        Self {
            anti_theft_version: "1.1".into(),
            os_version: "10.0.11111.0".into(),
            description: description(update_time),
            version: "2.0".into(),
            device_platform_id0: platform_id.into(),
        }
    }
}

/// The description of the made FFU: `"Update on: " + time + "::\r\n"`.
///
/// The C# formats `DateTime.Now` with the format `u`
/// (`yyyy-MM-dd HH:mm:ssZ`), which writes the local time with a `Z` as if it
/// were UTC. The caller passes that text in, so that the result can be
/// reproduced.
pub fn description(update_time: &str) -> String {
    format!("Update on: {update_time}::\r\n")
}

/// `ManifestIni.BuildUpManifest`: the manifest of the image header.
pub fn build_manifest(full_flash: &FullFlash, sector_size: u32, min_sector_count: u32) -> String {
    let mut manifest = String::from("[FullFlash]\r\n");
    let lines = [
        ("AntiTheftVersion  = ", &full_flash.anti_theft_version),
        ("OSVersion         = ", &full_flash.os_version),
        ("Description       = ", &full_flash.description),
        ("Version           = ", &full_flash.version),
        ("DevicePlatformId0 = ", &full_flash.device_platform_id0),
    ];
    for (key, value) in lines {
        if !value.is_empty() {
            manifest.push_str(key);
            manifest.push_str(value);
            manifest.push_str("\r\n");
        }
    }
    manifest.push_str("\r\n[Store]\r\n");
    manifest.push_str(&format!("SectorSize     = {sector_size}\r\n"));
    manifest.push_str(&format!("MinSectorCount = {min_sector_count}\r\n"));
    manifest.push_str("\r\n");
    manifest
}

/// The image header with the manifest, padded to chunks (`Headerstream1`).
pub fn image_header(manifest: &str) -> Vec<u8> {
    let manifest = text::ascii_bytes(manifest);
    let mut header = vec![0u8; 0x18];
    // The buffer is large enough for every field.
    let _ = le::write_u32(&mut header, 0, 0x18);
    let _ = text::write_ascii(&mut header, 0x04, IMAGE_SIGNATURE, None);
    let _ = le::write_u32(&mut header, 0x10, manifest.len() as u32);
    let _ = le::write_u32(&mut header, 0x14, CHUNK_SIZE / 1024);
    header.extend_from_slice(&manifest);
    round_up_to_chunks(&mut header, CHUNK_SIZE);
    header
}

/// The number of payloads that go to the disk before the end of the `PLAT`
/// partition (`FlashOnlyTableIndex`).
///
/// The C# compares the chunk index of the first location of each payload
/// with the last *sector* of `PLAT`, and stops at the first payload past
/// it. Without a `PLAT` partition the limit is 0.
pub fn flash_only_table_index(payloads: &[FlashingPayload], plat_last_sector: Option<u64>) -> u32 {
    let plat_end = plat_last_sector.unwrap_or(0);
    payloads
        .iter()
        .take_while(|payload| {
            payload
                .target_locations
                .first()
                .is_some_and(|&location| u64::from(location) <= plat_end)
        })
        .count() as u32
}

/// The store header with the write descriptors, padded to chunks (`Headerstream2`).
pub fn store_header(
    payloads: &[FlashingPayload],
    platform_id: &str,
    plat_last_sector: Option<u64>,
) -> Result<Vec<u8>> {
    let count = payloads.len() as u32;
    let descriptor_length: u32 = payloads
        .iter()
        .map(FlashingPayload::store_header_size)
        .fold(0, u32::wrapping_add);
    let final_table_count = 0u32;

    let mut header = vec![0u8; 0xF8];
    let map = |e: wpi_bytes::Error| match e {
        wpi_bytes::Error::OutOfBounds { offset, len, size } => Error::range(
            "platform ID in the store header",
            offset as u64,
            len as u64,
            size,
        ),
        _ => Error::range("store header", 0, 0, 0xF8),
    };
    // The C# writes the platform ID without a limit, before the fields
    // after it; a longer one is overwritten by them, a much longer one throws.
    text::write_ascii(&mut header, 0x0C, platform_id, None).map_err(map)?;
    let fields: [(usize, u32); 12] = [
        (0x00, 0),       // UpdateType: full update
        (0xCC, 0x20000), // BlockSizeInBytes
        (0xD0, count),
        (0xD4, descriptor_length),
        (0xD8, 0), // ValidateDescriptorCount
        (0xDC, 0), // ValidateDescriptorLength
        (0xE0, 0), // InitialTableIndex
        (0xE4, 0), // InitialTableCount
        (0xE8, flash_only_table_index(payloads, plat_last_sector)),
        (0xEC, 1), // FlashOnlyTableCount
        (0xF0, count.wrapping_sub(final_table_count)),
        (0xF4, final_table_count),
    ];
    for (offset, value) in fields {
        le::write_u32(&mut header, offset, value).map_err(map)?;
    }
    // Major 1, minor 0, full flash major 2, minor 0.
    for (offset, value) in [(0x04, 1u16), (0x06, 0), (0x08, 2), (0x0A, 0)] {
        le::write_u16(&mut header, offset, value).map_err(map)?;
    }

    for payload in payloads {
        let mut descriptor = Vec::with_capacity(payload.store_header_size() as usize);
        descriptor.extend_from_slice(&(payload.target_locations.len() as u32).to_le_bytes());
        descriptor.extend_from_slice(&payload.chunk_count.to_le_bytes());
        for &location in &payload.target_locations {
            descriptor.extend_from_slice(&0u32.to_le_bytes()); // disk access method: from the start
            descriptor.extend_from_slice(&location.to_le_bytes());
        }
        header.extend_from_slice(&descriptor);
    }
    round_up_to_chunks(&mut header, CHUNK_SIZE);
    Ok(header)
}

/// The hash table: the hashes of every chunk of the two headers, then the
/// hash of the first chunk of every payload.
pub fn hash_table(
    image_header: &[u8],
    store_header: &[u8],
    payloads: &[FlashingPayload],
) -> Vec<u8> {
    let header_chunks = (image_header.len() + store_header.len()) / CHUNK_SIZE as usize;
    let size = 0x20 * header_chunks
        + payloads
            .iter()
            .map(|payload| payload.security_header_size() as usize)
            .sum::<usize>();
    let mut table = Vec::with_capacity(size);
    for header in [image_header, store_header] {
        for chunk in header.as_chunks::<{ CHUNK_SIZE as usize }>().0 {
            table.extend_from_slice(&Sha256::digest(chunk));
        }
    }
    // The size counts every hash of a payload, but only the first one of
    // each is written, one after the other; the rest of the table stays
    // zero. The payloads of the newer method have one chunk each.
    for payload in payloads {
        if let Some(first) = payload.chunk_hashes.first() {
            table.extend_from_slice(first);
        }
    }
    table.resize(size, 0);
    table
}

/// The whole FFU header the newer method sends with `SendFfuHeaderV1`:
/// security header, catalog and hash table, padded to chunks, then the
/// image header and the store header.
pub fn ffu_header(
    payloads: &[FlashingPayload],
    platform_id: &str,
    emmc_size_in_sectors: u32,
    plat_last_sector: Option<u64>,
    update_time: &str,
) -> Result<Vec<u8>> {
    let manifest = build_manifest(
        &FullFlash::for_custom_flash(platform_id, update_time),
        512,
        emmc_size_in_sectors,
    );
    let image = image_header(&manifest);
    let store = store_header(payloads, platform_id, plat_last_sector)?;
    let table = hash_table(&image, &store, payloads);
    let catalog = generate_catalog(&table);

    let mut header = vec![0u8; 0x20];
    let _ = le::write_u32(&mut header, 0, 0x20);
    let _ = text::write_ascii(&mut header, 0x04, SECURITY_SIGNATURE, None);
    let _ = le::write_u32(&mut header, 0x10, CHUNK_SIZE / 1024);
    let _ = le::write_u32(&mut header, 0x14, HASH_ALGORITHM);
    let _ = le::write_u32(&mut header, 0x18, catalog.len() as u32);
    let _ = le::write_u32(&mut header, 0x1C, table.len() as u32);
    header.extend_from_slice(&catalog);
    header.extend_from_slice(&table);
    round_up_to_chunks(&mut header, CHUNK_SIZE);
    header.extend_from_slice(&image);
    header.extend_from_slice(&store);
    Ok(header)
}

/// Checks what the newer method checks before it builds anything: the
/// phone must report the Sync V2 protocol and flash protocol 2 or later,
/// and UEFI Secure Boot must be off. In this order.
///
/// In the C# these checks fail with a generic "Custom flash failed", so
/// the dispatcher does not fall back to the older method on them.
pub fn check_phone(info: &PhoneFlashInfo) -> Result<()> {
    if info.secure_ffu_supported_protocol_mask & ffu_protocol::SYNC_V2 == 0 {
        return Err(Error::ProtocolSyncV2NotSupported);
    }
    if info.flash_app_protocol_version_major < 2 {
        return Err(Error::FlashProtocolTooOld(
            info.flash_app_protocol_version_major,
        ));
    }
    if info.uefi_secure_boot_enabled {
        return Err(Error::UefiSecureBootEnabled);
    }
    Ok(())
}

/// How many payloads of one chunk go into one `SendFfuPayloadV2`:
/// `Math.Round(WriteBufferSize / 128 KiB)`, rounding halves to even as .NET
/// does. The C# loops forever when this is 0; that is an error here.
pub fn payloads_per_send(write_buffer_size: u32) -> Result<u32> {
    let quotient = write_buffer_size / CHUNK_SIZE;
    let rest = write_buffer_size % CHUNK_SIZE;
    let half = CHUNK_SIZE / 2;
    let rounded = if rest > half || (rest == half && quotient % 2 == 1) {
        quotient + 1
    } else {
        quotient
    };
    if rounded == 0 {
        return Err(Error::WriteBufferTooSmall {
            write_buffer_size,
            chunk_size: CHUNK_SIZE,
        });
    }
    Ok(rounded)
}

/// Everything the newer method sends, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Plan {
    /// The payloads, in the order they are sent.
    pub payloads: Vec<FlashingPayload>,
    /// `SendFfuHeaderV1` with the made FFU header. When the phone does not
    /// answer it, nothing has been written.
    pub header: Command,
    /// The `SendFfuPayloadV2` commands, each with as many chunks as the write
    /// buffer takes (see [`payloads_per_send`]). The progress is the share
    /// of payloads sent once the command is through.
    pub sends: Vec<Command>,
}

/// The input of [`plan`].
#[derive(Debug, Clone, Copy)]
pub struct V3Input<'a> {
    /// The parts to write.
    pub parts: &'a [FlashPart<'a>],
    /// `CheckSectorAlignment`: refuse parts that are not whole chunks.
    pub check_sector_alignment: bool,
    /// What the phone reported.
    pub info: &'a PhoneFlashInfo,
    /// The last sector of the `PLAT` partition in the partition table of the
    /// phone, if it has one (see [`flash_only_table_index`]).
    pub plat_last_sector: Option<u64>,
    /// The time for the description of the manifest (see [`description`]).
    pub update_time: &'a str,
}

/// Builds what `LumiaV3CustomFlash` sends.
///
/// The parts are checked first (that fails before anything is asked of the
/// phone in the C#), then the phone (see [`check_phone`]).
pub fn plan(input: &V3Input<'_>) -> Result<V3Plan> {
    validate_parts(input.parts, CHUNK_SIZE, input.check_sector_alignment)?;
    check_phone(input.info)?;

    let payloads = payloads_for(input.parts, CHUNK_SIZE);
    let header = ffu_header(
        &payloads,
        &input.info.platform_id,
        input.info.emmc_size_in_sectors,
        input.plat_last_sector,
        input.update_time,
    )?;
    let options = if input.info.is_bootloader_secure {
        0
    } else {
        flash_options::SKIP_SIGNATURE_CHECK
    };

    // check_phone made sure the phone takes V2 payloads, so the C# always
    // takes the bulk branch here.
    let per_send = payloads_per_send(input.info.write_buffer_size)? as usize;
    let total = payloads.len() as u64;
    let mut sends = Vec::new();
    let mut counter = 0u64;
    for group in payloads.chunks(per_send) {
        let mut buffer = ChunkBuffer::zeroed(group.len() * CHUNK_SIZE as usize);
        for (j, payload) in group.iter().enumerate() {
            let (Some(&part), Some(&offset)) = (
                payload.stream_indexes.first(),
                payload.stream_locations.first(),
            ) else {
                return Err(Error::range("first chunk of a payload", 0, 1, 0));
            };
            buffer.put(j * CHUNK_SIZE as usize, part, offset, CHUNK_SIZE)?;
            counter += 1;
        }
        sends.push(Command::SendFfuPayloadV2 {
            data: PayloadData::Chunks(buffer),
            progress: (counter * 100 / total) as i32,
            chunks_done: counter as u32,
        });
    }

    Ok(V3Plan {
        payloads,
        header: Command::SendFfuHeaderV1 { header, options },
        sends,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> PhoneFlashInfo {
        PhoneFlashInfo {
            platform_id: "Nokia.MSM8994.P6211.1.2".into(),
            write_buffer_size: 0x100000,
            emmc_size_in_sectors: 0x03A3E000,
            flash_app_protocol_version_major: 2,
            flash_app_protocol_version_minor: 41,
            secure_ffu_supported_protocol_mask: 0x1F,
            uefi_secure_boot_enabled: false,
            is_bootloader_secure: false,
        }
    }

    #[test]
    fn catalog_has_the_sha1_between_the_parts() {
        let catalog = generate_catalog(b"abc");
        assert_eq!(catalog.len(), 0x148);
        assert_eq!(&catalog[0xCE..0xD2], &[0xA9, 0x99, 0x3E, 0x36]);
        // The outer SEQUENCE says 0x144 bytes follow its header of 4.
        assert_eq!(catalog.len(), 4 + 0x144);
    }

    #[test]
    fn manifest_leaves_out_empty_values() {
        let mut full_flash = FullFlash::for_custom_flash("P", "2026-12-13 10:00:00Z");
        full_flash.version.clear();
        let manifest = build_manifest(&full_flash, 512, 100);
        assert_eq!(
            manifest,
            "[FullFlash]\r\nAntiTheftVersion  = 1.1\r\nOSVersion         = 10.0.11111.0\r\n\
             Description       = Update on: 2026-12-13 10:00:00Z::\r\n\r\n\
             DevicePlatformId0 = P\r\n\r\n[Store]\r\nSectorSize     = 512\r\nMinSectorCount = 100\r\n\r\n"
        );
    }

    #[test]
    fn payloads_per_send_rounds_half_to_even() {
        assert_eq!(payloads_per_send(0x100000).unwrap(), 8);
        assert_eq!(payloads_per_send(0x30000).unwrap(), 2); // 1.5
        assert_eq!(payloads_per_send(0x50000).unwrap(), 2); // 2.5
        assert_eq!(payloads_per_send(0x70000).unwrap(), 4); // 3.5
        assert_eq!(payloads_per_send(0x10001).unwrap(), 1);
        assert!(payloads_per_send(0x10000).is_err()); // 0.5 rounds to 0
    }

    #[test]
    fn plan_groups_payloads_and_counts_progress() {
        let data: Vec<u8> = (0..10 * CHUNK_SIZE as usize)
            .map(|i| (i / 7) as u8)
            .collect();
        let parts = [FlashPart::new(0x100, &data)];
        let mut phone = info();
        phone.write_buffer_size = 0x80000; // 4 chunks
        let plan = plan(&V3Input {
            parts: &parts,
            check_sector_alignment: true,
            info: &phone,
            plat_last_sector: Some(0x3FF),
            update_time: "2026-12-13 10:00:00Z",
        })
        .unwrap();
        assert_eq!(plan.payloads.len(), 10);
        assert_eq!(plan.sends.len(), 3);
        let Command::SendFfuHeaderV1 { header, options } = &plan.header else {
            panic!("not a header");
        };
        assert_eq!(*options, flash_options::SKIP_SIGNATURE_CHECK);
        // Security part, image header, store header: one chunk each.
        assert_eq!(header.len(), 3 * CHUNK_SIZE as usize);
        let store = &header[2 * CHUNK_SIZE as usize..];
        assert_eq!(le::read_u32(store, 0xD0).unwrap(), 10);
        assert_eq!(le::read_u32(store, 0xD4).unwrap(), 0xA0);
        // Chunk index 1 is not past sector 0x3FF, and neither is any other.
        assert_eq!(le::read_u32(store, 0xE8).unwrap(), 10);
        assert_eq!(le::read_u32(store, 0xF8 + 12).unwrap(), 1);
        assert_eq!(le::read_u32(header, 0x1C).unwrap(), (2 + 10) * 0x20);
        let progress: Vec<i32> = plan
            .sends
            .iter()
            .map(|send| match send {
                Command::SendFfuPayloadV2 { progress, .. } => *progress,
                _ => panic!("not a payload"),
            })
            .collect();
        assert_eq!(progress, vec![40, 80, 100]);
        let Command::SendFfuPayloadV2 { data: last, .. } = &plan.sends[2] else {
            unreachable!()
        };
        assert_eq!(last.len(), 2 * CHUNK_SIZE as usize);
        assert_eq!(
            last.assemble(&parts).unwrap(),
            &data[8 * CHUNK_SIZE as usize..]
        );
    }

    #[test]
    fn phone_checks_come_in_order() {
        let mut phone = info();
        phone.uefi_secure_boot_enabled = true;
        phone.flash_app_protocol_version_major = 1;
        assert_eq!(check_phone(&phone), Err(Error::FlashProtocolTooOld(1)));
        phone.secure_ffu_supported_protocol_mask = 0x1B;
        assert_eq!(check_phone(&phone), Err(Error::ProtocolSyncV2NotSupported));
    }
}
