//! Where the custom flash finds what it needs from the settings of the app:
//! flashing profiles, the FFU image to borrow headers from, and the
//! emergency programmer.
//!
//! In the original all of this is `App.Config`. Here it is a trait, so that
//! tests keep it in memory ([`MemoryStore`]) and the app uses its settings
//! file ([`ConfigStore`], on top of the `wpi-repo` crate).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use wpi_customflash::v2::FlashProfile;
use wpi_repo::shared::{FlashReport, Origin};
use wpi_repo::{Config, FfuEntry, FlashSettings, Locations, ProfileSource};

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

/// What the shared profiles answered to a lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SharedLookup {
    /// There is no service, or the phone did not tell enough to ask it.
    NotAsked,
    /// The service has no profile that worked for this phone firmware and
    /// FFU image.
    Nothing,
    /// The best profile of the service, with how many installs reported
    /// that it worked ([`ProfileSource::Shared`]).
    Found(wpi_repo::FlashProfile),
}

/// The service through which installs share the flashing profiles they
/// find, together with the answer of the user to whether this install
/// takes part (`SharedFlashProfiles` in the original). This crate does not
/// reach the network: the app gives the service to a [`ConfigStore`].
pub trait ProfileSharing: std::fmt::Debug {
    /// Asks for a profile that worked on the same phone firmware with the
    /// same FFU image. `Err` says why the service could not be asked.
    fn find(
        &self,
        phone: &PhoneIdentity,
        ffu_firmware: Option<&str>,
    ) -> std::result::Result<SharedLookup, String>;

