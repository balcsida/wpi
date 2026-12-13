//! Access to the files that are patched.

use std::fs::{self, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Component, MAIN_SEPARATOR_STR, Path, PathBuf};

use sha1::{Digest, Sha1};

use crate::{Error, Result};

/// The SHA-1 and the size of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileDigest {
    /// SHA-1 of the whole file.
    pub sha1: [u8; 20],
    /// Size of the file in bytes.
    pub len: u64,
}

impl FileDigest {
    /// Computes the digest of the content of a file.
    pub fn of(content: &[u8]) -> Self {
        FileDigest {
            sha1: Sha1::digest(content).into(),
            len: content.len() as u64,
        }
    }
}

/// The place that holds the files of a patch definition: a mounted phone
/// volume, an extracted image, or any other storage.
///
/// This replaces the `FilePatcher` class of the C#, which works on a file of
/// the host or on a stream of a DiscUtils file system.
///
/// # Paths
///
/// Every `path` is a path of a definition: relative to the root of the
/// target, in Windows notation, like `Windows\System32\boot\winload.efi`.
/// An implementation has to split it with [`split_relative_path`], which
/// refuses paths that leave the target, and has to find the file without
/// regard to case, because the definitions spell one file in several ways
/// (`Boot`, `boot` and `BOOT`).
///
/// # Ownership and access rights on Windows
///
/// The system files on a mounted phone volume belong to TrustedInstaller.
/// The C# `FilePatcher.StartPatching` enables the restore privilege, takes
/// ownership of the file and grants itself full control, and
/// `FinishPatching` puts the original security descriptor back. That part is
/// not ported. [`start_patching`](Self::start_patching) and
/// [`finish_patching`](Self::finish_patching) are the places for it: a
/// backend for live Windows volumes implements them, and the engine calls
/// them around the writes to each file as the C# does.
pub trait PatchTarget {
    /// Returns whether `path` names an existing file.
    ///
    /// The engine does not call this. It reads the file and fails when it is
    /// missing, as the C# does.
    fn exists(&mut self, path: &str) -> Result<bool>;

    /// Reads a whole file. Fails with [`Error::FileNotFound`] when there is no such file.
    fn read(&mut self, path: &str) -> Result<Vec<u8>>;

    /// Returns the SHA-1 and the size of a file.
    ///
    /// The default reads the whole file. A backend can do it cheaper.
    fn digest(&mut self, path: &str) -> Result<FileDigest> {
        Ok(FileDigest::of(&self.read(path)?))
    }

    /// Called once before the writes to a file. The default does nothing.
    fn start_patching(&mut self, _path: &str) -> Result<()> {
        Ok(())
    }

    /// Overwrites `bytes.len()` bytes of a file at `offset`.
    ///
    /// The write must not make the file longer: fail with
    /// [`Error::OutOfBounds`] when it does not fit.
    fn write_at(&mut self, path: &str, offset: u64, bytes: &[u8]) -> Result<()>;

    /// Called once after the writes to a file, also when a write failed.
    /// The default does nothing.
    fn finish_patching(&mut self, _path: &str) -> Result<()> {
        Ok(())
    }
}

/// Splits a path of a patch definition into its components.
///
/// Both `\` and `/` separate components. Empty components and `.` are
/// dropped, as Windows does.
///
/// A path that could name something outside the target is refused with
/// [`Error::InvalidPath`]: one that starts with a separator, one with a `..`
/// component, and one with a `:`, which is a drive letter or an NTFS stream.
/// So are an empty path and a path that ends in a separator. The C# passes
/// all of these to `Path.Combine`, which lets a rooted path replace the
/// target path.
pub fn split_relative_path(path: &str) -> Result<Vec<&str>> {
    const SEPARATORS: [char; 2] = ['\\', '/'];

    if path.is_empty() {
        return Err(Error::invalid_path(path, "it is empty"));
    }
    if path.contains(':') {
        return Err(Error::invalid_path(
            path,
            "it holds a drive letter or a stream name",
        ));
    }
    if path.contains('\0') {
        return Err(Error::invalid_path(path, "it holds a NUL character"));
    }
    if path.starts_with(SEPARATORS) {
        return Err(Error::invalid_path(path, "it is not relative"));
    }
    if path.ends_with(SEPARATORS) {
        return Err(Error::invalid_path(path, "it does not name a file"));
    }

    let mut components = Vec::new();
    for component in path.split(SEPARATORS) {
        match component {
            "" | "." => {}
            ".." => {
                return Err(Error::invalid_path(
                    path,
                    "it leaves the target with \"..\"",
                ));
            }
            _ => components.push(component),
        }
    }
    if components.is_empty() {
        return Err(Error::invalid_path(path, "it does not name a file"));
    }
    Ok(components)
}

