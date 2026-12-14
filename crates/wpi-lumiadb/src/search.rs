//! What LumiaDB has for a phone, and what "download all" takes of it.
//!
//! Ported from `FindFiles` and `DownloadAll` of `DownloadsViewModel.cs`,
//! with the same status texts.

use crate::catalog::{self, Device, Firmware, Hosts};
use crate::file_name_from_url;

/// A size lookup is a request per file, so it is only done for a short
/// list of results.
pub const MAX_SIZE_LOOKUPS: usize = 10;

/// What a found file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoundKind {
    /// An FFU image.
    Ffu,
    /// The emergency files of the product type, in one zip.
    Emergency,
    /// The engineering SBL3.
    Sbl3,
}

/// A file that LumiaDB has for the phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFile {
    /// What it is.
    pub kind: FoundKind,
    /// The name as the original lists it: for an FFU image the file name
    /// and the OS version, for example
    /// `RM1077_...ffu  (8.10.15127)`.
    pub name: String,
    /// Where it is.
    pub url: String,
    /// For an FFU image: its package.
    pub firmware: Option<Firmware>,
}

/// What a search found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Search {
    /// The product type as it was looked up, normalized.
    pub product_type: Option<String>,
    /// The phone type that was found, with its product type as the catalog
    /// has it.
    pub device: Option<Device>,
    /// The FFU images (newest first, or for another variant the most
    /// general first), then the emergency files, then the SBL3.
    pub files: Vec<FoundFile>,
    /// What to tell the user, when there is something to tell.
    pub status: Option<String>,
    /// LumiaDB has no FFU for the product code, and the FFUs of the other
    /// variants of the phone type are listed instead.
    pub is_other_variant: bool,
}

impl Search {
    /// The found files of one kind.
    pub fn of_kind(&self, kind: FoundKind) -> impl Iterator<Item = &FoundFile> {
        self.files.iter().filter(move |file| file.kind == kind)
    }

    /// Whether the list is short enough to look up the size of each file.
    pub fn should_look_up_sizes(&self) -> bool {
        self.files.len() <= MAX_SIZE_LOOKUPS
    }
}

/// The text for a catalog that could not be had.
pub fn unreachable_text(error: &dyn std::fmt::Display) -> String {
    format!("LumiaDB could not be reached: {error}")
}

/// The OS text reads like `Windows Phone 8.1 Update 2 - 8.10.15148`. The
/// version at the end is enough for the list.
pub fn short_os(os: &str) -> &str {
    let from = os.rfind(" - ").map_or(0, |at| at + 1);
    os[from..].trim_start_matches(['-', ' '])
}

fn has_text(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

/// Looks the phone up in the catalog.
pub fn find_files(
    devices: &[Device],
    hosts: &Hosts,
    product_type: Option<&str>,
    product_code: Option<&str>,
) -> Search {
    let mut search = Search {
        product_type: product_type.and_then(catalog::normalize_product_type),
        ..Search::default()
    };
    let Some(product_type) = search.product_type.clone() else {
        search.status =
            Some("Fill in the product type of the phone, for example RM-1085.".to_owned());
        return search;
    };
    let Some(device) = catalog::find_device(devices, &product_type) else {
        search.status = Some(format!("LumiaDB has no files for {product_type}."));
        return search;
    };

    let code = has_text(product_code);
    let mut firmwares = catalog::find_firmwares(device, code);
    if firmwares.is_empty() && code.is_some() {
        firmwares = catalog::find_fallback_firmwares(device);
        search.is_other_variant = !firmwares.is_empty();
    }

    for firmware in firmwares {
        let (Some(file_name), Some(url)) = (
            firmware.ffu_file_name.as_deref(),
            hosts.ffu_url(device, firmware),
        ) else {
            continue;
        };
        let name = match firmware.os.as_deref() {
            Some(os) => format!("{file_name}  ({})", short_os(os)),
            None => file_name.to_owned(),
        };
        search.files.push(FoundFile {
            kind: FoundKind::Ffu,
            name,
            url,
            firmware: Some(firmware.clone()),
        });
    }

    if search.is_other_variant {
        search.status = Some(format!(
            "LumiaDB has no FFU for product code {}. These are the FFUs of the other variants of {product_type}, the most general one first.",
            code.unwrap_or_default()
        ));
    } else if search.files.is_empty() {
        search.status = Some(format!("LumiaDB has no FFU for {product_type}."));
    }

    if let Some(url) = hosts.emergency_url(device) {
        search.files.push(FoundFile {
            kind: FoundKind::Emergency,
            name: format!("{product_type} emergency-files"),
            url,
            firmware: None,
        });
    }
    if let Some(url) = hosts.sbl3_url(device) {
        let file = file_name_from_url(&url).unwrap_or_else(|_| url.clone());
        search.files.push(FoundFile {
            kind: FoundKind::Sbl3,
            name: format!("Engineering SBL3 ({file})"),
            url,
            firmware: None,
        });
    }
    search.device = Some(device.clone());
    search
}

/// What "download all" takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadAll {
    /// The files to download: the emergency files, then the FFU image.
    pub files: Vec<FoundFile>,
    /// What to tell the user.
    pub status: Option<String>,
}

