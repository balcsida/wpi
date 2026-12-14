//! The LumiaDB catalog: which phone types there are and which firmware
//! files LumiaDB has for them.
//!
//! Ported from `LumiaDbModel.cs`. The catalog is one JSON document, an
//! array of devices, each with an array of firmware packages. The files are
//! served by path from a separate download host.

use std::cmp::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use crate::http::{self, HttpClient, Limits};
use crate::{Error, Result};

/// The address of the catalog.
pub const CATALOG_URL: &str = "https://lumiadb.com/database.json";

/// The host the files are served from, by product type and file name.
pub const DOWNLOAD_URL: &str = "https://api.lumiadb.com/";

/// A faster host with a few of the images. The maintainer of LumiaDB asked
/// to take the donor image for the unlock from here, and to keep the other
/// host as the fallback for when this one is gone or moved.
pub const MIRROR_URL: &str = "https://mirror2.lumiadb.com/lumiadbmirror/";

/// The `User-Agent` of every request.
///
/// The maintainer of LumiaDB asked the C# app for the form
/// `WPInternals/<version> (+<project url>)`, to tell its requests from
/// those of browsers. The port sends its own name, version and address in
/// the same form.
pub const USER_AGENT: &str = concat!(
    "wpi/",
    env!("CARGO_PKG_VERSION"),
    " (+",
    env!("CARGO_PKG_REPOSITORY"),
    ")"
);

/// How long the catalog may take to arrive, as in the original.
pub const CATALOG_TIMEOUT: Duration = Duration::from_secs(60);

/// The catalog is about 2 MB. Anything far larger is not the catalog.
const MAX_CATALOG_SIZE: u64 = 64 * 1024 * 1024;

/// One firmware package of a phone type.
///
/// A field that the catalog leaves out, that is not a string or that is
/// empty is `None`, as in the original.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Firmware {
    /// For example `RM-1085 VAR EURO 3B CV BLACK`.
    pub package_title: Option<String>,
    /// For example `1078.0053.10586.13169.12742`.
    pub firmware: Option<String>,
    /// For example `Windows 10 Mobile November Update (Threshold 2) - 10.0.10586 (Version 1511)`.
    pub os: Option<String>,
    /// For example `059X4T0`.
    pub product_code: Option<String>,
    /// The name of the FFU image.
    pub ffu_file_name: Option<String>,
    /// The emergency files: one zip per product type, for example `RM-1085.zip`.
    pub emergency_file_name: Option<String>,
    /// The engineering SBL3. Only listed for the older Spec A phones.
    pub sbl3_file_name: Option<String>,
    /// Set when LumiaDB lists the package but cannot serve it.
    pub notification: Option<String>,
}

/// One phone type.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Device {
    /// The product type, for example `RM-1085`. Devices without one are
    /// left out of the catalog.
    pub hardware_model: String,
    /// For example `Lumia 950 XL`.
    pub phone_model: Option<String>,
    /// The markets of the phone type.
    pub variant: Option<String>,
    /// The firmware packages, in the order of the catalog.
    pub firmwares: Vec<Firmware>,
}

/// Where the catalog and the files are. [`Hosts::default`] is LumiaDB;
/// tests point it at a server of their own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hosts {
    /// The address of the catalog.
    pub catalog: String,
    /// The download host, ending with a slash.
    pub download: String,
    /// The mirror for the donor image, ending with a slash.
    pub mirror: String,
}

impl Default for Hosts {
    fn default() -> Self {
        Hosts {
            catalog: CATALOG_URL.to_owned(),
            download: DOWNLOAD_URL.to_owned(),
            mirror: MIRROR_URL.to_owned(),
        }
    }
}

impl Hosts {
    /// The address of the FFU image of a package on the download host.
    /// `None` when the package has no FFU image.
    pub fn ffu_url(&self, device: &Device, firmware: &Firmware) -> Option<String> {
        let name = firmware.ffu_file_name.as_deref()?;
        Some(format!(
            "{}{}/{}",
            self.download,
            escape_data_string(&device.hardware_model),
            escape_data_string(name)
        ))
    }

