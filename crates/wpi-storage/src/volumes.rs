//! Which volumes Windows has to keep away from while the disk of a phone is
//! written, and for how long their programs are asked.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::io;
use std::time::Duration;

use crate::Result;
use crate::disk::{SECTOR, SectorDisk};
use crate::layout::VolumeKind;
use crate::mass_storage::MassStorage;

/// The time between two looks at the volumes.
const PAUSE: Duration = Duration::from_millis(250);

/// The look from which on a volume is dismounted by force: after 5 seconds.
const FORCE_FROM: usize = 20;

/// The last look: after 15 seconds.
const LAST_LOOK: usize = 60;

/// Where the partitions with a file system start on `disk`, in bytes. Windows
/// mounts a volume on each, some of them only a moment after the disk shows up.
pub(crate) fn file_system_starts(disk: &mut impl SectorDisk) -> Result<Vec<u64>> {
    let mut storage = MassStorage::new(disk);
    let partitions = storage.read_gpt()?.partitions;
    Ok(partitions
        .iter()
        .map(|partition| partition.first_sector())
        .filter(|first_sector| {
            storage
                .read_sectors(*first_sector, 1)
                .is_ok_and(|boot_sector| VolumeKind::of(&boot_sector) != VolumeKind::Unknown)
        })
        .map(|first_sector| first_sector * SECTOR)
        .collect())
}

/// Locks every volume that `list` names, each with the place where it starts,
/// and returns what keeps them locked. Looks again until there is one at each
/// of `file_systems`.
///
/// `lock` gets whether to use force: a virus scanner or the indexer lets go
/// of a new volume after a moment, and what still holds it then must not
/// leave the phone half changed. A volume that cannot be locked even so is
/// an error, `ResourceBusy` when it is in use. One that never shows up is
/// not: nothing is mounted there.
pub(crate) fn lock_all<V, L>(
    file_systems: &[u64],
    list: impl Fn() -> io::Result<Vec<(u64, V)>>,
    lock: impl Fn(&V, bool) -> io::Result<L>,
    pause: impl Fn(Duration),
) -> io::Result<Vec<L>> {
    let mut locks = BTreeMap::new();
    let mut look = 0;
    loop {
        let mut failure = None;
        for (start, volume) in list()? {
            if let Entry::Vacant(entry) = locks.entry(start) {
                match lock(&volume, look >= FORCE_FROM) {
                    Ok(lock) => {
                        entry.insert(lock);
                    }
                    Err(error) => failure = Some(error),
                }
            }
        }
        let missing = file_systems.iter().any(|start| !locks.contains_key(start));
        match failure {
            Some(error) if look == LAST_LOOK => {
                return Err(match error.kind() {
                    io::ErrorKind::PermissionDenied => {
                        io::Error::new(io::ErrorKind::ResourceBusy, error)
                    }
                    _ => error,
                });
            }
            None if !missing || look == LAST_LOOK => return Ok(locks.into_values().collect()),
            _ => {}
        }
        look += 1;
        pause(PAUSE);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;
    use crate::disk::SECTOR_SIZE;
    use crate::testing::{PHONE_PARTITIONS, disk_image, mem_disk};

    /// Locks volumes that show up at a look and are in use until another,
    /// and returns the result with the volumes that were taken by force and
    /// the number of pauses.
    fn lock_these(
        volumes: &[(u64, usize, usize)],
        file_systems: &[u64],
    ) -> (io::Result<Vec<u64>>, Vec<u64>, usize) {
        let pauses = Cell::new(0);
        let forced = RefCell::new(Vec::new());
        let locked = lock_all(
            file_systems,
            || {
                Ok(volumes
                    .iter()
                    .filter(|(_, from, _)| *from <= pauses.get())
                    .map(|volume| (volume.0, *volume))
                    .collect())
            },
            |(start, _, free_from), force| {
                if *free_from == usize::MAX || (pauses.get() < *free_from && !force) {
                    return Err(io::Error::new(io::ErrorKind::PermissionDenied, "in use"));
                }
                if pauses.get() < *free_from {
                    forced.borrow_mut().push(*start);
                }
                Ok(*start)
            },
            |_| pauses.set(pauses.get() + 1),
        );
        (locked, forced.into_inner(), pauses.get())
    }

    #[test]
    fn volumes_without_users_are_locked_at_once() {
        let (locked, forced, pauses) = lock_these(&[(1, 0, 0), (2, 0, 0)], &[2]);
        assert_eq!(locked.unwrap(), [1, 2]);
        assert!(forced.is_empty());
        assert_eq!(pauses, 0);
        // A phone without a volume that Windows would mount.
        assert!(lock_these(&[], &[]).0.unwrap().is_empty());
    }

    #[test]
    fn a_volume_that_shows_up_late_is_waited_for() {
        let (locked, forced, pauses) = lock_these(&[(1, 0, 0), (2, 8, 0)], &[1, 2]);
        assert_eq!(locked.unwrap(), [1, 2]);
        assert!(forced.is_empty());
        assert_eq!(pauses, 8);
        // Windows may never make a volume of it; then nothing is mounted.
        let (locked, _, pauses) = lock_these(&[(1, 0, 0)], &[1, 2]);
        assert_eq!(locked.unwrap(), [1]);
        assert_eq!(pauses, LAST_LOOK);
    }

    #[test]
    fn a_volume_in_use_is_asked_first_and_then_forced() {
        let (locked, forced, pauses) = lock_these(&[(1, 0, 3), (2, 0, 0)], &[]);
        assert_eq!(locked.unwrap(), [1, 2]);
        assert!(forced.is_empty());
        assert_eq!(pauses, 3);

        let (locked, forced, pauses) = lock_these(&[(1, 0, 1000), (2, 0, 0)], &[]);
        assert_eq!(locked.unwrap(), [1, 2]);
        assert_eq!(forced, [1]);
        assert_eq!(pauses, FORCE_FROM);

        // Not even by force.
        let (locked, _, pauses) = lock_these(&[(1, 0, usize::MAX), (2, 0, 0)], &[]);
        assert_eq!(locked.unwrap_err().kind(), io::ErrorKind::ResourceBusy);
        assert_eq!(pauses, LAST_LOOK);
    }

    #[test]
    fn partitions_with_a_file_system_are_found() {
        let mut image = disk_image(PHONE_PARTITIONS, 0x400);
        let mut boot_sector = |first_sector: usize, offset: usize, name: &[u8]| {
            let sector = &mut image[first_sector * SECTOR_SIZE..][..SECTOR_SIZE];
            sector[offset..offset + name.len()].copy_from_slice(name);
            sector[510..].copy_from_slice(&[0x55, 0xAA]);
        };
        boot_sector(0x100, 0x36, b"FAT16   ");
        boot_sector(0x200, 3, b"NTFS    ");
        boot_sector(0x300, 3, b"-FVE-FS-");
        assert_eq!(
            file_system_starts(&mut mem_disk(image)).unwrap(),
            [0x100, 0x200, 0x300].map(|sector: u64| sector * SECTOR_SIZE as u64)
        );
    }
}
