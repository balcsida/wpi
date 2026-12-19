//! Tests against a small FFU image that is built here from scratch.

use std::io::Cursor;

use wpi_bytes::Guid;
use wpi_bytes::checksum::crc32;

use super::partial::PartialFfuReader;
use super::partition_image::{CompressedPartitionWriter, PartitionImageReader};
use super::*;

const CHUNK_KB: u32 = 16;
const CHUNK: usize = CHUNK_KB as usize * 1024;
const PER_CHUNK: u64 = (CHUNK / 0x200) as u64;
const FROM_BEGIN: u32 = 0;
const FROM_END: u32 = 2;

/// Name, first disk chunk and number of chunks of the test partitions.
const PARTITIONS: [(&str, u64, u64); 7] = [
    ("PLAT", 2, 1),
    ("SBL1", 3, 1),
    ("Sparse", 4, 1),
    ("BACKUP_SBL1", 5, 1),
    ("EFIESP", 6, 64),
    ("Data", 70, 30),
    ("Beyond", 200, 1),
];

fn pad_to_chunk(mut data: Vec<u8>) -> Vec<u8> {
    data.resize(data.len().div_ceil(CHUNK) * CHUNK, 0);
    data
}

/// The first two chunks of the disk: protective MBR, GPT header and table.
fn gpt_chunks() -> Vec<u8> {
    let mut disk = vec![0u8; 2 * CHUNK];
    disk[0x1FE] = 0x55;
    disk[0x1FF] = 0xAA;

    let header = 0x200;
    let table = 0x400;
    disk[header..header + 8].copy_from_slice(b"EFI PART");
    le::write_u32(&mut disk, header + 0x0C, 0x5C).unwrap();
    le::write_u32(&mut disk, header + 0x50, 0x80).unwrap();
    le::write_u32(&mut disk, header + 0x54, 0x80).unwrap();

    for (index, (name, first_chunk, chunks)) in PARTITIONS.iter().enumerate() {
        let entry = table + index * 0x80;
        Guid::from_bytes([index as u8 + 1; 16])
            .write(&mut disk, entry + 0x10)
            .unwrap();
        le::write_u64(&mut disk, entry + 0x20, first_chunk * PER_CHUNK).unwrap();
        le::write_u64(
            &mut disk,
            entry + 0x28,
            (first_chunk + chunks) * PER_CHUNK - 1,
        )
        .unwrap();
        text::write_utf16le(&mut disk, entry + 0x38, name, Some(0x48)).unwrap();
    }

    let table_crc = crc32(&disk[table..table + 0x4000]);
    le::write_u32(&mut disk, header + 0x58, table_crc).unwrap();
    let header_crc = crc32(&disk[header..header + 0x5C]);
    le::write_u32(&mut disk, header + 0x10, header_crc).unwrap();
    disk
}

fn plat_chunk() -> Vec<u8> {
    let mut chunk = vec![0u8; CHUNK];
    let text = b"HWID=1234\r\nSWVERSION=01078.00053.16236.35000\r\nVARIANT=RM-1104\0";
    chunk[0x100..0x100 + text.len()].copy_from_slice(text);
    chunk
}

fn sbl1_chunk() -> Vec<u8> {
    (0..CHUNK).map(|i| (i % 251) as u8).collect()
}

/// A FAT volume of 64 chunks with `mobilestartup.efi` in it.
fn efiesp_chunks() -> Vec<u8> {
    let mut volume = Cursor::new(vec![0u8; 64 * CHUNK]);
    fatfs::format_volume(&mut volume, fatfs::FormatVolumeOptions::new()).unwrap();
    {
        let fs = fatfs::FileSystem::new(&mut volume, fatfs::FsOptions::new()).unwrap();
        let boot = fs
            .root_dir()
            .create_dir("Windows")
            .and_then(|dir| dir.create_dir("System32"))
            .and_then(|dir| dir.create_dir("Boot"))
            .unwrap();
        let mut file = boot.create_file("mobilestartup.efi").unwrap();
        let pe = pe::tests::build_pe([6, 3, 9600, 1], [10, 0, 10586, 318], 1033);
        file.write_all(&pe).unwrap();
    }
    volume.into_inner()
}

fn data_chunk() -> Vec<u8> {
    vec![0xDA; CHUNK]
}

