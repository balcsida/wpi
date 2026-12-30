//! Tests of the NTFS target on volumes that are built by hand.

use std::io::Cursor;

use wpi_patch::PatchTarget;

use crate::journal::tests::JournalSpec;
use crate::ntfs_image::{
    CLUSTER, COMPRESSED, ENCRYPTED, FILE_ATTRIBUTE_REPARSE_POINT, FileSpec, LZX, MAP_CLUSTER,
    NtfsBuilder, RECORD, ROOT, Run, SLACK, SPARSE, VOLUME_CLUSTERS, XPRESS4K,
};
use crate::testing::{disk_image, mem_disk};
use crate::wof::tests::{samples, stream};
use crate::{
    Error, Extent, FileStorage, JournalState, MassStorage, NtfsTarget, PartitionStream, VolumeKind,
};

const KERNEL: &str = r"Windows\System32\kernel.exe";
const LINK: &str = r"Windows\link.dll";
const SMALL: &str = r"Windows\System32\small.dll";
const ONE: &str = r"Windows\System32\one.sys";
const SPARSE_FILE: &str = r"Windows\System32\sparse.bin";
const PACKED: &str = r"Windows\System32\packed.dll";
const SECRET: &str = r"Windows\System32\secret.dll";
const LISTED: &str = r"Windows\System32\listed.dll";
const STREAMS: &str = r"Windows\System32\streams.dll";
const SHORT: &str = r"Windows\System32\short.dat";
const EMPTY: &str = r"Windows\System32\empty.txt";

/// Bytes that the content of no file has.
const NEW: [u8; 4] = [0xFB, 0xFC, 0xFD, 0xFE];

/// How many files only fill the directory.
const FILLERS: usize = 40;

/// Content that tells its place, different for every seed.
fn content(seed: usize, len: usize) -> Vec<u8> {
    (0..len)
        .map(|index| ((index * 7 + index / 251 + seed) % 251) as u8)
        .collect()
}

fn filler_name(index: usize) -> String {
    format!("file{index:02}.dll")
}

/// The record numbers of files that the tests change behind the back of the
/// file system.
struct Records {
    small: u64,
    kernel: u64,
    stale: u64,
    gone: u64,
}

/// The files of the volume and their content, by the path that names them.
fn files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (KERNEL, content(1, 0x5800)),
        (SMALL, content(2, 600)),
        (ONE, content(3, 0x1234)),
        (LISTED, content(4, 0x3F00)),
        (STREAMS, content(5, 0x1100)),
        (EMPTY, Vec::new()),
    ]
}

fn content_of(path: &str) -> Vec<u8> {
    let files = files();
    let (_, content) = files.iter().find(|(name, _)| *name == path).unwrap();
    content.clone()
}

/// The content of the sparse file: its second and third cluster are a hole.
fn sparse_content() -> Vec<u8> {
    let mut content = content(6, 4 * CLUSTER);
    content[CLUSTER..3 * CLUSTER].fill(0);
    content
}

/// A volume with one file of every kind.
fn builder() -> (NtfsBuilder, Records) {
    let mut builder = NtfsBuilder::new();
    let windows = builder.dir(ROOT, "Windows");
    let system32 = builder.dir(windows, "System32");
    // The names of this directory do not fit in its record: its index is a
    // tree of three levels.
    builder.spread_index(system32, 2, 2);
    for index in 0..FILLERS {
        let name = filler_name(index);
        builder.file(system32, &name, FileSpec::resident(name.as_bytes()));
    }

    let kernel = builder.file(
        system32,
        "kernel.exe",
        FileSpec::fragments(&content_of(KERNEL), &[2, 1, 3]),
    );
    builder.link(windows, "link.dll", kernel);
    let small = builder.file(
        system32,
        "small.dll",
        FileSpec::resident(&content_of(SMALL)),
    );
    builder.file(system32, "one.sys", FileSpec::contiguous(&content_of(ONE)));
    builder.file(
        system32,
        "sparse.bin",
        FileSpec::runs(
            &sparse_content(),
            &[Run::Clusters(1), Run::Hole(2), Run::Clusters(1)],
        )
        .flags(SPARSE),
    );
    builder.file(
        system32,
        "packed.dll",
        FileSpec::contiguous(&content(7, 0x2000)).flags(COMPRESSED),
    );
    builder.file(
        system32,
        "secret.dll",
        FileSpec::contiguous(&content(8, 0x800)).flags(ENCRYPTED),
    );
    // A file whose runs are told in two records.
    builder.file(
        system32,
        "listed.dll",
        FileSpec::fragments(&content_of(LISTED), &[1, 1, 1, 1]).split_at(2),
    );
    // A file with two more streams, one of them in clusters.
    let streams = builder.file(
        system32,
        "streams.dll",
        FileSpec::contiguous(&content_of(STREAMS)),
    );
    builder.add_data(
        streams,
        "Zone.Identifier",
        FileSpec::resident(b"[ZoneTransfer]"),
    );
    builder.add_data(streams, "big", FileSpec::contiguous(&content(9, 0x1800)));
    // A file of which only the first half was ever written.
    builder.file(
        system32,
        "short.dat",
        FileSpec::contiguous(&content(10, 0x3000)).initialized(0x1800),
    );
    builder.file(system32, "empty.txt", FileSpec::resident(b""));

    // The root directory has more names than fit in its record, too.
    builder.spread_index(ROOT, 1, 2);
    let junction = builder.dir(ROOT, "Junction");
    builder.set_file_attributes(junction, FILE_ATTRIBUTE_REPARSE_POINT);
    builder.file(junction, "inside.txt", FileSpec::resident(b"inside"));
    let symlink = builder.file(ROOT, "symlink.txt", FileSpec::resident(b"link"));
    builder.set_file_attributes(symlink, FILE_ATTRIBUTE_REPARSE_POINT);
    let stale = builder.file(ROOT, "stale.txt", FileSpec::resident(b"stale"));
    let gone = builder.file(ROOT, "gone.txt", FileSpec::resident(b"gone"));

    let records = Records {
        small,
        kernel,
        stale,
        gone,
    };
    (builder, records)
}

