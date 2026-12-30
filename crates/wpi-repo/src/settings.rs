//! The three settings that the C# app keeps in the Windows registry, under
//! `HKEY_CURRENT_USER\Software\WPInternals`: the folder for downloads,
//! whether the user agreed to share flashing results, and the random number
//! that tells the reports of this install from those of others.
//!
//! [`SettingsStore`] is where they are kept. [`FileSettings`] keeps them in
//! a small JSON file and works on every system. It does not share the values
//! with the C# app on Windows; an implementation that does has to use the
//! registry values that are named at the methods of the trait.

use std::path::{Path, PathBuf};

use wpi_bytes::Guid;

use crate::json::{Escaping, Json, write_string};
use crate::{Error, Result};

/// Where the settings of one user are kept.
pub trait SettingsStore {
    /// The folder for downloads, when one was chosen.
    ///
    /// Registry value `DownloadFolder`, a string.
    fn download_folder(&self) -> Result<Option<String>>;

    /// Stores the folder for downloads.
    fn set_download_folder(&mut self, folder: &str) -> Result<()>;

    /// Whether the user agreed to share flashing results. `None` when the
    /// user was not asked yet.
    ///
    /// Registry value `ShareFlashResults`, a 32-bit number: 0 is no,
    /// anything else is yes, and a value that is missing or of another kind
    /// is "not asked yet".
    fn share_flash_results(&self) -> Result<Option<bool>>;

    /// Stores the answer of the user, or takes it away again with `None`.
    /// The C# app writes 1 or 0, and deletes the value for `None`.
    fn set_share_flash_results(&mut self, share: Option<bool>) -> Result<()>;

    /// The stored install ID, whatever it is.
    ///
    /// Registry value `FlashResultsInstallId`, a string.
    fn install_id(&self) -> Result<Option<String>>;

    /// Stores the install ID.
    fn set_install_id(&mut self, id: &str) -> Result<()>;
}

/// The folder for downloads: the one that was chosen, or `default_folder`.
/// See [`Locations::default_download_folder`](crate::Locations).
pub fn download_folder(store: &dyn SettingsStore, default_folder: &str) -> Result<String> {
    Ok(store
        .download_folder()?
        .unwrap_or_else(|| default_folder.to_owned()))
}

/// Chooses the folder for downloads. The folder is made when it is not there
/// yet. When that fails, `default_folder` is made and chosen instead, as the
/// C# app does it. Returns the folder that was stored.
pub fn choose_download_folder(
    store: &mut dyn SettingsStore,
    folder: &str,
    default_folder: &str,
) -> Result<String> {
    let usable = !folder.is_empty()
        && (std::fs::create_dir_all(folder).is_ok() || Path::new(folder).is_dir())
        && Path::new(folder).is_dir();
    let chosen = if usable {
        folder
    } else {
        std::fs::create_dir_all(default_folder)
            .map_err(|source| Error::io(default_folder, source))?;
        default_folder
    };
    store.set_download_folder(chosen)?;
    Ok(chosen.to_owned())
}

/// Whether how custom flashes go is shared: on until the user turns it off.
/// Settings that cannot be read may hold a no, so an error must count as one.
pub fn shares_flash_results(store: &dyn SettingsStore) -> Result<bool> {
    Ok(store.share_flash_results()? != Some(false))
}

/// Whether a text has the form of an install ID: a UUID as five groups of
/// hexadecimal digits with hyphens between them. This is the form that the
/// shared profile service asks for.
pub fn is_install_id(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// The install ID: a random number that tells the reports of this install
/// from those of others. It says nothing about the PC or the phone.
///
/// The first call makes one and stores it. A stored value that is not an
/// install ID is replaced. The C# app keeps a stored value in any form that
/// .NET reads as a GUID, also those the service refuses.
pub fn install_id(store: &mut dyn SettingsStore) -> Result<String> {
    if let Some(id) = store.install_id()?
        && is_install_id(&id)
    {
        return Ok(id);
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|error| Error::Random(error.to_string()))?;
    let id = Guid::from_random_bytes(random).to_string();
    store.set_install_id(&id)?;
    Ok(id)
}

/// Settings that are only kept in memory, for tests and for runs that must
/// not leave anything behind.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MemorySettings {
    /// The folder for downloads.
    pub download_folder: Option<String>,
    /// Whether the user agreed to share flashing results.
    pub share_flash_results: Option<bool>,
    /// The install ID.
    pub install_id: Option<String>,
}