/// One write descriptor: the disk locations and the chunks that go there.
type Block = (Vec<(u32, u32)>, Vec<u8>);

fn standard_blocks() -> Vec<Block> {
    vec![
        (vec![(FROM_BEGIN, 0)], gpt_chunks()),
        (vec![(FROM_BEGIN, 2)], plat_chunk()),
        (vec![(FROM_BEGIN, 3), (FROM_BEGIN, 5)], sbl1_chunk()),
        (vec![(FROM_BEGIN, 6)], efiesp_chunks()),
        (vec![(FROM_BEGIN, 70)], data_chunk()),
        // The backup GPT at the end of the disk. Not part of the chunk map.
        (vec![(FROM_END, 0)], vec![0xBB; CHUNK]),
    ]
}

fn build_ffu(blocks: &[Block]) -> Vec<u8> {
    // Store header
    let mut descriptors = Vec::new();
    for (locations, data) in blocks {
        descriptors.extend_from_slice(&(locations.len() as u32).to_le_bytes());
        descriptors.extend_from_slice(&((data.len() / CHUNK) as u32).to_le_bytes());
        for (method, disk_chunk) in locations {
            descriptors.extend_from_slice(&method.to_le_bytes());
            descriptors.extend_from_slice(&disk_chunk.to_le_bytes());
        }
    }
    let validate = [0xEEu8; 12];
    let mut store = vec![0u8; 248];
    le::write_u16(&mut store, 4, 1).unwrap();
    text::write_ascii(&mut store, 0x0C, "Microsoft.MSM8992.P6218", Some(192)).unwrap();
    le::write_u32(&mut store, 204, CHUNK as u32).unwrap();
    le::write_u32(&mut store, 208, blocks.len() as u32).unwrap();
    le::write_u32(&mut store, 212, descriptors.len() as u32).unwrap();
    le::write_u32(&mut store, 216, 1).unwrap();
    le::write_u32(&mut store, 220, validate.len() as u32).unwrap();
    store.extend_from_slice(&validate);
    store.extend_from_slice(&descriptors);
    let store = pad_to_chunk(store);

    // Image header
    let manifest = b"[FullFlash]\r\nDescription = Test image\r\n";
    let mut image = vec![0u8; 24];
    le::write_u32(&mut image, 0, 24).unwrap();
    image[4..16].copy_from_slice(b"ImageFlash  ");
    le::write_u32(&mut image, 0x10, manifest.len() as u32).unwrap();
    le::write_u32(&mut image, 0x14, CHUNK_KB).unwrap();
    image.extend_from_slice(manifest);
    let image = pad_to_chunk(image);

    let mut rest = image;
    rest.extend_from_slice(&store);
    for (_, data) in blocks {
        rest.extend_from_slice(data);
    }

    // Security header
    let catalog = [0xCAu8; 100];
    let hashes: Vec<u8> = rest
        .chunks(CHUNK)
        .flat_map(|chunk| Sha256::digest(chunk).to_vec())
        .collect();
    let mut security = vec![0u8; 32];
    le::write_u32(&mut security, 0, 32).unwrap();
    security[4..16].copy_from_slice(b"SignedImage ");
    le::write_u32(&mut security, 0x10, CHUNK_KB).unwrap();
    le::write_u32(&mut security, 0x14, ALGORITHM_SHA256).unwrap();
    le::write_u32(&mut security, 0x18, catalog.len() as u32).unwrap();
    le::write_u32(&mut security, 0x1C, hashes.len() as u32).unwrap();
    security.extend_from_slice(&catalog);
    security.extend_from_slice(&hashes);

    let mut file = pad_to_chunk(security);
    file.extend_from_slice(&rest);
    file
}

fn open(file: Vec<u8>) -> Ffu<Cursor<Vec<u8>>> {
    Ffu::new(Cursor::new(file)).unwrap()
}

fn standard() -> Ffu<Cursor<Vec<u8>>> {
    open(build_ffu(&standard_blocks()))
}