fn volume() -> Vec<u8> {
    builder().0.build()
}

fn open(image: Vec<u8>) -> NtfsTarget<Cursor<Vec<u8>>> {
    NtfsTarget::new(Cursor::new(image)).unwrap()
}

fn image_of(target: NtfsTarget<Cursor<Vec<u8>>>) -> Vec<u8> {
    target.into_inner().into_inner()
}

/// The error of this crate that the target has reported.
fn storage_error(error: &wpi_patch::Error) -> &Error {
    Error::from_patch_error(error).unwrap_or_else(|| panic!("not an error of the storage: {error}"))
}

/// The positions at which two images differ.
fn differences(before: &[u8], after: &[u8]) -> Vec<u64> {
    assert_eq!(before.len(), after.len());
    (0..before.len())
        .filter(|index| before[*index] != after[*index])
        .map(|index| index as u64)
        .collect()
}

#[test]
fn files_are_found_without_regard_to_case() {
    // Once with index blocks of a cluster, and once with smaller ones, which
    // NTFS numbers in units of 512 bytes. MainOS has those.
    for index_block_size in [CLUSTER, 0x800] {
        let (mut builder, _) = builder();
        builder.set_index_block_size(index_block_size);
        let mut target = open(builder.build());

        for (path, content) in files() {
            assert!(target.exists(path).unwrap(), "{path}");
            assert_eq!(target.read(path).unwrap(), content, "{path}");
            let upper = path.to_ascii_uppercase();
            assert_eq!(target.read(&upper).unwrap(), content, "{upper}");
            let lower = path.to_ascii_lowercase().replace('\\', "/");
            assert_eq!(target.read(&lower).unwrap(), content, "{lower}");
        }
        // Every name of the large directory is found, in whichever node of
        // its index it is.
        for index in 0..FILLERS {
            let name = filler_name(index);
            let path = format!(r"windows\SYSTEM32\{name}");
            assert_eq!(target.read(&path).unwrap(), name.as_bytes(), "{path}");
        }

        // Names that are not there: before the first, after the last, and
        // between two others.
        for name in [
            "aaaa",
            "zzzz",
            "file20.dlk",
            "file20.dlm",
            "file2",
            "kernel.exe2",
            "0",
        ] {
            let path = format!(r"Windows\System32\{name}");
            assert!(!target.exists(&path).unwrap(), "{path}");
            assert!(
                matches!(target.read(&path), Err(wpi_patch::Error::FileNotFound(missing)) if missing == path),
                "{path}"
            );
        }
        assert!(!target.exists(r"Nothing\here.txt").unwrap());
        assert!(!target.exists("nothing.txt").unwrap());
        // A file where a directory has to be.
        assert!(!target.exists(r"Windows\System32\one.sys\more").unwrap());
        assert!(matches!(
            target.read(r"Windows\System32\one.sys\more"),
            Err(wpi_patch::Error::FileNotFound(_))
        ));
    }
}

#[test]
fn every_kind_of_storage_is_read() {
    let mut target = open(volume());
    assert_eq!(target.cluster_size(), CLUSTER as u32);
    assert_eq!(target.size(), 0x200 * CLUSTER as u64);
    assert_eq!(target.state().journal, JournalState::Empty);
    assert!(target.state().is_clean());

    // A hole of a sparse file reads as zeros.
    assert_eq!(target.read(SPARSE_FILE).unwrap(), sparse_content());
    // What was never written reads as zeros, whatever the clusters hold.
    let mut short = content(10, 0x3000);
    short[0x1800..].fill(0);
    assert_eq!(target.read(SHORT).unwrap(), short);
    // The same file through its other name.
    assert_eq!(target.read(LINK).unwrap(), content_of(KERNEL));
}

#[test]
fn the_layout_tells_where_a_file_is() {
    let (builder, records) = builder();
    let image = builder.build();
    let mut target = open(image.clone());

    let kernel = target.layout(KERNEL).unwrap();
    assert_eq!(kernel.record_number, records.kernel);
    assert_eq!(kernel.link_count, 2);
    assert_eq!(kernel.size, 0x5800);
    assert_eq!(kernel.initialized_size, 0x5800);
    assert!(!kernel.is_resident() && !kernel.compressed && !kernel.encrypted && !kernel.sparse);
    // Three fragments of two, one and three clusters.
    let extents = kernel.extents();
    let lengths: Vec<(u64, u64)> = extents
        .iter()
        .map(|extent| (extent.file_offset, extent.len))
        .collect();
    assert_eq!(lengths, [(0, 0x2000), (0x2000, 0x1000), (0x3000, 0x3000)]);
    // The content is where the layout says, and the rest of the last
    // cluster is not part of the file.
    let content = content_of(KERNEL);
    for extent in extents {
        let start = extent.volume_offset.unwrap() as usize;
        let stored = &image[start..start + extent.len as usize];
        let file_start = extent.file_offset as usize;
        let file_end = (file_start + stored.len()).min(content.len());
        assert_eq!(
            stored[..file_end - file_start],
            content[file_start..file_end]
        );
        assert!(
            stored[file_end - file_start..]
                .iter()
                .all(|byte| *byte == SLACK)
        );
    }
    let ranges = kernel.volume_ranges();
    assert_eq!(ranges.len(), 3);
    assert_eq!(ranges[1].end - ranges[1].start, 0x1000);
    assert_eq!(target.layout(LINK).unwrap(), kernel);

    // A small file is in its record.
    let small = target.layout(SMALL).unwrap();
    assert!(small.is_resident());
    assert_eq!(small.link_count, 1);
    assert_eq!((small.size, small.initialized_size), (600, 600));
    assert!(small.extents().is_empty());
    let record = NtfsBuilder::record_position(records.small) as u64;
    let FileStorage::Resident {
        record_offset,
        record_len,
        value_offset,
    } = small.storage
    else {
        panic!("not resident");
    };
    assert_eq!((record_offset, record_len), (record, RECORD as u64));
    let whole_record = record..record + RECORD as u64;
    assert_eq!(small.volume_ranges(), [whole_record]);
    // The content crosses the end of the first block of the record, where
    // the stored record has its update sequence number.
    assert!(value_offset < 510 && value_offset + 600 > 512);
    let stored = &image[(record + value_offset) as usize..][..600];
    let content = content_of(SMALL);
    let at_fixup = (510 - value_offset) as usize;
    assert_eq!(stored[..at_fixup], content[..at_fixup]);
    assert_eq!(stored[at_fixup..at_fixup + 2], [0x42, 0x00]);
    assert_eq!(stored[at_fixup + 2..], content[at_fixup + 2..]);

    // The flags of the other kinds.
    let sparse = target.layout(SPARSE_FILE).unwrap();
    assert!(sparse.sparse && !sparse.compressed);
    assert_eq!(sparse.extents().len(), 3);
    assert_eq!(
        sparse.extents()[1],
        Extent {
            file_offset: 0x1000,
            len: 0x2000,
            volume_offset: None
        }
    );
    assert_eq!(sparse.volume_ranges().len(), 2);
    assert!(target.layout(PACKED).unwrap().compressed);
    assert!(target.layout(SECRET).unwrap().encrypted);
    let short = target.layout(SHORT).unwrap();
    assert_eq!((short.size, short.initialized_size), (0x3000, 0x1800));
    // The runs of both records, in the order of the file.
    let listed = target.layout(LISTED).unwrap();
    let offsets: Vec<u64> = listed
        .extents()
        .iter()
        .map(|extent| extent.file_offset)
        .collect();
    assert_eq!(offsets, [0, 0x1000, 0x2000, 0x3000]);
    assert_eq!(listed.size, 0x3F00);
    // A file without content.
    let empty = target.layout(EMPTY).unwrap();
    assert_eq!(empty.size, 0);
}

