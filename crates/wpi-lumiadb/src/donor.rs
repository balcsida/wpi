//! Looks on LumiaDB for an FFU image that can be the donor for the unlock
//! patches. Those need files from a supported OS version.
//!
//! Ported from `DonorFfuFinder.cs`. The catalog names the OS build family
//! of an image, but not the version of the files that the patches look at.
//! So the images are tried one by one, the most likely first, and only the
//! needed part of each is fetched.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use wpi_ffu::Ffu;

use crate::catalog::{self, Device, Firmware, Hosts, eq_ignore_case};
use crate::http::HttpClient;
use crate::partial::{self, PartialDownload};
use crate::{Error, Result, safe_folder_name};

/// The most images that are tried.
pub const MAX_ATTEMPTS: usize = 5;

/// The maintainer of LumiaDB keeps this image on the mirror, as the donor
/// to take.
pub const MIRROR_DONOR_FILE_NAME: &str =
    "RM1085_1078.0053.10586.13169.12742.034EE8_retail_prod_signed.ffu";

/// The text that the original shows when no image fits.
pub const NONE_FOUND_TEXT: &str = "LumiaDB has no FFU-image that can be used. Select an FFU-image with a supported OS-version yourself.";

/// The text that the original shows when the search failed.
pub fn failed_text(error: &dyn std::fmt::Display) -> String {
    format!("No FFU-image could be downloaded: {error}")
}

/// How likely an image is to have OS files of a supported version. Lower
/// is more likely; `None` is not tried at all.
pub fn rank(device: &Device, firmware: &Firmware) -> Option<u32> {
    let name = firmware.ffu_file_name.as_deref()?;
    if eq_ignore_case(name, MIRROR_DONOR_FILE_NAME) {
        return Some(0);
    }

    // An RM-1104 image of build 10586.13169 was checked: its OS files are
    // version 10.0.10586.318, which all the patches take.
    if name.contains(".10586.13169.") {
        return Some(if eq_ignore_case(&device.hardware_model, "RM-1104") {
            1
        } else {
            2
        });
    }

    let os = firmware.os.as_deref()?;
    if os.contains("10.0.10586") {
        Some(10)
    } else if ["10.0.15063", "10.0.15254", "10.0.10240"]
        .iter()
        .any(|build| os.contains(build))
    {
        Some(20)
    } else {
        None
    }
}

/// The images to try, the most likely first. The variants of a phone type
/// share their OS files, so one of each phone type and rank group is
/// enough.
pub fn candidates(devices: &[Device]) -> Vec<(&Device, &Firmware)> {
    struct Candidate<'a> {
        device: &'a Device,
        firmware: &'a Firmware,
        rank: u32,
    }

    let mut groups: Vec<Vec<Candidate<'_>>> = Vec::new();
    for device in devices {
        for firmware in catalog::find_firmwares(device, None) {
            let Some(rank) = rank(device, firmware) else {
                continue;
            };
            let candidate = Candidate {
                device,
                firmware,
                rank,
            };
            match groups.iter_mut().find(|group| {
                group[0].device.hardware_model == device.hardware_model
                    && group[0].rank / 10 == rank / 10
            }) {
                Some(group) => group.push(candidate),
                None => groups.push(vec![candidate]),
            }
        }
    }

    // The first of the lowest rank of each group.
    let mut chosen: Vec<Candidate<'_>> = groups
        .into_iter()
        .filter_map(|group| {
            let lowest = group.iter().map(|c| c.rank).min()?;
            group.into_iter().find(|c| c.rank == lowest)
        })
        .collect();
    chosen.sort_by(|a, b| {
        a.rank.cmp(&b.rank).then_with(|| {
            a.device
                .hardware_model
                .to_uppercase()
                .cmp(&b.device.hardware_model.to_uppercase())
        })
    });
    chosen.into_iter().map(|c| (c.device, c.firmware)).collect()
}

