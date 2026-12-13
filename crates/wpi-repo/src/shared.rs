//! Flashing profiles shared between installs, through the service in the
//! `FlashProfileService` folder of the repository.
//!
//! Before a custom flash, when there is no profile on this PC and none comes
//! with the app, the app asks the service for one that worked on the same
//! phone firmware with the same FFU firmware. After a custom flash the app
//! sends what happened: the settings, whether the flash got through and how
//! many chunks. A shared profile that does not work costs one failed try,
//! after that the app scans as usual.
//!
//! Nothing is sent unless the user agreed to it. The C# app asks before the
//! first custom flash ([`SHARE_QUESTION`]) and stores the answer; here the
//! answer is read from a [`SettingsStore`], and without a stored "yes"
//! neither a lookup nor a report leaves the PC. (The C# app sends lookups in
//! any case, and only holds back the reports.)
//!
//! This crate does not talk to the network itself. The requests are handed
//! to an [`HttpExchange`], which the app implements with the HTTP library of
//! its choice.

use std::time::Duration;

use crate::json::{Escaping, Json, Member, write_string};
use crate::profile::{FlashProfile, FlashSettings, ProfileSource};
use crate::settings::{self, SettingsStore};
use crate::text::eq_ordinal_ignore_case;
use crate::{Error, Result};

/// The address of the service.
pub const SERVICE_URL: &str = "https://wpinternals-flash-profiles.balcsida.workers.dev";

/// How long the C# app waits for an answer of the service.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// The address of the project, which is part of the `User-Agent` header.
pub const PROJECT_URL: &str = "https://github.com/balcsida/WPinternals";

/// The question that the C# app asks once, before the first custom flash.
/// "Yes" is stored as `Some(true)` and "No" as `Some(false)` with
/// [`SettingsStore::set_share_flash_results`].
pub const SHARE_QUESTION: &str = concat!(
    "Do you want to share how custom flashes go on your phone with other users of Windows Phone Internals?\n\n",
    "Finding the flashing profile of a phone takes many tries, and every try restarts the phone. ",
    "When people share the profiles that worked, the next person with the same phone firmware can skip that search.\n\n",
    "After each custom flash this is sent to https://wpinternals-flash-profiles.balcsida.workers.dev:\n",
    "- the phone type (like RM-1045), the platform ID and the firmware versions of the phone and the FFU-file\n",
    "- the flashing settings that were used, whether the flash got through and how many chunks it wrote\n",
    "- the version of this app and a random number that tells this PC's reports from others\n\n",
    "No serial number, IMEI, product code, file or anything from the phone's storage is sent. ",
    "You can change this later on the Download page."
);

/// An HTTP request for the service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// `GET` or `POST`.
    pub method: &'static str,
    /// The complete address, with the query.
    pub url: String,
    /// The headers to send: name and value. `User-Agent` is always there,
    /// and `Content-Type` when there is a body.
    pub headers: Vec<(&'static str, String)>,
    /// The body, for `POST`.
    pub body: Option<Vec<u8>>,
    /// How long to wait for the answer.
    pub timeout: Duration,
}

/// The answer to an [`HttpRequest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// The status code.
    pub status: u16,
    /// The body. The service answers in UTF-8.
    pub body: Vec<u8>,
}

/// Sends a request to the service and waits for the answer.
///
/// An implementation sends the request as it is given, does not follow
/// redirects to other hosts, and gives every answer back whatever its
/// status. `Err` is for when there is no answer: no connection, or no
/// answer within [`HttpRequest::timeout`]. The text says what went wrong.
pub trait HttpExchange {
    /// Does the exchange.
    fn exchange(&self, request: &HttpRequest) -> std::result::Result<HttpResponse, String>;
}

impl<T: HttpExchange + ?Sized> HttpExchange for &T {
    fn exchange(&self, request: &HttpRequest) -> std::result::Result<HttpResponse, String> {
        (**self).exchange(request)
    }
}