#[test]
fn reads_headers_and_partition_table() {
    let file = build_ffu(&standard_blocks());
    let file_len = file.len() as u64;
    let ffu = open(file);

    assert_eq!(ffu.chunk_size(), CHUNK as u64);
    assert_eq!(ffu.platform_id(), "Microsoft.MSM8992.P6218");
    assert_eq!(ffu.security_header().len(), CHUNK);
    assert_eq!(ffu.image_header().len(), CHUNK);
    assert_eq!(ffu.store_header().len(), CHUNK);
    assert_eq!(ffu.header_size(), 3 * CHUNK as u64);
    assert_eq!(ffu.total_chunk_count(), 70);
    assert_eq!(ffu.payload_size(), 70 * CHUNK as u64);
    assert_eq!(ffu.total_size(), file_len);
    assert!(!ffu.is_partial());

    let names: Vec<&str> = ffu
        .gpt()
        .partitions
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "PLAT",
            "SBL1",
            "Sparse",
            "BACKUP_SBL1",
            "EFIESP",
            "Data",
            "Beyond"
        ]
    );
}

#[test]
fn reads_sectors_across_chunks_and_gaps() {
    let mut ffu = standard();
    let disk = gpt_chunks();

    // Starts in the middle of chunk 0 and ends in chunk 1.
    assert_eq!(ffu.get_sectors(1, 0x21).unwrap(), &disk[0x200..0x4400]);
    assert_eq!(ffu.get_sectors(0, 1).unwrap(), &disk[..0x200]);
    assert_eq!(ffu.get_sectors(5, 0).unwrap(), Vec::<u8>::new());

    // From the end of PLAT through SBL1 into the gap of the Sparse partition.
    let sectors = ffu.get_sectors(3 * PER_CHUNK - 1, PER_CHUNK + 2).unwrap();
    assert_eq!(&sectors[..0x200], &plat_chunk()[CHUNK - 0x200..]);
    assert_eq!(&sectors[0x200..0x200 + CHUNK], &sbl1_chunk()[..]);
    assert_eq!(&sectors[0x200 + CHUNK..], &[0u8; 0x200]);

    // Past everything the image describes.
    assert_eq!(ffu.get_sectors(10_000, 3).unwrap(), vec![0u8; 0x600]);
    assert!(matches!(
        ffu.get_sectors(0, u64::MAX),
        Err(Error::TooLarge(_))
    ));
    assert!(matches!(
        ffu.get_sectors(u64::MAX, 2),
        Err(Error::TooLarge(_))
    ));
}

#[test]
fn reads_partitions() {
    let mut ffu = standard();
    assert_eq!(ffu.get_partition("SBL1").unwrap(), sbl1_chunk());
    // The same payload chunk is mapped to a second place on the disk.
    assert_eq!(ffu.get_partition("backup_sbl1").unwrap(), sbl1_chunk());
    assert_eq!(ffu.get_partition("Sparse").unwrap(), vec![0u8; CHUNK]);

    let data = ffu.get_partition("Data").unwrap();
    assert_eq!(data.len(), 30 * CHUNK);
    assert_eq!(&data[..CHUNK], &data_chunk()[..]);
    assert!(data[CHUNK..].iter().all(|&b| b == 0));

    assert!(matches!(
        ffu.get_partition("MainOS"),
        Err(Error::PartitionNotFound(name)) if name == "MainOS"
    ));
}

#[test]
fn tells_which_partitions_are_in_the_image() {
    let ffu = standard();
    for (name, expected) in [
        ("PLAT", true),
        ("SBL1", true),
        ("BACKUP_SBL1", true),
        ("EFIESP", true),
        ("Data", true),
        ("Sparse", false),
        ("Beyond", false),
    ] {
        assert_eq!(ffu.is_partition_present(name).unwrap(), expected, "{name}");
    }
    assert!(ffu.is_partition_present("MainOS").is_err());
}

#[test]
fn writes_partitions_with_progress() {
    let mut ffu = standard();
    let mut out = Vec::new();
    let mut calls = Vec::new();
    ffu.write_partition(
        "EFIESP",
        &mut out,
        Some(&mut |done, total| calls.push((done, total))),
    )
    .unwrap();
    assert_eq!(out, efiesp_chunks());
    assert_eq!(calls.len(), 64);
    assert_eq!(calls[0], (PER_CHUNK, 64 * PER_CHUNK));
    assert_eq!(calls[63], (64 * PER_CHUNK, 64 * PER_CHUNK));
}

