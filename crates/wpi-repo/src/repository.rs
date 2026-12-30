//! The settings file together with the operations that change it.
//!
//! [`Repository`] does what the commands and screens of the C# app do with
//! the settings: every operation that changes something writes the file,
//! and an operation that changes nothing leaves the file alone.

use std::path::{Path, PathBuf};

use wpi_ffu::Ffu;
use wpi_qcom_image::QualcommPartition;

use crate::config::{Change, Config, FfuEntry};
use crate::emergency::{self, EmergencyImport};
use crate::profile::FlashSettings;
use crate::profiles::{self, ImportResult};
use crate::{Error, Result};

/// What an FFU image says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfuIdentity {
    /// The platform ID from the header of the image.
    pub platform_id: String,
    /// The firmware version from the PLAT partition, when there is one.
    pub firmware_version: Option<String>,
    /// The version of the OS, from a boot file on the EFIESP partition.
    pub os_version: String,
}

/// Reads from an FFU image what the repository stores about it. A partial
/// download of an image is read as well.
pub fn identify_ffu(path: &str) -> Result<FfuIdentity> {
    let failed = |source| Error::Ffu {
        path: path.to_owned(),
        source,
    };
    let mut ffu = Ffu::open(path).map_err(failed)?;
    Ok(FfuIdentity {
        platform_id: ffu.platform_id().to_owned(),
        firmware_version: ffu.firmware_version().map_err(failed)?,
        os_version: ffu.os_version().map_err(failed)?.to_string(),
    })
}

/// The FFU images in `folder`, where the Windows Device Recovery Tool keeps
/// them in a folder per product type
/// ([`Locations::wdrt_ffu_folder`](crate::Locations::wdrt_ffu_folder)). An
/// image that cannot be read, such as an unfinished download, is left out.
pub fn wdrt_ffus(folder: &Path) -> Vec<FfuEntry> {
    let entries = |folder: &Path| {
        std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
    };
    let mut paths: Vec<PathBuf> = entries(folder)
        .flat_map(|product| entries(&product))
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("ffu"))
        })
        .collect();
    // The names hold the firmware version: the newest of a product is first.
    paths.sort_by(|a, b| b.cmp(a));
    paths
        .iter()
        .filter_map(|path| {
            let path = path.to_str()?;
            let identity = identify_ffu(path).ok()?;
            Some(FfuEntry {
                platform_id: Some(identity.platform_id),
                firmware_version: identity.firmware_version,
                os_version: Some(identity.os_version),
                path: Some(path.to_owned()),
            })
        })
        .collect()
}

/// The root key hash of a programmer: SHA-256 of the root certificate it is
/// signed with. `None` when the file has no certificates.
///
/// The whole file is read into memory, as the C# app does it.
pub fn programmer_root_key_hash(path: &str) -> Result<Option<Vec<u8>>> {
    let bytes = std::fs::read(path).map_err(|source| Error::io(path, source))?;
    let programmer = QualcommPartition::from_vec(bytes, 0).map_err(|source| Error::Programmer {
        path: path.to_owned(),
        source,
    })?;
    Ok(programmer.root_key_hash.map(|hash| hash.to_vec()))
}

/// The settings of the app, and the file they are kept in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    path: PathBuf,
    config: Config,
}

