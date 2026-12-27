//! Tests of the engine with synthetic definitions and files.

use std::collections::BTreeMap;
use std::fs;
use std::io;

use wpi_bytes::hex;

use crate::target::fits;
use crate::{
    DirTarget, Error, FileAction, FileDigest, Patch, PatchDefinition, PatchEngine, PatchTarget,
    Result, TargetFile, TargetVersion, split_relative_path,
};

const A_DLL: &str = r"Windows\System32\a.dll";
const B_DLL: &str = r"Windows\System32\b.dll";

/// A target in memory that records what the engine does with it.
#[derive(Default)]
struct MemTarget {
    /// The files by their path in lower case.
    files: BTreeMap<String, Vec<u8>>,
    log: Vec<String>,
    /// The write to this file at this offset fails.
    fail_write: Option<(String, u64)>,
}

fn key(path: &str) -> Result<String> {
    Ok(split_relative_path(path)?.join("\\").to_lowercase())
}

impl MemTarget {
    fn with(files: &[(&str, &[u8])]) -> Self {
        let mut target = MemTarget::default();
        for (path, content) in files {
            target.files.insert(key(path).unwrap(), content.to_vec());
        }
        target
    }

    fn content(&self, path: &str) -> &[u8] {
        &self.files[&key(path).unwrap()]
    }

    fn writes(&self) -> Vec<&str> {
        self.log
            .iter()
            .filter(|line| !line.starts_with("read "))
            .map(String::as_str)
            .collect()
    }
}

impl PatchTarget for MemTarget {
    fn exists(&mut self, path: &str) -> Result<bool> {
        Ok(self.files.contains_key(&key(path)?))
    }

    fn read(&mut self, path: &str) -> Result<Vec<u8>> {
        self.log.push(format!("read {path}"));
        self.files
            .get(&key(path)?)
            .cloned()
            .ok_or_else(|| Error::FileNotFound(path.to_owned()))
    }

    fn start_patching(&mut self, path: &str) -> Result<()> {
        self.log.push(format!("start {path}"));
        Ok(())
    }

