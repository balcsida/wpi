//! Loading the manufacturing operating system (MMOS) into the memory of
//! the phone and starting it.

use std::io::Read;

use wpi_transport::Transport;

use super::FlashApp;
use crate::error::Error;
use crate::mode::ModeChange;
use crate::progress::Progress;
use crate::uefi::{check_flash_result, request};

impl<T: Transport> FlashApp<T> {
    /// Sends a part of an MMOS image (`NOKXFL`).
    ///
    /// `total_length` is the length of the whole image and `offset` is
    /// where `part` starts in it. With `skip_mmos_support_check` the phone
    /// is told not to check whether it may load the image.
    pub fn load_mmos_binary(
        &mut self,
        total_length: u32,
        offset: u32,
        skip_mmos_support_check: bool,
        part: &[u8],
    ) -> Result<(), Error> {
        let too_long = |_| Error::InvalidArgument("too much data for one message");
        let length = u32::try_from(part.len()).map_err(too_long)?;
        let subblock_length = u32::try_from(part.len() + 0x10).map_err(too_long)?;

        let mut request = request(b"NOKXFL", part.len() + 0x20);
        request[0x07] = 1; // Number of subblocks.
        request[0x08..0x0C].copy_from_slice(&0x1Eu32.to_be_bytes()); // "Load MMOS binary".
        request[0x0C..0x10].copy_from_slice(&subblock_length.to_be_bytes());
        request[0x10..0x14].copy_from_slice(&total_length.to_be_bytes());
        request[0x14..0x18].copy_from_slice(&offset.to_be_bytes());
        request[0x18] = u8::from(skip_mmos_support_check);
        request[0x1C..0x20].copy_from_slice(&length.to_be_bytes());
        request[0x20..].copy_from_slice(part);

        let answer = self.uefi.execute(&request)?;
        check_flash_result(&answer)
    }

