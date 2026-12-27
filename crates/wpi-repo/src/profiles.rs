//! Lists of flashing profiles: the one that comes with the app, and the
//! files that carry saved profiles to another PC.
//!
//! More than one setting can be accepted by the same phone. The scan saves
//! the first one the phone accepts, and that is not always one that carries
//! a long flash. See the note in `Assets\FlashProfiles.xml`.

use std::fmt;
use std::path::Path;
use std::sync::OnceLock;

use crate::config::{Config, for_each_child, read_profile, write_profile};
use crate::profile::{FlashProfile, ProfileSource};
use crate::xml::{self, Reader, Writer};
use crate::{Error, Result};

/// The list that comes with the app: `assets/FlashProfiles.xml`. It started as
/// `Assets\FlashProfiles.xml` of the C# app; `tools/shared_profiles.py` adds
/// the confirmed shared profiles.
const BUILT_IN_XML: &str = include_str!("../../../assets/FlashProfiles.xml");

/// The flashing profiles that come with the app. Entries of the list that
/// are not valid are left out.
pub fn built_in() -> &'static [FlashProfile] {
    static BUILT_IN: OnceLock<Vec<FlashProfile>> = OnceLock::new();
    BUILT_IN.get_or_init(|| {
        // The C# app goes on without built-in profiles when its list cannot
        // be read. A test makes sure that the list can be read.
        let mut profiles = read_list(BUILT_IN_XML.as_bytes()).unwrap_or_default();
        profiles.retain(FlashProfile::is_valid);
        for profile in &mut profiles {
            profile.source = ProfileSource::BuiltIn;
        }
        profiles
    })
}

/// The built-in profile for a phone and an FFU. Without `ffu_firmware` the
/// first built-in profile of the phone is taken.
pub fn find_built_in(
    platform_id: Option<&str>,
    phone_firmware: Option<&str>,
    ffu_firmware: Option<&str>,
) -> Option<&'static FlashProfile> {
    built_in()
        .iter()
        .find(|profile| profile.matches(platform_id, phone_firmware, ffu_firmware))
}

/// Reads the content of a file with flashing profiles: the format of
/// exported profiles, and of the list that comes with the app.
///
/// The profiles come out as they are in the file, valid or not. The file
/// can be UTF-8 or UTF-16, with or without a byte order mark.
pub fn read_list(bytes: &[u8]) -> Result<Vec<FlashProfile>> {
    let (text, family) = xml::decode_strict(bytes)?;
    let mut reader = Reader::new(&text, true)?;
    xml::check_declared_encoding(&reader, family)?;
    let root = reader.root()?;
    if !root.is("FlashProfiles") {
        return Err(reader.error(
            root.position,
            format!(
                "<{}> is not the root element of a file with flashing profiles",
                root.local
            ),
        ));
    }
    reader.check_type(&root, "FlashProfileList")?;
    if reader.is_nil(&root)? {
        return Err(reader.error(root.position, "the root element stands for no value"));
    }
    let mut profiles = Vec::new();
    for_each_child(&mut reader, &root, |reader, child| {
        if !child.is("FlashProfile") {
            return reader.skip(child);
        }
        reader.check_type(child, "FlashProfile")?;
        // xsi:nil on a profile is not looked at here, unlike in the settings
        // file: the C# reads the content all the same.
        profiles.push(read_profile(reader, child)?);
        Ok(())
    })?;
    reader.finish_like_serializer(&root)?;
    Ok(profiles)
}

/// The text of a file with these flashing profiles, as the C# app writes it.
pub fn write_list(profiles: &[FlashProfile]) -> Result<String> {
    let mut writer = Writer::new();
    writer.element("FlashProfiles", |writer| {
        profiles
            .iter()
            .try_for_each(|profile| write_profile(writer, profile))
    })?;
    Ok(writer.finish())
}