#[test]
fn writes_compressed_partitions() {
    let mut ffu = standard();
    let size = ffu.gpt().partition("Data").unwrap().size_in_sectors() * SECTOR_SIZE;
    let mut writer = CompressedPartitionWriter::new(Vec::new(), size).unwrap();
    ffu.write_partition("Data", &mut writer, None).unwrap();
    let compressed = writer.finish().unwrap();
    assert!(compressed.len() < CHUNK);

    let mut reader = PartitionImageReader::new(&compressed[..]).unwrap();
    assert_eq!(reader.decompressed_len(), Some(30 * CHUNK as u64));
    let mut raw = Vec::new();
    reader.read_to_end(&mut raw).unwrap();
    assert_eq!(raw, ffu.get_partition("Data").unwrap());
}

#[test]
fn reads_firmware_and_os_version() {
    let mut ffu = standard();
    assert_eq!(
        ffu.firmware_version().unwrap().as_deref(),
        Some("01078.00053.16236.35000")
    );
    assert_eq!(ffu.os_version().unwrap().to_string(), "10.0.10586.318");
}

#[test]
fn firmware_version_edge_cases() {
    // Terminated by a NUL instead of a carriage return.
    let mut blocks = standard_blocks();
    blocks[1].1 = vec![0u8; CHUNK];
    blocks[1].1[..17].copy_from_slice(b"SWVERSION=1.2.3.4");
    assert_eq!(
        open(build_ffu(&blocks))
            .firmware_version()
            .unwrap()
            .as_deref(),
        Some("1.2.3.4")
    );

    // No version text.
    blocks[1].1 = vec![0u8; CHUNK];
    assert_eq!(open(build_ffu(&blocks)).firmware_version().unwrap(), None);

    // No terminator within reach.
    blocks[1].1 = vec![b'9'; CHUNK];
    blocks[1].1[..10].copy_from_slice(b"SWVERSION=");
    assert!(matches!(
        open(build_ffu(&blocks)).firmware_version(),
        Err(Error::FirmwareVersionUnterminated)
    ));

    // No PLAT partition: SBL1 takes its name and nothing is called PLAT.
    let mut blocks = standard_blocks();
    let name_offset = 0x400 + 0x38;
    blocks[0].1[name_offset..name_offset + 8]
        .copy_from_slice(&[b'X', 0, b'L', 0, b'A', 0, b'T', 0]);
    assert_eq!(open(build_ffu(&blocks)).firmware_version().unwrap(), None);
}

#[test]
fn os_version_needs_a_fat_volume() {
    let mut blocks = standard_blocks();
    blocks[3].1 = vec![0u8; 64 * CHUNK];
    assert!(matches!(
        open(build_ffu(&blocks)).os_version(),
        Err(Error::Fat(_))
    ));
}

#[test]
fn verifies_chunks_against_the_hash_table() {
    let file = build_ffu(&standard_blocks());
    let ffu = open(file.clone());
    let security = ffu.security_header().len();

    // The image header, the store header and the first payload chunks.
    assert!(
        ffu.verify_chunks(security as u64, &file[security..security + 5 * CHUNK])
            .unwrap()
    );
    // The last chunk of the payload.
    let last = file.len() - CHUNK;
    assert!(ffu.verify_chunks(last as u64, &file[last..]).unwrap());
    assert!(ffu.verify_chunks(last as u64, &[]).unwrap());

    let mut damaged = file[security..security + 2 * CHUNK].to_vec();
    damaged[CHUNK + 7] ^= 1;
    assert!(!ffu.verify_chunks(security as u64, &damaged).unwrap());

    // Right data, wrong place.
    assert!(
        !ffu.verify_chunks((security + CHUNK) as u64, &file[security..security + CHUNK])
            .unwrap()
    );
    // Past the end of the table.
    assert!(!ffu.verify_chunks(file.len() as u64, &file[last..]).unwrap());

    for (offset, len) in [
        (0usize, CHUNK),
        (security + 1, CHUNK),
        (security, CHUNK - 1),
    ] {
        assert!(matches!(
            ffu.verify_chunks(offset as u64, &file[security..security + len]),
            Err(Error::NotOnChunkBoundary)
        ));
    }

    let mut other_hash = file;
    le::write_u32(&mut other_hash, 0x14, 0x8004).unwrap();
    assert!(matches!(
        open(other_hash).verify_chunks(security as u64, &[]),
        Err(Error::UnsupportedHash)
    ));
}

