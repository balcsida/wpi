//! Test support for comparing the Rust port with the original C# code.
//!
//! `rust/tools/oracle/oracle.ps1` loads a built `WPinternals.dll`, runs its
//! model classes on firmware files and writes what they return as JSON, with
//! the binary inputs and outputs next to it. The tests of the other crates
//! read those records through this crate and compare their own results.
//!
//! The records are found through the environment variable `WPI_ORACLE_DIR`.
//! Without it [`Oracle::from_env`] returns `None` and the tests skip
//! themselves, so a plain `cargo test` needs no firmware files.

use std::fs;
use std::path::{Path, PathBuf};

pub use serde_json::{Value, json, to_string_pretty};
use sha2::{Digest, Sha256};

pub mod usb;

pub use usb::{ReplayTransport, UsbScenario};

/// Name of the environment variable that points at the output folder of
/// `oracle.ps1`.
pub const ENV_VAR: &str = "WPI_ORACLE_DIR";

/// The reference records of one run of `oracle.ps1`.
pub struct Oracle {
    pub(crate) dir: PathBuf,
    records: Vec<Value>,
}

impl Oracle {
    /// Loads every record from the folder that `WPI_ORACLE_DIR` names.
    ///
    /// Returns `None`, after a note on stderr, when the variable is not set.
    ///
    /// # Panics
    ///
    /// When the variable is set but the folder cannot be read or holds a file
    /// that is not valid JSON: a broken reference must not look like a pass.
    pub fn from_env() -> Option<Self> {
        let Some(dir) = std::env::var_os(ENV_VAR) else {
            eprintln!("skipped: {ENV_VAR} is not set");
            return None;
        };
        Some(Self::load(Path::new(&dir)))
    }

    /// Loads every record from `dir`.
    ///
    /// # Panics
    ///
    /// When the folder cannot be read or holds a file that is not valid JSON.
    pub fn load(dir: &Path) -> Self {
        let mut paths: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect();
        paths.sort();

        let records = paths
            .iter()
            .map(|path| {
                let content = fs::read_to_string(path)
                    .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
                // PowerShell may write a byte order mark.
                serde_json::from_str(content.trim_start_matches('\u{feff}'))
                    .unwrap_or_else(|error| panic!("{} is not JSON: {error}", path.display()))
            })
            .collect();
        Self {
            dir: dir.to_owned(),
            records,
        }
    }

    /// The records of one kind: `ffu`, `images`, `disk` or `files`.
    pub fn records<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
        self.records
            .iter()
            .filter(move |record| record["kind"] == kind)
    }

    /// The records in a sub-folder of the output folder, in the order of
    /// their file names. `usb-common.ps1` writes the records of a suite to
    /// `usb/<suite>`.
    ///
    /// # Panics
    ///
    /// When the folder is missing or empty, or holds a file that is not valid
    /// JSON: a missing reference must not look like a pass.
    pub fn suite(&self, folder: &str) -> Vec<Value> {
        let records = Self::load(&self.dir.join(folder)).records;
        assert!(!records.is_empty(), "{folder} holds no records");
        records
    }

    /// Every record, in the order of their file names.
    pub fn all(&self) -> &[Value] {
        &self.records
    }

    /// Reads a file that a record refers to with a path relative to the
    /// output folder, such as `blobs/<sha256>.bin`.
    ///
    /// # Panics
    ///
    /// When the file cannot be read.
    pub fn blob(&self, relative: &str) -> Vec<u8> {
        let path = self.dir.join(relative);
        fs::read(&path).unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
    }
}

/// Turns a path from a record into a path on this machine.
///
/// The records hold Windows paths. Under WSL the same file is found below
/// `/mnt/<drive>`, which lets a Linux build be checked against the same
/// files.
pub fn local_path(recorded: &str) -> PathBuf {
    let bytes = recorded.as_bytes();
    if cfg!(not(windows)) && bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = char::from(bytes[0]).to_ascii_lowercase();
        return PathBuf::from(format!("/mnt/{drive}{}", recorded[2..].replace('\\', "/")));
    }
    PathBuf::from(recorded)
}

/// SHA-256 as lowercase hex, the form the records use.
pub fn sha256(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A string member, or `None` when it is missing or null.
pub fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str()
}

/// A number member.
///
/// # Panics
///
/// When the member is missing or not an unsigned number.
pub fn number(value: &Value, key: &str) -> u64 {
    value[key]
        .as_u64()
        .unwrap_or_else(|| panic!("{key} is not a number in {value}"))
}

/// A boolean member.
///
/// # Panics
///
/// When the member is missing or not a boolean.
pub fn flag(value: &Value, key: &str) -> bool {
    value[key]
        .as_bool()
        .unwrap_or_else(|| panic!("{key} is not a boolean in {value}"))
}

/// A list member.
///
/// # Panics
///
/// When the member is missing or not a list.
pub fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key} is not a list"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_as_lowercase_hex() {
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn paths_are_mapped_only_off_windows() {
        let mapped = local_path(r"C:\Data\Image.ffu");
        if cfg!(windows) {
            assert_eq!(mapped, PathBuf::from(r"C:\Data\Image.ffu"));
        } else {
            assert_eq!(mapped, PathBuf::from("/mnt/c/Data/Image.ffu"));
        }
        assert_eq!(local_path("relative/file"), PathBuf::from("relative/file"));
    }

    #[test]
    fn loads_records_by_kind() {
        let dir = std::env::temp_dir().join(format!("wpi-oracle-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("blobs")).unwrap();
        fs::write(dir.join("a.json"), "\u{feff}{\"kind\":\"ffu\",\"n\":1}").unwrap();
        fs::write(dir.join("b.json"), "{\"kind\":\"disk\",\"n\":2}").unwrap();
        fs::write(dir.join("note.txt"), "not a record").unwrap();
        fs::write(dir.join("blobs").join("x.bin"), [1, 2, 3]).unwrap();

        let oracle = Oracle::load(&dir);
        assert_eq!(oracle.all().len(), 2);
        assert_eq!(
            oracle
                .records("disk")
                .map(|r| number(r, "n"))
                .collect::<Vec<_>>(),
            [2]
        );
        assert_eq!(oracle.blob("blobs/x.bin"), [1, 2, 3]);

        fs::remove_dir_all(dir).unwrap();
    }
}