/// Writes to a file and checks the file, the volume and what an independent
/// reader makes of it.
fn check_write(path: &str, offset: usize, len: usize) {
    let image = volume();
    let mut target = open(image.clone());
    let old = target.read(path).unwrap();
    let patch: Vec<u8> = (0..len).map(|index| !old[offset + index] ^ 0x10).collect();
    let mut new = old.clone();
    new[offset..offset + len].copy_from_slice(&patch);

    target.write_at(path, offset as u64, &patch).unwrap();
    assert_eq!(target.read(path).unwrap(), new, "{path}");
    let layout = target.layout(path).unwrap();
    let after = image_of(target);

    // As many bytes of the volume differ as were written, and all of them
    // are in the clusters or in the record of the file.
    let changed = differences(&image, &after);
    assert_eq!(changed.len(), len, "{path}");
    let ranges = layout.volume_ranges();
    for position in &changed {
        assert!(
            ranges.iter().any(|range| range.contains(position)),
            "{path}: byte {position:#x} is outside the file"
        );
    }

    // Writing the old bytes back gives the volume of before.
    let mut target = open(after.clone());
    target
        .write_at(path, offset as u64, &old[offset..offset + len])
        .unwrap();
    assert_eq!(image_of(target), image, "{path}");

    // The `ntfs` crate reads the new content, which also means that the
    // record of the file is still valid. It does not join the pieces of a
    // file that are told in two records.
    if path == LISTED {
        return;
    }
    let mut fs = Cursor::new(after);
    let ntfs = ntfs::Ntfs::new(&mut fs).unwrap();
    let file = ntfs.file(&mut fs, layout.record_number).unwrap();
    let item = file.data(&mut fs, "").unwrap().unwrap();
    let attribute = item.to_attribute().unwrap();
    let mut value = attribute.value(&mut fs).unwrap();
    let mut read_back = vec![0u8; new.len()];
    ntfs::NtfsReadSeek::read_exact(&mut value, &mut fs, &mut read_back).unwrap();
    assert_eq!(read_back, new, "{path}");
}

#[test]
fn a_write_changes_only_the_bytes_of_the_file() {
    // In one fragment, over two and over all three.
    check_write(KERNEL, 0x10, 0x20);
    check_write(KERNEL, 0x1FF0, 0x20);
    check_write(KERNEL, 0x1FFF, 0x1002);
    check_write(KERNEL, 0, 0x5800);
    check_write(KERNEL, 0x57FF, 1);
    check_write(ONE, 0x1230, 4);
    // Over the pieces of two records.
    check_write(LISTED, 0x1FF8, 0x10);
    check_write(LISTED, 0, 0x3F00);
    // The stream without a name of a file that has others.
    check_write(STREAMS, 0x800, 0x100);
}

#[test]
fn a_write_to_a_small_file_keeps_its_record_valid() {
    // Before, over and after the bytes at the end of the first block of the
    // record, which are stored elsewhere in it.
    let image = volume();
    let value_offset = match open(image).layout(SMALL).unwrap().storage {
        FileStorage::Resident { value_offset, .. } => value_offset as usize,
        FileStorage::Clusters { .. } => panic!("not resident"),
    };
    let at_fixup = 510 - value_offset;
    check_write(SMALL, 0, 4);
    check_write(SMALL, at_fixup - 2, 2);
    check_write(SMALL, at_fixup - 1, 4);
    check_write(SMALL, at_fixup, 2);
    check_write(SMALL, at_fixup + 1, 1);
    check_write(SMALL, at_fixup + 2, 8);
    check_write(SMALL, 0, 600);
    check_write(SMALL, 599, 1);
}

#[test]
fn a_write_shows_through_every_name_of_the_file() {
    let mut target = open(volume());
    target.write_at(LINK, 0x2FFE, b"patch").unwrap();
    let mut expected = content_of(KERNEL);
    expected[0x2FFE..0x3003].copy_from_slice(b"patch");
    assert_eq!(target.read(KERNEL).unwrap(), expected);
    assert_eq!(target.read(LINK).unwrap(), expected);
}