    /// Sends how a custom flash went. `Ok(false)`: reports are off,
    /// nothing was sent. `Err` says why the report did not arrive.
    fn report(&self, report: &FlashReport<'_>) -> std::result::Result<bool, String>;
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

    /// The same without the shared profiles, which nobody tried on this PC.
    fn own_profile(
        &mut self,
        phone: &PhoneIdentity,
        ffu_firmware: Option<&str>,
    ) -> Option<FlashProfile> {
        self.profile(phone, ffu_firmware)
    }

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

    /// Where the profile came from that [`ProfileStore::profile`] gave
    /// last, when the log of the original says it: `shared by 2 other PCs,
    /// not confirmed yet`, or that it comes with the app. `None` for a
    /// profile that was found on this PC, and when there was none.
    fn profile_note(&self) -> Option<String> {
        None
    }

    /// Lines for the log about what the store did since the last call: that
    /// the shared profiles were asked, or that a result was sent. The
    /// default has none.
    fn notes(&mut self) -> Vec<String> {
        Vec::new()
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
///
/// With [`ConfigStore::with_sharing`] it also uses the shared profiles, as
/// the original does: when neither this PC nor the app has a profile, the
/// service is asked for one, and how every custom flash went is sent to it.
/// The user can turn the reports off, which the service given here knows.
///
/// With [`ConfigStore::with_wdrt`] it also finds the FFU images that
/// the Windows Device Recovery Tool downloaded, which the original does not.
#[derive(Debug)]
pub struct ConfigStore {
    /// The settings.
    pub config: Config,
    path: Option<PathBuf>,
    last_save_error: Option<String>,
    sharing: Option<Arc<dyn ProfileSharing + Send + Sync>>,
    wdrt: Option<Locations>,
    /// The images of the Windows Device Recovery Tool, once they were looked
    /// for.
    wdrt_ffus: Option<Vec<FfuEntry>>,
    /// Where the profile came from that was handed out last.
    origin: Origin,
    profile_note: Option<String>,
    notes: Vec<String>,
}

impl ConfigStore {
    /// Settings that are written to `path` when a profile is saved.
    pub fn new(config: Config, path: Option<&Path>) -> Self {
        ConfigStore {
            config,
            path: path.map(Path::to_path_buf),
            last_save_error: None,
            sharing: None,
            wdrt: None,
            wdrt_ffus: None,
            origin: Origin::Scan,
            profile_note: None,
            notes: Vec::new(),
        }
    }

    /// The same store, which also asks `sharing` for profiles and tells it
    /// how the custom flashes went.
    pub fn with_sharing(mut self, sharing: Arc<dyn ProfileSharing + Send + Sync>) -> Self {
        self.sharing = Some(sharing);
        self
    }

    /// The same store, which also looks for the FFU images that the Windows
    /// Device Recovery Tool downloaded ([`wpi_repo::wdrt_ffus`]) when the
    /// repository has none that fits. They are not added to the repository.
    pub fn with_wdrt(mut self, places: Option<Locations>) -> Self {
        self.wdrt = places;
        self
    }

    /// The settings, with the images of the Windows Device Recovery Tool in
    /// place of those of the repository.
    fn wdrt_config(&mut self) -> Config {
        let places = self.wdrt.as_ref();
        let ffus = self
            .wdrt_ffus
            .get_or_insert_with(|| places.map(wpi_repo::wdrt_ffus).unwrap_or_default());
        Config {
            ffu_repository: ffus.clone(),
            ..self.config.clone()
        }
    }

    /// What `find` finds in the repository, or else among the images of the
    /// Windows Device Recovery Tool.
    fn find_ffu(&mut self, find: impl Fn(&Config) -> Option<PathBuf>) -> Option<PathBuf> {
        find(&self.config).or_else(|| find(&self.wdrt_config()))
    }

    /// Asks the shared profiles, when there are any to ask.
    fn shared_profile(
        &mut self,
        phone: &PhoneIdentity,
        ffu_firmware: Option<&str>,
    ) -> Option<FlashProfile> {
        let sharing = self.sharing.clone()?;
        match sharing.find(phone, ffu_firmware) {
            Ok(SharedLookup::NotAsked) => None,
            Ok(SharedLookup::Nothing) => {
                self.notes.push(
                    "The shared flashing profiles have none for this phone firmware and FFU"
                        .to_owned(),
                );
                None
            }
            Ok(SharedLookup::Found(profile)) => {
                self.origin = Origin::Shared;
                if let ProfileSource::Shared {
                    confirmed,
                    installs,
                } = profile.source
                {
                    self.profile_note = Some(format!(
                        "shared by {installs} other {}{}",
                        if installs == 1 { "PC" } else { "PCs" },
                        if confirmed { "" } else { ", not confirmed yet" }
                    ));
                }
                Some(profile_of(profile.settings))
            }
            Err(error) => {
                self.notes.push(format!(
                    "Shared flashing profiles could not be looked up: {error}"
                ));
                None
            }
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
        self.own_profile(phone, ffu_firmware)
            .or_else(|| self.shared_profile(phone, ffu_firmware))
    }

    fn own_profile(
        &mut self,
        phone: &PhoneIdentity,
        ffu_firmware: Option<&str>,
    ) -> Option<FlashProfile> {
        self.origin = Origin::Scan;
        self.profile_note = None;
        let known = self
            .config
            .profile(
                phone.platform_id.as_deref(),
                phone.phone_firmware.as_deref(),
                ffu_firmware,
            )
            .map(|profile| (profile.source, profile.settings));
        if let Some((source, settings)) = known {
            if source == ProfileSource::BuiltIn {
                self.origin = Origin::BuiltIn;
                self.profile_note =
                    Some("it comes with the app, it was not found on this PC".to_owned());
            } else {
                self.origin = Origin::Saved;
            }
            return Some(profile_of(settings));
        }
        None
    }

    fn report(&mut self, report: &AttemptReport<'_>) {
        let Some(sharing) = self.sharing.clone() else {
            return;
        };
        let sent = sharing.report(&FlashReport {
            phone_type: report.phone.phone_type.as_deref(),
            platform_id: report.phone.platform_id.as_deref(),
            phone_firmware: report.phone.phone_firmware.as_deref(),
            ffu_firmware: report.ffu_firmware,
            settings: settings_of(report.settings),
            // Settings the scan came to are the scan's, also in a run that
            // started with a profile.
            origin: if report.from_store {
                self.origin
            } else {
                Origin::Scan
            },
            succeeded: report.succeeded,
            chunks_done: i64::from(report.chunks_done),
            chunks_total: i64::try_from(report.total_chunks).unwrap_or(i64::MAX),
        });
        match sent {
            Ok(true) => self.notes.push(format!(
                "Shared how this custom flash went: {}",
                if report.succeeded {
                    "it got through"
                } else {
                    "it did not get through"
                }
            )),
            Ok(false) => {}
            Err(error) => self.notes.push(format!(
                "How this custom flash went could not be shared: {error}"
            )),
        }
    }

    fn profile_note(&self) -> Option<String> {
        self.profile_note.clone()
    }

    fn notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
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
        self.find_ffu(|config| {
            config
                .select_profile_ffu(platform_id, phone_firmware)
                .and_then(|entry| entry.path.as_deref())
                .map(PathBuf::from)
        })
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
        self.find_ffu(|config| {
            config
                .profile_ffus(platform_id)
                .first()
                .and_then(|entry| entry.path.as_deref())
                .map(PathBuf::from)
        })
    }

    /// Unlike the original, an entry whose file is gone is passed over: the
    /// unlock would fail on it only after its first step.
    fn donor_ffu(&mut self, supports: &dyn Fn(&str) -> bool) -> Option<PathBuf> {
        self.find_ffu(|config| {
            config
                .donor_ffus(supports)
                .into_iter()
                .find(|entry| entry.exists())
                .and_then(|entry| entry.path.as_deref())
                .map(PathBuf::from)
        })
    }

    fn ffus_for(&mut self, platform_id: &str) -> Vec<PathBuf> {
        let wdrt = self.wdrt_config();
        [&self.config, &wdrt]
            .into_iter()
            .flat_map(|config| config.profile_ffus(platform_id))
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

    /// The shared profiles of a test: what they answer, and what they were
    /// asked and told.
    #[derive(Debug, Default)]
    struct FakeSharing {
        answer: std::sync::Mutex<Option<std::result::Result<SharedLookup, String>>>,
        report: std::sync::Mutex<Option<std::result::Result<bool, String>>>,
        asked: std::sync::Mutex<Vec<(Option<String>, Option<String>)>>,
        told: std::sync::Mutex<Vec<String>>,
    }

    impl ProfileSharing for FakeSharing {
        fn find(
            &self,
            phone: &PhoneIdentity,
            ffu_firmware: Option<&str>,
        ) -> std::result::Result<SharedLookup, String> {
            self.asked
                .lock()
                .unwrap()
                .push((phone.platform_id.clone(), ffu_firmware.map(str::to_owned)));
            self.answer
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(Ok(SharedLookup::Nothing))
        }

        fn report(&self, report: &FlashReport<'_>) -> std::result::Result<bool, String> {
            self.told.lock().unwrap().push(format!(
                "{} {} {} {}/{}",
                report.origin.as_str(),
                report.settings.to_text(),
                report.succeeded,
                report.chunks_done,
                report.chunks_total
            ));
            self.report.lock().unwrap().clone().unwrap_or(Ok(true))
        }
    }

    fn shared(fill: u32, confirmed: bool, installs: i32) -> SharedLookup {
        SharedLookup::Found(wpi_repo::FlashProfile {
            settings: settings_of(settings(fill)),
            source: ProfileSource::Shared {
                confirmed,
                installs,
            },
            ..Default::default()
        })
    }

    fn attempt<'a>(
        phone: &'a PhoneIdentity,
        fill: u32,
        succeeded: bool,
        from_store: bool,
    ) -> AttemptReport<'a> {
        AttemptReport {
            phone,
            ffu_firmware: Some("1.0"),
            settings: settings(fill),
            succeeded,
            chunks_done: if succeeded { 257 } else { 20 },
            total_chunks: 257,
            from_store,
        }
    }

    /// A phone of the tests that no profile comes with the app for.
    fn unknown_phone() -> PhoneIdentity {
        PhoneIdentity {
            platform_id: Some("Test.Platform.1".into()),
            phone_firmware: Some("1.2.3.4".into()),
            ..phone()
        }
    }

    #[test]
    fn a_profile_of_this_pc_is_used_without_asking_the_shared_ones() {
        let sharing = Arc::new(FakeSharing::default());
        let mut store = ConfigStore::new(Config::default(), None).with_sharing(sharing.clone());
        let phone = unknown_phone();
        store.save_profile(&phone, Some("1.0"), settings(0x40000));
        assert_eq!(store.profile(&phone, Some("1.0")), Some(settings(0x40000)));
        assert_eq!(store.profile_note(), None);
        assert!(store.notes().is_empty());
        assert!(sharing.asked.lock().unwrap().is_empty());

        // How it went is still told, as a profile that was saved here.
        store.report(&attempt(&phone, 0x40000, true, true));
        assert_eq!(
            *sharing.told.lock().unwrap(),
            [format!(
                "saved {} true 257/257",
                settings_of(settings(0x40000)).to_text()
            )]
        );
        assert_eq!(
            store.notes(),
            ["Shared how this custom flash went: it got through"]
        );
        assert!(store.notes().is_empty(), "a note is given once");
    }

    #[test]
    fn a_shared_profile_is_taken_when_this_pc_has_none() {
        let sharing = Arc::new(FakeSharing::default());
        let mut store = ConfigStore::new(Config::default(), None).with_sharing(sharing.clone());
        let phone = unknown_phone();

        // Nothing shared: the scan follows, and its settings are the scan's.
        assert_eq!(store.profile(&phone, Some("1.0")), None);
        assert_eq!(
            store.notes(),
            ["The shared flashing profiles have none for this phone firmware and FFU"]
        );
        assert_eq!(
            *sharing.asked.lock().unwrap(),
            [(Some("Test.Platform.1".to_owned()), Some("1.0".to_owned()))]
        );
        store.report(&attempt(&phone, 0x60000, false, false));
        assert_eq!(
            store.notes(),
            ["Shared how this custom flash went: it did not get through"]
        );

        // One profile shared by one other PC.
        *sharing.answer.lock().unwrap() = Some(Ok(shared(0x80000, false, 1)));
        assert_eq!(store.profile(&phone, Some("1.0")), Some(settings(0x80000)));
        assert_eq!(
            store.profile_note().as_deref(),
            Some("shared by 1 other PC, not confirmed yet")
        );
        assert!(store.notes().is_empty());
        store.report(&attempt(&phone, 0x80000, false, true));
        // After it failed the scan goes on: those settings are not shared ones.
        store.report(&attempt(&phone, 0xA0000, true, false));
        let told = sharing.told.lock().unwrap().clone();
        assert!(told[0].starts_with("scan "), "{told:?}");
        assert!(told[1].starts_with("shared "), "{told:?}");
        assert!(told[1].ends_with(" false 20/257"), "{told:?}");
        assert!(told[2].starts_with("scan "), "{told:?}");

        *sharing.answer.lock().unwrap() = Some(Ok(shared(0x80000, true, 3)));
        store.profile(&phone, Some("1.0"));
        assert_eq!(
            store.profile_note().as_deref(),
            Some("shared by 3 other PCs")
        );
    }

    #[test]
    fn without_the_users_yes_and_without_an_answer_the_scan_goes_on() {
        let sharing = Arc::new(FakeSharing::default());
        let mut store = ConfigStore::new(Config::default(), None).with_sharing(sharing.clone());
        let phone = unknown_phone();

        *sharing.answer.lock().unwrap() = Some(Ok(SharedLookup::NotAsked));
        *sharing.report.lock().unwrap() = Some(Ok(false));
        assert_eq!(store.profile(&phone, Some("1.0")), None);
        store.report(&attempt(&phone, 0x60000, true, false));
        assert!(
            store.notes().is_empty(),
            "nothing was sent, nothing is said"
        );

        *sharing.answer.lock().unwrap() = Some(Err("no connection".to_owned()));
        *sharing.report.lock().unwrap() = Some(Err("no connection".to_owned()));
        assert_eq!(store.profile(&phone, Some("1.0")), None);
        store.report(&attempt(&phone, 0x60000, true, false));
        assert_eq!(
            store.notes(),
            [
                "Shared flashing profiles could not be looked up: no connection",
                "How this custom flash went could not be shared: no connection"
            ]
        );

        // A store without the service does none of it.
        let mut plain = ConfigStore::new(Config::default(), None);
        assert_eq!(plain.profile(&phone, Some("1.0")), None);
        plain.report(&attempt(&phone, 0x60000, true, false));
        assert!(plain.notes().is_empty());
    }

    #[test]
    fn a_profile_that_comes_with_the_app_says_so() {
        let Some(built_in) = wpi_repo::profiles::built_in().first() else {
            return;
        };
        let phone = PhoneIdentity {
            phone_type: built_in.phone_type.clone(),
            platform_id: built_in.platform_id.clone(),
            product_code: None,
            phone_firmware: built_in.phone_firmware.clone(),
        };
        let sharing = Arc::new(FakeSharing::default());
        let mut store = ConfigStore::new(Config::default(), None).with_sharing(sharing.clone());
        assert!(
            store
                .profile(&phone, built_in.ffu_firmware.as_deref())
                .is_some()
        );
        assert_eq!(
            store.profile_note().as_deref(),
            Some("it comes with the app, it was not found on this PC")
        );
        assert!(sharing.asked.lock().unwrap().is_empty());
        store.report(&attempt(&phone, 0x40000, true, true));
        assert!(sharing.told.lock().unwrap()[0].starts_with("builtin "));
    }
}
