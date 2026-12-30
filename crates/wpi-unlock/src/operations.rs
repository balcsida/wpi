//! The commands of the original that are built on the custom flash
//! (`CommandLine.cs` and `LumiaV2UnlockBootViewModel`): flash a partition,
//! flash raw sectors, restore the partition table, clear the NV variables,
//! enable test signing, and find a flashing profile.
//!
//! Each takes the phone as the session found it and gives back what is
//! connected at the end. The original logs and swallows every failure of
//! these commands; here they come back as errors.

use std::io::Read;
use std::path::{Path, PathBuf};

use wpi_bytes::Guid;
use wpi_core::{Bus, Mode, Phone, Session};
use wpi_customflash::payload::FlashPart;
use wpi_ffu::Ffu;
use wpi_ffu::partition_image::PartitionImageReader;
use wpi_gpt::{Gpt, Partition};

use crate::error::{Error, Result};
use crate::flash::{CustomFlash, Flasher, Kept};
use crate::host::Activity;
use crate::store::PhoneIdentity;
use crate::tracker::Tracker;

/// The size of the chunk with the partition table that these commands read
/// and write back.
const GPT_CHUNK_SIZE: u32 = 0x20000;
/// How many zero bytes `ClearNV` writes over the NV variables.
const CLEARED_NV_SIZE: usize = 0x40000;
/// The NV partition of the original in which secure boot is off, packed
/// (`WPinternals.Assets.SB`).
const SECURE_BOOT_POLICY: &[u8] = include_bytes!("../assets/SB");

/// How the search for a flashing profile ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindProfileOutcome {
    /// A profile for this phone and image was stored already; nothing was
    /// searched.
    AlreadyPresent,
    /// The search found a profile and stored it.
    Found,
}

/// The same for phones with Bootloader Spec A (`WPinternals.Assets.SBA`).
const SECURE_BOOT_POLICY_SPEC_A: &[u8] = include_bytes!("../assets/SBA");

/// The NV partition in which secure boot is off, as it is written by
/// [`Flasher::enable_test_signing`] and by the unlock of a phone with
/// Bootloader Spec B.
pub fn secure_boot_policy() -> Result<Vec<u8>> {
    unpack(SECURE_BOOT_POLICY, "assets/SB")
}

/// The NV partition in which secure boot is off that the unlock writes on a
/// phone with Bootloader Spec A.
pub fn secure_boot_policy_spec_a() -> Result<Vec<u8>> {
    unpack(SECURE_BOOT_POLICY_SPEC_A, "assets/SBA")
}

fn unpack(packed: &[u8], name: &str) -> Result<Vec<u8>> {
    let mut reader = PartitionImageReader::new(packed)?;
    let mut data = Vec::new();
    reader.read_to_end(&mut data).map_err(|source| Error::Io {
        path: PathBuf::from(name),
        source,
    })?;
    Ok(data)
}

/// A new GUID for a partition, random.
pub(crate) fn fresh_guid() -> Guid {
    random_guid()
}

/// Prepares the partition table for writing the NV variables, as
/// `EnableTestSigning` and `ClearNV` do: when there is no `BACKUP_BS_NV`
/// yet, `UEFI_BS_NV` becomes `BACKUP_BS_NV` with new GUIDs, and a new
/// `UEFI_BS_NV` of the same size with the old GUIDs follows it. Returns
/// whether the table changed; it is rebuilt then.
pub fn nv_backup_layout(gpt: &mut Gpt, new_guid: &mut dyn FnMut() -> Guid) -> Result<bool> {
    if gpt.partition("BACKUP_BS_NV").is_some() {
        return Ok(false);
    }
    let original = gpt
        .partition_mut("UEFI_BS_NV")
        .ok_or_else(|| Error::PartitionNotFound("UEFI_BS_NV".to_owned()))?;
    let type_guid = original.partition_type_guid;
    let partition_guid = original.partition_guid;
    "BACKUP_BS_NV".clone_into(&mut original.name);
    original.partition_guid = new_guid();
    original.partition_type_guid = new_guid();
    let first = original.last_sector().wrapping_add(1);
    let last = first
        .wrapping_add(original.last_sector())
        .wrapping_sub(original.first_sector());
    let mut moved = Partition::with_sectors("UEFI_BS_NV", first, last);
    moved.attributes = original.attributes;
    moved.partition_guid = partition_guid;
    moved.partition_type_guid = type_guid;
    gpt.partitions.push(moved);
    gpt.rebuild()?;
    Ok(true)
}

