//! Where downloads go, and what happens to a file once it is there.
//!
//! Ported from `FFUDownloaded`, `EmergencyDownloaded` and `Sbl3Downloaded`
//! of `DownloadsViewModel.cs`, and from how it chooses the folder: the
//! download folder of the settings, with a folder per product type in it.

use std::fs::File;
use std::path::{Component, Path, PathBuf};

use wpi_repo::emergency::EmergencyImport;
use wpi_repo::settings::SettingsStore;
use wpi_repo::{Locations, Repository};

use crate::{Error, Result, safe_folder_name};

/// The text that the original shows when an emergency zip could not be
/// unpacked or imported.
pub const EMERGENCY_UNPACK_FAILED_TEXT: &str =
    "Error: The emergency files were downloaded, but could not be unpacked.";

/// The download folder: the one in the settings, or the default of the
/// system ([`Locations::default_download_folder`]).
pub fn download_folder(settings: &dyn SettingsStore, locations: &Locations) -> Result<PathBuf> {
    let default = locations.default_download_folder.to_string_lossy();
    Ok(PathBuf::from(wpi_repo::settings::download_folder(
        settings, &default,
    )?))
}

/// The folder for the files of a product type: a folder named after it in
/// `download_folder`. A product type that is not a plain folder name is
/// refused.
pub fn product_folder(download_folder: &Path, product_type: &str) -> Result<PathBuf> {
    Ok(download_folder.join(safe_folder_name(product_type)?))
}

fn path_text(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| Error::UnsafeName(path.to_string_lossy().into_owned()))
}

/// Adds a downloaded FFU image, complete or partial, to the repository and
/// returns the text that the original shows.
pub fn ffu_downloaded(repository: &mut Repository, path: &Path) -> Result<String> {
    repository.add_ffu(path_text(path)?)?;
    Ok(ffu_added_text(path))
}

/// The text that the original shows when a downloaded FFU image, complete
/// or partial, was added to the repository. For callers that keep the
/// repository in another way than [`Repository`] does.
pub fn ffu_added_text(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let partial = name
        .to_ascii_lowercase()
        .ends_with(wpi_ffu::partial::EXTENSION);
    if partial {
        format!(
            "\"{name}\" was added to the repository. It holds the part of the FFU-file that unlocking and Mass Storage mode need."
        )
    } else {
        format!("\"{name}\" was added to the repository.")
    }
}

/// The text that the original shows when a downloaded FFU image could not
/// be added.
pub fn ffu_not_added_text(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("Error: \"{name}\" was downloaded, but could not be added to the repository.")
}

/// LumiaDB packs the emergency files of a product type in one zip. It is
/// unpacked into the folder it is in, and that folder is imported.
pub fn emergency_downloaded(repository: &mut Repository, zip: &Path) -> Result<EmergencyImport> {
    let folder = zip.parent().unwrap_or(Path::new("."));
    unpack_zip(zip, folder)?;
    Ok(repository.import_emergency(path_text(folder)?)?)
}

/// There is no repository for an engineering SBL3; the unlock asks for the
/// file. This is the text that the original shows.
pub fn sbl3_downloaded_text(path: &Path) -> String {
    format!("Engineering SBL3 saved to {}", path.display())
}

/// Where an entry of an archive goes in `folder`, or `None` when its name
/// would land outside: an absolute path, a drive, `..`, or a character
/// that a file name cannot have.
pub fn entry_path(folder: &Path, name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.starts_with(['/', '\\']) || name.contains(['\0', ':']) {
        return None;
    }
    let mut path = folder.to_path_buf();
    let mut any = false;
    for part in name.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return None,
            part => {
                // Only a plain name may come through, on every system.
                let mut components = Path::new(part).components();
                if !matches!(components.next(), Some(Component::Normal(_)))
                    || components.next().is_some()
                {
                    return None;
                }
                path.push(part);
                any = true;
            }
        }
    }
    any.then_some(path)
}

