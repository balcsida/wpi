//! The settings file of WPinternals: saved flashing profiles and the
//! repository of FFU images, secure WIM files and emergency files.
//!
//! The file is the one that the C# app writes with `XmlSerializer`. What is
//! read here from a file of the app comes out as the app has it in memory,
//! and what is written here is byte for byte what the app writes for the same
//! content.
//!
//! Paths in the file are kept as the text that was stored. A file that comes
//! from a Windows PC holds Windows paths, and they are not rewritten.

use std::path::Path;

use crate::profile::{FlashProfile, FlashSettings, ProfileSource};
use crate::text::{eq_ignore_case, eq_ignore_case_opt, starts_with_ordinal_ignore_case};
use crate::xml::{self, Element, Reader, Writer};
use crate::{Error, Result, profiles};

/// An FFU image in the repository.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FfuEntry {
    /// The platform ID from the image, like `Nokia.MSM8974.P6180`.
    pub platform_id: Option<String>,
    /// The firmware version from the PLAT partition of the image.
    pub firmware_version: Option<String>,
    /// The version of the OS in the image, like `10.0.10586.318`.
    pub os_version: Option<String>,
    /// Where the file is.
    pub path: Option<String>,
}

impl FfuEntry {
    /// Whether the file is still there.
    pub fn exists(&self) -> bool {
        file_exists(self.path.as_deref())
    }
}

/// A secure WIM file (the mass storage loader `mmos`) in the repository.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SecWimEntry {
    /// The firmware version the file belongs to.
    pub firmware_version: Option<String>,
    /// Where the file is.
    pub path: Option<String>,
}

impl SecWimEntry {
    /// Whether the file is still there.
    pub fn exists(&self) -> bool {
        file_exists(self.path.as_deref())
    }
}

/// The emergency files of one product type in the repository: the programmer
/// that is sent to a phone in emergency download mode, and the payload that
/// the programmer flashes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EmergencyFileEntry {
    /// The product type, like `RM-1085`. Element `Type`.
    pub phone_type: Option<String>,
    /// SHA-256 of the root certificate that the programmer is signed with.
    /// A phone only runs a programmer whose hash is the one in its fuses.
    /// `None` when the programmer has no certificates. Element `RKH`.
    pub root_key_hash: Option<Vec<u8>>,
    /// Where the programmer is.
    pub programmer_path: Option<String>,
    /// Where the payload is.
    pub payload_path: Option<String>,
}

impl EmergencyFileEntry {
    /// Whether the programmer is still there.
    pub fn programmer_exists(&self) -> bool {
        file_exists(self.programmer_path.as_deref())
    }

    /// Whether the payload is still there.
    pub fn payload_exists(&self) -> bool {
        file_exists(self.payload_path.as_deref())
    }
}

/// `File.Exists` of .NET: whether the path names a file that is there. A
/// folder is not a file, and neither is a missing or empty path.
pub fn file_exists(path: Option<&str>) -> bool {
    path.is_some_and(|path| !path.is_empty() && Path::new(path).is_file())
}

/// What an operation on the repository did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The FFU image was added.
    FfuAdded(FfuEntry),
    /// The FFU image was in the repository already.
    FfuAlreadyPresent,
    /// The entries of an FFU image were removed.
    FfuRemoved {
        /// The path that was asked for.
        path: String,
        /// How many entries had that path.
        count: usize,
    },
    /// There was no FFU image with that path to remove.
    FfuNotPresent,
    /// The secure WIM file was added.
    SecWimAdded(SecWimEntry),
    /// The secure WIM file was in the repository already.
    SecWimAlreadyPresent,
    /// The entries of a secure WIM file were removed.
    SecWimRemoved {
        /// The path that was asked for.
        path: String,
        /// How many entries had that path.
        count: usize,
    },
    /// There was no secure WIM file with that path to remove.
    SecWimNotPresent,
    /// The emergency files were added.
    EmergencyAdded(EmergencyFileEntry),
    /// The programmer was in the repository already, and it got another
    /// payload.
    EmergencyPayloadUpdated {
        /// The new path of the payload.
        payload_path: String,
    },
    /// The emergency files were in the repository already.
    EmergencyAlreadyPresent,
    /// The entries of a programmer were removed.
    EmergencyRemoved {
        /// The path that was asked for.
        path: String,
        /// How many entries had that path.
        count: usize,
    },
    /// There was no programmer with that path to remove.
    EmergencyNotPresent,
}

impl Change {
    /// Whether the content of the settings changed, so that the file has to
    /// be written.
    pub fn changed(&self) -> bool {
        !matches!(
            self,
            Self::FfuAlreadyPresent
                | Self::FfuNotPresent
                | Self::SecWimAlreadyPresent
                | Self::SecWimNotPresent
                | Self::EmergencyAlreadyPresent
                | Self::EmergencyNotPresent
        )
    }

    /// The lines that the C# app writes to its log and to the console for
    /// this.
    pub fn messages(&self) -> Vec<String> {
        let text = |value: &Option<String>| value.clone().unwrap_or_default();
        match self {
            Self::FfuAdded(entry) => {
                let mut lines = vec![
                    format!("Adding FFU to repository: {}", text(&entry.path)),
                    format!("Platform ID: {}", text(&entry.platform_id)),
                ];
                if let Some(firmware) = &entry.firmware_version {
                    lines.push(format!("Firmware version: {firmware}"));
                }
                if let Some(os) = &entry.os_version {
                    lines.push(format!("OS version: {os}"));
                }
                lines
            }
            Self::FfuAlreadyPresent => {
                vec!["FFU not added, because it was already present in the repository.".to_owned()]
            }
            Self::FfuRemoved { path, .. } => vec![format!("Removed FFU from repository: {path}")],
            Self::FfuNotPresent => {
                vec!["FFU was not removed from repository because it was not present.".to_owned()]
            }
            Self::SecWimAdded(entry) => {
                let mut lines = vec![format!(
                    "Adding Secure WIM to repository: {}",
                    text(&entry.path)
                )];
                if let Some(firmware) = &entry.firmware_version {
                    lines.push(format!("Firmware version: {firmware}"));
                }
                lines
            }
            Self::SecWimAlreadyPresent => vec![
                "Secure WIM not added, because it was already present in the repository."
                    .to_owned(),
            ],
            Self::SecWimRemoved { path, .. } => {
                vec![format!("Removed Secure WIM from repository: {path}")]
            }
            Self::SecWimNotPresent => vec![
                "Secure WIM was not removed from repository because it was not present.".to_owned(),
            ],
            Self::EmergencyAdded(entry) => vec![
                format!(
                    "Adding emergency files to repository: {}",
                    text(&entry.programmer_path)
                ),
                format!("Type: {}", text(&entry.phone_type)),
            ],
            Self::EmergencyPayloadUpdated { payload_path } => {
                vec![format!(
                    "Updating emergency payload path in repository: {payload_path}"
                )]
            }
            Self::EmergencyAlreadyPresent => vec![
                "Emergency files not added, because they were already present in the repository."
                    .to_owned(),
            ],
            Self::EmergencyRemoved { path, .. } => {
                vec![format!("Removed Emergency file from repository: {path}")]
            }
            Self::EmergencyNotPresent => vec![
                "Emergency file was not removed from repository because it was not present."
                    .to_owned(),
            ],
        }
    }
}