/// Compares two strings without regard to case.
pub(crate) fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

fn is_not_found(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// A directory of the host as a patch target: the root of a mounted phone
/// volume or of an extracted image.
///
/// A component of a path that has no exact match in its directory is looked
/// up without regard to case, so the Windows paths of the definitions also
/// work on a file system that is case-sensitive. When several entries match
/// that way, the path is refused with [`Error::AmbiguousPath`].
///
/// Symbolic links inside the root are followed, as the C# does. Writes go to
/// the operating system without a flush to the disk, as in the C#: unmount
/// the volume before the phone is unplugged.
///
/// This backend does not change owners or access rights. On Windows, files
/// that only TrustedInstaller may write fail with a permission error (see
/// [`PatchTarget`]).
#[derive(Debug, Clone)]
pub struct DirTarget {
    root: PathBuf,
}

impl DirTarget {
    /// Creates a target for the directory `root`.
    ///
    /// A bare Windows drive like `E:` is taken as the root directory `E:\`
    /// of the drive, not as the current directory on it.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let mut root = root.into();
        let mut components = root.components();
        if matches!(components.next(), Some(Component::Prefix(_))) && components.next().is_none() {
            root.push(MAIN_SEPARATOR_STR);
        }
        DirTarget { root }
    }

    /// Returns the root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the host path of the file or directory that `path` names, or
    /// `None` when there is none.
    pub fn resolve(&self, path: &str) -> Result<Option<PathBuf>> {
        let mut current = self.root.clone();
        for component in split_relative_path(path)? {
            let exact = current.join(component);
            match fs::symlink_metadata(&exact) {
                Ok(_) => {
                    current = exact;
                    continue;
                }
                Err(error) if is_not_found(&error) => {}
                Err(error) => return Err(Error::io(path, error)),
            }

            let entries = match fs::read_dir(&current) {
                Ok(entries) => entries,
                Err(error) if is_not_found(&error) => return Ok(None),
                Err(error) => return Err(Error::io(path, error)),
            };
            let mut found = None;
            for entry in entries {
                let entry = entry.map_err(|error| Error::io(path, error))?;
                let matches = entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| eq_ignore_case(name, component));
                if matches {
                    if found.is_some() {
                        return Err(Error::AmbiguousPath(path.to_owned()));
                    }
                    found = Some(entry.path());
                }
            }
            match found {
                Some(entry) => current = entry,
                None => return Ok(None),
            }
        }
        Ok(Some(current))
    }

    fn resolve_existing(&self, path: &str) -> Result<PathBuf> {
        self.resolve(path)?
            .ok_or_else(|| Error::FileNotFound(path.to_owned()))
    }
}

impl PatchTarget for DirTarget {
    fn exists(&mut self, path: &str) -> Result<bool> {
        Ok(self
            .resolve(path)?
            .is_some_and(|file| fs::metadata(file).is_ok_and(|metadata| metadata.is_file())))
    }

    fn read(&mut self, path: &str) -> Result<Vec<u8>> {
        let file = self.resolve_existing(path)?;
        fs::read(file).map_err(|error| Error::io(path, error))
    }

    fn write_at(&mut self, path: &str, offset: u64, bytes: &[u8]) -> Result<()> {
        let io_error = |error| Error::io(path, error);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.resolve_existing(path)?)
            .map_err(io_error)?;

        // A FileStream of the C# grows the file when a write passes its end.
        let size = file.metadata().map_err(io_error)?.len();
        if !fits(offset, bytes.len(), size) {
            return Err(Error::OutOfBounds {
                path: path.to_owned(),
                offset,
                len: bytes.len(),
                size,
            });
        }

