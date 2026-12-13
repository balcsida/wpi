//! Finding the disk of the phone among the disks of the machine.
//!
//! The C# asks WMI for the drive with the hardware name of a Lumia in Mass
//! Storage mode. That needs a platform API on every system. Here the disks
//! are told apart by what is on them: the first 34 sectors of every candidate
//! are read, and only a disk with the partition table of a Windows Phone is
//! accepted (see [`is_phone_layout`](crate::is_phone_layout)).

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use wpi_gpt::Gpt;

use crate::disk::{Access, FileDisk, SECTOR_SIZE, SectorDisk};
use crate::layout::{MIN_PHONE_MARKERS, phone_markers};
use crate::mass_storage::MassStorage;
use crate::{Error, Result};

/// Number of sectors at the start of a disk that are looked at: the
/// protective MBR, the GPT header and a partition table of 128 entries.
pub const HEAD_SECTORS: u64 = 34;

/// A disk of the machine that could be the phone.
///
/// What the operating system tells about the disk without opening it is in
/// the optional fields. Linux tells all of it through sysfs. On Windows and
/// macOS nothing is known without a platform API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Path of the raw disk: `\\.\PhysicalDrive1`, `/dev/sdb`, `/dev/rdisk2`.
    pub path: PathBuf,
    /// Whether the disk is connected through USB.
    pub usb: Option<bool>,
    /// Whether the system calls the disk removable.
    pub removable: Option<bool>,
    /// Vendor name of the disk, such as `Qualcomm`.
    pub vendor: Option<String>,
    /// Model name of the disk, such as `MMC Storage`.
    pub model: Option<String>,
}

impl Candidate {
    /// A candidate of which only the path is known: a disk that the user named.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Candidate {
            path: path.into(),
            usb: None,
            removable: None,
            vendor: None,
            model: None,
        }
    }

    /// Returns whether vendor and model are those of a Lumia in Mass Storage
    /// mode: `Qualcomm` `MMC Storage`, or `MSFT` `PHONE MMC STOR`.
    ///
    /// These are the names that the C# looks for in the hardware name of the
    /// drive (`VEN_QUALCOMM&PROD_MMC_STORAGE` and `VEN_MSFT&PROD_PHONE_MMC_STOR`).
    pub fn has_phone_identity(&self) -> bool {
        let normalize = |text: &Option<String>| {
            text.as_deref()
                .unwrap_or_default()
                .trim()
                .to_ascii_uppercase()
                .replace(' ', "_")
        };
        let (vendor, model) = (normalize(&self.vendor), normalize(&self.model));
        (vendor == "QUALCOMM" && model.starts_with("MMC_STORAGE"))
            || (vendor == "MSFT" && model.starts_with("PHONE_MMC_STOR"))
    }
}

/// Lists and opens the disks of the machine.
///
/// [`SystemDisks`] is the implementation for the real disks. Tests use one
/// that hands out images in memory.
pub trait DiskOpener {
    /// The kind of disk that is opened.
    type Disk: SectorDisk;

    /// Lists the disks that could be the phone, without opening any.
    fn candidates(&self) -> io::Result<Vec<Candidate>>;

    /// Opens a disk.
    ///
    /// The error of the operating system is returned as it is:
    /// `NotFound` for a disk that does not exist and `PermissionDenied` for
    /// one that may not be opened are told apart by the caller.
    fn open(&self, candidate: &Candidate, access: Access) -> io::Result<Self::Disk>;

    /// The volumes of the disk that the operating system has mounted, as
    /// texts for an error message. Writing to the disk is refused while
    /// there are any.
    ///
    /// The default knows of none.
    fn mounted_volumes(&self, _candidate: &Candidate) -> io::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

/// Why a disk was not taken for the phone.
#[derive(Debug)]
pub enum Rejection {
    /// The disk is known not to be connected through USB. It was not opened.
    NotUsb,
    /// Another disk has the vendor and model names of a phone, and this one
    /// has not. It was not opened.
    OtherIdentity,
    /// The operating system did not allow opening the disk.
    AccessDenied,
    /// The disk could not be opened or read.
    Unreadable(Error),
    /// The disk has no GUID partition table: it has an MBR only, or nothing.
    NoPartitionTable,
    /// The GUID partition table could not be read.
    BadPartitionTable(wpi_gpt::Error),
    /// The partition table is not that of a Windows Phone.
    NotAPhone {
        /// The partitions of [`PHONE_MARKERS`](crate::PHONE_MARKERS) that it has.
        markers: Vec<&'static str>,
    },
}

/// A disk that has the partition table of a Windows Phone.
///
/// The only way to get one is a check of the disk by [`find_phone_disks`] or
/// [`check_disk`], and the only way from here to a disk that can be written
/// is [`open`](Self::open), which checks again that it is the same disk.
#[derive(Debug, Clone)]
pub struct PhoneDisk {
    candidate: Candidate,
    head: Vec<u8>,
    markers: Vec<&'static str>,
}

impl PhoneDisk {
    /// What is known about the disk without opening it.
    pub fn candidate(&self) -> &Candidate {
        &self.candidate
    }

    /// Path of the raw disk.
    pub fn path(&self) -> &Path {
        &self.candidate.path
    }

    /// The partitions of [`PHONE_MARKERS`](crate::PHONE_MARKERS) that the disk has.
    pub fn markers(&self) -> &[&'static str] {
        &self.markers
    }

    /// The first 34 sectors of the disk, as they were when it was checked.
    pub fn head(&self) -> &[u8] {
        &self.head
    }

    /// The partition table, as it was when the disk was checked.
    pub fn gpt(&self) -> Result<Gpt> {
        Ok(Gpt::parse(self.head[SECTOR_SIZE..].to_vec())?)
    }