/// The content of the settings file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Config {
    /// The flashing profiles that were found or imported on this PC.
    pub flash_profiles: Vec<FlashProfile>,
    /// The FFU images.
    pub ffu_repository: Vec<FfuEntry>,
    /// The secure WIM files.
    pub sec_wim_repository: Vec<SecWimEntry>,
    /// The emergency files.
    pub emergency_repository: Vec<EmergencyFileEntry>,
}

impl Config {
    /// Reads the settings file at `path`. When there is no such file the
    /// settings are empty, as they are on a new installation.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if !path.is_file() {
            return Ok(Self::default());
        }
        let bytes = std::fs::read(path).map_err(|source| Error::io(path, source))?;
        Self::from_bytes(&bytes)
    }

    /// Reads the content of a settings file.
    ///
    /// The bytes are taken as text the way the C# does it: a byte order mark
    /// of UTF-8, UTF-16 or UTF-32 decides, and without one it is UTF-8.
    /// Bytes that are not valid in that encoding become U+FFFD. An XML
    /// declaration that names another encoding than UTF-8 is an error here,
    /// whatever the bytes are; the C# takes the text apart once more by that
    /// name, which only goes well for plain ASCII.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Self::from_xml(&xml::decode_lenient(bytes))
    }

    /// Reads the content of a settings file that is text already.
    pub fn from_xml(text: &str) -> Result<Self> {
        let mut reader = Reader::new(text, true)?;
        xml::require_utf8_declaration(&reader)?;
        let root = reader.root()?;
        if !root.is("WPinternalsConfig") {
            return Err(reader.error(
                root.position,
                format!(
                    "<{}> is not the root element of a settings file",
                    root.local
                ),
            ));
        }
        reader.check_type(&root, "WPinternalsConfig")?;
        if reader.is_nil(&root)? {
            return Err(reader.error(root.position, "the root element stands for no value"));
        }

        let mut config = Self::default();
        for_each_child(&mut reader, &root, |reader, child| {
            if child.is("FlashProfiles") {
                read_list(
                    reader,
                    child,
                    "FlashProfile",
                    &mut config.flash_profiles,
                    read_profile,
                )?;
            } else if child.is("FFURepository") {
                read_list(
                    reader,
                    child,
                    "FFUEntry",
                    &mut config.ffu_repository,
                    read_ffu_entry,
                )?;
            } else if child.is("SecWimRepository") {
                read_list(
                    reader,
                    child,
                    "SecWimEntry",
                    &mut config.sec_wim_repository,
                    read_sec_wim_entry,
                )?;
            } else if child.is("EmergencyRepository") {
                read_list(
                    reader,
                    child,
                    "EmergencyFileEntry",
                    &mut config.emergency_repository,
                    read_emergency_entry,
                )?;
            } else {
                reader.skip(child)?;
            }
            Ok(())
        })?;
        reader.finish_like_serializer(&root)?;
        Ok(config)
    }

    /// The text of the settings file for this content, as the C# app writes
    /// it.
    ///
    /// Fails when a text holds a character that XML cannot carry. The C# app
    /// fails on the same texts, but only after it has emptied the file.
    ///
    /// Two things do not survive being written and read again, here as in
    /// the C# app: a text that is white space only comes back empty, and a
    /// carriage return comes back as a line feed.
    pub fn to_xml(&self) -> Result<String> {
        let mut writer = Writer::new();
        writer.element("WPinternalsConfig", |writer| {
            writer.element("FlashProfiles", |writer| {
                self.flash_profiles
                    .iter()
                    .try_for_each(|profile| write_profile(writer, profile))
            })?;
            writer.element("FFURepository", |writer| {
                self.ffu_repository.iter().try_for_each(|entry| {
                    writer.element("FFUEntry", |writer| {
                        writer.text("PlatformID", entry.platform_id.as_deref())?;
                        writer.text("FirmwareVersion", entry.firmware_version.as_deref())?;
                        writer.text("OSVersion", entry.os_version.as_deref())?;
                        writer.text("Path", entry.path.as_deref())
                    })
                })
            })?;
            writer.element("SecWimRepository", |writer| {
                self.sec_wim_repository.iter().try_for_each(|entry| {
                    writer.element("SecWimEntry", |writer| {
                        writer.text("FirmwareVersion", entry.firmware_version.as_deref())?;
                        writer.text("Path", entry.path.as_deref())
                    })
                })
            })?;
            writer.element("EmergencyRepository", |writer| {
                self.emergency_repository.iter().try_for_each(|entry| {
                    writer.element("EmergencyFileEntry", |writer| {
                        writer.text("Type", entry.phone_type.as_deref())?;
                        writer.text("ProgrammerPath", entry.programmer_path.as_deref())?;
                        writer.text("PayloadPath", entry.payload_path.as_deref())?;
                        let hash = entry
                            .root_key_hash
                            .as_deref()
                            .map(|hash| wpi_bytes::hex::encode_upper(hash, ""));
                        writer.text("RKH", hash.as_deref())
                    })
                })
            })
        })?;
        Ok(writer.finish())
    }

    /// Writes the settings file at `path`. The folder is made when it is not
    /// there yet.
    ///
    /// The text is put together before the file is touched, so that settings
    /// that cannot be written leave the file as it was.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        let text = self.to_xml()?;
        if let Some(folder) = path
            .parent()
            .filter(|folder| !folder.as_os_str().is_empty())
        {
            std::fs::create_dir_all(folder).map_err(|source| Error::io(folder, source))?;
        }
        std::fs::write(path, text).map_err(|source| Error::io(path, source))
    }

    /// The saved profile for a phone and an FFU. Without `ffu_firmware` the
    /// first saved profile of the phone is taken.
    pub fn find_saved_profile(
        &self,
        platform_id: Option<&str>,
        phone_firmware: Option<&str>,
        ffu_firmware: Option<&str>,
    ) -> Option<&FlashProfile> {
        self.flash_profiles
            .iter()
            .find(|profile| profile.matches(platform_id, phone_firmware, ffu_firmware))
    }

    /// The profile for a phone and an FFU: a profile that was found or
    /// imported on this PC goes before one that comes with the app.
    pub fn profile(
        &self,
        platform_id: Option<&str>,
        phone_firmware: Option<&str>,
        ffu_firmware: Option<&str>,
    ) -> Option<&FlashProfile> {
        self.find_saved_profile(platform_id, phone_firmware, ffu_firmware)
            .or_else(|| profiles::find_built_in(platform_id, phone_firmware, ffu_firmware))
    }

    /// Saves the settings that got through on a phone.
    ///
    /// The saved profile for the same phone and FFU gets the new settings;
    /// its type and product code stay. Note that without `ffu_firmware` this
    /// is the first saved profile of the phone, whatever FFU it is for. When
    /// there is none, a new profile is added.
    pub fn set_profile(
        &mut self,
        phone_type: Option<&str>,
        platform_id: Option<&str>,
        product_code: Option<&str>,
        phone_firmware: Option<&str>,
        ffu_firmware: Option<&str>,
        settings: FlashSettings,
    ) {
        let found = self
            .flash_profiles
            .iter()
            .position(|profile| profile.matches(platform_id, phone_firmware, ffu_firmware));
        match found {
            Some(index) => self.flash_profiles[index].settings = settings,
            None => self.flash_profiles.push(FlashProfile {
                phone_type: phone_type.map(str::to_owned),
                platform_id: platform_id.map(str::to_owned),
                product_code: product_code.map(str::to_owned),
                phone_firmware: phone_firmware.map(str::to_owned),
                ffu_firmware: ffu_firmware.map(str::to_owned),
                settings,
                source: ProfileSource::Saved,
            }),
        }
    }

    /// Adds an FFU image whose values are known. An image with the same
    /// platform ID, firmware version and path (without regard to case) is
    /// not added again.
    pub fn add_ffu(
        &mut self,
        path: &str,
        platform_id: Option<&str>,
        firmware_version: Option<&str>,
        os_version: Option<&str>,
    ) -> Change {
        let present = self.ffu_repository.iter().any(|entry| {
            entry.platform_id.as_deref() == platform_id
                && entry.firmware_version.as_deref() == firmware_version
                && eq_ignore_case_opt(entry.path.as_deref(), Some(path))
        });
        if present {
            return Change::FfuAlreadyPresent;
        }
        let entry = FfuEntry {
            platform_id: platform_id.map(str::to_owned),
            firmware_version: firmware_version.map(str::to_owned),
            os_version: os_version.map(str::to_owned),
            path: Some(path.to_owned()),
        };
        self.ffu_repository.push(entry.clone());
        Change::FfuAdded(entry)
    }

    /// Whether an FFU image with this path is in the repository.
    pub fn contains_ffu(&self, path: &str) -> bool {
        self.ffu_repository
            .iter()
            .any(|entry| eq_ignore_case_opt(entry.path.as_deref(), Some(path)))
    }

    /// Removes every FFU image with this path.
    pub fn remove_ffu(&mut self, path: &str) -> Change {
        let before = self.ffu_repository.len();
        self.ffu_repository
            .retain(|entry| !eq_ignore_case_opt(entry.path.as_deref(), Some(path)));
        match before - self.ffu_repository.len() {
            0 => Change::FfuNotPresent,
            count => Change::FfuRemoved {
                path: path.to_owned(),
                count,
            },
        }
    }

    /// Adds a secure WIM file. A file with the same firmware version and
    /// path is not added again.
    pub fn add_sec_wim(&mut self, path: &str, firmware_version: Option<&str>) -> Change {
        let present = self.sec_wim_repository.iter().any(|entry| {
            entry.firmware_version.as_deref() == firmware_version
                && eq_ignore_case_opt(entry.path.as_deref(), Some(path))
        });
        if present {
            return Change::SecWimAlreadyPresent;
        }
        let entry = SecWimEntry {
            firmware_version: firmware_version.map(str::to_owned),
            path: Some(path.to_owned()),
        };
        self.sec_wim_repository.push(entry.clone());
        Change::SecWimAdded(entry)
    }

    /// Removes every secure WIM file with this path.
    pub fn remove_sec_wim(&mut self, path: &str) -> Change {
        let before = self.sec_wim_repository.len();
        self.sec_wim_repository
            .retain(|entry| !eq_ignore_case_opt(entry.path.as_deref(), Some(path)));
        match before - self.sec_wim_repository.len() {
            0 => Change::SecWimNotPresent,
            count => Change::SecWimRemoved {
                path: path.to_owned(),
                count,
            },
        }
    }

    /// Adds the emergency files of a product type.
    ///
    /// When the programmer is in the repository for this type already, only
    /// its payload is replaced, and only when a payload is given that is
    /// another one. `root_key_hash` is asked for when a new entry is made;
    /// when it fails, nothing is added.
    pub fn add_emergency(
        &mut self,
        phone_type: Option<&str>,
        programmer_path: &str,
        payload_path: Option<&str>,
        root_key_hash: impl FnOnce() -> Result<Option<Vec<u8>>>,
    ) -> Result<Change> {
        let found = self.emergency_repository.iter_mut().find(|entry| {
            entry.phone_type.as_deref() == phone_type
                && eq_ignore_case_opt(entry.programmer_path.as_deref(), Some(programmer_path))
        });
        match (found, payload_path) {
            (Some(entry), Some(payload_path))
                if !eq_ignore_case_opt(entry.payload_path.as_deref(), Some(payload_path)) =>
            {
                entry.payload_path = Some(payload_path.to_owned());
                Ok(Change::EmergencyPayloadUpdated {
                    payload_path: payload_path.to_owned(),
                })
            }
            (Some(_), _) => Ok(Change::EmergencyAlreadyPresent),
            (None, _) => {
                let entry = EmergencyFileEntry {
                    phone_type: phone_type.map(str::to_owned),
                    root_key_hash: root_key_hash()?,
                    programmer_path: Some(programmer_path.to_owned()),
                    payload_path: payload_path.map(str::to_owned),
                };
                self.emergency_repository.push(entry.clone());
                Ok(Change::EmergencyAdded(entry))
            }
        }
    }

    /// Removes every entry with this programmer.
    pub fn remove_emergency(&mut self, programmer_path: &str) -> Change {
        let before = self.emergency_repository.len();
        self.emergency_repository.retain(|entry| {
            !eq_ignore_case_opt(entry.programmer_path.as_deref(), Some(programmer_path))
        });
        match before - self.emergency_repository.len() {
            0 => Change::EmergencyNotPresent,
            count => Change::EmergencyRemoved {
                path: programmer_path.to_owned(),
                count,
            },
        }
    }

    /// The programmer for a phone in emergency download mode.
    ///
    /// `root_key_hash` is the hash that the phone reports. When exactly one
    /// programmer with that hash is there, it is the one. When there are
    /// more, the one for `phone_type` is taken, or else the first, which may
    /// not be the right one. When there is none, the first programmer for
    /// `phone_type` is taken. Entries whose programmer file is gone are left
    /// out. The type is compared with regard to case.
    pub fn programmer_path(
        &self,
        root_key_hash: Option<&[u8]>,
        phone_type: Option<&str>,
    ) -> Option<&str> {
        self.programmer_path_where(root_key_hash, phone_type, &|path| file_exists(Some(path)))
    }

    /// [`Self::programmer_path`] with another answer to whether a file is
    /// there than that of the file system.
    pub fn programmer_path_where(
        &self,
        root_key_hash: Option<&[u8]>,
        phone_type: Option<&str>,
        exists: &dyn Fn(&str) -> bool,
    ) -> Option<&str> {
        let there =
            |entry: &&EmergencyFileEntry| entry.programmer_path.as_deref().is_some_and(exists);
        let with_hash: Vec<&EmergencyFileEntry> = self
            .emergency_repository
            .iter()
            .filter(|entry| entry.root_key_hash.as_deref() == root_key_hash)
            .filter(there)
            .collect();
        let chosen = match with_hash.as_slice() {
            [] => self
                .emergency_repository
                .iter()
                .filter(|entry| entry.phone_type.as_deref() == phone_type)
                .find(there),
            [only] => Some(*only),
            [first, ..] => with_hash
                .iter()
                .find(|entry| entry.phone_type.as_deref() == phone_type)
                .copied()
                .or(Some(*first)),
        };
        chosen.and_then(|entry| entry.programmer_path.as_deref())
    }

    /// The FFU images that can serve as the template for a phone: those
    /// whose platform ID is the start of the platform ID of the phone, and
    /// whose file is there.
    ///
    /// An entry with an empty platform ID fits every phone. An entry without
    /// a platform ID fits none; the C# app fails on such an entry.
    pub fn profile_ffus(&self, platform_id: &str) -> Vec<&FfuEntry> {
        self.profile_ffus_where(platform_id, &|path| file_exists(Some(path)))
    }

    /// [`Self::profile_ffus`] with another answer to whether a file is there
    /// than that of the file system.
    pub fn profile_ffus_where(
        &self,
        platform_id: &str,
        exists: &dyn Fn(&str) -> bool,
    ) -> Vec<&FfuEntry> {
        self.ffu_repository
            .iter()
            .filter(|entry| {
                entry
                    .platform_id
                    .as_deref()
                    .is_some_and(|start| starts_with_ordinal_ignore_case(platform_id, start))
                    && entry.path.as_deref().is_some_and(exists)
            })
            .collect()
    }

    /// The FFU image to use as the template for the custom flash of a phone:
    /// of [`Self::profile_ffus`] the first for which a flashing profile is
    /// known, or else the first.
    pub fn select_profile_ffu(
        &self,
        platform_id: &str,
        phone_firmware: Option<&str>,
    ) -> Option<&FfuEntry> {
        self.select_profile_ffu_where(platform_id, phone_firmware, &|path| file_exists(Some(path)))
    }

    /// [`Self::select_profile_ffu`] with another answer to whether a file is
    /// there than that of the file system.
    pub fn select_profile_ffu_where(
        &self,
        platform_id: &str,
        phone_firmware: Option<&str>,
        exists: &dyn Fn(&str) -> bool,
    ) -> Option<&FfuEntry> {
        let candidates = self.profile_ffus_where(platform_id, exists);
        candidates
            .iter()
            .find(|entry| {
                self.profile(
                    Some(platform_id),
                    phone_firmware,
                    entry.firmware_version.as_deref(),
                )
                .is_some()
            })
            .or(candidates.first())
            .copied()
    }

    /// The FFU images whose OS version is one that a patch can be applied
    /// to. `supports` is asked with the OS version of each image; with the
    /// patch engine this is `|version| definition.supports_version(version)`.
    ///
    /// Whether the files are still there is not looked at, as in the C# app.
    pub fn donor_ffus(&self, supports: impl Fn(&str) -> bool) -> Vec<&FfuEntry> {
        self.ffu_repository
            .iter()
            .filter(|entry| entry.os_version.as_deref().is_some_and(&supports))
            .collect()
    }

    /// The secure WIM file for a firmware version, when its file is there.
    pub fn sec_wim_path(&self, firmware_version: Option<&str>) -> Option<&str> {
        self.sec_wim_path_where(firmware_version, &|path| file_exists(Some(path)))
    }

    /// [`Self::sec_wim_path`] with another answer to whether a file is there
    /// than that of the file system.
    pub fn sec_wim_path_where(
        &self,
        firmware_version: Option<&str>,
        exists: &dyn Fn(&str) -> bool,
    ) -> Option<&str> {
        self.sec_wim_repository
            .iter()
            .find(|entry| {
                entry.firmware_version.as_deref() == firmware_version
                    && entry.path.as_deref().is_some_and(exists)
            })
            .and_then(|entry| entry.path.as_deref())
    }

    /// Whether the emergency files of a product type are in the repository
    /// with exactly these two paths.
    pub(crate) fn has_emergency(
        &self,
        phone_type: &str,
        programmer_path: &str,
        payload_path: Option<&str>,
    ) -> bool {
        self.emergency_repository.iter().any(|entry| {
            entry.phone_type.as_deref() == Some(phone_type)
                && entry
                    .programmer_path
                    .as_deref()
                    .is_some_and(|path| eq_ignore_case(path, programmer_path))
                && eq_ignore_case_opt(entry.payload_path.as_deref(), payload_path)
        })
    }

    /// The text that the command `listrepository` of the C# app prints. The
    /// entries are counted from 0.
    pub fn describe_repository(&self) -> Vec<String> {
        self.describe_repository_where(&|path| file_exists(Some(path)))
    }

    /// [`Self::describe_repository`] with another answer to whether a file
    /// is there than that of the file system.
    pub fn describe_repository_where(&self, exists: &dyn Fn(&str) -> bool) -> Vec<String> {
        let text = |value: &Option<String>| value.clone().unwrap_or_default();
        let file = |path: &Option<String>| {
            let missing = !path.as_deref().is_some_and(exists);
            format!(
                "{}{}",
                text(path),
                if missing { " (file is missing)" } else { "" }
            )
        };
        let mut lines = vec![String::new(), "FFU Repository:".to_owned()];
        for (index, entry) in self.ffu_repository.iter().enumerate() {
            lines.push(String::new());
            lines.push(format!("FFU {index}:"));
            lines.push(format!("File: {}", file(&entry.path)));
            lines.push(format!("Platform ID: {}", text(&entry.platform_id)));
            if let Some(firmware) = &entry.firmware_version {
                lines.push(format!("Firmware version: {firmware}"));
            }
            if let Some(os) = &entry.os_version {
                lines.push(format!("OS version: {os}"));
            }
        }
        lines.push(String::new());
        lines.push("Emergency Repository:".to_owned());
        for (index, entry) in self.emergency_repository.iter().enumerate() {
            lines.push(String::new());
            lines.push(format!("Emergency {index}:"));
            lines.push(format!("Type: {}", text(&entry.phone_type)));
            lines.push(format!("Programmer file: {}", file(&entry.programmer_path)));
            if entry.payload_path.is_some() {
                lines.push(format!("Payload file: {}", file(&entry.payload_path)));
            }
        }
        lines
    }
}

