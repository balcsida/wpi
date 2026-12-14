//! What phones told about themselves, kept for the next time they are read.
//!
//! In normal mode, label mode and the phone info application a phone tells
//! its product type and code; in flash mode and the flashing platform it
//! does not, but it still tells its Public ID. [`KnownPhones`] remembers
//! the type and code of the last few phones by their Public ID, so that the
//! Download page can be filled in for a phone in flash mode that was read
//! in another mode before. The phone is never switched to learn them.
//!
//! [`KnownPhonesFile`] keeps them in a file of its own next to the
//! preferences; the demo and the tests keep them in memory, or in a file
//! they name.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use wpi_bytes::hex;

use super::prefs::PreferencesFile;

/// The most phones that are remembered. The oldest is forgotten first.
pub const MOST: usize = 8;

/// The name of the file next to the preferences file.
pub const FILE_NAME: &str = "wpi-phones.txt";

/// What one phone told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownPhone {
    /// The Public ID of the phone, as upper case hex without spaces.
    pub public_id: String,
    /// The product type, such as `RM-1077`.
    pub product_type: String,
    /// The product code, such as `059V1R8`, when the phone told it.
    pub product_code: Option<String>,
}

/// The phones that told their product type, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KnownPhones {
    phones: Vec<KnownPhone>,
}

/// The Public ID as the memory keeps it; `None` for one that tells nothing:
/// empty, or only zero bytes, which is what a phone without one gives.
fn id_text(public_id: &[u8]) -> Option<String> {
    public_id
        .iter()
        .any(|byte| *byte != 0)
        .then(|| hex::encode_upper(public_id, ""))
}

/// A value as the memory keeps it: trimmed, and only when it fits on its
/// line of the file.
fn value(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && !text.chars().any(char::is_control)).then(|| text.to_owned())
}

impl KnownPhones {
    /// The phones, newest first.
    pub fn phones(&self) -> &[KnownPhone] {
        &self.phones
    }

    /// What the phone with this Public ID told before.
    pub fn find(&self, public_id: &[u8]) -> Option<&KnownPhone> {
        let id = id_text(public_id)?;
        self.phones.iter().find(|phone| phone.public_id == id)
    }

    /// Remembers what a phone told, as the newest. A code that is not given
    /// keeps the one that was remembered. `true` when the memory changed;
    /// nothing is remembered for a Public ID of zero bytes or an empty type.
    pub fn remember(
        &mut self,
        public_id: &[u8],
        product_type: &str,
        product_code: Option<&str>,
    ) -> bool {
        let (Some(public_id), Some(product_type)) = (id_text(public_id), value(product_type))
        else {
            return false;
        };
        let before = self.phones.clone();
        let old = self
            .phones
            .iter()
            .position(|phone| phone.public_id == public_id)
            .map(|index| self.phones.remove(index));
        let product_code = product_code
            .and_then(value)
            .or_else(|| old.and_then(|phone| phone.product_code));
        self.phones.insert(
            0,
            KnownPhone {
                public_id,
                product_type,
                product_code,
            },
        );
        self.phones.truncate(MOST);
        self.phones != before
    }

    /// Reads the text of the file. Lines that are not understood are left
    /// out, and so is a phone without a product type, so that a damaged
    /// file gives an empty memory and not an error.
    pub fn parse(text: &str) -> Self {
        fn finish(phone: Option<KnownPhone>, phones: &mut Vec<KnownPhone>) {
            if let Some(phone) = phone
                && !phone.product_type.is_empty()
                && !phones
                    .iter()
                    .any(|other| other.public_id == phone.public_id)
            {
                phones.push(phone);
            }
        }
        let mut phones = Vec::new();
        let mut current: Option<KnownPhone> = None;
        for line in text.lines() {
            let Some((key, text)) = line.split_once('=') else {
                continue;
            };
            if key.trim() == "public_id" {
                finish(current.take(), &mut phones);
                current = hex::decode(text.trim())
                    .ok()
                    .and_then(|bytes| id_text(&bytes))
                    .map(|public_id| KnownPhone {
                        public_id,
                        product_type: String::new(),
                        product_code: None,
                    });
                continue;
            }
            let Some(phone) = current.as_mut() else {
                continue;
            };
            match key.trim() {
                "product_type" => phone.product_type = value(text).unwrap_or_default(),
                "product_code" => phone.product_code = value(text),
                _ => {}
            }
        }
        finish(current, &mut phones);
        phones.truncate(MOST);
        KnownPhones { phones }
    }

    /// The text of the file: for every phone a `public_id` line, then the
    /// lines of what it told.
    pub fn to_text(&self) -> String {
        let mut text = String::from(
            "# What phones told about themselves, newest first. Written by the program.\n",
        );
        for phone in &self.phones {
            text.push_str(&format!(
                "public_id={}\nproduct_type={}\n",
                phone.public_id, phone.product_type
            ));
            if let Some(code) = &phone.product_code {
                text.push_str(&format!("product_code={code}\n"));
            }
        }
        text
    }
}

/// Where the phones are kept: a file, or memory only.
#[derive(Debug, Clone)]
pub struct KnownPhonesFile {
    path: Option<PathBuf>,
    memory: Arc<Mutex<Option<KnownPhones>>>,
}