    /// Opens the disk.
    ///
    /// The first 34 sectors are read again and compared with what was
    /// checked. A disk that differs is refused with [`Error::DiskChanged`]:
    /// the phone may have been unplugged, and the system may have given its
    /// name to another disk.
    ///
    /// For writing, the disk is also refused while the system has volumes of
    /// it mounted ([`Error::VolumesMounted`]), as far as the opener can tell.
    pub fn open<O: DiskOpener>(&self, opener: &O, access: Access) -> Result<MassStorage<O::Disk>> {
        let path = self.path();
        if access == Access::ReadWrite {
            let mounts = opener
                .mounted_volumes(&self.candidate)
                .map_err(|source| Error::file(path, source))?;
            if !mounts.is_empty() {
                return Err(Error::VolumesMounted {
                    path: path.to_owned(),
                    mounts,
                });
            }
        }

        let disk = opener
            .open(&self.candidate, access)
            .map_err(|source| open_error(path, source))?;
        let mut storage = MassStorage::new(disk);
        let head = storage.read_sectors(0, HEAD_SECTORS)?;
        if head != self.head {
            return Err(Error::DiskChanged(path.to_owned()));
        }
        Ok(storage)
    }
}

/// The result of looking at every disk of the machine.
#[derive(Debug)]
pub struct Survey {
    /// The disks that have the partition table of a Windows Phone.
    pub phones: Vec<PhoneDisk>,
    /// The other disks, and why each was not taken.
    pub rejected: Vec<(Candidate, Rejection)>,
}

impl Survey {
    /// Returns the phone, when exactly one disk is one.
    ///
    /// With none, the error [`Error::NoPhoneDisk`] names the disks that
    /// could not be looked at for lack of rights. With several,
    /// [`Error::AmbiguousPhoneDisks`] names them: nothing here guesses which
    /// one is meant.
    pub fn single(mut self) -> Result<PhoneDisk> {
        match self.phones.len() {
            1 => Ok(self.phones.remove(0)),
            0 => Err(Error::NoPhoneDisk {
                candidates: self.rejected.len(),
                denied: self
                    .rejected
                    .into_iter()
                    .filter(|(_, rejection)| matches!(rejection, Rejection::AccessDenied))
                    .map(|(candidate, _)| candidate.path)
                    .collect(),
            }),
            _ => Err(Error::AmbiguousPhoneDisks(
                self.phones
                    .into_iter()
                    .map(|phone| phone.candidate.path)
                    .collect(),
            )),
        }
    }
}

/// Looks at the disks of the machine and tells which of them are phones.
///
/// Every candidate is opened for reading only, and its first 34 sectors are
/// read. Two kinds of candidates are not opened at all: disks that are known
/// not to be connected through USB, and, when some disk has the vendor and
/// model names of a phone, the disks that have not.
///
/// A disk that the opener lists and that does not exist is left out of the
/// result.
pub fn find_phone_disks<O: DiskOpener>(opener: &O) -> Result<Survey> {
    let candidates = opener.candidates().map_err(Error::Enumeration)?;
    let identified = candidates.iter().any(Candidate::has_phone_identity);

    let mut survey = Survey {
        phones: Vec::new(),
        rejected: Vec::new(),
    };
    for candidate in candidates {
        let checked = if candidate.usb == Some(false) {
            Err(Rejection::NotUsb)
        } else if identified && !candidate.has_phone_identity() {
            Err(Rejection::OtherIdentity)
        } else {
            match check(opener, &candidate) {
                Ok(checked) => checked,
                // Windows has no list of its drives without a platform API,
                // so every possible name is tried.
                Err(missing) if missing.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => Err(unreadable(&candidate.path, error)),
            }
        };
        match checked {
            Ok((head, markers)) => survey.phones.push(PhoneDisk {
                candidate,
                head,
                markers,
            }),
            Err(rejection) => survey.rejected.push((candidate, rejection)),
        }
    }
    Ok(survey)
}

/// Checks one disk: the one that the user named, or one of
/// [`DiskOpener::candidates`].
///
/// The disk is opened for reading whatever is known about it.
pub fn check_disk<O: DiskOpener>(
    opener: &O,
    candidate: &Candidate,
) -> std::result::Result<PhoneDisk, Rejection> {
    let (head, markers) =
        check(opener, candidate).map_err(|error| unreadable(&candidate.path, error))??;
    Ok(PhoneDisk {
        candidate: candidate.clone(),
        head,
        markers,
    })
}

type Checked = std::result::Result<(Vec<u8>, Vec<&'static str>), Rejection>;

/// Reads the start of a disk and judges it. The outer error is that of opening the disk.
fn check<O: DiskOpener>(opener: &O, candidate: &Candidate) -> io::Result<Checked> {
    let mut disk = opener.open(candidate, Access::Read)?;
    let mut head = vec![0u8; HEAD_SECTORS as usize * SECTOR_SIZE];
    if let Err(error) = disk.read_sectors(0, &mut head) {
        return Ok(Err(Rejection::Unreadable(error)));
    }
    Ok(judge(&head).map(|markers| (head, markers)))
}

/// Decides whether the first 34 sectors of a disk are those of a phone.
fn judge(head: &[u8]) -> std::result::Result<Vec<&'static str>, Rejection> {
    // `Gpt::parse` searches for the signature. A disk has it at sector 1.
    if head.get(SECTOR_SIZE..SECTOR_SIZE + 8) != Some(b"EFI PART") {
        return Err(Rejection::NoPartitionTable);
    }
    let gpt = Gpt::parse(head[SECTOR_SIZE..].to_vec()).map_err(Rejection::BadPartitionTable)?;
    let markers = phone_markers(&gpt);
    if markers.len() < MIN_PHONE_MARKERS {
        return Err(Rejection::NotAPhone { markers });
    }
    Ok(markers)
}

fn unreadable(path: &Path, error: io::Error) -> Rejection {
    if error.kind() == io::ErrorKind::PermissionDenied {
        Rejection::AccessDenied
    } else {
        Rejection::Unreadable(Error::file(path, error))
    }
}

fn open_error(path: &Path, source: io::Error) -> Error {
    if source.kind() == io::ErrorKind::PermissionDenied {
        Error::AccessDenied {
            path: path.to_owned(),
            hint: access_hint(),
        }
    } else {
        Error::file(path, source)
    }
}

/// What the user can do on this operating system when a disk may not be opened.
pub fn access_hint() -> &'static str {
    if cfg!(windows) {
        "run the program as administrator"
    } else if cfg!(target_os = "linux") {
        "run the program as root, or install the udev rules of packaging/linux/60-wpinternals.rules and plug the phone in again"
    } else if cfg!(target_os = "macos") {
        "run the program with sudo, after unmounting the volumes of the phone (diskutil unmountDisk)"
    } else {
        "run the program with the rights to open raw disks"
    }
}

