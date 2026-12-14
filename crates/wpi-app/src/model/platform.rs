//! Backups, custom flashes and the repository: the operations behind the
//! Backup page, the custom ROM and partition cards of the Flash page, and
//! the Download page.

use serde::{Deserialize, Serialize};
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;

use wpi_backup::{FAILURE_MESSAGE, Job, SUCCESS_MESSAGE};
use wpi_core::{Bus, DISK_TIMEOUT};
use wpi_unlock::PartitionImages;

use super::env::{Environment, Settings};
use super::event::{Event, Outcome, Severity};
use super::operation::{Context, Operation, flow_failure};

/// The images to flash to EFIESP, MainOS and Data. Partitions without an
/// image are left alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartitionPlan {
    /// The image for EFIESP.
    pub efiesp: Option<PathBuf>,
    /// The image for MainOS.
    pub main_os: Option<PathBuf>,
    /// The image for Data.
    pub data: Option<PathBuf>,
}

/// A change to the repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepoChange {
    /// Add an FFU image. Its platform and versions are read from it.
    AddFfu(PathBuf),
    /// Add a Test Mode package (Secure WIM), for the firmware the connected
    /// phone has, as the original does.
    AddSecWim {
        /// The file.
        path: PathBuf,
        /// The firmware version of the connected phone, when it is known.
        firmware: Option<String>,
    },
    /// Import the emergency files below a folder.
    ImportEmergency(PathBuf),
    /// Remove an FFU image (the file stays).
    RemoveFfu(String),
    /// Remove a Test Mode package (the file stays).
    RemoveSecWim(String),
    /// Remove an emergency programmer (the files stay).
    RemoveEmergency(String),
}

/// One file of the repository, as the Download page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryFile {
    /// Where the file is: the key to remove it with.
    pub path: String,
    /// What it is for, such as the platform and the OS version.
    pub about: String,
    /// Whether the file is still there.
    pub exists: bool,
}

/// What the repository holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryList {
    /// The FFU images.
    pub ffus: Vec<RepositoryFile>,
    /// The Test Mode packages.
    pub sec_wims: Vec<RepositoryFile>,
    /// The emergency programmers.
    pub emergency: Vec<RepositoryFile>,
    /// The file the settings are kept in; `None` when they live in memory.
    pub file: Option<PathBuf>,
    /// What the last change said, if any.
    pub last_change: Vec<String>,
}

fn present(path: &Option<String>) -> bool {
    wpi_repo::file_exists(path.as_deref())
}

/// Lists the repository. Reads the settings only, and looks whether the
/// files are there.
pub fn list_repository(settings: &Settings) -> RepositoryList {
    let config = settings.config();
    let unknown = |value: &Option<String>| value.clone().unwrap_or_else(|| "?".to_owned());
    RepositoryList {
        ffus: config
            .ffu_repository
            .iter()
            .map(|entry| RepositoryFile {
                path: entry.path.clone().unwrap_or_default(),
                about: format!(
                    "{}, firmware {}, OS {}",
                    unknown(&entry.platform_id),
                    unknown(&entry.firmware_version),
                    unknown(&entry.os_version)
                ),
                exists: present(&entry.path),
            })
            .collect(),
        sec_wims: config
            .sec_wim_repository
            .iter()
            .map(|entry| RepositoryFile {
                path: entry.path.clone().unwrap_or_default(),
                about: format!("firmware {}", unknown(&entry.firmware_version)),
                exists: present(&entry.path),
            })
            .collect(),
        emergency: config
            .emergency_repository
            .iter()
            .map(|entry| RepositoryFile {
                path: entry.programmer_path.clone().unwrap_or_default(),
                about: match &entry.payload_path {
                    Some(payload) => format!("{}, payload {payload}", unknown(&entry.phone_type)),
                    None => unknown(&entry.phone_type),
                },
                exists: present(&entry.programmer_path),
            })
            .collect(),
        file: settings.file().map(PathBuf::from),
        last_change: Vec::new(),
    }
}

fn text(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Changes the repository and says what changed, in the words of the
/// original where it has them.
pub fn change_repository(settings: &Settings, change: &RepoChange) -> Result<Vec<String>, String> {
    let file_name = |path: &std::path::Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| text(path))
    };
    let said = |change: wpi_repo::Change| change.messages();
    match change {
        RepoChange::AddFfu(path) => {
            let name = file_name(path);
            let path = text(path);
            settings
                .change(|config| {
                    let identity = wpi_repo::identify_ffu(&path)?;
                    Ok(config.add_ffu(
                        &path,
                        Some(&identity.platform_id),
                        identity.firmware_version.as_deref(),
                        Some(&identity.os_version),
                    ))
                })
                .map(|change| {
                    let mut lines = said(change);
                    lines.push(format!("File \"{name}\" was added to the repository."));
                    lines
                })
                .map_err(|error| format!("Error: {error}. File \"{name}\" was not added."))
        }
        RepoChange::AddSecWim { path, firmware } => {
            let name = file_name(path);
            let path = text(path);
            settings
                .change(|config| Ok(config.add_sec_wim(&path, firmware.as_deref())))
                .map(|change| {
                    let mut lines = said(change);
                    lines.push(format!("File \"{name}\" was added to the repository."));
                    lines
                })
                .map_err(|error| format!("Error: {error}. File \"{name}\" was not added."))
        }
        RepoChange::ImportEmergency(folder) => {
            let folder = text(folder);
            settings
                .change_with(
                    |config| wpi_repo::emergency::import_folder(config, &folder),
                    wpi_repo::emergency::EmergencyImport::changed,
                )
                .map(|import| {
                    let mut lines = import.messages().to_vec();
                    lines.push(import.to_string());
                    lines
                })
        }
        RepoChange::RemoveFfu(path) => settings
            .change(|config| Ok(config.remove_ffu(path)))
            .map(said),
        RepoChange::RemoveSecWim(path) => settings
            .change(|config| Ok(config.remove_sec_wim(path)))
            .map(said),
        RepoChange::RemoveEmergency(path) => settings
            .change(|config| Ok(config.remove_emergency(path)))
            .map(said),
    }
}

