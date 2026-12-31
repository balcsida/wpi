//! Compares the crate with what the original does, on the records of
//! `tools/oracle/usb/wpi-storage.ps1`.
//!
//! The test is skipped when `WPI_ORACLE_DIR` is not set. It needs the FFU
//! images that the records name, and several GB below the target folder for
//! the MainOS partitions that it takes out of them. They are removed again,
//! unless `WPI_STORAGE_KEEP_DIR` names a folder: then the patched volumes
//! are left there with a manifest, for the `-Verify` mode of the script,
//! which reads them with DiscUtils.

use std::fs::{self, File};
use std::io::{BufWriter, Cursor, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use wpi_bytes::hex;
use wpi_gpt::Gpt;
use wpi_patch::{FatTarget, PatchEngine, PatchTarget};
use wpi_storage::{
    Access, EfiespInfo, Error, FileDisk, FileLayout, JournalState, MassStorage, NtfsTarget,
    PartitionStream, Progress, StreamDisk, VolumeKind, is_phone_layout, phone_markers,
};
use wpi_test_oracle::{Oracle, flag, list, local_path, number, sha256, text};

const SECTOR: usize = 0x200;

/// File attributes as the listing has them.
const ATTRIBUTE_REPARSE_POINT: u64 = 0x400;
const ATTRIBUTE_COMPRESSED: u64 = 0x800;
const ATTRIBUTE_ENCRYPTED: u64 = 0x4000;

type MemDisk = StreamDisk<Cursor<Vec<u8>>>;
type FileTarget = NtfsTarget<PartitionStream<FileDisk>>;

/// The bytes of a field that holds them as hex or as the name of a blob.
/// A step that has made no file has nothing there.
fn payload(oracle: &Oracle, value: &Value) -> Vec<u8> {
    if value.is_null() {
        return Vec::new();
    }
    match value["hex"].as_str() {
        Some(text) => hex::decode(text).unwrap(),
        None => oracle.blob(text(value, "blob").expect("neither hex nor blob")),
    }
}

fn storage_error(error: &wpi_patch::Error) -> &Error {
    Error::from_patch_error(error).unwrap_or_else(|| panic!("not an error of the storage: {error}"))
}

// ---------------------------------------------------------------------------
// Disk operations
// ---------------------------------------------------------------------------

/// The bytes that a step writes, by the rule of the record.
fn fill(len: usize, seed: usize) -> Vec<u8> {
    (0..len)
        .map(|index| (index * 13 + seed * 7 + (index >> 8)) as u8)
        .collect()
}

/// The disk of the record, by its rule.
fn disk_image(sectors: usize, table: &[u8]) -> Vec<u8> {
    let mut disk = vec![0u8; sectors * SECTOR];
    for sector in 1..sectors {
        let bytes = &mut disk[sector * SECTOR..][..SECTOR];
        bytes.fill((sector % 251) as u8);
        bytes[..4].copy_from_slice(&(sector as u32).to_le_bytes());
    }
    disk[SECTOR..SECTOR + table.len()].copy_from_slice(table);
    disk
}

fn storage_of(image: &[u8]) -> MassStorage<MemDisk> {
    MassStorage::new(StreamDisk::new(Cursor::new(image.to_vec())))
}

fn image_of(storage: MassStorage<MemDisk>) -> Vec<u8> {
    storage.into_inner().into_inner().into_inner()
}

/// Replays the steps of the record on the same disk. Returns their number.
fn disk_ops(oracle: &Oracle, record: &Value) -> usize {
    let disk = &record["disk"];
    let sectors = number(disk, "sectors") as usize;
    let table = oracle.blob(text(disk, "gpt_blob").unwrap());
    let pristine = disk_image(sectors, &table[..33 * SECTOR]);
    assert_eq!(sha256(&pristine), text(disk, "sha256").unwrap(), "the disk");

    // The partition table, as both read it from the disk.
    let gpt = storage_of(&pristine).read_gpt().unwrap();
    let partitions = list(record, "partitions");
    assert_eq!(gpt.partitions.len(), partitions.len());
    for (ours, theirs) in gpt.partitions.iter().zip(partitions) {
        assert_eq!(ours.name, text(theirs, "name").unwrap());
        assert_eq!(ours.first_sector(), number(theirs, "first_sector"));
        assert_eq!(ours.last_sector(), number(theirs, "last_sector"));
    }
    // The table of a real phone passes the check that guards writing.
    assert!(is_phone_layout(&gpt), "{:?}", phone_markers(&gpt));

    // The sectors of a partition by the exact name, as the C# finds it, and
    // without regard to case, as the port does.
    let range_of = |name: &str, exact: bool| {
        partitions
            .iter()
            .find(|partition| {
                let found = text(partition, "name").unwrap();
                found == name || (!exact && found.eq_ignore_ascii_case(name))
            })
            .map(|partition| {
                let first = number(partition, "first_sector") as usize;
                let last = number(partition, "last_sector") as usize;
                first..last + 1
            })
    };
    let bytes_of = |range: &Range<usize>| -> &[u8] {
        let end = range.end.min(sectors);
        &pristine[range.start.min(end) * SECTOR..end * SECTOR]
    };

    let steps = list(record, "steps");
    for (index, step) in steps.iter().enumerate() {
        let op = text(step, "op").unwrap();
        let context = format!("step {index} {op}");
        let ok = flag(step, "ok");
        let mut storage = storage_of(&pristine);
        let changed = flag(step, "image_changed");
        // The C# works on a file here, which a write behind its end would
        // extend. No step does that.
        assert_eq!(
            number(step, "image_len") as usize,
            pristine.len(),
            "{context}"
        );

        match op {
            "read_sectors" => {
                let start = number(step, "start") as usize;
                let count = number(step, "count") as usize;
                let range = start..start + count;
                let theirs = payload(oracle, &step["data"]);
                let ours = storage.read_sectors(start as u64, count as u64);
                assert!(ok && !changed, "{context}");
                if range.end <= sectors {
                    assert_eq!(ours.unwrap(), theirs, "{context}");
                } else {
                    // The C# does not look at how much was read: what lies
                    // behind the end of the disk comes back as zeros.
                    let on_disk = bytes_of(&range);
                    assert_eq!(theirs.len(), count * SECTOR, "{context}");
                    assert_eq!(&theirs[..on_disk.len()], on_disk, "{context}");
                    assert!(theirs[on_disk.len()..].iter().all(|byte| *byte == 0));
                    assert!(
                        matches!(
                            ours,
                            Err(Error::OutOfRange { .. } | Error::EndOfDisk { .. })
                        ),
                        "{context}: {ours:?}"
                    );
                }
            }
            "dump_sectors" | "backup_partition" => {
                let mut output = Vec::new();
                let mut reports: Vec<Progress> = Vec::new();
                let mut progress = |report: Progress| reports.push(report);
                let theirs = payload(oracle, &step["output"]);
                assert!(!changed, "{context}");

                let (ours, range) = if op == "dump_sectors" {
                    let start = number(step, "start");
                    let count = number(step, "count");
                    assert!(ok, "{context}");
                    let ours = storage.dump_sectors(start, count, &mut output, &mut progress);
                    (ours, Some(start as usize..(start + count) as usize))
                } else {
                    let name = text(step, "name").unwrap();
                    // The C# finds a partition by its exact name only.
                    assert_eq!(ok, range_of(name, true).is_some(), "{context}");
                    let ours = storage.backup_partition(name, &mut output, &mut progress);
                    (ours, range_of(name, false))
                };
                let Some(range) = range else {
                    assert!(
                        matches!(ours, Err(Error::PartitionNotFound(_))),
                        "{context}"
                    );
                    continue;
                };
                if range.end <= sectors {
                    ours.unwrap();
                    assert_eq!(output, bytes_of(&range), "{context}");
                    if ok {
                        assert_eq!(output, theirs, "{context}");
                    }
                    // The sectors are counted in pieces of 0x80.
                    let total = range.len() as u64;
                    let expected: Vec<Progress> = (1..=total.div_ceil(0x80))
                        .map(|piece| Progress {
                            sectors_done: (piece * 0x80).min(total),
                            sectors_total: total,
                        })
                        .collect();
                    assert_eq!(reports, expected, "{context}");
                } else {
                    // The C# writes the sectors that are there and does not
                    // say that the rest is missing.
                    assert_eq!(theirs, bytes_of(&range), "{context}");
                    assert!(
                        matches!(
                            ours,
                            Err(Error::OutOfRange { .. } | Error::EndOfDisk { .. })
                        ),
                        "{context}: {ours:?}"
                    );
                    assert!(output.is_empty(), "{context}");
                }
            }
            "write_sectors" | "write_sectors_from_file" | "restore_partition" => {
                let len = number(step, "len") as usize;
                let data = fill(len, number(step, "seed") as usize);
                let mut source = Cursor::new(data.clone());
                let mut reports: Vec<Progress> = Vec::new();
                let mut progress = |report: Progress| reports.push(report);

                let (ours, start, room) = match op {
                    "write_sectors" => {
                        let start = number(step, "start");
                        (
                            storage.write_sectors(start, &data),
                            Some(start as usize),
                            usize::MAX,
                        )
                    }
                    "write_sectors_from_file" => {
                        let start = number(step, "start");
                        let ours = storage.write_sectors_from(
                            start,
                            &mut source,
                            len as u64,
                            &mut progress,
                        );
                        (ours, Some(start as usize), usize::MAX)
                    }
                    _ => {
                        let name = text(step, "name").unwrap();
                        let ours =
                            storage.restore_partition(name, &mut source, len as u64, &mut progress);
                        let range = range_of(name, false);
                        let room = range.as_ref().map_or(0, |range| range.len() * SECTOR);
                        // A name in another case is the one difference in
                        // what is found.
                        if range_of(name, true).is_none() {
                            assert!(!ok && !changed, "{context}");
                        }
                        (ours, range.map(|range| range.start), room)
                    }
                };
                let after = image_of(storage);
                let Some(start) = start else {
                    assert!(
                        matches!(ours, Err(Error::PartitionNotFound(_))),
                        "{context}"
                    );
                    assert_eq!(after, pristine, "{context}");
                    continue;
                };
                let exact_name = op != "restore_partition"
                    || range_of(text(step, "name").unwrap(), true).is_some();

                if len > room {
                    // Both refuse before anything is written.
                    assert!(!ok && !changed, "{context}");
                    assert!(
                        matches!(ours, Err(Error::ImageTooLarge { .. })),
                        "{context}"
                    );
                    assert_eq!(after, pristine, "{context}");
                } else if !len.is_multiple_of(SECTOR) {
                    assert!(
                        matches!(ours, Err(Error::NotWholeSectors { .. })),
                        "{context}: {ours:?}"
                    );
                    assert_eq!(after, pristine, "{context}");
                    if exact_name {
                        // What the C# makes of data that is not whole
                        // sectors: one buffer fails as a whole, a file of
                        // less than a sector is skipped without a word, and
                        // a longer file is written until its last piece
                        // fails.
                        let expected = match op {
                            "write_sectors" => (false, false),
                            _ if len < SECTOR => (true, false),
                            _ => (false, true),
                        };
                        assert_eq!((ok, changed), expected, "{context}");
                    }
                } else {
                    ours.unwrap();
                    let mut expected = pristine.clone();
                    expected[start * SECTOR..start * SECTOR + len].copy_from_slice(&data);
                    assert_eq!(after, expected, "{context}");
                    if exact_name {
                        assert!(ok, "{context}");
                        assert_eq!(
                            sha256(&after),
                            text(step, "image_sha256").unwrap(),
                            "{context}"
                        );
                    }
                    if op != "write_sectors" {
                        let total = (len / SECTOR) as u64;
                        assert_eq!(
                            reports.last().map(|report| report.sectors_done),
                            Some(total),
                            "{context}"
                        );
                    }
                }
            }
            other => panic!("unknown step {other}"),
        }
    }
    steps.len()
}

// ---------------------------------------------------------------------------
// The files of MainOS
// ---------------------------------------------------------------------------

/// Counts and hashes what is written to a file.
struct HashingWriter<W> {
    inner: W,
    hash: Sha256,
    len: u64,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        let written = self.inner.write(buffer)?;
        self.hash.update(&buffer[..written]);
        self.len += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

fn open_volume(path: &Path, access: Access) -> FileTarget {
    let disk = FileDisk::open_image(path, access).unwrap();
    NtfsTarget::new(PartitionStream::whole(disk).unwrap()).unwrap()
}

/// The byte ranges in which two files of the same size differ.
fn differing_ranges(first: &Path, second: &Path) -> Vec<Range<u64>> {
    const CHUNK: usize = 4 << 20;
    let mut first = File::open(first).unwrap();
    let mut second = File::open(second).unwrap();
    assert_eq!(
        first.metadata().unwrap().len(),
        second.metadata().unwrap().len()
    );
    let mut ranges: Vec<Range<u64>> = Vec::new();
    let mut ours = vec![0u8; CHUNK];
    let mut theirs = vec![0u8; CHUNK];
    let mut offset = 0u64;
    loop {
        let len = read_full(&mut first, &mut ours);
        assert_eq!(read_full(&mut second, &mut theirs), len);
        if len == 0 {
            return ranges;
        }
        if ours[..len] != theirs[..len] {
            for index in (0..len).filter(|index| ours[*index] != theirs[*index]) {
                let position = offset + index as u64;
                match ranges.last_mut() {
                    Some(last) if last.end == position => last.end += 1,
                    _ => ranges.push(position..position + 1),
                }
            }
        }
        offset += len as u64;
    }
}

fn read_full(file: &mut File, buffer: &mut [u8]) -> usize {
    let mut len = 0;
    while len < buffer.len() {
        match file.read(&mut buffer[len..]).unwrap() {
            0 => break,
            count => len += count,
        }
    }
    len
}

/// The runs of a file as first cluster and number of clusters, with runs
/// that follow each other on the volume joined.
fn joined_runs(runs: impl Iterator<Item = (u64, u64)>) -> Vec<(u64, u64)> {
    let mut joined: Vec<(u64, u64)> = Vec::new();
    for (first, count) in runs {
        match joined.last_mut() {
            Some(last) if last.0 + last.1 == first => last.1 += count,
            _ => joined.push((first, count)),
        }
    }
    joined
}

/// What the test has compared on the volumes.
#[derive(Debug, Default)]
struct VolumeCounts {
    volumes: usize,
    entries: usize,
    samples: usize,
    fragmented_samples: usize,
    resident_samples: usize,
    patch_runs: usize,
    patched_files: usize,
}

/// The volumes that are kept for DiscUtils to read.
struct Keep {
    dir: Option<PathBuf>,
    images: Vec<Value>,
}

impl Keep {
    fn from_env() -> Self {
        let dir = std::env::var_os("WPI_STORAGE_KEEP_DIR").map(PathBuf::from);
        if let Some(dir) = &dir {
            fs::create_dir_all(dir).unwrap();
        }
        Keep {
            dir,
            images: Vec::new(),
        }
    }

    fn finish(self) {
        if let Some(dir) = self.dir {
            let manifest = json!({ "images": self.images });
            let text = serde_json::to_string_pretty(&manifest).unwrap();
            fs::write(dir.join("manifest.json"), text).unwrap();
        }
    }
}

/// One definition as the record has it: what the C# returned, and the
/// hashes of its files before and after.
struct PatchStep<'a> {
    engine: &'a PatchEngine,
    step: &'a Value,
}

impl PatchStep<'_> {
    fn name(&self) -> &str {
        text(self.step, "name").unwrap()
    }

    /// Whether the C# has found a version of the definition and applied it.
    fn applied(&self) -> bool {
        flag(self.step, "ok") && flag(self.step, "patched")
    }

    fn files(&self) -> &[Value] {
        list(self.step, "files")
    }

    /// The paths of the files that the C# has changed.
    fn changed(&self) -> Vec<&str> {
        self.files()
            .iter()
            .filter(|file| text(file, "before") != text(file, "after"))
            .map(|file| text(file, "path").unwrap())
            .collect()
    }

    /// Checks the files of the definition against one of the hashes of the
    /// record.
    fn check_files(&self, target: &mut FileTarget, state: &str) {
        for file in self.files() {
            let path = text(file, "path").unwrap();
            let content = target.read(path).unwrap();
            assert_eq!(
                sha256(&content),
                text(file, state).unwrap(),
                "{} {state}: {path}",
                self.name()
            );
        }
    }

    /// Applies the definition and compares the result with the C#.
    fn patch(&self, target: &mut FileTarget, second_run: bool) {
        let name = self.name();
        let (ok, patched) = if second_run {
            (
                flag(self.step, "second_ok"),
                flag(self.step, "second_patched"),
            )
        } else {
            (flag(self.step, "ok"), flag(self.step, "patched"))
        };
        let result = self.engine.patch(target, name);
        match (&result, ok, patched) {
            (Ok(Some(_)), true, true) | (Ok(None), true, false) => {}
            // The C# fails on a file that is not there.
            (Err(wpi_patch::Error::FileNotFound(_)), false, _) => {}
            _ => panic!(
                "{name}: the port gives {result:?}, the C# ok={ok} patched={patched} {}",
                self.step["error"]
            ),
        }
        let state = if second_run {
            "after_second_run"
        } else {
            "after"
        };
        self.check_files(target, state);
    }
}