/// Whether an EFIESP image is one of an unlocked phone: the first half is
/// a partition of its own that the second half follows, which starts with
/// the boot sector of a FAT volume (the original asks for both).
pub(crate) fn is_unlocked_efiesp(image: &[u8]) -> bool {
    let half_sectors = image.len() / 0x200 / 2;
    let sectors_field = image
        .get(0x20..0x24)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_le_bytes);
    let oem = image.get(image.len() / 2 + 3..image.len() / 2 + 11);
    sectors_field == u32::try_from(half_sectors).ok() && oem == Some(b"MSDOS5.0".as_slice())
}

fn read_file(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn random_guid() -> Guid {
    let mut bytes = [0u8; 16];
    // Without randomness from the system the GUIDs are only unique among
    // themselves, which is all the table needs.
    if getrandom::fill(&mut bytes).is_err() {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let count = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        bytes[..8].copy_from_slice(&count.to_le_bytes());
    }
    Guid::from_random_bytes(bytes)
}

/// A GUID from the source of the flasher, or a random one.
pub(crate) fn next_guid(source: &mut Option<GuidSource>) -> Guid {
    match source {
        Some(source) => source(),
        None => random_guid(),
    }
}

/// Where a [`Flasher`] gets the GUIDs of new partitions.
pub(crate) type GuidSource = Box<dyn FnMut() -> Guid>;

impl Flasher<'_> {
    /// Makes the new GUIDs of partitions; random by default.
    pub fn with_guid_source(mut self, source: Box<dyn FnMut() -> Guid + 'static>) -> Self {
        self.guids = Some(source);
        self
    }

    fn new_guid(&mut self) -> Guid {
        next_guid(&mut self.guids)
    }

    fn start<'s, B: Bus>(&mut self, t: &mut Tracker<'s, B>) -> Result<()> {
        self.switch_to(t, Mode::Flash)
    }

    /// `flashpartition` and `flashpartitionimmediately`
    /// (`LumiaV2FlashPartition`): writes the image `image` over the
    /// partition `name`. The image must have exactly the size of the
    /// partition. For `EFIESP` the `IS_UNLOCKED` marker of the partition
    /// table is set or removed to fit the image. The NV variables are kept
    /// as they are when `UEFI_BS_NV` is written.
    pub fn flash_partition<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        ffu: Option<&Path>,
        name: &str,
        image: &Path,
        do_reset_first: bool,
    ) -> Result<Option<Phone<B::Link>>> {
        self.log(&format!("Partition name: {name}"));
        let mut t = Tracker::new(session, Some(phone));
        self.start(&mut t)?;
        t.flash()?.read_phone_info(true)?;
        let mut gpt = Gpt::parse(self.gpt_chunk(&mut t, GPT_CHUNK_SIZE)?)?;
        let target = gpt
            .partition(name)
            .cloned()
            .ok_or_else(|| Error::PartitionNotFound(name.to_owned()))?;
        self.log(&format!(
            "Target-partition found at sector: 0x{:08X} - 0x{:08X}",
            target.first_sector(),
            target.last_sector()
        ));

        let data = read_file(image)?;
        let mut changed = false;
        if name.eq_ignore_ascii_case("EFIESP") {
            let flag = gpt
                .partitions
                .iter()
                .position(|partition| partition.name.eq_ignore_ascii_case("IS_UNLOCKED"));
            match (is_unlocked_efiesp(&data), flag) {
                (true, None) => {
                    let mut marker = Partition::with_sectors("IS_UNLOCKED", 0x40, 0x40);
                    marker.attributes = 0;
                    marker.partition_guid = self.new_guid();
                    marker.partition_type_guid = self.new_guid();
                    gpt.partitions.push(marker);
                    changed = true;
                }
                (false, Some(index)) => {
                    gpt.partitions.remove(index);
                    changed = true;
                }
                _ => {}
            }
            if changed {
                gpt.rebuild()?;
            }
        }
        let expected = target.size_in_sectors().wrapping_mul(0x200);
        if data.len() as u64 != expected {
            return Err(Error::WrongSize {
                size: data.len() as u64,
                expected,
            });
        }
        let mut parts = Vec::new();
        if changed {
            parts.push(FlashPart::new(0, gpt.buffer()));
        }
        // The flash application takes 32-bit sectors.
        parts.push(FlashPart::new(target.first_sector() as u32, &data));
        let job = CustomFlash {
            ffu: ffu.map(Path::to_path_buf),
            parts: Some(&parts),
            do_reset_first,
            clear_flashing_status_at_end: !name.eq_ignore_ascii_case("UEFI_BS_NV"),
            ..CustomFlash::default()
        };
        self.dispatch(&mut t, &job)?;
        Ok(t.into_phone())
    }

    /// `flashraw` (`LumiaV2FlashRaw`): writes the file `data` from sector
    /// `start_sector` on. The original takes the sector as 64 bits and
    /// casts it to 32; so does this.
    pub fn flash_raw<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        ffu: Option<&Path>,
        start_sector: u64,
        data: &Path,
        do_reset_first: bool,
    ) -> Result<Option<Phone<B::Link>>> {
        self.log(&format!("Start sector: 0x{start_sector:016X}"));
        let mut t = Tracker::new(session, Some(phone));
        self.start(&mut t)?;
        t.flash()?.read_phone_info(true)?;
        let data = read_file(data)?;
        let parts = [FlashPart::new(start_sector as u32, &data)];
        let job = CustomFlash {
            ffu: ffu.map(Path::to_path_buf),
            parts: Some(&parts),
            do_reset_first,
            ..CustomFlash::default()
        };
        self.dispatch(&mut t, &job)?;
        Ok(t.into_phone())
    }

    /// `restoregpt`: merges the partitions of a `Partitions.xml` into the
    /// partition table of the phone and writes it. Like the original this
    /// does not switch the phone to flash mode first: it has to be in flash
    /// mode or the boot manager.
    pub fn restore_gpt<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        xml: &str,
    ) -> Result<Option<Phone<B::Link>>> {
        let mut t = Tracker::new(session, Some(phone));
        let mut gpt = Gpt::parse(self.gpt_chunk(&mut t, GPT_CHUNK_SIZE)?)?;
        let partitions = wpi_gpt::partitions_from_xml(xml)?;
        let guids = &mut self.guids;
        gpt.merge_partitions(partitions, false, None, &mut || next_guid(guids))?;
        let chunk = gpt.into_buffer();
        let parts = [FlashPart::new(0, &chunk)];
        // The original passes no FFU path and leaves the rest as it is.
        let job = CustomFlash {
            parts: Some(&parts),
            ..CustomFlash::default()
        };
        self.dispatch(&mut t, &job)?;
        Ok(t.into_phone())
    }

    /// `clearnv` (`LumiaV2ClearNV`): moves the NV variables aside (see
    /// [`nv_backup_layout`]) and writes zeros over `UEFI_BS_NV`, keeping
    /// the flashing status.
    pub fn clear_nv<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        ffu: Option<&Path>,
        do_reset_first: bool,
    ) -> Result<Option<Phone<B::Link>>> {
        let zeros = vec![0u8; CLEARED_NV_SIZE];
        let phone = self.write_nv(session, phone, ffu, do_reset_first, &zeros)?;
        self.log("NV successfully cleared!");
        Ok(phone)
    }

    /// `enabletestsigning` and `enabletestsigningnorestart`
    /// (`LumiaV2EnableTestSigning`): moves the NV variables aside (see
    /// [`nv_backup_layout`]) and writes an NV partition in which secure
    /// boot is off ([`secure_boot_policy`]), keeping the flashing status.
    pub fn enable_test_signing<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        ffu: Option<&Path>,
        do_reset_first: bool,
    ) -> Result<Option<Phone<B::Link>>> {
        let policy = secure_boot_policy()?;
        self.write_nv(session, phone, ffu, do_reset_first, &policy)
    }

    fn write_nv<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        ffu: Option<&Path>,
        do_reset_first: bool,
        nv: &[u8],
    ) -> Result<Option<Phone<B::Link>>> {
        let mut t = Tracker::new(session, Some(phone));
        self.start(&mut t)?;
        let mut gpt = Gpt::parse(self.gpt_chunk(&mut t, GPT_CHUNK_SIZE)?)?;
        let guids = &mut self.guids;
        let changed = nv_backup_layout(&mut gpt, &mut || next_guid(guids))?;
        let target = gpt
            .partition("UEFI_BS_NV")
            .map(Partition::first_sector)
            .ok_or_else(|| Error::PartitionNotFound("UEFI_BS_NV".to_owned()))?;
        let mut parts = Vec::new();
        if changed {
            parts.push(FlashPart::new(0, gpt.buffer()));
        }
        parts.push(FlashPart::new(target as u32, nv));
        let job = CustomFlash {
            ffu: ffu.map(Path::to_path_buf),
            parts: Some(&parts),
            do_reset_first,
            clear_flashing_status_at_end: false,
            ..CustomFlash::default()
        };
        self.dispatch(&mut t, &job)?;
        Ok(t.into_phone())
    }

    /// `findflashingprofile`, `findflashingprofileexperimental` and
    /// `findflashingprofilenorestart` (`LumiaV2FindFlashingProfile`):
    /// searches settings with which the older method works on this phone,
    /// writing nothing where the phone allows that, and stores them.
    ///
    /// With `do_reset_first` a stored profile ends the command at once.
    /// Like the original, the host hears only the mode switches of the
    /// custom flash (and, unlike it, requests for a manual restart).
    pub fn find_flashing_profile<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        ffu: Option<&Path>,
        do_reset_first: bool,
        experimental: bool,
    ) -> Result<(FindProfileOutcome, Kept<B::Link>)> {
        self.log("Find Flashing Profile");
        let mut t = Tracker::new(session, Some(phone));
        self.start(&mut t)?;
        let info = if do_reset_first {
            let info = t.flash()?.read_phone_info(true)?;
            let ffu_firmware = match ffu {
                Some(path) => Ffu::open(path)?.firmware_version().ok().flatten(),
                None => None,
            };
            let identity = PhoneIdentity {
                platform_id: info.platform_id.clone(),
                phone_firmware: info.firmware.clone(),
                ..PhoneIdentity::default()
            };
            if self
                .store()
                .own_profile(&identity, ffu_firmware.as_deref())
                .is_some()
            {
                self.log("Flashing Profile already present for this phone");
                return Ok((FindProfileOutcome::AlreadyPresent, t.into_phone()));
            }
            info
        } else {
            t.flash()?.read_phone_info(false)?
        };
        self.status(
            Activity::Scanning,
            Some("Scanning for flashing-profile"),
            Some("Your phone may appear to be in a reboot-loop. This is expected behavior. Don't interfere this process."),
        );
        let job = CustomFlash {
            ffu: ffu.map(Path::to_path_buf),
            skip_write: !info.is_bootloader_secure,
            do_reset_first,
            experimental,
            ..CustomFlash::default()
        };
        let quiet = std::mem::replace(&mut self.only_mode_switches, true);
        let result = self.dispatch(&mut t, &job);
        self.only_mode_switches = quiet;
        result?;
        self.log("Flashing profile found!");
        Ok((FindProfileOutcome::Found, t.into_phone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_secure_boot_policy_unpacks() {
        let policy = secure_boot_policy().unwrap();
        assert!(policy.len() > SECURE_BOOT_POLICY.len());
        assert_eq!(policy.len() % 0x200, 0);
    }

    #[test]
    fn the_secure_boot_policy_of_spec_a_unpacks() {
        let policy = secure_boot_policy_spec_a().unwrap();
        assert!(policy.len() > SECURE_BOOT_POLICY_SPEC_A.len());
        assert_eq!(policy.len() % 0x200, 0);
        assert_ne!(policy, secure_boot_policy().unwrap());
    }

    #[test]
    fn unlocked_efiesp_is_recognised() {
        let mut image = vec![0u8; 0x4000];
        image[0x20..0x24].copy_from_slice(&0x10u32.to_le_bytes());
        assert!(!is_unlocked_efiesp(&image));
        image[0x2003..0x200B].copy_from_slice(b"MSDOS5.0");
        assert!(is_unlocked_efiesp(&image));
        image[0x20] = 0x11;
        assert!(!is_unlocked_efiesp(&image));
        assert!(!is_unlocked_efiesp(&[0u8; 0x10]));
    }
}
