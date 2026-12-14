//! Where the custom flash finds what it needs from the settings of the app:
//! flashing profiles, the FFU image to borrow headers from, and the
//! emergency programmer.
//!
//! In the original all of this is `App.Config`. Here it is a trait, so that
//! tests keep it in memory ([`MemoryStore`]) and the app uses its settings
//! file ([`ConfigStore`], on top of the `wpi-repo` crate).

use std::path::{Path, PathBuf};

use wpi_customflash::v2::FlashProfile;
use wpi_repo::{Config, FlashSettings};

/// What identifies the settings that work on a phone: its firmware, and its
/// type and product code, which are only stored along.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhoneIdentity {
    /// The product type, like `RM-1045` (from the phone info application).
    pub phone_type: Option<String>,
    /// The platform ID the flash application reports.
    pub platform_id: Option<String>,
    /// The product code (from the phone info application).
    pub product_code: Option<String>,
    /// The firmware version of the phone.
    pub phone_firmware: Option<String>,
}

/// How an attempt of the older method went, for a service that collects
/// flashing profiles (`SharedFlashProfiles.Report` in the original).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptReport<'a> {
    /// The phone.
    pub phone: &'a PhoneIdentity,
    /// The firmware version of the FFU image that was borrowed from.
    pub ffu_firmware: Option<&'a str>,
    /// The settings that were tried.
    pub settings: FlashProfile,
    /// Whether they got the data written.
    pub succeeded: bool,
    /// How many payload steps went through (`DestinationChunkIndex`).
    pub chunks_done: u32,
    /// How many chunks there were to write.
    pub total_chunks: u64,
    /// Whether the settings came from the store ([`ProfileStore::profile`]).
    pub from_store: bool,
}

/// The settings of the app, as far as the custom flash uses them.
pub trait ProfileStore {
    /// The flashing profile for a phone and the firmware of an FFU image
    /// (`App.Config.GetProfile`, then `SharedFlashProfiles.Find`).
    fn profile(
        &mut self,
        phone: &PhoneIdentity,
        ffu_firmware: Option<&str>,
    ) -> Option<FlashProfile>;

    /// Remembers settings that worked (`App.Config.SetProfile`).
    fn save_profile(
        &mut self,
        phone: &PhoneIdentity,
        ffu_firmware: Option<&str>,
        settings: FlashProfile,
    );

    /// Hears how an attempt went (`SharedFlashProfiles.Report`). The default
    /// does nothing; nothing in this crate reaches the network.
    fn report(&mut self, report: &AttemptReport<'_>) {
        let _ = report;
    }

    /// The FFU image of the repository to borrow headers from, for a phone
    /// with this platform ID and firmware: of the images whose platform ID
    /// starts the one of the phone and whose file is there, the first one
    /// with a known profile, else the first.
    fn reference_ffu(
        &mut self,
        platform_id: &str,
        phone_firmware: Option<&str>,
    ) -> Option<PathBuf> {
        let _ = (platform_id, phone_firmware);
        None
    }

    /// The emergency programmer for a phone, by the hash of its root key
    /// and its product type (`GetProgrammerPath`).
    fn programmer(
        &mut self,
        root_key_hash: Option<&[u8]>,
        phone_type: Option<&str>,
    ) -> Option<PathBuf> {
        let _ = (root_key_hash, phone_type);
        None
    }

    /// The Test Mode package (Secure WIM) of the repository for a firmware
    /// version whose file is there (`SecWimRepository.Find(e =>
    /// e.FirmwareVersion == Firmware && e.Exists())`). The default knows
    /// none.
    fn test_mode_package(&mut self, firmware: Option<&str>) -> Option<PathBuf> {
        let _ = firmware;
        None
    }

    /// Adds a Test Mode package that the user chose to the repository
    /// (`AddSecWimToRepository`). The default forgets it.
    fn remember_test_mode_package(&mut self, path: &Path, firmware: Option<&str>) {
        let _ = (path, firmware);
    }

