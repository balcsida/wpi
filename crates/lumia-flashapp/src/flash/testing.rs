//! Shared pieces of the tests of the flash application.

use wpi_bytes::{le, text};
use wpi_transport::testing::ScriptedTransport;

use super::FlashApp;

/// An answer without an error code, as most commands get it.
pub(crate) const OK: &[u8] = b"NOKX\0\0\0\0";

/// Size of a chunk of the synthetic FFU image.
pub(crate) const CHUNK: usize = 0x4000;

/// A flash application on a phone with these answers.
pub(crate) fn flash_app(answers: &[&[u8]]) -> FlashApp<ScriptedTransport> {
    FlashApp::new(ScriptedTransport::new(
        answers.iter().map(|answer| answer.to_vec()),
    ))
    .unwrap()
}

/// The answer to `NOKV` of a flash application 2.27 with this protocol mask,
/// write buffer size and support for loading MMOS.
pub(crate) fn info_answer(mask: u16, write_buffer: u32, mmos: bool) -> Vec<u8> {
    let mut answer = b"NOKV\0\x02\x02\x00\x02\x1B\x03".to_vec();
    answer.extend(b"\x02\x00\x04");
    answer.extend(write_buffer.to_be_bytes());
    answer.extend(b"\x10\x00\x03\x01");
    answer.extend(mask.to_be_bytes());
    answer.extend([0x1F, 0x00, 0x01, u8::from(mmos)]);
    answer
}

/// The answer to a question for a parameter with this value.
pub(crate) fn param_answer(value: &[u8]) -> Vec<u8> {
    let mut answer = b"NOKXFR".to_vec();
    answer.resize(0x10, 0);
    answer.push(value.len() as u8);
    answer.extend_from_slice(value);
    answer
}

/// The answer to the question for the security state of a phone with an
/// unlocked or a locked boot loader.
pub(crate) fn security_status_answer(unlocked: bool) -> Vec<u8> {
    // Secure FFU on; an unlocked phone has an RDC on top.
    param_answer(&[0, 1, 1, 0, u8::from(unlocked), 0, 1, 1])
}

/// The 0x21 sectors of a partition table, from its header on, with these
/// partitions: name, first sector and last sector.
pub(crate) fn gpt_sectors(partitions: &[(&str, u64, u64)]) -> Vec<u8> {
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

/// The answer to `NOKT` for these partitions.
pub(crate) fn gpt_answer(partitions: &[(&str, u64, u64)]) -> Vec<u8> {
    let mut answer = b"NOKT\0\0\0\0".to_vec();
    answer.resize(0x208, 0);
    answer[0x206] = 0x55;
    answer[0x207] = 0xAA;
    answer.extend(gpt_sectors(partitions));
    answer
}

fn pad_to_chunk(mut data: Vec<u8>) -> Vec<u8> {
    data.resize(data.len().div_ceil(CHUNK) * CHUNK, 0);
    data
}

/// A small but complete FFU image and the size of its chunks: three chunks
/// of headers, two chunks with the partition table and `data_chunks` chunks
/// of a partition, every chunk with a content of its own.
pub(crate) fn synthetic_ffu(data_chunks: usize) -> (Vec<u8>, usize) {
    let mut first_block = vec![0u8; 0x200];
    first_block.extend(gpt_sectors(&[(
        "DATA",
        0x40,
        0x40 + 0x20 * data_chunks as u64,
    )]));
    let first_block = pad_to_chunk(first_block);

    // Two write descriptors: the table at chunk 0 and the data at chunk 2.
    let mut blocks = vec![(0u32, 2u32)];
    if data_chunks > 0 {
        blocks.push((2, data_chunks as u32));
    }
    let mut descriptors = Vec::new();
    for (disk_chunk, count) in &blocks {
        descriptors.extend(1u32.to_le_bytes()); // One location,
        descriptors.extend(count.to_le_bytes());
        descriptors.extend(0u32.to_le_bytes()); // counted from the start of the disk.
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
    // One hash for every chunk after the security header. Nothing here
    // checks them, so they stay zero.
    let hash_table_size = (2 + payload_chunks) * 32;
    let mut security = vec![0u8; 32];
    le::write_u32(&mut security, 0, 32).unwrap();
    security[4..16].copy_from_slice(b"SignedImage ");
    le::write_u32(&mut security, 0x10, (CHUNK / 1024) as u32).unwrap();
    le::write_u32(&mut security, 0x14, 0x800C).unwrap(); // SHA-256
    le::write_u32(&mut security, 0x1C, hash_table_size as u32).unwrap();
    security.resize(32 + hash_table_size, 0);

    let mut file = pad_to_chunk(security);
    file.extend(image);
    file.extend(store);
    file.extend(first_block);
    for chunk in 0..data_chunks {
        file.extend((0..CHUNK).map(|index| (index % 251) as u8 ^ (chunk as u8 + 1)));
    }
    (file, CHUNK)
}
