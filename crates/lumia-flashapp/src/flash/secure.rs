//! Flashing an FFU image: the messages of the secure flash command
//! (`NOKXFS`) and the loop that sends a whole image with them.

use std::io::{Read, SeekFrom};

use wpi_ffu::{Ffu, ImageSource};
use wpi_transport::Transport;

use super::{FfuProtocol, FlashApp, FlashOptions};
use crate::error::Error;
use crate::mode::{ModeChange, PhoneMode};
use crate::progress::Progress;
use crate::uefi::{check_flash_result, request};

/// The start of every secure flash message: the protocol, the progress to
/// show on the phone, and the header of the one subblock that follows.
fn secure_flash_request(
    size: usize,
    protocol: FfuProtocol,
    progress: u8,
    subblock_type: u32,
    subblock_length: usize,
) -> Result<Vec<u8>, Error> {
    let subblock_length = length_field(subblock_length)?;
    let mut request = request(b"NOKXFS", size);
    request[0x06..0x08].copy_from_slice(&protocol.mask().to_be_bytes());
    request[0x08] = progress;
    request[0x0B] = 1; // Number of subblocks.
    request[0x0C..0x10].copy_from_slice(&subblock_type.to_be_bytes());
    request[0x10..0x14].copy_from_slice(&subblock_length.to_be_bytes());
    Ok(request)
}

/// A length as it goes into a message.
fn length_field(length: usize) -> Result<u32, Error> {
    u32::try_from(length).map_err(|_| Error::InvalidArgument("too much data for one message"))
}

/// Reads until `buffer` is full or the data ends. The original asks the
/// stream once and takes what it gets, which is the same for files.
pub(super) fn read_full<R: Read>(reader: &mut R, buffer: &mut [u8]) -> Result<usize, Error> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(Error::Io(error)),
        }
    }
    Ok(filled)
}

/// The progress to show on the phone: the chunks sent as a percentage of
/// all chunks. Only the low byte goes into the message.
fn percentage(chunks_sent: u64, total_chunks: u64) -> u8 {
    if total_chunks == 0 {
        return 0;
    }
    (chunks_sent as f64 * 100.0 / total_chunks as f64) as i32 as u8
}

impl<T: Transport> FlashApp<T> {
    /// Sends the headers of an FFU image in one message of flash protocol
    /// version 1. `header` is the security, image and store header together.
    pub fn send_ffu_header_v1(
        &mut self,
        header: &[u8],
        options: FlashOptions,
    ) -> Result<(), Error> {
        let length = length_field(header.len())?;
        let mut request = secure_flash_request(
            header.len() + 0x20,
            FfuProtocol::SyncV1,
            0,
            0x0B,
            header.len() + 0x0C,
        )?;
        // Header type 0 at 0x14.
        request[0x18..0x1C].copy_from_slice(&length.to_be_bytes());
        request[0x1C] = options.bits();
        request[0x20..].copy_from_slice(header);

        let answer = self.uefi.execute(&request)?;
        check_flash_result(&answer)
    }

    /// Sends a part of the headers of an FFU image in a message of flash
    /// protocol version 2, which can split them over several messages.
    /// `total_header_length` is the length of all headers together and
    /// `offset` is where `header_part` starts in them.
    pub fn send_ffu_header_v2(
        &mut self,
        total_header_length: u32,
        offset: u32,
        header_part: &[u8],
        options: FlashOptions,
    ) -> Result<(), Error> {
        let length = length_field(header_part.len())?;
        let mut request = secure_flash_request(
            header_part.len() + 0x3C,
            FfuProtocol::SyncV2,
            0,
            0x21,
            header_part.len() + 0x28,
        )?;
        // Header type 0 at 0x14.
        request[0x18..0x1C].copy_from_slice(&total_header_length.to_be_bytes());
        request[0x1C] = options.bits();
        request[0x1D..0x21].copy_from_slice(&offset.to_be_bytes());
        request[0x21..0x25].copy_from_slice(&length.to_be_bytes());
        // No erase at 0x25.
        request[0x3C..].copy_from_slice(header_part);

        let answer = self.uefi.execute(&request)?;
        // A phone without version 2 answers with the bare "unknown command".
        if answer.len() == 4 {
            return Err(Error::Unsupported("version 2 of the flash protocol"));
        }
        check_flash_result(&answer)
    }