/// The operating systems whose disks [`SystemDisks`] can list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Windows: `\\.\PhysicalDrive0` to `\\.\PhysicalDrive63`.
    Windows,
    /// Linux: the entries of `/sys/block`.
    Linux,
    /// macOS: the raw disks `/dev/rdiskN`.
    MacOs,
    /// A system on which disks are not listed. A disk that the user names can
    /// still be checked and opened.
    Other,
}

impl Platform {
    /// The system that the program runs on.
    pub fn current() -> Self {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "linux") {
            Platform::Linux
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Other
        }
    }
}

/// The disks of this machine.
///
/// Nothing here uses a platform API: the disks are listed from names that
/// are fixed (Windows), from sysfs (Linux) or from `/dev` (macOS), and opened
/// as files.
///
/// | System  | Candidates                  | Known without opening                 |
/// |---------|-----------------------------|---------------------------------------|
/// | Windows | `\\.\PhysicalDrive0..63`    | nothing                               |
/// | Linux   | `/sys/block/*` with a device | USB, removable, vendor, model, mounts |
/// | macOS   | `/dev/rdisk0`, `/dev/rdisk1`, ... | nothing                         |
#[derive(Debug, Clone)]
pub struct SystemDisks {
    platform: Platform,
    sys_block: PathBuf,
    dev: PathBuf,
    mounts: PathBuf,
}

impl SystemDisks {
    /// The disks of the system that the program runs on.
    pub fn new() -> Self {
        Self::with_roots(
            Platform::current(),
            "/sys/block",
            "/dev",
            "/proc/self/mounts",
        )
    }

    /// The rules of `platform`, on other folders than the real ones: `sys_block`
    /// in place of `/sys/block`, `dev` in place of `/dev`, and `mounts` in
    /// place of the file `/proc/self/mounts`. Windows uses none of them.
    pub fn with_roots(
        platform: Platform,
        sys_block: impl Into<PathBuf>,
        dev: impl Into<PathBuf>,
        mounts: impl Into<PathBuf>,
    ) -> Self {
        SystemDisks {
            platform,
            sys_block: sys_block.into(),
            dev: dev.into(),
            mounts: mounts.into(),
        }
    }

    fn linux_candidates(&self) -> io::Result<Vec<Candidate>> {
        let usb_links = usb_disk_names(&self.dev.join("disk").join("by-id"));

        let mut candidates = Vec::new();
        for entry in fs::read_dir(&self.sys_block)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let dir = entry.path();
            // Only a real disk has a device behind it. Loop devices, RAM
            // disks and device mapper volumes have none.
            if !dir.join("device").exists() {
                continue;
            }
            let attribute = |file: &str| {
                fs::read_to_string(dir.join(file))
                    .ok()
                    .map(|text| text.trim().to_owned())
            };
            // An entry of /sys/block is a link into the device tree. The
            // path that it leads to names the bus.
            let through_usb = fs::canonicalize(&dir).is_ok_and(|path| has_usb_component(&path));
            candidates.push(Candidate {
                path: self.dev.join(&name),
                usb: Some(through_usb || usb_links.contains(&name)),
                removable: attribute("removable").map(|value| value == "1"),
                vendor: attribute("device/vendor"),
                model: attribute("device/model"),
            });
        }
        candidates.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(candidates)
    }

    fn macos_candidates(&self) -> io::Result<Vec<Candidate>> {
        let mut numbers = Vec::new();
        for entry in fs::read_dir(&self.dev)? {
            let name = entry?.file_name();
            // Whole disks only: `rdisk2`, not the slice `rdisk2s1`.
            let number = name
                .to_str()
                .and_then(|name| name.strip_prefix("rdisk"))
                .and_then(|digits| digits.parse::<u32>().ok());
            if let Some(number) = number {
                numbers.push(number);
            }
        }
        numbers.sort_unstable();
        Ok(numbers
            .into_iter()
            .map(|number| Candidate::new(self.dev.join(format!("rdisk{number}"))))
            .collect())
    }
}

impl Default for SystemDisks {
    fn default() -> Self {
        Self::new()
    }
}

impl DiskOpener for SystemDisks {
    type Disk = FileDisk;

    fn candidates(&self) -> io::Result<Vec<Candidate>> {
        match self.platform {
            Platform::Windows => Ok((0..64)
                .map(|number| Candidate::new(format!(r"\\.\PhysicalDrive{number}")))
                .collect()),
            Platform::Linux => self.linux_candidates(),
            Platform::MacOs => self.macos_candidates(),
            Platform::Other => Ok(Vec::new()),
        }
    }

    fn open(&self, candidate: &Candidate, access: Access) -> io::Result<FileDisk> {
        FileDisk::open_device(&candidate.path, access)
    }

    fn mounted_volumes(&self, candidate: &Candidate) -> io::Result<Vec<String>> {
        if self.platform != Platform::Linux {
            // Windows refuses writes below a volume that it has mounted, and
            // macOS refuses to open the disk for writing.
            return Ok(Vec::new());
        }
        let Some(disk) = candidate.path.to_str() else {
            return Ok(Vec::new());
        };
        let table = match fs::read_to_string(&self.mounts) {
            Ok(table) => table,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        Ok(mounts_of_disk(&table, disk))
    }
}

/// Returns whether a path of the Linux device tree leads through a USB bus:
/// a component such as `usb1`.
fn has_usb_component(path: &Path) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .and_then(|name| name.strip_prefix("usb"))
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
    })
}

/// The names of the block devices that a `usb-...` link in `/dev/disk/by-id`
/// points to.
fn usb_disk_names(by_id: &Path) -> HashSet<String> {
    let mut names = HashSet::new();
    let Ok(entries) = fs::read_dir(by_id) else {
        return names;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("usb-") {
            continue;
        }
        // The link is relative: `../../sdb`.
        let target = fs::read_link(entry.path()).ok();
        let name = target
            .as_deref()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str());
        if let Some(name) = name {
            names.insert(name.to_owned());
        }
    }
    names
}

