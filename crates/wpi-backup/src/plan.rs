//! Which partitions a backup copies, where they go, and how many sectors
//! that is in all.

use std::path::{Path, PathBuf};

use wpi_gpt::{Gpt, Partition};
use wpi_storage::{MassStorage, SectorDisk, VolumeKind};

use crate::{Error, Result};

/// The partitions of the operating system that a backup archive holds
/// (`KnownOSPartitions` of the original). They are taken in the order of the
/// partition table, and the names are compared exactly.
pub const KNOWN_OS_PARTITIONS: [&str; 20] = [
    "BDP",
    "BOOT_EFI",
    "BSP",
    "CrashDump",
    "Data",
    "EFIESP_MUNGED",
    "EFIESP",
    "HACK_EFIESP_MUNGED",
    "HACK_EFIESP",
    "IU_RESERVE",
    "MainOS",
    "MMOS",
    "OSData",
    "OSPool",
    "PLAT",
    "PreInstalled",
    "SERVICING_METADATA",
    "TEST-UI-MARKER",
    "VIRT_EFIESP",
    "WSP",
];

/// The partitions with the provisioning of the phone (calibration, keys,
/// UEFI variables) that a provisioning archive holds
/// (`ProvisioningPartitions` of the original), in this order.
pub const PROVISIONING_PARTITIONS: [&str; 18] = [
    "APDP",
    "BOOTMODE",
    "DBI",
    "DDR",
    "DPO",
    "DPP",
    "LIMITS",
    "MODEM_FS1",
    "MODEM_FS2",
    "MODEM_FSC",
    "MODEM_FSG",
    "MSADP",
    "SEC",
    "SSD",
    "UEFI_BS_NV",
    "UEFI_NV",
    "UEFI_RT_NV_RPMB",
    "UEFI_RT_NV",
];

/// The partition whose content a provisioning archive takes from
/// [`BACKUP_BS_NV`] when the phone has that one.
pub const UEFI_BS_NV: &str = "UEFI_BS_NV";

/// The copy of `UEFI_BS_NV` that the boot loader unlock of the newer
/// generation makes. The phone runs on this one after the unlock, so the
/// provisioning archive stores it under the name `UEFI_BS_NV.bin`.
pub const BACKUP_BS_NV: &str = "BACKUP_BS_NV";

/// The name of the partition list in an archive.
pub const PARTITIONS_XML: &str = "Partitions.xml";

/// The image files for a backup of single partitions. Partitions without a
/// file are left out; at least one is needed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileTargets {
    /// File for the partition `EFIESP`.
    pub efiesp: Option<PathBuf>,
    /// File for the partition `MainOS`.
    pub main_os: Option<PathBuf>,
    /// File for the partition `Data`.
    pub data: Option<PathBuf>,
}

impl FileTargets {
    /// The partitions with their files, in the order the original copies
    /// them: EFIESP, MainOS, Data.
    pub fn chosen(&self) -> Vec<(&'static str, &Path)> {
        [
            ("EFIESP", &self.efiesp),
            ("MainOS", &self.main_os),
            ("Data", &self.data),
        ]
        .into_iter()
        .filter_map(|(name, path)| path.as_deref().map(|path| (name, path)))
        .collect()
    }
}

/// A backup to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// EFIESP, MainOS and Data, each to an image file of its own
    /// (`BackupTask`).
    Files(FileTargets),
    /// The partitions of the operating system and the partition list, into
    /// one ZIP archive that the custom ROM flash takes (`BackupArchiveTask`).
    Archive(PathBuf),
    /// The provisioning partitions into one ZIP archive
    /// (`BackupArchiveProvisioningTask`).
    ProvisioningArchive(PathBuf),
}

/// One partition of a backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The partition the data is read from.
    pub partition: String,
    /// The name it is stored under: the partition the data belongs to.
    /// This differs from [`partition`](Self::partition) only for
    /// `UEFI_BS_NV` that is taken from [`BACKUP_BS_NV`].
    pub stored_as: String,
    /// The name of the entry in the archive (`<name>.bin`), or the file of
    /// a backup to image files.
    pub destination: Destination,
    /// First sector of the partition.
    pub first_sector: u64,
    /// Number of sectors of the partition.
    pub sector_count: u64,
}

/// Where the data of an [`Item`] goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// An image file.
    File(PathBuf),
    /// An entry of the archive, by its name.
    Entry(String),
}

/// What a backup will copy. The partitions come in the order they are
/// copied in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The partitions.
    pub items: Vec<Item>,
    /// Sectors of all partitions together: the end of the progress.
    pub total_sectors: u64,
    /// Whether the archive starts with [`PARTITIONS_XML`].
    pub with_partition_list: bool,
}