    /// Sends one chunk of the payload of an FFU image with flash protocol
    /// version 1. `progress` is the percentage that the phone shows.
    pub fn send_ffu_payload_v1(
        &mut self,
        chunk: &[u8],
        progress: u8,
        options: FlashOptions,
    ) -> Result<(), Error> {
        let length = length_field(chunk.len())?;
        let mut request = secure_flash_request(
            chunk.len() + 0x1C,
            FfuProtocol::SyncV1,
            progress,
            0x0C,
            chunk.len() + 0x08,
        )?;
        request[0x14..0x18].copy_from_slice(&length.to_be_bytes());
        request[0x18] = options.bits();
        request[0x1C..].copy_from_slice(chunk);

        let answer = self.uefi.execute(&request)?;
        check_flash_result(&answer)
    }

    /// Sends chunks of the payload of an FFU image with flash protocol
    /// version 2: as many whole chunks as fit in the write buffer of the
    /// phone. `progress` is the percentage that the phone shows.
    pub fn send_ffu_payload_v2(
        &mut self,
        payload: &[u8],
        progress: u8,
        options: FlashOptions,
    ) -> Result<(), Error> {
        let length = length_field(payload.len())?;
        let mut request = secure_flash_request(
            payload.len() + 0x20,
            FfuProtocol::SyncV2,
            progress,
            0x1B,
            payload.len() + 0x0C,
        )?;
        request[0x14..0x18].copy_from_slice(&length.to_be_bytes());
        request[0x18] = options.bits();
        request[0x20..].copy_from_slice(payload);

        let answer = self.uefi.execute(&request)?;
        check_flash_result(&answer)
    }

    /// Sends chunks of the payload of an FFU image with flash protocol
    /// version 3, which names the write descriptor that the chunks belong
    /// to and carries a CRC of them.
    ///
    /// Not verified against the original: there the request is 0x20 bytes
    /// too small for the payload at 0x40, so the function fails before it
    /// sends anything and nothing calls it. Here the request is 0x40 bytes
    /// longer than the payload, which is what its fields describe.
    pub fn send_ffu_payload_v3(
        &mut self,
        payload: &[u8],
        write_descriptor_index: u32,
        crc: u32,
        progress: u8,
        options: FlashOptions,
    ) -> Result<(), Error> {
        let length = length_field(payload.len())?;
        let mut request = secure_flash_request(
            payload.len() + 0x40,
            FfuProtocol::AsyncV3,
            progress,
            0x1D,
            payload.len() + 0x2C,
        )?;
        request[0x14..0x18].copy_from_slice(&length.to_be_bytes());
        request[0x18] = options.bits();
        request[0x19..0x1D].copy_from_slice(&write_descriptor_index.to_be_bytes());
        request[0x1D..0x21].copy_from_slice(&crc.to_be_bytes());
        request[0x40..].copy_from_slice(payload);

        let answer = self.uefi.execute(&request)?;
        check_flash_result(&answer)
    }

    /// Flashes a whole FFU image.
    ///
    /// Asks the phone which protocols it takes, sends the headers of the
    /// image in one message and then its payload: chunk by chunk with
    /// protocol version 1, or with version 2, when the phone has it, as
    /// much at a time as its write buffer holds. `options` go with the
    /// headers. `progress` counts chunks of the payload. With
    /// `reset_afterwards` the phone is restarted at the end and the mode to
    /// wait for is returned; a restart command that cannot be sent is taken
    /// for a phone that is restarting already.
    ///
    /// An image that was only downloaded in part is refused before anything
    /// is sent.
    pub fn flash_ffu<S: ImageSource>(
        &mut self,
        ffu: Ffu<S>,
        reset_afterwards: bool,
        options: FlashOptions,
        mut progress: Option<&mut Progress<'_>>,
    ) -> Result<Option<ModeChange>, Error> {
        if ffu.is_partial() {
            return Err(Error::PartialFfu);
        }

        let info = self.read_phone_info(true)?;
        let mask = info.secure_ffu_supported_protocol_mask;
        if mask & (FfuProtocol::SyncV1.mask() | FfuProtocol::SyncV2.mask()) == 0 {
            return Err(Error::Unsupported(
                "flashing an FFU image with the synchronous protocol version 1 or 2",
            ));
        }
        let use_v2 = mask & FfuProtocol::SyncV2.mask() != 0;
        let write_buffer_size = u64::from(info.write_buffer_size);
        if use_v2 && write_buffer_size == 0 {
            // The original would send empty messages without end.
            return Err(Error::BadAnswer);
        }

        let chunk_size = ffu.chunk_size();
        let total_chunks = ffu.total_chunk_count();
        let header_size = ffu.header_size();
        let mut source = ffu.into_source();
        let length = source.seek(SeekFrom::End(0))?;
        source.seek(SeekFrom::Start(0))?;

        let too_large = Error::InvalidArgument("the image has parts that do not fit in memory");
        let mut header = vec![0; usize::try_from(header_size).map_err(|_| too_large)?];
        source.read_exact(&mut header)?;
        self.send_ffu_header_v1(&header, options)?;
        drop(header);

        let mut position = header_size;
        let mut chunks_sent = 0u64;
        let mut payload = Vec::new();
        while position < length {
            let (size, chunks) = if use_v2 {
                let size = write_buffer_size.min(length - position);
                (size, size / chunk_size)
            } else {
                (chunk_size, 1)
            };
            let too_large = Error::InvalidArgument("the image has parts that do not fit in memory");
            payload.resize(usize::try_from(size).map_err(|_| too_large)?, 0);
            read_full(&mut source, &mut payload)?;

            chunks_sent += chunks;
            let shown = percentage(chunks_sent, total_chunks);
            if use_v2 {
                self.send_ffu_payload_v2(&payload, shown, FlashOptions::NONE)?;
            } else {
                self.send_ffu_payload_v1(&payload, shown, FlashOptions::NONE)?;
            }
            position += size;

            if let Some(progress) = progress.as_deref_mut() {
                progress.advance(chunks);
            }
        }

        if !reset_afterwards {
            return Ok(None);
        }
        // A phone that is restarting on its own does not take the command.
        let _ = self.uefi.send(b"NOKR");
        Ok(Some(ModeChange::Reconnect(PhoneMode::Restart)))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Seek};