/// Calls `visit` for every child element of `element`.
pub(crate) fn for_each_child<'a>(
    reader: &mut Reader<'a>,
    element: &Element<'a>,
    mut visit: impl FnMut(&mut Reader<'a>, &Element<'a>) -> Result<()>,
) -> Result<()> {
    if element.empty {
        return Ok(());
    }
    while let Some(child) = reader.next_child()? {
        visit(reader, &child)?;
    }
    Ok(())
}

/// Reads the items of a list. Elements with another name are skipped.
///
/// A list or an item can say with `xsi:nil` that it stands for no value.
/// `XmlSerializer` then puts no list, or an item that is `null`, into the
/// settings, and the C# app fails on such an item later. Here both are left
/// out.
fn read_list<'a, T>(
    reader: &mut Reader<'a>,
    list: &Element<'a>,
    item_name: &str,
    items: &mut Vec<T>,
    read: impl Fn(&mut Reader<'a>, &Element<'a>) -> Result<T>,
) -> Result<()> {
    if reader.is_nil(list)? {
        return reader.skip(list);
    }
    for_each_child(reader, list, |reader, child| {
        if !child.is(item_name) {
            return reader.skip(child);
        }
        reader.check_type(child, item_name)?;
        if reader.is_nil(child)? {
            return reader.skip(child);
        }
        items.push(read(reader, child)?);
        Ok(())
    })
}