/// How the app came to the settings of a custom flash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Origin {
    /// The app searched for them.
    Scan,
    /// From a profile that was saved on this PC.
    Saved,
    /// From a profile that comes with the app.
    BuiltIn,
    /// From a profile of the service.
    Shared,
}

impl Origin {
    /// How the profile was found that a custom flash used. `None` stands
    /// for no profile: the app searched for the settings.
    pub fn of(profile: Option<&FlashProfile>) -> Self {
        match profile.map(|profile| profile.source) {
            None => Self::Scan,
            Some(ProfileSource::Shared { .. }) => Self::Shared,
            Some(ProfileSource::BuiltIn) => Self::BuiltIn,
            Some(ProfileSource::Saved) => Self::Saved,
        }
    }

    /// The word for it in a report.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scan => "scan",
            Self::Saved => "saved",
            Self::BuiltIn => "builtin",
            Self::Shared => "shared",
        }
    }
}

/// What happened with a custom flash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashReport<'a> {
    /// The product type of the phone, like `RM-1045`.
    pub phone_type: Option<&'a str>,
    /// The platform ID that the phone reports in flash mode.
    pub platform_id: Option<&'a str>,
    /// The firmware version of the phone.
    pub phone_firmware: Option<&'a str>,
    /// The firmware version of the FFU that was used as the template.
    pub ffu_firmware: Option<&'a str>,
    /// The settings that were used.
    pub settings: FlashSettings,
    /// Where the settings came from.
    pub origin: Origin,
    /// Whether the flash got through.
    pub succeeded: bool,
    /// How many chunks were written.
    pub chunks_done: i64,
    /// How many chunks there were to write. When this is less than
    /// `chunks_done`, `chunks_done` is sent for both.
    pub chunks_total: i64,
}

/// The client of the shared profile service.
#[derive(Debug, Clone)]
pub struct SharedProfiles<H> {
    http: H,
    app_version: String,
}

impl<H: HttpExchange> SharedProfiles<H> {
    /// A client that sends its requests through `http`. `app_version` is the
    /// version of the app, like `3.0.9842.40001`; the service takes up to 32
    /// letters, digits, dots, plus and minus signs.
    pub fn new(http: H, app_version: impl Into<String>) -> Self {
        Self {
            http,
            app_version: app_version.into(),
        }
    }

    /// The `User-Agent` header that the app sends.
    pub fn user_agent(&self) -> String {
        format!("WPInternals/{} (+{PROJECT_URL})", self.app_version)
    }

    fn request(
        &self,
        method: &'static str,
        path_and_query: &str,
        body: Option<Vec<u8>>,
    ) -> HttpRequest {
        let mut headers = vec![("User-Agent", self.user_agent())];
        if body.is_some() {
            headers.push(("Content-Type", "application/json; charset=utf-8".to_owned()));
        }
        HttpRequest {
            method,
            url: format!("{SERVICE_URL}{path_and_query}"),
            headers,
            body,
            timeout: TIMEOUT,
        }
    }

    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse> {
        let response = self.http.exchange(request).map_err(Error::Http)?;
        if (200..=299).contains(&response.status) {
            Ok(response)
        } else {
            Err(Error::ServiceStatus {
                status: response.status,
                body: String::from_utf8_lossy(&response.body).into_owned(),
            })
        }
    }

