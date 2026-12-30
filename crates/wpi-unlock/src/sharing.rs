//! The shared flashing profiles: the service through which installs tell
//! each other which settings of the custom flash got through on a phone
//! firmware, so that the next one can skip the search
//! ([`wpi_repo::shared`]).
//!
//! Reports are sent until the user turns that off, which is stored with the
//! other settings of the user ([`SettingsStore`]). None are sent after that,
//! or while the settings cannot be read. Profiles are looked up in any case,
//! by the platform ID and the firmware versions. A report has the product
//! type and the platform ID of the phone, the two firmware versions, the
//! settings of the flash and how it went, the version of the program and a
//! random number that stands for this install. No serial number, no IMEI and
//! no product code.
//!
//! The program gives the way to the service. Without one, as in the demo and
//! in tests, this never asks and never sends, whatever is stored.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use wpi_repo::settings::{self, MemorySettings, SettingsStore, shares_flash_results};
use wpi_repo::shared::{FlashReport, HttpExchange, SharedProfiles};

use crate::{PhoneIdentity, ProfileSharing, SharedLookup};

/// The version the programs tell the service. All crates here have the same.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// What a report has, where it goes and what is never sent, for the texts
/// about it.
pub const REPORT_SENDS: [&str; 3] = [
    "After each custom flash: the phone type (like RM-1045), the platform ID, both firmware \
     versions, the flashing settings that were used and where they came from, whether the flash \
     got through, how many chunks it wrote, the version of this program and a random number that \
     tells the reports of this computer from those of others.",
    "It goes to https://wpinternals-flash-profiles.balcsida.workers.dev. The service keeps a \
     keyed hash of the network a report came from, to count from how many networks a profile \
     was confirmed. It does not keep the address.",
    "No serial number, IMEI, product code, file or anything from the storage of the phone is \
     sent.",
];

/// The settings of the user, which a program can share with its other parts.
pub type SharedSettings = Arc<Mutex<Box<dyn SettingsStore + Send>>>;

/// The service, with the answer of the user from the settings.
#[derive(Clone)]
pub struct Sharing {
    service: Option<Arc<dyn HttpExchange + Send + Sync>>,
    settings: SharedSettings,
}

impl fmt::Debug for Sharing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Sharing")
            .field("reachable", &self.service.is_some())
            .finish()
    }
}

/// A text that is there and not empty.
fn given(text: Option<&str>) -> bool {
    text.is_some_and(|text| !text.is_empty())
}

impl Sharing {
    /// Shares through `service`. `None`: it is never asked and nothing is
    /// sent, whatever is stored.
    pub fn new(
        service: Option<Arc<dyn HttpExchange + Send + Sync>>,
        settings: SharedSettings,
    ) -> Self {
        Sharing { service, settings }
    }
}

impl ProfileSharing for Sharing {
    fn find(
        &self,
        phone: &PhoneIdentity,
        ffu_firmware: Option<&str>,
    ) -> Result<SharedLookup, String> {
        let Some(service) = &self.service else {
            return Ok(SharedLookup::NotAsked);
        };
        // The service looks a profile up by all three.
        if !(given(phone.platform_id.as_deref())
            && given(phone.phone_firmware.as_deref())
            && given(ffu_firmware))
        {
            return Ok(SharedLookup::NotAsked);
        }
        let found = SharedProfiles::new(&**service, APP_VERSION).find(
            phone.phone_type.as_deref(),
            phone.platform_id.as_deref(),
            phone.phone_firmware.as_deref(),
            ffu_firmware,
        );
        match found {
            Ok(Some(profile)) => Ok(SharedLookup::Found(profile)),
            Ok(None) => Ok(SharedLookup::Nothing),
            Err(error) => Err(error.to_string()),
        }
    }

    fn report(&self, report: &FlashReport<'_>) -> Result<bool, String> {
        let Some(service) = &self.service else {
            return Ok(false);
        };
        // The service files a result under all three; without one of them
        // it refuses the report.
        if !(given(report.platform_id)
            && given(report.phone_firmware)
            && given(report.ffu_firmware))
        {
            return Ok(false);
        }
        // The number of this install is made at the first report. The
        // settings are not locked while the report is sent.
        let mut agreed = {
            // A panic while the lock was held left the settings as they were.
            let mut store = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
            if !shares_flash_results(&**store).map_err(|error| error.to_string())? {
                return Ok(false);
            }
            let install_id =
                settings::install_id(&mut **store).map_err(|error| error.to_string())?;
            MemorySettings {
                share_flash_results: Some(true),
                install_id: Some(install_id),
                ..MemorySettings::default()
            }
        };
        SharedProfiles::new(&**service, APP_VERSION)
            .report(&mut agreed, report)
            .map_err(|error| error.to_string())
    }
}