/// Unpacks a zip into `folder`, overwriting what is there, as the original
/// does. The archive comes from the internet: when any entry would land
/// outside the folder, nothing is unpacked. Returns the files that were
/// written.
pub fn unpack_zip(zip: &Path, folder: &Path) -> Result<Vec<PathBuf>> {
    let file = File::open(zip).map_err(|source| Error::io(zip, source))?;
    let mut archive = zip::ZipArchive::new(file)?;

    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        let name = entry.name()?.into_owned();
        let target = entry_path(folder, &name).ok_or(Error::UnsafeName(name))?;
        entries.push((index, target, entry.is_dir()));
    }

    let mut written = Vec::new();
    for (index, target, is_dir) in entries {
        if is_dir {
            std::fs::create_dir_all(&target).map_err(|source| Error::io(&target, source))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|source| Error::io(parent, source))?;
        }
        let mut entry = archive.by_index(index)?;
        let mut out = File::create(&target).map_err(|source| Error::io(&target, source))?;
        std::io::copy(&mut entry, &mut out).map_err(|source| Error::io(&target, source))?;
        written.push(target);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn zip_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, data) in entries {
            if name.ends_with('/') {
                zip.add_directory(*name, options).unwrap();
            } else {
                zip.start_file(*name, options).unwrap();
                zip.write_all(data).unwrap();
            }
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn entry_paths_stay_in_the_folder() {
        let folder = Path::new("base");
        assert_eq!(
            entry_path(folder, "RM-1077/a.ede"),
            Some(folder.join("RM-1077").join("a.ede"))
        );
        assert_eq!(
            entry_path(folder, "a\\.\\b.edp"),
            Some(folder.join("a").join("b.edp"))
        );
        for bad in [
            "",
            "/",
            "./",
            "../a",
            "a/../../b",
            "a/..",
            "/etc/passwd",
            "\\a",
            "C:\\a",
            "C:a",
            "a\0b",
        ] {
            assert_eq!(entry_path(folder, bad), None, "{bad:?}");
        }
    }

    #[test]
    fn unpacks_and_refuses_entries_outside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("RM-0001");
        std::fs::create_dir_all(&folder).unwrap();

        let good = folder.join("RM-0001.zip");
        std::fs::write(
            &good,
            zip_with(&[
                ("sub/", b""),
                ("sub/MPRG.ede", b"programmer"),
                ("RM0001_fh.edp", b"payload"),
            ]),
        )
        .unwrap();
        std::fs::write(folder.join("RM0001_fh.edp"), b"old").unwrap();
        let written = unpack_zip(&good, &folder).unwrap();
        assert_eq!(written.len(), 2);
        assert_eq!(
            std::fs::read(folder.join("sub").join("MPRG.ede")).unwrap(),
            b"programmer"
        );
        assert_eq!(
            std::fs::read(folder.join("RM0001_fh.edp")).unwrap(),
            b"payload"
        );

        for evil in [
            "../evil.txt",
            "/abs.txt",
            "sub/../../evil.txt",
            "C:/evil.txt",
        ] {
            let bad = folder.join("bad.zip");
            std::fs::write(&bad, zip_with(&[("first.txt", b"x"), (evil, b"evil")])).unwrap();
            let error = unpack_zip(&bad, &folder).unwrap_err();
            assert!(
                matches!(&error, Error::UnsafeName(name) if name == evil),
                "{error}"
            );
            // Nothing at all was unpacked.
            assert!(!folder.join("first.txt").exists(), "{evil}");
            assert!(!dir.path().join("evil.txt").exists(), "{evil}");
        }
    }

    #[test]
    fn folders() {
        let base = Path::new("downloads");
        assert_eq!(
            product_folder(base, "RM-1077").unwrap(),
            base.join("RM-1077")
        );
        assert!(product_folder(base, "..").is_err());
        assert!(product_folder(base, "a/b").is_err());

        let locations = Locations {
            config_file: PathBuf::from("c"),
            settings_file: PathBuf::from("s"),
            default_download_folder: PathBuf::from("default"),
            wdrt_ffu_folder: None,
            wdrt_settings_folder: None,
        };
        let mut settings = wpi_repo::settings::MemorySettings::default();
        assert_eq!(
            download_folder(&settings, &locations).unwrap(),
            PathBuf::from("default")
        );
        settings.download_folder = Some("mine".to_owned());
        assert_eq!(
            download_folder(&settings, &locations).unwrap(),
            PathBuf::from("mine")
        );
    }

    #[test]
    fn texts() {
        assert_eq!(
            sbl3_downloaded_text(Path::new("x.bin")),
            "Engineering SBL3 saved to x.bin"
        );
        assert_eq!(
            ffu_not_added_text(&Path::new("d").join("a.ffu")),
            "Error: \"a.ffu\" was downloaded, but could not be added to the repository."
        );
        assert_eq!(
            ffu_added_text(&Path::new("d").join("a.ffu")),
            "\"a.ffu\" was added to the repository."
        );
        assert_eq!(
            ffu_added_text(&Path::new("d").join("a.FFUPART")),
            "\"a.FFUPART\" was added to the repository. It holds the part of the FFU-file that unlocking and Mass Storage mode need."
        );
    }

    #[test]
    fn a_file_that_is_not_an_ffu_is_not_added() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.ffu");
        std::fs::write(&file, b"not an image").unwrap();
        let mut repository = Repository::open(dir.path().join("config.xml")).unwrap();
        assert!(ffu_downloaded(&mut repository, &file).is_err());
        assert!(repository.config().ffu_repository.is_empty());
    }
}