    /// The profile FFU image for an unlock or a relock: the first image of
    /// the repository whose platform ID starts the one of the phone and
    /// whose file is there (`FFURepository.Where(...).FirstOrDefault()` of
    /// the command line and the view models). The default knows none.
    fn profile_ffu(&mut self, platform_id: &str) -> Option<PathBuf> {
        let _ = platform_id;
        None
    }

    /// The donor FFU image: the first image of the repository whose OS
    /// version `supports` takes. The default knows none.
    fn donor_ffu(&mut self, supports: &dyn Fn(&str) -> bool) -> Option<PathBuf> {
        let _ = supports;
        None
    }

    /// Every FFU image of the repository whose platform ID starts the one
    /// of the phone, for the check whether one of them can bring the phone
    /// back. The default is the one of [`ProfileStore::profile_ffu`].
    fn ffus_for(&mut self, platform_id: &str) -> Vec<PathBuf> {
        self.profile_ffu(platform_id).into_iter().collect()
    }
}

/// A Test Mode package known to a [`MemoryStore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownTestModePackage {
    /// The firmware version it is for.
    pub firmware: Option<String>,
    /// Where it is.
    pub path: PathBuf,
}

/// A saved profile of a [`MemoryStore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedProfile {
    /// The phone.
    pub phone: PhoneIdentity,
    /// The firmware of the FFU image.
    pub ffu_firmware: Option<String>,
    /// The settings.
    pub settings: FlashProfile,
}

/// An FFU image known to a [`MemoryStore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownFfu {
    /// The start of the platform ID of the phones it is for.
    pub platform_id: String,
    /// Its firmware version.
    pub firmware: Option<String>,
    /// The version of the OS in it, like `10.0.10586.318`.
    pub os_version: Option<String>,
    /// Where it is.
    pub path: PathBuf,
}

/// A programmer known to a [`MemoryStore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownProgrammer {
    /// The hash of the root key it is signed for.
    pub root_key_hash: Option<Vec<u8>>,
    /// The product type it is for.
    pub phone_type: Option<String>,
    /// Where it is.
    pub path: PathBuf,
}

/// Settings kept in memory, for tests and for callers without a settings
/// file. Profiles match the way `wpi-repo` matches them: platform ID and
/// firmware versions without regard to case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryStore {
    /// The profiles, in the order they were saved.
    pub profiles: Vec<SavedProfile>,
    /// The FFU images.
    pub ffus: Vec<KnownFfu>,
    /// The programmers.
    pub programmers: Vec<KnownProgrammer>,
    /// Every report, in order.
    pub reports: Vec<(FlashProfile, bool, u32, u64)>,
    /// The Test Mode packages. Unlike the repository of the app, these are
    /// taken without a look whether their file is there.
    pub test_mode_packages: Vec<KnownTestModePackage>,
}

fn same(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, None) => true,
        _ => false,
    }
}

impl MemoryStore {
    fn position(&self, phone: &PhoneIdentity, ffu_firmware: Option<&str>) -> Option<usize> {
        self.profiles.iter().position(|saved| {
            same(
                saved.phone.platform_id.as_deref(),
                phone.platform_id.as_deref(),
            ) && same(
                saved.phone.phone_firmware.as_deref(),
                phone.phone_firmware.as_deref(),
            ) && (ffu_firmware.is_none() || same(saved.ffu_firmware.as_deref(), ffu_firmware))
        })
    }
}

impl ProfileStore for MemoryStore {
    fn profile(
        &mut self,
        phone: &PhoneIdentity,
        ffu_firmware: Option<&str>,
    ) -> Option<FlashProfile> {
        self.position(phone, ffu_firmware)
            .and_then(|index| self.profiles.get(index))
            .map(|saved| saved.settings)
    }

    fn save_profile(
        &mut self,
        phone: &PhoneIdentity,
        ffu_firmware: Option<&str>,
        settings: FlashProfile,
    ) {
        match self
            .position(phone, ffu_firmware)
            .and_then(|index| self.profiles.get_mut(index))
        {
            Some(saved) => saved.settings = settings,
            None => self.profiles.push(SavedProfile {
                phone: phone.clone(),
                ffu_firmware: ffu_firmware.map(str::to_owned),
                settings,
            }),
        }
    }