/// The profiles that an export writes: the valid ones that are saved on this
/// PC, without their product code. It is not needed to find the profile
/// again, and it says where a phone was sold.
pub fn exported(config: &Config) -> Vec<FlashProfile> {
    config
        .flash_profiles
        .iter()
        .filter(|profile| profile.is_valid())
        .map(|profile| FlashProfile {
            product_code: None,
            source: ProfileSource::Saved,
            ..profile.clone()
        })
        .collect()
}

/// Writes the profiles that are saved on this PC to a file. Returns how
/// many. See [`exported`].
pub fn export(config: &Config, path: impl AsRef<Path>) -> Result<usize> {
    let path = path.as_ref();
    let profiles = exported(config);
    let text = write_list(&profiles)?;
    std::fs::write(path, text).map_err(|source| Error::io(path, source))?;
    Ok(profiles.len())
}

/// The line that the C# app logs after an export.
pub fn export_message(count: usize, path: &str) -> String {
    format!("Exported {} to: {path}", count_text(count))
}

/// What an import of flashing profiles did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportResult {
    /// How many profiles were added to the saved ones.
    pub added: usize,
    /// How many were left out because a profile for the same phone and FFU
    /// is saved already.
    pub already_known: usize,
    /// How many were left out because their values are not valid.
    pub not_valid: usize,
}

impl fmt::Display for ImportResult {
    /// The text that the C# app shows for the result.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.added + self.already_known + self.not_valid == 0 {
            return f.write_str("There are no flashing profiles in that file.");
        }
        write!(f, "Imported {}.", count_text(self.added))?;
        if self.already_known > 0 {
            write!(f, " {} already saved on this PC.", self.already_known)?;
        }
        if self.not_valid > 0 {
            write!(
                f,
                " {} skipped, because the values are not valid.",
                self.not_valid
            )?;
        }
        Ok(())
    }
}

/// Adds profiles to the ones that are saved on this PC.
///
/// A profile that is saved here already stays as it is, because that one was
/// found on a phone that was connected to this PC. The product code of an
/// added profile is dropped.
pub fn import_into(
    config: &mut Config,
    profiles: impl IntoIterator<Item = FlashProfile>,
) -> ImportResult {
    let mut result = ImportResult::default();
    for mut profile in profiles {
        if !profile.is_valid() {
            result.not_valid += 1;
        } else if config
            .find_saved_profile(
                profile.platform_id.as_deref(),
                profile.phone_firmware.as_deref(),
                profile.ffu_firmware.as_deref(),
            )
            .is_some()
        {
            result.already_known += 1;
        } else {
            profile.product_code = None;
            profile.source = ProfileSource::Saved;
            config.flash_profiles.push(profile);
            result.added += 1;
        }
    }
    result
}

/// Adds the profiles of a file to the ones that are saved on this PC. See
/// [`import_into`]. A file that cannot be read as a list of profiles gives
/// [`Error::NotAProfileList`], and nothing is added.
pub fn import(config: &mut Config, path: impl AsRef<Path>) -> Result<ImportResult> {
    let path = path.as_ref();
    let profiles = std::fs::read(path)
        .map_err(|source| Error::io(path, source))
        .and_then(|bytes| read_list(&bytes))
        .map_err(|error| Error::NotAProfileList(Box::new(error)))?;
    Ok(import_into(config, profiles))
}

/// The line that the C# app logs after an import.
pub fn import_message(result: &ImportResult, path: &str) -> String {
    format!("Flashing profiles from {path}: {result}")
}

/// `1 flashing profile`, `2 flashing profiles`.
pub fn count_text(count: usize) -> String {
    format!(
        "{count} flashing profile{}",
        if count == 1 { "" } else { "s" }
    )
}

/// The explanation that the C# app shows next to the buttons for import and
/// export.
pub fn summary(config: &Config) -> String {
    format!(
        "A flashing profile is what the scan before the first flash of a phone finds. With the profile of someone who has the same phone and firmware, that scan is not needed. {}",
        totals(config)
    )
}