    /// Loads an MMOS image of `length` bytes into the phone and starts it.
    ///
    /// Asks the phone whether it can do this, sends the image in parts as
    /// large as the write buffer of the phone, switches to MMOS and
    /// restarts the phone. `progress` counts the parts, each before it is
    /// sent. A restart command that cannot be sent is taken for a phone
    /// that is restarting already.
    pub fn flash_mmos<R: Read>(
        &mut self,
        mut image: R,
        length: u32,
        mut progress: Option<&mut Progress<'_>>,
    ) -> Result<ModeChange, Error> {
        let info = self.read_phone_info(true)?;
        if !info.mmos_over_usb_supported {
            return Err(Error::Unsupported(
                "loading the manufacturing operating system over USB",
            ));
        }
        if info.write_buffer_size == 0 {
            // Without a buffer there is no size for the parts.
            return Err(Error::BadAnswer);
        }

        let mut offset = 0u32;
        let mut part = Vec::new();
        while offset < length {
            if let Some(progress) = progress.as_deref_mut() {
                progress.advance(1);
            }
            let size = info.write_buffer_size.min(length - offset);
            part.resize(size as usize, 0);
            image.read_exact(&mut part)?;
            self.load_mmos_binary(length, offset, false, &part)?;
            offset += size;
        }

        let change = self.uefi.switch_to_mmos()?;
        // A phone that is restarting on its own does not take the command.
        let _ = self.uefi.send(b"NOKR");
        Ok(change)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use wpi_transport::testing::ScriptedTransport;

    use super::*;
    use crate::error::FlashError;
    use crate::flash::testing::{OK, flash_app, info_answer};
    use crate::mode::PhoneMode;

    #[test]
    fn a_part_of_the_image() {
        let mut app = flash_app(&[OK, OK, b"NOKXFL\0\x12", b"NOKXFL\0", b"NOKU"]);
        app.load_mmos_binary(0x0102_0304, 0x0A0B_0C0D, false, &[0xAA, 0xBB, 0xCC])
            .unwrap();
        app.load_mmos_binary(3, 0, true, &[]).unwrap();
        assert!(matches!(
            app.load_mmos_binary(1, 0, false, &[1]),
            Err(Error::Flash(FlashError { code: 0x12 }))
        ));
        assert!(matches!(
            app.load_mmos_binary(1, 0, false, &[1]),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(
            app.load_mmos_binary(1, 0, false, &[1]),
            Err(Error::NotSupported)
        ));
        assert!(matches!(
            app.load_mmos_binary(1, 0, false, &[1]),
            Err(Error::BadConnection(_))
        ));

        let sent = app.into_inner();
        let written = sent.written();
        let mut expected = b"NOKXFL\0\x01\x00\x00\x00\x1E\x00\x00\x00\x13".to_vec();
        expected.extend(b"\x01\x02\x03\x04\x0A\x0B\x0C\x0D\0\0\0\0\x00\x00\x00\x03\xAA\xBB\xCC");
        assert_eq!(written[0], expected);
        assert_eq!(written[1].len(), 0x20);
        assert_eq!(written[1][0x18], 1);
    }

    fn phone(write_buffer: u32, mmos: bool, parts: usize) -> ScriptedTransport {
        let mut phone = ScriptedTransport::default();
        phone.answer(info_answer(1, write_buffer, mmos));
        phone.silence().silence(); // FVER and RRKH
        for _ in 0..parts {
            phone.answer(OK);
        }
        phone
    }

    #[test]
    fn the_image_goes_out_in_parts_of_the_write_buffer() {
        let image: Vec<u8> = (0..0x2800u32).map(|index| (index % 249) as u8).collect();
        let mut seen = Vec::new();
        let mut progress = Progress::with_report(3, |done, _| seen.push(done));

        let mut phone = phone(0x1000, true, 3);
        phone.answer(*b"NOKXCB\0\0");
        let mut app = FlashApp::new(phone).unwrap();
        let change = app
            .flash_mmos(Cursor::new(&image), 0x2800, Some(&mut progress))
            .unwrap();
        assert_eq!(change, ModeChange::Reconnect(PhoneMode::Mmos));
        drop(progress);
        assert_eq!(seen, [1, 2, 3]);

        let sent = app.into_inner();
        let written = sent.written();
        assert_eq!(written.len(), 3 + 3 + 2);
        let mut sent = Vec::new();
        for (index, message) in written[3..6].iter().enumerate() {
            assert_eq!(&message[0x10..0x14], 0x2800u32.to_be_bytes());
            assert_eq!(&message[0x14..0x18], (index as u32 * 0x1000).to_be_bytes());
            assert_eq!(message[0x18], 0);
            sent.extend_from_slice(&message[0x20..]);
        }
        assert_eq!(written[5].len(), 0x20 + 0x800);
        assert_eq!(sent, image);
        assert_eq!(written[6], b"NOKXCBA");
        assert_eq!(written[7], b"NOKR");
    }

    #[test]
    fn an_image_of_whole_parts_has_no_rest() {
        let image = vec![0x5A; 0x2000];
        let mut phone = phone(0x1000, true, 2);
        phone.answer(*b"NOKXCB\0\0");
        let mut app = FlashApp::new(phone).unwrap();
        app.flash_mmos(Cursor::new(&image), 0x2000, None).unwrap();
        assert_eq!(app.into_inner().written().len(), 3 + 2 + 2);
    }

    #[test]
    fn phones_that_cannot_load_it() {
        let image = vec![0x5A; 0x100];

        let mut app = FlashApp::new(phone(0x1000, false, 0)).unwrap();
        assert!(matches!(
            app.flash_mmos(Cursor::new(&image), 0x100, None),
            Err(Error::Unsupported(_))
        ));
        assert_eq!(app.into_inner().written().len(), 3);

        let mut app = FlashApp::new(phone(0, true, 0)).unwrap();
        assert!(matches!(
            app.flash_mmos(Cursor::new(&image), 0x100, None),
            Err(Error::BadAnswer)
        ));

        // The switch is refused: no restart.
        let mut refusing = phone(0x1000, true, 1);
        refusing.answer(*b"NOKXCB\0\x05");
        let mut app = FlashApp::new(refusing).unwrap();
        assert!(matches!(
            app.flash_mmos(Cursor::new(&image), 0x100, None),
            Err(Error::Refused { code: 5, .. })
        ));
        assert_eq!(app.into_inner().written().len(), 3 + 1 + 1);

        // An image that is shorter than it is said to be.
        let mut app = FlashApp::new(phone(0x1000, true, 0)).unwrap();
        assert!(matches!(
            app.flash_mmos(Cursor::new(&image), 0x200, None),
            Err(Error::Io(_))
        ));
        assert_eq!(app.into_inner().written().len(), 3);
    }
}