/// The lines of a Linux mount table that are about `disk` or one of its
/// partitions, as `device on mount point`.
fn mounts_of_disk(table: &str, disk: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in table.lines() {
        let mut fields = line.split_ascii_whitespace();
        let (Some(device), Some(mount_point)) = (fields.next(), fields.next()) else {
            continue;
        };
        let device = unescape_mount_field(device);
        // `/dev/sdb1` and `/dev/mmcblk0p1` are partitions of `/dev/sdb` and
        // `/dev/mmcblk0`; `/dev/sdbc` is another disk.
        let is_of_disk = device.strip_prefix(disk).is_some_and(|rest| {
            let digits = rest.strip_prefix('p').unwrap_or(rest);
            rest.is_empty()
                || (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        });
        if is_of_disk {
            found.push(format!("{device} on {}", unescape_mount_field(mount_point)));
        }
    }
    found
}

/// Undoes the octal escapes of a mount table: `\040` is a space.
fn unescape_mount_field(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut text = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escape = bytes.get(index + 1..index + 4).filter(|digits| {
            bytes[index] == b'\\' && digits.iter().all(|digit| (b'0'..=b'7').contains(digit))
        });
        match escape {
            Some(digits) => {
                let value = digits
                    .iter()
                    .fold(0u32, |value, digit| value * 8 + u32::from(digit - b'0'));
                text.push(value as u8);
                index += 4;
            }
            None => {
                text.push(bytes[index]);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&text).into_owned()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::io::Cursor;

    use super::*;
    use crate::disk::StreamDisk;
    use crate::testing::{PC_PARTITIONS, PHONE_PARTITIONS, disk_image};

    /// What a fake disk does when it is opened.
    #[derive(Clone)]
    enum Fake {
        Disk(Vec<u8>),
        Denied,
        Broken,
        /// Can be opened, but every read fails.
        Dead,
    }

    /// Hands out images in memory, and notes every disk that is opened.
    #[derive(Default)]
    struct FakeOpener {
        disks: Vec<(Candidate, Fake)>,
        mounted: HashMap<PathBuf, Vec<String>>,
        opened: RefCell<Vec<(PathBuf, Access)>>,
    }

    impl FakeOpener {
        fn add(&mut self, candidate: Candidate, fake: Fake) -> &mut Self {
            self.disks.push((candidate, fake));
            self
        }

        fn opened(&self) -> Vec<(PathBuf, Access)> {
            self.opened.borrow().clone()
        }
    }

    impl DiskOpener for FakeOpener {
        type Disk = StreamDisk<Cursor<Vec<u8>>>;

        fn candidates(&self) -> io::Result<Vec<Candidate>> {
            Ok(self
                .disks
                .iter()
                .map(|(candidate, _)| candidate.clone())
                .collect())
        }

        fn open(&self, candidate: &Candidate, access: Access) -> io::Result<Self::Disk> {
            self.opened
                .borrow_mut()
                .push((candidate.path.clone(), access));
            let fake = self
                .disks
                .iter()
                .find(|(known, _)| known.path == candidate.path)
                .map(|(_, fake)| fake.clone());
            match fake {
                None => Err(io::ErrorKind::NotFound.into()),
                Some(Fake::Denied) => Err(io::ErrorKind::PermissionDenied.into()),
                Some(Fake::Broken) => Err(io::Error::other("the device is not ready")),
                Some(Fake::Dead) => Ok(StreamDisk::new(Cursor::new(Vec::new()))),
                Some(Fake::Disk(image)) => {
                    let disk = StreamDisk::new(Cursor::new(image));
                    Ok(match access {
                        Access::Read => disk.read_only(),
                        Access::ReadWrite => disk,
                    })
                }
            }
        }

        fn mounted_volumes(&self, candidate: &Candidate) -> io::Result<Vec<String>> {
            Ok(self
                .mounted
                .get(&candidate.path)
                .cloned()
                .unwrap_or_default())
        }
    }

    fn phone() -> Vec<u8> {
        disk_image(PHONE_PARTITIONS, 0x400)
    }

    fn pc() -> Vec<u8> {
        disk_image(PC_PARTITIONS, 0x400)
    }

    /// A disk with a partition table in its first sector only.
    fn mbr() -> Vec<u8> {
        let mut image = vec![0u8; 0x400 * SECTOR_SIZE];
        image[0x1BE..0x1CE].copy_from_slice(&[
            0x80, 0x20, 0x21, 0x00, 0x07, 0xFE, 0xFF, 0xFF, 0x00, 0x08, 0x00, 0x00, 0x00, 0x00,
            0x10, 0x00,
        ]);
        image[510..512].copy_from_slice(&[0x55, 0xAA]);
        image
    }

    fn named(path: &str) -> Candidate {
        Candidate::new(path)
    }

    #[test]
    fn finds_the_phone_among_other_disks() {
        let mut opener = FakeOpener::default();
        opener
            .add(named("disk0"), Fake::Disk(pc()))
            .add(named("disk1"), Fake::Disk(mbr()))
            .add(named("disk2"), Fake::Disk(phone()))
            .add(named("disk3"), Fake::Disk(vec![0u8; 0x400 * SECTOR_SIZE]))
            .add(named("disk4"), Fake::Broken)
            .add(named("disk5"), Fake::Dead)
            .add(named("disk6"), Fake::Disk(vec![0x11u8; 5 * SECTOR_SIZE]));

        let survey = find_phone_disks(&opener).unwrap();
        assert_eq!(survey.phones.len(), 1);
        assert_eq!(survey.phones[0].path(), Path::new("disk2"));
        assert_eq!(survey.phones[0].markers(), crate::PHONE_MARKERS);

        let reasons: Vec<(&str, &Rejection)> = survey
            .rejected
            .iter()
            .map(|(candidate, rejection)| (candidate.path.to_str().unwrap(), rejection))
            .collect();
        assert_eq!(reasons.len(), 6);
        assert!(matches!(
            reasons[0],
            ("disk0", Rejection::NotAPhone { markers }) if markers.is_empty()
        ));
        assert!(matches!(reasons[1], ("disk1", Rejection::NoPartitionTable)));
        assert!(matches!(reasons[2], ("disk3", Rejection::NoPartitionTable)));
        assert!(matches!(
            reasons[3],
            ("disk4", Rejection::Unreadable(Error::File { .. }))
        ));
        assert!(matches!(
            reasons[4],
            ("disk5", Rejection::Unreadable(Error::EndOfDisk { .. }))
        ));
        // Shorter than the 34 sectors.
        assert!(matches!(
            reasons[5],
            ("disk6", Rejection::Unreadable(Error::OutOfRange { .. }))
        ));

        // Every disk was opened once, and none for writing.
        let opened = opener.opened();
        assert_eq!(opened.len(), 7);
        assert!(opened.iter().all(|(_, access)| *access == Access::Read));

        let phone = survey.single().unwrap();
        let gpt = phone.gpt().unwrap();
        assert!(gpt.partition("MainOS").is_some());
        assert_eq!(phone.head().len(), 34 * SECTOR_SIZE);
    }

    #[test]
    fn a_table_needs_most_of_the_marker_partitions() {
        let with = |names: &[&'static str]| {
            let partitions: Vec<(&str, u64, u64)> = names
                .iter()
                .enumerate()
                .map(|(index, name)| (*name, 0x40 + index as u64 * 8, 0x47 + index as u64 * 8))
                .collect();
            let mut opener = FakeOpener::default();
            opener.add(named("disk"), Fake::Disk(disk_image(&partitions, 0x400)));
            check_disk(&opener, &named("disk"))
        };

        // Other case, as Bootloader Spec A phones spell some names.
        assert!(with(&["dpp", "sbl1", "tz", "uefi", "efiesp", "mainos", "data"]).is_ok());
        // Five of the seven are enough.
        let phone = with(&["DPP", "SBL1", "UEFI", "EFIESP", "MainOS", "MMOS"]).unwrap();
        assert_eq!(phone.markers(), ["DPP", "SBL1", "UEFI", "EFIESP", "MainOS"]);
        // Four are not: an emergency image has only the boot chain,
        assert!(matches!(
            with(&["SBL1", "SBL2", "SBL3", "UEFI", "RPM", "TZ", "WinSecApp", "PLAT"]),
            Err(Rejection::NotAPhone { markers }) if markers == ["SBL1", "TZ", "UEFI"]
        ));
        // and Windows IoT Core for a PC has only the volumes.
        assert!(matches!(
            with(&["EFIESP", "MMOS", "MainOS", "Data"]),
            Err(Rejection::NotAPhone { markers }) if markers.len() == 3
        ));
        // A name that only starts like a marker does not count.
        assert!(matches!(
            with(&["DPP2", "SBL10", "TZAPPS", "UEFI_BS_NV", "BACKUP_EFIESP", "MainOS", "Data"]),
            Err(Rejection::NotAPhone { markers }) if markers == ["MainOS", "Data"]
        ));
    }

    #[test]
    fn a_damaged_partition_table_is_not_a_phone() {
        // The header says that the table has more entries than 32 sectors hold.
        let mut image = phone();
        image[SECTOR_SIZE + 0x50..SECTOR_SIZE + 0x54].copy_from_slice(&0x1000u32.to_le_bytes());
        let mut opener = FakeOpener::default();
        opener.add(named("disk"), Fake::Disk(image));
        assert!(matches!(
            check_disk(&opener, &named("disk")),
            Err(Rejection::BadPartitionTable(
                wpi_gpt::Error::TableExceedsBuffer
            ))
        ));

        // The signature somewhere else than at sector 1 is not a partition table.
        let mut image = vec![0u8; 0x400 * SECTOR_SIZE];
        let table = phone();
        image[3 * SECTOR_SIZE..36 * SECTOR_SIZE]
            .copy_from_slice(&table[SECTOR_SIZE..34 * SECTOR_SIZE]);
        let mut opener = FakeOpener::default();
        opener.add(named("disk"), Fake::Disk(image));
        assert!(matches!(
            check_disk(&opener, &named("disk")),
            Err(Rejection::NoPartitionTable)
        ));
    }

    #[test]
    fn no_phone_is_an_error_that_names_the_denied_disks() {
        let mut opener = FakeOpener::default();
        opener
            .add(named("disk0"), Fake::Denied)
            .add(named("disk1"), Fake::Disk(pc()))
            .add(named("disk2"), Fake::Denied);

        let survey = find_phone_disks(&opener).unwrap();
        assert!(survey.phones.is_empty());
        let error = survey.single().unwrap_err();
        match &error {
            Error::NoPhoneDisk { candidates, denied } => {
                assert_eq!(*candidates, 3);
                assert_eq!(denied, &[PathBuf::from("disk0"), PathBuf::from("disk2")]);
            }
            other => panic!("unexpected error {other:?}"),
        }
        let message = error.to_string();
        assert!(message.contains("disk0, disk2"), "{message}");
        assert!(message.contains(access_hint()), "{message}");

        // Without any disk at all.
        let survey = find_phone_disks(&FakeOpener::default()).unwrap();
        let error = survey.single().unwrap_err();
        assert!(matches!(
            &error,
            Error::NoPhoneDisk { candidates: 0, denied } if denied.is_empty()
        ));
        assert!(!error.to_string().contains("denied"));
    }

    #[test]
    fn two_phones_are_not_guessed_between() {
        let mut opener = FakeOpener::default();
        opener
            .add(named("disk1"), Fake::Disk(phone()))
            .add(named("disk2"), Fake::Disk(pc()))
            .add(named("disk3"), Fake::Disk(phone()));

        let survey = find_phone_disks(&opener).unwrap();
        assert_eq!(survey.phones.len(), 2);
        match survey.single() {
            Err(Error::AmbiguousPhoneDisks(paths)) => {
                assert_eq!(paths, [PathBuf::from("disk1"), PathBuf::from("disk3")]);
            }
            other => panic!("unexpected result {other:?}"),
        }
        assert!(
            opener
                .opened()
                .iter()
                .all(|(_, access)| *access == Access::Read)
        );
    }

    #[test]
    fn disks_that_are_listed_but_missing_are_left_out() {
        struct Listing(FakeOpener);
        impl DiskOpener for Listing {
            type Disk = StreamDisk<Cursor<Vec<u8>>>;
            fn candidates(&self) -> io::Result<Vec<Candidate>> {
                Ok((0..8)
                    .map(|number| named(&format!("disk{number}")))
                    .collect())
            }
            fn open(&self, candidate: &Candidate, access: Access) -> io::Result<Self::Disk> {
                self.0.open(candidate, access)
            }
        }

        let mut opener = FakeOpener::default();
        opener
            .add(named("disk0"), Fake::Disk(pc()))
            .add(named("disk5"), Fake::Disk(phone()));
        let survey = find_phone_disks(&Listing(opener)).unwrap();
        assert_eq!(survey.phones.len(), 1);
        assert_eq!(survey.rejected.len(), 1);
        assert_eq!(survey.single().unwrap().path(), Path::new("disk5"));
    }

    #[test]
    fn what_the_system_knows_narrows_the_disks_that_are_read() {
        let internal = Candidate {
            usb: Some(false),
            removable: Some(false),
            vendor: Some("ATA".to_owned()),
            model: Some("Samsung SSD 860".to_owned()),
            ..named("/dev/sda")
        };
        let stick = Candidate {
            usb: Some(true),
            removable: Some(true),
            vendor: Some("SanDisk".to_owned()),
            model: Some("Ultra".to_owned()),
            ..named("/dev/sdb")
        };
        let lumia = Candidate {
            usb: Some(true),
            removable: Some(true),
            vendor: Some("Qualcomm".to_owned()),
            model: Some("MMC Storage".to_owned()),
            ..named("/dev/sdc")
        };
        assert!(lumia.has_phone_identity());
        assert!(!stick.has_phone_identity());
        assert!(!named("/dev/sdx").has_phone_identity());
        let microsoft = Candidate {
            vendor: Some("MSFT    ".to_owned()),
            model: Some("PHONE MMC STOR  ".to_owned()),
            ..named("/dev/sdd")
        };
        assert!(microsoft.has_phone_identity());
        let half = Candidate {
            vendor: Some("Qualcomm".to_owned()),
            model: Some("Something".to_owned()),
            ..named("/dev/sde")
        };
        assert!(!half.has_phone_identity());

        // With a disk that names itself a phone, only that one is read.
        let mut opener = FakeOpener::default();
        opener
            .add(internal.clone(), Fake::Disk(phone()))
            .add(stick.clone(), Fake::Disk(phone()))
            .add(lumia.clone(), Fake::Disk(phone()));
        let survey = find_phone_disks(&opener).unwrap();
        assert_eq!(opener.opened(), [(PathBuf::from("/dev/sdc"), Access::Read)]);
        assert!(matches!(survey.rejected[0].1, Rejection::NotUsb));
        assert!(matches!(survey.rejected[1].1, Rejection::OtherIdentity));
        assert_eq!(survey.single().unwrap().candidate(), &lumia);

        // The names alone are not enough: the partition table decides.
        let mut opener = FakeOpener::default();
        opener.add(lumia.clone(), Fake::Disk(pc()));
        let survey = find_phone_disks(&opener).unwrap();
        assert!(survey.phones.is_empty());
        assert!(matches!(survey.rejected[0].1, Rejection::NotAPhone { .. }));

        // Without such a disk, every USB disk is read, and no other.
        let mut opener = FakeOpener::default();
        opener
            .add(internal.clone(), Fake::Disk(phone()))
            .add(stick.clone(), Fake::Disk(phone()));
        let survey = find_phone_disks(&opener).unwrap();
        assert_eq!(opener.opened(), [(PathBuf::from("/dev/sdb"), Access::Read)]);
        assert_eq!(survey.single().unwrap().candidate(), &stick);

        // A disk that the user names is checked whatever the system says.
        assert!(check_disk(&opener, &internal).is_ok());
    }

    #[test]
    fn a_write_handle_is_given_for_a_checked_disk_only() {
        let mut opener = FakeOpener::default();
        opener
            .add(named("disk0"), Fake::Disk(pc()))
            .add(named("disk1"), Fake::Disk(phone()));

        assert!(matches!(
            check_disk(&opener, &named("disk0")),
            Err(Rejection::NotAPhone { .. })
        ));
        assert!(matches!(
            check_disk(&opener, &named("nowhere")),
            Err(Rejection::Unreadable(Error::File { .. }))
        ));

        let phone = check_disk(&opener, &named("disk1")).unwrap();
        let mut storage = phone.open(&opener, Access::ReadWrite).unwrap();
        assert_eq!(storage.read_gpt().unwrap().partitions.len(), 9);
        storage.write_sectors(0x100, &[0x77; SECTOR_SIZE]).unwrap();
        assert_eq!(
            opener.opened().last(),
            Some(&(PathBuf::from("disk1"), Access::ReadWrite))
        );

        // Opened for reading, it cannot be written.
        let mut storage = phone.open(&opener, Access::Read).unwrap();
        assert!(matches!(
            storage.write_sectors(0x100, &[0x77; SECTOR_SIZE]),
            Err(Error::ReadOnly)
        ));
    }

    #[test]
    fn a_disk_that_changed_since_the_check_is_refused() {
        let mut opener = FakeOpener::default();
        opener.add(named("disk1"), Fake::Disk(phone()));
        let phone = find_phone_disks(&opener).unwrap().single().unwrap();

        // The name now belongs to another disk.
        opener.disks[0].1 = Fake::Disk(pc());
        assert!(matches!(
            phone.open(&opener, Access::ReadWrite),
            Err(Error::DiskChanged(path)) if path == Path::new("disk1")
        ));

        // One byte of the partition table differs.
        let mut image = super::tests::phone();
        image[2 * SECTOR_SIZE + 0x20] ^= 1;
        opener.disks[0].1 = Fake::Disk(image);
        assert!(matches!(
            phone.open(&opener, Access::Read),
            Err(Error::DiskChanged(_))
        ));

        opener.disks[0].1 = Fake::Denied;
        match phone.open(&opener, Access::ReadWrite) {
            Err(Error::AccessDenied { path, hint }) => {
                assert_eq!(path, Path::new("disk1"));
                assert_eq!(hint, access_hint());
            }
            other => panic!("unexpected result {:?}", other.map(|_| ())),
        }

        opener.disks.clear();
        assert!(matches!(
            phone.open(&opener, Access::Read),
            Err(Error::File { .. })
        ));
    }

    #[test]
    fn a_disk_with_mounted_volumes_is_not_opened_for_writing() {
        let mut opener = FakeOpener::default();
        opener.add(named("/dev/sdc"), Fake::Disk(phone()));
        opener.mounted.insert(
            PathBuf::from("/dev/sdc"),
            vec!["/dev/sdc27 on /media/MainOS".to_owned()],
        );
        let phone = find_phone_disks(&opener).unwrap().single().unwrap();
        let opened_before = opener.opened().len();

        match phone.open(&opener, Access::ReadWrite) {
            Err(Error::VolumesMounted { path, mounts }) => {
                assert_eq!(path, Path::new("/dev/sdc"));
                assert_eq!(mounts, ["/dev/sdc27 on /media/MainOS"]);
            }
            other => panic!("unexpected result {:?}", other.map(|_| ())),
        }
        // It was not even opened.
        assert_eq!(opener.opened().len(), opened_before);
        // Reading is harmless.
        assert!(phone.open(&opener, Access::Read).is_ok());
    }

    #[test]
    fn windows_tries_every_drive_number() {
        let disks = SystemDisks::with_roots(Platform::Windows, "unused", "unused", "unused");
        let candidates = disks.candidates().unwrap();
        assert_eq!(candidates.len(), 64);
        assert_eq!(candidates[0], named(r"\\.\PhysicalDrive0"));
        assert_eq!(candidates[63], named(r"\\.\PhysicalDrive63"));
        assert!(disks.mounted_volumes(&candidates[0]).unwrap().is_empty());

        let none = SystemDisks::with_roots(Platform::Other, "unused", "unused", "unused");
        assert!(none.candidates().unwrap().is_empty());
    }

    #[test]
    fn macos_lists_whole_raw_disks() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "rdisk0", "rdisk0s1", "rdisk2", "rdisk10", "disk0", "disk2", "rdiskX", "rdisk", "null",
        ] {
            fs::write(dir.path().join(name), b"").unwrap();
        }
        let disks = SystemDisks::with_roots(Platform::MacOs, "unused", dir.path(), "unused");
        let paths: Vec<PathBuf> = disks
            .candidates()
            .unwrap()
            .into_iter()
            .map(|candidate| candidate.path)
            .collect();
        assert_eq!(
            paths,
            ["rdisk0", "rdisk2", "rdisk10"].map(|name| dir.path().join(name))
        );

        let missing = SystemDisks::with_roots(
            Platform::MacOs,
            "unused",
            dir.path().join("missing"),
            "unused",
        );
        assert!(matches!(
            find_phone_disks(&missing),
            Err(Error::Enumeration(_))
        ));
    }

    /// A disk of a fake `/sys/block`: its name, its vendor and model when it
    /// has them, and the content of `removable`.
    type FakeDisk<'a> = (&'a str, Option<(&'a str, &'a str)>, &'a str);

    /// A fake `/sys/block`, without the links of the real one.
    fn fake_sysfs(root: &Path, disks: &[FakeDisk]) {
        for (name, identity, removable) in disks {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("removable"), format!("{removable}\n")).unwrap();
            if let Some((vendor, model)) = identity {
                fs::create_dir_all(dir.join("device")).unwrap();
                fs::write(dir.join("device").join("vendor"), format!("{vendor}\n")).unwrap();
                fs::write(dir.join("device").join("model"), format!("{model}\n")).unwrap();
            }
        }
    }

    #[test]
    fn linux_reads_what_sysfs_says() {
        let dir = tempfile::tempdir().unwrap();
        // The path of the second tree leads through a USB bus, as the target
        // of a link in the real /sys/block does.
        let internal = dir.path().join("pci0000").join("ata1").join("block");
        let external = dir
            .path()
            .join("pci0000")
            .join("usb3")
            .join("3-1")
            .join("block");
        fake_sysfs(
            &internal,
            &[
                ("sda", Some(("ATA     ", "Samsung SSD 860 ")), "0"),
                ("loop0", None, "0"),
                ("dm-0", None, "0"),
            ],
        );
        fake_sysfs(
            &external,
            &[("sdc", Some(("Qualcomm", "MMC Storage     ")), "1")],
        );
        let dev = dir.path().join("dev");

        let disks = SystemDisks::with_roots(Platform::Linux, &internal, &dev, "unused");
        assert_eq!(
            disks.candidates().unwrap(),
            [Candidate {
                path: dev.join("sda"),
                usb: Some(false),
                removable: Some(false),
                vendor: Some("ATA".to_owned()),
                model: Some("Samsung SSD 860".to_owned()),
            }]
        );

        let disks = SystemDisks::with_roots(Platform::Linux, &external, &dev, "unused");
        let candidates = disks.candidates().unwrap();
        assert_eq!(
            candidates,
            [Candidate {
                path: dev.join("sdc"),
                usb: Some(true),
                removable: Some(true),
                vendor: Some("Qualcomm".to_owned()),
                model: Some("MMC Storage".to_owned()),
            }]
        );
        assert!(candidates[0].has_phone_identity());

        let missing = SystemDisks::with_roots(Platform::Linux, dir.path().join("no"), &dev, "x");
        assert!(missing.candidates().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn linux_follows_the_links_of_sysfs_and_of_by_id() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let devices = dir.path().join("devices");
        fake_sysfs(
            &devices.join("pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.0/host6/block"),
            &[("sdb", Some(("MSFT", "PHONE MMC STOR")), "1")],
        );
        fake_sysfs(
            &devices.join("pci0000:00/0000:00:17.0/ata1/host0/block"),
            &[("sda", Some(("ATA", "Disk")), "0")],
        );
        // A bridge whose device path does not name a USB bus.
        fake_sysfs(
            &devices.join("platform/bridge/host9/block"),
            &[("sdd", Some(("Generic", "Reader")), "1")],
        );
        let sys_block = dir.path().join("block");
        fs::create_dir_all(&sys_block).unwrap();
        symlink(
            devices.join("pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.0/host6/block/sdb"),
            sys_block.join("sdb"),
        )
        .unwrap();
        symlink(
            devices.join("pci0000:00/0000:00:17.0/ata1/host0/block/sda"),
            sys_block.join("sda"),
        )
        .unwrap();
        symlink(
            devices.join("platform/bridge/host9/block/sdd"),
            sys_block.join("sdd"),
        )
        .unwrap();

        let dev = dir.path().join("dev");
        let by_id = dev.join("disk").join("by-id");
        fs::create_dir_all(&by_id).unwrap();
        symlink("../../sdd", by_id.join("usb-Generic_Reader_0123-0:0")).unwrap();
        symlink(
            "../../sdd1",
            by_id.join("usb-Generic_Reader_0123-0:0-part1"),
        )
        .unwrap();
        symlink("../../sda", by_id.join("ata-Disk_4567")).unwrap();

        let disks = SystemDisks::with_roots(Platform::Linux, &sys_block, &dev, "unused");
        let found: Vec<(String, Option<bool>)> = disks
            .candidates()
            .unwrap()
            .into_iter()
            .map(|candidate| {
                (
                    candidate
                        .path
                        .file_name()
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .to_owned(),
                    candidate.usb,
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("sda".to_owned(), Some(false)),
                ("sdb".to_owned(), Some(true)),
                ("sdd".to_owned(), Some(true)),
            ]
        );
    }

    #[test]
    fn usb_buses_are_seen_in_device_paths() {
        for path in [
            "/sys/devices/pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.0/host6/target6:0:0/6:0:0:0/block/sdb",
            "/sys/devices/platform/soc/usb12/12-1/block/sda",
        ] {
            assert!(has_usb_component(Path::new(path)), "{path}");
        }
        for path in [
            "/sys/devices/pci0000:00/0000:00:17.0/ata1/host0/target0:0:0/0:0:0:0/block/sda",
            "/sys/devices/virtual/block/loop0",
            "/sys/devices/platform/usb/block/sda",
            "/sys/devices/platform/usbhost/block/sda",
            "/home/usb1user/block/sda1x",
        ] {
            assert!(!has_usb_component(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn mounted_partitions_of_a_disk_are_found() {
        let table = "\
sysfs /sys sysfs rw,nosuid 0 0
/dev/sda2 / ext4 rw,relatime 0 0
/dev/sdb27 /media/user/MainOS ntfs3 ro,relatime 0 0
/dev/sdb25 /media/user/EFI\\040ESP vfat rw 0 0
/dev/sdbc1 /mnt/other ext4 rw 0 0
/dev/sdb /mnt/whole iso9660 ro 0 0
/dev/mmcblk0p1 /boot vfat rw 0 0
/dev/mmcblk0 /mnt/card vfat rw 0 0
garbage
";
        assert_eq!(
            mounts_of_disk(table, "/dev/sdb"),
            [
                "/dev/sdb27 on /media/user/MainOS",
                "/dev/sdb25 on /media/user/EFI ESP",
                "/dev/sdb on /mnt/whole",
            ]
        );
        assert_eq!(mounts_of_disk(table, "/dev/sda"), ["/dev/sda2 on /"]);
        assert_eq!(
            mounts_of_disk(table, "/dev/mmcblk0"),
            ["/dev/mmcblk0p1 on /boot", "/dev/mmcblk0 on /mnt/card"]
        );
        assert!(mounts_of_disk(table, "/dev/sdc").is_empty());
        assert!(mounts_of_disk("", "/dev/sdb").is_empty());

        assert_eq!(unescape_mount_field("a\\040b\\011c"), "a b\tc");
        assert_eq!(unescape_mount_field("a\\04"), "a\\04");
        assert_eq!(unescape_mount_field("a\\089"), "a\\089");
        assert_eq!(unescape_mount_field("plain"), "plain");
    }

    #[test]
    fn linux_reads_the_mount_table() {
        let dir = tempfile::tempdir().unwrap();
        let mounts = dir.path().join("mounts");
        fs::write(&mounts, "/dev/sdc27 /media/MainOS ntfs3 ro 0 0\n").unwrap();

        let disks = SystemDisks::with_roots(Platform::Linux, "unused", "/dev", &mounts);
        assert_eq!(
            disks.mounted_volumes(&named("/dev/sdc")).unwrap(),
            ["/dev/sdc27 on /media/MainOS"]
        );
        assert!(
            disks
                .mounted_volumes(&named("/dev/sdd"))
                .unwrap()
                .is_empty()
        );

        // A system without a mount table has nothing mounted that is known of.
        let disks = SystemDisks::with_roots(
            Platform::Linux,
            "unused",
            "/dev",
            dir.path().join("missing"),
        );
        assert!(
            disks
                .mounted_volumes(&named("/dev/sdc"))
                .unwrap()
                .is_empty()
        );
        // Other systems are not asked.
        let disks = SystemDisks::with_roots(Platform::MacOs, "unused", "/dev", &mounts);
        assert!(
            disks
                .mounted_volumes(&named("/dev/sdc"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn the_system_opener_opens_what_a_candidate_names() {
        // An image file stands in for the device. No disk of this machine is
        // opened in a test.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("phone.img");
        fs::write(&path, phone()).unwrap();
        fs::write(dir.path().join("pc.img"), pc()).unwrap();

        let disks = SystemDisks::with_roots(Platform::Other, "unused", "unused", "unused");
        let found = check_disk(&disks, &Candidate::new(&path)).unwrap();
        let mut storage = found.open(&disks, Access::Read).unwrap();
        assert!(storage.partition("EFIESP").is_ok());

        assert!(matches!(
            check_disk(&disks, &Candidate::new(dir.path().join("pc.img"))),
            Err(Rejection::NotAPhone { .. })
        ));
        assert!(matches!(
            check_disk(&disks, &Candidate::new(dir.path().join("missing.img"))),
            Err(Rejection::Unreadable(Error::File { .. }))
        ));
    }
}