/// How many profiles are saved and how many come with the app, as text.
pub fn totals(config: &Config) -> String {
    format!(
        "Saved on this PC: {}. Built in: {}.",
        config.flash_profiles.len(),
        built_in().len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::FlashSettings;

    fn profile(platform: &str, phone: &str, ffu: &str, fill: u32, header: u32) -> FlashProfile {
        FlashProfile {
            phone_type: Some("RM-1".to_owned()),
            platform_id: Some(platform.to_owned()),
            product_code: Some("059X".to_owned()),
            phone_firmware: Some(phone.to_owned()),
            ffu_firmware: Some(ffu.to_owned()),
            settings: FlashSettings {
                fill_size: fill,
                header_size: header,
                assume_image_header_falls_in_gap: true,
                allocate_async_buffers_on_phone: false,
            },
            source: ProfileSource::Saved,
        }
    }

    #[test]
    fn the_list_of_the_app_can_be_read() {
        let all = read_list(BUILT_IN_XML.as_bytes()).unwrap();
        assert!(!all.is_empty());
        let valid = built_in();
        assert_eq!(
            valid.len(),
            all.iter().filter(|profile| profile.is_valid()).count()
        );
        assert!(
            valid
                .iter()
                .all(|profile| profile.source == ProfileSource::BuiltIn)
        );

        let first = &valid[0];
        let found = find_built_in(
            first
                .platform_id
                .as_deref()
                .map(str::to_lowercase)
                .as_deref(),
            first.phone_firmware.as_deref(),
            None,
        );
        assert_eq!(found, Some(first));
        assert!(find_built_in(Some("No.Such.Platform"), Some("1"), None).is_none());
    }

    #[test]
    fn export_leaves_out_what_is_not_valid_and_the_product_code() {
        let config = Config {
            flash_profiles: vec![
                profile("P.1", "1.0", "2.0", 0x40000, 0x60000),
                profile("P.1", "1.0", "", 0x40000, 0x60000),
                profile("P.2", "1.0", "2.0", 0x60000, 0x40000),
            ],
            ..Config::default()
        };
        let list = exported(&config);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].product_code, None);
        let text = write_list(&list).unwrap();
        assert_eq!(
            text,
            concat!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<FlashProfiles>\r\n  <FlashProfile>\r\n",
                "    <Type>RM-1</Type>\r\n    <PlatformID>P.1</PlatformID>\r\n",
                "    <PhoneFirmware>1.0</PhoneFirmware>\r\n    <FfuFirmware>2.0</FfuFirmware>\r\n",
                "    <Profile>AQAABAAAAAYAAQ==</Profile>\r\n  </FlashProfile>\r\n</FlashProfiles>"
            )
        );
        assert_eq!(read_list(text.as_bytes()).unwrap(), list);
        assert_eq!(
            write_list(&[]).unwrap(),
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<FlashProfiles />"
        );
        assert_eq!(
            export_message(1, "x.xml"),
            "Exported 1 flashing profile to: x.xml"
        );
        assert_eq!(
            export_message(0, "x.xml"),
            "Exported 0 flashing profiles to: x.xml"
        );
    }

    #[test]
    fn import_adds_what_is_new_and_valid() {
        let mut config = Config {
            flash_profiles: vec![profile("P.1", "1.0", "2.0", 1, 2)],
            ..Config::default()
        };
        let result = import_into(
            &mut config,
            [
                profile("p.1", "1.0", "2.0", 0x40000, 0x60000),
                profile("P.1", "1.0", "3.0", 0x40000, 0x60000),
                profile("P.1", "1.0", "3.0", 0x60000, 0x80000),
                profile("P.2", " ", "3.0", 0x40000, 0x60000),
                profile("P.3", "1.0", "3.0", 5, 5),
            ],
        );
        assert_eq!(
            result,
            ImportResult {
                added: 1,
                already_known: 2,
                not_valid: 2
            }
        );
        assert_eq!(
            result.to_string(),
            "Imported 1 flashing profile. 2 already saved on this PC. 2 skipped, because the values are not valid."
        );
        assert_eq!(config.flash_profiles.len(), 2);
        // The saved profile was not touched, and the new one lost its product code.
        assert_eq!(config.flash_profiles[0].settings.fill_size, 1);
        assert_eq!(config.flash_profiles[1].product_code, None);
        assert_eq!(config.flash_profiles[1].settings.fill_size, 0x40000);

        assert_eq!(
            ImportResult::default().to_string(),
            "There are no flashing profiles in that file."
        );
        assert_eq!(
            import_message(
                &ImportResult {
                    added: 2,
                    ..ImportResult::default()
                },
                "x.xml"
            ),
            "Flashing profiles from x.xml: Imported 2 flashing profiles."
        );
    }

    #[test]
    fn list_files_in_other_shapes() {
        let item = "<FlashProfile><PlatformID>P</PlatformID><PhoneFirmware>1</PhoneFirmware><FfuFirmware>2</FfuFirmware><Profile>AQAABAAAAAYAAw==</Profile></FlashProfile>";
        let document =
            format!("<FlashProfiles>{item}<Other/>text{item}</FlashProfiles>trailing text");
        assert_eq!(read_list(document.as_bytes()).unwrap().len(), 2);

        // UTF-16, with and without a byte order mark.
        let declared = format!("<?xml version=\"1.0\" encoding=\"utf-16\"?>{document}");
        let little: Vec<u8> = declared.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let big: Vec<u8> = declared.encode_utf16().flat_map(u16::to_be_bytes).collect();
        assert_eq!(read_list(&little).unwrap().len(), 2);
        assert_eq!(read_list(&big).unwrap().len(), 2);
        let mut marked = vec![0xFF, 0xFE];
        marked.extend_from_slice(&little);
        assert_eq!(read_list(&marked).unwrap().len(), 2);

        // The declaration must agree with the bytes.
        assert!(read_list(declared.as_bytes()).is_err());
        let wrong: Vec<u8> = format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>{document}")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(read_list(&wrong).is_err());

        assert!(read_list(b"<FlashProfiles/>").unwrap().is_empty());
        assert!(read_list(b"<WPinternalsConfig/>").is_err());
        assert!(
            read_list(
                b"<FlashProfiles><FlashProfile><Profile>?</Profile></FlashProfile></FlashProfiles>"
            )
            .is_err()
        );
        assert!(read_list(b"<FlashProfiles>\xE9</FlashProfiles>").is_err());
        assert!(read_list(b"").is_err());
    }

    #[test]
    fn import_and_export_through_files() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("profiles.xml");
        let source = Config {
            flash_profiles: vec![profile("P.1", "1.0", "2.0", 0x40000, 0x60000)],
            ..Config::default()
        };
        assert_eq!(export(&source, &path).unwrap(), 1);

        let mut target = Config::default();
        let result = import(&mut target, &path).unwrap();
        assert_eq!(result.added, 1);
        assert_eq!(import(&mut target, &path).unwrap().already_known, 1);
        assert_eq!(target.flash_profiles.len(), 1);

        let missing = import(&mut target, folder.path().join("missing.xml"));
        assert!(matches!(missing, Err(Error::NotAProfileList(_))));
        std::fs::write(&path, "not xml").unwrap();
        assert!(matches!(
            import(&mut target, &path),
            Err(Error::NotAProfileList(_))
        ));
        assert_eq!(target.flash_profiles.len(), 1);
    }

    #[test]
    fn texts() {
        assert_eq!(count_text(0), "0 flashing profiles");
        assert_eq!(count_text(1), "1 flashing profile");
        let config = Config::default();
        assert!(totals(&config).starts_with("Saved on this PC: 0. Built in: "));
        assert!(summary(&config).ends_with(&totals(&config)));
    }
}
