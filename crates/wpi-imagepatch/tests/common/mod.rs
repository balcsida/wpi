//! What the tests of this crate share: the records, and readers for FAT
//! images and BCD stores that do not use the code under test.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Cursor, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use wpi_bytes::hex;
use wpi_reghive::Hive;
use wpi_test_oracle::{Oracle, text};

pub const SECTOR: usize = 512;

/// The record kinds of `tools/oracle/usb/wpi-imagepatch.ps1`.
pub const KINDS: [&str; 6] = [
    "sector-count",
    "patch-efiesp",
    "image",
    "mounted",
    "disk",
    "small-mainos",
];

/// The records of one kind. Panics on a record of a kind that no test
/// knows, so that a new kind is not skipped without notice.
pub fn records(oracle: &Oracle, kind: &str) -> Vec<Value> {
    assert!(
        KINDS.contains(&kind),
        "no test reads records of kind {kind}"
    );
    let all = oracle.suite("usb/wpi-imagepatch");
    for record in &all {
        let found = text(record, "kind").unwrap_or("");
        assert!(KINDS.contains(&found), "unknown record kind {found:?}");
    }
    all.into_iter()
        .filter(|record| record["kind"] == kind)
        .collect()
}

/// The bytes of a field that holds them as hex or as the name of a blob.
pub fn payload(oracle: &Oracle, value: &Value) -> Vec<u8> {
    if value.is_null() {
        return Vec::new();
    }
    match value["hex"].as_str() {
        Some(text) => hex::decode(text).unwrap(),
        None => oracle.blob(text(value, "blob").expect("neither hex nor blob")),
    }
}

/// The bytes of a new EFIESP, by the rule of the records.
pub fn fill(len: usize, seed: usize) -> Vec<u8> {
    (0..len)
        .map(|index| (index * 13 + seed * 7 + (index >> 8)) as u8)
        .collect()
}

// ---------------------------------------------------------------------------
// FAT
// ---------------------------------------------------------------------------

/// Every file of a FAT image by its short path in upper case, with the
/// SHA-256 of its content, as the records list them.
pub fn fat_files(image: &[u8]) -> BTreeMap<String, String> {
    fn walk<T: fatfs::ReadWriteSeek>(
        dir: fatfs::Dir<'_, T>,
        prefix: &str,
        found: &mut BTreeMap<String, String>,
    ) {
        for entry in dir.iter() {
            let entry = entry.unwrap();
            let name = entry.short_file_name();
            if name == "." || name == ".." {
                continue;
            }
            let path = format!("{prefix}{name}");
            if entry.is_dir() {
                walk(entry.to_dir(), &format!("{path}\\"), found);
            } else {
                let mut content = Vec::new();
                entry.to_file().read_to_end(&mut content).unwrap();
                found.insert(path.to_uppercase(), wpi_test_oracle::sha256(&content));
            }
        }
    }
    // The file system is only read, but the FAT code wants storage that can be written.
    let mut copy = image.to_vec();
    let fs = fatfs::FileSystem::new(Cursor::new(&mut copy), fatfs::FsOptions::new()).unwrap();
    let mut found = BTreeMap::new();
    walk(fs.root_dir(), "", &mut found);
    found
}

/// The files map of a record, with its keys in upper case.
pub fn recorded_files(value: &Value) -> BTreeMap<String, String> {
    value
        .as_object()
        .unwrap_or_else(|| panic!("not a files map: {value}"))
        .iter()
        .map(|(path, hash)| (path.to_uppercase(), hash.as_str().unwrap().to_owned()))
        .collect()
}

/// Reads a file of a FAT image by its long path.
pub fn fat_file(image: &[u8], path: &str) -> Vec<u8> {
    let mut copy = image.to_vec();
    let fs = fatfs::FileSystem::new(Cursor::new(&mut copy), fatfs::FsOptions::new()).unwrap();
    let mut content = Vec::new();
    fs.root_dir()
        .open_file(&path.replace('\\', "/"))
        .unwrap()
        .read_to_end(&mut content)
        .unwrap();
    content
}

