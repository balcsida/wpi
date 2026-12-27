//! The shared flashing profiles: the service through which installs tell
//! each other which settings of the custom flash got through on a phone
//! firmware, so that the next one can skip the search
//! ([`wpi_repo::shared`]).
//!
//! Reports are sent until the user turns that off, which is stored with the
//! other settings of the user ([`Downloads`]). None are sent after that, or
//! while the settings cannot be read. Profiles are looked up in any case, by
//! the platform ID and the firmware versions. A report has the product type
//! and the platform ID of the phone, the two firmware versions, the settings
//! of the flash and how it went, the version of this app and a random
//! number that stands for this install. No serial number, no IMEI and no
//! product code.
//!
//! A [`Downloads`] without a way to the service, like those of the demo and
//! of the tests, never asks and never sends, whatever is stored.

use std::fmt;

use wpi_repo::settings::{self, MemorySettings};
use wpi_repo::shared::{FlashReport, SharedProfiles};
use wpi_unlock::{PhoneIdentity, ProfileSharing, SharedLookup};

use super::download::Downloads;

/// The version this app tells the service.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The service, with the answer of the user from the settings.
#[derive(Clone)]
pub struct Sharing {
    downloads: Downloads,
}

impl fmt::Debug for Sharing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Sharing")
            .field("reachable", &self.downloads.service().is_some())
            .finish()
    }
}

/// A text that is there and not empty.
fn given(text: Option<&str>) -> bool {
    text.is_some_and(|text| !text.is_empty())
}

impl Sharing {
    /// The service as `downloads` reaches it, with the settings of
    /// `downloads`.
    pub fn of(downloads: &Downloads) -> Self {
        Sharing {
            downloads: downloads.clone(),
        }
    }
}