/// Downloads the needed part of an image: from the mirror first. It has
/// only some of the images, and it can be down or moved, so the download
/// host is the fallback. `on_mirror_failed` gets the error of the mirror.
#[allow(clippy::too_many_arguments)]
pub fn download(
    client: &dyn HttpClient,
    hosts: &Hosts,
    device: &Device,
    firmware: &Firmware,
    folder: &Path,
    progress: Option<&(dyn Fn(u64, u64) + Sync)>,
    on_mirror_failed: &dyn Fn(&Error),
    cancel: Option<&AtomicBool>,
) -> Result<PartialDownload> {
    if let Some(url) = hosts.mirror_ffu_url(firmware) {
        match partial::download(client, &url, folder, progress, cancel) {
            Ok(done) => return Ok(done),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(error) => on_mirror_failed(&error),
        }
    }
    let url = hosts
        .ffu_url(device, firmware)
        .ok_or_else(|| Error::Catalog("the package has no FFU image".to_owned()))?;
    partial::download(client, &url, folder, progress, cancel)
}

/// What the search tells while it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report<'a> {
    /// The search starts.
    Looking,
    /// An image is being fetched.
    Downloading {
        /// Its file name.
        name: &'a str,
        /// Bytes that are there, when known.
        progress: Option<(u64, u64)>,
    },
    /// The mirror did not give the image, so it is taken from the download
    /// host.
    MirrorFailed {
        /// Its file name.
        name: &'a str,
        /// What went wrong on the mirror.
        error: String,
    },
    /// An image was fetched and has this OS version.
    Candidate {
        /// Its file name.
        name: &'a str,
        /// Its OS version.
        os_version: String,
        /// Whether that version is supported. When it is not, its partial
        /// FFU is deleted.
        supported: bool,
    },
}

impl std::fmt::Display for Report<'_> {
    /// The texts of the original.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Report::Looking => {
                f.write_str("Looking on LumiaDB for an FFU-image with a supported OS-version...")
            }
            Report::Downloading {
                name,
                progress: None,
            } => write!(f, "Downloading the needed part of {name}..."),
            Report::Downloading {
                name,
                progress: Some((done, total)),
            } => write!(
                f,
                "Downloading the needed part of {name}: {} of {} MB",
                done / 1024 / 1024,
                total / 1024 / 1024
            ),
            Report::MirrorFailed { name, error } => write!(
                f,
                "The LumiaDB mirror did not give {name} ({error}). Taking it from the download host"
            ),
            Report::Candidate {
                name, os_version, ..
            } => write!(f, "Donor candidate {name} has OS version {os_version}"),
        }
    }
}