    use wpi_transport::testing::ScriptedTransport;

    use super::*;
    use crate::error::FlashError;
    use crate::flash::testing::{OK, flash_app, info_answer, synthetic_ffu};

    #[test]
    fn header_and_payload_messages() {
        let mut app = flash_app(&[OK; 5]);
        app.send_ffu_header_v1(&[0xA1, 0xA2, 0xA3], FlashOptions::SKIP_WRITE)
            .unwrap();
        app.send_ffu_header_v2(
            0x0102_0304,
            0x0A0B_0C0D,
            &[0xB1, 0xB2],
            FlashOptions::SKIP_SIGNATURE_CHECK,
        )
        .unwrap();
        app.send_ffu_payload_v1(&[0xC1, 0xC2], 50, FlashOptions::NONE)
            .unwrap();
        app.send_ffu_payload_v2(&[0xD1], 99, FlashOptions::SKIP_HASH_CHECK)
            .unwrap();
        app.send_ffu_payload_v3(&[0xE1, 0xE2], 0x0000_0102, 0xCAFE_F00D, 7, FlashOptions(1))
            .unwrap();

        let sent = app.into_inner();
        let written = sent.written();
        let mut header_v1 = b"NOKXFS\x00\x01\x00\0\0\x01\x00\x00\x00\x0B\x00\x00\x00\x0F".to_vec();
        header_v1.extend(b"\0\0\0\0\x00\x00\x00\x03\x01\0\0\0\xA1\xA2\xA3");
        assert_eq!(written[0], header_v1);

        let mut header_v2 = b"NOKXFS\x00\x04\x00\0\0\x01\x00\x00\x00\x21\x00\x00\x00\x2A".to_vec();
        header_v2.extend(b"\0\0\0\0\x01\x02\x03\x04\x08\x0A\x0B\x0C\x0D\x00\x00\x00\x02\0");
        header_v2.resize(0x3C, 0);
        header_v2.extend([0xB1, 0xB2]);
        assert_eq!(written[1], header_v2);

        let mut payload_v1 = b"NOKXFS\x00\x01\x32\0\0\x01\x00\x00\x00\x0C\x00\x00\x00\x0A".to_vec();
        payload_v1.extend(b"\x00\x00\x00\x02\x00\0\0\0\xC1\xC2");
        assert_eq!(written[2], payload_v1);

        let mut payload_v2 = b"NOKXFS\x00\x04\x63\0\0\x01\x00\x00\x00\x1B\x00\x00\x00\x0D".to_vec();
        payload_v2.extend(b"\x00\x00\x00\x01\x02\0\0\0\0\0\0\0\xD1");
        assert_eq!(written[3], payload_v2);

        let mut payload_v3 = b"NOKXFS\x00\x10\x07\0\0\x01\x00\x00\x00\x1D\x00\x00\x00\x2E".to_vec();
        payload_v3.extend(b"\x00\x00\x00\x02\x01\x00\x00\x01\x02\xCA\xFE\xF0\x0D");
        payload_v3.resize(0x40, 0);
        payload_v3.extend([0xE1, 0xE2]);
        assert_eq!(written[4], payload_v3);
    }

