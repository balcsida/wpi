//! The shared flashing profiles: `wpi` looks one up when this computer has
//! none and reports how each custom flash went, by the rules of the apps
//! ([`Sharing`]). The command `sharing` shows and changes the setting that
//! they have in common.

use std::path::Path;
use std::sync::{Arc, Mutex, Once};

use wpi_lumiadb::http::UreqClient;
use wpi_repo::Locations;
use wpi_repo::settings::{FileSettings, SettingsStore, shares_flash_results};
use wpi_repo::shared::{HttpExchange, HttpRequest, HttpResponse};
use wpi_unlock::Sharing;

use crate::CliResult;

/// With a value it keeps one run away from the service, lookups too.
const NO_SHARING: &str = "WPI_NO_SHARING";

const NOTICE: &str = "How the custom flash goes is shared to help others with the same phone: \
    phone type, platform ID, firmware versions, flashing settings and where they came from, the \
    result, the version of wpi and a random number for this computer, but no serial number or IMEI.";

/// How this run was called. With sudo the setting can be that of root, which
/// `wpi` alone does not change.
fn wpi() -> &'static str {
    if std::env::var_os("SUDO_USER").is_some() {
        "sudo wpi"
    } else {
        "wpi"
    }
}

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
         To send nothing at all in one run, not even a lookup, set {NO_SHARING}=1 for it. With \
         sudo it has to come after that word: sudo {NO_SHARING}=1 wpi ...\n\n\
         Each user has a setting of their own. On Linux, a command with sudo uses the one of root."
    )
}

fn off_for_this_run() -> bool {
    std::env::var_os(NO_SHARING).is_some_and(|value| !value.is_empty())
}

/// `sharing`: shows the setting, after changing it when `switch` is given.
pub(crate) fn run(switch: Option<Switch>) -> CliResult {
    let mut settings = FileSettings::new(Locations::find()?.settings_file);
    if let Some(switch) = switch {
        settings.set_share_flash_results(Some(switch == Switch::On))?;
    }
    let shares = shares_flash_results(&settings)
        .map_err(|error| format!("the settings cannot be read, so no report is sent: {error}"))?;
    let wpi = wpi();
    if shares {
        println!(
            "Sharing is on: after each custom flash, wpi and the apps send how it went. `{wpi} sharing off` turns this off, `wpi sharing --help` says what is sent."
        );
    } else {
        println!(
            "Sharing is off: no report is sent. Shared profiles are still looked up, by the platform ID and the firmware versions. `{wpi} sharing on` turns it on."
        );
    }
    if off_for_this_run() {
        println!("{NO_SHARING} is set: this run sends nothing, not even a lookup.");
    }
    Ok(())
}

/// Says once in a run what a report holds, if reports are sent.
pub(crate) fn announce() {
    static SAID: Once = Once::new();
    let shares = !off_for_this_run()
        && Locations::find().is_ok_and(|places| {
            shares_flash_results(&FileSettings::new(places.settings_file)).unwrap_or(false)
        });
    if shares {
        SAID.call_once(|| println!("{NOTICE} Turn this off with `{} sharing off`.", wpi()));
    }
}

/// A way to the service that does something before each report.
struct Announced<H, F> {
    http: H,
    before_report: F,
}

impl<H: HttpExchange, F: Fn()> HttpExchange for Announced<H, F> {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
        if request.method == "POST" {
            (self.before_report)();
        }
        self.http.exchange(request)
    }
}

/// The shared profiles, with the choice of the user in `settings_file`.
pub(crate) fn open(settings_file: &Path) -> Sharing {
    let service = Announced {
        http: UreqClient::new(),
        // Some commands flash without a question before it.
        before_report: announce,
    };
    through(service, off_for_this_run(), settings_file)
}

fn through(
    service: impl HttpExchange + Send + Sync + 'static,
    off: bool,
    settings_file: &Path,
) -> Sharing {
    let service: Arc<dyn HttpExchange + Send + Sync> = Arc::new(service);
    Sharing::new(
        (!off).then_some(service),
        Arc::new(Mutex::new(Box::new(FileSettings::new(settings_file)))),
    )
}

#[cfg(test)]
mod tests {
    use wpi_repo::{Config, FlashSettings};
    use wpi_unlock::{AttemptReport, ConfigStore, PhoneIdentity, ProfileStore, profile_of};

    use super::*;

    type Seen = Arc<Mutex<Vec<String>>>;

    /// The service of a test, which cannot be reached.
    struct Unreachable(Seen);

    impl HttpExchange for Unreachable {
        fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
            self.0.lock().unwrap().push(request.method.to_owned());
            Err("no connection".to_owned())
        }
    }

    /// What reaches the service, and what is said, in a custom flash without
    /// a profile and in a second one.
    fn two_flashes(off: bool, stored: Option<bool>) -> Vec<String> {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.json");
        FileSettings::new(&file)
            .set_share_flash_results(stored)
            .unwrap();
        let seen = Seen::default();
        let said = seen.clone();
        let service = Announced {
            http: Unreachable(seen.clone()),
            before_report: move || said.lock().unwrap().push("said".to_owned()),
        };
        let mut store = ConfigStore::new(Config::default(), None)
            .with_sharing(Arc::new(through(service, off, &file)));
        let phone = PhoneIdentity {
            phone_type: Some("RM-1077".into()),
            platform_id: Some("Test.Platform.1".into()),
            product_code: None,
            phone_firmware: Some("1.2.3.4".into()),
        };
        for _ in 0..2 {
            assert_eq!(store.profile(&phone, Some("5.6.7.8")), None);
            store.report(&AttemptReport {
                phone: &phone,
                ffu_firmware: Some("5.6.7.8"),
                settings: profile_of(FlashSettings::default()),
                succeeded: true,
                chunks_done: 12,
                total_chunks: 12,
                from_store: false,
            });
        }
        seen.lock().unwrap().clone()
    }

    #[test]
    fn a_report_is_announced_before_it_is_sent() {
        let expected = ["GET", "said", "POST", "GET", "said", "POST"];
        assert_eq!(two_flashes(false, None), expected);
        assert_eq!(two_flashes(false, Some(true)), expected);
    }

    #[test]
    fn after_a_no_profiles_are_only_looked_up() {
        assert_eq!(two_flashes(false, Some(false)), ["GET", "GET"]);
    }

    #[test]
    fn a_run_without_sharing_does_not_even_look_up() {
        assert!(two_flashes(true, None).is_empty());
        assert!(two_flashes(true, Some(true)).is_empty());
    }
}