/// The newest FFU for the product code, plus the emergency files. Not
/// every FFU of the product type: without a product code only the
/// emergency files are taken.
pub fn choose_download_all(search: &Search, product_code: Option<&str>) -> DownloadAll {
    let mut status = search.status.clone();
    let mut files: Vec<FoundFile> = search.of_kind(FoundKind::Emergency).cloned().collect();
    let first_ffu = search.of_kind(FoundKind::Ffu).next();
    match has_text(product_code) {
        Some(code) => {
            if let Some(ffu) = first_ffu {
                files.push(ffu.clone());
                if search.is_other_variant {
                    status = Some(format!(
                        "LumiaDB has no FFU for product code {code}. The FFU of another variant of {} is downloaded instead: {}",
                        search.product_type.as_deref().unwrap_or_default(),
                        ffu.name
                    ));
                }
            }
        }
        None if first_ffu.is_some() => {
            status = Some("Only the emergency files are downloaded. Fill in the product code to have the FFU picked as well, or use Search and choose one.".to_owned());
        }
        None => {}
    }
    DownloadAll { files, status }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::parse_catalog;
    use crate::catalog::tests::FIXTURE;

    fn devices() -> Vec<Device> {
        parse_catalog(FIXTURE).unwrap()
    }

    #[test]
    fn short_os_texts() {
        assert_eq!(
            short_os("Windows Phone 8.1 Update 2 - 8.10.15148"),
            "8.10.15148"
        );
        assert_eq!(short_os("Windows 10 Mobile"), "Windows 10 Mobile");
        assert_eq!(short_os("- 10.0"), "10.0");
        assert_eq!(short_os("a - b - c"), "c");
    }

    #[test]
    fn finds_ffus_emergency_files_and_sbl3() {
        let devices = devices();
        let hosts = Hosts::default();
        let search = find_files(&devices, &hosts, Some("rm0001"), Some("059AAA2"));
        assert_eq!(search.product_type.as_deref(), Some("RM-0001"));
        assert!(!search.is_other_variant);
        assert_eq!(search.status, None);
        let names: Vec<&str> = search.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "RM0001_01000_B.ffu  (8.10.20000)",
                "RM-0001 emergency-files",
                "Engineering SBL3 (RM0001_SBL3.bin)"
            ]
        );
        assert_eq!(
            search.files[0].url,
            "https://api.lumiadb.com/RM-0001/RM0001_01000_B.ffu"
        );
        assert_eq!(search.files[1].kind, FoundKind::Emergency);
        assert_eq!(search.files[2].kind, FoundKind::Sbl3);
        assert!(search.should_look_up_sizes());

        // Without a product code every FFU, newest first.
        let all = find_files(&devices, &hosts, Some("RM-0001"), None);
        assert_eq!(all.of_kind(FoundKind::Ffu).count(), 3);
        assert_eq!(all.status, None);
    }

    #[test]
    fn statuses() {
        let devices = devices();
        let hosts = Hosts::default();
        assert_eq!(
            find_files(&devices, &hosts, Some(" "), None)
                .status
                .as_deref(),
            Some("Fill in the product type of the phone, for example RM-1085.")
        );
        assert_eq!(
            find_files(&devices, &hosts, None, None).status.as_deref(),
            Some("Fill in the product type of the phone, for example RM-1085.")
        );
        assert_eq!(
            find_files(&devices, &hosts, Some("rm9"), None)
                .status
                .as_deref(),
            Some("LumiaDB has no files for RM-9.")
        );
        let empty = find_files(&devices, &hosts, Some("RM-0002"), None);
        assert_eq!(
            empty.status.as_deref(),
            Some("LumiaDB has no FFU for RM-0002.")
        );
        assert!(empty.files.is_empty());

        let other = find_files(&devices, &hosts, Some("RM-0001"), Some(" 059ZZZ9 "));
        assert!(other.is_other_variant);
        assert_eq!(
            other.status.as_deref(),
            Some(
                "LumiaDB has no FFU for product code 059ZZZ9. These are the FFUs of the other variants of RM-0001, the most general one first."
            )
        );
        assert_eq!(other.files[0].name, "RM0001_GLOBAL.ffu  (8.10.30000)");
    }

    #[test]
    fn download_all_takes_emergency_files_and_the_newest_ffu() {
        let devices = devices();
        let hosts = Hosts::default();

        let search = find_files(&devices, &hosts, Some("RM-0001"), Some("059AAA1"));
        let chosen = choose_download_all(&search, Some("059AAA1"));
        let kinds: Vec<FoundKind> = chosen.files.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [FoundKind::Emergency, FoundKind::Ffu]);
        assert_eq!(chosen.status, None);

        let search = find_files(&devices, &hosts, Some("RM-0001"), None);
        let chosen = choose_download_all(&search, None);
        assert_eq!(chosen.files.len(), 1);
        assert_eq!(
            chosen.status.as_deref(),
            Some(
                "Only the emergency files are downloaded. Fill in the product code to have the FFU picked as well, or use Search and choose one."
            )
        );

        let search = find_files(&devices, &hosts, Some("RM-0001"), Some("059ZZZ9"));
        let chosen = choose_download_all(&search, Some("059ZZZ9"));
        assert_eq!(chosen.files[1].name, "RM0001_GLOBAL.ffu  (8.10.30000)");
        assert_eq!(
            chosen.status.as_deref(),
            Some(
                "LumiaDB has no FFU for product code 059ZZZ9. The FFU of another variant of RM-0001 is downloaded instead: RM0001_GLOBAL.ffu  (8.10.30000)"
            )
        );

        let search = find_files(&devices, &hosts, Some("RM-0002"), Some("1"));
        let chosen = choose_download_all(&search, Some("1"));
        assert!(chosen.files.is_empty());
        assert_eq!(
            chosen.status.as_deref(),
            Some("LumiaDB has no FFU for RM-0002.")
        );
    }
}