    /// The address of the FFU image of a package on the mirror.
    pub fn mirror_ffu_url(&self, firmware: &Firmware) -> Option<String> {
        let name = firmware.ffu_file_name.as_deref()?;
        Some(format!("{}{}", self.mirror, escape_data_string(name)))
    }

    /// The address of the emergency files of a phone type: the first
    /// emergency file name that a package of the device lists.
    pub fn emergency_url(&self, device: &Device) -> Option<String> {
        let name = device
            .firmwares
            .iter()
            .find_map(|firmware| firmware.emergency_file_name.as_deref())?;
        Some(format!(
            "{}{}/{}",
            self.download,
            escape_data_string(&device.hardware_model),
            escape_data_string(name)
        ))
    }

    /// The address of the engineering SBL3 of a phone type.
    pub fn sbl3_url(&self, device: &Device) -> Option<String> {
        let name = device
            .firmwares
            .iter()
            .find_map(|firmware| firmware.sbl3_file_name.as_deref())?;
        Some(format!(
            "{}SBL3/{}",
            self.download,
            escape_data_string(name)
        ))
    }
}

/// Downloads and reads the catalog. It takes up to a minute, as in the
/// original.
pub fn fetch_catalog(client: &dyn HttpClient, hosts: &Hosts) -> Result<Vec<Device>> {
    let text = http::get_text(
        client,
        &hosts.catalog,
        Limits::whole(CATALOG_TIMEOUT),
        MAX_CATALOG_SIZE,
        None,
    )?;
    parse_catalog(&text)
}

/// The catalog, downloaded once and then kept, as the original keeps it
/// for the rest of the run.
#[derive(Debug, Default)]
pub struct CatalogCache {
    devices: Mutex<Option<Arc<Vec<Device>>>>,
}

impl CatalogCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// The catalog; the first call downloads it. A download that fails is
    /// tried again by the next call.
    pub fn get(&self, client: &dyn HttpClient, hosts: &Hosts) -> Result<Arc<Vec<Device>>> {
        let mut devices = self
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(devices) = devices.as_ref() {
            return Ok(Arc::clone(devices));
        }
        let fetched = Arc::new(fetch_catalog(client, hosts)?);
        *devices = Some(Arc::clone(&fetched));
        Ok(fetched)
    }
}

/// Reads the catalog. Fields that are not known are ignored. A device
/// without a product type is left out.
pub fn parse_catalog(json: &str) -> Result<Vec<Device>> {
    let document: Value =
        serde_json::from_str(json).map_err(|error| Error::Catalog(error.to_string()))?;
    let Value::Array(elements) = document else {
        return Err(Error::Catalog("the document is not an array".to_owned()));
    };

    let mut devices = Vec::new();
    for element in &elements {
        let Some(hardware_model) = get_string(element, "hardwareModel") else {
            continue;
        };
        let mut device = Device {
            hardware_model,
            phone_model: get_string(element, "phoneModel"),
            variant: get_string(element, "variant"),
            firmwares: Vec::new(),
        };
        if let Some(Value::Array(firmwares)) = element.get("firmwares") {
            for firmware in firmwares {
                device.firmwares.push(Firmware {
                    package_title: get_string(firmware, "packageTitle"),
                    firmware: get_string(firmware, "firmware"),
                    os: get_string(firmware, "os"),
                    product_code: get_string(firmware, "productCode"),
                    ffu_file_name: get_string(firmware, "ffuFilename"),
                    emergency_file_name: get_string(firmware, "emergencyFilename"),
                    sbl3_file_name: get_string(firmware, "sbl3"),
                    notification: get_string(firmware, "notification"),
                });
            }
        }
        devices.push(device);
    }
    Ok(devices)
}

