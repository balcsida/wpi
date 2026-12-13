//! What the partition table and the boot sectors of a phone look like.

use wpi_gpt::Gpt;

use crate::disk::SECTOR_SIZE;

/// Partitions that the storage of every Windows Phone has: the provisioning
/// data, three stages of the Qualcomm boot chain, and the three volumes of
/// the operating system.
pub const PHONE_MARKERS: [&str; 7] = ["DPP", "SBL1", "TZ", "UEFI", "EFIESP", "MainOS", "Data"];

/// How many of [`PHONE_MARKERS`] a partition table needs to be taken for that
/// of a phone.
///
/// The table of a phone has all seven. Two may be missing, so that a phone
/// with a damaged table is still found. The disk of a PC has none of them,
/// and an image of Windows IoT Core for a PC has three (EFIESP, MainOS and
/// Data).
pub const MIN_PHONE_MARKERS: usize = 5;

/// The partitions of [`PHONE_MARKERS`] that are in the table. Names are
/// compared without regard to case.
pub fn phone_markers(gpt: &Gpt) -> Vec<&'static str> {
    PHONE_MARKERS
        .into_iter()
        .filter(|name| gpt.partition(name).is_some())
        .collect()
}

/// Returns whether the partition table is clearly that of a Windows Phone:
/// it has at least [`MIN_PHONE_MARKERS`] of the [`PHONE_MARKERS`].
pub fn is_phone_layout(gpt: &Gpt) -> bool {
    phone_markers(gpt).len() >= MIN_PHONE_MARKERS
}

/// What the first sector of a partition says about its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeKind {
    /// An NTFS file system.
    Ntfs,
    /// A FAT file system.
    Fat,
    /// A volume that is encrypted with BitLocker. Its file system cannot be
    /// read without the key.
    BitLocker,
    /// Anything else.
    Unknown,
}

impl VolumeKind {
    /// Looks at the first sector of a partition.
    ///
    /// The C# code asks Windows to list the root directory and takes the
    /// errors `FVE_E_LOCKED_VOLUME` (0x80310000, and 0x80370000 as .NET
    /// reports it) for an encrypted volume. On the raw sectors the same
    /// volume is known by the name `-FVE-FS-` in its boot sector.
    pub fn of(boot_sector: &[u8]) -> Self {
        let Some(oem_name) = boot_sector.get(3..11) else {
            return VolumeKind::Unknown;
        };
        if oem_name == b"-FVE-FS-" {
            return VolumeKind::BitLocker;
        }
        if oem_name == b"NTFS    " {
            return VolumeKind::Ntfs;
        }
        // A FAT boot sector names its type at one of two places, and ends in
        // the boot signature.
        let signed = boot_sector.get(510..512) == Some(&[0x55, 0xAA]);
        let fat12_16 = boot_sector.get(0x36..0x39) == Some(b"FAT");
        let fat32 = boot_sector.get(0x52..0x57) == Some(b"FAT32");
        if signed && (fat12_16 || fat32) {
            return VolumeKind::Fat;
        }
        VolumeKind::Unknown
    }
}

/// Returns whether the first sector of a partition is that of a volume that
/// is encrypted with BitLocker.
pub fn is_bitlocker(boot_sector: &[u8]) -> bool {
    VolumeKind::of(boot_sector) == VolumeKind::BitLocker
}

/// The OEM name of the boot sector that the unlock of the boot loader puts in
/// the middle of EFIESP.
const FAT_OEM_NAME: &[u8; 8] = b"MSDOS5.0";

/// The fields of the EFIESP partition that the unlock and relock flows look at.
///
/// The unlock of a phone with Bootloader Spec B keeps the original EFIESP and
/// puts a second, unlocked FAT file system in the second half of the
/// partition. The flows tell the two states apart by the fields here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EfiespInfo {
    /// Size of the partition in sectors, from the partition table.
    pub partition_sectors: u64,
    /// The number of reserved sectors of the FAT boot sector (offset 0x0E).
    /// The unlock enlarges it, so that the file system skips the original one.
    pub reserved_sectors: u16,
    /// The 32-bit number of sectors of the FAT boot sector (offset 0x20).
    pub total_sectors: u32,
    /// Whether a FAT boot sector with the OEM name `MSDOS5.0` starts exactly
    /// in the middle of the partition: the check of `LumiaRelockUEFI`.
    pub second_boot_sector: bool,
}

impl EfiespInfo {
    /// Reads the fields from the bytes of a whole EFIESP partition.
    ///
    /// Returns `None` when the data is shorter than one sector.
    pub fn from_partition(partition: &[u8]) -> Option<Self> {
        let first = partition.get(..SECTOR_SIZE)?;
        // The C# reads eight characters at `Length / 2 + 3`.
        let middle = partition.len() / 2;
        let oem_name = partition.get(middle + 3..middle + 11);
        Some(Self::from_parts(
            (partition.len() / SECTOR_SIZE) as u64,
            first,
            oem_name,
        ))
    }