/// Where the sectors of a FAT16 image belong, read by hand from the boot
/// sector, the FAT and the folders.
pub struct FatLayout {
    /// The boot sector, the reserved sectors, the FATs and the root folder.
    pub system_end: usize,
    /// The sectors of the clusters of the folders below the root.
    pub folder_sectors: BTreeSet<usize>,
    /// The sectors of each file, by short path in upper case.
    pub file_sectors: BTreeMap<String, BTreeSet<usize>>,
    /// The sectors of clusters that the FAT marks free.
    pub free_sectors: BTreeSet<usize>,
}

impl FatLayout {
    pub fn read(image: &[u8]) -> Self {
        let u16_at =
            |offset: usize| usize::from(u16::from_le_bytes([image[offset], image[offset + 1]]));
        assert_eq!(u16_at(0x0B), SECTOR);
        let per_cluster = usize::from(image[0x0D]);
        let reserved = u16_at(0x0E);
        let fats = usize::from(image[0x10]);
        let root_entries = u16_at(0x11);
        let fat_sectors = u16_at(0x16);
        assert!(fat_sectors > 0, "not FAT12 or FAT16");
        let total = match u16_at(0x13) {
            0 => u32::from_le_bytes(image[0x20..0x24].try_into().unwrap()) as usize,
            total => total,
        };
        let root_start = reserved + fats * fat_sectors;
        let data_start = root_start + (root_entries * 32).div_ceil(SECTOR);
        let clusters = (total - data_start) / per_cluster;
        assert!(
            (4085..65525).contains(&clusters),
            "not FAT16: {clusters} clusters"
        );

        let fat = &image[reserved * SECTOR..][..fat_sectors * SECTOR];
        let entry = |cluster: usize| {
            usize::from(u16::from_le_bytes([fat[cluster * 2], fat[cluster * 2 + 1]]))
        };
        let sectors_of = |cluster: usize| {
            let first = data_start + (cluster - 2) * per_cluster;
            first..first + per_cluster
        };
        let chain = |first: usize| {
            let mut sectors = BTreeSet::new();
            let mut cluster = first;
            let mut steps = 0;
            while (2..0xFFF0).contains(&cluster) && steps <= clusters {
                sectors.extend(sectors_of(cluster));
                cluster = entry(cluster);
                steps += 1;
            }
            sectors
        };

        let mut layout = FatLayout {
            system_end: data_start,
            folder_sectors: BTreeSet::new(),
            file_sectors: BTreeMap::new(),
            free_sectors: (2..clusters + 2)
                .filter(|cluster| entry(*cluster) == 0)
                .flat_map(sectors_of)
                .collect(),
        };

        // Folders to read: their sectors and the path prefix of their entries.
        let root: Vec<usize> = (root_start..data_start).collect();
        let mut pending = vec![(root, String::new())];
        while let Some((sectors, prefix)) = pending.pop() {
            'entries: for sector in sectors {
                for entry in image[sector * SECTOR..][..SECTOR].chunks(32) {
                    match entry[0] {
                        0 => break 'entries,
                        0xE5 | b'.' => continue,
                        _ => {}
                    }
                    let attributes = entry[11];
                    if attributes & 0x0F == 0x0F || attributes & 0x08 != 0 {
                        continue;
                    }
                    let base = String::from_utf8_lossy(&entry[..8]).trim_end().to_owned();
                    let extension = String::from_utf8_lossy(&entry[8..11]).trim_end().to_owned();
                    let name = if extension.is_empty() {
                        base
                    } else {
                        format!("{base}.{extension}")
                    };
                    let path = format!("{prefix}{name}").to_uppercase();
                    let first = usize::from(u16::from_le_bytes([entry[26], entry[27]]));
                    let sectors = chain(first);
                    if attributes & 0x10 != 0 {
                        layout.folder_sectors.extend(sectors.iter().copied());
                        pending.push((sectors.into_iter().collect(), format!("{path}\\")));
                    } else {
                        layout.file_sectors.insert(path, sectors);
                    }
                }
            }
        }
        layout
    }

    /// Whether a sector holds the structures of the file system.
    pub fn is_metadata(&self, sector: usize) -> bool {
        sector < self.system_end || self.folder_sectors.contains(&sector)
    }

    /// The sectors of a file, by short path in upper case.
    pub fn file(&self, path: &str) -> BTreeSet<usize> {
        self.file_sectors.get(path).cloned().unwrap_or_default()
    }
}