#[test]
fn a_write_outside_the_file_is_refused() {
    let image = volume();
    let mut target = open(image.clone());
    for (path, offset, len) in [
        (KERNEL, 0x5800u64, 1usize),
        (KERNEL, 0x57FF, 2),
        (KERNEL, u64::MAX, 1),
        (SMALL, 600, 1),
        (SMALL, 599, 2),
        (EMPTY, 0, 1),
    ] {
        let result = target.write_at(path, offset, &vec![0xAA; len]);
        assert!(
            matches!(
                &result,
                Err(wpi_patch::Error::OutOfBounds { offset: at, len: count, .. })
                    if *at == offset && *count == len
            ),
            "{path} {offset:#x} {len}: {result:?}"
        );
    }
    // Nothing at the end of a file is nothing.
    target.write_at(KERNEL, 0x5800, &[]).unwrap();
    target.write_at(EMPTY, 0, &[]).unwrap();
    assert_eq!(image_of(target), image);
}

#[test]
fn what_cannot_be_done_is_refused() {
    let (mut builder, records) = builder();
    builder.reuse_record(records.stale);
    builder.free_record(records.gone);
    let image = builder.build();
    let mut target = open(image.clone());

    // Compressed and encrypted content.
    let error = target.read(PACKED).unwrap_err();
    assert!(matches!(storage_error(&error), Error::Compressed(path) if path == PACKED));
    let error = target.write_at(PACKED, 0, b"x").unwrap_err();
    assert!(matches!(storage_error(&error), Error::Compressed(_)));
    let error = target.read(SECRET).unwrap_err();
    assert!(matches!(storage_error(&error), Error::Encrypted(path) if path == SECRET));
    let error = target.write_at(SECRET, 0, b"x").unwrap_err();
    assert!(matches!(storage_error(&error), Error::Encrypted(_)));
    assert!(target.exists(PACKED).unwrap() && target.exists(SECRET).unwrap());

    // A sparse file can be written where it has clusters.
    target.write_at(SPARSE_FILE, 0xFFC, &NEW).unwrap();
    target.write_at(SPARSE_FILE, 0x3000, &NEW).unwrap();
    for (offset, len, hole) in [
        (0x1000u64, 1usize, 0x1000u64),
        (0xFFF, 2, 0x1000),
        (0x2FFF, 2, 0x2FFF),
        (0, 0x4000, 0x1000),
    ] {
        let error = target
            .write_at(SPARSE_FILE, offset, &vec![0x55; len])
            .unwrap_err();
        assert!(
            matches!(storage_error(&error), Error::SparseRange { offset: at, .. } if *at == hole),
            "{offset:#x} {len}: {error}"
        );
    }

    // What was never written cannot be written here either: NTFS would
    // still read it as zeros.
    target.write_at(SHORT, 0x17FC, &NEW).unwrap();
    for (offset, len) in [(0x1800u64, 1usize), (0x17FF, 2), (0x2FFF, 1)] {
        let error = target
            .write_at(SHORT, offset, &vec![0x55; len])
            .unwrap_err();
        assert!(
            matches!(
                storage_error(&error),
                Error::BeyondInitializedSize {
                    initialized_size: 0x1800,
                    ..
                }
            ),
            "{offset:#x} {len}: {error}"
        );
    }

    // Reparse points: a directory in the path, and the file itself.
    let error = target.read(r"Junction\inside.txt").unwrap_err();
    assert!(matches!(storage_error(&error), Error::ReparsePoint(path) if path == "Junction"));
    assert!(target.exists(r"Junction\inside.txt").is_err());
    let error = target.read("symlink.txt").unwrap_err();
    assert!(matches!(storage_error(&error), Error::ReparsePoint(path) if path == "symlink.txt"));
    let error = target.write_at("symlink.txt", 0, b"x").unwrap_err();
    assert!(matches!(storage_error(&error), Error::ReparsePoint(_)));

    // Directories and the files of the file system itself.
    assert!(!target.exists(r"Windows\System32").unwrap());
    let error = target.read(r"Windows\System32").unwrap_err();
    assert!(matches!(storage_error(&error), Error::NotAFile(_)));
    let error = target.read("$MFT").unwrap_err();
    assert!(matches!(storage_error(&error), Error::NotAFile(path) if path == "$MFT"));
    let error = target.write_at("$MFT", 0, b"x").unwrap_err();
    assert!(matches!(storage_error(&error), Error::NotAFile(_)));

    // A directory entry for a record that is another file by now, or free.
    for path in ["stale.txt", "gone.txt"] {
        let error = target.read(path).unwrap_err();
        assert!(
            matches!(storage_error(&error), Error::NtfsCorrupt { .. }),
            "{path}: {error}"
        );
        assert!(target.exists(path).is_err(), "{path}");
    }

    // Paths that the patch engine does not allow: other streams of a file,
    // and anything that leaves the volume.
    for path in [
        r"Windows\System32\streams.dll:Zone.Identifier",
        r"Windows\System32\streams.dll:big:$DATA",
        r"..\Windows\System32\one.sys",
        r"\Windows\System32\one.sys",
        r"Windows\System32\",
        "",
    ] {
        assert!(
            matches!(target.read(path), Err(wpi_patch::Error::InvalidPath { .. })),
            "{path}"
        );
        assert!(
            matches!(
                target.write_at(path, 0, b"x"),
                Err(wpi_patch::Error::InvalidPath { .. })
            ),
            "{path}"
        );
    }

    // Only the three writes that were allowed have changed the volume.
    let after = image_of(target);
    assert_eq!(differences(&image, &after).len(), 12);
}

#[test]
fn other_streams_of_a_file_are_left_alone() {
    let image = volume();
    let mut target = open(image.clone());
    let new = vec![0xA5u8; 0x1100];
    target.write_at(STREAMS, 0, &new).unwrap();
    assert_eq!(target.read(STREAMS).unwrap(), new);
    let after = image_of(target);

    // The two other streams are still what they were.
    let mut fs = Cursor::new(after);
    let mut ntfs = ntfs::Ntfs::new(&mut fs).unwrap();
    ntfs.read_upcase_table(&mut fs).unwrap();
    let record = open(image).layout(STREAMS).unwrap().record_number;
    let file = ntfs.file(&mut fs, record).unwrap();
    for (name, content) in [
        ("Zone.Identifier", b"[ZoneTransfer]".to_vec()),
        ("big", content(9, 0x1800)),
    ] {
        let item = file.data(&mut fs, name).unwrap().unwrap();
        let attribute = item.to_attribute().unwrap();
        let mut value = attribute.value(&mut fs).unwrap();
        let mut read_back = vec![0u8; content.len()];
        ntfs::NtfsReadSeek::read_exact(&mut value, &mut fs, &mut read_back).unwrap();
        assert_eq!(read_back, content, "{name}");
    }
}