/// Checks that two images differ only inside the given files.
fn check_confined(
    pristine: &Path,
    work: &Path,
    target: &mut FileTarget,
    changed: &[&str],
) -> Vec<Range<u64>> {
    let mut allowed: Vec<Range<u64>> = Vec::new();
    for path in changed {
        allowed.extend(target.layout(path).unwrap().volume_ranges());
    }
    let differences = differing_ranges(pristine, work);
    for difference in &differences {
        assert!(
            allowed
                .iter()
                .any(|range| range.start <= difference.start && difference.end <= range.end),
            "bytes {difference:#x?} of the volume have changed and belong to no patched file"
        );
    }
    assert_eq!(differences.is_empty(), changed.is_empty());
    differences
}

fn ntfs_volume(oracle: &Oracle, record: &Value, scratch: &Path, keep: &mut Keep) -> VolumeCounts {
    let mut counts = VolumeCounts {
        volumes: 1,
        ..VolumeCounts::default()
    };
    let ffu_path = local_path(text(record, "path").unwrap());
    let name = ffu_path.file_stem().unwrap().to_string_lossy().into_owned();
    let pristine = scratch.join(format!("{name}.MainOS.img"));
    let work = scratch.join(format!("{name}.MainOS.patched.img"));

    // The partition, taken out of the image by the port of the FFU reader.
    let mut ffu = wpi_ffu::Ffu::open(&ffu_path).unwrap();
    let mut out = HashingWriter {
        inner: BufWriter::new(File::create(&pristine).unwrap()),
        hash: Sha256::new(),
        len: 0,
    };
    ffu.write_partition("MainOS", &mut out, None).unwrap();
    out.flush().unwrap();
    let HashingWriter { inner, hash, len } = out;
    drop(inner);
    assert_eq!(len, number(record, "len"), "{name}");
    assert_eq!(
        hex::encode_upper(&hash.finalize(), "").to_lowercase(),
        text(record, "sha256").unwrap(),
        "{name}"
    );

    let mut target = open_volume(&pristine, Access::Read);
    let cluster_size = u64::from(target.cluster_size());
    assert_eq!(cluster_size, number(record, "cluster_size"), "{name}");
    let state = target.state();
    println!("{name}: {len} bytes, clusters of {cluster_size}, {state:?}");
    // The volume of an image was never mounted on a phone that went down.
    assert!(
        matches!(
            state.journal,
            JournalState::Idle | JournalState::Clean | JournalState::Empty
        ),
        "{name}: {state:?}"
    );
    assert!(state.is_clean(), "{name}");

    // Every file and folder that DiscUtils lists is found, with its size.
    let listing = String::from_utf8(oracle.blob(text(record, "listing").unwrap())).unwrap();
    let mut unreadable = 0;
    for line in listing.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let (kind, len, attributes, path) = (fields[0], fields[1], fields[2], fields[3]);
        let len: u64 = len.parse().unwrap();
        let attributes: u64 = attributes.parse().unwrap();
        match kind {
            // A file that Windows stores compressed has a layout. Every
            // other reparse point is refused.
            "F" if attributes & ATTRIBUTE_REPARSE_POINT != 0 => match target.layout(path) {
                Ok(layout) => assert_eq!(layout.size, len, "{name}: {path}"),
                Err(error) => assert!(
                    matches!(storage_error(&error), Error::ReparsePoint(_)),
                    "{path}"
                ),
            },
            "F" => {
                let layout = target
                    .layout(path)
                    .unwrap_or_else(|error| panic!("{name}: {path}: {error}"));
                assert_eq!(layout.size, len, "{name}: {path}");
            }
            "D" => assert!(!target.exists(path).unwrap(), "{name}: {path}"),
            "E" => unreadable += 1,
            other => panic!("unknown kind of entry {other}"),
        }
        counts.entries += 1;
    }
    assert_eq!(unreadable, number(record, "unreadable_count"), "{name}");
    assert_eq!(
        counts.entries as u64,
        number(record, "file_count") + number(record, "folder_count") + unreadable,
        "{name}"
    );
    // The files of the file system itself are not for patching.
    let error = target.layout("$MFT").unwrap_err();
    assert!(
        matches!(storage_error(&error), Error::NotAFile(_)),
        "{name}"
    );

    // The sample: content, place on the volume and the way it is stored.
    for sample in list(record, "samples") {
        let path = text(sample, "path").unwrap();
        let context = format!("{name}: {path}");
        let attributes = number(sample, "attributes");
        let layout: FileLayout = target.layout(path).unwrap();
        assert_eq!(layout.size, number(sample, "len"), "{context}");
        assert_eq!(layout.record_number, number(sample, "record"), "{context}");
        // DiscUtils does not count the short names of a file.
        assert!(
            u64::from(layout.link_count) >= number(sample, "links"),
            "{context}"
        );
        match sample["resident"].as_i64().unwrap() {
            1 => assert!(layout.is_resident(), "{context}"),
            0 => assert!(!layout.is_resident(), "{context}"),
            _ => {}
        }
        let theirs: Vec<u64> = list(sample, "clusters")
            .iter()
            .map(|value| value.as_u64().unwrap())
            .collect();
        let theirs = joined_runs(theirs.chunks(2).map(|pair| (pair[0], pair[1])));
        let ours = joined_runs(layout.extents().iter().filter_map(|extent| {
            let offset = extent.volume_offset?;
            assert_eq!(offset % cluster_size, 0, "{context}");
            Some((offset / cluster_size, extent.len / cluster_size))
        }));
        assert_eq!(ours, theirs, "{context}");

        let content = target.read(path);
        if attributes & ATTRIBUTE_COMPRESSED != 0 && !layout.is_resident() {
            let error = content.unwrap_err();
            assert!(
                matches!(storage_error(&error), Error::Compressed(_)),
                "{context}"
            );
        } else if attributes & ATTRIBUTE_ENCRYPTED != 0 {
            let error = content.unwrap_err();
            assert!(
                matches!(storage_error(&error), Error::Encrypted(_)),
                "{context}"
            );
        } else {
            let content = content.unwrap_or_else(|error| panic!("{context}: {error}"));
            assert_eq!(
                sha256(&content),
                text(sample, "sha256").unwrap(),
                "{context}"
            );
        }
        counts.samples += 1;
        counts.fragmented_samples += usize::from(theirs.len() > 1);
        counts.resident_samples += usize::from(layout.is_resident() && layout.size > 0);
    }
    drop(target);

    // The definitions of the original, and the one that the script has made
    // for files of this volume.
    let definitions = String::from_utf8(oracle.blob(text(record, "definitions").unwrap())).unwrap();
    let shipped_engine = PatchEngine::from_xml(&definitions).unwrap();
    let synthetic_engine = PatchEngine::from_xml(text(record, "synthetic_xml").unwrap()).unwrap();
    let mut steps: Vec<PatchStep> = list(record, "shipped")
        .iter()
        .map(|step| PatchStep {
            engine: &shipped_engine,
            step,
        })
        .collect();
    steps.push(PatchStep {
        engine: &synthetic_engine,
        step: &record["synthetic"],
    });

    fs::copy(&pristine, &work).unwrap();
    let mut target = open_volume(&work, Access::ReadWrite);
    let mut changed: Vec<&str> = Vec::new();
    for step in &steps {
        step.check_files(&mut target, "before");
        step.patch(&mut target, false);
        changed.extend(step.changed());
        counts.patch_runs += 1;
        counts.patched_files += step.changed().len();
        println!(
            "  {}: {}, {} of {} files changed",
            step.name(),
            if step.applied() {
                "applied"
            } else {
                "no version matches"
            },
            step.changed().len(),
            step.files().len()
        );
    }
    // Only the clusters and records of the patched files differ.
    let differences = check_confined(&pristine, &work, &mut target, &changed);

    // A second run finds everything patched and changes nothing.
    for step in &steps {
        step.patch(&mut target, true);
        counts.patch_runs += 1;
    }
    assert_eq!(differing_ranges(&pristine, &work), differences, "{name}");

    // Restoring brings back every byte. The C# cannot do this on an image:
    // its Restore opens the files by a path of this PC.
    for step in steps.iter().rev() {
        let restored = step.engine.restore(&mut target, step.name()).unwrap();
        assert_eq!(restored.is_some(), step.applied(), "{}", step.name());
        step.check_files(&mut target, "before");
    }
    assert_eq!(differing_ranges(&pristine, &work), [], "{name}");
    // And once more, on files that are not patched.
    for step in &steps {
        let restored = step.engine.restore(&mut target, step.name()).unwrap();
        assert_eq!(restored.is_some(), step.applied(), "{}", step.name());
    }
    assert_eq!(differing_ranges(&pristine, &work), [], "{name}");

    // A volume that is opened for reading cannot be patched.
    let mut read_only = open_volume(&pristine, Access::Read);
    for step in &steps {
        if step.changed().is_empty() {
            continue;
        }
        let error = step.engine.patch(&mut read_only, step.name()).unwrap_err();
        let wpi_patch::Error::Io { source, .. } = &error else {
            panic!("{error}");
        };
        assert_eq!(
            source.kind(),
            std::io::ErrorKind::PermissionDenied,
            "{error}"
        );
    }
    drop(read_only);

    match &keep.dir {
        Some(dir) => {
            // Patched again, for DiscUtils to read.
            let mut files = Vec::new();
            for step in &steps {
                step.patch(&mut target, false);
                for file in step.files() {
                    if text(file, "before") != text(file, "after") {
                        let path = text(file, "path").unwrap();
                        files.push(json!({
                            "path": path,
                            "sha256": text(file, "after").unwrap(),
                            "len": target.layout(path).unwrap().size,
                        }));
                    }
                }
            }
            drop(target);
            let kept = dir.join(format!("{name}.MainOS.patched.img"));
            fs::rename(&work, &kept)
                .or_else(|_| fs::copy(&work, &kept).and_then(|_| fs::remove_file(&work)))
                .unwrap();
            keep.images.push(json!({ "image": kept, "files": files }));
        }
        None => {
            drop(target);
            fs::remove_file(&work).unwrap();
        }
    }
    fs::remove_file(&pristine).unwrap();
    counts
}

