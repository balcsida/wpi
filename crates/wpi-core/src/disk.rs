//! Finding the disk of a phone that has just entered mass storage mode.
//!
//! A phone in mass storage mode is a USB disk, and the operating system needs
//! a moment before it lists that disk. The original waits for the drive
//! letter of MainOS without a limit; here the wait has one.

use std::time::Duration;

use wpi_storage::{DiskOpener, PhoneDisk, find_phone_disks};

use crate::bus::{Bus, POLL_INTERVAL};
use crate::error::Error;
use crate::session::Session;

/// How long the disk of a phone gets to show up after the phone has entered
/// mass storage mode.
pub const DISK_TIMEOUT: Duration = Duration::from_secs(60);

/// Waits until `opener` lists exactly one disk with the partition table of a
/// phone, and returns it. `session` follows that phone.
///
/// The disk is not opened for writing here: [`PhoneDisk::open`] does that,
/// and checks once more that it is still the same disk.
///
/// Time is taken from the bus, so that tests on a simulated bus do not wait.
/// When no disk has shown up after `timeout` the error is [`Error::NoDisk`];
/// it carries what the last look found, such as the disks that this user may
/// not read. Two disks of phones at once are an error right away
/// ([`Error::Disk`]), and so is another phone in mass storage mode
/// ([`Error::OtherPhoneDisk`]): nothing here guesses which one is meant.
pub fn wait_for_phone_disk<B, O>(
    session: &mut Session<B>,
    opener: &O,
    timeout: Duration,
) -> Result<PhoneDisk, Error>
where
    B: Bus,
    O: DiskOpener,
{
    let start = session.bus_mut().elapsed();
    loop {
        let found = find_phone_disks(opener).and_then(|survey| survey.single());
        // Asked after the look, so that no phone can come in between.
        session.refuse_other_phone_disk()?;
        match found {
            Ok(disk) => return Ok(disk),
            Err(source @ wpi_storage::Error::NoPhoneDisk { .. }) => {
                let waited = session.bus_mut().elapsed().saturating_sub(start);
                if waited >= timeout {
                    return Err(Error::NoDisk {
                        waited: timeout,
                        source: Box::new(source),
                    });
                }
                session.bus_mut().pause(POLL_INTERVAL.min(timeout - waited));
            }
            Err(error) => return Err(Error::Disk(Box::new(error))),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::io::{self, Cursor};

    use wpi_gpt::{Gpt, Partition};
    use wpi_storage::{Access, Candidate, SECTOR_SIZE, StreamDisk};

    use super::*;
    use crate::phone::Mode;
    use crate::sim::SimBus;
    use crate::sim_lumia::{LumiaProfile, SimLumia};

    /// The partitions of a small phone and of a small PC.
    const PHONE: &[&str] = &["DPP", "SBL1", "UEFI", "TZ", "EFIESP", "MainOS", "Data"];
    const PC: &[&str] = &["EFI system partition", "Basic data partition"];

    /// A disk of 0x400 sectors with a protective MBR and these partitions.
    fn image(partitions: &[&str]) -> Vec<u8> {
        const SECTORS: u64 = 0x400;
        let mut header = vec![0u8; 33 * SECTOR_SIZE];
        header[..8].copy_from_slice(b"EFI PART");
        header[0x08..0x0C].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        header[0x0C..0x10].copy_from_slice(&0x5Cu32.to_le_bytes());
        header[0x18..0x20].copy_from_slice(&1u64.to_le_bytes());
        header[0x20..0x28].copy_from_slice(&(SECTORS - 1).to_le_bytes());
        header[0x28..0x30].copy_from_slice(&34u64.to_le_bytes());
        header[0x30..0x38].copy_from_slice(&(SECTORS - 34).to_le_bytes());
        header[0x38..0x48].copy_from_slice(&[0xD1; 16]);
        header[0x48..0x50].copy_from_slice(&2u64.to_le_bytes());
        header[0x50..0x54].copy_from_slice(&128u32.to_le_bytes());
        header[0x54..0x58].copy_from_slice(&128u32.to_le_bytes());
        let mut gpt = Gpt::parse(header).unwrap();
        for (index, name) in partitions.iter().enumerate() {
            let first = 0x40 + 0x40 * index as u64;
            gpt.partitions
                .push(Partition::with_sectors(*name, first, first + 0x3F));
        }
        gpt.rebuild().unwrap();

        let mut image = vec![0u8; SECTORS as usize * SECTOR_SIZE];
        image[0x1BE..0x1CE].copy_from_slice(&[
            0x00, 0x00, 0x02, 0x00, 0xEE, 0xFF, 0xFF, 0xFF, 0x01, 0x00, 0x00, 0x00, 0xFF, 0xFF,
            0xFF, 0xFF,
        ]);
        image[510..512].copy_from_slice(&[0x55, 0xAA]);
        image[SECTOR_SIZE..34 * SECTOR_SIZE].copy_from_slice(&gpt.into_buffer());
        image
    }

    /// Disks in memory. The disk of the PC is always there; the disks of
    /// phones show up from the look with the number `phones_from` on.
    struct Disks {
        phones: usize,
        phones_from: usize,
        looks: Cell<usize>,
    }

    impl Disks {
        fn new(phones: usize, phones_from: usize) -> Self {
            Disks {
                phones,
                phones_from,
                looks: Cell::new(0),
            }
        }
    }

    impl DiskOpener for Disks {
        type Disk = StreamDisk<Cursor<Vec<u8>>>;

        fn candidates(&self) -> io::Result<Vec<Candidate>> {
            let look = self.looks.get() + 1;
            self.looks.set(look);
            let mut found = vec![Candidate::new("pc")];
            if look >= self.phones_from {
                found.extend((0..self.phones).map(|index| Candidate::new(format!("phone{index}"))));
            }
            Ok(found)
        }

        fn open(&self, candidate: &Candidate, _access: Access) -> io::Result<Self::Disk> {
            let phone = candidate.path.to_string_lossy().starts_with("phone");
            let partitions = if phone { PHONE } else { PC };
            Ok(StreamDisk::new(Cursor::new(image(partitions))))
        }
    }

    #[test]
    fn a_disk_that_is_already_there_is_found_at_once() {
        let bus = SimBus::new();
        let disks = Disks::new(1, 1);
        let disk =
            wait_for_phone_disk(&mut Session::new(bus.clone()), &disks, DISK_TIMEOUT).unwrap();
        assert_eq!(disk.path().to_string_lossy(), "phone0");
        assert_eq!(bus.now(), Duration::ZERO);
        assert_eq!(disks.looks.get(), 1);
    }

    #[test]
    fn a_disk_that_shows_up_later_is_waited_for() {
        let bus = SimBus::new();
        let disks = Disks::new(1, 5);
        let disk =
            wait_for_phone_disk(&mut Session::new(bus.clone()), &disks, DISK_TIMEOUT).unwrap();
        assert_eq!(disk.path().to_string_lossy(), "phone0");
        assert_eq!(bus.now(), POLL_INTERVAL * 4);
        assert!(disk.open(&disks, Access::Read).is_ok());
    }

    #[test]
    fn the_wait_ends_when_no_disk_shows_up() {
        let bus = SimBus::new();
        let disks = Disks::new(0, 1);
        let error = wait_for_phone_disk(
            &mut Session::new(bus.clone()),
            &disks,
            Duration::from_secs(10),
        )
        .unwrap_err();
        assert!(matches!(error, Error::NoDisk { waited, .. } if waited == Duration::from_secs(10)));
        assert_eq!(bus.now(), Duration::from_secs(10));
        assert!(error.to_string().contains("within 10 s"), "{error}");
    }

    #[test]
    fn two_disks_of_phones_are_an_error_at_once() {
        let bus = SimBus::new();
        let disks = Disks::new(2, 1);
        let error =
            wait_for_phone_disk(&mut Session::new(bus.clone()), &disks, DISK_TIMEOUT).unwrap_err();
        assert!(matches!(error, Error::Disk(_)), "{error}");
        assert_eq!(bus.now(), Duration::ZERO);
    }

    #[test]
    fn a_disk_is_not_taken_while_two_phones_are_in_mass_storage_mode() {
        let bus = SimBus::new();
        for socket in ["1", "2"] {
            bus.plug(
                socket,
                SimLumia::new(LumiaProfile::default(), Mode::MassStorage),
            );
        }
        let mut session = Session::new(bus.clone());
        session.follow("2");
        session.connect(Duration::ZERO).unwrap();
        // The disk of one of them is there, and nobody knows of which.
        let disks = Disks::new(1, 1);
        let error = wait_for_phone_disk(&mut session, &disks, DISK_TIMEOUT).unwrap_err();
        assert!(matches!(error, Error::OtherPhoneDisk), "{error}");
        assert_eq!(bus.now(), Duration::ZERO);

        bus.unplug("1");
        assert!(wait_for_phone_disk(&mut session, &disks, DISK_TIMEOUT).is_ok());
    }

    #[test]
    fn a_timeout_of_zero_is_one_look() {
        let bus = SimBus::new();
        let disks = Disks::new(1, 2);
        let error = wait_for_phone_disk(&mut Session::new(bus.clone()), &disks, Duration::ZERO)
            .unwrap_err();
        assert!(matches!(error, Error::NoDisk { .. }));
        assert_eq!(disks.looks.get(), 1);
    }
}
