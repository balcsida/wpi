//! Starting an image from the memory of the phone.
//!
//! The original doesn't have this. It was taken from what Microsoft's own
//! library sends.

use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;

use wpi_bytes::le;
use wpi_transport::Transport;

use crate::{Error, PACKET_SIZE, SimpleIo, SioOpcode};

/// The first bytes of a WIM file.
const WIM_SIGNATURE: &[u8] = b"MSWIM\0\0\0";

/// Size of the transfers that the image goes out in.
const TRANSFER_SIZE: usize = 0x10_0000;

/// The same for the one platform that takes no larger ones.
const SMALL_TRANSFER_SIZE: usize = 16_376;
const SMALL_TRANSFER_PLATFORM: &str = "Nokia.MSM8960.P4301";

/// How long the phone may take for one of them.
const WRITE_TIMEOUT: Duration = Duration::from_secs(1);

/// How long the phone may take to say whether it starts the image.
const STATUS_TIMEOUT: Duration = Duration::from_secs(15);

impl<T: Transport> SimpleIo<T> {
    /// Starts an image from the memory of the phone and not from its disk.
    ///
    /// The boot loaders that I know take one signed file that has both a RAM
    /// disk and a WIM image in it. Before a plain WIM file `ram_disk` goes
    /// out, for which Microsoft's library has the `boot.sdi` of Windows.
    /// Those boot loaders refuse that.
    pub fn boot_wim<S: Read + Seek>(&mut self, mut image: S, ram_disk: &[u8]) -> Result<(), Error> {
        let length = image.seek(SeekFrom::End(0))?;
        image.rewind()?;
        let mut start = Vec::new();
        image
            .by_ref()
            .take(WIM_SIGNATURE.len() as u64)
            .read_to_end(&mut start)?;
        image.rewind()?;
        let ram_disk = if start == WIM_SIGNATURE {
            ram_disk
        } else {
            &[]
        };
        let number = |length: u64| {
            u32::try_from(length)
                .map_err(|_| Error::InvalidArgument("the image has to be smaller than 4 GB"))
        };
        let (ram_disk_length, length) = (number(ram_disk.len() as u64)?, number(length)?);

        let phone = self.get_ready()?;
        let transfer_size = if phone.friendly_name.contains(SMALL_TRANSFER_PLATFORM) {
            SMALL_TRANSFER_SIZE
        } else {
            TRANSFER_SIZE
        };
        let mut request = [0u8; 12];
        request[..4].copy_from_slice(&ram_disk_length.to_le_bytes());
        request[4..8].copy_from_slice(&length.to_le_bytes());
        request[8..].copy_from_slice(&(transfer_size as u32).to_le_bytes());

        self.transport
            .set_timeout(WRITE_TIMEOUT)
            .map_err(Error::BadConnection)?;
        let sent = self.send_image(&request, ram_disk, image, transfer_size);
        if !matches!(sent, Ok(()) | Err(Error::BadConnection(_))) {
            return sent;
        }

        // A phone that refuses the image takes no more of it, and its status
        // says more than the transfer that failed.
        self.transport
            .set_timeouts(Some(STATUS_TIMEOUT), None)
            .map_err(Error::BadConnection)?;
        let answer = match self.read(4) {
            Ok(answer) => answer,
            Err(error) => return Err(sent.err().unwrap_or(error)),
        };
        match le::read_i32(&answer, 0) {
            Ok(0..) => Ok(()),
            Ok(status) => Err(Error::Status {
                operation: "start the image",
                status,
            }),
            Err(_) => Err(Error::BadAnswer),
        }
    }

    fn send_image(
        &mut self,
        request: &[u8],
        ram_disk: &[u8],
        mut image: impl Read,
        transfer_size: usize,
    ) -> Result<(), Error> {
        self.command(SioOpcode::Wim)?;
        self.write(request)?;
        for part in ram_disk.chunks(transfer_size) {
            self.write_part(part)?;
        }
        let mut part = Vec::with_capacity(transfer_size);
        loop {
            part.clear();
            image
                .by_ref()
                .take(transfer_size as u64)
                .read_to_end(&mut part)?;
            if part.is_empty() {
                return Ok(());
            }
            self.write_part(&part)?;
        }
    }