/// Changes the repository, as an operation so that it waits for the one
/// that runs. Reading an FFU image to add it takes a moment.
pub(crate) struct ChangeRepository(pub(crate) RepoChange);

impl<B: Bus> Operation<B> for ChangeRepository {
    fn title(&self) -> String {
        match self.0 {
            RepoChange::AddFfu(_) => "Adding the FFU file to the repository...".to_owned(),
            RepoChange::ImportEmergency(_) => "Importing emergency files...".to_owned(),
            _ => "Changing the repository...".to_owned(),
        }
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        let settings = Arc::clone(&context.environment().settings);
        let result = change_repository(&settings, &self.0);
        let mut list = list_repository(&settings);
        let outcome = match result {
            Ok(lines) => {
                for line in &lines {
                    context.log(Severity::Info, line.clone());
                }
                list.last_change = lines;
                Outcome::success("The repository was changed.").quietly()
            }
            Err(error) => {
                context.log(Severity::Error, error.clone());
                list.last_change = vec![error.clone()];
                Outcome::failure("The repository was not changed.").with_detail(error)
            }
        };
        (context.sink())(Event::Repository(Box::new(list)));
        outcome
    }
}

/// A backup of the phone in mass storage mode ([`wpi_backup::backup_phone`]).
pub(crate) struct Backup(pub(crate) Job);

impl<B: Bus> Operation<B> for Backup {
    fn title(&self) -> String {
        "Creating backup...".to_owned()
    }

    fn cancellable(&self) -> bool {
        true
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        let job = self.0;
        let environment: Environment = context.environment().clone();
        let sink = Arc::clone(context.sink());
        let mut events = move |event: wpi_backup::Event<'_>| {
            match event {
                wpi_backup::Event::Message(line) => sink(Event::Step(line.to_owned())),
                wpi_backup::Event::Progress {
                    sectors_done,
                    sectors_total,
                } => sink(Event::Progress {
                    done: sectors_done,
                    total: sectors_total,
                }),
                wpi_backup::Event::Written(path) => sink(Event::Log(
                    Severity::Info,
                    format!("Written: {}", path.display()),
                )),
            }
            if environment.cancelled() {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let disks = context.environment().disks.clone();
        let result = context.with_hooks(None, |hooks, lumia| {
            let mut options = hooks.options();
            wpi_backup::backup_phone(lumia, &disks, &job, &mut options, DISK_TIMEOUT, &mut events)
        });
        match result {
            Ok(report) => {
                let files = report
                    .report
                    .files
                    .iter()
                    .map(|file| file.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n");
                Outcome::success(SUCCESS_MESSAGE)
                    .with_detail(format!("The phone stays in Mass Storage mode.\n{files}"))
            }
            Err(wpi_backup::Error::Cancelled) => Outcome::failure("The backup was cancelled.")
                .with_detail(
                    "The file that was being written was removed. The phone stays in Mass \
                     Storage mode.",
                ),
            Err(error) => Outcome::failure(FAILURE_MESSAGE).with_detail(error.to_string()),
        }
    }
}

/// Flashes a custom ROM archive ([`wpi_unlock::Flasher::flash_custom_rom`]).
pub(crate) struct CustomRom(pub(crate) PathBuf);

impl<B: Bus> Operation<B> for CustomRom {
    fn title(&self) -> String {
        "Flashing Custom ROM...".to_owned()
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        let path = self.0;
        let result = context.with_flasher(|flasher, lumia| {
            lumia.connect()?;
            let phone = lumia.take_phone().ok_or(wpi_core::Error::NoPhone {
                waited: std::time::Duration::ZERO,
            })?;
            flasher.flash_custom_rom(lumia.session_mut(), phone, &path)
        });
        match result {
            Ok(_) => Outcome::success("Custom ROM flashed successfully!")
                .with_detail("The phone restarts. The first start after a flash takes a while."),
            Err(error) => flow_failure("Failed to flash the Custom ROM", &error),
        }
    }
}

/// Flashes images of EFIESP, MainOS and Data
/// ([`wpi_unlock::Flasher::flash_partitions`]).
pub(crate) struct Partitions(pub(crate) PartitionPlan);

impl<B: Bus> Operation<B> for Partitions {
    fn title(&self) -> String {
        "Flashing partitions...".to_owned()
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        let plan = self.0;
        let images = PartitionImages {
            efiesp: plan.efiesp.as_deref(),
            main_os: plan.main_os.as_deref(),
            data: plan.data.as_deref(),
        };
        let result = context.with_flasher(|flasher, lumia| {
            lumia.connect()?;
            let phone = lumia.take_phone().ok_or(wpi_core::Error::NoPhone {
                waited: std::time::Duration::ZERO,
            })?;
            flasher.flash_partitions(lumia.session_mut(), phone, &images)
        });
        match result {
            Ok(_) => Outcome::success("Partitions flashed successfully!")
                .with_detail("The phone restarts."),
            Err(error) => flow_failure("Failed to flash the partitions", &error),
        }
    }
}