#[test]
fn a_volume_that_is_not_ntfs_is_told_apart() {
    // BitLocker replaces the name in the boot sector.
    let (mut builder, _) = builder();
    builder.set_oem_name(b"-FVE-FS-");
    let image = builder.build();
    assert_eq!(VolumeKind::of(&image[..0x200]), VolumeKind::BitLocker);
    assert!(matches!(
        NtfsTarget::new(Cursor::new(image)),
        Err(Error::BitLocker)
    ));

    let (mut builder, _) = self::builder();
    builder.set_oem_name(b"MSDOS5.0");
    let mut image = builder.build();
    assert!(matches!(
        NtfsTarget::new(Cursor::new(image.clone())),
        Err(Error::NotNtfs(_))
    ));
    image[0x52..0x57].copy_from_slice(b"FAT32");
    assert!(matches!(
        NtfsTarget::new(Cursor::new(image)),
        Err(Error::NotNtfs(reason)) if reason.contains("FAT")
    ));

    assert!(matches!(
        NtfsTarget::new(Cursor::new(vec![0u8; 0x10000])),
        Err(Error::NotNtfs(_))
    ));
    // The name of NTFS, and nothing behind it.
    let mut named = vec![0u8; 0x10000];
    named[3..11].copy_from_slice(b"NTFS    ");
    assert!(matches!(
        NtfsTarget::new(Cursor::new(named)),
        Err(Error::NotNtfs(_))
    ));
    // A stream that ends inside the boot sector.
    assert!(matches!(
        NtfsTarget::new(Cursor::new(vec![0u8; 0x100])),
        Err(Error::VolumeIo { position: 0, .. })
    ));
    // A volume that is cut off behind its boot sector.
    let cut = volume()[..0x4000].to_vec();
    assert!(NtfsTarget::new(Cursor::new(cut)).is_err());
}

#[test]
fn a_volume_that_was_not_shut_down_cleanly_is_not_written() {
    let idle = JournalSpec::idle();
    let unclean = JournalSpec {
        dirty_pages_len: 0x40,
        ..idle
    };
    let closed = JournalSpec {
        in_use: false,
        ..unclean
    };
    let with = |journal: Option<&[u8]>, volume_flags: u16| {
        let (mut builder, _) = builder();
        if let Some(journal) = journal {
            builder.set_journal(journal);
        }
        builder.set_volume_flags(volume_flags);
        builder.build()
    };

    // The states in which nothing stands against a write.
    for (journal, state) in [
        (None, JournalState::Empty),
        (Some(idle.build()), JournalState::Idle),
        (Some(closed.build()), JournalState::Clean),
    ] {
        let mut target = open(with(journal.as_deref(), 0));
        assert_eq!(target.state().journal, state);
        assert!(target.state().is_clean() && !target.state().dirty);
        target.write_at(KERNEL, 0, b"patched").unwrap();
        target.write_at(SMALL, 0, b"patched").unwrap();
    }

    // A journal with changes, a journal that cannot be read, and a volume
    // that Windows wants to check.
    let zeros = vec![0u8; 0x2000];
    for (journal, volume_flags, state, dirty) in [
        (Some(unclean.build()), 0, JournalState::Unclean, false),
        (Some(zeros), 0, JournalState::Unknown, false),
        (None, 1, JournalState::Empty, true),
        (Some(idle.build()), 1, JournalState::Idle, true),
    ] {
        let image = with(journal.as_deref(), volume_flags);
        let mut target = open(image.clone());
        assert_eq!(target.state().journal, state);
        assert_eq!(target.state().dirty, dirty);
        assert!(!target.state().is_clean());

        // Reading is not affected.
        assert_eq!(target.read(KERNEL).unwrap(), content_of(KERNEL));
        for path in [KERNEL, SMALL] {
            let error = target.write_at(path, 0, b"patched").unwrap_err();
            assert!(
                matches!(storage_error(&error), Error::UncleanVolume(_)),
                "{state:?} {path}: {error}"
            );
        }
        assert_eq!(image_of(target), image);

        // The caller can take the risk.
        let mut target = open(image).allow_unclean_volume(true);
        target.write_at(KERNEL, 0, b"patched").unwrap();
        target.write_at(SMALL, 0, b"patched").unwrap();
        assert_eq!(&target.read(KERNEL).unwrap()[..7], b"patched");
        assert_eq!(&target.read(SMALL).unwrap()[..7], b"patched");
    }
}

#[test]
fn damaged_structures_are_errors() {
    let (builder, records) = builder();
    let image = builder.build();
    let small = NtfsBuilder::record_position(records.small);
    let kernel = NtfsBuilder::record_position(records.kernel);

    let with = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut damaged = image.clone();
        change(&mut damaged);
        open(damaged)
    };
    // A record that was torn: the second block is from another write.
    let mut target = with(&|image| image[small + 1022] ^= 0xFF);
    assert!(target.read(SMALL).is_err());
    assert!(target.write_at(SMALL, 0, b"x").is_err());
    // A record without its signature.
    let mut target = with(&|image| image[kernel..kernel + 4].copy_from_slice(b"BAAD"));
    assert!(target.read(KERNEL).is_err());
    assert!(target.exists(KERNEL).is_err());
    // The other files are still there.
    assert_eq!(target.read(ONE).unwrap(), content_of(ONE));

    // An index block of the large directory that was torn, or is not one.
    // When a block is damaged, the names below it cannot be looked up.
    let blocks: Vec<usize> = image
        .windows(4)
        .enumerate()
        .filter(|(_, bytes)| *bytes == b"INDX")
        .map(|(position, _)| position)
        .collect();
    // Two of the root directory and twelve of the large one.
    assert_eq!(blocks.len(), 14);
    let lookups = |target: &mut NtfsTarget<Cursor<Vec<u8>>>| {
        let mut failed = 0;
        for index in 0..FILLERS {
            let path = format!(r"Windows\System32\{}", filler_name(index));
            match target.exists(&path) {
                Ok(found) => assert!(found, "{path}"),
                Err(_) => failed += 1,
            }
        }
        failed
    };
    assert_eq!(lookups(&mut open(image.clone())), 0);
    let mut damaged_lookups = 0;
    for block in &blocks {
        let mut torn = with(&|image| image[block + 0x1FE] ^= 0xFF);
        let mut renamed = with(&|image| image[*block] = b'X');
        let mut moved = with(&|image| image[block + 0x10] ^= 0x40);
        let failures = [
            lookups(&mut torn),
            lookups(&mut renamed),
            lookups(&mut moved),
        ];
        // The root directory has blocks, too: with one of those damaged,
        // either nothing below `Windows` is found, or everything is.
        assert!(
            failures.iter().all(|failed| *failed == failures[0]),
            "{block:#x}: {failures:?}"
        );
        damaged_lookups += failures[0];
    }
    assert!(damaged_lookups > FILLERS);
}