#[test]
fn file_extents_cover_headers_table_and_wanted_partitions() {
    let ffu = standard();
    let chunk = CHUNK as u64;
    let headers = ffu.header_size();

    // The table is in payload chunks 0 and 1, right after the headers.
    assert_eq!(ffu.file_extents(|_| false), [(0, headers + 2 * chunk)]);
    // PLAT is payload chunk 2, which joins the first extent.
    assert_eq!(
        ffu.file_extents(|p| p.name == "PLAT"),
        [(0, headers + 3 * chunk)]
    );
    // EFIESP is payload chunks 4..68.
    assert_eq!(
        ffu.file_extents(|p| p.name == "EFIESP"),
        [(0, headers + 2 * chunk), (headers + 4 * chunk, 64 * chunk)]
    );
    // Both SBL1 partitions share payload chunk 3. Data has one chunk, and
    // partitions without chunks add nothing.
    assert_eq!(
        ffu.file_extents(|p| p.name != "PLAT" && p.name != "EFIESP"),
        [
            (0, headers + 2 * chunk),
            (headers + 3 * chunk, chunk),
            (headers + 68 * chunk, chunk)
        ]
    );
    // Everything, except the backup GPT at the end of the disk.
    assert_eq!(ffu.file_extents(|_| true), [(0, headers + 69 * chunk)]);
}

fn partial_of(file: &[u8], extents: &[(u64, u64)]) -> Vec<u8> {
    let parts: Vec<(u64, &[u8])> = extents
        .iter()
        .map(|&(offset, length)| (offset, &file[offset as usize..(offset + length) as usize]))
        .collect();
    let mut out = Vec::new();
    partial::write(&mut out, file.len() as u64, &parts).unwrap();
    out
}

#[test]
fn partial_image_serves_what_it_holds_and_refuses_the_rest() {
    let file = build_ffu(&standard_blocks());
    let extents = standard().file_extents(|p| p.name == "PLAT" || p.name == "SBL1");
    let partial_file = partial_of(&file, &extents);
    assert!(partial_file.len() < 8 * CHUNK);

    let mut ffu = Ffu::new(PartialFfuReader::new(Cursor::new(partial_file)).unwrap()).unwrap();
    assert!(ffu.is_partial());
    assert_eq!(ffu.total_size(), file.len() as u64);
    assert_eq!(ffu.gpt().partitions.len(), 7);
    assert_eq!(
        ffu.firmware_version().unwrap().as_deref(),
        Some("01078.00053.16236.35000")
    );
    assert_eq!(ffu.get_partition("BACKUP_SBL1").unwrap(), sbl1_chunk());
    // A partition without chunks does not need the missing parts.
    assert_eq!(ffu.get_partition("Sparse").unwrap(), vec![0u8; CHUNK]);

    assert!(matches!(
        ffu.get_partition("EFIESP"),
        Err(Error::PartialImage)
    ));
    assert!(matches!(ffu.os_version(), Err(Error::PartialImage)));

    // Nothing is written when a part is missing, also when the start is there.
    let mut out = Vec::new();
    assert!(matches!(
        ffu.copy_sectors(3 * PER_CHUNK, 4 * PER_CHUNK, &mut out, None),
        Err(Error::PartialImage)
    ));
    assert!(out.is_empty());
}

