//! Commands that read UEFI images.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use wpi_ffu::Ffu;
use wpi_uefi::{EfiFile, Uefi};

use crate::CliResult;

/// File names that Windows takes for a device, whatever the extension is.
const DEVICE_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// One folder or file name out of a name in the image, made safe to create.
/// Empty when nothing usable is left, as for `.` and `..`.
fn safe_component(part: &str) -> String {
    let cleaned: String = part
        .chars()
        .map(|c| {
            if c.is_control() || r#":*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Windows drops dots and spaces at the end of a name, which is also what
    // turns "." and ".." into nothing here.
    let cleaned = cleaned.trim_end_matches(['.', ' ']).trim_start_matches(' ');
    let stem = cleaned.split('.').next().unwrap_or_default();
    if DEVICE_NAMES
        .iter()
        .any(|device| device.eq_ignore_ascii_case(stem))
    {
        format!("_{cleaned}")
    } else {
        cleaned.to_owned()
    }
}

/// Where an EFI file of the volume is written, relative to the destination:
/// its name or else its GUID, with an extension for its type when the name
/// has none.
///
/// Some files have a folder in their name, such as
/// `WA\SecureBootDebugPolicy.p7b`, and are written into that folder. The name
/// comes out of the firmware image, and the original tool joins it to the
/// destination as it is, so a name with `..` in it, or an absolute one, would
/// be written outside of the destination. Here the name is taken apart at the
/// path separators and only plain folder and file names are kept.
fn relative_path(file: &EfiFile) -> Vec<String> {
    let mut parts: Vec<String> = file
        .name
        .as_deref()
        .unwrap_or_default()
        .split(['/', '\\'])
        .map(safe_component)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() {
        parts.push(file.guid.to_string());
    }

    if !parts.iter().any(|part| part.contains('.')) {
        let extension = match file.file_type {
            5 | 7 => ".dll",
            9 => ".exe",
            _ => ".bin",
        };
        if let Some(last) = parts.last_mut() {
            last.push_str(extension);
        }
    }
    parts
}

/// `dump-uefi`: writes every EFI file of a UEFI image to a folder.
pub fn dump(source: &Path, destination: &Path) -> CliResult {
    let image = if wpi_ffu::is_ffu(source)? {
        Ffu::open(source)?.get_partition("UEFI")?
    } else {
        fs::read(source)?
    };
    let uefi = Uefi::parse(&image)?;
    fs::create_dir_all(destination)?;

    let mut guids = HashSet::new();
    let mut names = HashSet::new();
    for file in uefi.files() {
        // A lookup by GUID gives the first file with that GUID, so a second
        // one would only be the same content again.
        if !guids.insert(file.guid) {
            continue;
        }
        let Some(content) = uefi.file_by_guid(file.guid)? else {
            continue;
        };

        // Two files can have the same name. The original tool lets the later
        // one overwrite the earlier one; here it gets its GUID in the name.
        let mut parts = relative_path(file);
        if !names.insert(parts.join("/").to_lowercase())
            && let Some(last) = parts.last_mut()
        {
            *last = format!("{}-{last}", file.guid);
            names.insert(parts.join("/").to_lowercase());
        }

        let target: PathBuf = parts
            .iter()
            .fold(destination.to_owned(), |path, part| path.join(part));
        if let Some(folder) = target.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(&target, content)?;
        println!("{}", parts.join("/"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use wpi_bytes::Guid;

    use super::*;

    fn path(name: Option<&str>, file_type: u8) -> String {
        let file = EfiFile {
            guid: Guid::from_bytes([0x11; 16]),
            name: name.map(str::to_owned),
            file_type,
            size: 0,
            file_offset: 0,
            section_offset: 0,
            binary_offset: 0,
        };
        relative_path(&file).join("/")
    }

    #[test]
    fn extension_follows_the_file_type() {
        assert_eq!(path(Some("SecurityDxe"), 7), "SecurityDxe.dll");
        assert_eq!(path(Some("DxeCore"), 5), "DxeCore.dll");
        assert_eq!(path(Some("BootMgrApp"), 9), "BootMgrApp.exe");
        assert_eq!(path(Some("Logo"), 2), "Logo.bin");
        assert_eq!(path(Some("logo.bmp"), 2), "logo.bmp");
    }

    #[test]
    fn a_folder_in_the_name_is_kept() {
        assert_eq!(
            path(Some(r"WA\SecureBootDebugPolicy.p7b"), 2),
            "WA/SecureBootDebugPolicy.p7b"
        );
        assert_eq!(path(Some("a/b/c"), 9), "a/b/c.exe");
    }

    #[test]
    fn a_file_without_name_is_called_by_its_guid() {
        assert_eq!(path(None, 2), "11111111-1111-1111-1111-111111111111.bin");
        assert_eq!(
            path(Some(" .. "), 7),
            "11111111-1111-1111-1111-111111111111.dll"
        );
        assert_eq!(
            path(Some(r"..\/"), 7),
            "11111111-1111-1111-1111-111111111111.dll"
        );
    }

    #[test]
    fn a_name_cannot_leave_the_destination() {
        assert_eq!(path(Some(r"..\..\evil"), 9), "evil.exe");
        assert_eq!(path(Some("/etc/passwd"), 2), "etc/passwd.bin");
        assert_eq!(path(Some(r"C:\Windows\evil.exe"), 9), "C_/Windows/evil.exe");
        assert_eq!(path(Some(r"\\server\share\x"), 2), "server/share/x.bin");
        assert_eq!(path(Some("a\u{0}b\nc"), 2), "a_b_c.bin");
        assert_eq!(path(Some(r"sub\.. \x"), 2), "sub/x.bin");
        assert_eq!(path(Some("NUL"), 2), "_NUL.bin");
        assert_eq!(path(Some(r"dir\com1.txt"), 2), "dir/_com1.txt");

        for name in [r"..\x", "../x", r"a\..\b", "..", ".", r"...\x", "x/. ./y"] {
            let made = path(Some(name), 2);
            assert!(
                made.split('/')
                    .all(|part| !part.is_empty() && part != "." && part != ".."),
                "{made}"
            );
            assert!(!made.contains(['\\', ':']), "{made}");
        }
    }
}