#[test]
fn the_target_works_on_a_partition_of_a_disk() {
    let volume = volume();
    let sectors = volume.len() / 0x200;
    let first = 0x800usize;
    let partitions = [
        ("EFIESP", 0x100u64, 0x1FFu64),
        ("MainOS", first as u64, (first + sectors - 1) as u64),
        (
            "Data",
            (first + sectors) as u64,
            (first + sectors + 0xFF) as u64,
        ),
    ];
    let mut image = disk_image(&partitions, first + sectors + 0x200);
    image[first * 0x200..(first + sectors) * 0x200].copy_from_slice(&volume);
    let before = image.clone();

    let mut storage = MassStorage::new(mem_disk(image));
    assert_eq!(storage.volume_kind("MainOS").unwrap(), VolumeKind::Ntfs);
    assert_eq!(storage.volume_kind("Data").unwrap(), VolumeKind::Unknown);
    let stream = storage.partition_stream("mainos").unwrap();
    assert_eq!(stream.len(), volume.len() as u64);
    let mut target = NtfsTarget::new(stream).unwrap();
    assert_eq!(target.read(KERNEL).unwrap(), content_of(KERNEL));
    target.write_at(KERNEL, 0x1FFF, &NEW[..2]).unwrap();
    target.write_at(SMALL, 0x100, &NEW[2..]).unwrap();
    let kernel = target.layout(KERNEL).unwrap();
    let small = target.layout(SMALL).unwrap();
    drop(target);

    // The changes are in the partition, at the places of the layout.
    let after = storage.into_inner().into_inner().into_inner();
    let changed = differences(&before, &after);
    assert_eq!(changed.len(), 4);
    let base = (first * 0x200) as u64;
    let ranges: Vec<_> = [kernel.volume_ranges(), small.volume_ranges()].concat();
    for position in changed {
        assert!(
            ranges
                .iter()
                .any(|range| range.contains(&(position - base)))
        );
    }

    // A partition that does not hold NTFS.
    let mut storage = MassStorage::new(mem_disk(after));
    let stream = storage.partition_stream("Data").unwrap();
    assert!(matches!(NtfsTarget::new(stream), Err(Error::NotNtfs(_))));
    // A stream over a part of the volume ends before its structures do.
    let disk = storage.into_inner();
    let stream = PartitionStream::new(disk, first as u64, 0x20).unwrap();
    assert!(NtfsTarget::new(stream).is_err());
}

const COMPACT: &str = r"Windows\System32\compact.dll";
const TINY: &str = r"Windows\System32\tiny.dll";
const LZX_FILE: &str = r"Windows\System32\lzx.dll";
const BROKEN: &str = r"Windows\System32\broken.dll";
const THIN: &str = r"Windows\thin.dll";

/// The chunks of a file that Windows stores compressed, as they are stored
/// and as they are read: two that are packed, one that did not get smaller,
/// and a short one at the end.
fn compact_chunks() -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let [(text, text_content), (runs, runs_content), _] = samples().try_into().unwrap();
    let plain = content(11, 0x1000);
    (
        vec![runs.clone(), runs, plain.clone(), text],
        vec![runs_content.clone(), runs_content, plain, text_content],
    )
}

/// A volume with files that Windows stores compressed, and the record number
/// of the one that the tests patch.
fn compact_builder() -> (NtfsBuilder, u64) {
    let (stored, chunks) = compact_chunks();
    let size = chunks.concat().len();
    let packed = stream(&stored);
    let (short, short_content) = samples().swap_remove(2);

    let mut builder = NtfsBuilder::new();
    let windows = builder.dir(ROOT, "Windows");
    let system32 = builder.dir(windows, "System32");
    let spec = FileSpec::contiguous(&content(12, 0x2800));
    builder.file(system32, "before.sys", spec);
    let spec = FileSpec::contiguous(&packed);
    let compact = builder.packed_file(system32, "compact.dll", size, XPRESS4K, spec);
    let spec = FileSpec::contiguous(&content(13, 0x1800));
    builder.file(system32, "after.sys", spec);
    // One whose packed content is in its record, one that is packed in a way
    // that is not read here, and one whose packed content is damaged.
    let spec = FileSpec::resident(&short);
    builder.packed_file(system32, "tiny.dll", short_content.len(), XPRESS4K, spec);
    let spec = FileSpec::contiguous(&packed);
    builder.packed_file(system32, "lzx.dll", size, LZX, spec);
    let spec = FileSpec::contiguous(&[0u8; 0x900]);
    builder.packed_file(system32, "broken.dll", size, XPRESS4K, spec);
    // One whose packed content is marked as sparse.
    let spec = FileSpec::contiguous(&packed).flags(SPARSE);
    builder.packed_file(windows, "thin.dll", size, XPRESS4K, spec);
    (builder, compact)
}

