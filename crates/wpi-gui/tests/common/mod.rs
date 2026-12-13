//! What the tests share: a small FFU image for the simulated phone.

#![allow(dead_code)]

use std::path::PathBuf;

use wpi_bytes::{le, text};

/// Size of a chunk of the synthetic FFU image.
pub const CHUNK: usize = 0x4000;

fn pad_to_chunk(mut data: Vec<u8>) -> Vec<u8> {
    data.resize(data.len().div_ceil(CHUNK) * CHUNK, 0);
    data
}

fn gpt_sectors(partitions: &[(&str, u64, u64)]) -> Vec<u8> {
    let mut sectors = vec![0u8; 0x4200];
    sectors[..8].copy_from_slice(b"EFI PART");
    le::write_u32(&mut sectors, 0x0C, 0x5C).unwrap();
    le::write_u32(&mut sectors, 0x50, 0x80).unwrap();
    le::write_u32(&mut sectors, 0x54, 0x80).unwrap();
    for (index, (name, first, last)) in partitions.iter().enumerate() {
        let entry = 0x200 + index * 0x80;
        sectors[entry + 0x10..entry + 0x20].fill(index as u8 + 1);
        le::write_u64(&mut sectors, entry + 0x20, *first).unwrap();
        le::write_u64(&mut sectors, entry + 0x28, *last).unwrap();
        text::write_utf16le(&mut sectors, entry + 0x38, name, Some(0x48)).unwrap();
    }
    sectors
}

/// A small but complete FFU image for the platform of the demo phone, with
/// `data_chunks` chunks of one partition. The same image as the tests of
/// `lumia-flashapp` build, whose builder is private to that crate.
pub fn synthetic_ffu(data_chunks: usize) -> Vec<u8> {
    let mut first_block = vec![0u8; 0x200];
    first_block.extend(gpt_sectors(&[(
        "DATA",
        0x40,
        0x40 + 0x20 * data_chunks as u64,
    )]));
    let first_block = pad_to_chunk(first_block);

    let mut blocks = vec![(0u32, 2u32)];
    if data_chunks > 0 {
        blocks.push((2, data_chunks as u32));
    }
    let mut descriptors = Vec::new();
    for (disk_chunk, count) in &blocks {
        descriptors.extend(1u32.to_le_bytes());
        descriptors.extend(count.to_le_bytes());
        descriptors.extend(0u32.to_le_bytes());
        descriptors.extend(disk_chunk.to_le_bytes());
    }

    let mut store = vec![0u8; 248];
    le::write_u16(&mut store, 4, 1).unwrap();
    text::write_ascii(&mut store, 0x0C, "Nokia.MSM8226.P6036", Some(192)).unwrap();
    le::write_u32(&mut store, 204, CHUNK as u32).unwrap();
    le::write_u32(&mut store, 208, blocks.len() as u32).unwrap();
    le::write_u32(&mut store, 212, descriptors.len() as u32).unwrap();
    store.extend(descriptors);
    let store = pad_to_chunk(store);

    let manifest = b"[FullFlash]\r\nDescription = Test image\r\n";
    let mut image = vec![0u8; 24];
    le::write_u32(&mut image, 0, 24).unwrap();
    image[4..16].copy_from_slice(b"ImageFlash  ");
    le::write_u32(&mut image, 0x10, manifest.len() as u32).unwrap();
    le::write_u32(&mut image, 0x14, (CHUNK / 1024) as u32).unwrap();
    image.extend_from_slice(manifest);
    let image = pad_to_chunk(image);

    let payload_chunks = 2 + data_chunks;
    let hash_table_size = (2 + payload_chunks) * 32;
    let mut security = vec![0u8; 32];
    le::write_u32(&mut security, 0, 32).unwrap();
    security[4..16].copy_from_slice(b"SignedImage ");
    le::write_u32(&mut security, 0x10, (CHUNK / 1024) as u32).unwrap();
    le::write_u32(&mut security, 0x14, 0x800C).unwrap();
    le::write_u32(&mut security, 0x1C, hash_table_size as u32).unwrap();
    security.resize(32 + hash_table_size, 0);

    let mut file = pad_to_chunk(security);
    file.extend(image);
    file.extend(store);
    file.extend(first_block);
    for chunk in 0..data_chunks {
        file.extend((0..CHUNK).map(|index| (index % 251) as u8 ^ (chunk as u8 + 1)));
    }
    file
}

/// Writes the synthetic image to a file in `folder`.
pub fn ffu_file(folder: &std::path::Path, data_chunks: usize) -> PathBuf {
    let path = folder.join("RM976_test.ffu");
    std::fs::write(&path, synthetic_ffu(data_chunks)).unwrap();
    path
}