// ---------------------------------------------------------------------------
// Records of the other suites that this crate also has to agree with
// ---------------------------------------------------------------------------

/// The partition tables of real phones are told apart from other tables.
/// Returns the numbers of tables that are a phone and that are not.
fn phone_layouts(oracle: &Oracle) -> (usize, usize) {
    let mut phones = 0;
    let mut others = 0;
    for kind in ["ffu", "disk"] {
        for record in oracle.records(kind) {
            let Some(blob) = text(&record["gpt"], "buffer_blob") else {
                continue;
            };
            let gpt = Gpt::parse(oracle.blob(blob)).unwrap();
            let path = text(record, "path").unwrap();
            // A full flash image has the partitions of a phone. The images
            // of the emergency flash only have the boot loaders: a disk
            // with such a table is not a phone in Mass Storage mode.
            assert_eq!(
                is_phone_layout(&gpt),
                kind == "ffu",
                "{path}: {:?}",
                phone_markers(&gpt)
            );
            if kind == "ffu" {
                phones += 1;
            } else {
                others += 1;
            }
        }
    }
    (phones, others)
}

/// The EFIESP partitions that `oracle.ps1` has recorded, read as FAT through
/// a partition stream of a disk. Returns the number of files that were read.
fn fat_partitions(oracle: &Oracle) -> usize {
    let mut files = 0;
    for record in oracle.records("fat") {
        let partition = oracle.blob(text(record, "blob").unwrap());
        let first_sector = 0x800;
        let mut image = vec![0x5Au8; first_sector * SECTOR];
        image.extend_from_slice(&partition);
        image.extend_from_slice(&[0x5A; 0x1000]);
        let sector_count = (partition.len() / SECTOR) as u64;

        assert_eq!(VolumeKind::of(&partition[..SECTOR]), VolumeKind::Fat);
        let info = EfiespInfo::from_partition(&partition).unwrap();
        assert_eq!(info.partition_sectors, sector_count);

        let disk: MemDisk = StreamDisk::new(Cursor::new(image));
        let stream = PartitionStream::new(disk, first_sector as u64, sector_count).unwrap();
        let mut target = FatTarget::new(stream).unwrap();
        let recorded = record["files"].as_object().unwrap();
        for (path, hash) in recorded {
            let content = target.read(path).unwrap();
            assert_eq!(sha256(&content), hash.as_str().unwrap(), "{path}");
            files += 1;
        }
        target.unmount().unwrap();
    }
    files
}