impl Repository {
    /// Reads the settings file at `path`. When there is no such file the
    /// settings are empty; the file is made when something is saved.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let config = Config::load(&path)?;
        Ok(Self { path, config })
    }

    /// Where the settings file is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The settings.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The settings, to change them by hand. Call [`Self::save`] afterwards.
    pub fn config_mut(&mut self) -> &mut Config {
        &mut self.config
    }

    /// Writes the settings file.
    pub fn save(&self) -> Result<()> {
        self.config.save(&self.path)
    }

    fn save_change(&self, change: Change) -> Result<Change> {
        if change.changed() {
            self.save()?;
        }
        Ok(change)
    }

    /// Saves the settings that got through on a phone. See
    /// [`Config::set_profile`]. The file is written in any case.
    pub fn set_profile(
        &mut self,
        phone_type: Option<&str>,
        platform_id: Option<&str>,
        product_code: Option<&str>,
        phone_firmware: Option<&str>,
        ffu_firmware: Option<&str>,
        settings: FlashSettings,
    ) -> Result<()> {
        self.config.set_profile(
            phone_type,
            platform_id,
            product_code,
            phone_firmware,
            ffu_firmware,
            settings,
        );
        self.save()
    }

    /// Adds an FFU image: reads its platform ID, firmware version and OS
    /// version from the file and stores them with its path.
    ///
    /// The C# app only logs it when the file cannot be read. Here that is an
    /// error.
    pub fn add_ffu(&mut self, path: &str) -> Result<Change> {
        let identity = identify_ffu(path)?;
        self.add_ffu_entry(
            path,
            Some(&identity.platform_id),
            identity.firmware_version.as_deref(),
            Some(&identity.os_version),
        )
    }

    /// Adds an FFU image whose values are known. See [`Config::add_ffu`].
    pub fn add_ffu_entry(
        &mut self,
        path: &str,
        platform_id: Option<&str>,
        firmware_version: Option<&str>,
        os_version: Option<&str>,
    ) -> Result<Change> {
        let change = self
            .config
            .add_ffu(path, platform_id, firmware_version, os_version);
        self.save_change(change)
    }

    /// Removes every FFU image with this path.
    pub fn remove_ffu(&mut self, path: &str) -> Result<Change> {
        let change = self.config.remove_ffu(path);
        self.save_change(change)
    }

    /// Adds a secure WIM file.
    pub fn add_sec_wim(&mut self, path: &str, firmware_version: Option<&str>) -> Result<Change> {
        let change = self.config.add_sec_wim(path, firmware_version);
        self.save_change(change)
    }

    /// Removes every secure WIM file with this path.
    pub fn remove_sec_wim(&mut self, path: &str) -> Result<Change> {
        let change = self.config.remove_sec_wim(path);
        self.save_change(change)
    }

    /// Adds the emergency files of a product type. The root key hash is read
    /// from the programmer; when that fails, nothing is added. A programmer
    /// without certificates is added without a hash. See
    /// [`Config::add_emergency`].
    pub fn add_emergency(
        &mut self,
        phone_type: Option<&str>,
        programmer_path: &str,
        payload_path: Option<&str>,
    ) -> Result<Change> {
        let change =
            self.config
                .add_emergency(phone_type, programmer_path, payload_path, || {
                    programmer_root_key_hash(programmer_path)
                })?;
        self.save_change(change)
    }

    /// Removes every entry with this programmer.
    pub fn remove_emergency(&mut self, programmer_path: &str) -> Result<Change> {
        let change = self.config.remove_emergency(programmer_path);
        self.save_change(change)
    }

    /// Registers the emergency files that are found in a folder and below
    /// it. See [`emergency::import_folder`].
    pub fn import_emergency(&mut self, root: &str) -> Result<EmergencyImport> {
        let import = emergency::import_folder(&mut self.config, root)?;
        if import.changed() {
            self.save()?;
        }
        Ok(import)
    }

    /// Adds the flashing profiles of a file to the saved ones. See
    /// [`profiles::import`].
    pub fn import_profiles(&mut self, path: impl AsRef<Path>) -> Result<ImportResult> {
        let result = profiles::import(&mut self.config, path)?;
        if result.added > 0 {
            self.save()?;
        }
        Ok(result)
    }

    /// Writes the saved flashing profiles to a file. Returns how many. See
    /// [`profiles::export`].
    pub fn export_profiles(&self, path: impl AsRef<Path>) -> Result<usize> {
        profiles::export(&self.config, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file that passes for a signed programmer: an empty header, followed
    /// by the start of a certificate.
    pub(crate) fn signed_programmer() -> Vec<u8> {
        let mut bytes = vec![0u8; 0x28];
        bytes.extend_from_slice(&[0x30, 0x82, 0x00, 0x04, 0x30, 0x82, 0xAA, 0xBB]);
        bytes
    }

    fn text(path: &Path) -> &str {
        path.to_str().unwrap()
    }

    #[test]
    fn the_file_is_written_when_something_changes() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("WPInternals").join("WPInternals.config");
        let mut repository = Repository::open(&path).unwrap();
        assert_eq!(repository.config(), &Config::default());
        assert!(!path.exists());

        // Nothing to remove: nothing is written.
        assert!(!repository.remove_ffu("x.ffu").unwrap().changed());
        assert!(!path.exists());

        assert!(
            repository
                .add_ffu_entry("x.ffu", Some("P"), None, None)
                .unwrap()
                .changed()
        );
        assert_eq!(&Repository::open(&path).unwrap(), &repository);
        let written = std::fs::metadata(&path).unwrap().modified().unwrap();

        assert!(
            !repository
                .add_ffu_entry("X.FFU", Some("P"), None, None)
                .unwrap()
                .changed()
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            written
        );

        repository.add_sec_wim("a.secwim", Some("1")).unwrap();
        repository.remove_sec_wim("a.secwim").unwrap();
        repository.remove_ffu("x.ffu").unwrap();
        repository
            .set_profile(
                Some("RM-1"),
                Some("P.1"),
                None,
                Some("1"),
                Some("2"),
                FlashSettings::default(),
            )
            .unwrap();
        let reopened = Repository::open(&path).unwrap();
        assert_eq!(reopened.config().flash_profiles.len(), 1);
        assert!(reopened.config().ffu_repository.is_empty());
        assert_eq!(reopened.path(), path);
    }

    #[test]
    fn emergency_files_get_their_hash_from_the_programmer() {
        let folder = tempfile::tempdir().unwrap();
        let programmer = folder.path().join("a.ede");
        std::fs::write(&programmer, signed_programmer()).unwrap();
        let unsigned = folder.path().join("b.ede");
        std::fs::write(&unsigned, vec![0u8; 0x1000]).unwrap();
        let cut_short = folder.path().join("c.ede");
        std::fs::write(&cut_short, [1, 2, 3]).unwrap();

        let mut repository = Repository::open(folder.path().join("config.xml")).unwrap();
        repository
            .add_emergency(Some("RM-1"), text(&programmer), None)
            .unwrap();
        repository
            .add_emergency(Some("RM-2"), text(&unsigned), None)
            .unwrap();
        let entries = &repository.config().emergency_repository;
        assert_eq!(entries[0].root_key_hash.as_ref().map(Vec::len), Some(32));
        assert_eq!(entries[1].root_key_hash, None);
        assert_eq!(
            programmer_root_key_hash(text(&programmer)).unwrap(),
            entries[0].root_key_hash
        );

        // A file that cannot be a programmer, and one that is not there.
        assert!(matches!(
            repository.add_emergency(Some("RM-3"), text(&cut_short), None),
            Err(Error::Programmer { .. })
        ));
        let missing = folder.path().join("missing.ede");
        assert!(matches!(
            repository.add_emergency(Some("RM-3"), text(&missing), None),
            Err(Error::Io { .. })
        ));
        assert_eq!(repository.config().emergency_repository.len(), 2);

        assert!(
            repository
                .remove_emergency(text(&programmer))
                .unwrap()
                .changed()
        );
        let reopened = Repository::open(repository.path()).unwrap();
        assert_eq!(reopened.config().emergency_repository.len(), 1);
    }

    #[test]
    fn a_file_that_is_not_an_ffu_is_not_added() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("not.ffu");
        std::fs::write(&file, b"not an FFU image").unwrap();
        let mut repository = Repository::open(folder.path().join("config.xml")).unwrap();
        assert!(matches!(
            repository.add_ffu(text(&file)),
            Err(Error::Ffu { .. })
        ));
        assert!(matches!(
            repository.add_ffu(text(&folder.path().join("missing.ffu"))),
            Err(Error::Ffu { .. })
        ));
        assert!(repository.config().ffu_repository.is_empty());
        assert!(!repository.path().exists());
    }

    #[test]
    fn profiles_go_out_and_come_back() {
        let folder = tempfile::tempdir().unwrap();
        let list = folder.path().join("profiles.xml");
        let settings = FlashSettings {
            fill_size: 0x40000,
            header_size: 0x60000,
            assume_image_header_falls_in_gap: true,
            allocate_async_buffers_on_phone: true,
        };
        let mut first = Repository::open(folder.path().join("first.config")).unwrap();
        first
            .set_profile(
                Some("RM-1"),
                Some("P.1"),
                Some("059X"),
                Some("1"),
                Some("2"),
                settings,
            )
            .unwrap();
        assert_eq!(first.export_profiles(&list).unwrap(), 1);

        let mut second = Repository::open(folder.path().join("second.config")).unwrap();
        assert_eq!(second.import_profiles(&list).unwrap().added, 1);
        let reopened = Repository::open(second.path()).unwrap();
        assert_eq!(reopened.config().flash_profiles[0].settings, settings);
        assert_eq!(reopened.config().flash_profiles[0].product_code, None);

        // Nothing new: the file is not written again.
        std::fs::remove_file(second.path()).unwrap();
        assert_eq!(second.import_profiles(&list).unwrap().already_known, 1);
        assert!(!second.path().exists());
    }

    #[test]
    fn emergency_files_are_imported_from_folders() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("root");
        let file = |relative: &str, content: &[u8]| {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        };
        let programmer = signed_programmer();
        // A folder as the care tools make it.
        file(
            "RM-1085/emergency_flash_config.xml",
            b"<c><first_boot_image programmer='true' image_path='MPRG8992_fh.ede'/><firehose_image image_path='RM1085_fh.edp'/></c>",
        );
        file("RM-1085/MPRG8992_fh.ede", &programmer);
        file("RM-1085/RM1085_fh.edp", b"payload");
        // A folder with just the two files, named after something else.
        file("unpacked/MPRG8974_fh.ede", &programmer);
        file("unpacked/RM1045_fh.edp", b"payload");
        // A programmer alone, in a folder that names the type.
        file("deep/er/rm-937/x.EDE", &programmer);
        // An older loader set, with and without a configuration file.
        file(
            "RM-820/emergency_flash_config.xml",
            b"<c><hex_flasher image_path='a.hex'/></c>",
        );
        file("RM-820/a.hex", b"");
        file("RM-821/b.hex", b"");
        file("RM-821/b.mbn", b"");
        // Things that cannot be imported.
        file(
            "RM-1000/emergency_flash_config.xml",
            b"<c><first_boot_image image_path='missing.ede'/></c>",
        );
        file("RM-1001/emergency_flash_config.xml", b"<c>");
        file("RM-1002/emergency_flash_config.xml", b"<c/>");
        file("RM-1003/one.ede", &programmer);
        file("RM-1003/two.ede", &programmer);
        file("RM-1004/unsigned.ede", &[0u8; 0x100]);
        file("no type/x.ede", &programmer);

        let mut repository = Repository::open(folder.path().join("config.xml")).unwrap();
        let import = repository.import_emergency(text(&root)).unwrap();
        assert_eq!(import.added_types, ["RM-1085", "RM-937", "RM-1045"]);
        assert_eq!(import.already_present, 0);
        assert_eq!(import.legacy_folders.len(), 2);
        let failed: Vec<&str> = import
            .failures
            .iter()
            .map(|failure| {
                failure
                    .source
                    .rsplit(['/', '\\'])
                    .find(|part| !part.ends_with(".xml"))
                    .unwrap()
            })
            .collect();
        assert_eq!(
            failed,
            [
                "RM-1000", "RM-1001", "RM-1002", "no type", "RM-1003", "RM-1004"
            ]
        );
        assert!(matches!(
            import.failures[0].error,
            emergency::SetError::ProgrammerNotFound(_)
        ));
        assert!(matches!(
            import.failures[1].error,
            emergency::SetError::Unreadable(_)
        ));
        assert!(matches!(
            import.failures[2].error,
            emergency::SetError::UnknownConfig(_)
        ));
        assert!(matches!(
            import.failures[3].error,
            emergency::SetError::UnknownProductType(_)
        ));
        assert!(matches!(
            import.failures[4].error,
            emergency::SetError::Ambiguous(_)
        ));
        assert!(matches!(
            import.failures[5].error,
            emergency::SetError::InvalidProgrammer(_)
        ));
        assert_eq!(import.total(), 11);
        assert_eq!(
            import.to_string(),
            "Added emergency files for 3 product types. 2 older loader sets (hex and mbn) skipped: select that folder as the loaders path when unlocking. 6 could not be imported, see the log."
        );

        // The stored paths start with the folder that was asked for.
        let reopened = Repository::open(repository.path()).unwrap();
        let entries = &reopened.config().emergency_repository;
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].phone_type.as_deref(), Some("RM-1085"));
        let stored = entries[0].programmer_path.as_deref().unwrap();
        assert!(stored.starts_with(text(&root)), "{stored}");
        assert!(stored.ends_with("MPRG8992_fh.ede"), "{stored}");
        assert!(
            entries[0]
                .payload_path
                .as_deref()
                .unwrap()
                .ends_with("RM1085_fh.edp")
        );
        assert_eq!(entries[1].payload_path, None);
        assert!(entries.iter().all(|entry| entry.programmer_exists()));

        // Again: everything is there already, and the file is left alone.
        std::fs::remove_file(repository.path()).unwrap();
        let again = repository.import_emergency(text(&root)).unwrap();
        assert!(again.added_types.is_empty());
        assert_eq!(again.already_present, 3);
        assert!(!again.changed());
        assert!(!repository.path().exists());

        assert!(matches!(
            repository.import_emergency(text(&root.join("missing"))),
            Err(Error::FolderNotFound(_))
        ));
        assert!(matches!(
            repository.import_emergency(""),
            Err(Error::FolderNotFound(_))
        ));
    }
}