impl Plan {
    /// The plan of a backup to image files.
    ///
    /// Fails with [`Error::PartitionNotFound`] when a partition that has a
    /// file is not on the phone, as the original does before it writes
    /// anything.
    pub fn files(gpt: &Gpt, targets: &FileTargets) -> Result<Plan> {
        let chosen = targets.chosen();
        if chosen.is_empty() {
            return Err(Error::NothingChosen);
        }
        for (index, (_, path)) in chosen.iter().enumerate() {
            if chosen[..index].iter().any(|(_, other)| other == path) {
                return Err(Error::SameDestination(path.to_path_buf()));
            }
        }
        let items = chosen
            .into_iter()
            .map(|(name, path)| {
                let partition =
                    find(gpt, name).ok_or_else(|| Error::PartitionNotFound(name.into()))?;
                item(partition, name, Destination::File(path.to_path_buf()))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Plan::new(items, false))
    }

    /// The plan of a backup archive: the partitions of
    /// [`KNOWN_OS_PARTITIONS`] that the phone has, in the order of its
    /// partition table.
    ///
    /// A name that the table has twice is taken once: the original would
    /// copy the first of them twice, under the same entry name, and the
    /// custom ROM flash refuses such an archive.
    pub fn archive(gpt: &Gpt) -> Result<Plan> {
        let mut items: Vec<Item> = Vec::new();
        for partition in &gpt.partitions {
            if !KNOWN_OS_PARTITIONS.contains(&partition.name.as_str())
                || items.iter().any(|item| item.partition == partition.name)
            {
                continue;
            }
            items.push(item(
                partition,
                &partition.name,
                Destination::Entry(entry_name(&partition.name)),
            )?);
        }
        Ok(Plan::new(items, true))
    }

    /// The plan of a provisioning archive: the partitions of
    /// [`PROVISIONING_PARTITIONS`] that the phone has, in the order of that
    /// list, with `UEFI_BS_NV` read from [`BACKUP_BS_NV`] when the phone has
    /// that.
    pub fn provisioning(gpt: &Gpt) -> Result<Plan> {
        let mut items = Vec::new();
        for name in PROVISIONING_PARTITIONS {
            let Some(mut partition) = find(gpt, name) else {
                continue;
            };
            if name == UEFI_BS_NV
                && let Some(backup) = find(gpt, BACKUP_BS_NV)
            {
                partition = backup;
            }
            items.push(item(partition, name, Destination::Entry(entry_name(name)))?);
        }
        Ok(Plan::new(items, false))
    }

    /// The plan of `job` on a phone with this partition table.
    pub fn for_job(gpt: &Gpt, job: &Job) -> Result<Plan> {
        match job {
            Job::Files(targets) => Plan::files(gpt, targets),
            Job::Archive(_) => Plan::archive(gpt),
            Job::ProvisioningArchive(_) => Plan::provisioning(gpt),
        }
    }

    fn new(items: Vec<Item>, with_partition_list: bool) -> Plan {
        let total_sectors = items.iter().map(|item| item.sector_count).sum();
        Plan {
            items,
            total_sectors,
            with_partition_list,
        }
    }

    /// The partitions of the plan that are encrypted with BitLocker, read
    /// from their first sector.
    ///
    /// The original does not look: it copies an encrypted partition as it
    /// is, and so does this crate. Such a copy can only be read on the same
    /// phone, with its key. This is for a caller that wants to say so.
    pub fn encrypted_partitions<D: SectorDisk>(
        &self,
        storage: &mut MassStorage<D>,
    ) -> Result<Vec<String>> {
        let mut encrypted = Vec::new();
        for item in &self.items {
            let first = storage.read_sectors(item.first_sector, 1)?;
            if VolumeKind::of(&first) == VolumeKind::BitLocker {
                encrypted.push(item.partition.clone());
            }
        }
        Ok(encrypted)
    }
}

/// `Partitions.First(p => p.Name == name)`: the first partition with exactly
/// this name. `wpi_gpt::Gpt::partition` ignores case, the backup of the
/// original does not.
fn find<'a>(gpt: &'a Gpt, name: &str) -> Option<&'a Partition> {
    gpt.partitions
        .iter()
        .find(|partition| partition.name == name)
}

fn entry_name(partition: &str) -> String {
    format!("{partition}.bin")
}

fn item(partition: &Partition, stored_as: &str, destination: Destination) -> Result<Item> {
    let first_sector = partition.first_sector();
    let last_sector = partition.last_sector();
    let sector_count = last_sector
        .checked_sub(first_sector)
        .and_then(|span| span.checked_add(1))
        .ok_or_else(|| {
            Error::Storage(wpi_storage::Error::BadPartitionEntry {
                name: partition.name.clone(),
                first_sector,
                last_sector,
            })
        })?;
    Ok(Item {
        partition: partition.name.clone(),
        stored_as: stored_as.to_owned(),
        destination,
        first_sector,
        sector_count,
    })
}