/// Reads a text member into `slot`, when `child` is that member and it was
/// not read before. Of a member that is written twice the first one counts,
/// and the second is skipped like an element that is not known.
fn text_member<'a>(
    reader: &mut Reader<'a>,
    child: &Element<'a>,
    name: &str,
    slot: &mut Option<String>,
) -> Result<bool> {
    if slot.is_some() || !child.is(name) {
        return Ok(false);
    }
    *slot = Some(reader.read_text(child)?);
    Ok(true)
}

/// Reads a `FlashProfile` element, of the settings file or of a file with
/// flashing profiles.
pub(crate) fn read_profile<'a>(
    reader: &mut Reader<'a>,
    element: &Element<'a>,
) -> Result<FlashProfile> {
    let mut profile = FlashProfile::default();
    let mut settings = None;
    for_each_child(reader, element, |reader, child| {
        if text_member(reader, child, "Type", &mut profile.phone_type)?
            || text_member(reader, child, "PlatformID", &mut profile.platform_id)?
            || text_member(reader, child, "ProductCode", &mut profile.product_code)?
            || text_member(reader, child, "PhoneFirmware", &mut profile.phone_firmware)?
            || text_member(reader, child, "FfuFirmware", &mut profile.ffu_firmware)?
        {
            return Ok(());
        }
        if settings.is_none() && child.is("Profile") {
            let text = reader.read_text(child)?;
            settings = Some(FlashSettings::from_text(&text)?);
            return Ok(());
        }
        reader.skip(child)
    })?;
    // Without the element the settings are all zero, which is not valid.
    profile.settings = settings.unwrap_or_default();
    Ok(profile)
}