    fn report(&mut self, report: &AttemptReport<'_>) {
        self.reports.push((
            report.settings,
            report.succeeded,
            report.chunks_done,
            report.total_chunks,
        ));
    }

    fn reference_ffu(
        &mut self,
        platform_id: &str,
        phone_firmware: Option<&str>,
    ) -> Option<PathBuf> {
        let fitting: Vec<KnownFfu> = self
            .ffus
            .iter()
            .filter(|ffu| {
                platform_id
                    .get(..ffu.platform_id.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(&ffu.platform_id))
            })
            .cloned()
            .collect();
        let phone = PhoneIdentity {
            platform_id: Some(platform_id.to_owned()),
            phone_firmware: phone_firmware.map(str::to_owned),
            ..PhoneIdentity::default()
        };
        fitting
            .iter()
            .find(|ffu| self.position(&phone, ffu.firmware.as_deref()).is_some())
            .or(fitting.first())
            .map(|ffu| ffu.path.clone())
    }

    fn programmer(
        &mut self,
        root_key_hash: Option<&[u8]>,
        phone_type: Option<&str>,
    ) -> Option<PathBuf> {
        let with_hash: Vec<&KnownProgrammer> = self
            .programmers
            .iter()
            .filter(|known| known.root_key_hash.as_deref() == root_key_hash)
            .collect();
        let chosen = match with_hash.as_slice() {
            [] => self
                .programmers
                .iter()
                .find(|known| known.phone_type.as_deref() == phone_type),
            [only] => Some(*only),
            [first, ..] => with_hash
                .iter()
                .find(|known| known.phone_type.as_deref() == phone_type)
                .copied()
                .or(Some(*first)),
        };
        chosen.map(|known| known.path.clone())
    }

    fn test_mode_package(&mut self, firmware: Option<&str>) -> Option<PathBuf> {
        self.test_mode_packages
            .iter()
            .find(|known| known.firmware.as_deref() == firmware)
            .map(|known| known.path.clone())
    }

    fn remember_test_mode_package(&mut self, path: &Path, firmware: Option<&str>) {
        let known = KnownTestModePackage {
            firmware: firmware.map(str::to_owned),
            path: path.to_path_buf(),
        };
        if !self.test_mode_packages.contains(&known) {
            self.test_mode_packages.push(known);
        }
    }

    /// Unlike the repository of the app, the files are not looked at.
    fn profile_ffu(&mut self, platform_id: &str) -> Option<PathBuf> {
        self.ffus
            .iter()
            .find(|ffu| {
                platform_id
                    .get(..ffu.platform_id.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(&ffu.platform_id))
            })
            .map(|ffu| ffu.path.clone())
    }

    fn donor_ffu(&mut self, supports: &dyn Fn(&str) -> bool) -> Option<PathBuf> {
        self.ffus
            .iter()
            .find(|ffu| ffu.os_version.as_deref().is_some_and(supports))
            .map(|ffu| ffu.path.clone())
    }

    fn ffus_for(&mut self, platform_id: &str) -> Vec<PathBuf> {
        self.ffus
            .iter()
            .filter(|ffu| {
                platform_id
                    .get(..ffu.platform_id.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(&ffu.platform_id))
            })
            .map(|ffu| ffu.path.clone())
            .collect()
    }
}

/// The settings file of the app (`wpi-repo`), as a [`ProfileStore`].
///
/// A profile that worked is saved into the file at once, as the original
/// does; [`ConfigStore::last_save_error`] tells whether that failed. Without
/// a path nothing is written.
#[derive(Debug)]
pub struct ConfigStore {
    /// The settings.
    pub config: Config,
    path: Option<PathBuf>,
    last_save_error: Option<String>,
}

impl ConfigStore {
    /// Settings that are written to `path` when a profile is saved.
    pub fn new(config: Config, path: Option<&Path>) -> Self {
        ConfigStore {
            config,
            path: path.map(Path::to_path_buf),
            last_save_error: None,
        }
    }