/// The sectors in which two images of the same size differ.
pub fn changed_sectors(first: &[u8], second: &[u8]) -> Vec<usize> {
    assert_eq!(first.len(), second.len());
    first
        .chunks(SECTOR)
        .zip(second.chunks(SECTOR))
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(index, _)| index)
        .collect()
}

/// Builds the image of the original from the pristine one and the changed
/// sectors of a record.
pub fn rebuild_image(oracle: &Oracle, pristine: &[u8], state: &Value) -> Vec<u8> {
    let runs: Vec<usize> = state["changed_sectors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_u64().unwrap() as usize)
        .collect();
    let data = payload(oracle, &state["changed_data"]);
    let mut image = pristine.to_vec();
    let mut offset = 0;
    for run in runs.chunks(2) {
        let (first, count) = (run[0], run[1]);
        image[first * SECTOR..][..count * SECTOR]
            .copy_from_slice(&data[offset..offset + count * SECTOR]);
        offset += count * SECTOR;
    }
    assert_eq!(offset, data.len());
    image
}

// ---------------------------------------------------------------------------
// BCD
// ---------------------------------------------------------------------------

/// A key of a hive as the records list it: path, class and values with
/// name, type, length and content (hex up to 64 bytes, SHA-256 beyond).
pub type TreeKey = (String, Option<String>, Vec<(String, u64, u64, String)>);

pub fn tree_of(hive: &Hive) -> Vec<TreeKey> {
    let mut keys = Vec::new();
    let mut pending = vec![(String::new(), hive.root(), 0)];
    while let Some((path, key, depth)) = pending.pop() {
        assert!(depth <= 64);
        for child in hive.subkeys(key).unwrap().into_iter().rev() {
            let name = hive.key_name(child).unwrap();
            let child_path = if path.is_empty() {
                name
            } else {
                format!("{path}\\{name}")
            };
            pending.push((child_path, child, depth + 1));
        }
        let mut values: Vec<_> = hive
            .values(key)
            .unwrap()
            .iter()
            .map(|value| {
                let content = if value.data.len() <= 64 {
                    hex::encode_upper(&value.data, "").to_lowercase()
                } else {
                    wpi_test_oracle::sha256(&value.data)
                };
                (
                    value.name.clone(),
                    u64::from(value.value_type.0),
                    value.data.len() as u64,
                    content,
                )
            })
            .collect();
        values.sort();
        keys.push((path, hive.key_info(key).unwrap().class_name, values));
    }
    keys.sort();
    keys
}

pub fn recorded_tree(tree: &Value) -> Vec<TreeKey> {
    let mut keys: Vec<TreeKey> = tree
        .as_array()
        .unwrap_or_else(|| panic!("not a tree: {tree}"))
        .iter()
        .map(|key| {
            let mut values: Vec<_> = key["values"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .map(|value| {
                    let content = text(value, "hex")
                        .or_else(|| text(value, "sha256"))
                        .unwrap()
                        .to_lowercase();
                    (
                        text(value, "name").unwrap_or("").to_owned(),
                        value["type"].as_u64().unwrap(),
                        value["len"].as_u64().unwrap(),
                        content,
                    )
                })
                .collect();
            values.sort();
            (
                text(key, "path").unwrap().to_owned(),
                text(key, "class").map(str::to_owned),
                values,
            )
        })
        .collect();
    keys.sort();
    keys
}

/// The tree of the BCD store in a FAT image.
pub fn bcd_tree_of_image(image: &[u8]) -> Vec<TreeKey> {
    let store = fat_file(image, wpi_imagepatch::BCD_PATH);
    tree_of(&Hive::from_bytes(store).unwrap())
}

/// Whether both objects of the unlock carry `nointegritychecks`.
pub fn is_unlocked(tree: &[TreeKey]) -> bool {
    [
        "Objects\\{01de5a27-8705-40db-bad6-96fa5187d4a6}\\Elements\\16000048",
        "Objects\\{7619dcc9-fafe-11d9-b411-000476eba25f}\\Elements\\16000048",
    ]
    .iter()
    .all(|path| tree.iter().any(|key| key.0.eq_ignore_ascii_case(path)))
}

// ---------------------------------------------------------------------------
// Large files
// ---------------------------------------------------------------------------

/// The byte ranges in which two files of the same size differ.
pub fn differing_ranges(first: &Path, second: &Path) -> Vec<Range<u64>> {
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

/// Whether every range of `inner` lies inside the union of `outer`.
pub fn covered(inner: &[Range<u64>], outer: &[Range<u64>]) -> bool {
    let mut outer = outer.to_vec();
    outer.sort_by_key(|range| range.start);
    let mut merged: Vec<Range<u64>> = Vec::new();
    for range in outer {
        match merged.last_mut() {
            Some(last) if last.end >= range.start => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    inner.iter().all(|range| {
        let index = merged.partition_point(|candidate| candidate.end <= range.start);
        merged
            .get(index)
            .is_some_and(|candidate| candidate.start <= range.start && range.end <= candidate.end)
    })
}

// ---------------------------------------------------------------------------
// The images that the -Verify mode of the script reads
// ---------------------------------------------------------------------------

/// Images that are kept for DiscUtils to read when `WPI_IMAGEPATCH_KEEP_DIR`
/// names a folder; each test writes its own manifest.
pub struct Keep {
    dir: Option<PathBuf>,
    name: &'static str,
    images: Vec<Value>,
}

impl Keep {
    pub fn from_env(name: &'static str) -> Self {
        let dir = std::env::var_os("WPI_IMAGEPATCH_KEEP_DIR").map(PathBuf::from);
        if let Some(dir) = &dir {
            fs::create_dir_all(dir).unwrap();
        }
        Keep {
            dir,
            name,
            images: Vec::new(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.dir.is_some()
    }

    /// Keeps an EFIESP image.
    pub fn efiesp(&mut self, file: &str, image: &[u8], unlocked: bool, checks: &[(&str, bool)]) {
        let Some(dir) = &self.dir else { return };
        fs::write(dir.join(file), image).unwrap();
        self.images.push(json!({
            "file": file,
            "kind": "efiesp",
            "files": fat_files(image),
            "unlocked": unlocked,
            "patch_checks": checks
                .iter()
                .map(|(definition, result)| json!({ "definition": definition, "patch_result": result }))
                .collect::<Vec<_>>(),
        }));
    }

    /// Keeps a MainOS image by moving it.
    pub fn main_os(
        &mut self,
        file: &str,
        image: &Path,
        files: &BTreeMap<String, String>,
        checks: &[(&str, bool)],
    ) {
        let Some(dir) = &self.dir else { return };
        let target = dir.join(file);
        if fs::rename(image, &target).is_err() {
            fs::copy(image, &target).unwrap();
        }
        self.images.push(json!({
            "file": file,
            "kind": "mainos",
            "files": files,
            "patch_checks": checks
                .iter()
                .map(|(definition, result)| json!({ "definition": definition, "patch_result": result }))
                .collect::<Vec<_>>(),
        }));
    }

    pub fn finish(self) {
        if let Some(dir) = self.dir {
            let manifest = json!({ "images": self.images });
            fs::write(
                dir.join(format!("manifest-{}.json", self.name)),
                serde_json::to_string_pretty(&manifest).unwrap(),
            )
            .unwrap();
        }
    }
}

/// The place of a file of a volume under a folder of this computer. The
/// paths of the records and of the patch definitions are written the Windows
/// way, with backslashes, which only Windows takes apart by itself.
pub fn host_path(root: &Path, path: &str) -> PathBuf {
    path.split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .fold(root.to_owned(), |folder, part| folder.join(part))
}