/// What the `ntfs` crate reads of the packed content of a file: the bytes,
/// and the clusters that hold them.
fn packed_stream_of(image: &[u8], record: u64) -> (Vec<u8>, Vec<u64>) {
    let mut fs = Cursor::new(image);
    let ntfs = ntfs::Ntfs::new(&mut fs).unwrap();
    let file = ntfs.file(&mut fs, record).unwrap();
    let named = |attribute: &ntfs::NtfsAttribute| {
        attribute.name().unwrap().to_string_lossy() == "WofCompressedData"
    };
    let attribute = file.attributes_raw().map(Result::unwrap).find(named);
    let attribute = attribute.unwrap();
    let mut value = attribute.value(&mut fs).unwrap();
    let ntfs::attribute_value::NtfsAttributeValue::NonResident(runs) = value.clone() else {
        panic!("the packed content is in the record");
    };
    let mut clusters = Vec::new();
    for run in runs.data_runs() {
        let run = run.unwrap();
        let first = run.data_position().value().unwrap().get() / CLUSTER as u64;
        clusters.extend(first..first + run.allocated_size() / CLUSTER as u64);
    }
    let mut bytes = vec![0u8; attribute.value_length() as usize];
    ntfs::NtfsReadSeek::read_exact(&mut value, &mut fs, &mut bytes).unwrap();
    (bytes, clusters)
}

/// The clusters that the map of the volume shows as in use.
fn used_clusters(image: &[u8]) -> Vec<u64> {
    let map = &image[MAP_CLUSTER as usize * CLUSTER..];
    (0..VOLUME_CLUSTERS as u64)
        .filter(|cluster| map[(cluster / 8) as usize] & 1 << (cluster % 8) != 0)
        .collect()
}

#[test]
fn a_file_that_windows_compressed_is_read() {
    let (_, chunks) = compact_chunks();
    let mut target = open(compact_builder().0.build());
    assert!(target.exists(COMPACT).unwrap());
    assert_eq!(target.read(COMPACT).unwrap(), chunks.concat());
    assert_eq!(target.read(TINY).unwrap(), samples()[2].1);
    assert_eq!(
        target.layout(COMPACT).unwrap().size,
        chunks.concat().len() as u64
    );
}

#[test]
fn a_patch_of_a_compressed_file_moves_its_packed_content() {
    let (builder, record) = compact_builder();
    let image = builder.build();
    let (stored, mut chunks) = compact_chunks();
    let (old_stream, old_clusters) = packed_stream_of(&image, record);
    assert_eq!(old_stream, stream(&stored));

    // Over the end of a packed chunk and the start of the one that is stored
    // as it is.
    let mut target = open(image.clone());
    target.write_at(COMPACT, 0x1FFE, &NEW).unwrap();
    chunks[1][0xFFE..].copy_from_slice(&NEW[..2]);
    chunks[2][..2].copy_from_slice(&NEW[2..]);
    assert_eq!(target.read(COMPACT).unwrap(), chunks.concat());
    let after = image_of(target);
    assert_eq!(open(after.clone()).read(COMPACT).unwrap(), chunks.concat());

    // The chunks with the new bytes are stored as they are now, and the
    // others as before, in clusters that were free.
    let (new_stream, new_clusters) = packed_stream_of(&after, record);
    let expected = [&stored[0], &chunks[1], &chunks[2], &stored[3]].map(Vec::clone);
    assert_eq!(new_stream, stream(&expected));
    assert_eq!(new_clusters.len(), new_stream.len().div_ceil(CLUSTER));
    let was_used = used_clusters(&image);
    assert!(new_clusters.iter().all(|new| !was_used.contains(new)));
    // The map of the volume has the new clusters, and no longer the old ones.
    let mut expected: Vec<u64> = was_used
        .into_iter()
        .filter(|cluster| !old_clusters.contains(cluster))
        .chain(new_clusters.iter().copied())
        .collect();
    expected.sort_unstable();
    assert_eq!(used_clusters(&after), expected);

    // The record has a new update sequence number, as after a write by NTFS.
    let record_at = NtfsBuilder::record_position(record);
    let sequence = |image: &[u8]| {
        let at =
            record_at + u16::from_le_bytes([image[record_at + 4], image[record_at + 5]]) as usize;
        u16::from_le_bytes([image[at], image[at + 1]])
    };
    assert_eq!(sequence(&after), sequence(&image) + 1);

    // Nothing else has changed on the volume: only the map, the record of
    // the file and the new clusters.
    let record_at = record_at as u64;
    let in_new_clusters = |position: &u64| new_clusters.contains(&(position / CLUSTER as u64));
    for position in differences(&image, &after) {
        assert!(
            position / CLUSTER as u64 == MAP_CLUSTER
                || (record_at..record_at + RECORD as u64).contains(&position)
                || in_new_clusters(&position),
            "byte {position:#x} has changed"
        );
    }

    // A second patch of these chunks goes where they lie.
    let mut target = open(after.clone());
    target.write_at(COMPACT, 0x1800, &NEW).unwrap();
    chunks[1][0x800..0x804].copy_from_slice(&NEW);
    assert_eq!(target.read(COMPACT).unwrap(), chunks.concat());
    let changed = differences(&after, &image_of(target));
    assert_eq!(changed.len(), NEW.len());
    assert!(changed.iter().all(in_new_clusters));
}

#[test]
fn a_patch_reaches_every_chunk_of_a_compressed_file() {
    let content = compact_chunks().1.concat();
    let image = compact_builder().0.build();
    // The last bytes of the file, which are in a chunk that is shorter than
    // the others, its first byte, and all of it.
    for (offset, len) in [(content.len() - 3, 3), (0, 1), (0, content.len())] {
        let patch: Vec<u8> = content[offset..][..len].iter().map(|byte| !byte).collect();
        let mut new = content.clone();
        new[offset..][..len].copy_from_slice(&patch);
        let mut target = open(image.clone());
        target.write_at(COMPACT, offset as u64, &patch).unwrap();
        assert_eq!(target.read(COMPACT).unwrap(), new);
        assert_eq!(open(image_of(target)).read(COMPACT).unwrap(), new);
    }

    // A chunk that Windows has stored as it is takes a patch where it lies.
    let mut target = open(image.clone());
    target.write_at(COMPACT, 0x2800, &NEW).unwrap();
    assert_eq!(target.read(COMPACT).unwrap()[0x2800..0x2804], NEW);
    assert_eq!(differences(&image, &image_of(target)).len(), NEW.len());

    // Bytes that the file has already are not written.
    let mut target = open(image.clone());
    target
        .write_at(COMPACT, 0x10, &content[0x10..0x30])
        .unwrap();
    assert_eq!(image_of(target), image);
}