    fn write_at(&mut self, path: &str, offset: u64, bytes: &[u8]) -> Result<()> {
        self.log.push(format!(
            "write {path} {offset:#x} {}",
            hex::encode_upper(bytes, "")
        ));
        let name = key(path)?;
        if self.fail_write == Some((name.clone(), offset)) {
            return Err(Error::Io {
                path: path.to_owned(),
                source: io::Error::from(io::ErrorKind::PermissionDenied),
            });
        }
        let content = self
            .files
            .get_mut(&name)
            .ok_or_else(|| Error::FileNotFound(path.to_owned()))?;
        if !fits(offset, bytes.len(), content.len() as u64) {
            return Err(Error::OutOfBounds {
                path: path.to_owned(),
                offset,
                len: bytes.len(),
                size: content.len() as u64,
            });
        }
        let start = usize::try_from(offset).unwrap();
        content[start..start + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }

    fn finish_patching(&mut self, path: &str) -> Result<()> {
        self.log.push(format!("finish {path}"));
        Ok(())
    }
}

fn sha1(content: &[u8]) -> Vec<u8> {
    FileDigest::of(content).sha1.to_vec()
}

/// A file of 64 bytes that differs for every `seed`.
fn original(seed: u8) -> Vec<u8> {
    (0..64u8)
        .map(|index| index.wrapping_mul(7) ^ seed)
        .collect()
}

/// Makes patches that replace the bytes of `content` at the offsets by `value`.
fn patches(content: &[u8], changes: &[(u32, usize, u8)]) -> Vec<Patch> {
    changes
        .iter()
        .map(|&(address, len, value)| {
            let start = address as usize;
            Patch {
                address,
                original_bytes: content[start..start + len].to_vec(),
                patched_bytes: vec![value; len],
            }
        })
        .collect()
}

fn patched(content: &[u8], patches: &[Patch]) -> Vec<u8> {
    let mut content = content.to_vec();
    for patch in patches {
        let start = patch.address as usize;
        content[start..start + patch.patched_bytes.len()].copy_from_slice(&patch.patched_bytes);
    }
    content
}

/// A target file with the hashes of `content` and of its patched form.
fn target_file(path: &str, content: &[u8], patches: Vec<Patch>) -> TargetFile {
    TargetFile {
        path: path.to_owned(),
        hash_original: sha1(content),
        hash_patched: sha1(&patched(content, &patches)),
        patches,
        obsolete: Vec::new(),
    }
}

fn version(description: &str, target_files: Vec<TargetFile>) -> TargetVersion {
    TargetVersion {
        description: description.to_owned(),
        target_files,
    }
}

fn engine(target_versions: Vec<TargetVersion>) -> PatchEngine {
    PatchEngine::new(vec![PatchDefinition {
        name: "Demo".to_owned(),
        target_versions,
    }])
}

/// The files of the three versions of [`demo`]: `[version][file]`.
fn demo_files() -> [[Vec<u8>; 2]; 3] {
    [
        [original(0x10), original(0x11)],
        [original(0x20), original(0x21)],
        [original(0x30), original(0x31)],
    ]
}

/// The changes to the two files in every version of [`demo`]. The addresses
/// are not in ascending order.
const A_CHANGES: [(u32, usize, u8); 3] = [(0x20, 2, 0xAA), (0x04, 1, 0xAB), (0x3F, 1, 0xAC)];
const B_CHANGES: [(u32, usize, u8); 2] = [(0x10, 4, 0xBA), (0x00, 2, 0xBB)];

/// A definition with three versions of two files. The versions spell the
/// paths with different case.
fn demo() -> PatchEngine {
    let files = demo_files();
    let spellings = [
        [A_DLL, B_DLL],
        [r"Windows\System32\A.DLL", r"windows\system32\b.dll"],
        [r"WINDOWS\system32\a.dll", r"Windows\System32\B.dll"],
    ];
    let versions = (0..3)
        .map(|index| {
            let [a, b] = &files[index];
            version(
                &format!("{}.0", index + 1),
                vec![
                    target_file(spellings[index][0], a, patches(a, &A_CHANGES)),
                    target_file(spellings[index][1], b, patches(b, &B_CHANGES)),
                ],
            )
        })
        .collect();
    engine(versions)
}

fn demo_patched(index: usize) -> [Vec<u8>; 2] {
    let [a, b] = &demo_files()[index];
    [
        patched(a, &patches(a, &A_CHANGES)),
        patched(b, &patches(b, &B_CHANGES)),
    ]
}

fn actions(report: &crate::PatchReport) -> Vec<FileAction> {
    report.files.iter().map(|file| file.action).collect()
}

#[test]
fn finds_the_version_by_hash() {
    let engine = demo();
    let [a, b] = &demo_files()[1];
    let mut target = MemTarget::with(&[(A_DLL, a), (B_DLL, b)]);

    let found = engine.find_version(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(found.description, "2.0");

    // Version 1.0 is given up at its first file, so its second file is not
    // read. Every file is read once, under the spelling of the version that
    // read it first.
    assert_eq!(
        target.log,
        [
            r"read Windows\System32\a.dll",
            r"read windows\system32\b.dll"
        ]
    );
}

#[test]
fn takes_the_first_version_that_matches() {
    let content = original(1);
    let file = target_file(A_DLL, &content, patches(&content, &A_CHANGES));
    let other = target_file(A_DLL, &content, patches(&content, &B_CHANGES));
    let engine = engine(vec![
        version(
            "no match",
            vec![target_file(A_DLL, &original(2), Vec::new())],
        ),
        version("first", vec![file]),
        version("second", vec![other]),
    ]);
    let mut target = MemTarget::with(&[(A_DLL, &content)]);

    let report = engine.patch(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(report.version_index, 1);
    assert_eq!(report.description, "first");
    assert_eq!(
        target.content(A_DLL),
        patched(&content, &patches(&content, &A_CHANGES))
    );
}

#[test]
fn patch_writes_the_patched_bytes_in_order() {
    let engine = demo();
    let [a, b] = &demo_files()[1];
    let mut target = MemTarget::with(&[(A_DLL, a), (B_DLL, b)]);

    let report = engine.patch(&mut target, "demo").unwrap().unwrap();
    assert_eq!(report.version_index, 1);
    assert_eq!(report.description, "2.0");
    assert_eq!(actions(&report), [FileAction::Written, FileAction::Written]);
    assert_eq!(report.files[0].path, r"Windows\System32\a.dll");
    assert_eq!(report.files[1].path, r"windows\system32\b.dll");
    assert!(report.changed());

    let [patched_a, patched_b] = demo_patched(1);
    assert_eq!(target.content(A_DLL), patched_a);
    assert_eq!(target.content(B_DLL), patched_b);
    let definition = &engine.definition("Demo").unwrap().target_versions[1];
    assert_eq!(
        sha1(target.content(A_DLL)),
        definition.target_files[0].hash_patched
    );
    assert_eq!(
        sha1(target.content(B_DLL)),
        definition.target_files[1].hash_patched
    );

    // One file after the other, the patches in the order of the definition.
    assert_eq!(
        target.writes(),
        [
            r"start Windows\System32\a.dll",
            r"write Windows\System32\a.dll 0x20 AAAA",
            r"write Windows\System32\a.dll 0x4 AB",
            r"write Windows\System32\a.dll 0x3f AC",
            r"finish Windows\System32\a.dll",
            r"start windows\system32\b.dll",
            r"write windows\system32\b.dll 0x10 BABABABA",
            r"write windows\system32\b.dll 0x0 BBBB",
            r"finish windows\system32\b.dll",
        ]
    );
}

#[test]
fn patch_leaves_patched_files_alone() {
    let engine = demo();
    let [patched_a, patched_b] = demo_patched(2);
    let mut target = MemTarget::with(&[(A_DLL, &patched_a), (B_DLL, &patched_b)]);

    let report = engine.patch(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(report.description, "3.0");
    assert_eq!(
        actions(&report),
        [FileAction::Unchanged, FileAction::Unchanged]
    );
    assert!(!report.changed());
    assert!(target.writes().is_empty());

    // One file patched, the other not: only the other is written.
    let [_, b] = &demo_files()[2];
    let mut target = MemTarget::with(&[(A_DLL, &patched_a), (B_DLL, b)]);
    let report = engine.patch(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(
        actions(&report),
        [FileAction::Unchanged, FileAction::Written]
    );
    assert_eq!(target.content(A_DLL), patched_a);
    assert_eq!(target.content(B_DLL), patched_b);
    assert_eq!(target.writes().len(), 4);
}

#[test]
fn restore_writes_the_original_bytes() {
    let engine = demo();
    let [a, b] = &demo_files()[0];
    let [patched_a, patched_b] = demo_patched(0);
    let mut target = MemTarget::with(&[(A_DLL, &patched_a), (B_DLL, &patched_b)]);

    let report = engine.restore(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(report.version_index, 0);
    assert_eq!(report.description, "1.0");
    assert_eq!(actions(&report), [FileAction::Written, FileAction::Written]);
    assert_eq!(target.content(A_DLL), a);
    assert_eq!(target.content(B_DLL), b);
    assert_eq!(
        target.writes()[..3],
        [
            format!("start {A_DLL}"),
            format!(
                "write {A_DLL} 0x20 {}",
                hex::encode_upper(&a[0x20..0x22], "")
            ),
            format!("write {A_DLL} 0x4 {}", hex::encode_upper(&a[4..5], "")),
        ]
    );

    // Restoring an original target writes nothing.
    target.log.clear();
    let report = engine.restore(&mut target, "Demo").unwrap().unwrap();
    assert!(!report.changed());
    assert!(target.writes().is_empty());

    // And patching it again gives the patched files back.
    engine.patch(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(target.content(A_DLL), patched_a);
    assert_eq!(target.content(B_DLL), patched_b);
}

#[test]
fn nothing_is_written_without_a_matching_version() {
    let engine = demo();
    let [a, _] = &demo_files()[0];
    // The first file is of version 1.0, the second of no version.
    let unknown = original(0x77);
    let mut target = MemTarget::with(&[(A_DLL, a), (B_DLL, &unknown)]);

    assert!(engine.find_version(&mut target, "Demo").unwrap().is_none());
    assert!(engine.patch(&mut target, "Demo").unwrap().is_none());
    assert!(engine.restore(&mut target, "Demo").unwrap().is_none());
    assert!(target.writes().is_empty());
    assert_eq!(target.content(A_DLL), a);
    assert_eq!(target.content(B_DLL), unknown);

    // A definition without versions matches nothing.
    let empty = engine_without_versions();
    assert!(empty.patch(&mut target, "Demo").unwrap().is_none());
}

fn engine_without_versions() -> PatchEngine {
    engine(Vec::new())
}

#[test]
fn a_version_without_files_matches_every_target() {
    // A quirk of the C#, kept.
    let engine = engine(vec![version("empty", Vec::new())]);
    let mut target = MemTarget::default();
    let report = engine.patch(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(report.description, "empty");
    assert!(report.files.is_empty());
    assert!(!report.changed());
    assert!(target.log.is_empty());
}

#[test]
fn a_missing_file_is_an_error_when_it_is_reached() {
    let engine = demo();
    let [a, _] = &demo_files()[0];

    // The first file matches version 1.0, so the second file is opened.
    let mut target = MemTarget::with(&[(A_DLL, a)]);
    for result in [
        engine.patch(&mut target, "Demo"),
        engine.restore(&mut target, "Demo"),
    ] {
        assert!(matches!(result, Err(Error::FileNotFound(path)) if path == B_DLL));
    }
    assert!(target.writes().is_empty());

    // The first file matches no version, so the second file is never opened.
    let mut target = MemTarget::with(&[(A_DLL, &original(0x77))]);
    assert!(engine.patch(&mut target, "Demo").unwrap().is_none());
    // It is read for its hash, and to look for a run that stopped inside it.
    let read = format!("read {A_DLL}");
    assert_eq!(target.log, [read.clone(), read]);

    // No file at all.
    let mut target = MemTarget::default();
    assert!(matches!(
        engine.find_version(&mut target, "Demo"),
        Err(Error::FileNotFound(path)) if path == A_DLL
    ));
}

/// A version of which the file has one obsolete patch.
fn with_obsolete() -> (PatchEngine, Vec<u8>, Vec<Patch>, Vec<Patch>) {
    let content = original(0x40);
    let current = patches(&content, &[(0x08, 2, 0xC1), (0x30, 1, 0xC2)]);
    let old = patches(&content, &[(0x08, 4, 0xD1), (0x18, 2, 0xD2)]);

    let mut file = target_file(A_DLL, &content, current.clone());
    let mut unrelated = target_file(A_DLL, &content, patches(&content, &[(0x00, 1, 0xEE)]));
    unrelated.hash_original = vec![0; 20];
    file.obsolete = vec![unrelated, target_file(A_DLL, &content, old.clone())];
    (
        engine(vec![version("1.0", vec![file])]),
        content,
        current,
        old,
    )
}

#[test]
fn patch_replaces_an_obsolete_patch() {
    let (engine, content, current, old) = with_obsolete();
    let mut target = MemTarget::with(&[(A_DLL, &patched(&content, &old))]);

    let report = engine.patch(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(actions(&report), [FileAction::ObsoleteReverted]);
    assert!(report.changed());
    assert_eq!(target.content(A_DLL), patched(&content, &current));

    // First the original bytes of the obsolete patch, then the new patch.
    assert_eq!(
        target.writes(),
        [
            format!("start {A_DLL}"),
            format!(
                "write {A_DLL} 0x8 {}",
                hex::encode_upper(&content[0x08..0x0C], "")
            ),
            format!(
                "write {A_DLL} 0x18 {}",
                hex::encode_upper(&content[0x18..0x1A], "")
            ),
            format!("write {A_DLL} 0x8 C1C1"),
            format!("write {A_DLL} 0x30 C2"),
            format!("finish {A_DLL}"),
        ]
    );
}

#[test]
fn restore_removes_an_obsolete_patch() {
    let (engine, content, _, old) = with_obsolete();
    let mut target = MemTarget::with(&[(A_DLL, &patched(&content, &old))]);

    let report = engine.restore(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(actions(&report), [FileAction::ObsoleteReverted]);
    assert_eq!(target.content(A_DLL), content);
    assert_eq!(target.writes().len(), 4);
}

#[test]
fn looks_up_definitions_without_regard_to_case() {
    let mut engine = demo();
    assert_eq!(engine.definitions().len(), 1);
    assert_eq!(engine.definition("DEMO").unwrap().name, "Demo");
    assert!(engine.definition("Demo").unwrap().supports_version("2.0"));
    assert!(!engine.definition("Demo").unwrap().supports_version("2"));

    let mut target = MemTarget::default();
    assert!(matches!(
        engine.patch(&mut target, "Other"),
        Err(Error::UnknownDefinition(name)) if name == "Other"
    ));
    assert!(matches!(
        engine.restore(&mut target, "Other"),
        Err(Error::UnknownDefinition(_))
    ));
    assert!(matches!(
        PatchEngine::default().find_version(&mut target, "Demo"),
        Err(Error::UnknownDefinition(_))
    ));

    // `Single` of the C# throws when two definitions have the name.
    let mut definitions = engine.definitions().to_vec();
    definitions.push(PatchDefinition {
        name: "DEMO".to_owned(),
        target_versions: Vec::new(),
    });
    engine = PatchEngine::new(definitions);
    assert!(matches!(
        engine.patch(&mut target, "Demo"),
        Err(Error::AmbiguousDefinition(_))
    ));
    assert!(target.log.is_empty());
}

#[test]
fn refuses_a_path_that_leaves_the_target() {
    let content = original(0x50);
    for path in [
        r"..\outside.bin",
        "../outside.bin",
        r"Windows\..\..\outside.bin",
        r"C:\outside.bin",
        "/outside.bin",
    ] {
        let file = target_file(path, &content, patches(&content, &A_CHANGES));
        let engine = engine(vec![version("1.0", vec![file])]);

        let mut memory = MemTarget::default();
        assert!(
            matches!(
                engine.patch(&mut memory, "Demo"),
                Err(Error::InvalidPath { .. })
            ),
            "{path}"
        );
        assert!(
            matches!(
                engine.restore(&mut memory, "Demo"),
                Err(Error::InvalidPath { .. })
            ),
            "{path}"
        );
        // The target is not even asked for the file.
        assert!(memory.log.is_empty(), "{path}");
    }

    // On disk: the file outside the root has the original hash, and stays as it is.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    fs::create_dir(&root).unwrap();
    let outside = dir.path().join("outside.bin");
    fs::write(&outside, &content).unwrap();

    let mut paths = vec![r"..\outside.bin".to_owned(), "../outside.bin".to_owned()];
    paths.push(outside.to_str().unwrap().to_owned());
    for path in paths {
        let file = target_file(&path, &content, patches(&content, &A_CHANGES));
        let engine = engine(vec![version("1.0", vec![file])]);
        let mut target = DirTarget::new(&root);
        assert!(
            matches!(
                engine.patch(&mut target, "Demo"),
                Err(Error::InvalidPath { .. })
            ),
            "{path}"
        );
        assert_eq!(fs::read(&outside).unwrap(), content, "{path}");
    }
}

#[test]
fn a_patch_outside_the_file_is_found_before_anything_is_written() {
    let [a, b] = &demo_files()[0];
    for (address, len) in [(63, 2), (64, 1), (65, 0), (u32::MAX, 1)] {
        let mut second = target_file(B_DLL, b, patches(b, &B_CHANGES));
        second.patches.push(Patch {
            address,
            original_bytes: vec![0; len],
            patched_bytes: vec![0xFF; len],
        });
        let engine = engine(vec![version(
            "1.0",
            vec![target_file(A_DLL, a, patches(a, &A_CHANGES)), second],
        )]);
        let mut target = MemTarget::with(&[(A_DLL, a), (B_DLL, b)]);

        match engine.patch(&mut target, "Demo") {
            Err(Error::OutOfBounds {
                path,
                offset,
                len: length,
                size,
            }) => {
                assert_eq!(path, B_DLL);
                assert_eq!((offset, length, size), (u64::from(address), len, 64));
            }
            other => panic!("expected an out of bounds error, got {other:?}"),
        }
        // The first file is not written either.
        assert!(target.writes().is_empty());
        assert_eq!(target.content(A_DLL), a);
    }

    // A patch that ends at the end of the file fits.
    let mut file = target_file(A_DLL, a, patches(a, &[(62, 2, 0xFF)]));
    file.patches.push(Patch {
        address: 64,
        original_bytes: Vec::new(),
        patched_bytes: Vec::new(),
    });
    let engine = engine(vec![version("1.0", vec![file])]);
    let mut target = MemTarget::with(&[(A_DLL, a)]);
    engine.patch(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(target.content(A_DLL)[62..], [0xFF, 0xFF]);
}

#[test]
fn a_failed_write_leaves_the_earlier_writes() {
    // The C# stops at the exception and leaves the files as they are then.
    let engine = demo();
    let [a, b] = &demo_files()[0];
    let [patched_a, _] = demo_patched(0);
    let mut target = MemTarget::with(&[(A_DLL, a), (B_DLL, b)]);
    target.fail_write = Some((key(B_DLL).unwrap(), 0x00));

    let result = engine.patch(&mut target, "Demo");
    assert!(matches!(
        result,
        Err(Error::Io { path, source }) if path == B_DLL && source.kind() == io::ErrorKind::PermissionDenied
    ));

    // The first file is patched, the second one in part.
    assert_eq!(target.content(A_DLL), patched_a);
    let mut partial = b.clone();
    partial[0x10..0x14].fill(0xBA);
    assert_eq!(target.content(B_DLL), partial);
    // The target is told that the writes to the file are over.
    assert_eq!(target.log.last().unwrap(), &format!("finish {B_DLL}"));
}

#[test]
fn a_run_that_stopped_inside_a_file_can_be_repeated() {
    let engine = demo();
    let files = &demo_files()[0];
    let stopped = || {
        // The first patch of the first file is written, the second is not.
        let mut target = MemTarget::with(&[(A_DLL, &files[0]), (B_DLL, &files[1])]);
        let patch = &engine.definitions()[0].target_versions[0].target_files[0].patches[1];
        target.fail_write = Some((key(A_DLL).unwrap(), u64::from(patch.address)));
        engine.patch(&mut target, "Demo").unwrap_err();
        target.fail_write = None;
        assert_ne!(target.content(A_DLL), files[0]);
        target
    };

    let mut target = stopped();
    let report = engine.patch(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(report.version_index, 0);
    let wanted = demo_patched(0);
    assert_eq!(target.content(A_DLL), wanted[0]);
    assert_eq!(target.content(B_DLL), wanted[1]);

    let mut target = stopped();
    engine.restore(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(target.content(A_DLL), files[0]);
    assert_eq!(target.content(B_DLL), files[1]);

    // A file that differs anywhere else is still not known.
    let mut target = stopped();
    target.files.get_mut(&key(A_DLL).unwrap()).unwrap()[1] ^= 1;
    assert_eq!(engine.patch(&mut target, "Demo").unwrap(), None);
}

#[test]
fn a_file_that_is_listed_twice_is_judged_by_its_first_hash() {
    // A quirk of the C#, kept: the hash of a file is taken once, so the
    // second entry for the file does not see what the first entry wrote.
    let content = original(0x60);
    let first = target_file(A_DLL, &content, patches(&content, &[(0x00, 2, 0x11)]));
    let second = target_file(
        r"WINDOWS\SYSTEM32\A.DLL",
        &content,
        patches(&content, &[(0x10, 2, 0x22)]),
    );
    let engine = engine(vec![version("1.0", vec![first, second])]);
    let mut target = MemTarget::with(&[(A_DLL, &content)]);

    let report = engine.patch(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(actions(&report), [FileAction::Written, FileAction::Written]);
    let both = patched(
        &content,
        &patches(&content, &[(0x00, 2, 0x11), (0x10, 2, 0x22)]),
    );
    assert_eq!(target.content(A_DLL), both);
    // The file was read once, and both entries wrote to the path that was read.
    assert_eq!(
        target.log,
        [
            format!("read {A_DLL}"),
            format!("start {A_DLL}"),
            format!("write {A_DLL} 0x0 1111"),
            format!("finish {A_DLL}"),
            format!("start {A_DLL}"),
            format!("write {A_DLL} 0x10 2222"),
            format!("finish {A_DLL}"),
        ]
    );
}

fn file_xml(file: &TargetFile) -> String {
    let mut xml = format!(
        "<TargetFile Path=\"{}\" HashOriginal=\"{}\" HashPatched=\"{}\"><Patches>",
        file.path,
        hex::encode_upper(&file.hash_original, ""),
        hex::encode_upper(&file.hash_patched, "")
    );
    for patch in &file.patches {
        xml.push_str(&format!(
            "<Patch Address=\"0x{:08X}\" OriginalBytes=\"{}\" PatchedBytes=\"{}\" />",
            patch.address,
            hex::encode_upper(&patch.original_bytes, ""),
            hex::encode_upper(&patch.patched_bytes, "")
        ));
    }
    xml.push_str("</Patches><Obsolete>");
    for obsolete in &file.obsolete {
        xml.push_str(&file_xml(obsolete));
    }
    xml.push_str("</Obsolete></TargetFile>");
    xml
}

fn engine_xml(engine: &PatchEngine) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<PatchDefinitions>");
    for definition in engine.definitions() {
        xml.push_str(&format!(
            "<PatchDefinition Name=\"{}\"><TargetVersions>",
            definition.name
        ));
        for version in &definition.target_versions {
            xml.push_str(&format!(
                "<TargetVersion Description=\"{}\"><TargetFiles>",
                version.description
            ));
            for file in &version.target_files {
                xml.push_str(&file_xml(file));
            }
            xml.push_str("</TargetFiles></TargetVersion>");
        }
        xml.push_str("</TargetVersions></PatchDefinition>");
    }
    xml.push_str("</PatchDefinitions>");
    xml
}

#[test]
fn the_xml_gives_the_same_definitions() {
    for engine in [demo(), with_obsolete().0] {
        let loaded = PatchEngine::from_xml(&engine_xml(&engine)).unwrap();
        assert_eq!(loaded.definitions(), engine.definitions());
    }
}

#[test]
fn patches_and_restores_files_in_a_directory() {
    let engine = PatchEngine::from_xml(&engine_xml(&demo())).unwrap();
    let [a, b] = &demo_files()[1];
    let [patched_a, patched_b] = demo_patched(1);

    // The files on disk are spelled unlike any of the definitions.
    let dir = tempfile::tempdir().unwrap();
    let system32 = dir.path().join("WINDOWS").join("SYSTEM32");
    fs::create_dir_all(&system32).unwrap();
    let a_path = system32.join("A.dll");
    let b_path = system32.join("b.DLL");
    fs::write(&a_path, a).unwrap();
    fs::write(&b_path, b).unwrap();
    let mut target = DirTarget::new(dir.path());

    assert_eq!(
        engine
            .find_version(&mut target, "Demo")
            .unwrap()
            .unwrap()
            .description,
        "2.0"
    );

    let report = engine.patch(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(report.description, "2.0");
    assert_eq!(actions(&report), [FileAction::Written, FileAction::Written]);
    assert_eq!(fs::read(&a_path).unwrap(), patched_a);
    assert_eq!(fs::read(&b_path).unwrap(), patched_b);

    // Patched already.
    let report = engine.patch(&mut target, "Demo").unwrap().unwrap();
    assert!(!report.changed());
    assert_eq!(fs::read(&a_path).unwrap(), patched_a);

    let report = engine.restore(&mut target, "Demo").unwrap().unwrap();
    assert_eq!(actions(&report), [FileAction::Written, FileAction::Written]);
    assert_eq!(fs::read(&a_path).unwrap(), *a);
    assert_eq!(fs::read(&b_path).unwrap(), *b);

    // No new files appeared next to the two.
    assert_eq!(fs::read_dir(&system32).unwrap().count(), 2);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

    // A file of an unknown version.
    fs::write(&a_path, original(0x77)).unwrap();
    assert!(engine.patch(&mut target, "Demo").unwrap().is_none());
    assert!(engine.restore(&mut target, "Demo").unwrap().is_none());
    assert_eq!(fs::read(&b_path).unwrap(), *b);

    // A missing file.
    fs::remove_file(&a_path).unwrap();
    assert!(matches!(
        engine.patch(&mut target, "Demo"),
        Err(Error::FileNotFound(path)) if path == A_DLL
    ));
}