/// Finds a donor: tries at most [`MAX_ATTEMPTS`] candidates and returns
/// the path of the partial FFU of the first one whose OS version
/// `is_supported` takes, or `None`. The partial FFU of a candidate that
/// does not fit is deleted. An image that cannot be downloaded at all ends
/// the search with its error, as in the original.
///
/// The partial FFUs go to a folder named after the product type in
/// `download_folder`.
pub fn find(
    client: &dyn HttpClient,
    hosts: &Hosts,
    devices: &[Device],
    is_supported: &dyn Fn(&str) -> bool,
    download_folder: &Path,
    report: &(dyn Fn(Report<'_>) + Sync),
    cancel: Option<&AtomicBool>,
) -> Result<Option<PathBuf>> {
    report(Report::Looking);

    for (device, firmware) in candidates(devices).into_iter().take(MAX_ATTEMPTS) {
        let name = firmware.ffu_file_name.as_deref().unwrap_or_default();
        report(Report::Downloading {
            name,
            progress: None,
        });
        let folder = download_folder.join(safe_folder_name(&device.hardware_model)?);
        let progress = |done: u64, total: u64| {
            report(Report::Downloading {
                name,
                progress: Some((done, total)),
            })
        };
        let on_mirror_failed = |error: &Error| {
            report(Report::MirrorFailed {
                name,
                error: error.to_string(),
            })
        };
        let done = download(
            client,
            hosts,
            device,
            firmware,
            &folder,
            Some(&progress),
            &on_mirror_failed,
            cancel,
        )?;

        let os_version = Ffu::open(&done.path)?.os_version()?.to_string();
        let supported = is_supported(&os_version);
        report(Report::Candidate {
            name,
            os_version,
            supported,
        });
        if supported {
            return Ok(Some(done.path));
        }
        std::fs::remove_file(&done.path).map_err(|source| Error::io(&done.path, source))?;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn firmware(name: &str, os: Option<&str>) -> Firmware {
        Firmware {
            ffu_file_name: Some(name.to_owned()),
            os: os.map(str::to_owned),
            firmware: Some("1".to_owned()),
            ..Firmware::default()
        }
    }

    fn device(model: &str, firmwares: Vec<Firmware>) -> Device {
        Device {
            hardware_model: model.to_owned(),
            firmwares,
            ..Device::default()
        }
    }

    #[test]
    fn ranks() {
        let d = device("RM-1104", vec![]);
        let other = device("RM-1085", vec![]);
        assert_eq!(
            rank(
                &other,
                &firmware(&MIRROR_DONOR_FILE_NAME.to_lowercase(), None)
            ),
            Some(0)
        );
        assert_eq!(rank(&d, &firmware("x.10586.13169.y.ffu", None)), Some(1));
        assert_eq!(
            rank(&other, &firmware("x.10586.13169.y.ffu", None)),
            Some(2)
        );
        assert_eq!(
            rank(&d, &firmware("a.ffu", Some("W10 - 10.0.10586"))),
            Some(10)
        );
        assert_eq!(
            rank(&d, &firmware("a.ffu", Some("W10 - 10.0.15063"))),
            Some(20)
        );
        assert_eq!(
            rank(&d, &firmware("a.ffu", Some("W10 - 10.0.15254"))),
            Some(20)
        );
        assert_eq!(
            rank(&d, &firmware("a.ffu", Some("W10 - 10.0.10240"))),
            Some(20)
        );
        assert_eq!(rank(&d, &firmware("a.ffu", Some("W10 - 10.0.14393"))), None);
        assert_eq!(rank(&d, &firmware("a.ffu", None)), None);
        assert_eq!(rank(&d, &Firmware::default()), None);
    }

    #[test]
    fn one_candidate_per_type_and_group_most_likely_first() {
        let devices = vec![
            device(
                "RM-1116",
                vec![
                    firmware("RM1116_a.10586.13169.1.ffu", None),
                    firmware("RM1116_b.ffu", Some("10.0.15063")),
                    firmware("RM1116_c.ffu", Some("10.0.10586")),
                ],
            ),
            device(
                "RM-1104",
                vec![
                    firmware("RM1104_a.ffu", Some("10.0.10586")),
                    firmware("RM1104_b.10586.13169.2.ffu", None),
                    firmware("RM1104_c.10586.13169.3.ffu", None),
                ],
            ),
            device(
                "RM-1085",
                vec![
                    firmware("RM1085_old.ffu", Some("10.0.10586")),
                    firmware(MIRROR_DONOR_FILE_NAME, None),
                    firmware("RM1085_x.ffu", Some("8.10")),
                ],
            ),
            device("rm-1000", vec![firmware("RM1000.ffu", Some("10.0.15254"))]),
        ];
        let names: Vec<&str> = candidates(&devices)
            .iter()
            .map(|(_, f)| f.ffu_file_name.as_deref().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                MIRROR_DONOR_FILE_NAME,
                "RM1104_b.10586.13169.2.ffu",
                "RM1116_a.10586.13169.1.ffu",
                "RM1085_old.ffu",
                "RM1104_a.ffu",
                "RM1116_c.ffu",
                "RM1000.ffu",
                "RM1116_b.ffu",
            ]
        );
    }

    #[test]
    fn report_texts() {
        assert_eq!(
            Report::Looking.to_string(),
            "Looking on LumiaDB for an FFU-image with a supported OS-version..."
        );
        assert_eq!(
            Report::Downloading {
                name: "a.ffu",
                progress: Some((3 * 1024 * 1024 + 5, 20 * 1024 * 1024))
            }
            .to_string(),
            "Downloading the needed part of a.ffu: 3 of 20 MB"
        );
        assert_eq!(failed_text(&"x"), "No FFU-image could be downloaded: x");
    }
}