/// Writes a `FlashProfile` element.
pub(crate) fn write_profile(writer: &mut Writer, profile: &FlashProfile) -> Result<()> {
    writer.element("FlashProfile", |writer| {
        writer.text("Type", profile.phone_type.as_deref())?;
        writer.text("PlatformID", profile.platform_id.as_deref())?;
        writer.text("ProductCode", profile.product_code.as_deref())?;
        writer.text("PhoneFirmware", profile.phone_firmware.as_deref())?;
        writer.text("FfuFirmware", profile.ffu_firmware.as_deref())?;
        writer.text("Profile", Some(&profile.settings.to_text()))
    })
}

fn read_ffu_entry<'a>(reader: &mut Reader<'a>, element: &Element<'a>) -> Result<FfuEntry> {
    let mut entry = FfuEntry::default();
    for_each_child(reader, element, |reader, child| {
        if text_member(reader, child, "PlatformID", &mut entry.platform_id)?
            || text_member(
                reader,
                child,
                "FirmwareVersion",
                &mut entry.firmware_version,
            )?
            || text_member(reader, child, "OSVersion", &mut entry.os_version)?
            || text_member(reader, child, "Path", &mut entry.path)?
        {
            return Ok(());
        }
        reader.skip(child)
    })?;
    Ok(entry)
}

fn read_sec_wim_entry<'a>(reader: &mut Reader<'a>, element: &Element<'a>) -> Result<SecWimEntry> {
    let mut entry = SecWimEntry::default();
    for_each_child(reader, element, |reader, child| {
        if text_member(
            reader,
            child,
            "FirmwareVersion",
            &mut entry.firmware_version,
        )? || text_member(reader, child, "Path", &mut entry.path)?
        {
            return Ok(());
        }
        reader.skip(child)
    })?;
    Ok(entry)
}

fn read_emergency_entry<'a>(
    reader: &mut Reader<'a>,
    element: &Element<'a>,
) -> Result<EmergencyFileEntry> {
    let mut entry = EmergencyFileEntry::default();
    let mut hash = None;
    for_each_child(reader, element, |reader, child| {
        if text_member(reader, child, "Type", &mut entry.phone_type)?
            || text_member(reader, child, "ProgrammerPath", &mut entry.programmer_path)?
            || text_member(reader, child, "PayloadPath", &mut entry.payload_path)?
        {
            return Ok(());
        }
        if hash.is_none() && child.is("RKH") {
            let text = reader.read_text(child)?;
            hash = Some(root_key_hash_from_text(&text)?);
            return Ok(());
        }
        reader.skip(child)
    })?;
    entry.root_key_hash = hash;
    Ok(entry)
}