    /// Why the last save of the settings file failed, if it did.
    pub fn last_save_error(&self) -> Option<&str> {
        self.last_save_error.as_deref()
    }
}

/// Converts between the two crates' types of the same four settings.
pub fn settings_of(profile: FlashProfile) -> FlashSettings {
    FlashSettings {
        fill_size: profile.fill_size,
        header_size: profile.header_size,
        assume_image_header_falls_in_gap: profile.assume_image_header_falls_in_gap,
        allocate_async_buffers_on_phone: profile.allocate_async_buffers_on_phone,
    }
}

/// See [`settings_of`].
pub fn profile_of(settings: FlashSettings) -> FlashProfile {
    FlashProfile {
        fill_size: settings.fill_size,
        header_size: settings.header_size,
        assume_image_header_falls_in_gap: settings.assume_image_header_falls_in_gap,
        allocate_async_buffers_on_phone: settings.allocate_async_buffers_on_phone,
    }
}

impl ProfileStore for ConfigStore {
    fn profile(
        &mut self,
        phone: &PhoneIdentity,
        ffu_firmware: Option<&str>,
    ) -> Option<FlashProfile> {
        self.config
            .profile(
                phone.platform_id.as_deref(),
                phone.phone_firmware.as_deref(),
                ffu_firmware,
            )
            .map(|profile| profile_of(profile.settings))
    }

    fn save_profile(
        &mut self,
        phone: &PhoneIdentity,
        ffu_firmware: Option<&str>,
        settings: FlashProfile,
    ) {
        self.config.set_profile(
            phone.phone_type.as_deref(),
            phone.platform_id.as_deref(),
            phone.product_code.as_deref(),
            phone.phone_firmware.as_deref(),
            ffu_firmware,
            settings_of(settings),
        );
        if let Some(path) = &self.path {
            self.last_save_error = self.config.save(path).err().map(|error| error.to_string());
        }
    }

    fn reference_ffu(
        &mut self,
        platform_id: &str,
        phone_firmware: Option<&str>,
    ) -> Option<PathBuf> {
        self.config
            .select_profile_ffu(platform_id, phone_firmware)
            .and_then(|entry| entry.path.as_deref())
            .map(PathBuf::from)
    }

    fn programmer(
        &mut self,
        root_key_hash: Option<&[u8]>,
        phone_type: Option<&str>,
    ) -> Option<PathBuf> {
        self.config
            .programmer_path(root_key_hash, phone_type)
            .map(PathBuf::from)
    }

    fn test_mode_package(&mut self, firmware: Option<&str>) -> Option<PathBuf> {
        self.config.sec_wim_path(firmware).map(PathBuf::from)
    }

    fn profile_ffu(&mut self, platform_id: &str) -> Option<PathBuf> {
        self.config
            .profile_ffus(platform_id)
            .first()
            .and_then(|entry| entry.path.as_deref())
            .map(PathBuf::from)
    }

    /// Unlike the original, an entry whose file is gone is passed over: the
    /// unlock would fail on it only after its first step.
    fn donor_ffu(&mut self, supports: &dyn Fn(&str) -> bool) -> Option<PathBuf> {
        self.config
            .donor_ffus(supports)
            .into_iter()
            .find(|entry| entry.exists())
            .and_then(|entry| entry.path.as_deref())
            .map(PathBuf::from)
    }

    fn ffus_for(&mut self, platform_id: &str) -> Vec<PathBuf> {
        self.config
            .profile_ffus(platform_id)
            .into_iter()
            .filter_map(|entry| entry.path.as_deref())
            .map(PathBuf::from)
            .collect()
    }

