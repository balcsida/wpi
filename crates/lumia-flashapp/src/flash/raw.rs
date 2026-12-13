//! Flashing raw sectors (`NOKF`): partition images and the partition table.
//! The phone only takes this with an unlocked boot loader.

use std::io::Read;

use wpi_bytes::pattern;
use wpi_ffu::partition_image::PartitionImageReader;
use wpi_gpt::Gpt;
use wpi_transport::Transport;

use super::FlashApp;
use super::secure::read_full;
use crate::error::Error;
use crate::progress::Progress;
use crate::uefi::request;

/// Size of a sector in bytes.
const SECTOR_SIZE: u64 = 0x200;

/// How much of a partition image goes into one message. The original author
/// measured an 8 GB phone at 11:45 minutes with this size and at 12:30 with
/// a sixteenth of it.
const FLASH_BUFFER_SIZE: usize = 0x20_0000;

impl<T: Transport> FlashApp<T> {
    /// Writes `data` to the eMMC from sector `start_sector` on (`NOKF`).
    /// `progress` is the percentage that the phone shows.
    ///
    /// `data` should be whole sectors: the count that is sent is rounded
    /// down, while all of the data goes along. The phone has to answer, but
    /// like in the original its answer is not looked at.
    pub fn flash_sectors(
        &mut self,
        start_sector: u32,
        data: &[u8],
        progress: u8,
    ) -> Result<(), Error> {
        let sector_count = u32::try_from(data.len() as u64 / SECTOR_SIZE)
            .map_err(|_| Error::InvalidArgument("too much data for one message"))?;
        let mut request = request(b"NOKF", data.len() + 0x40);
        // Device type 0 at 0x05, "verify" and "test" off at 0x18 and 0x19.
        request[0x0B..0x0F].copy_from_slice(&start_sector.to_be_bytes());
        request[0x0F..0x13].copy_from_slice(&sector_count.to_be_bytes());
        request[0x13] = progress;
        request[0x40..].copy_from_slice(data);

        self.uefi.execute(&request).map(|_| ())
    }

    /// Writes a new partition table to the phone.
    ///
    /// The table is rebuilt first, so that its checksums fit. It has to
    /// start with its header, as a table from [`read_gpt`](Self::read_gpt)
    /// does, and goes to sector 1.
    pub fn write_gpt(&mut self, gpt: &mut Gpt) -> Result<(), Error> {
        self.require_unlocked()?;
        let sectors = gpt.rebuild()?;
        if pattern::find_ascii(sectors, "EFI PART") != Some(0) {
            return Err(Error::InvalidArgument(
                "the partition table to write has to start with its header",
            ));
        }
        let sectors = sectors.to_vec();
        self.flash_sectors(1, &sectors, 0)
    }

