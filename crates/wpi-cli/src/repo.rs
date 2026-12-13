//! The repository commands of the original (`CommandLine.cs`): FFU images,
//! emergency files and flashing profiles in the settings file of the app,
//! with the same texts.
//!
//! The settings file is where `wpi_repo::Locations` says: on Windows
//! `%ALLUSERSPROFILE%\WPInternals\WPInternals.config` (the file of the
//! original), on Linux `$XDG_CONFIG_HOME/wpinternals/WPInternals.config`, on
//! macOS `$HOME/Library/Application Support/WPinternals/WPInternals.config`.
//! Setting that variable points every command of the tool at another
//! settings file.

use wpi_repo::{Change, Locations, Repository, profiles};

use crate::CliResult;

const SETTINGS_HELP: &str = "The settings file is %ALLUSERSPROFILE%\\WPInternals\\WPInternals.config on Windows, \
$XDG_CONFIG_HOME/wpinternals/WPInternals.config on Linux and \
$HOME/Library/Application Support/WPinternals/WPInternals.config on macOS. \
Set the variable to use another one.";

/// The commands of this module.
#[derive(clap::Subcommand)]
pub(crate) enum RepoCommand {
    /// Add an FFU image to the repository
    #[command(name = "add-ffu", alias = "addffu", after_help = SETTINGS_HELP)]
    AddFfu {
        /// FFU image
        ffu: String,
    },

    /// Remove an FFU image from the repository. The file stays
    #[command(name = "remove-ffu", alias = "removeffu", after_help = SETTINGS_HELP)]
    RemoveFfu {
        /// FFU image, as the repository has it
        ffu: String,
    },

    /// Add the emergency files of a phone type to the repository
    #[command(name = "add-emergency", alias = "addemergency", after_help = SETTINGS_HELP)]
    AddEmergency {
        /// Phone type, such as RM-1085
        phone_type: String,
        /// Programmer file (.ede, .mbn or .elf)
        programmer: String,
        /// Payload file (.edp), for the older phones
        payload: Option<String>,
    },

    /// Add the emergency files that are found in a folder and below it to the repository
    #[command(
        name = "import-emergency",
        alias = "importemergency",
        after_help = SETTINGS_HELP
    )]
    ImportEmergency {
        /// Folder with emergency files
        folder: String,
    },

    /// Write the flashing profiles that are saved on this computer to an XML file
    #[command(
        name = "export-flashing-profiles",
        alias = "exportflashingprofiles",
        after_help = SETTINGS_HELP
    )]
    ExportFlashingProfiles {
        /// XML file to write
        xml: String,
    },

    /// Add the flashing profiles of an XML file to the ones saved on this computer
    #[command(
        name = "import-flashing-profiles",
        alias = "importflashingprofiles",
        after_help = SETTINGS_HELP
    )]
    ImportFlashingProfiles {
        /// XML file with flashing profiles
        xml: String,
    },

    /// Remove the emergency files of a programmer from the repository. The files stay
    #[command(
        name = "remove-emergency",
        alias = "removeemergency",
        after_help = SETTINGS_HELP
    )]
    RemoveEmergency {
        /// Programmer file, as the repository has it
        programmer: String,
    },

    /// List the FFU images and emergency files of the repository
    #[command(
        name = "list-repository",
        alias = "listrepository",
        after_help = SETTINGS_HELP
    )]
    ListRepository,
}

fn open() -> Result<Repository, Box<dyn std::error::Error>> {
    Ok(Repository::open(Locations::find()?.config_file)?)
}

fn print(change: &Change) {
    for line in change.messages() {
        println!("{line}");
    }
}

/// Runs a command of this module.
pub(crate) fn run(command: RepoCommand) -> CliResult {
    let mut repository = open()?;
    match command {
        RepoCommand::AddFfu { ffu } => print(&repository.add_ffu(&ffu)?),
        RepoCommand::RemoveFfu { ffu } => print(&repository.remove_ffu(&ffu)?),
        RepoCommand::AddEmergency {
            phone_type,
            programmer,
            payload,
        } => match repository.add_emergency(Some(&phone_type), &programmer, payload.as_deref()) {
            Ok(change) => print(&change),
            Err(error) => {
                // The original says that it adds the files before it reads
                // the programmer.
                let programmer_failed = match &error {
                    wpi_repo::Error::Programmer { .. } => true,
                    wpi_repo::Error::Io { path, .. } => *path == programmer,
                    _ => false,
                };
                if programmer_failed {
                    println!("Adding emergency files to repository: {programmer}");
                    println!("Type: {phone_type}");
                }
                return Err(error.into());
            }
        },
        RepoCommand::ImportEmergency { folder } => {
            let import = repository.import_emergency(&folder)?;
            for line in import.messages() {
                println!("{line}");
            }
            println!("{import}");
        }
        RepoCommand::ExportFlashingProfiles { xml } => {
            let count = repository.export_profiles(&xml)?;
            println!("{}", profiles::export_message(count, &xml));
        }
        RepoCommand::ImportFlashingProfiles { xml } => {
            let result = repository.import_profiles(&xml)?;
            println!("{}", profiles::import_message(&result, &xml));
        }
        RepoCommand::RemoveEmergency { programmer } => {
            print(&repository.remove_emergency(&programmer)?)
        }
        RepoCommand::ListRepository => {
            for line in repository.config().describe_repository() {
                println!("{line}");
            }
        }
    }
    Ok(())
}
