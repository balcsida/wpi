//! `OwnershipTarget` on files of the current user in a temporary folder.
//!
//! This runs without elevation and never on files of the system: it shows
//! that the owner and the access list come back as they were, after a
//! patch, after a failed write and when the target is dropped. Taking files
//! of TrustedInstaller needs an elevated process and is not tested here.

#![cfg(windows)]

use std::fs;
use std::path::Path;
use std::process::Command;

use wpi_imagepatch::OwnershipTarget;
use wpi_patch::{
    DirTarget, FileDigest, Patch, PatchDefinition, PatchEngine, PatchTarget, TargetFile,
    TargetVersion,
};

/// The whole security descriptor of a file in SDDL: owner, group and access list.
fn security_descriptor(path: &Path) -> String {
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-Acl -LiteralPath $env:WPI_TEST_PATH).Sddl",
        ])
        .env_remove("PSModulePath")
        .env("WPI_TEST_PATH", path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn icacls(args: &[&str]) {
    let status = Command::new("icacls").args(args).output().unwrap().status;
    assert!(status.success(), "icacls {args:?}");
}

fn engine_for(path: &str, original: &[u8], patched: &[u8]) -> PatchEngine {
    PatchEngine::new(vec![PatchDefinition {
        name: "Test".to_owned(),
        target_versions: vec![TargetVersion {
            description: "1".to_owned(),
            target_files: vec![TargetFile {
                path: path.to_owned(),
                hash_original: FileDigest::of(original).sha1.to_vec(),
                hash_patched: FileDigest::of(patched).sha1.to_vec(),
                patches: vec![Patch {
                    address: 4,
                    original_bytes: original[4..8].to_vec(),
                    patched_bytes: patched[4..8].to_vec(),
                }],
                obsolete: Vec::new(),
            }],
        }],
    }])
}

#[test]
fn owner_and_access_list_come_back() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Windows").join("System32");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("test.dll");
    let original = b"0123456789abcdef".to_vec();
    let mut patched = original.clone();
    patched[4..8].copy_from_slice(b"WXYZ");
    fs::write(&file, &original).unwrap();

    // An access list of its own, not only the inherited one: read for the
    // users, full control for the owner.
    let file_text = file.to_str().unwrap();
    icacls(&[
        file_text,
        "/inheritance:r",
        "/grant",
        "*S-1-5-32-545:R",
        "/grant",
        "*S-1-3-4:F",
    ]);
    let before = security_descriptor(&file);
    println!("before: {before}");

    // A patch and its undo.
    let engine = engine_for(r"Windows\System32\test.dll", &original, &patched);
    let mut target = OwnershipTarget::new(DirTarget::new(dir.path()));
    let report = engine.patch(&mut target, "Test").unwrap().unwrap();
    assert!(report.changed());
    assert_eq!(fs::read(&file).unwrap(), patched);
    assert_eq!(security_descriptor(&file), before, "after the patch");
    engine.restore(&mut target, "Test").unwrap().unwrap();
    assert_eq!(fs::read(&file).unwrap(), original);
    assert_eq!(security_descriptor(&file), before, "after the restore");

    // A write that fails between the two calls.
    let path = r"Windows\System32\test.dll";
    target.start_patching(path).unwrap();
    assert_ne!(
        security_descriptor(&file),
        before,
        "the rights were not changed"
    );
    assert!(target.write_at(path, 15, b"too long").is_err());
    target.finish_patching(path).unwrap();
    assert_eq!(security_descriptor(&file), before, "after a failed write");

    // A target that is dropped while it holds a file.
    target.start_patching(path).unwrap();
    drop(target);
    assert_eq!(security_descriptor(&file), before, "after the drop");

    // A missing file fails before anything is changed.
    let mut target = OwnershipTarget::new(DirTarget::new(dir.path()));
    assert!(
        target
            .start_patching(r"Windows\System32\missing.dll")
            .is_err()
    );
    println!("owner and access list came back after patch, restore, failed write and drop");
}