/// A string member that is not empty.
fn get_string(element: &Value, name: &str) -> Option<String> {
    match element.as_object()?.get(name)? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// `rm1085` and `RM-1085` both give `RM-1085`. Anything else is only trimmed
/// and upper-cased. `None` for an empty text.
pub fn normalize_product_type(product_type: &str) -> Option<String> {
    let result = product_type.trim().to_uppercase();
    if result.is_empty() {
        return None;
    }
    let digits = result
        .strip_prefix("RM")
        .map(|rest| rest.strip_prefix('-').unwrap_or(rest))
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    Some(match digits {
        Some(digits) => format!("RM-{digits}"),
        None => result,
    })
}

/// Whether two texts are equal when case is ignored, like
/// `StringComparison.OrdinalIgnoreCase`.
pub(crate) fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_uppercase)
        .eq(b.chars().flat_map(char::to_uppercase))
}

/// The device of a product type, compared without case.
pub fn find_device<'a>(devices: &'a [Device], product_type: &str) -> Option<&'a Device> {
    let wanted = normalize_product_type(product_type)?;
    devices
        .iter()
        .find(|device| eq_ignore_case(&device.hardware_model, &wanted))
}

/// The device that has a package with this product code. The original
/// only looks devices up by product type; the command line of the port
/// also takes a product code alone.
pub fn find_device_by_product_code<'a>(
    devices: &'a [Device],
    product_code: &str,
) -> Option<&'a Device> {
    let code = product_code.trim();
    if code.is_empty() {
        return None;
    }
    devices.iter().find(|device| {
        device.firmwares.iter().any(|firmware| {
            firmware
                .product_code
                .as_deref()
                .is_some_and(|known| eq_ignore_case(known, code))
        })
    })
}

/// Packages that can be downloaded: with an FFU image and no notification.
fn downloadable(device: &Device) -> impl Iterator<Item = &Firmware> {
    device
        .firmwares
        .iter()
        .filter(|firmware| firmware.ffu_file_name.is_some() && firmware.notification.is_none())
}

/// One entry per FFU file name, compared without case, in the order in
/// which the names first appear. `pick` chooses the entry of a group.
fn one_per_file<'a>(
    firmwares: impl Iterator<Item = &'a Firmware>,
    pick: impl Fn(&[&'a Firmware]) -> &'a Firmware,
) -> Vec<&'a Firmware> {
    let mut groups: Vec<Vec<&Firmware>> = Vec::new();
    for firmware in firmwares {
        let name = firmware.ffu_file_name.as_deref().unwrap_or_default();
        match groups.iter_mut().find(|group| {
            eq_ignore_case(group[0].ffu_file_name.as_deref().unwrap_or_default(), name)
        }) {
            Some(group) => group.push(firmware),
            None => groups.push(vec![firmware]),
        }
    }
    groups.iter().map(|group| pick(group)).collect()
}

/// The packages that can be downloaded for this phone, newest firmware
/// first, one entry per FFU file. Without a product code this is every FFU
/// known for the product type.
pub fn find_firmwares<'a>(device: &'a Device, product_code: Option<&str>) -> Vec<&'a Firmware> {
    let code = product_code.map(str::trim).filter(|code| !code.is_empty());
    let matching = downloadable(device).filter(|firmware| match code {
        None => true,
        Some(code) => firmware
            .product_code
            .as_deref()
            .is_some_and(|known| eq_ignore_case(known, code)),
    });
    let mut found = one_per_file(matching, |group| group[0]);
    found.sort_by(|a, b| compare_firmware(b.firmware.as_deref(), a.firmware.as_deref()));
    found
}

/// For a product code that LumiaDB has no FFU for: the FFUs of the other
/// variants of the same phone type. The maintainer of LumiaDB asked for this
/// instead of an error, with the global or a country variant first.
pub fn find_fallback_firmwares(device: &Device) -> Vec<&Firmware> {
    let mut found = one_per_file(downloadable(device), |group| {
        // The first of the lowest rank.
        group
            .iter()
            .copied()
            .min_by_key(|firmware| variant_rank(firmware))
            .unwrap_or(group[0])
    });
    found.sort_by(|a, b| {
        variant_rank(a)
            .cmp(&variant_rank(b))
            .then_with(|| compare_firmware(b.firmware.as_deref(), a.firmware.as_deref()))
    });
    found
}

