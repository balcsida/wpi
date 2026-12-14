//! The two ways the program can be used, and the small file that remembers
//! which one the user chose.
//!
//! - [`UiMode::Simple`] lists a few tasks in plain words and hides the log.
//!   It is what a first start shows.
//! - [`UiMode::Advanced`] lists every page of the original program, with
//!   the log under them.
//!
//! [`PreferencesFile`] keeps the choice in a file of its own next to the
//! settings of [`wpi_repo::Locations`]; the demo and the tests keep it in
//! memory, or in a file they name.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// How much of the program is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiMode {
    /// A short list of tasks, assistants that lead through them, and no log
    /// unless asked for.
    #[default]
    Simple,
    /// Every page of the original program and the log.
    Advanced,
}

impl UiMode {
    /// Both modes, in the order of the switch in the header.
    pub const ALL: [UiMode; 2] = [UiMode::Simple, UiMode::Advanced];

    /// The name on the switch.
    pub fn title(self) -> &'static str {
        match self {
            UiMode::Simple => "Simple",
            UiMode::Advanced => "Advanced",
        }
    }

    /// What the switch says about the mode when the pointer rests on it.
    pub fn explanation(self) -> &'static str {
        match self {
            UiMode::Simple => {
                "A few tasks in plain words, with assistants that lead you through them."
            }
            UiMode::Advanced => "Every page of the original program, and the log.",
        }
    }

    /// Whether the log is shown in this mode until the user says otherwise.
    pub fn shows_log(self) -> bool {
        self == UiMode::Advanced
    }

    fn key(self) -> &'static str {
        match self {
            UiMode::Simple => "simple",
            UiMode::Advanced => "advanced",
        }
    }
}

/// What the user chose about the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preferences {
    /// Simple or Advanced.
    pub mode: UiMode,
    /// Whether the log is shown under the pages.
    pub show_log: bool,
}

impl Default for Preferences {
    /// What a first start shows: Simple, without the log.
    fn default() -> Self {
        Preferences {
            mode: UiMode::Simple,
            show_log: UiMode::Simple.shows_log(),
        }
    }
}

impl Preferences {
    /// Reads the text of a preferences file. Lines that are not understood
    /// are left out, so that a damaged file gives the defaults and not an
    /// error: the choice is easy to make again.
    pub fn parse(text: &str) -> Self {
        let mut preferences = Preferences::default();
        let mut log_given = None;
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match (key.trim(), value.trim()) {
                ("mode", "simple") => preferences.mode = UiMode::Simple,
                ("mode", "advanced") => preferences.mode = UiMode::Advanced,
                ("show_log", "true") => log_given = Some(true),
                ("show_log", "false") => log_given = Some(false),
                _ => {}
            }
        }
        preferences.show_log = log_given.unwrap_or(preferences.mode.shows_log());
        preferences
    }

    /// The text of the preferences file.
    pub fn to_text(self) -> String {
        format!(
            "# The window of wpi-gui. Written by the program.\nmode={}\nshow_log={}\n",
            self.mode.key(),
            self.show_log
        )
    }
}

/// The name of the preferences file in the settings folder.
pub const FILE_NAME: &str = "wpi-gui.txt";

/// Where the preferences are kept: a file, or memory only.
#[derive(Debug, Clone)]
pub struct PreferencesFile {
    path: Option<PathBuf>,
    memory: Arc<Mutex<Option<Preferences>>>,
}

impl PreferencesFile {
    /// The file [`FILE_NAME`] in the folder of the settings file of
    /// [`wpi_repo::Locations`]. Without that folder the choice lasts for
    /// this run.
    pub fn system() -> Self {
        match wpi_repo::Locations::find() {
            Ok(places) => match places.settings_file.parent() {
                Some(folder) => Self::at(folder.join(FILE_NAME)),
                None => Self::in_memory(),
            },
            Err(_) => Self::in_memory(),
        }
    }

    /// The file at `path`.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        PreferencesFile {
            path: Some(path.into()),
            memory: Arc::default(),
        }
    }

    /// No file: what is saved lasts while this value (or a clone) lives.
    pub fn in_memory() -> Self {
        PreferencesFile {
            path: None,
            memory: Arc::default(),
        }
    }

    /// The file, if there is one.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// What was saved; the defaults when nothing was, or when the file
    /// cannot be read.
    pub fn load(&self) -> Preferences {
        match &self.path {
            Some(path) => std::fs::read_to_string(path)
                .map(|text| Preferences::parse(&text))
                .unwrap_or_default(),
            None => self
                .memory
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .unwrap_or_default(),
        }
    }

    /// Keeps `preferences`. The folder is made when it is missing.
    pub fn save(&self, preferences: Preferences) -> std::io::Result<()> {
        match &self.path {
            Some(path) => {
                if let Some(folder) = path.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                std::fs::write(path, preferences.to_text())
            }
            None => {
                *self
                    .memory
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(preferences);
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_goes_both_ways_and_damage_gives_the_defaults() {
        let advanced = Preferences {
            mode: UiMode::Advanced,
            show_log: false,
        };
        assert_eq!(Preferences::parse(&advanced.to_text()), advanced);
        assert_eq!(Preferences::parse(""), Preferences::default());
        assert_eq!(
            Preferences::parse("mode=other\n\u{0}"),
            Preferences::default()
        );
        // A mode without a word about the log shows the log of the mode.
        assert!(Preferences::parse("mode=advanced").show_log);
        assert!(!Preferences::parse("mode = simple").show_log);
    }

    #[test]
    fn memory_keeps_what_was_saved() {
        let file = PreferencesFile::in_memory();
        assert_eq!(file.load(), Preferences::default());
        let chosen = Preferences {
            mode: UiMode::Advanced,
            show_log: true,
        };
        file.save(chosen).unwrap();
        assert_eq!(file.clone().load(), chosen);
        assert!(file.path().is_none());
    }
}
