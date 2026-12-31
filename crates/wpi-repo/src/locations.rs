//! Where the files of the app are on each system.
//!
//! On Windows the settings file is where the C# app has it, so that both
//! apps work on the same repository. Elsewhere the usual places of the
//! system are used.

use std::path::PathBuf;

use crate::{Error, Result};

/// The family of systems that decides where the files are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    /// Windows.
    Windows,
    /// macOS.
    MacOs,
    /// Linux and the other systems that follow the XDG base directories.
    Unix,
}

impl Os {
    /// The system this was built for.
    pub const HOST: Self = if cfg!(windows) {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::MacOs
    } else {
        Self::Unix
    };
}

/// The places of the files of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locations {
    /// The settings file with the repository and the saved flashing
    /// profiles, for [`Repository::open`](crate::Repository::open).
    ///
    /// - Windows: `%ALLUSERSPROFILE%\WPInternals\WPInternals.config`, the
    ///   file of the C# app. It is shared by all users of the PC.
    /// - Linux: `$XDG_CONFIG_HOME/wpinternals/WPInternals.config`, with
    ///   `~/.config` when the variable is not set.
    /// - macOS: `~/Library/Application Support/WPinternals/WPInternals.config`.
    pub config_file: PathBuf,
    /// The file for [`FileSettings`](crate::settings::FileSettings), which
    /// holds what the C# app keeps in the registry of the user.
    ///
    /// - Windows: `%APPDATA%\WPInternals\settings.json`.
    /// - Linux and macOS: `settings.json` next to the settings file.
    pub settings_file: PathBuf,
    /// The folder for downloads when the user did not choose one.
    ///
    /// - Windows: `C:\ProgramData\WPinternals\Repository`. The C# app has
    ///   this path written out and does not ask the system for it.
    /// - Linux: `$XDG_DATA_HOME/wpinternals/Repository`, with
    ///   `~/.local/share` when the variable is not set.
    /// - macOS: `~/Library/Application Support/WPinternals/Repository`.
    pub default_download_folder: PathBuf,
    /// Where the Windows Device Recovery Tool keeps the FFU images that it
    /// downloaded, in a folder per product type:
    /// `%ALLUSERSPROFILE%\Microsoft\Packages\Products`. `None` where that
    /// tool does not run.
    pub wdrt_ffu_folder: Option<PathBuf>,
    /// Where .NET keeps the settings of that tool, in a folder of its own:
    /// `%LOCALAPPDATA%\Microsoft`. `None` where that tool does not run.
    pub wdrt_settings_folder: Option<PathBuf>,
}

impl Locations {
    /// The places on this system, for the user that runs the app.
    pub fn find() -> Result<Self> {
        Self::find_for(Os::HOST, |name| {
            std::env::var_os(name).and_then(|value| value.into_string().ok())
        })
    }