    /// Writes an image to a partition.
    ///
    /// `gpt` tells where the partition is; the name has to match exactly.
    /// `image` may be a raw image or a compressed one as this tool writes
    /// them, which is unpacked on the way. `image_length` is the length of
    /// a raw image when it is known, so that an image that is too large is
    /// refused before anything is written. The image is sent in messages of
    /// 2 MiB.
    ///
    /// `progress` counts sectors, 0x1000 for every message whatever its
    /// size, as the original does. Its percentage is what the phone shows
    /// while it writes the next message, so the counter decides one byte of
    /// each message; without a counter that byte is zero. Nothing else
    /// depends on it.
    ///
    /// Two things are done differently from the original on purpose. A
    /// reader that gives less than it was asked for is asked again until
    /// the message is full; the original stops there, which cuts off
    /// compressed images. And a message that would go past the end of the
    /// partition is not sent; the original only checks an image whose
    /// length it knows up front.
    pub fn flash_raw_partition<R: Read>(
        &mut self,
        gpt: &Gpt,
        partition_name: &str,
        image: R,
        image_length: Option<u64>,
        mut progress: Option<&mut Progress<'_>>,
    ) -> Result<(), Error> {
        self.require_unlocked()?;

        let partition = gpt
            .partitions
            .iter()
            .find(|partition| partition.name == partition_name)
            .ok_or_else(|| Error::PartitionNotFound(partition_name.to_owned()))?;
        let first_sector = partition.first_sector();
        let partition_size = partition
            .last_sector()
            .checked_sub(first_sector)
            .map_or(0, |sectors| sectors.saturating_add(1))
            .saturating_mul(SECTOR_SIZE);

        let mut image = PartitionImageReader::new(image)?;
        let image_length = image.decompressed_len().or(image_length);
        if image_length.is_some_and(|length| length > partition_size) {
            return Err(Error::ImageTooLarge(partition_name.to_owned()));
        }

        let mut buffer = vec![0u8; FLASH_BUFFER_SIZE];
        let mut percentage = 0i32;
        let mut offset = 0u64;
        loop {
            let read = read_full(&mut image, &mut buffer)?;
            if read > 0 {
                if offset + read as u64 > partition_size {
                    return Err(Error::ImageTooLarge(partition_name.to_owned()));
                }
                let sector = u32::try_from(first_sector + offset / SECTOR_SIZE).map_err(|_| {
                    Error::InvalidArgument("the partition lies beyond what the command can reach")
                })?;
                // The byte in the message is the low byte of the percentage.
                self.flash_sectors(sector, &buffer[..read], percentage as u8)?;
            }

            if let Some(progress) = progress.as_deref_mut() {
                progress.advance(FLASH_BUFFER_SIZE as u64 / SECTOR_SIZE);
                percentage = progress.percentage();
            }

            offset += FLASH_BUFFER_SIZE as u64;
            if read != FLASH_BUFFER_SIZE {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use wpi_ffu::partition_image::CompressedPartitionWriter;
    use wpi_transport::testing::ScriptedTransport;

    use super::*;
    use crate::flash::testing::{OK, flash_app, gpt_sectors, param_answer, security_status_answer};

    fn pattern(length: usize) -> Vec<u8> {
        (0..length).map(|index| (index % 253) as u8).collect()
    }

    fn table() -> Gpt {
        Gpt::parse(gpt_sectors(&[
            ("SBL1", 0x100, 0x1FF),
            ("UEFI", 0x4000, 0x4000 + 0x3000 - 1),
            ("Backwards", 0x9000, 0x8000),
        ]))
        .unwrap()
    }

    /// A phone that says whether it is unlocked and then takes `messages` messages.
    fn phone(unlocked: bool, messages: usize) -> ScriptedTransport {
        let mut phone = ScriptedTransport::default();
        phone.answer(security_status_answer(unlocked));
        for _ in 0..messages {
            phone.answer(OK);
        }
        phone
    }

    #[test]
    fn a_sector_message() {
        let mut app = flash_app(&[OK, b"NOKU", b""]);
        let data = pattern(0x400);
        app.flash_sectors(0x0102_0304, &data, 42).unwrap();
        // The answer is not looked at, and the count of sectors is rounded down.
        app.flash_sectors(1, &data[..0x3FF], 0).unwrap();
        app.flash_sectors(1, &[], 0).unwrap();
        assert!(matches!(
            app.flash_sectors(1, &data, 0),
            Err(Error::BadConnection(_))
        ));

        let sent = app.into_inner();
        let written = sent.written();
        let mut expected = b"NOKF\0\0\0\0\0\0\0\x01\x02\x03\x04\x00\x00\x00\x02\x2A".to_vec();
        expected.resize(0x40, 0);
        expected.extend(&data);
        assert_eq!(written[0], expected);
        assert_eq!(written[1].len(), 0x40 + 0x3FF);
        assert_eq!(&written[1][0x0F..0x13], [0, 0, 0, 1]);
        assert_eq!(written[2].len(), 0x40);
    }

    #[test]
    fn an_image_goes_out_in_messages_of_two_megabytes() {
        let image = pattern(2 * FLASH_BUFFER_SIZE + 0x1200);
        let mut seen = Vec::new();
        let mut progress = Progress::with_report(0x3000, |done, _| seen.push(done));

        let mut app = FlashApp::new(phone(true, 3)).unwrap();
        app.flash_raw_partition(
            &table(),
            "UEFI",
            Cursor::new(&image),
            Some(image.len() as u64),
            Some(&mut progress),
        )
        .unwrap();
        drop(progress);
        assert_eq!(seen, [0x1000, 0x2000, 0x3000]);

        let sent = app.into_inner();
        let written = sent.written();
        assert_eq!(written.len(), 4);
        assert_eq!(&written[0][..9], b"NOKXFR\0SS");
        let mut sent = Vec::new();
        for (index, message) in written[1..].iter().enumerate() {
            let sector = 0x4000 + index as u32 * 0x1000;
            assert_eq!(&message[0x0B..0x0F], sector.to_be_bytes());
            let sectors = (message.len() as u32 - 0x40) / 0x200;
            assert_eq!(&message[0x0F..0x13], sectors.to_be_bytes());
            // What the phone shows is the count before this message.
            assert_eq!(message[0x13], [0, 33, 66][index]);
            sent.extend_from_slice(&message[0x40..]);
        }
        assert_eq!(sent, image);
    }

    #[test]
    fn an_image_that_ends_with_a_full_message() {
        let image = pattern(FLASH_BUFFER_SIZE);
        let mut progress = Progress::new(0x1000);
        let mut app = FlashApp::new(phone(true, 1)).unwrap();
        app.flash_raw_partition(
            &table(),
            "UEFI",
            Cursor::new(&image),
            Some(image.len() as u64),
            Some(&mut progress),
        )
        .unwrap();
        // The read that finds the end is counted as well.
        assert_eq!((progress.done(), progress.percentage()), (0x2000, 200));
        assert_eq!(app.into_inner().written().len(), 2);
    }

    #[test]
    fn without_a_counter_the_phone_is_shown_nothing() {
        let image = pattern(0x600);
        let mut app = FlashApp::new(phone(true, 1)).unwrap();
        app.flash_raw_partition(&table(), "SBL1", Cursor::new(&image), None, None)
            .unwrap();
        let sent = app.into_inner();
        let written = sent.written();
        assert_eq!(&written[1][0x0B..0x14], [0, 0, 1, 0, 0, 0, 0, 3, 0]);

        // An empty image sends nothing.
        let mut app = FlashApp::new(phone(true, 0)).unwrap();
        app.flash_raw_partition(&table(), "SBL1", Cursor::new([]), Some(0), None)
            .unwrap();
        assert_eq!(app.into_inner().written().len(), 1);
    }

    #[test]
    fn a_compressed_image_is_unpacked() {
        let image = pattern(0x5000);
        let mut writer = CompressedPartitionWriter::new(Vec::new(), image.len() as u64).unwrap();
        std::io::Write::write_all(&mut writer, &image).unwrap();
        let compressed = writer.finish().unwrap();
        assert!(compressed.len() < image.len());

        let mut app = FlashApp::new(phone(true, 1)).unwrap();
        // The length of the compressed file says nothing and is not used.
        app.flash_raw_partition(
            &table(),
            "SBL1",
            Cursor::new(&compressed),
            Some(u64::MAX),
            None,
        )
        .unwrap();
        let sent = app.into_inner();
        let written = sent.written();
        assert_eq!(&written[1][0x40..], image);

        // One that unpacks to more than the partition holds is refused.
        let large = pattern(0x2_0200);
        let mut writer = CompressedPartitionWriter::new(Vec::new(), large.len() as u64).unwrap();
        std::io::Write::write_all(&mut writer, &large).unwrap();
        let compressed = writer.finish().unwrap();
        let mut app = FlashApp::new(phone(true, 0)).unwrap();
        assert!(matches!(
            app.flash_raw_partition(&table(), "SBL1", Cursor::new(&compressed), None, None),
            Err(Error::ImageTooLarge(name)) if name == "SBL1"
        ));
    }

    #[test]
    fn images_that_do_not_fit() {
        let table = table();
        let image = pattern(0x2_0200);

        // Known to be too large: refused before anything is written.
        let mut app = FlashApp::new(phone(true, 0)).unwrap();
        assert!(matches!(
            app.flash_raw_partition(
                &table,
                "SBL1",
                Cursor::new(&image),
                Some(image.len() as u64),
                None
            ),
            Err(Error::ImageTooLarge(_))
        ));
        assert_eq!(app.into_inner().written().len(), 1);

        // Of unknown length: the message that would cross the end is not sent.
        let mut app = FlashApp::new(phone(true, 0)).unwrap();
        assert!(matches!(
            app.flash_raw_partition(&table, "SBL1", Cursor::new(&image), None, None),
            Err(Error::ImageTooLarge(_))
        ));
        assert_eq!(app.into_inner().written().len(), 1);

        // Exactly as large as the partition.
        let mut app = FlashApp::new(phone(true, 1)).unwrap();
        app.flash_raw_partition(
            &table,
            "SBL1",
            Cursor::new(&image[..0x2_0000]),
            Some(0x2_0000),
            None,
        )
        .unwrap();

        // A partition that ends before it starts holds nothing.
        let mut app = FlashApp::new(phone(true, 0)).unwrap();
        assert!(matches!(
            app.flash_raw_partition(&table, "Backwards", Cursor::new(&image), None, None),
            Err(Error::ImageTooLarge(_))
        ));
    }

    #[test]
    fn partitions_are_found_by_their_exact_name() {
        let mut app = FlashApp::new(phone(true, 0)).unwrap();
        assert!(matches!(
            app.flash_raw_partition(&table(), "sbl1", Cursor::new([0u8; 0x200]), None, None),
            Err(Error::PartitionNotFound(name)) if name == "sbl1"
        ));
    }

    #[test]
    fn a_locked_phone_is_not_sent_any_data() {
        let mut app = FlashApp::new(phone(false, 0)).unwrap();
        assert!(matches!(
            app.flash_raw_partition(&table(), "SBL1", Cursor::new([0u8; 0x200]), None, None),
            Err(Error::BootloaderLocked)
        ));
        assert!(matches!(
            app.write_gpt(&mut table()),
            Err(Error::BootloaderLocked)
        ));
        // The security state was asked for once.
        assert_eq!(app.into_inner().written().len(), 1);
    }

    #[test]
    fn a_phone_that_does_not_tell_its_security_state_is_tried() {
        // No answer to the question, then one to the data.
        let mut phone = ScriptedTransport::default();
        phone.silence().answer(OK);
        let mut app = FlashApp::new(phone).unwrap();
        app.flash_raw_partition(&table(), "SBL1", Cursor::new([7u8; 0x200]), None, None)
            .unwrap();
        assert_eq!(app.into_inner().written().len(), 2);

        // A state that is cut off is an error.
        let mut app = flash_app(&[&param_answer(&[0, 1, 1])]);
        assert!(matches!(
            app.flash_raw_partition(&table(), "SBL1", Cursor::new([7u8; 0x200]), None, None),
            Err(Error::BadAnswer)
        ));
    }

    #[test]
    fn a_failed_message_stops_the_flash() {
        let image = pattern(2 * FLASH_BUFFER_SIZE);
        let mut app = FlashApp::new(phone(true, 1)).unwrap();
        assert!(matches!(
            app.flash_raw_partition(&table(), "UEFI", Cursor::new(&image), None, None),
            Err(Error::BadConnection(_))
        ));
        assert_eq!(app.into_inner().written().len(), 3);
    }

    #[test]
    fn the_partition_table_goes_to_sector_one() {
        let mut gpt = table();
        gpt.partitions[0].name = "SBL9".to_owned();
        let mut app = FlashApp::new(phone(true, 1)).unwrap();
        app.write_gpt(&mut gpt).unwrap();

        let sent = app.into_inner();
        let written = sent.written();
        assert_eq!(written[1].len(), 0x40 + 0x4200);
        assert_eq!(&written[1][0x0B..0x14], [0, 0, 0, 1, 0, 0, 0, 0x21, 0]);
        assert_eq!(&written[1][0x40..], gpt.buffer());
        // The rebuilt table carries the new name and its checksums.
        assert_eq!(&written[1][0x40 + 0x238..0x40 + 0x240], b"S\0B\0L\x009\0");
        assert_ne!(&written[1][0x40 + 0x10..0x40 + 0x14], [0; 4]);
    }

    #[test]
    fn a_table_with_sectors_in_front_of_its_header_is_refused() {
        let mut sectors = vec![0u8; 0x200];
        sectors.extend(gpt_sectors(&[("SBL1", 0x100, 0x1FF)]));
        let mut gpt = Gpt::parse(sectors).unwrap();
        let mut app = FlashApp::new(phone(true, 0)).unwrap();
        assert!(matches!(
            app.write_gpt(&mut gpt),
            Err(Error::InvalidArgument(_))
        ));
        assert_eq!(app.into_inner().written().len(), 1);
    }
}