/// Package titles read like `RM-1077 GLOBAL SWAP`, `RM-1085 VAR EURO 3B CV
/// BLACK` (CV is a country variant) or `RM-1085 VAR EURO DE VODAFONE SL
/// BLACK` (an operator variant). Lower is more general.
pub fn variant_rank(firmware: &Firmware) -> u8 {
    let title = firmware.package_title.as_deref().unwrap_or_default();
    if contains_word(title, "GLOBAL") {
        0
    } else if contains_word(title, "CV") {
        1
    } else {
        2
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `text` has `word` (upper-case ASCII) as a whole word, without
/// regard to case: `\bWORD\b` with `RegexOptions.IgnoreCase`.
fn contains_word(text: &str, word: &str) -> bool {
    let upper = text.to_ascii_uppercase();
    let mut from = 0;
    while let Some(found) = upper[from..].find(word) {
        let start = from + found;
        let end = start + word.len();
        let before = upper[..start].chars().next_back();
        let after = upper[end..].chars().next();
        if !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char) {
            return true;
        }
        from = start + 1;
        while !upper.is_char_boundary(from) {
            from += 1;
        }
    }
    false
}

/// Compares firmware versions. They are dotted numbers of differing
/// length, so they are compared part by part: as numbers when both parts
/// are numbers, as text otherwise. A missing version counts as empty.
pub fn compare_firmware(x: Option<&str>, y: Option<&str>) -> Ordering {
    let parts_x: Vec<&str> = x.unwrap_or_default().split('.').collect();
    let parts_y: Vec<&str> = y.unwrap_or_default().split('.').collect();
    for i in 0..parts_x.len().max(parts_y.len()) {
        let part_x = parts_x.get(i).copied().unwrap_or_default();
        let part_y = parts_y.get(i).copied().unwrap_or_default();
        let result = match (parse_long(part_x), parse_long(part_y)) {
            (Some(number_x), Some(number_y)) => number_x.cmp(&number_y),
            _ => part_x.cmp(part_y),
        };
        if result != Ordering::Equal {
            return result;
        }
    }
    Ordering::Equal
}

/// `long.TryParse` with its default style: white space around and a sign
/// in front are allowed.
fn parse_long(text: &str) -> Option<i64> {
    text.trim_matches(|c: char| matches!(c, '\t'..='\r' | ' '))
        .parse()
        .ok()
}

/// Percent-encodes everything but the unreserved characters of RFC 3986,
/// as `Uri.EscapeDataString` does.
pub fn escape_data_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A small catalog in the shape of the real one. The entries are made up.
    pub(crate) const FIXTURE: &str = r#"[
      {
        "manufacturer": "Example",
        "hardwareModel": "RM-0001",
        "phoneModel": "Test Phone 1",
        "variant": "Global",
        "image": "/images/test.png",
        "productCodes": ["059AAA1", "059AAA2"],
        "specs": { "released": "never" },
        "isEasterEgg": false,
        "firmwares": [
          { "packageTitle": "RM-0001 VAR EURO DE OPERATOR SL BLACK", "firmware": "01000.00000.00001.00001",
            "os": "Windows Phone 8.1 - 8.10.10000", "productCode": "059AAA1",
            "ffuFilename": "RM0001_01000_A.ffu", "emergencyFilename": "RM-0001.zip" },
          { "packageTitle": "RM-0001 VAR EURO CV WHITE", "firmware": "01000.00000.00002.00001",
            "os": "Windows Phone 8.1 Update - 8.10.20000", "productCode": "059AAA2",
            "ffuFilename": "RM0001_01000_B.ffu" },
          { "packageTitle": "RM-0001 GLOBAL SWAP", "firmware": "9.0.1",
            "os": "Windows Phone 8.1 Update 2 - 8.10.30000", "productCode": "059AAA3",
            "ffuFilename": "RM0001_GLOBAL.ffu" },
          { "packageTitle": "RM-0001 VAR GONE", "firmware": "99.0", "productCode": "059AAA4",
            "ffuFilename": "RM0001_GONE.ffu", "notification": "No longer available" },
          { "packageTitle": "RM-0001 VAR EURO DE OPERATOR SL WHITE", "firmware": "01000.00000.00001.00001",
            "productCode": "059AAA5", "ffuFilename": "rm0001_01000_a.FFU" },
          { "packageTitle": "", "firmware": 5, "productCode": null, "sbl3": "RM0001_SBL3.bin" },
          "not an object"
        ]
      },
      { "hardwareModel": "", "firmwares": [] },
      { "phoneModel": "No type" },
      "not an object",
      { "hardwareModel": "RM-0002", "firmwares": "not an array" }
    ]"#;

    fn fixture() -> Vec<Device> {
        parse_catalog(FIXTURE).unwrap()
    }

    #[test]
    fn parses_devices_and_firmwares() {
        let devices = fixture();
        assert_eq!(devices.len(), 2);
        let device = &devices[0];
        assert_eq!(device.hardware_model, "RM-0001");
        assert_eq!(device.phone_model.as_deref(), Some("Test Phone 1"));
        assert_eq!(device.variant.as_deref(), Some("Global"));
        assert_eq!(device.firmwares.len(), 7);
        assert_eq!(
            device.firmwares[0].emergency_file_name.as_deref(),
            Some("RM-0001.zip")
        );
        // Empty, of another kind or null is "not there".
        let odd = &device.firmwares[5];
        assert_eq!(odd.package_title, None);
        assert_eq!(odd.firmware, None);
        assert_eq!(odd.product_code, None);
        assert_eq!(odd.sbl3_file_name.as_deref(), Some("RM0001_SBL3.bin"));
        assert_eq!(device.firmwares[6], Firmware::default());
        assert!(devices[1].firmwares.is_empty());

        assert!(matches!(parse_catalog("{}"), Err(Error::Catalog(_))));
        assert!(matches!(parse_catalog("[1,"), Err(Error::Catalog(_))));
        assert_eq!(parse_catalog("[]").unwrap(), Vec::new());
    }

    #[test]
    fn product_types_are_normalized() {
        assert_eq!(normalize_product_type("rm1085").as_deref(), Some("RM-1085"));
        assert_eq!(
            normalize_product_type(" RM-1085 ").as_deref(),
            Some("RM-1085")
        );
        assert_eq!(normalize_product_type("rm-").as_deref(), Some("RM-"));
        assert_eq!(normalize_product_type("rm-12a").as_deref(), Some("RM-12A"));
        assert_eq!(normalize_product_type("hd-500").as_deref(), Some("HD-500"));
        assert_eq!(normalize_product_type("RM--1"), Some("RM--1".to_owned()));
        assert_eq!(normalize_product_type("   "), None);
        assert_eq!(normalize_product_type(""), None);

        let devices = fixture();
        assert_eq!(
            find_device(&devices, "rm0001").map(|d| d.hardware_model.as_str()),
            Some("RM-0001")
        );
        assert!(find_device(&devices, "RM-0003").is_none());
        assert!(find_device(&devices, " ").is_none());
        assert_eq!(
            find_device_by_product_code(&devices, " 059aaa2 ").map(|d| d.hardware_model.as_str()),
            Some("RM-0001")
        );
        assert!(find_device_by_product_code(&devices, "059ZZZZ").is_none());
        assert!(find_device_by_product_code(&devices, "").is_none());
    }

    fn names(firmwares: &[&Firmware]) -> Vec<String> {
        firmwares
            .iter()
            .map(|f| f.ffu_file_name.clone().unwrap())
            .collect()
    }

    #[test]
    fn firmwares_newest_first_one_per_file() {
        let devices = fixture();
        let device = &devices[0];
        // The notification and the package without FFU are left out, and
        // the two names that differ only in case are one file. 9.0.1 is
        // older than 01000.x: the parts are numbers.
        assert_eq!(
            names(&find_firmwares(device, None)),
            [
                "RM0001_01000_B.ffu",
                "RM0001_01000_A.ffu",
                "RM0001_GLOBAL.ffu"
            ]
        );
        assert_eq!(
            names(&find_firmwares(device, Some(" 059aaa2"))),
            ["RM0001_01000_B.ffu"]
        );
        // The second package with that file is found by its own code.
        assert_eq!(
            names(&find_firmwares(device, Some("059AAA5"))),
            ["rm0001_01000_a.FFU"]
        );
        assert!(find_firmwares(device, Some("059AAA4")).is_empty());
        assert_eq!(find_firmwares(device, Some("  ")).len(), 3);
    }

    #[test]
    fn fallback_puts_the_general_variants_first() {
        let devices = fixture();
        let found = find_fallback_firmwares(&devices[0]);
        assert_eq!(
            names(&found),
            [
                "RM0001_GLOBAL.ffu",
                "RM0001_01000_B.ffu",
                "RM0001_01000_A.ffu"
            ]
        );
        let rank = |title: &str| {
            variant_rank(&Firmware {
                package_title: Some(title.to_owned()),
                ..Firmware::default()
            })
        };
        assert_eq!(rank("RM-1077 GLOBAL SWAP"), 0);
        assert_eq!(rank("rm-1077 global"), 0);
        assert_eq!(rank("RM-1077 GLOBALSWAP"), 2);
        assert_eq!(rank("RM-1085 VAR EURO 3B CV BLACK"), 1);
        assert_eq!(rank("RM-1085 VAR EURO 3B_CV BLACK"), 2);
        assert_eq!(rank("RM-1085 (CV)"), 1);
        assert_eq!(rank("RM-1085 VAR EURO DE VODAFONE SL BLACK"), 2);
        assert_eq!(rank("ÉCV"), 2);
        assert_eq!(rank("CV"), 1);
        assert_eq!(variant_rank(&Firmware::default()), 2);
    }

    #[test]
    fn firmware_versions_compare_part_by_part() {
        use Ordering::*;
        let cmp = |x: &str, y: &str| compare_firmware(Some(x), Some(y));
        assert_eq!(cmp("1078.0053.10586", "1078.0053.10586"), Equal);
        assert_eq!(cmp("02166.00000.15103", "2166.0.15103"), Equal);
        assert_eq!(cmp("10.0", "9.9"), Greater);
        assert_eq!(cmp("1.2", "1.2.0"), Less);
        assert_eq!(cmp("1.a", "1.b"), Less);
        assert_eq!(cmp("1.10", "1.a"), Less);
        assert_eq!(cmp(" 7", "+7"), Equal);
        assert_eq!(cmp("-1", "0"), Less);
        assert_eq!(compare_firmware(None, Some("")), Equal);
        assert_eq!(compare_firmware(None, Some("0")), Less);
    }

    #[test]
    fn urls_are_escaped_like_escape_data_string() {
        assert_eq!(escape_data_string("RM-1077"), "RM-1077");
        assert_eq!(
            escape_data_string("a b/c?d#e%f+g~h_i.j"),
            "a%20b%2Fc%3Fd%23e%25f%2Bg~h_i.j"
        );
        assert_eq!(escape_data_string("é"), "%C3%A9");

        let devices = fixture();
        let device = &devices[0];
        let hosts = Hosts::default();
        let firmware = find_firmwares(device, Some("059AAA1"))[0];
        assert_eq!(
            hosts.ffu_url(device, firmware).as_deref(),
            Some("https://api.lumiadb.com/RM-0001/RM0001_01000_A.ffu")
        );
        assert_eq!(
            hosts.mirror_ffu_url(firmware).as_deref(),
            Some("https://mirror2.lumiadb.com/lumiadbmirror/RM0001_01000_A.ffu")
        );
        assert_eq!(
            hosts.emergency_url(device).as_deref(),
            Some("https://api.lumiadb.com/RM-0001/RM-0001.zip")
        );
        assert_eq!(
            hosts.sbl3_url(device).as_deref(),
            Some("https://api.lumiadb.com/SBL3/RM0001_SBL3.bin")
        );
        assert_eq!(hosts.emergency_url(&devices[1]), None);
        assert_eq!(hosts.sbl3_url(&devices[1]), None);
        assert_eq!(hosts.ffu_url(device, &Firmware::default()), None);
    }

    #[test]
    fn the_user_agent_names_the_port() {
        assert!(USER_AGENT.starts_with("wpi/"));
        assert!(USER_AGENT.ends_with(" (+https://github.com/balcsida/wpi)"));
    }
}