/// Reads the hexadecimal text of a root key hash the way the C# does it.
///
/// Nothing checks that the characters are hexadecimal digits: each one is
/// turned into a number by the same arithmetic, whatever it is, and two of
/// them make a byte. A settings file that the C# app accepts is thus read to
/// the same bytes here, also when someone wrote spaces between the digits.
/// Only an odd number of characters is refused.
fn root_key_hash_from_text(text: &str) -> Result<Vec<u8>> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() % 2 == 1 {
        return Err(Error::RootKeyHashLength);
    }
    let digit = |unit: u16| -> i32 {
        let value = i32::from(unit);
        value
            - if value < 58 {
                48
            } else if value < 97 {
                55
            } else {
                87
            }
    };
    Ok(units
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[high, low]| ((digit(high) << 4) + digit(low)) as u8)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(fill_size: u32, header_size: u32) -> FlashSettings {
        FlashSettings {
            fill_size,
            header_size,
            assume_image_header_falls_in_gap: true,
            allocate_async_buffers_on_phone: true,
        }
    }

    fn sample() -> Config {
        Config {
            flash_profiles: vec![FlashProfile {
                phone_type: Some("RM-1045".to_owned()),
                platform_id: Some("Nokia.MSM8974.P6180.2.2".to_owned()),
                product_code: None,
                phone_firmware: Some("02540.00019.14522.26000".to_owned()),
                ffu_firmware: Some("02540.00019.14522.26000".to_owned()),
                settings: settings(0x40000, 0x60000),
                source: ProfileSource::Saved,
            }],
            ffu_repository: vec![
                FfuEntry {
                    platform_id: Some("Nokia.MSM8974.P6180".to_owned()),
                    firmware_version: Some("02540.00019.14522.26000".to_owned()),
                    os_version: Some("6.3.9651.2".to_owned()),
                    path: Some(r"C:\Images\A & B <1>.ffu".to_owned()),
                },
                FfuEntry::default(),
            ],
            sec_wim_repository: vec![SecWimEntry {
                firmware_version: Some(String::new()),
                path: Some(r"C:\Images\mmos.secwim".to_owned()),
            }],
            emergency_repository: vec![
                EmergencyFileEntry {
                    phone_type: Some("RM-1045".to_owned()),
                    root_key_hash: Some(vec![0x80, 0x0E, 0xEB, 0x50]),
                    programmer_path: Some(r"C:\E\MPRG8974_fh.ede".to_owned()),
                    payload_path: None,
                },
                EmergencyFileEntry {
                    root_key_hash: Some(Vec::new()),
                    ..EmergencyFileEntry::default()
                },
            ],
        }
    }

    const SAMPLE_XML: &str = concat!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n",
        "<WPinternalsConfig>\r\n",
        "  <FlashProfiles>\r\n",
        "    <FlashProfile>\r\n",
        "      <Type>RM-1045</Type>\r\n",
        "      <PlatformID>Nokia.MSM8974.P6180.2.2</PlatformID>\r\n",
        "      <PhoneFirmware>02540.00019.14522.26000</PhoneFirmware>\r\n",
        "      <FfuFirmware>02540.00019.14522.26000</FfuFirmware>\r\n",
        "      <Profile>AQAABAAAAAYAAw==</Profile>\r\n",
        "    </FlashProfile>\r\n",
        "  </FlashProfiles>\r\n",
        "  <FFURepository>\r\n",
        "    <FFUEntry>\r\n",
        "      <PlatformID>Nokia.MSM8974.P6180</PlatformID>\r\n",
        "      <FirmwareVersion>02540.00019.14522.26000</FirmwareVersion>\r\n",
        "      <OSVersion>6.3.9651.2</OSVersion>\r\n",
        "      <Path>C:\\Images\\A &amp; B &lt;1&gt;.ffu</Path>\r\n",
        "    </FFUEntry>\r\n",
        "    <FFUEntry />\r\n",
        "  </FFURepository>\r\n",
        "  <SecWimRepository>\r\n",
        "    <SecWimEntry>\r\n",
        "      <FirmwareVersion />\r\n",
        "      <Path>C:\\Images\\mmos.secwim</Path>\r\n",
        "    </SecWimEntry>\r\n",
        "  </SecWimRepository>\r\n",
        "  <EmergencyRepository>\r\n",
        "    <EmergencyFileEntry>\r\n",
        "      <Type>RM-1045</Type>\r\n",
        "      <ProgrammerPath>C:\\E\\MPRG8974_fh.ede</ProgrammerPath>\r\n",
        "      <RKH>800EEB50</RKH>\r\n",
        "    </EmergencyFileEntry>\r\n",
        "    <EmergencyFileEntry>\r\n",
        "      <RKH />\r\n",
        "    </EmergencyFileEntry>\r\n",
        "  </EmergencyRepository>\r\n",
        "</WPinternalsConfig>"
    );

    #[test]
    fn writes_what_the_app_writes_and_reads_it_back() {
        let config = sample();
        assert_eq!(config.to_xml().unwrap(), SAMPLE_XML);
        assert_eq!(Config::from_bytes(SAMPLE_XML.as_bytes()).unwrap(), config);
        assert_eq!(
            Config::default().to_xml().unwrap(),
            concat!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<WPinternalsConfig>\r\n",
                "  <FlashProfiles />\r\n  <FFURepository />\r\n  <SecWimRepository />\r\n",
                "  <EmergencyRepository />\r\n</WPinternalsConfig>"
            )
        );
    }

    #[test]
    fn reads_a_file_that_was_edited_by_hand() {
        let config = Config::from_xml(concat!(
            "<WPinternalsConfig>\n",
            "  <!-- lists in another order, one of them twice, with things that are not known -->\n",
            "  <Unknown><Deep>x</Deep></Unknown>\n",
            "  <FFURepository>\n",
            "    <FFUEntry><Path>b</Path><Path>ignored</Path><Extra/><PlatformID>P</PlatformID></FFUEntry>\n",
            "    <SecWimEntry><Path>not an FFU</Path></SecWimEntry>\n",
            "  </FFURepository>\n",
            "  <EmergencyRepository>\n",
            "    <EmergencyFileEntry><RKH> ab CD</RKH></EmergencyFileEntry>\n",
            "    <EmergencyFileEntry><RKH>  </RKH></EmergencyFileEntry>\n",
            "  </EmergencyRepository>\n",
            "  <FFURepository><FFUEntry><Path>c</Path></FFUEntry></FFURepository>\n",
            "  <FlashProfiles><FlashProfile><PlatformID>P</PlatformID></FlashProfile></FlashProfiles>\n",
            "</WPinternalsConfig>\n"
        ))
        .unwrap();
        assert_eq!(config.ffu_repository.len(), 2);
        assert_eq!(config.ffu_repository[0].path.as_deref(), Some("b"));
        assert_eq!(config.ffu_repository[0].platform_id.as_deref(), Some("P"));
        assert_eq!(config.ffu_repository[1].path.as_deref(), Some("c"));
        assert!(config.sec_wim_repository.is_empty());
        // Whatever is between the tags is taken two characters at a time.
        assert_eq!(
            config.emergency_repository[0].root_key_hash.as_deref(),
            Some(&[0x0A, 0xA0, 0xCD][..])
        );
        assert_eq!(
            config.emergency_repository[1].root_key_hash.as_deref(),
            Some(&[][..])
        );
        assert_eq!(config.flash_profiles[0].settings, FlashSettings::default());
        assert!(!config.flash_profiles[0].is_valid());
    }

    #[test]
    fn refuses_files_that_are_something_else() {
        for text in [
            "",
            "<Other/>",
            "<wpinternalsconfig/>",
            "<WPinternalsConfig xmlns='urn:x'/>",
            "<WPinternalsConfig><FlashProfiles><FlashProfile><Profile>x</Profile></FlashProfile></FlashProfiles></WPinternalsConfig>",
            "<WPinternalsConfig><EmergencyRepository><EmergencyFileEntry><RKH>ABC</RKH></EmergencyFileEntry></EmergencyRepository></WPinternalsConfig>",
            "<WPinternalsConfig><FFURepository><FFUEntry><Path><b/></Path></FFUEntry></FFURepository></WPinternalsConfig>",
            "<?xml version='1.0' encoding='utf-16'?><WPinternalsConfig/>",
            "<?xml version='1.0' encoding='iso-8859-1'?><WPinternalsConfig/>",
            "<WPinternalsConfig>",
        ] {
            assert!(Config::from_xml(text).is_err(), "{text:?} was accepted");
        }
        assert_eq!(
            Config::from_xml("<?xml version='1.0' encoding='UTF-8'?><WPinternalsConfig/>").unwrap(),
            Config::default()
        );
    }

    #[test]
    fn reads_other_encodings_by_their_byte_order_mark() {
        let text = "<WPinternalsConfig><FFURepository><FFUEntry><Path>é😀</Path></FFUEntry></FFURepository></WPinternalsConfig>";
        let expected = Some("é😀");
        let path = |bytes: &[u8]| {
            Config::from_bytes(bytes).unwrap().ffu_repository[0]
                .path
                .clone()
        };

        let mut utf8 = vec![0xEF, 0xBB, 0xBF];
        utf8.extend_from_slice(text.as_bytes());
        assert_eq!(path(&utf8).as_deref(), expected);

        let mut utf16le = vec![0xFF, 0xFE];
        utf16le.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(path(&utf16le).as_deref(), expected);

        let mut utf16be = vec![0xFE, 0xFF];
        utf16be.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        assert_eq!(path(&utf16be).as_deref(), expected);

        let mut utf32le = vec![0xFF, 0xFE, 0x00, 0x00];
        utf32le.extend(text.chars().flat_map(|c| u32::from(c).to_le_bytes()));
        assert_eq!(path(&utf32le).as_deref(), expected);

        // Latin-1 bytes are not UTF-8: each becomes U+FFFD.
        let latin1 = b"<WPinternalsConfig><FFURepository><FFUEntry><Path>\xE9</Path></FFUEntry></FFURepository></WPinternalsConfig>";
        assert_eq!(path(latin1).as_deref(), Some("\u{FFFD}"));
    }

    #[test]
    fn text_that_cannot_be_written_is_refused_before_anything_is_written() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("sub").join("WPInternals.config");
        let mut config = sample();
        config.save(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), SAMPLE_XML.as_bytes());
        assert_eq!(Config::load(&path).unwrap(), config);

        config.ffu_repository[0].path = Some("a\u{1}b".to_owned());
        assert!(matches!(
            config.save(&path),
            Err(Error::UnwritableCharacter { character: 1, .. })
        ));
        assert_eq!(std::fs::read(&path).unwrap(), SAMPLE_XML.as_bytes());

        assert_eq!(
            Config::load(folder.path().join("missing.config")).unwrap(),
            Config::default()
        );
        // A folder is not a settings file either.
        assert_eq!(Config::load(folder.path()).unwrap(), Config::default());
    }

    #[test]
    fn profiles_are_set_and_found() {
        let mut config = Config::default();
        let platform = Some("P.1.0");
        config.set_profile(
            Some("RM-1"),
            platform,
            Some("059X"),
            Some("1.0"),
            Some("2.0"),
            settings(1, 2),
        );
        config.set_profile(
            Some("RM-1"),
            platform,
            None,
            Some("1.0"),
            Some("3.0"),
            settings(3, 4),
        );
        assert_eq!(config.flash_profiles.len(), 2);

        // Same phone and FFU in another case: the saved profile is updated.
        config.set_profile(
            Some("other"),
            Some("p.1.0"),
            None,
            Some("1.0"),
            Some("3.0"),
            settings(5, 6),
        );
        assert_eq!(config.flash_profiles.len(), 2);
        assert_eq!(config.flash_profiles[1].settings, settings(5, 6));
        assert_eq!(config.flash_profiles[1].phone_type.as_deref(), Some("RM-1"));

        // Without the firmware of the FFU the first profile of the phone is taken.
        config.set_profile(None, platform, None, Some("1.0"), None, settings(7, 8));
        assert_eq!(config.flash_profiles.len(), 2);
        assert_eq!(config.flash_profiles[0].settings, settings(7, 8));
        assert_eq!(
            config.flash_profiles[0].product_code.as_deref(),
            Some("059X")
        );

        assert_eq!(
            config
                .find_saved_profile(platform, Some("1.0"), Some("3.0"))
                .unwrap()
                .settings,
            settings(5, 6)
        );
        assert!(
            config
                .find_saved_profile(platform, Some("1.0"), Some(""))
                .is_none()
        );
        assert!(
            config
                .find_saved_profile(platform, Some("1.1"), None)
                .is_none()
        );
    }

    #[test]
    fn entries_are_added_once_and_removed_by_path() {
        let mut config = Config::default();
        let added = config.add_ffu(r"X:\Images\One.ffu", Some("P"), Some("1"), None);
        assert!(added.changed());
        assert_eq!(
            added.messages(),
            [
                "Adding FFU to repository: X:\\Images\\One.ffu",
                "Platform ID: P",
                "Firmware version: 1"
            ]
        );
        let again = config.add_ffu(r"x:\images\ONE.FFU", Some("P"), Some("1"), Some("10.0"));
        assert_eq!(again, Change::FfuAlreadyPresent);
        assert!(!again.changed());
        // Platform ID and firmware are compared exactly, the path is not.
        assert!(
            config
                .add_ffu(r"X:\Images\One.ffu", Some("p"), Some("1"), None)
                .changed()
        );
        assert!(
            config
                .add_ffu("X:/Images/One.ffu", Some("P"), Some("1"), None)
                .changed()
        );
        assert!(config.contains_ffu(r"X:\IMAGES\ONE.FFU"));
        assert_eq!(
            config.remove_ffu(r"X:\IMAGES\one.FFU"),
            Change::FfuRemoved {
                path: r"X:\IMAGES\one.FFU".to_owned(),
                count: 2
            }
        );
        assert_eq!(
            config.remove_ffu(r"X:\IMAGES\one.FFU"),
            Change::FfuNotPresent
        );
        assert_eq!(config.ffu_repository.len(), 1);

        assert!(config.add_sec_wim("a.secwim", None).changed());
        assert!(!config.add_sec_wim("A.SECWIM", None).changed());
        assert!(config.add_sec_wim("a.secwim", Some("1")).changed());
        assert!(config.remove_sec_wim("A.secwim").changed());
        assert!(config.sec_wim_repository.is_empty());
    }

    #[test]
    fn emergency_files_are_added_updated_and_removed() {
        let mut config = Config::default();
        let hash = || Ok(Some(vec![1, 2, 3]));
        let added = config
            .add_emergency(Some("RM-1"), "a.ede", None, hash)
            .unwrap();
        assert!(matches!(added, Change::EmergencyAdded(_)));
        assert_eq!(
            added.messages(),
            ["Adding emergency files to repository: a.ede", "Type: RM-1"]
        );
        assert_eq!(
            config.emergency_repository[0].root_key_hash.as_deref(),
            Some(&[1, 2, 3][..])
        );

        // The hash is not asked for again when the entry is there.
        let no_hash = || -> Result<Option<Vec<u8>>> { panic!("not needed") };
        assert_eq!(
            config
                .add_emergency(Some("RM-1"), "A.EDE", None, no_hash)
                .unwrap(),
            Change::EmergencyAlreadyPresent
        );
        assert_eq!(
            config
                .add_emergency(Some("RM-1"), "A.EDE", Some("a.edp"), no_hash)
                .unwrap(),
            Change::EmergencyPayloadUpdated {
                payload_path: "a.edp".to_owned()
            }
        );
        assert_eq!(
            config
                .add_emergency(Some("RM-1"), "a.ede", Some("A.EDP"), no_hash)
                .unwrap(),
            Change::EmergencyAlreadyPresent
        );
        // A payload is never taken away again.
        assert_eq!(
            config
                .add_emergency(Some("RM-1"), "a.ede", None, no_hash)
                .unwrap(),
            Change::EmergencyAlreadyPresent
        );
        assert!(config.has_emergency("RM-1", "A.ede", Some("a.EDP")));
        assert!(!config.has_emergency("RM-1", "a.ede", None));

        // The type is compared exactly: this is another entry.
        assert!(
            config
                .add_emergency(Some("rm-1"), "a.ede", None, hash)
                .unwrap()
                .changed()
        );
        // A programmer that cannot be read is not added.
        let failing = || Err(Error::RootKeyHashLength);
        assert!(
            config
                .add_emergency(Some("RM-2"), "b.ede", None, failing)
                .is_err()
        );
        assert_eq!(config.emergency_repository.len(), 2);

        assert_eq!(
            config.remove_emergency("A.EDE"),
            Change::EmergencyRemoved {
                path: "A.EDE".to_owned(),
                count: 2
            }
        );
        assert_eq!(
            config.remove_emergency("A.EDE"),
            Change::EmergencyNotPresent
        );
    }

    fn emergency(phone_type: &str, hash: Option<&[u8]>, programmer: &str) -> EmergencyFileEntry {
        EmergencyFileEntry {
            phone_type: Some(phone_type.to_owned()),
            root_key_hash: hash.map(<[u8]>::to_vec),
            programmer_path: Some(programmer.to_owned()),
            payload_path: None,
        }
    }

    #[test]
    fn programmer_lookup() {
        let config = Config {
            emergency_repository: vec![
                emergency("RM-1", Some(&[1]), "gone.ede"),
                emergency("RM-1", Some(&[1]), "one.ede"),
                emergency("RM-2", Some(&[2]), "two-a.ede"),
                emergency("RM-3", Some(&[2]), "two-b.ede"),
                emergency("RM-4", None, "unsigned.ede"),
                emergency("RM-5", Some(&[]), "empty.ede"),
            ],
            ..Config::default()
        };
        let exists = |path: &str| path != "gone.ede";
        let find = |hash: Option<&[u8]>, phone_type: Option<&str>| {
            config.programmer_path_where(hash, phone_type, &exists)
        };
        // One programmer with the hash: the type does not matter.
        assert_eq!(find(Some(&[1]), Some("RM-9")), Some("one.ede"));
        // Several: the type decides, or else the first.
        assert_eq!(find(Some(&[2]), Some("RM-3")), Some("two-b.ede"));
        assert_eq!(find(Some(&[2]), Some("RM-9")), Some("two-a.ede"));
        assert_eq!(find(Some(&[2]), Some("rm-3")), Some("two-a.ede"));
        // None: the first of the type whose file is there.
        assert_eq!(find(Some(&[9]), Some("RM-1")), Some("one.ede"));
        assert_eq!(find(Some(&[9]), Some("RM-3")), Some("two-b.ede"));
        assert_eq!(find(Some(&[9]), Some("rm-3")), None);
        assert_eq!(find(Some(&[9]), None), None);
        // A missing hash and an empty hash are hashes like any other.
        assert_eq!(find(None, Some("RM-9")), Some("unsigned.ede"));
        assert_eq!(find(Some(&[]), None), Some("empty.ede"));
    }

    fn ffu(
        platform: Option<&str>,
        firmware: Option<&str>,
        os: Option<&str>,
        path: &str,
    ) -> FfuEntry {
        FfuEntry {
            platform_id: platform.map(str::to_owned),
            firmware_version: firmware.map(str::to_owned),
            os_version: os.map(str::to_owned),
            path: Some(path.to_owned()),
        }
    }

    #[test]
    fn ffu_lookups() {
        let mut config = Config {
            ffu_repository: vec![
                ffu(
                    Some("Nokia.MSM8974.P6180"),
                    Some("1"),
                    Some("6.3.9651.2"),
                    "gone.ffu",
                ),
                ffu(
                    Some("NOKIA.msm8974.P6180"),
                    Some("2"),
                    Some("10.0.1.2"),
                    "a.ffu",
                ),
                ffu(
                    Some("Nokia.MSM8974.P6180.2.2"),
                    Some("3"),
                    Some("10.0.1.2"),
                    "b.ffu",
                ),
                ffu(
                    Some("Nokia.MSM8974.P6180.2.2.1"),
                    Some("4"),
                    None,
                    "longer.ffu",
                ),
                ffu(
                    Some("Nokia.MSM8226"),
                    Some("5"),
                    Some("6.3.9651.2"),
                    "other.ffu",
                ),
                ffu(None, Some("6"), Some("6.3.9651.2"), "no-platform.ffu"),
            ],
            ..Config::default()
        };
        let exists = |path: &str| path != "gone.ffu";
        let paths = |entries: Vec<&FfuEntry>| -> Vec<String> {
            entries
                .iter()
                .map(|entry| entry.path.clone().unwrap())
                .collect()
        };
        let platform = "Nokia.MSM8974.P6180.2.2";
        assert_eq!(
            paths(config.profile_ffus_where(platform, &exists)),
            ["a.ffu", "b.ffu"]
        );
        assert!(config.profile_ffus_where("Other", &exists).is_empty());

        // Without a known profile the first one that fits is taken.
        let select = |config: &Config| {
            config
                .select_profile_ffu_where(platform, Some("9.9"), &exists)
                .and_then(|entry| entry.path.clone())
        };
        assert_eq!(select(&config).as_deref(), Some("a.ffu"));
        config.set_profile(
            None,
            Some(platform),
            None,
            Some("9.9"),
            Some("3"),
            settings(1, 2),
        );
        assert_eq!(select(&config).as_deref(), Some("b.ffu"));
        assert!(
            config
                .select_profile_ffu_where("Other", None, &exists)
                .is_none()
        );

        // An empty platform ID is the start of every platform ID.
        config
            .ffu_repository
            .push(ffu(Some(""), None, None, "any.ffu"));
        assert_eq!(
            paths(config.profile_ffus_where("Other", &exists)),
            ["any.ffu"]
        );

        // Donors are not checked for being there.
        let donors = config.donor_ffus(|version| version == "6.3.9651.2");
        assert_eq!(paths(donors), ["gone.ffu", "other.ffu", "no-platform.ffu"]);
    }

    #[test]
    fn sec_wim_lookup() {
        let config = Config {
            sec_wim_repository: vec![
                SecWimEntry {
                    firmware_version: Some("1.0".to_owned()),
                    path: Some("gone.secwim".to_owned()),
                },
                SecWimEntry {
                    firmware_version: Some("1.0".to_owned()),
                    path: Some("a.secwim".to_owned()),
                },
                SecWimEntry {
                    firmware_version: None,
                    path: Some("b.secwim".to_owned()),
                },
            ],
            ..Config::default()
        };
        let exists = |path: &str| path != "gone.secwim";
        assert_eq!(
            config.sec_wim_path_where(Some("1.0"), &exists),
            Some("a.secwim")
        );
        assert_eq!(config.sec_wim_path_where(None, &exists), Some("b.secwim"));
        assert_eq!(config.sec_wim_path_where(Some("2.0"), &exists), None);
    }

    #[test]
    fn repository_listing() {
        let config = Config {
            ffu_repository: vec![
                ffu(Some("P"), Some("1"), Some("2"), "a.ffu"),
                ffu(Some("Q"), None, None, "gone.ffu"),
            ],
            emergency_repository: vec![
                emergency("RM-1", None, "a.ede"),
                EmergencyFileEntry {
                    payload_path: Some("gone.edp".to_owned()),
                    ..emergency("RM-2", None, "gone.ede")
                },
            ],
            ..Config::default()
        };
        let exists = |path: &str| !path.starts_with("gone");
        assert_eq!(
            config.describe_repository_where(&exists),
            [
                "",
                "FFU Repository:",
                "",
                "FFU 0:",
                "File: a.ffu",
                "Platform ID: P",
                "Firmware version: 1",
                "OS version: 2",
                "",
                "FFU 1:",
                "File: gone.ffu (file is missing)",
                "Platform ID: Q",
                "",
                "Emergency Repository:",
                "",
                "Emergency 0:",
                "Type: RM-1",
                "Programmer file: a.ede",
                "",
                "Emergency 1:",
                "Type: RM-2",
                "Programmer file: gone.ede (file is missing)",
                "Payload file: gone.edp (file is missing)",
            ]
        );
    }
}
