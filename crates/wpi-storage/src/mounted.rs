//! Volumes of the phone that the operating system has mounted.
//!
//! This is the way of the C#: Windows gives MainOS a drive letter, shows
//! EFIESP and Data as folders on it, and the files are patched through the
//! file system of Windows.

use std::io;
use std::path::{Path, PathBuf};

use wpi_patch::DirTarget;

use crate::{Error, Result};

/// The folders in the root of MainOS that tell it apart from other volumes:
/// the Windows folder, and the folders that the other partitions of the
/// phone are mounted on.
const MAIN_OS_FOLDERS: [&str; 4] = ["Windows", "EFIESP", "DPP", "Data"];

/// `FVE_E_LOCKED_VOLUME`: the error of Windows for a volume that is locked
/// by BitLocker. .NET shows the same failure as 0x80370000 in some versions,
/// and the C# `IsLockedByBitLocker` checks for both.
const LOCKED_VOLUME_ERRORS: [u32; 2] = [0x8031_0000, 0x8037_0000];

/// Returns whether the error of an attempt to list a folder says that its
/// volume is locked by BitLocker.
fn is_locked_volume_error(error: &io::Error) -> bool {
    error
        .raw_os_error()
        .is_some_and(|code| LOCKED_VOLUME_ERRORS.contains(&(code as u32)))
}

/// Returns whether the mounted volume at `root` is locked by BitLocker: the
/// `IsLockedByBitLocker` of the C#.
///
/// The root folder is listed, and the error of Windows for a locked volume
/// means yes. Every other outcome means no, also a folder that does not
/// exist or may not be read, as in the C#. On other systems than Windows the
/// answer is always no: look at the boot sector of the partition instead,
/// with [`MassStorage::volume_kind`](crate::MassStorage::volume_kind).
pub fn is_locked_by_bitlocker(root: impl AsRef<Path>) -> bool {
    match std::fs::read_dir(root.as_ref()) {
        Ok(_) => false,
        Err(error) => is_locked_volume_error(&error),
    }
}

/// Returns whether a folder looks like the root of the MainOS volume of a
/// phone: it has all of the folders `Windows`, `EFIESP`, `DPP` and `Data`.
pub fn looks_like_main_os(root: impl AsRef<Path>) -> bool {
    let root = root.as_ref();
    MAIN_OS_FOLDERS
        .iter()
        .all(|folder| root.join(folder).is_dir())
}

/// Finds the mounted MainOS volume among folders: drive letters like `E:\`
/// on Windows, or mount points on other systems.
///
/// The C# asks WMI for the drive letter of the phone. Without a platform API
/// the caller lists the candidates, and this picks the one that
/// [`looks_like_main_os`]. Returns `None` when none or more than one does.
pub fn find_mounted_main_os<P: AsRef<Path>>(roots: impl IntoIterator<Item = P>) -> Option<PathBuf> {
    let mut found = None;
    for root in roots {
        if looks_like_main_os(&root) {
            if found.is_some() {
                return None;
            }
            found = Some(root.as_ref().to_owned());
        }
    }
    found
}

/// The drive letters that Windows can give a volume, as root folders:
/// `D:\` to `Z:\`. For [`find_mounted_main_os`].
pub fn windows_drive_roots() -> Vec<PathBuf> {
    ('D'..='Z')
        .map(|letter| PathBuf::from(format!("{letter}:\\")))
        .collect()
}

/// A mounted volume of the phone as a patch target: `E:\` for MainOS, and
/// `E:\EFIESP` for the EFIESP partition that Windows mounts there.
///
/// Fails with [`Error::BitLocker`] when the volume is locked by BitLocker,
/// and with [`Error::File`] when the folder cannot be listed.
///
/// # What is missing on Windows
///
/// The system files of the phone belong to TrustedInstaller, and
/// administrators may not write them. The C# `FilePatcher` enables the
/// restore privilege, takes ownership of the file, grants itself full
/// control, patches, and puts the original security descriptor back. This
/// target does none of that: a write to such a file fails with an error of
/// the kind `PermissionDenied`.
///
/// The calls for it are in `advapi32` and need `unsafe`, which this
/// workspace forbids. A [`PatchTarget`](wpi_patch::PatchTarget) that wraps
/// this one can do the same in `start_patching` and `finish_patching` by
/// running the tools of Windows: `icacls /save` to keep the access control
/// list, `takeown` and `icacls /grant` before the writes, and
/// `icacls /setowner` and `icacls /restore` after them. That has not been
/// written or tried.
///
/// On Linux and macOS a mounted NTFS volume has no such rights, and this
/// target works as it is when the volume is mounted for writing.
pub fn mounted_target(root: impl Into<PathBuf>) -> Result<DirTarget> {
    let target = DirTarget::new(root);
    match std::fs::read_dir(target.root()) {
        Ok(_) => Ok(target),
        Err(error) if is_locked_volume_error(&error) => Err(Error::BitLocker),
        Err(error) => Err(Error::file(target.root(), error)),
    }
}