impl SettingsStore for MemorySettings {
    fn download_folder(&self) -> Result<Option<String>> {
        Ok(self.download_folder.clone())
    }

    fn set_download_folder(&mut self, folder: &str) -> Result<()> {
        self.download_folder = Some(folder.to_owned());
        Ok(())
    }

    fn share_flash_results(&self) -> Result<Option<bool>> {
        Ok(self.share_flash_results)
    }

    fn set_share_flash_results(&mut self, share: Option<bool>) -> Result<()> {
        self.share_flash_results = share;
        Ok(())
    }

    fn install_id(&self) -> Result<Option<String>> {
        Ok(self.install_id.clone())
    }

    fn set_install_id(&mut self, id: &str) -> Result<()> {
        self.install_id = Some(id.to_owned());
        Ok(())
    }
}

const DOWNLOAD_FOLDER: &str = "downloadFolder";
const SHARE_FLASH_RESULTS: &str = "shareFlashResults";
const INSTALL_ID: &str = "flashResultsInstallId";

/// Settings in a JSON file:
///
/// ```json
/// {
///   "downloadFolder": "/home/user/firmware",
///   "shareFlashResults": true,
///   "flashResultsInstallId": "0f8fad5b-d9cb-469f-a165-70867728950e"
/// }
/// ```
///
/// A member that is missing is a setting that was never made. The file is
/// read for every question and written for every change, so that two
/// running copies of the app see each other's changes, as they do with the
/// registry. Members that this version does not know are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSettings {
    path: PathBuf,
}

/// The members of the file: name, and value as it is written.
type Members = Vec<(String, String)>;

impl FileSettings {
    /// Settings in the file at `path`. The file does not have to be there.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Where the file is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read(&self) -> Result<Members> {
        if !self.path.is_file() {
            return Ok(Vec::new());
        }
        let bytes = std::fs::read(&self.path).map_err(|source| Error::io(&self.path, source))?;
        let not_text = |what: &str| Error::Json {
            offset: 0,
            message: format!("{what} in the settings file is not valid text"),
        };
        let Json::Object(members) = Json::parse(&bytes)? else {
            return Err(Error::Json {
                offset: 0,
                message: "the settings file does not hold a JSON object".to_owned(),
            });
        };
        let mut result: Members = Vec::with_capacity(members.len());
        for member in members {
            let name = member.name.decode().ok_or_else(|| not_text("a name"))?;
            let raw = std::str::from_utf8(member.raw)
                .map_err(|_| not_text("a value"))?
                .to_owned();
            // Of a name that is written twice the last one counts.
            match result.iter_mut().find(|(known, _)| *known == name) {
                Some(existing) => existing.1 = raw,
                None => result.push((name, raw)),
            }
        }
        Ok(result)
    }

    fn write(&self, members: &Members) -> Result<()> {
        let mut text = String::from("{");
        for (index, (name, raw)) in members.iter().enumerate() {
            text.push_str(if index == 0 { "\n  " } else { ",\n  " });
            write_string(&mut text, name, Escaping::Minimal);
            text.push_str(": ");
            text.push_str(raw);
        }
        text.push_str(if members.is_empty() { "}\n" } else { "\n}\n" });
        if let Some(folder) = self
            .path
            .parent()
            .filter(|folder| !folder.as_os_str().is_empty())
        {
            std::fs::create_dir_all(folder).map_err(|source| Error::io(folder, source))?;
        }
        std::fs::write(&self.path, text).map_err(|source| Error::io(&self.path, source))
    }

    /// The value of a member, parsed. A member that is `null` counts as
    /// missing.
    fn get<T>(&self, name: &str, convert: impl Fn(&Json<'_>) -> Option<T>) -> Result<Option<T>> {
        let members = self.read()?;
        let Some((_, raw)) = members.iter().find(|(known, _)| known == name) else {
            return Ok(None);
        };
        match Json::parse(raw.as_bytes())? {
            Json::Null => Ok(None),
            value => convert(&value).map(Some).ok_or_else(|| Error::Json {
                offset: 0,
                message: format!("\"{name}\" in the settings file is not of the expected kind"),
            }),
        }
    }

    fn set(&mut self, name: &str, raw: Option<String>) -> Result<()> {
        let mut members = self.read()?;
        let position = members.iter().position(|(known, _)| known == name);
        match (position, raw) {
            (Some(index), Some(raw)) => members[index].1 = raw,
            (Some(index), None) => {
                members.remove(index);
            }
            (None, Some(raw)) => members.push((name.to_owned(), raw)),
            (None, None) => return Ok(()),
        }
        self.write(&members)
    }
}

