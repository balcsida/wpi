//! The shared flashing profiles. The command `sharing` shows and changes the
//! setting that `wpi` and the apps have in common.

use wpi_repo::Locations;
use wpi_repo::settings::{FileSettings, SettingsStore, shares_flash_results};

use crate::CliResult;

/// What the command `sharing` can set.
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Switch {
    On,
    Off,
}

/// The end of the help of the command: what is sent.
pub(crate) fn help() -> String {
    let [report, service, never] = wpi_unlock::REPORT_SENDS;
    format!(
        "What is sent:\n\
         - To look up a profile, also when sharing is off: the platform ID of the phone and the \
         firmware versions of the phone and of the FFU image.\n\
         - {report}\n- {service}\n- {never}\n\n\
         Each user has a setting of their own. On Linux, a command with sudo uses the one of root."
    )
}

/// `sharing`: shows the setting, after changing it when `switch` is given.
pub(crate) fn run(switch: Option<Switch>) -> CliResult {
    let mut settings = FileSettings::new(Locations::find()?.settings_file);
    if let Some(switch) = switch {
        settings.set_share_flash_results(Some(switch == Switch::On))?;
    }
    let shares = shares_flash_results(&settings)
        .map_err(|error| format!("the settings cannot be read, so no report is sent: {error}"))?;
    println!(
        "{}",
        if shares {
            "Sharing is on: after each custom flash, wpi and the apps send how it went. `wpi sharing off` turns this off, `wpi sharing --help` says what is sent."
        } else {
            "Sharing is off: no report is sent. Shared profiles are still looked up, by the platform ID and the firmware versions. `wpi sharing on` turns it on."
        }
    );
    Ok(())
}