#[test]
fn rejects_files_that_are_not_ffu_images() {
    assert!(matches!(
        Ffu::new(Cursor::new(Vec::new())),
        Err(Error::NotAnFfu)
    ));
    assert!(matches!(
        Ffu::new(Cursor::new(vec![0u8; 0x1000])),
        Err(Error::NotAnFfu)
    ));

    let good = build_ffu(&standard_blocks());

    let mut longer = good.clone();
    longer.push(0);
    assert!(matches!(
        Ffu::new(Cursor::new(longer)),
        Err(Error::SizeMismatch { expected, actual }) if expected + 1 == actual
    ));

    let mut shorter = good.clone();
    shorter.truncate(good.len() - CHUNK);
    assert!(matches!(
        Ffu::new(Cursor::new(shorter)),
        Err(Error::SizeMismatch { .. })
    ));

    let mut bad_image = good.clone();
    bad_image[CHUNK + 4] = b'X';
    assert!(matches!(
        Ffu::new(Cursor::new(bad_image)),
        Err(Error::BadHeader(_))
    ));

    let mut no_gpt = good.clone();
    no_gpt[3 * CHUNK + 0x200] = b'X';
    assert!(matches!(Ffu::new(Cursor::new(no_gpt)), Err(Error::Gpt(_))));

    for chunk_kb in [0u32, MAX_CHUNK_KB + 1, u32::MAX] {
        let mut bad_chunk = good.clone();
        le::write_u32(&mut bad_chunk, 0x10, chunk_kb).unwrap();
        assert!(matches!(
            Ffu::new(Cursor::new(bad_chunk)),
            Err(Error::BadHeader(_))
        ));
    }

    // Header sizes that point far outside the file.
    for offset in [0x00, 0x18, 0x1C] {
        let mut huge = good.clone();
        le::write_u32(&mut huge, offset, u32::MAX).unwrap();
        assert!(matches!(
            Ffu::new(Cursor::new(huge)),
            Err(Error::BadHeader(_))
        ));
    }
}

#[test]
fn damaged_write_descriptors_are_errors() {
    let good = build_ffu(&standard_blocks());
    let store = 2 * CHUNK;
    let descriptors = store + 248 + 12;

    // More descriptors than there are.
    let mut too_many = good.clone();
    le::write_u32(&mut too_many, store + 208, u32::MAX).unwrap();
    assert!(Ffu::new(Cursor::new(too_many)).is_err());

    // A location count that runs out of the header.
    let mut locations = good.clone();
    le::write_u32(&mut locations, descriptors, u32::MAX).unwrap();
    assert!(Ffu::new(Cursor::new(locations)).is_err());

    // A disk chunk far beyond any disk.
    let mut far = good.clone();
    le::write_u32(&mut far, descriptors + 12, u32::MAX).unwrap();
    assert!(matches!(
        Ffu::new(Cursor::new(far)),
        Err(Error::BadHeader(_))
    ));

    // A chunk count that does not match the payload.
    let mut count = good.clone();
    le::write_u32(&mut count, descriptors + 4, 0x00FF_FFFF).unwrap();
    assert!(Ffu::new(Cursor::new(count)).is_err());
}

#[test]
fn recognises_ffu_files_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let file = build_ffu(&standard_blocks());

    let complete = dir.path().join("image.ffu");
    std::fs::write(&complete, &file).unwrap();
    assert!(is_ffu(&complete).unwrap());
    let mut ffu = Ffu::open(&complete).unwrap();
    assert!(!ffu.is_partial());
    assert_eq!(ffu.get_partition("SBL1").unwrap(), sbl1_chunk());

    let partial_path = dir.path().join("image.ffupart");
    let extents = ffu.file_extents(|p| p.name == "PLAT");
    std::fs::write(&partial_path, partial_of(&file, &extents)).unwrap();
    assert!(is_ffu(&partial_path).unwrap());
    let mut partial = Ffu::open(&partial_path).unwrap();
    assert!(partial.is_partial());
    assert_eq!(partial.platform_id(), "Microsoft.MSM8992.P6218");
    assert!(matches!(
        partial.get_partition("SBL1"),
        Err(Error::PartialImage)
    ));

    // The signed headers of a partial FFU are those of the complete image,
    // but they are not at the start of its file: what is sent to a phone is
    // taken from the reader.
    let header_size = partial.header_size() as usize;
    let headers = [
        partial.security_header(),
        partial.image_header(),
        partial.store_header(),
    ]
    .concat();
    assert_eq!(headers.len(), header_size);
    assert_eq!(headers, file[..header_size]);
    let raw = std::fs::read(&partial_path).unwrap();
    assert!(raw.starts_with(b"WPI-PARTIAL-FFU\0"));
    assert_ne!(raw[..header_size], file[..header_size]);

    let other = dir.path().join("other.bin");
    std::fs::write(&other, b"not an image at all").unwrap();
    assert!(!is_ffu(&other).unwrap());
    std::fs::write(&other, b"short").unwrap();
    assert!(!is_ffu(&other).unwrap());
    assert!(is_ffu(dir.path().join("missing.ffu")).is_err());
}