    /// Asks the service for the best profile for a phone and an FFU.
    ///
    /// Returns `Ok(None)` without asking when the user did not agree to
    /// sharing, or when one of platform ID and firmware versions is missing
    /// or empty. Otherwise the first profile of the answer that is valid is
    /// returned, with the texts that were asked for.
    ///
    /// The C# app treats every failure as "no profile" and scans as it
    /// always did. A caller can do the same with the errors of this method.
    pub fn find(
        &self,
        settings: &dyn SettingsStore,
        phone_type: Option<&str>,
        platform_id: Option<&str>,
        phone_firmware: Option<&str>,
        ffu_firmware: Option<&str>,
    ) -> Result<Option<FlashProfile>> {
        let (Some(platform_id), Some(phone_firmware), Some(ffu_firmware)) = (
            given(platform_id),
            given(phone_firmware),
            given(ffu_firmware),
        ) else {
            return Ok(None);
        };
        if settings.share_flash_results()? != Some(true) {
            return Ok(None);
        }
        let query = format!(
            "/v1/profiles?platform={}&phoneFirmware={}&ffuFirmware={}",
            escape_data_string(platform_id),
            escape_data_string(phone_firmware),
            escape_data_string(ffu_firmware)
        );
        let response = self.exchange(&self.request("GET", &query, None))?;

        for shared in read_answer(&response.body)? {
            // An item that is null, or that has no profile, makes the C# app
            // give up on the whole answer.
            let Some(shared) = shared else {
                return Err(answer_error("a profile of the answer is null"));
            };
            let Some(text) = &shared.profile else {
                return Err(answer_error("a profile of the answer has no settings"));
            };
            let Ok(flash_settings) = FlashSettings::from_text(text) else {
                continue;
            };
            let profile = FlashProfile {
                phone_type: phone_type.map(str::to_owned),
                platform_id: Some(platform_id.to_owned()),
                product_code: None,
                phone_firmware: Some(phone_firmware.to_owned()),
                ffu_firmware: Some(ffu_firmware.to_owned()),
                settings: flash_settings,
                source: ProfileSource::Shared {
                    confirmed: shared.confirmed,
                    installs: shared.installs,
                },
            };
            // The same checks as for a profile that is imported from a file.
            if profile.is_valid() {
                return Ok(Some(profile));
            }
        }
        Ok(None)
    }

    /// Sends what happened with a custom flash.
    ///
    /// Returns `Ok(false)` without sending anything when the user did not
    /// agree to sharing, and `Ok(true)` when the service took the report.
    /// The install ID is made and stored at the first report.
    pub fn report(
        &self,
        settings: &mut dyn SettingsStore,
        report: &FlashReport<'_>,
    ) -> Result<bool> {
        if settings.share_flash_results()? != Some(true) {
            return Ok(false);
        }
        let install_id = settings::install_id(settings)?;
        let body = report_body(&install_id, &self.app_version, report);
        self.exchange(&self.request("POST", "/v1/reports", Some(body.into_bytes())))?;
        Ok(true)
    }
}

/// A text that is there and not empty.
fn given(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}

/// `Uri.EscapeDataString`: letters, digits and `-._~` stay, every other
/// character becomes the bytes of its UTF-8 form as `%XX`.
fn escape_data_string(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            escaped.push(char::from(byte));
        } else {
            escaped.push_str(&format!("%{byte:02X}"));
        }
    }
    escaped
}

/// The body of a report, as `System.Text.Json` writes the object that the
/// C# app sends.
fn report_body(install_id: &str, app_version: &str, report: &FlashReport<'_>) -> String {
    let mut body = String::from("{");
    let mut text = |name: &str, value: Option<&str>| {
        if body.len() > 1 {
            body.push(',');
        }
        body.push_str(&format!("\"{name}\":"));
        match value {
            Some(value) => write_string(&mut body, value, Escaping::DotNet),
            None => body.push_str("null"),
        }
    };
    text("installId", Some(install_id));
    text("appVersion", Some(app_version));
    text("type", Some(report.phone_type.unwrap_or("")));
    text("platformId", report.platform_id);
    text("phoneFirmware", report.phone_firmware);
    text("ffuFirmware", report.ffu_firmware);
    text("profile", Some(&report.settings.to_text()));
    text("origin", Some(report.origin.as_str()));
    text(
        "outcome",
        Some(if report.succeeded {
            "success"
        } else {
            "failed"
        }),
    );
    body.push_str(&format!(
        ",\"chunksDone\":{},\"chunksTotal\":{}}}",
        report.chunks_done,
        report.chunks_total.max(report.chunks_done)
    ));
    body
}