    /// Adds the package and saves the settings file at once, as the
    /// original does; [`ConfigStore::last_save_error`] tells whether that
    /// failed.
    fn remember_test_mode_package(&mut self, path: &Path, firmware: Option<&str>) {
        // A path that is not text cannot go into the settings file.
        let Some(text) = path.to_str() else {
            return;
        };
        let change = self.config.add_sec_wim(text, firmware);
        if matches!(change, wpi_repo::Change::SecWimAlreadyPresent) {
            return;
        }
        if let Some(path) = &self.path {
            self.last_save_error = self.config.save(path).err().map(|error| error.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(fill: u32) -> FlashProfile {
        FlashProfile {
            fill_size: fill,
            header_size: fill + 0x20000,
            assume_image_header_falls_in_gap: true,
            allocate_async_buffers_on_phone: false,
        }
    }

    fn phone() -> PhoneIdentity {
        PhoneIdentity {
            phone_type: Some("RM-1045".into()),
            platform_id: Some("Nokia.MSM8974.P6180.2.2".into()),
            product_code: Some("059V7G0".into()),
            phone_firmware: Some("02540.00019.14522.26003".into()),
        }
    }

    #[test]
    fn memory_store_finds_what_it_saved() {
        let mut store = MemoryStore::default();
        assert_eq!(store.profile(&phone(), Some("1.0")), None);
        store.save_profile(&phone(), Some("1.0"), settings(0x40000));
        let mut other_case = phone();
        other_case.platform_id = Some("NOKIA.msm8974.P6180.2.2".into());
        assert_eq!(
            store.profile(&other_case, Some("1.0")),
            Some(settings(0x40000))
        );
        assert_eq!(store.profile(&phone(), None), Some(settings(0x40000)));
        assert_eq!(store.profile(&phone(), Some("1.1")), None);
        store.save_profile(&phone(), Some("1.0"), settings(0x60000));
        assert_eq!(store.profiles.len(), 1);
        assert_eq!(
            store.profile(&phone(), Some("1.0")),
            Some(settings(0x60000))
        );
    }

    #[test]
    fn memory_store_prefers_an_ffu_with_a_profile() {
        let mut store = MemoryStore::default();
        store.ffus.push(KnownFfu {
            platform_id: "Nokia.MSM8974".into(),
            firmware: Some("1.0".into()),
            path: "a.ffu".into(),
            os_version: None,
        });
        store.ffus.push(KnownFfu {
            platform_id: "Nokia.MSM8974.P6180".into(),
            firmware: Some("2.0".into()),
            path: "b.ffu".into(),
            os_version: None,
        });
        let firmware = phone().phone_firmware;
        assert_eq!(
            store.reference_ffu("Nokia.MSM8974.P6180.2.2", firmware.as_deref()),
            Some(PathBuf::from("a.ffu"))
        );
        store.save_profile(&phone(), Some("2.0"), settings(0x40000));
        assert_eq!(
            store.reference_ffu("Nokia.MSM8974.P6180.2.2", firmware.as_deref()),
            Some(PathBuf::from("b.ffu"))
        );
        assert_eq!(store.reference_ffu("Nokia.MSM8994", None), None);
    }

    #[test]
    fn the_donor_of_the_repository_must_be_there() {
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("present.ffu");
        std::fs::write(&present, b"x").unwrap();
        let entry = |path: &Path| wpi_repo::FfuEntry {
            platform_id: Some("Nokia.MSM8x26".into()),
            firmware_version: None,
            os_version: Some("10.0.10586.107".into()),
            path: Some(path.display().to_string()),
        };
        let config = Config {
            ffu_repository: vec![entry(&dir.path().join("gone.ffu")), entry(&present)],
            ..Config::default()
        };
        let mut store = ConfigStore::new(config, None);
        assert_eq!(store.donor_ffu(&|_| true), Some(present.clone()));
        assert_eq!(store.donor_ffu(&|_| false), None);
        assert_eq!(store.ffus_for("Nokia.MSM8x26.P6018"), [present]);
        assert!(store.ffus_for("Nokia.MSM8974").is_empty());
    }

    #[test]
    fn config_store_uses_the_settings_file_types() {
        let mut store = ConfigStore::new(Config::default(), None);
        store.save_profile(&phone(), Some("1.0"), settings(0x40000));
        assert_eq!(store.config.flash_profiles.len(), 1);
        assert_eq!(
            store.profile(&phone(), Some("1.0")),
            Some(settings(0x40000))
        );
        assert_eq!(store.last_save_error(), None);
        assert_eq!(
            profile_of(settings_of(settings(0x60000))),
            settings(0x60000)
        );
    }
}