#[test]
fn the_patches_of_a_compressed_file_move_it_once() {
    let (builder, record) = compact_builder();
    let image = builder.build();
    let (stored, mut chunks) = compact_chunks();
    let content = chunks.concat();
    let (_, old_clusters) = packed_stream_of(&image, record);

    // As the patch engine writes: in two packed chunks and in the one that
    // is stored as it is.
    let mut target = open(image.clone());
    target.start_patching(COMPACT).unwrap();
    for (index, chunk) in chunks.iter_mut().enumerate().take(3) {
        let offset = index * 0x1000 + 0x10;
        target.write_at(COMPACT, offset as u64, &NEW).unwrap();
        chunk[0x10..0x14].copy_from_slice(&NEW);
    }
    // Nothing is written before the last patch is known.
    assert_eq!(target.read(COMPACT).unwrap(), content);
    target.finish_patching(COMPACT).unwrap();
    assert_eq!(target.read(COMPACT).unwrap(), chunks.concat());
    let after = image_of(target);

    // The packed content went to free clusters, which it would not have
    // done on a second move: the clusters that it left are the first free
    // ones then.
    let (new_stream, new_clusters) = packed_stream_of(&after, record);
    let expected = [&chunks[0], &chunks[1], &chunks[2], &stored[3]].map(Vec::clone);
    assert_eq!(new_stream, stream(&expected));
    let was_used = used_clusters(&image);
    assert!(new_clusters.iter().all(|new| !was_used.contains(new)));
    let mut expected: Vec<u64> = was_used
        .into_iter()
        .filter(|cluster| !old_clusters.contains(cluster))
        .chain(new_clusters)
        .collect();
    expected.sort_unstable();
    assert_eq!(used_clusters(&after), expected);

    // Taking the patches back writes to the chunks where they lie.
    let mut target = open(after.clone());
    target.start_patching(COMPACT).unwrap();
    for chunk in 0..3 {
        let offset = chunk * 0x1000 + 0x10;
        let old = &content[offset..offset + NEW.len()];
        target.write_at(COMPACT, offset as u64, old).unwrap();
    }
    target.finish_patching(COMPACT).unwrap();
    assert_eq!(target.read(COMPACT).unwrap(), content);
    let restored = image_of(target);
    assert_eq!(differences(&after, &restored).len(), 3 * NEW.len());
    assert_eq!(used_clusters(&restored), used_clusters(&after));

    // When a write fails, the ones before it are not done.
    let mut target = open(image.clone());
    target.start_patching(COMPACT).unwrap();
    target.write_at(COMPACT, 0x10, &NEW).unwrap();
    target
        .write_at(COMPACT, content.len() as u64, &NEW)
        .unwrap_err();
    target.finish_patching(COMPACT).unwrap();
    assert_eq!(image_of(target), image);
}

#[test]
fn a_compressed_file_that_cannot_be_patched_is_refused() {
    // A volume without free clusters.
    let (mut builder, _) = compact_builder();
    builder.take_all_clusters();
    let image = builder.build();
    let mut target = open(image.clone());

    let reason = |error: wpi_patch::Error| match storage_error(&error) {
        Error::PackedWrite { reason, .. } => *reason,
        other => panic!("{other}"),
    };
    let error = target.write_at(COMPACT, 0x10, &NEW).unwrap_err();
    assert_eq!(
        reason(error),
        "the volume has no free room in one piece for it"
    );
    let error = target.write_at(TINY, 0, &NEW).unwrap_err();
    assert_eq!(reason(error), "its packed content is inside its record");

    // The file is told apart from the reparse points that lead elsewhere,
    // but not when it is packed in a way that is not read here.
    let error = target.read(LZX_FILE).unwrap_err();
    assert!(matches!(storage_error(&error), Error::ReparsePoint(_)));
    let error = target.write_at(LZX_FILE, 0, &NEW).unwrap_err();
    assert!(matches!(storage_error(&error), Error::ReparsePoint(_)));

    let error = target.read(BROKEN).unwrap_err();
    assert!(matches!(storage_error(&error), Error::NtfsCorrupt { .. }));
    let error = target.write_at(BROKEN, 0, &NEW).unwrap_err();
    assert!(matches!(storage_error(&error), Error::NtfsCorrupt { .. }));

    assert_eq!(image_of(target), image);

    // Packed content that is marked as sparse is read, but does not move.
    let (builder, record) = compact_builder();
    let image = builder.build();
    let mut target = open(image.clone());
    assert_eq!(target.read(THIN).unwrap(), compact_chunks().1.concat());
    let error = target.write_at(THIN, 0x10, &NEW).unwrap_err();
    assert_eq!(reason(error), "its packed content is stored sparse");
    assert_eq!(image_of(target), image);

    // A map that does not show the clusters of the file as in use is not
    // trusted with new ones.
    let (_, clusters) = packed_stream_of(&image, record);
    let mut damaged = image.clone();
    damaged[MAP_CLUSTER as usize * CLUSTER + clusters[1] as usize / 8] &= !(1 << (clusters[1] % 8));
    let mut target = open(damaged.clone());
    let error = target.write_at(COMPACT, 0x10, &NEW).unwrap_err();
    assert!(matches!(storage_error(&error), Error::NtfsCorrupt { .. }));
    assert_eq!(image_of(target), damaged);

    // On a volume that Windows wants to check, the packed content does not
    // move, also when the caller takes the risk. A chunk that is stored as
    // it is can be written then.
    let (mut builder, _) = compact_builder();
    builder.set_volume_flags(1);
    let image = builder.build();
    let mut target = open(image.clone()).allow_unclean_volume(true);
    let error = target.write_at(COMPACT, 0x10, &NEW).unwrap_err();
    assert!(matches!(storage_error(&error), Error::UncleanVolume(_)));
    target.write_at(COMPACT, 0x2800, &NEW).unwrap();
    assert_eq!(differences(&image, &image_of(target)).len(), NEW.len());
}