/// One profile of an answer of the service.
#[derive(Debug, Default, PartialEq, Eq)]
struct SharedProfile {
    /// The settings as text.
    profile: Option<String>,
    /// How many installs reported that the profile worked.
    installs: i32,
    /// Whether the service counts the profile as confirmed.
    confirmed: bool,
}

fn answer_error(message: impl Into<String>) -> Error {
    Error::ServiceAnswer(message.into())
}

/// Finds the member that .NET takes for a property: names are compared
/// without regard to case, and of a name that is written twice the last one
/// counts.
///
/// .NET compares a name that is written without escapes as bytes, so that
/// bytes that are not UTF-8 make a name that is simply not known. A name
/// with escapes is made text first, and an escape that is half of a
/// surrogate pair fails the whole answer.
fn each_member<'a, 'b>(
    members: &'b [Member<'a>],
    mut visit: impl FnMut(&str, &'b Json<'a>) -> Result<()>,
) -> Result<()> {
    for member in members {
        match member.name.decode() {
            Some(name) => visit(&name, &member.value)?,
            None if member.name.has_escapes() => {
                return Err(answer_error("the name of a member is not valid text"));
            }
            None => {}
        }
    }
    Ok(())
}

/// Reads the answer to a lookup the way the C# app does it with
/// `System.Text.Json`: `{"profiles":[{"profile":"...","installs":3,
/// "networks":2,"failures":0,"maxChunks":2048,"confirmed":true}]}`.
///
/// Members that are not known are passed over. The numbers can be written
/// as strings. A member of the wrong kind is an error for the whole answer,
/// wherever it is. An item of the list can be `null`.
fn read_answer(body: &[u8]) -> Result<Vec<Option<SharedProfile>>> {
    let members = match Json::parse(body)? {
        Json::Null => return Ok(Vec::new()),
        Json::Object(members) => members,
        _ => return Err(answer_error("the answer is not a JSON object")),
    };
    let mut profiles = Vec::new();
    each_member(&members, |name, value| {
        if !eq_ordinal_ignore_case(name, "profiles") {
            return Ok(());
        }
        profiles = match value {
            Json::Null => Vec::new(),
            Json::Array(items) => items
                .iter()
                .map(read_shared_profile)
                .collect::<Result<_>>()?,
            _ => return Err(answer_error("\"profiles\" is not a list")),
        };
        Ok(())
    })?;
    Ok(profiles)
}