    #[test]
    fn answers_to_a_flash_message() {
        let mut app = flash_app(&[b"NOKXFS\x10\x03", b"NOKU", b"NOKXFS\0", b"NOKU", b"NOKXFS"]);
        assert!(matches!(
            app.send_ffu_header_v1(&[1], FlashOptions::NONE),
            Err(Error::Flash(FlashError { code: 0x1003 }))
        ));
        assert!(matches!(
            app.send_ffu_header_v2(1, 0, &[1], FlashOptions::NONE),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            app.send_ffu_payload_v1(&[1], 0, FlashOptions::NONE),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(
            app.send_ffu_payload_v2(&[1], 0, FlashOptions::NONE),
            Err(Error::NotSupported)
        ));
        assert!(matches!(
            app.send_ffu_payload_v3(&[1], 0, 0, 0, FlashOptions::NONE),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(
            app.send_ffu_payload_v1(&[1], 0, FlashOptions::NONE),
            Err(Error::BadConnection(_))
        ));
    }

    #[test]
    fn the_percentage_is_rounded_down_and_cut_to_a_byte() {
        assert_eq!(percentage(1, 3), 33);
        assert_eq!(percentage(2, 3), 66);
        assert_eq!(percentage(3, 3), 100);
        assert_eq!(percentage(3, 0), 0);
        // More chunks than the image says it has.
        assert_eq!(percentage(3, 1), 300u32 as u8);
    }

    /// Protocol mask and write buffer size of a phone, and the answers to
    /// what follows the three questions of the extended information.
    fn phone(mask: u16, write_buffer: u32, answers: usize) -> ScriptedTransport {
        let mut phone = ScriptedTransport::default();
        phone.answer(info_answer(mask, write_buffer, false));
        phone.silence().silence(); // FVER and RRKH
        for _ in 0..answers {
            phone.answer(OK);
        }
        phone
    }

    #[test]
    fn version_1_sends_one_chunk_in_a_message() {
        let (image, chunk) = synthetic_ffu(3);
        let ffu = Ffu::new(Cursor::new(image.clone())).unwrap();
        let header_size = ffu.header_size() as usize;
        let mut seen = Vec::new();
        let mut progress = Progress::with_report(5, |done, total| seen.push((done, total)));

        let mut app = FlashApp::new(phone(1, 0, 6)).unwrap();
        let change = app
            .flash_ffu(ffu, true, FlashOptions::SKIP_ID_CHECK, Some(&mut progress))
            .unwrap();
        assert_eq!(change, Some(ModeChange::Reconnect(PhoneMode::Restart)));
        drop(progress);
        assert_eq!(seen, [(1, 5), (2, 5), (3, 5), (4, 5), (5, 5)]);

        let sent = app.into_inner();
        let written = sent.written();
        assert_eq!(written.len(), 3 + 1 + 5 + 1);
        assert_eq!(written[3].len(), header_size + 0x20);
        assert_eq!(written[3][0x1C], 4);
        assert_eq!(&written[3][0x20..], &image[..header_size]);
        for (index, message) in written[4..9].iter().enumerate() {
            assert_eq!(&message[6..8], [0, 1]);
            assert_eq!(message[8], ((index + 1) * 20) as u8);
            assert_eq!(message[0x18], 0);
            let start = header_size + index * chunk;
            assert_eq!(&message[0x1C..], &image[start..start + chunk]);
        }
        assert_eq!(written[9], b"NOKR");
    }

    #[test]
    fn version_2_fills_the_write_buffer() {
        let (image, chunk) = synthetic_ffu(3);
        let ffu = Ffu::new(Cursor::new(image.clone())).unwrap();
        let header_size = ffu.header_size() as usize;
        let mut progress = Progress::new(5);

        // Two chunks fit in the write buffer; the fifth goes alone.
        let mut app = FlashApp::new(phone(5, 2 * chunk as u32, 4)).unwrap();
        let change = app
            .flash_ffu(ffu, false, FlashOptions::NONE, Some(&mut progress))
            .unwrap();
        assert_eq!(change, None);
        assert_eq!(progress.done(), 5);

        let sent = app.into_inner();
        let written = sent.written();
        assert_eq!(written.len(), 3 + 1 + 3);
        assert_eq!(&written[3][6..8], [0, 1]);
        let sizes: Vec<usize> = written[4..].iter().map(|m| m.len() - 0x20).collect();
        assert_eq!(sizes, [2 * chunk, 2 * chunk, chunk]);
        let shown: Vec<u8> = written[4..].iter().map(|m| m[8]).collect();
        assert_eq!(shown, [40, 80, 100]);
        let mut sent = Vec::new();
        for message in &written[4..] {
            assert_eq!(&message[6..8], [0, 4]);
            sent.extend_from_slice(&message[0x20..]);
        }
        assert_eq!(sent, image[header_size..]);
    }

    #[test]
    fn a_write_buffer_that_holds_no_whole_chunk() {
        let (image, chunk) = synthetic_ffu(0);
        let ffu = Ffu::new(Cursor::new(image)).unwrap();
        let mut progress = Progress::new(2);

        // One and a half chunks at a time: the count of chunks falls behind.
        let mut app = FlashApp::new(phone(4, chunk as u32 * 3 / 2, 3)).unwrap();
        app.flash_ffu(ffu, false, FlashOptions::NONE, Some(&mut progress))
            .unwrap();
        assert_eq!(progress.done(), 1);
        let sent = app.into_inner();
        let written = sent.written();
        let shown: Vec<u8> = written[4..].iter().map(|m| m[8]).collect();
        assert_eq!(shown, [50, 50]);
    }

    #[test]
    fn a_flash_stops_at_the_first_error() {
        let (image, _) = synthetic_ffu(3);

        let mut refusing = phone(1, 0, 2);
        refusing.answer(*b"NOKXFS\x10\x03");
        let mut app = FlashApp::new(refusing).unwrap();
        let ffu = Ffu::new(Cursor::new(image.clone())).unwrap();
        assert!(matches!(
            app.flash_ffu(ffu, true, FlashOptions::NONE, None),
            Err(Error::Flash(FlashError { code: 0x1003 }))
        ));
        // Header, two chunks, and no restart.
        assert_eq!(app.into_inner().written().len(), 3 + 3);

        // A phone that goes silent in the middle.
        let mut app = FlashApp::new(phone(1, 0, 1)).unwrap();
        let ffu = Ffu::new(Cursor::new(image)).unwrap();
        assert!(matches!(
            app.flash_ffu(ffu, true, FlashOptions::NONE, None),
            Err(Error::BadConnection(_))
        ));
    }

    #[test]
    fn phones_that_cannot_take_the_image() {
        let (image, _) = synthetic_ffu(0);
        let open = || Ffu::new(Cursor::new(image.clone())).unwrap();

        // Only asynchronous protocols.
        let mut app = FlashApp::new(phone(0x1A, 0x1000, 0)).unwrap();
        assert!(matches!(
            app.flash_ffu(open(), true, FlashOptions::NONE, None),
            Err(Error::Unsupported(_))
        ));
        assert_eq!(app.into_inner().written().len(), 3);

        // Version 2 without a write buffer.
        let mut app = FlashApp::new(phone(4, 0, 0)).unwrap();
        assert!(matches!(
            app.flash_ffu(open(), true, FlashOptions::NONE, None),
            Err(Error::BadAnswer)
        ));
        assert_eq!(app.into_inner().written().len(), 3);

        // No answer to the first question.
        let mut app = FlashApp::new(ScriptedTransport::default()).unwrap();
        assert!(matches!(
            app.flash_ffu(open(), true, FlashOptions::NONE, None),
            Err(Error::BadConnection(_))
        ));
        assert_eq!(app.into_inner().written().len(), 1);
    }

    #[test]
    fn the_restart_may_fail_to_send() {
        let (image, _) = synthetic_ffu(0);
        let ffu = Ffu::new(Cursor::new(image)).unwrap();
        let mut phone = phone(1, 0, 3);
        // Three questions, the header and two chunks get through.
        phone.disconnect_after_writes(6);
        let mut app = FlashApp::new(phone).unwrap();
        assert_eq!(
            app.flash_ffu(ffu, true, FlashOptions::NONE, None).unwrap(),
            Some(ModeChange::Reconnect(PhoneMode::Restart))
        );
    }

    /// A source that says it lacks parts of the image.
    struct Partial(Cursor<Vec<u8>>);

    impl Read for Partial {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(buffer)
        }
    }

    impl Seek for Partial {
        fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(position)
        }
    }

    impl ImageSource for Partial {
        fn is_partial(&self) -> bool {
            true
        }
    }

    #[test]
    fn a_partial_image_is_refused_before_anything_is_sent() {
        let (image, _) = synthetic_ffu(0);
        let ffu = Ffu::new(Partial(Cursor::new(image))).unwrap();
        let mut app = FlashApp::new(ScriptedTransport::default()).unwrap();
        assert!(matches!(
            app.flash_ffu(ffu, true, FlashOptions::NONE, None),
            Err(Error::PartialFfu)
        ));
        assert!(app.into_inner().written().is_empty());
    }
}
