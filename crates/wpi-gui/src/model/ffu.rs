//! What the screens show of an FFU image before anything is done with it.

use std::path::{Path, PathBuf};

use wpi_ffu::{Ffu, SECTOR_SIZE};

/// A partition of the disk image in an FFU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfuPartition {
    /// The name from the partition table.
    pub name: String,
    /// Its size in bytes.
    pub size: u64,
    /// Whether the image holds data for it. An FFU only stores what is in
    /// use, and leaves for example the data partition to the phone.
    pub present: bool,
}

/// What an FFU image says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfuSummary {
    /// The file.
    pub path: PathBuf,
    /// The platform the image was made for, for example
    /// `Nokia.MSM8226.P6036`.
    pub platform_id: String,
    /// The firmware version from the PLAT partition, when the image has one.
    pub firmware: Option<String>,
    /// The version of the operating system, when it can be read from the
    /// EFIESP partition.
    pub os_version: Option<String>,
    /// The size of the file in bytes.
    pub size: u64,
    /// Whether the image was only downloaded in part. Such an image cannot
    /// be flashed.
    pub partial: bool,
    /// The partitions of the disk image.
    pub partitions: Vec<FfuPartition>,
}

impl FfuSummary {
    /// How many partitions the image holds data for.
    pub fn present_partitions(&self) -> usize {
        self.partitions
            .iter()
            .filter(|partition| partition.present)
            .count()
    }
}

/// Opens an FFU image and reads what the screens show of it.
///
/// Reading the version of the operating system means reading the whole
/// EFIESP partition, so this belongs on the background thread.
pub fn inspect(path: &Path) -> Result<FfuSummary, String> {
    let mut ffu = Ffu::open(path).map_err(|error| error.to_string())?;
    let partial = ffu.is_partial();
    // A version that cannot be read is not a reason to refuse the image: a
    // partial image does not hold these partitions, and the phone checks the
    // image itself.
    let firmware = ffu.firmware_version().ok().flatten();
    let os_version = ffu.os_version().ok().map(|version| version.to_string());
    let partitions = ffu
        .gpt()
        .partitions
        .iter()
        .map(|partition| FfuPartition {
            name: partition.name.clone(),
            size: partition.size_in_sectors() * SECTOR_SIZE,
            present: ffu.is_partition_present(&partition.name).unwrap_or(false),
        })
        .collect();
    Ok(FfuSummary {
        path: path.to_owned(),
        platform_id: ffu.platform_id().to_owned(),
        firmware,
        os_version,
        size: ffu.total_size(),
        partial,
        partitions,
    })
}

/// Whether an image is meant for a phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fit {
    /// The platform of the phone is the platform of the image.
    Fits,
    /// The image was made for another platform.
    Differs {
        /// The platform of the phone.
        phone: String,
        /// The platform of the image.
        image: String,
    },
    /// The phone has not told its platform. It does in flash mode.
    Unknown,
}

/// Compares the platform of an image with the platform of a phone, as the
/// original does when it picks an image for a phone: the platform ID of the
/// phone has to start with that of the image, whatever the case.
pub fn fit(image_platform: &str, phone_platform: Option<&str>) -> Fit {
    let Some(phone) = phone_platform.filter(|id| !id.is_empty()) else {
        return Fit::Unknown;
    };
    let matches = !image_platform.is_empty()
        && phone
            .to_ascii_lowercase()
            .starts_with(&image_platform.to_ascii_lowercase());
    if matches {
        Fit::Fits
    } else {
        Fit::Differs {
            phone: phone.to_owned(),
            image: image_platform.to_owned(),
        }
    }
}

/// A size for people: `1.4 GB`, `512 MB`, `34 KB`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [(&str, u64); 3] = [("GB", 1 << 30), ("MB", 1 << 20), ("KB", 1 << 10)];
    for (unit, size) in UNITS {
        if bytes >= size {
            let tenths = bytes * 10 / size;
            return if tenths.is_multiple_of(10) {
                format!("{} {unit}", tenths / 10)
            } else {
                format!("{}.{} {unit}", tenths / 10, tenths % 10)
            };
        }
    }
    format!("{bytes} bytes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_fits_a_phone_whose_platform_starts_with_that_of_the_image() {
        assert_eq!(
            fit("Nokia.MSM8226.P6036", Some("nokia.msm8226.p6036.1.2")),
            Fit::Fits
        );
        assert_eq!(fit("Nokia.MSM8226.P6036", None), Fit::Unknown);
        assert_eq!(fit("Nokia.MSM8226.P6036", Some("")), Fit::Unknown);
        assert!(matches!(
            fit("Nokia.MSM8226.P6036", Some("Nokia.MSM8926.P6211")),
            Fit::Differs { .. }
        ));
        // An image without a platform fits nothing.
        assert!(matches!(
            fit("", Some("Nokia.MSM8926.P6211")),
            Fit::Differs { .. }
        ));
    }

    #[test]
    fn sizes_are_written_for_people() {
        assert_eq!(human_size(0), "0 bytes");
        assert_eq!(human_size(1024), "1 KB");
        assert_eq!(human_size(1536 * 1024), "1.5 MB");
        assert_eq!(human_size(3 << 30), "3 GB");
    }

    #[test]
    fn a_file_that_is_no_image_is_refused_with_a_reason() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("not-an-image.ffu");
        std::fs::write(&path, b"hello").unwrap();
        let error = inspect(&path).unwrap_err();
        assert!(error.contains("not an FFU image"), "{error}");
    }
}