fn read_shared_profile(item: &Json<'_>) -> Result<Option<SharedProfile>> {
    let members = match item {
        Json::Null => return Ok(None),
        Json::Object(members) => members,
        _ => return Err(answer_error("a profile of the answer is not a JSON object")),
    };
    let mut shared = SharedProfile::default();
    each_member(members, |name, value| {
        let is = |known: &str| eq_ordinal_ignore_case(name, known);
        let not = |kind: &str| answer_error(format!("\"{name}\" is not {kind}"));
        if is("profile") {
            shared.profile = match value {
                Json::Null => None,
                Json::String(raw) => Some(raw.decode().ok_or_else(|| not("valid text"))?),
                _ => return Err(not("a text")),
            };
        } else if is("installs") {
            shared.installs = value.as_i32().ok_or_else(|| not("a 32-bit number"))?;
        } else if is("networks") || is("failures") {
            // Not used, but .NET reads them all the same.
            value.as_i32().ok_or_else(|| not("a 32-bit number"))?;
        } else if is("maxChunks") {
            value.as_i64().ok_or_else(|| not("a 64-bit number"))?;
        } else if is("confirmed") {
            shared.confirmed = match value {
                Json::Bool(confirmed) => *confirmed,
                _ => return Err(not("true or false")),
            };
        }
        Ok(())
    })?;
    Ok(Some(shared))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::MemorySettings;
    use std::cell::RefCell;

    /// A stand-in for the service that follows its source,
    /// `FlashProfileService/src/index.ts`: the same paths, the same checks
    /// of what comes in, and the same shapes of what goes out.
    #[derive(Default)]
    struct Service {
        /// What `/v1/profiles` hands out, as the JSON text of the list.
        profiles: String,
        requests: RefCell<Vec<HttpRequest>>,
    }

    fn unescape(text: &str) -> String {
        let bytes = text.as_bytes();
        let mut out = Vec::new();
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'%' {
                out.push(u8::from_str_radix(&text[index + 1..index + 3], 16).unwrap());
                index += 3;
            } else {
                out.push(bytes[index]);
                index += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    fn matches(text: &str, allowed: &str, lengths: std::ops::RangeInclusive<usize>) -> bool {
        lengths.contains(&text.len())
            && text
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || allowed.contains(character))
    }

    fn error(status: u16, message: &str) -> HttpResponse {
        HttpResponse {
            status,
            body: format!("{{\"error\":\"{message}\"}}").into_bytes(),
        }
    }

    impl Service {
        fn lookup(&self, query: &str) -> HttpResponse {
            let parameter = |name: &str| {
                query
                    .split('&')
                    .filter_map(|pair| pair.split_once('='))
                    .find(|(known, _)| *known == name)
                    .map(|(_, value)| unescape(value))
                    .unwrap_or_default()
            };
            if !matches(&parameter("platform"), "._-", 3..=64)
                || !matches(&parameter("phoneFirmware"), "._-", 1..=40)
                || !matches(&parameter("ffuFirmware"), "._-", 1..=40)
            {
                return error(400, "platform, phoneFirmware and ffuFirmware are required");
            }
            HttpResponse {
                status: 200,
                body: format!("{{\"profiles\":{}}}", self.profiles).into_bytes(),
            }
        }

        fn receive(&self, body: &[u8]) -> HttpResponse {
            if body.len() > 4096 {
                return error(413, "Report is too large");
            }
            let Ok(Json::Object(members)) = Json::parse(body) else {
                return error(400, "Report is not JSON");
            };
            let member = |name: &str| {
                members
                    .iter()
                    .find(|member| member.name.decode().as_deref() == Some(name))
                    .map(|member| &member.value)
            };
            let text = |name: &str| match member(name) {
                Some(Json::String(raw)) => raw.decode(),
                _ => None,
            };
            type Check<'a> = (&'a str, &'a dyn Fn(&str) -> bool, &'a str);
            let checks: [Check<'_>; 9] = [
                (
                    "installId",
                    &crate::settings::is_install_id,
                    "installId must be a UUID",
                ),
                (
                    "appVersion",
                    &|value| matches(value, ".+-", 1..=32),
                    "appVersion is not valid",
                ),
                (
                    "type",
                    &|value| matches(value, "._-", 0..=24),
                    "type is not valid",
                ),
                (
                    "platformId",
                    &|value| matches(value, "._-", 3..=64),
                    "platformId is not valid",
                ),
                (
                    "phoneFirmware",
                    &|value| matches(value, "._-", 1..=40),
                    "phoneFirmware is not valid",
                ),
                (
                    "ffuFirmware",
                    &|value| matches(value, "._-", 1..=40),
                    "ffuFirmware is not valid",
                ),
                (
                    "profile",
                    &|value| {
                        value.len() == 16
                            && value.ends_with("==")
                            && FlashSettings::from_text(value).is_ok_and(|settings| {
                                settings.is_valid() && settings.to_text() == value
                            })
                    },
                    "profile is not a valid flashing profile",
                ),
                (
                    "origin",
                    &|value| ["scan", "saved", "builtin", "shared"].contains(&value),
                    "origin is not valid",
                ),
                (
                    "outcome",
                    &|value| ["success", "failed"].contains(&value),
                    "outcome is not valid",
                ),
            ];
            for (name, check, message) in checks {
                if !text(name).is_some_and(|value| check(&value)) {
                    return error(400, message);
                }
            }
            let number = |name: &str| match member(name) {
                Some(Json::Number(literal)) => literal.parse::<i64>().ok(),
                _ => None,
            };
            let (Some(done), Some(total)) = (number("chunksDone"), number("chunksTotal")) else {
                return error(400, "chunksDone and chunksTotal must be integers");
            };
            if done < 0 || total < done || total > 10_000_000 {
                return error(400, "chunksDone and chunksTotal are out of range");
            }
            HttpResponse {
                status: 204,
                body: Vec::new(),
            }
        }
    }

    impl HttpExchange for Service {
        fn exchange(&self, request: &HttpRequest) -> std::result::Result<HttpResponse, String> {
            self.requests.borrow_mut().push(request.clone());
            let rest = request
                .url
                .strip_prefix(SERVICE_URL)
                .ok_or("another host")?;
            let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
            Ok(match (path, request.method) {
                ("/v1/profiles", "GET") => self.lookup(query),
                ("/v1/profiles", _) => error(405, "Use GET"),
                ("/v1/reports", "POST") => {
                    self.receive(request.body.as_deref().unwrap_or_default())
                }
                ("/v1/reports", _) => error(405, "Use POST"),
                _ => error(404, "Not found"),
            })
        }
    }

    fn agreed() -> MemorySettings {
        MemorySettings {
            share_flash_results: Some(true),
            ..MemorySettings::default()
        }
    }

    const GOOD: &str = r#"{"profile":"AQAABgAAAAgAAw==","installs":3,"networks":2,"failures":0,"maxChunks":2048,"confirmed":true}"#;

    #[test]
    fn nothing_is_sent_without_a_stored_yes() {
        let service = Service {
            profiles: format!("[{GOOD}]"),
            ..Service::default()
        };
        let client = SharedProfiles::new(&service, "3.0.1.2");
        let report = FlashReport {
            phone_type: Some("RM-1045"),
            platform_id: Some("Nokia.MSM8974.P6180.2.2"),
            phone_firmware: Some("02540.00019.14522.26000"),
            ffu_firmware: Some("02540.00019.15236.45004"),
            settings: FlashSettings::from_text("AQAABgAAAAgAAw==").unwrap(),
            origin: Origin::Scan,
            succeeded: true,
            chunks_done: 10,
            chunks_total: 10,
        };
        for answer in [None, Some(false)] {
            let mut settings = MemorySettings {
                share_flash_results: answer,
                ..MemorySettings::default()
            };
            let found = client
                .find(
                    &settings,
                    None,
                    report.platform_id,
                    report.phone_firmware,
                    report.ffu_firmware,
                )
                .unwrap();
            assert_eq!(found, None);
            assert!(!client.report(&mut settings, &report).unwrap());
            // Not even an install ID is made.
            assert_eq!(settings.install_id, None);
        }
        assert!(service.requests.borrow().is_empty());

        let mut settings = agreed();
        assert!(client.report(&mut settings, &report).unwrap());
        assert!(
            client
                .find(
                    &settings,
                    None,
                    report.platform_id,
                    report.phone_firmware,
                    report.ffu_firmware
                )
                .unwrap()
                .is_some()
        );
        assert_eq!(service.requests.borrow().len(), 2);
    }

    #[test]
    fn a_lookup_is_what_the_service_expects() {
        let service = Service {
            profiles: format!("[{GOOD}]"),
            ..Service::default()
        };
        let client = SharedProfiles::new(&service, "3.0.1.2");
        let found = client
            .find(
                &agreed(),
                Some("RM-1045"),
                Some("Nokia.MSM8974.P6180.2.2"),
                Some("02540.00019.14522.26000"),
                Some("02540.00019.15236.45004"),
            )
            .unwrap()
            .unwrap();
        assert_eq!(found.phone_type.as_deref(), Some("RM-1045"));
        assert_eq!(
            found.platform_id.as_deref(),
            Some("Nokia.MSM8974.P6180.2.2")
        );
        assert_eq!(found.settings.fill_size, 0x60000);
        assert_eq!(
            found.source,
            ProfileSource::Shared {
                confirmed: true,
                installs: 3
            }
        );
        assert_eq!(Origin::of(Some(&found)), Origin::Shared);

        let requests = service.requests.borrow();
        assert_eq!(
            requests[0],
            HttpRequest {
                method: "GET",
                url: "https://wpinternals-flash-profiles.balcsida.workers.dev/v1/profiles?platform=Nokia.MSM8974.P6180.2.2&phoneFirmware=02540.00019.14522.26000&ffuFirmware=02540.00019.15236.45004".to_owned(),
                headers: vec![(
                    "User-Agent",
                    "WPInternals/3.0.1.2 (+https://github.com/balcsida/WPinternals)".to_owned()
                )],
                body: None,
                timeout: Duration::from_secs(10),
            }
        );
    }

    #[test]
    fn lookups_that_are_not_sent_or_not_answered() {
        let service = Service {
            profiles: "[]".to_owned(),
            ..Service::default()
        };
        let client = SharedProfiles::new(&service, "3.0.1.2");
        let settings = agreed();
        for (platform, phone, ffu) in [
            (None, Some("1"), Some("2")),
            (Some(""), Some("1"), Some("2")),
            (Some("P.1"), None, Some("2")),
            (Some("P.1"), Some(""), Some("2")),
            (Some("P.1"), Some("1"), None),
            (Some("P.1"), Some("1"), Some("")),
        ] {
            assert_eq!(
                client.find(&settings, None, platform, phone, ffu).unwrap(),
                None
            );
        }
        assert!(service.requests.borrow().is_empty());

        // Nothing is known for this phone.
        assert_eq!(
            client
                .find(&settings, None, Some("P.1"), Some("1"), Some("2"))
                .unwrap(),
            None
        );
        // The service refuses texts that cannot be platform IDs.
        let refused = client.find(&settings, None, Some("P 1 é"), Some("1"), Some("2"));
        assert!(
            matches!(refused, Err(Error::ServiceStatus { status: 400, .. })),
            "{refused:?}"
        );
        let requests = service.requests.borrow();
        assert!(
            requests[1].url.contains("platform=P%201%20%C3%A9&"),
            "{}",
            requests[1].url
        );
    }

    #[test]
    fn the_first_valid_profile_of_an_answer_is_taken() {
        let find = |profiles: &str| {
            let service = Service {
                profiles: profiles.to_owned(),
                ..Service::default()
            };
            SharedProfiles::new(&service, "1")
                .find(&agreed(), None, Some("P.1"), Some("1"), Some("2"))
                .map(|found| found.map(|profile| profile.settings.fill_size))
        };
        let item = |profile: &str| {
            format!("{{\"profile\":\"{profile}\",\"installs\":1,\"confirmed\":false}}")
        };
        // Out of range, not a profile, then a good one.
        let list = format!(
            "[{},{},{}]",
            item("AQAABgAAAAQAAw=="),
            item("AQID"),
            item("AQAAAgAAAAQAAQ==")
        );
        assert_eq!(find(&list).unwrap(), Some(0x20000));
        assert_eq!(
            find(&format!("[{}]", item("AQAABgAAAAQAAw=="))).unwrap(),
            None
        );
        assert_eq!(find("null").unwrap(), None);
        // A null before a good profile spoils the answer, one after it does not.
        assert!(matches!(
            find(&format!("[null,{GOOD}]")),
            Err(Error::ServiceAnswer(_))
        ));
        assert!(matches!(
            find(&format!("[{{\"profile\":null}},{GOOD}]")),
            Err(Error::ServiceAnswer(_))
        ));
        assert_eq!(find(&format!("[{GOOD},null]")).unwrap(), Some(0x60000));
        // A member of the wrong kind spoils it wherever it is.
        assert!(matches!(
            find(&format!("[{GOOD},{{\"profile\":\"x\",\"installs\":2.5}}]")),
            Err(Error::ServiceAnswer(_))
        ));
        assert!(matches!(find("{}"), Err(Error::ServiceAnswer(_))));
        assert!(matches!(find("[1"), Err(Error::Json { .. })));
    }

    #[test]
    fn a_report_is_what_the_service_expects() {
        let service = Service::default();
        let client = SharedProfiles::new(&service, "3.0.1.2");
        let mut settings = agreed();
        let mut report = FlashReport {
            phone_type: None,
            platform_id: Some("Nokia.MSM8974.P6180.2.2"),
            phone_firmware: Some("02540.00019.14522.26000"),
            ffu_firmware: Some("02540.00019.15236.45004"),
            settings: FlashSettings::from_text("AQAABgAAAAgAAw==").unwrap(),
            origin: Origin::BuiltIn,
            succeeded: false,
            chunks_done: 17,
            chunks_total: 5,
        };
        assert!(client.report(&mut settings, &report).unwrap());
        let install_id = settings.install_id.clone().unwrap();
        {
            let requests = service.requests.borrow();
            assert_eq!(requests[0].method, "POST");
            assert_eq!(requests[0].url, format!("{SERVICE_URL}/v1/reports"));
            assert_eq!(
                requests[0].headers,
                [
                    ("User-Agent", client.user_agent()),
                    ("Content-Type", "application/json; charset=utf-8".to_owned())
                ]
            );
            assert_eq!(
                String::from_utf8(requests[0].body.clone().unwrap()).unwrap(),
                format!(
                    "{{\"installId\":\"{install_id}\",\"appVersion\":\"3.0.1.2\",\"type\":\"\",\"platformId\":\"Nokia.MSM8974.P6180.2.2\",\"phoneFirmware\":\"02540.00019.14522.26000\",\"ffuFirmware\":\"02540.00019.15236.45004\",\"profile\":\"AQAABgAAAAgAAw==\",\"origin\":\"builtin\",\"outcome\":\"failed\",\"chunksDone\":17,\"chunksTotal\":17}}"
                )
            );
        }

        // The same install ID goes with the next report.
        report.succeeded = true;
        report.origin = Origin::Shared;
        assert!(client.report(&mut settings, &report).unwrap());
        assert_eq!(settings.install_id.as_deref(), Some(install_id.as_str()));

        // What the service refuses comes back as its status and message.
        report.settings.header_size = 0;
        let refused = client.report(&mut settings, &report);
        match refused {
            Err(Error::ServiceStatus { status: 400, body }) => {
                assert_eq!(
                    body,
                    "{\"error\":\"profile is not a valid flashing profile\"}"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn no_answer_is_an_error() {
        struct Offline;
        impl HttpExchange for Offline {
            fn exchange(
                &self,
                _request: &HttpRequest,
            ) -> std::result::Result<HttpResponse, String> {
                Err("No such host is known.".to_owned())
            }
        }
        let client = SharedProfiles::new(Offline, "1");
        let found = client.find(&agreed(), None, Some("P.1"), Some("1"), Some("2"));
        assert!(matches!(found, Err(Error::Http(message)) if message == "No such host is known."));
    }

    #[test]
    fn origins() {
        assert_eq!(Origin::of(None), Origin::Scan);
        let mut profile = FlashProfile::default();
        assert_eq!(Origin::of(Some(&profile)), Origin::Saved);
        profile.source = ProfileSource::BuiltIn;
        assert_eq!(Origin::of(Some(&profile)), Origin::BuiltIn);
        assert_eq!(
            [Origin::Scan, Origin::Saved, Origin::BuiltIn, Origin::Shared].map(Origin::as_str),
            ["scan", "saved", "builtin", "shared"]
        );
    }

    #[test]
    fn escaping_of_queries() {
        assert_eq!(escape_data_string("A.B-C_D~E"), "A.B-C_D~E");
        assert_eq!(
            escape_data_string("a b+c/d?e&f=g#h%i"),
            "a%20b%2Bc%2Fd%3Fe%26f%3Dg%23h%25i"
        );
        assert_eq!(escape_data_string("é😀"), "%C3%A9%F0%9F%98%80");
    }

    #[test]
    fn the_question_names_the_service() {
        assert!(SHARE_QUESTION.contains(SERVICE_URL));
    }
}