fn text_of(value: &Json<'_>) -> Option<String> {
    match value {
        Json::String(raw) => raw.decode(),
        _ => None,
    }
}

fn quoted(text: &str) -> String {
    let mut out = String::new();
    write_string(&mut out, text, Escaping::Minimal);
    out
}

impl SettingsStore for FileSettings {
    fn download_folder(&self) -> Result<Option<String>> {
        self.get(DOWNLOAD_FOLDER, text_of)
    }

    fn set_download_folder(&mut self, folder: &str) -> Result<()> {
        self.set(DOWNLOAD_FOLDER, Some(quoted(folder)))
    }

    fn share_flash_results(&self) -> Result<Option<bool>> {
        self.get(SHARE_FLASH_RESULTS, |value| match value {
            Json::Bool(share) => Some(*share),
            _ => None,
        })
    }

    fn set_share_flash_results(&mut self, share: Option<bool>) -> Result<()> {
        self.set(SHARE_FLASH_RESULTS, share.map(|share| share.to_string()))
    }

    fn install_id(&self) -> Result<Option<String>> {
        self.get(INSTALL_ID, text_of)
    }

    fn set_install_id(&mut self, id: &str) -> Result<()> {
        self.set(INSTALL_ID, Some(quoted(id)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_settings_start_empty_and_keep_what_is_set() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("sub").join("settings.json");
        let mut settings = FileSettings::new(&path);
        assert_eq!(settings.download_folder().unwrap(), None);
        assert_eq!(settings.share_flash_results().unwrap(), None);
        assert_eq!(settings.install_id().unwrap(), None);
        assert!(!path.exists());

        // Taking away what is not there does not make a file.
        settings.set_share_flash_results(None).unwrap();
        assert!(!path.exists());

        settings.set_download_folder("C:\\Képek\\\"x\"").unwrap();
        settings.set_share_flash_results(Some(false)).unwrap();
        settings
            .set_install_id("0f8fad5b-d9cb-469f-a165-70867728950e")
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            concat!(
                "{\n  \"downloadFolder\": \"C:\\\\Képek\\\\\\\"x\\\"\",\n",
                "  \"shareFlashResults\": false,\n",
                "  \"flashResultsInstallId\": \"0f8fad5b-d9cb-469f-a165-70867728950e\"\n}\n"
            )
        );

        // Another copy of the app sees the same.
        let other = FileSettings::new(&path);
        assert_eq!(
            other.download_folder().unwrap().as_deref(),
            Some("C:\\Képek\\\"x\"")
        );
        assert_eq!(other.share_flash_results().unwrap(), Some(false));
        assert_eq!(
            other.install_id().unwrap().as_deref(),
            Some("0f8fad5b-d9cb-469f-a165-70867728950e")
        );

        settings.set_share_flash_results(Some(true)).unwrap();
        assert_eq!(other.share_flash_results().unwrap(), Some(true));
        settings.set_share_flash_results(None).unwrap();
        assert_eq!(other.share_flash_results().unwrap(), None);
        assert_eq!(settings.path(), path);
    }

    #[test]
    fn members_that_are_not_known_are_kept() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        std::fs::write(
            &path,
            "{\"later\": {\"a\": [1, 2.50, \"\\u00e9\"]}, \"shareFlashResults\": null, \"downloadFolder\": \"a\", \"downloadFolder\": \"b\"}",
        )
        .unwrap();
        let mut settings = FileSettings::new(&path);
        assert_eq!(settings.share_flash_results().unwrap(), None);
        assert_eq!(settings.download_folder().unwrap().as_deref(), Some("b"));
        settings.set_share_flash_results(Some(true)).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\n  \"later\": {\"a\": [1, 2.50, \"\\u00e9\"]},\n  \"shareFlashResults\": true,\n  \"downloadFolder\": \"b\"\n}\n"
        );
    }

    #[test]
    fn a_file_that_is_something_else_is_an_error_and_is_not_overwritten() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        let mut settings = FileSettings::new(&path);
        for content in ["", "[]", "{\"shareFlashResults\": true", "not json"] {
            std::fs::write(&path, content).unwrap();
            assert!(settings.share_flash_results().is_err(), "{content:?}");
            assert!(
                settings.set_share_flash_results(Some(true)).is_err(),
                "{content:?}"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
        }
        // A value of the wrong kind is an error for that setting only.
        std::fs::write(
            &path,
            "{\"shareFlashResults\": \"yes\", \"downloadFolder\": 5}",
        )
        .unwrap();
        assert!(settings.share_flash_results().is_err());
        assert!(settings.download_folder().is_err());
        assert_eq!(settings.install_id().unwrap(), None);
        settings.set_share_flash_results(Some(false)).unwrap();
        assert_eq!(settings.share_flash_results().unwrap(), Some(false));
    }

    #[test]
    fn install_ids() {
        assert!(is_install_id("0f8fad5b-d9cb-469f-a165-70867728950e"));
        assert!(is_install_id("0F8FAD5B-D9CB-469F-A165-70867728950E"));
        assert!(!is_install_id("0f8fad5bd9cb469fa16570867728950e"));
        assert!(!is_install_id("{0f8fad5b-d9cb-469f-a165-70867728950e}"));
        assert!(!is_install_id("0f8fad5b-d9cb-469f-a165-70867728950g"));
        assert!(!is_install_id("0f8fad5b-d9cb-469f-a165-70867728950"));
        assert!(!is_install_id(""));

        let mut settings = MemorySettings::default();
        let first = install_id(&mut settings).unwrap();
        assert!(is_install_id(&first), "{first}");
        assert_eq!(first, first.to_lowercase());
        // A random UUID says so in its version and variant digits.
        assert_eq!(first.as_bytes()[14], b'4');
        assert!(matches!(first.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
        assert_eq!(install_id(&mut settings).unwrap(), first);
        assert_eq!(settings.install_id.as_deref(), Some(first.as_str()));

        // What is stored is used as it is, when it has the right form.
        settings.install_id = Some("0F8FAD5B-D9CB-469F-A165-70867728950E".to_owned());
        assert_eq!(
            install_id(&mut settings).unwrap(),
            "0F8FAD5B-D9CB-469F-A165-70867728950E"
        );
        settings.install_id = Some("{0f8fad5b-d9cb-469f-a165-70867728950e}".to_owned());
        let replaced = install_id(&mut settings).unwrap();
        assert!(is_install_id(&replaced));
        assert_ne!(replaced, first);
    }

    #[test]
    fn download_folders() {
        let folder = tempfile::tempdir().unwrap();
        let default_folder = folder.path().join("default").join("Repository");
        let default_folder = default_folder.to_str().unwrap();
        let mut settings = MemorySettings::default();
        assert_eq!(
            download_folder(&settings, default_folder).unwrap(),
            default_folder
        );

        let chosen = folder.path().join("my").join("firmware");
        let chosen = chosen.to_str().unwrap();
        assert_eq!(
            choose_download_folder(&mut settings, chosen, default_folder).unwrap(),
            chosen
        );
        assert!(Path::new(chosen).is_dir());
        assert_eq!(download_folder(&settings, default_folder).unwrap(), chosen);

        // A folder that cannot be made: the default is made and taken.
        let file = folder.path().join("file");
        std::fs::write(&file, "").unwrap();
        let below_a_file = file.join("sub");
        let stored = choose_download_folder(
            &mut settings,
            below_a_file.to_str().unwrap(),
            default_folder,
        )
        .unwrap();
        assert_eq!(stored, default_folder);
        assert!(Path::new(default_folder).is_dir());
        assert_eq!(settings.download_folder.as_deref(), Some(default_folder));
        assert_eq!(
            choose_download_folder(&mut settings, "", default_folder).unwrap(),
            default_folder
        );
    }
}