#[test]
fn the_port_agrees_with_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wpi-storage-oracle");
    fs::create_dir_all(&scratch).unwrap();
    let mut keep = Keep::from_env();

    let records = oracle.suite("usb/wpi-storage");
    let mut disk_steps = 0;
    let mut counts = VolumeCounts::default();
    for record in &records {
        match text(record, "kind") {
            Some("disk-ops") => disk_steps += disk_ops(&oracle, record),
            Some("ntfs") => {
                let volume = ntfs_volume(&oracle, record, &scratch, &mut keep);
                counts.volumes += volume.volumes;
                counts.entries += volume.entries;
                counts.samples += volume.samples;
                counts.fragmented_samples += volume.fragmented_samples;
                counts.resident_samples += volume.resident_samples;
                counts.patch_runs += volume.patch_runs;
                counts.patched_files += volume.patched_files;
            }
            other => panic!("unknown record kind {other:?}"),
        }
    }
    keep.finish();
    // The folder is left when something else is in it.
    let _ = fs::remove_dir(&scratch);

    let (phones, others) = phone_layouts(&oracle);
    let fat_files = fat_partitions(&oracle);

    assert!(disk_steps > 0, "no record of the disk operations");
    assert!(counts.volumes > 0, "no record of a MainOS volume");
    assert!(counts.fragmented_samples > 0 && counts.resident_samples > 0);
    assert!(counts.patched_files > 0);
    println!(
        "oracle: {} records; {disk_steps} disk steps; {} MainOS volumes with {} files and folders \
         found, {} sample files read ({} fragmented, {} in their file record), {} patch runs with \
         {} patched files; {phones} partition tables of phones accepted and {others} others \
         refused; {fat_files} files of EFIESP volumes read through a partition stream",
        records.len(),
        counts.volumes,
        counts.entries,
        counts.samples,
        counts.fragmented_samples,
        counts.resident_samples,
        counts.patch_runs,
        counts.patched_files,
    );
}