impl KnownPhonesFile {
    /// The file [`FILE_NAME`] next to the preferences file; in memory when
    /// the preferences are.
    pub fn next_to(preferences: &PreferencesFile) -> Self {
        match preferences.path() {
            Some(path) => Self::at(path.with_file_name(FILE_NAME)),
            None => Self::in_memory(),
        }
    }

    /// The file at `path`.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        KnownPhonesFile {
            path: Some(path.into()),
            memory: Arc::default(),
        }
    }

    /// No file: what is saved lasts while this value (or a clone) lives.
    pub fn in_memory() -> Self {
        KnownPhonesFile {
            path: None,
            memory: Arc::default(),
        }
    }

    /// The file, if there is one.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// What was saved; an empty memory when nothing was, or when the file
    /// cannot be read.
    pub fn load(&self) -> KnownPhones {
        match &self.path {
            Some(path) => std::fs::read_to_string(path)
                .map(|text| KnownPhones::parse(&text))
                .unwrap_or_default(),
            None => self
                .memory
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
                .unwrap_or_default(),
        }
    }

    /// Keeps `phones`. The folder is made when it is missing.
    pub fn save(&self, phones: &KnownPhones) -> std::io::Result<()> {
        match &self.path {
            Some(path) => {
                if let Some(folder) = path.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                std::fs::write(path, phones.to_text())
            }
            None => {
                *self
                    .memory
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(phones.clone());
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: [u8; 4] = [0x01, 0xAB, 0x00, 0x7F];

    #[test]
    fn the_text_goes_both_ways_and_damage_gives_an_empty_memory() {
        let mut phones = KnownPhones::default();
        assert!(phones.remember(&ID, "RM-1077", Some("059V1R8")));
        assert!(phones.remember(&[9; 20], "RM-976", None));
        let text = phones.to_text();
        assert!(text.contains("public_id=01AB007F\nproduct_type=RM-1077\nproduct_code=059V1R8\n"));
        assert_eq!(KnownPhones::parse(&text), phones);
        assert_eq!(phones.phones()[0].product_type, "RM-976", "newest first");

        assert_eq!(KnownPhones::parse(""), KnownPhones::default());
        assert_eq!(
            KnownPhones::parse("\u{0}\u{1}garbage\npublic_id=zz\nproduct_type=RM-1\n"),
            KnownPhones::default()
        );
        // A phone without a type, or with a Public ID of zeros, is left out.
        assert_eq!(
            KnownPhones::parse("public_id=01AB\nproduct_code=X\npublic_id=0000\nproduct_type=RM-1"),
            KnownPhones::default()
        );
        // A type before any Public ID belongs to no phone.
        assert_eq!(
            KnownPhones::parse("product_type=RM-1\npublic_id=01\nproduct_type=RM-2\n").phones(),
            [KnownPhone {
                public_id: "01".to_owned(),
                product_type: "RM-2".to_owned(),
                product_code: None,
            }]
        );
    }

    #[test]
    fn a_handful_of_phones_is_kept_newest_first() {
        let mut phones = KnownPhones::default();
        for number in 1..=10u8 {
            phones.remember(&[number; 20], &format!("RM-{number}00"), None);
        }
        assert_eq!(phones.phones().len(), MOST);
        assert_eq!(phones.phones()[0].product_type, "RM-1000");
        assert!(phones.find(&[1; 20]).is_none(), "the oldest was forgotten");

        // A phone that comes again moves to the front and keeps its code.
        phones.remember(&[5; 20], "RM-500", Some("CODE"));
        assert!(phones.remember(&[3; 20], "RM-300", None));
        assert!(phones.remember(&[5; 20], "RM-500", None));
        assert_eq!(phones.phones()[0].product_code.as_deref(), Some("CODE"));
        // The same again changes nothing.
        assert!(!phones.remember(&[5; 20], "RM-500", Some("CODE")));
    }

    #[test]
    fn a_public_id_of_zeros_is_not_known() {
        let mut phones = KnownPhones::default();
        assert!(!phones.remember(&[0; 20], "RM-1077", Some("059V1R8")));
        assert!(!phones.remember(&[], "RM-1077", None));
        assert!(!phones.remember(&ID, " ", None));
        assert!(!phones.remember(&ID, "RM-1\nRM-2", None));
        assert!(phones.find(&[0; 20]).is_none());
        assert_eq!(phones, KnownPhones::default());
    }

    #[test]
    fn the_file_is_next_to_the_preferences_or_in_memory() {
        let folder = tempfile::tempdir().unwrap();
        let preferences = PreferencesFile::at(folder.path().join("settings").join("wpi-gui.txt"));
        let file = KnownPhonesFile::next_to(&preferences);
        assert_eq!(
            file.path(),
            Some(folder.path().join("settings").join(FILE_NAME).as_path())
        );
        assert_eq!(file.load(), KnownPhones::default());
        let mut phones = KnownPhones::default();
        phones.remember(&ID, "RM-1077", Some("059V1R8"));
        file.save(&phones).unwrap();
        assert_eq!(KnownPhonesFile::next_to(&preferences).load(), phones);
        std::fs::write(file.path().unwrap(), [0xFF, 0x00, 0x41]).unwrap();
        assert_eq!(file.load(), KnownPhones::default());

        let memory = KnownPhonesFile::next_to(&PreferencesFile::in_memory());
        assert!(memory.path().is_none());
        memory.save(&phones).unwrap();
        assert_eq!(memory.clone().load(), phones);
    }
}