impl ProfileSharing for Sharing {
    fn find(
        &self,
        phone: &PhoneIdentity,
        ffu_firmware: Option<&str>,
    ) -> Result<SharedLookup, String> {
        let Some(service) = self.downloads.service() else {
            return Ok(SharedLookup::NotAsked);
        };
        // The service looks a profile up by all three.
        if !(given(phone.platform_id.as_deref())
            && given(phone.phone_firmware.as_deref())
            && given(ffu_firmware))
        {
            return Ok(SharedLookup::NotAsked);
        }
        let found = SharedProfiles::new(&*service, APP_VERSION).find(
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
        let Some(service) = self.downloads.service() else {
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
            let mut store = self.downloads.store();
            if store
                .share_flash_results()
                .map_err(|error| error.to_string())?
                == Some(false)
            {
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
        SharedProfiles::new(&*service, APP_VERSION)
            .report(&mut agreed, report)
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use wpi_repo::FlashSettings;
    use wpi_repo::shared::{HttpExchange, HttpRequest, HttpResponse, Origin, SERVICE_URL};

    use super::*;

    /// The service of a test: it keeps what it was sent and gives one answer.
    #[derive(Default)]
    struct FakeService {
        requests: Mutex<Vec<HttpRequest>>,
        answer: Mutex<Option<Result<HttpResponse, String>>>,
    }

    impl FakeService {
        fn answers(&self, status: u16, body: &str) {
            *self.answer.lock().unwrap() = Some(Ok(HttpResponse {
                status,
                body: body.as_bytes().to_vec(),
            }));
        }

        fn requests(&self) -> Vec<HttpRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl HttpExchange for FakeService {
        fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
            self.requests.lock().unwrap().push(request.clone());
            self.answer
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| Err("no answer was set".to_owned()))
        }
    }

    fn downloads(service: &Arc<FakeService>) -> Downloads {
        Downloads::offline().with_service(service.clone())
    }

    fn phone() -> PhoneIdentity {
        PhoneIdentity {
            phone_type: Some("RM-1077".into()),
            platform_id: Some("Test.Platform.1".into()),
            product_code: Some("059X000".into()),
            phone_firmware: Some("1.2.3.4".into()),
        }
    }

    fn report<'a>(phone: &'a PhoneIdentity, succeeded: bool) -> FlashReport<'a> {
        FlashReport {
            phone_type: phone.phone_type.as_deref(),
            platform_id: phone.platform_id.as_deref(),
            phone_firmware: phone.phone_firmware.as_deref(),
            ffu_firmware: Some("5.6.7.8"),
            settings: FlashSettings::default(),
            origin: Origin::Scan,
            succeeded,
            chunks_done: 12,
            chunks_total: 257,
        }
    }

    #[test]
    fn after_the_no_of_the_user_profiles_are_only_looked_up() {
        let service = Arc::new(FakeService::default());
        let downloads = downloads(&service);
        let sharing = Sharing::of(&downloads);
        let phone = phone();

        downloads.set_share_flash_results(false).unwrap();
        service.answers(200, r#"{"profiles":[]}"#);
        assert_eq!(
            sharing.find(&phone, Some("5.6.7.8")),
            Ok(SharedLookup::Nothing)
        );
        assert_eq!(sharing.report(&report(&phone, false)), Ok(false));

        let requests = service.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "GET");
        // No number for this install was made either.
        assert_eq!(downloads.store().install_id().unwrap(), None);
    }

    #[test]
    fn settings_that_cannot_be_read_send_no_report() {
        // They may hold a no.
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        std::fs::write(&path, "{\"shareFlashResults\": false").unwrap();
        let service = Arc::new(FakeService::default());
        let downloads = downloads(&service);
        *downloads.store() = Box::new(wpi_repo::settings::FileSettings::new(&path));
        let sharing = Sharing::of(&downloads);
        let phone = phone();
        assert!(!downloads.share_flash_results());
        assert!(sharing.report(&report(&phone, true)).is_err());
        assert!(service.requests().is_empty());
    }

    #[test]
    fn without_a_way_to_the_service_a_yes_sends_nothing() {
        // The downloads of the demo and of the tests.
        let downloads = Downloads::offline();
        downloads.set_share_flash_results(true).unwrap();
        let sharing = Sharing::of(&downloads);
        let phone = phone();
        assert_eq!(
            sharing.find(&phone, Some("5.6.7.8")),
            Ok(SharedLookup::NotAsked)
        );
        assert_eq!(sharing.report(&report(&phone, true)), Ok(false));
        assert_eq!(downloads.store().install_id().unwrap(), None);
    }

    #[test]
    fn without_an_answer_the_service_is_asked_and_told() {
        let service = Arc::new(FakeService::default());
        let downloads = downloads(&service);
        assert!(downloads.share_flash_results());
        let sharing = Sharing::of(&downloads);
        let phone = phone();

        service.answers(200, r#"{"profiles":[]}"#);
        assert_eq!(
            sharing.find(&phone, Some("5.6.7.8")),
            Ok(SharedLookup::Nothing)
        );
        let asked = service.requests();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].method, "GET");
        assert_eq!(
            asked[0].url,
            format!(
                "{SERVICE_URL}/v1/profiles?platform=Test.Platform.1&phoneFirmware=1.2.3.4\
                 &ffuFirmware=5.6.7.8"
            )
        );

        service.answers(200, "{}");
        assert_eq!(sharing.report(&report(&phone, false)), Ok(true));
        let told = service.requests();
        assert_eq!(told.len(), 2);
        assert_eq!(told[1].method, "POST");
        let body = String::from_utf8(told[1].body.clone().unwrap()).unwrap();
        assert!(body.contains(r#""platformId":"Test.Platform.1""#), "{body}");
        assert!(body.contains(r#""outcome":"failed""#), "{body}");
        assert!(
            body.contains(&format!(r#""appVersion":"{APP_VERSION}""#)),
            "{body}"
        );
        // What tells the phone or its owner apart is not part of it.
        assert!(!body.contains("059X000"), "{body}");

        // The number of this install was made, and it is the same next time.
        let id = downloads.store().install_id().unwrap().unwrap();
        assert!(body.contains(&id), "{body}");
        sharing.report(&report(&phone, true)).unwrap();
        let again = String::from_utf8(service.requests()[2].body.clone().unwrap()).unwrap();
        assert!(again.contains(&id), "{again}");
    }

    #[test]
    fn a_phone_that_did_not_tell_its_firmware_is_not_looked_up() {
        let service = Arc::new(FakeService::default());
        let downloads = downloads(&service);
        downloads.set_share_flash_results(true).unwrap();
        let sharing = Sharing::of(&downloads);
        let mut phone = phone();
        assert_eq!(sharing.find(&phone, None), Ok(SharedLookup::NotAsked));
        phone.phone_firmware = None;
        assert_eq!(
            sharing.find(&phone, Some("5.6.7.8")),
            Ok(SharedLookup::NotAsked)
        );
        assert_eq!(sharing.report(&report(&phone, true)), Ok(false));
        assert!(service.requests().is_empty());
    }

    #[test]
    fn an_answer_that_is_no_answer_is_an_error_to_log() {
        let service = Arc::new(FakeService::default());
        let downloads = downloads(&service);
        downloads.set_share_flash_results(true).unwrap();
        let sharing = Sharing::of(&downloads);
        let phone = phone();

        assert!(sharing.find(&phone, Some("5.6.7.8")).is_err());
        service.answers(429, "too many");
        assert!(sharing.find(&phone, Some("5.6.7.8")).is_err());
        assert!(sharing.report(&report(&phone, true)).is_err());
    }

    /// Asks the real service once, for a phone that does not exist: the
    /// way through TLS, the headers and the reading of the answer. Nothing
    /// is reported. Only with `WPI_TEST_SHARING_SERVICE=1`, so that no run
    /// of the tests reaches the network on its own.
    #[test]
    fn the_real_service_answers_a_lookup() {
        if std::env::var_os("WPI_TEST_SHARING_SERVICE").is_none() {
            eprintln!("    (skipped: set WPI_TEST_SHARING_SERVICE=1 to ask the real service)");
            return;
        }
        let downloads =
            Downloads::offline().with_service(Arc::new(wpi_lumiadb::http::UreqClient::new()));
        downloads.set_share_flash_results(true).unwrap();
        let found = Sharing::of(&downloads).find(&phone(), Some("5.6.7.8"));
        assert_eq!(found, Ok(SharedLookup::Nothing));
    }

    #[test]
    fn the_version_is_one_the_service_takes() {
        assert!(!APP_VERSION.is_empty() && APP_VERSION.len() <= 32);
        assert!(
            APP_VERSION
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'))
        );
    }
}