    pub(crate) fn from_parts(
        partition_sectors: u64,
        first_sector: &[u8],
        middle_oem_name: Option<&[u8]>,
    ) -> Self {
        let field = |offset: usize, len: usize| first_sector.get(offset..offset + len);
        EfiespInfo {
            partition_sectors,
            reserved_sectors: field(0x0E, 2)
                .and_then(|bytes| bytes.try_into().ok())
                .map_or(0, u16::from_le_bytes),
            total_sectors: field(0x20, 4)
                .and_then(|bytes| bytes.try_into().ok())
                .map_or(0, u32::from_le_bytes),
            second_boot_sector: middle_oem_name == Some(FAT_OEM_NAME),
        }
    }

    /// Returns whether the file system says that it has half the sectors of
    /// the partition: the other check of the unlock flows
    /// (`ReadUInt32(EFIESP, 0x20) == Length / 0x200 / 2`).
    ///
    /// `LumiaRelockUEFI` notes that this does not hold on every phone and
    /// goes by [`second_boot_sector`](Self::second_boot_sector) alone.
    pub fn file_system_is_half(&self) -> bool {
        u64::from(self.total_sectors) == self.partition_sectors / 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boot_sector(oem_name: &[u8; 8]) -> Vec<u8> {
        let mut sector = vec![0u8; SECTOR_SIZE];
        sector[..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
        sector[3..11].copy_from_slice(oem_name);
        sector[510..].copy_from_slice(&[0x55, 0xAA]);
        sector
    }

    #[test]
    fn boot_sectors_are_told_apart() {
        assert_eq!(VolumeKind::of(&boot_sector(b"NTFS    ")), VolumeKind::Ntfs);
        assert_eq!(
            VolumeKind::of(&boot_sector(b"-FVE-FS-")),
            VolumeKind::BitLocker
        );
        assert!(is_bitlocker(&boot_sector(b"-FVE-FS-")));
        assert!(!is_bitlocker(&boot_sector(b"NTFS    ")));

        let mut fat16 = boot_sector(b"MSDOS5.0");
        fat16[0x36..0x3E].copy_from_slice(b"FAT16   ");
        assert_eq!(VolumeKind::of(&fat16), VolumeKind::Fat);
        let mut fat32 = boot_sector(b"MSDOS5.0");
        fat32[0x52..0x5A].copy_from_slice(b"FAT32   ");
        assert_eq!(VolumeKind::of(&fat32), VolumeKind::Fat);
        // Without the boot signature it is not a boot sector.
        fat32[510] = 0;
        assert_eq!(VolumeKind::of(&fat32), VolumeKind::Unknown);

        assert_eq!(
            VolumeKind::of(&boot_sector(b"MSDOS5.0")),
            VolumeKind::Unknown
        );
        assert_eq!(VolumeKind::of(&[0u8; SECTOR_SIZE]), VolumeKind::Unknown);
        assert_eq!(VolumeKind::of(&[]), VolumeKind::Unknown);
        assert_eq!(VolumeKind::of(b"\xEB\x52\x90-FVE"), VolumeKind::Unknown);
    }

    #[test]
    fn efiesp_fields() {
        let sectors = 0x100usize;
        let mut partition = vec![0u8; sectors * SECTOR_SIZE];
        partition[..SECTOR_SIZE].copy_from_slice(&boot_sector(b"MSDOS5.0"));
        partition[0x0E..0x10].copy_from_slice(&0x1234u16.to_le_bytes());
        partition[0x20..0x24].copy_from_slice(&0x100u32.to_le_bytes());

        let info = EfiespInfo::from_partition(&partition).unwrap();
        assert_eq!(
            info,
            EfiespInfo {
                partition_sectors: 0x100,
                reserved_sectors: 0x1234,
                total_sectors: 0x100,
                second_boot_sector: false,
            }
        );
        assert!(!info.file_system_is_half());

        // The unlocked state: a second boot sector in the middle, and a file
        // system of half the size.
        let middle = partition.len() / 2;
        partition[middle..middle + SECTOR_SIZE].copy_from_slice(&boot_sector(b"MSDOS5.0"));
        partition[0x20..0x24].copy_from_slice(&0x80u32.to_le_bytes());
        let info = EfiespInfo::from_partition(&partition).unwrap();
        assert!(info.second_boot_sector);
        assert!(info.file_system_is_half());

        assert_eq!(EfiespInfo::from_partition(&[0u8; 100]), None);
        // One sector has no room for a second boot sector.
        let single = EfiespInfo::from_partition(&partition[..SECTOR_SIZE]).unwrap();
        assert!(!single.second_boot_sector);
        assert_eq!(single.partition_sectors, 1);
    }
}