#[cfg(test)]
mod tests {
    use wpi_patch::PatchTarget;

    use super::*;

    #[test]
    fn the_errors_of_a_locked_volume_are_known() {
        // The codes as Windows returns them: negative 32-bit numbers.
        for code in [0x8031_0000u32, 0x8037_0000] {
            let error = io::Error::from_raw_os_error(code as i32);
            assert!(is_locked_volume_error(&error), "{code:#x}");
        }
        // Access denied, not found, and an error without a code.
        for code in [5, 2, 3, 21, 0x8031_0001u32 as i32] {
            assert!(!is_locked_volume_error(&io::Error::from_raw_os_error(code)));
        }
        assert!(!is_locked_volume_error(&io::Error::other("no code")));
    }

    #[test]
    fn a_folder_that_can_be_listed_is_not_locked() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_locked_by_bitlocker(dir.path()));
        // As in the C#, what cannot be told is not locked.
        assert!(!is_locked_by_bitlocker(dir.path().join("missing")));
    }

    #[test]
    fn main_os_is_known_by_its_folders() {
        let dir = tempfile::tempdir().unwrap();
        let main_os = dir.path().join("e");
        for folder in ["Windows", "EFIESP", "DPP", "Data", "Program Files"] {
            std::fs::create_dir_all(main_os.join(folder)).unwrap();
        }
        // The Data partition has other folders, and a PC has only Windows.
        let data = dir.path().join("f");
        std::fs::create_dir_all(data.join("Users")).unwrap();
        let pc = dir.path().join("c");
        std::fs::create_dir_all(pc.join("Windows")).unwrap();
        // A file is not a folder.
        let fake = dir.path().join("g");
        for folder in ["Windows", "EFIESP", "DPP"] {
            std::fs::create_dir_all(fake.join(folder)).unwrap();
        }
        std::fs::write(fake.join("Data"), b"").unwrap();

        assert!(looks_like_main_os(&main_os));
        for other in [&data, &pc, &fake, &dir.path().join("missing")] {
            assert!(!looks_like_main_os(other));
        }

        let roots = [&pc, &data, &main_os, &fake];
        assert_eq!(find_mounted_main_os(roots), Some(main_os.clone()));
        assert_eq!(find_mounted_main_os([&pc, &data]), None);
        assert_eq!(find_mounted_main_os(Vec::<PathBuf>::new()), None);

        // Two phones: nothing is guessed.
        let second = dir.path().join("h");
        for folder in MAIN_OS_FOLDERS {
            std::fs::create_dir_all(second.join(folder)).unwrap();
        }
        assert_eq!(find_mounted_main_os([&main_os, &second]), None);
    }

    #[test]
    fn drive_roots_start_after_the_system_drive() {
        let roots = windows_drive_roots();
        assert_eq!(roots.len(), 23);
        assert_eq!(roots[0], PathBuf::from("D:\\"));
        assert_eq!(roots[22], PathBuf::from("Z:\\"));
    }

    #[test]
    fn a_mounted_folder_is_patched_like_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        let boot = dir
            .path()
            .join("EFIESP")
            .join("Windows")
            .join("System32")
            .join("Boot");
        std::fs::create_dir_all(&boot).unwrap();
        std::fs::write(boot.join("mobilestartup.efi"), [0x11u8; 0x100]).unwrap();

        let mut target = mounted_target(dir.path().join("EFIESP")).unwrap();
        let path = r"Windows\System32\BOOT\mobilestartup.efi";
        assert!(target.exists(path).unwrap());
        target.write_at(path, 0x10, &[0x22; 4]).unwrap();
        let content = target.read(path).unwrap();
        assert_eq!(content[0x0F..0x15], [0x11, 0x22, 0x22, 0x22, 0x22, 0x11]);

        assert!(matches!(
            mounted_target(dir.path().join("missing")),
            Err(Error::File { .. })
        ));
    }
}