    /// The places on a system of the family `os`, with `variable` as the
    /// answer to what an environment variable holds.
    pub fn find_for(os: Os, variable: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let set = |name: &'static str| {
            variable(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let required = |name: &'static str| set(name).ok_or(Error::NoLocation(name));
        match os {
            Os::Windows => Ok(Self {
                config_file: required("ALLUSERSPROFILE")?
                    .join("WPInternals")
                    .join("WPInternals.config"),
                settings_file: required("APPDATA")?
                    .join("WPInternals")
                    .join("settings.json"),
                default_download_folder: PathBuf::from(r"C:\ProgramData\WPinternals\Repository"),
                wdrt_ffu_folder: Some(
                    required("ALLUSERSPROFILE")?
                        .join("Microsoft")
                        .join("Packages")
                        .join("Products"),
                ),
                wdrt_settings_folder: set("LOCALAPPDATA").map(|folder| folder.join("Microsoft")),
            }),
            Os::MacOs => {
                let folder = required("HOME")?
                    .join("Library")
                    .join("Application Support")
                    .join("WPinternals");
                Ok(Self {
                    config_file: folder.join("WPInternals.config"),
                    settings_file: folder.join("settings.json"),
                    default_download_folder: folder.join("Repository"),
                    wdrt_ffu_folder: None,
                    wdrt_settings_folder: None,
                })
            }
            Os::Unix => {
                // A base directory that is not an absolute path is not used.
                let base = |name: &'static str, fallback: &[&str]| -> Result<PathBuf> {
                    match set(name).filter(|path| path.is_absolute()) {
                        Some(path) => Ok(path),
                        None => {
                            let mut path = required("HOME")?;
                            path.extend(fallback);
                            Ok(path)
                        }
                    }
                };
                let config = base("XDG_CONFIG_HOME", &[".config"])?.join("wpinternals");
                let data = base("XDG_DATA_HOME", &[".local", "share"])?.join("wpinternals");
                Ok(Self {
                    config_file: config.join("WPInternals.config"),
                    settings_file: config.join("settings.json"),
                    default_download_folder: data.join("Repository"),
                    wdrt_ffu_folder: None,
                    wdrt_settings_folder: None,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn variables<'a>(values: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            values
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[test]
    fn windows() {
        let found = Locations::find_for(
            Os::Windows,
            variables(&[
                ("ALLUSERSPROFILE", r"C:\ProgramData"),
                ("APPDATA", r"C:\Users\me\AppData\Roaming"),
            ]),
        )
        .unwrap();
        assert_eq!(
            found.config_file,
            Path::new(r"C:\ProgramData")
                .join("WPInternals")
                .join("WPInternals.config")
        );
        assert_eq!(
            found.settings_file,
            Path::new(r"C:\Users\me\AppData\Roaming")
                .join("WPInternals")
                .join("settings.json")
        );
        assert_eq!(
            found.default_download_folder,
            Path::new(r"C:\ProgramData\WPinternals\Repository")
        );
        assert_eq!(
            found.wdrt_ffu_folder,
            Some(
                Path::new(r"C:\ProgramData")
                    .join("Microsoft")
                    .join("Packages")
                    .join("Products")
            )
        );
        assert!(matches!(
            Locations::find_for(Os::Windows, variables(&[("APPDATA", "x")])),
            Err(Error::NoLocation("ALLUSERSPROFILE"))
        ));
        assert!(matches!(
            Locations::find_for(
                Os::Windows,
                variables(&[("ALLUSERSPROFILE", "x"), ("APPDATA", "")])
            ),
            Err(Error::NoLocation("APPDATA"))
        ));
    }

    #[test]
    fn mac() {
        let found = Locations::find_for(Os::MacOs, variables(&[("HOME", "/Users/me")])).unwrap();
        let folder = Path::new("/Users/me/Library/Application Support/WPinternals");
        assert_eq!(found.config_file, folder.join("WPInternals.config"));
        assert_eq!(found.settings_file, folder.join("settings.json"));
        assert_eq!(found.default_download_folder, folder.join("Repository"));
        assert_eq!(found.wdrt_ffu_folder, None);
        assert!(matches!(
            Locations::find_for(Os::MacOs, variables(&[])),
            Err(Error::NoLocation("HOME"))
        ));
    }

    #[test]
    fn unix() {
        let found = Locations::find_for(Os::Unix, variables(&[("HOME", "/home/me")])).unwrap();
        assert_eq!(
            found.config_file,
            Path::new("/home/me/.config/wpinternals/WPInternals.config")
        );
        assert_eq!(
            found.settings_file,
            Path::new("/home/me/.config/wpinternals/settings.json")
        );
        assert_eq!(
            found.default_download_folder,
            Path::new("/home/me/.local/share/wpinternals/Repository")
        );
        assert!(matches!(
            Locations::find_for(Os::Unix, variables(&[])),
            Err(Error::NoLocation("HOME"))
        ));
    }

    // Whether a path is absolute is a question for the system the test runs
    // on, so the base directories are only tried where they are at home.
    #[cfg(unix)]
    #[test]
    fn unix_base_directories() {
        let found = Locations::find_for(
            Os::Unix,
            variables(&[
                ("HOME", "/home/me"),
                ("XDG_CONFIG_HOME", "/etc/xdg-me"),
                ("XDG_DATA_HOME", "relative/data"),
            ]),
        )
        .unwrap();
        assert_eq!(
            found.config_file,
            Path::new("/etc/xdg-me/wpinternals/WPInternals.config")
        );
        // A relative base directory is not used.
        assert_eq!(
            found.default_download_folder,
            Path::new("/home/me/.local/share/wpinternals/Repository")
        );
        // Without HOME the variables are enough.
        let found = Locations::find_for(
            Os::Unix,
            variables(&[("XDG_CONFIG_HOME", "/c"), ("XDG_DATA_HOME", "/d")]),
        )
        .unwrap();
        assert_eq!(
            found.default_download_folder,
            Path::new("/d/wpinternals/Repository")
        );
    }

    #[test]
    fn this_system() {
        // The variables of the system the tests run on are set.
        let found = Locations::find().unwrap();
        assert!(found.config_file.ends_with("WPInternals.config"));
        assert!(found.settings_file.ends_with("settings.json"));
        assert!(found.default_download_folder.ends_with("Repository"));
    }
}