    /// Sends a transfer so that the phone sees its end.
    fn write_part(&mut self, part: &[u8]) -> Result<(), Error> {
        self.write(part)?;
        if part.len().is_multiple_of(PACKET_SIZE) {
            self.write(&[])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use wpi_transport::TransportError;
    use wpi_transport::testing::{Event, ScriptedTransport};

    use super::*;

    /// A phone at the start of its boot loader with this name, and what it
    /// answers after the image.
    fn phone(name: &str, status: Option<i32>) -> ScriptedTransport {
        let mut id = vec![0u8; 40];
        id.push(u8::try_from(name.len()).unwrap());
        id.extend_from_slice(name.as_bytes());
        let mut phone = ScriptedTransport::new([id]);
        if let Some(status) = status {
            phone.answer(status.to_le_bytes());
        }
        phone
    }

    fn boot(phone: &mut ScriptedTransport, image: &[u8], ram_disk: &[u8]) -> Result<(), Error> {
        SimpleIo::new(phone)
            .unwrap()
            .boot_wim(Cursor::new(image), ram_disk)
    }

    fn request(ram_disk: u32, image: u32, transfer: u32) -> Vec<u8> {
        [ram_disk, image, transfer].map(u32::to_le_bytes).concat()
    }

    #[test]
    fn a_signed_image_goes_out_alone() {
        // Two transfers: a full one and three bytes.
        let image: Vec<u8> = (0..TRANSFER_SIZE + 3).map(|at| at as u8).collect();
        let mut phone = phone("Nokia.MSM8974.P6180", Some(0));
        boot(&mut phone, &image, b"not wanted").unwrap();
        assert_eq!(
            phone.written(),
            [
                &[1][..],
                &[16],
                &request(0, 0x10_0003, 0x10_0000),
                &image[..TRANSFER_SIZE],
                // The phone would not see the end of a full packet.
                &[],
                &image[TRANSFER_SIZE..],
            ]
        );
        assert_eq!(phone.unread(), 0);
        let limits = |event: &&Event| matches!(event, Event::SetTimeouts(..));
        assert_eq!(
            phone.events().iter().rfind(limits),
            Some(&Event::SetTimeouts(Some(Duration::from_secs(15)), None))
        );
    }

    #[test]
    fn a_plain_wim_file_has_the_ram_disk_before_it() {
        let image = b"MSWIM\0\0\0 and more";
        let mut phone = phone("Nokia.MSM8974.P6180", Some(1));
        boot(&mut phone, image, &[7; 512]).unwrap();
        assert_eq!(
            phone.written(),
            [
                &[1][..],
                &[16],
                &request(512, 17, 0x10_0000),
                &[7; 512],
                &[],
                image,
            ]
        );
    }

    #[test]
    fn one_platform_takes_only_small_transfers() {
        let image = [9; 16_380];
        let mut phone = phone("Nokia.MSM8960.P4301.1.2", Some(0));
        boot(&mut phone, &image, &[]).unwrap();
        assert_eq!(
            phone.written()[2..],
            [&request(0, 16_380, 16_376)[..], &[9; 16_376], &[9; 4]]
        );
    }

    #[test]
    fn the_phone_says_that_it_does_not_start_the_image() {
        let status = 0x8000_0004u32.cast_signed();
        let refused = |phone: &mut ScriptedTransport| match boot(phone, &[1; 100], &[]) {
            Err(error @ Error::Status { .. }) => error.to_string(),
            other => panic!("{other:?}"),
        };
        let expected = "the phone could not start the image, its status is 0x80000004";
        assert_eq!(refused(&mut phone("A", Some(status))), expected);

        // It takes no more of the image, but the status says why.
        let mut broken = phone("A", Some(status));
        broken.disconnect_after_writes(3);
        assert_eq!(refused(&mut broken), expected);

        // Without a status the transfer that failed is the answer.
        let mut broken = phone("A", None);
        broken.disconnect_after_writes(3);
        assert!(matches!(
            boot(&mut broken, &[1; 100], &[]),
            Err(Error::BadConnection(TransportError::Disconnected))
        ));
        assert!(matches!(
            boot(&mut phone("A", None), &[1; 100], &[]),
            Err(Error::BadConnection(TransportError::Timeout))
        ));
    }
}