        file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
        file.write_all(bytes).map_err(io_error)
    }
}

/// Returns whether `len` bytes at `offset` lie inside a file of `size` bytes.
pub(crate) fn fits(offset: u64, len: usize, size: u64) -> bool {
    u64::try_from(len)
        .ok()
        .and_then(|len| offset.checked_add(len))
        .is_some_and(|end| end <= size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invalid(path: &str) -> bool {
        matches!(split_relative_path(path), Err(Error::InvalidPath { .. }))
    }

    #[test]
    fn splits_on_both_separators() {
        assert_eq!(
            split_relative_path(r"Windows\System32/boot\winload.efi").unwrap(),
            ["Windows", "System32", "boot", "winload.efi"]
        );
        assert_eq!(split_relative_path("file").unwrap(), ["file"]);
        // Windows drops these too.
        assert_eq!(split_relative_path(r"a\\b\.\c").unwrap(), ["a", "b", "c"]);
        assert_eq!(split_relative_path(r".\a").unwrap(), ["a"]);
        // Three dots are a name, not a parent directory.
        assert_eq!(split_relative_path(r"a\...\b").unwrap(), ["a", "...", "b"]);
    }

    #[test]
    fn refuses_paths_that_leave_the_target() {
        for path in [
            "",
            ".",
            r".\.",
            "..",
            r"..\file",
            "../file",
            r"a\..\file",
            r"a\b\..",
            r"a/../../file",
            r"\file",
            "/file",
            r"\\server\share\file",
            r"\\?\C:\file",
            r"C:\file",
            "C:file",
            "c:/file",
            r"a\C:\file",
            r"a\file:stream",
            r"a\",
            "a/",
            "a\0b",
        ] {
            assert!(invalid(path), "{path:?}");
        }
    }

    #[test]
    fn compares_without_case() {
        assert!(eq_ignore_case(
            r"Windows\System32\BOOT",
            r"windows\system32\boot"
        ));
        assert!(eq_ignore_case("", ""));
        assert!(!eq_ignore_case("boot", "boot2"));
        assert!(!eq_ignore_case("boot", "bo0t"));
    }

    #[test]
    fn checks_whether_a_write_fits() {
        assert!(fits(0, 0, 0));
        assert!(fits(4, 0, 4));
        assert!(fits(2, 2, 4));
        assert!(!fits(3, 2, 4));
        assert!(!fits(5, 0, 4));
        assert!(!fits(u64::MAX, 1, u64::MAX));
    }

    fn sample_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let boot = dir.path().join("windows").join("System32").join("Boot");
        fs::create_dir_all(&boot).unwrap();
        fs::write(boot.join("WinLoad.efi"), b"0123456789").unwrap();
        dir
    }

    #[test]
    fn resolves_without_regard_to_case() {
        let dir = sample_dir();
        let mut target = DirTarget::new(dir.path());
        assert_eq!(target.root(), dir.path());

        for path in [
            r"windows\System32\Boot\WinLoad.efi",
            r"Windows\System32\BOOT\winload.efi",
            "WINDOWS/SYSTEM32/boot/WINLOAD.EFI",
            r"Windows\\System32\.\boot\winload.efi",
        ] {
            assert!(target.exists(path).unwrap(), "{path}");
            assert_eq!(target.read(path).unwrap(), b"0123456789", "{path}");
            assert_eq!(
                target.digest(path).unwrap(),
                FileDigest::of(b"0123456789"),
                "{path}"
            );
        }

        // The resolved path is the one that exists on a case-sensitive file system.
        let resolved = target
            .resolve(r"WINDOWS\system32\BOOT\winload.EFI")
            .unwrap()
            .unwrap();
        assert_eq!(fs::read(resolved).unwrap(), b"0123456789");
    }

    #[test]
    fn reports_missing_files() {
        let dir = sample_dir();
        let mut target = DirTarget::new(dir.path());

        for path in [
            r"Windows\System32\Boot\other.efi",
            r"Windows\Missing\winload.efi",
            // A file in the place of a directory.
            r"Windows\System32\Boot\winload.efi\file",
        ] {
            assert!(!target.exists(path).unwrap(), "{path}");
            assert!(
                matches!(target.read(path), Err(Error::FileNotFound(name)) if name == path),
                "{path}"
            );
            assert!(
                matches!(target.write_at(path, 0, b"x"), Err(Error::FileNotFound(_))),
                "{path}"
            );
        }

        // A directory is not a file.
        assert!(!target.exists(r"Windows\System32\Boot").unwrap());
        assert!(matches!(
            target.read(r"Windows\System32\Boot"),
            Err(Error::Io { .. })
        ));

        // A root that does not exist.
        let mut nowhere = DirTarget::new(dir.path().join("nowhere"));
        assert!(!nowhere.exists("file").unwrap());
        assert!(matches!(nowhere.read("file"), Err(Error::FileNotFound(_))));
    }

    #[test]
    fn refuses_to_leave_the_root() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("outside.bin"), b"outside").unwrap();
        let root = dir.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("inside.bin"), b"inside").unwrap();
        let mut target = DirTarget::new(&root);

        let outside = dir.path().join("outside.bin");
        let absolute = outside.to_str().unwrap();
        for path in [
            r"..\outside.bin",
            "../outside.bin",
            r"sub\..\..\outside.bin",
            absolute,
        ] {
            assert!(
                matches!(target.exists(path), Err(Error::InvalidPath { .. })),
                "{path}"
            );
            assert!(
                matches!(target.read(path), Err(Error::InvalidPath { .. })),
                "{path}"
            );
            assert!(
                matches!(
                    target.write_at(path, 0, b"X"),
                    Err(Error::InvalidPath { .. })
                ),
                "{path}"
            );
            assert!(
                matches!(target.resolve(path), Err(Error::InvalidPath { .. })),
                "{path}"
            );
        }
        assert_eq!(fs::read(&outside).unwrap(), b"outside");
        assert_eq!(target.read("inside.bin").unwrap(), b"inside");
    }

    #[test]
    fn writes_inside_the_file_only() {
        let dir = sample_dir();
        let mut target = DirTarget::new(dir.path());
        let path = r"Windows\System32\BOOT\winload.efi";

        target.write_at(path, 2, b"AB").unwrap();
        target.write_at(path, 9, b"Z").unwrap();
        target.write_at(path, 10, b"").unwrap();
        assert_eq!(target.read(path).unwrap(), b"01AB45678Z");

        for (offset, bytes) in [(9, &b"XY"[..]), (10, b"X"), (11, b""), (u64::MAX, b"X")] {
            match target.write_at(path, offset, bytes) {
                Err(Error::OutOfBounds {
                    offset: at,
                    len,
                    size,
                    ..
                }) => {
                    assert_eq!((at, len, size), (offset, bytes.len(), 10));
                }
                other => panic!("expected an out of bounds error, got {other:?}"),
            }
        }
        assert_eq!(target.read(path).unwrap(), b"01AB45678Z");
    }

    #[test]
    fn refuses_an_ambiguous_match() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("File.bin"), b"upper").unwrap();
        fs::write(dir.path().join("file.bin"), b"lower").unwrap();
        // Only a case-sensitive file system keeps both.
        if fs::read_dir(dir.path()).unwrap().count() != 2 {
            return;
        }

        let mut target = DirTarget::new(dir.path());
        // An exact match wins.
        assert_eq!(target.read("File.bin").unwrap(), b"upper");
        assert_eq!(target.read("file.bin").unwrap(), b"lower");
        assert!(matches!(
            target.read("FILE.BIN"),
            Err(Error::AmbiguousPath(_))
        ));
        assert!(matches!(
            target.write_at("FILE.BIN", 0, b"X"),
            Err(Error::AmbiguousPath(_))
        ));
    }

    #[cfg(windows)]
    #[test]
    fn a_bare_drive_is_its_root_directory() {
        assert_eq!(DirTarget::new("E:").root(), Path::new(r"E:\"));
        assert_eq!(DirTarget::new(r"E:\").root(), Path::new(r"E:\"));
        assert_eq!(DirTarget::new(r"E:\EFIESP").root(), Path::new(r"E:\EFIESP"));
        assert_eq!(DirTarget::new("relative").root(), Path::new("relative"));
    }
}
