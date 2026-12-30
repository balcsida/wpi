//! Writing to the storage of the phone: plain sectors (`NOKF`), and FFU
//! images through the secure flash messages (`NOKXFS`).
//!
//! A secure flash message is a header of 0x14 bytes and one sub-block: its
//! own fields first, then the data. The phone answers each message with a
//! result code.

use std::io::SeekFrom;

use wpi_bytes::be;
use wpi_ffu::{Ffu, ImageSource};
use wpi_transport::Transport;

use crate::{Error, FfuProtocol, NextMode, Ufp, request};

/// Size of a sector in a `NOKF` message.
const SECTOR_SIZE: usize = 0x200;

/// Where the sub-block of a secure flash message starts.
const SUBBLOCK_AT: usize = 0x14;

/// How [`Ufp::flash_ffu`] goes about its work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashOptions {
    /// The options byte of the header message: a combination of
    /// [`FlashOptions::SKIP_WRITE`] and the constants next to it.
    pub header_options: u8,
    /// Whether the phone is restarted when the image is written.
    pub reset_afterwards: bool,
}

impl FlashOptions {
    /// Header option: check the image, write nothing.
    pub const SKIP_WRITE: u8 = 1;
    /// Header option: do not check the hashes of the chunks.
    pub const SKIP_HASH_CHECK: u8 = 2;
    /// Header option: do not check that the image is for this platform.
    pub const SKIP_ID_CHECK: u8 = 4;
    /// Header option: do not check the signature of the image. Only an
    /// unlocked flashing application accepts this.
    pub const SKIP_SIGNATURE_CHECK: u8 = 8;
}

impl Default for FlashOptions {
    /// No header options, and a restart at the end.
    fn default() -> Self {
        Self {
            header_options: 0,
            reset_afterwards: true,
        }
    }
}

/// The result code of an answer. Anything but zero is an error.
pub(crate) fn check_status(answer: &[u8]) -> Result<(), Error> {
    match be::read_u16(answer, 6) {
        Ok(0) => Ok(()),
        Ok(code) => Err(Error::Rejected { code }),
        Err(_) => Err(Error::BadAnswer("the answer ends before its result code")),
    }
}

fn length_field(length: usize) -> Result<[u8; 4], Error> {
    u32::try_from(length)
        .map(u32::to_be_bytes)
        .map_err(|_| Error::InvalidArgument("too much data for one message"))
}

/// A secure flash message with one sub-block. `fields` is the size of the
/// part of the sub-block that precedes the data; it is left zero here.
fn flash_message(
    protocol: u16,
    progress: u8,
    subblock_type: u32,
    fields: usize,
    data: &[u8],
) -> Result<Vec<u8>, Error> {
    let data_at = SUBBLOCK_AT + fields;
    let mut message = request(b"NOKXFS", data_at + data.len());
    message[0x06..0x08].copy_from_slice(&protocol.to_be_bytes());
    message[0x08] = progress;
    // One sub-block.
    message[0x0B] = 1;
    message[0x0C..0x10].copy_from_slice(&subblock_type.to_be_bytes());
    message[0x10..0x14].copy_from_slice(&length_field(fields + data.len())?);
    message[data_at..].copy_from_slice(data);
    Ok(message)
}

impl<T: Transport> Ufp<T> {
    fn flash(&mut self, message: &[u8]) -> Result<(), Error> {
        check_status(&self.ask(message)?)
    }

    /// Writes whole sectors of 512 bytes at `start_sector` (`NOKF`).
    ///
    /// `target_device` is 0 for the internal storage and 1 for the SD card.
    /// `progress` is a percentage for the screen of the phone.
    ///
    /// The original sends data that is not a whole number of sectors with a
    /// sector count that leaves the rest out; here that is refused. The
    /// original also carries on when the phone does not answer; here that is
    /// [`Error::NoAnswer`]. What the answer says is not looked at.
    pub fn flash_sectors(
        &mut self,
        start_sector: u32,
        data: &[u8],
        target_device: u8,
        progress: u8,
    ) -> Result<(), Error> {
        if !data.len().is_multiple_of(SECTOR_SIZE) {
            return Err(Error::InvalidArgument(
                "the data is not a whole number of sectors",
            ));
        }
        let mut message = request(b"NOKF", 0x40 + data.len());
        message[0x05] = target_device;
        message[0x0B..0x0F].copy_from_slice(&start_sector.to_be_bytes());
        message[0x0F..0x13].copy_from_slice(&length_field(data.len() / SECTOR_SIZE)?);
        message[0x13] = progress;
        // 0x18 (verify) and 0x19 (skip the write) stay zero.
        message[0x40..].copy_from_slice(data);
        self.ask(&message).map(drop)
    }

    /// Sends the headers of an FFU image in one message of protocol
    /// version 1. `header` is the security header, the image header and the
    /// store header as they stand in the file, padding included.
    pub fn send_ffu_header_v1(
        &mut self,
        header: &[u8],
        progress: u8,
        options: u8,
    ) -> Result<(), Error> {
        let mut message = flash_message(1, progress, 0x0B, 0x0C, header)?;
        // 0x14: header type 0.
        message[0x18..0x1C].copy_from_slice(&length_field(header.len())?);
        message[0x1C] = options;
        self.flash(&message)
    }

    /// Sends a part of the headers of an FFU image in a message of protocol
    /// version 2. `total_header_length` is the size of all headers together
    /// and `offset_for_this_part` is where `header_part` starts in them.
    ///
    /// The message carries protocol number 2, where the flash application
    /// model of the original for older phones sends 4 in the same message.
    pub fn send_ffu_header_v2(
        &mut self,
        total_header_length: u32,
        offset_for_this_part: u32,
        header_part: &[u8],
        progress: u8,
        options: u8,
    ) -> Result<(), Error> {
        let mut message = flash_message(2, progress, 0x21, 0x28, header_part)?;
        // 0x14: header type 0.
        message[0x18..0x1C].copy_from_slice(&total_header_length.to_be_bytes());
        message[0x1C] = options;
        message[0x1D..0x21].copy_from_slice(&offset_for_this_part.to_be_bytes());
        message[0x21..0x25].copy_from_slice(&length_field(header_part.len())?);
        // 0x25: no erase.

        let answer = self.execute(&message)?;
        // A phone that does not know the message answers with four bytes.
        if answer.len() == 4 {
            return Err(Error::FlashProtocolV2NotSupported);
        }
        check_status(&answer)
    }

    /// Sends one chunk of the payload of an FFU image with protocol
    /// version 1. `options` is 1 to have the phone verify what it wrote.
    pub fn send_ffu_payload_v1(
        &mut self,
        chunk: &[u8],
        progress: u8,
        options: u8,
    ) -> Result<(), Error> {
        let mut message = flash_message(FfuProtocol::SyncV1 as u16, progress, 0x0C, 0x08, chunk)?;
        message[0x14..0x18].copy_from_slice(&length_field(chunk.len())?);
        message[0x18] = options;
        self.flash(&message)
    }

    /// Sends one or more chunks of the payload of an FFU image with protocol
    /// version 2: as many as fit in the write buffer of the phone. `options`
    /// is 1 to have the phone verify what it wrote.
    pub fn send_ffu_payload_v2(
        &mut self,
        chunks: &[u8],
        progress: u8,
        options: u8,
    ) -> Result<(), Error> {
        let mut message = flash_message(FfuProtocol::SyncV2 as u16, progress, 0x1B, 0x0C, chunks)?;
        message[0x14..0x18].copy_from_slice(&length_field(chunks.len())?);
        message[0x18] = options;
        self.flash(&message)
    }

    /// Sends payload of an FFU image with protocol version 3, which names the
    /// write descriptor that the data belongs to and carries a checksum.
    ///
    /// The original cannot do this: it makes its buffer 0x20 bytes too small
    /// and fails before it sends anything. The message is built the way its
    /// code lays it out, with the data at 0x40 as the length of the sub-block
    /// says. No phone has been seen to accept it.
    pub fn send_ffu_payload_v3(
        &mut self,
        chunks: &[u8],
        write_descriptor_index: u32,
        crc: u32,
        progress: u8,
        options: u8,
    ) -> Result<(), Error> {
        let mut message = flash_message(FfuProtocol::AsyncV3 as u16, progress, 0x1D, 0x2C, chunks)?;
        message[0x14..0x18].copy_from_slice(&length_field(chunks.len())?);
        message[0x18] = options;
        message[0x19..0x1D].copy_from_slice(&write_descriptor_index.to_be_bytes());
        message[0x1D..0x21].copy_from_slice(&crc.to_be_bytes());
        self.flash(&message)
    }

    /// Writes a whole FFU image to the phone.
    ///
    /// The original has the single messages only. This is the sequence that
    /// its flash application model for older phones makes of them: the info
    /// query, unless that was done before; the three headers in one message
    /// of version 1; then the payload, with version 2 as many chunks at a time
    /// as fit in the write buffer when the phone offers it, else with version 1
    /// chunk by chunk; and a restart at the end if `options` asks for one.
    ///
    /// The model fills the write buffer even when that cuts a chunk in two. The
    /// flashing application refuses such a message, so here a chunk that does
    /// not fit goes in the next one.
    ///
    /// `progress` is called after every payload message with the number of
    /// chunks that were sent and the number of chunks of the image.
    ///
    /// Returns what the caller has to wait for, or `None` when the phone was
    /// not restarted. A failure leaves the phone in the flashing application
    /// with an image that is written in part.
    pub fn flash_ffu<S: ImageSource>(
        &mut self,
        ffu: Ffu<S>,
        options: FlashOptions,
        mut progress: Option<&mut dyn FnMut(u64, u64)>,
    ) -> Result<Option<NextMode>, Error> {
        // A flash sends the whole image. Never start one with an image that
        // is not all there.
        if ffu.is_partial() {
            return Err(Error::Ffu(wpi_ffu::Error::PartialImage));
        }

        let info = self.phone_info()?;
        let version_2 = info.supports(FfuProtocol::SyncV2);
        if !version_2 && !info.supports(FfuProtocol::SyncV1) {
            return Err(Error::NoFlashProtocol);
        }
        let chunk_size = ffu.chunk_size();
        let chunks_per_message = if version_2 {
            u64::from(info.write_buffer_size) / chunk_size
        } else {
            1
        };
        // The original would send empty messages forever.
        if chunks_per_message == 0 {
            return Err(Error::BadAnswer(
                "its write buffer does not hold a chunk of the image",
            ));
        }
        let piece_size = chunks_per_message * chunk_size;

        let total_chunks = ffu.total_chunk_count();
        let total_size = ffu.total_size();
        let header_size = ffu.header_size();
        let header = [
            ffu.security_header(),
            ffu.image_header(),
            ffu.store_header(),
        ]
        .concat();
        let mut source = ffu.into_source();

        self.send_ffu_header_v1(&header, 0, options.header_options)?;
        drop(header);

        source.seek(SeekFrom::Start(header_size))?;
        let mut position = header_size;
        let mut chunks_sent = 0u64;
        while position < total_size {
            let size = piece_size.min(total_size - position);
            let mut payload = vec![
                0u8;
                usize::try_from(size).map_err(|_| Error::InvalidArgument(
                    "too much data for one message"
                ))?
            ];
            source.read_exact(&mut payload)?;

            chunks_sent += size / chunk_size;
            let percentage = (chunks_sent * 100)
                .checked_div(total_chunks)
                .unwrap_or_default() as u8;
            if version_2 {
                self.send_ffu_payload_v2(&payload, percentage, 0)?;
            } else {
                self.send_ffu_payload_v1(&payload, percentage, 0)?;
            }
            position += size;

            if let Some(progress) = progress.as_mut() {
                progress(chunks_sent, total_chunks);
            }
        }

        if !options.reset_afterwards {
            return Ok(None);
        }
        match self.reset() {
            Ok(next) => Ok(Some(next)),
            Err(Error::Send(error)) => Err(Error::ResetAfterFlash(error)),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read, Seek};

    use wpi_bytes::{le, text};
    use wpi_transport::testing::ScriptedTransport;

    use super::*;

    const OK: &[u8] = b"NOKXFS\0\0";
    const CHUNK: usize = 4096;

    fn phone<const N: usize>(answers: [&[u8]; N]) -> Ufp<ScriptedTransport> {
        Ufp::new(ScriptedTransport::new(answers.map(<[u8]>::to_vec)))
    }

    /// An FFU image with chunks of 4 KiB: three chunks of headers, five
    /// chunks that hold the partition table and `data_chunks` more.
    fn build_ffu(data_chunks: usize) -> Vec<u8> {
        let pad = |mut data: Vec<u8>| {
            data.resize(data.len().div_ceil(CHUNK) * CHUNK, 0);
            data
        };

        let mut disk = vec![0u8; 5 * CHUNK];
        disk[0x200..0x208].copy_from_slice(b"EFI PART");
        le::write_u32(&mut disk, 0x20C, 0x5C).unwrap();
        le::write_u32(&mut disk, 0x250, 0x80).unwrap();
        le::write_u32(&mut disk, 0x254, 0x80).unwrap();
        le::write_u64(&mut disk, 0x420, 40).unwrap();
        le::write_u64(
            &mut disk,
            0x428,
            40 + (data_chunks * CHUNK / 0x200) as u64 - 1,
        )
        .unwrap();
        text::write_utf16le(&mut disk, 0x438, "Data", Some(0x48)).unwrap();
        for index in 0..data_chunks {
            disk.extend((0..CHUNK).map(|at| (at * 7 + index * 13 + 1) as u8));
        }
        let payload_chunks = disk.len() / CHUNK;

        let mut store = vec![0u8; 248];
        text::write_ascii(&mut store, 0x0C, "Test.Platform", Some(192)).unwrap();
        le::write_u32(&mut store, 208, 1).unwrap();
        le::write_u32(&mut store, 212, 16).unwrap();
        // One descriptor: all chunks, in order, from the start of the disk.
        store.extend_from_slice(&1u32.to_le_bytes());
        store.extend_from_slice(&(payload_chunks as u32).to_le_bytes());
        store.extend_from_slice(&[0; 8]);

        let mut image = vec![0u8; 24];
        le::write_u32(&mut image, 0, 24).unwrap();
        image[4..16].copy_from_slice(b"ImageFlash  ");

        let mut security = vec![0u8; 32];
        le::write_u32(&mut security, 0, 32).unwrap();
        security[4..16].copy_from_slice(b"SignedImage ");
        le::write_u32(&mut security, 0x10, (CHUNK / 1024) as u32).unwrap();
        le::write_u32(&mut security, 0x14, 0x800C).unwrap();
        le::write_u32(&mut security, 0x1C, 32 * (2 + payload_chunks) as u32).unwrap();
        security.resize(32 + 32 * (2 + payload_chunks), 0xAA);

        [pad(security), pad(image), pad(store), disk].concat()
    }

    fn info_answer(mask: u16, write_buffer_size: u32) -> Vec<u8> {
        let mut answer = b"NOKV\0\x02\x02\x00\x02\x3B\x02".to_vec();
        answer.extend_from_slice(&[0x10, 0, 3, 1]);
        answer.extend_from_slice(&mask.to_be_bytes());
        answer.extend_from_slice(&[0x02, 0, 4]);
        answer.extend_from_slice(&write_buffer_size.to_be_bytes());
        answer
    }

    fn open(file: &[u8]) -> Ffu<Cursor<Vec<u8>>> {
        Ffu::new(Cursor::new(file.to_vec())).unwrap()
    }

    #[test]
    fn sectors() {
        let mut ufp = phone([b"NOKF\0\0\0\0", b"NOKF\0\0\0\0"]);
        let data: Vec<u8> = (0..0x400).map(|at| at as u8).collect();
        ufp.flash_sectors(0x0102_0304, &data, 1, 50).unwrap();
        ufp.flash_sectors(0, &[], 0, 0).unwrap();
        assert!(matches!(
            ufp.flash_sectors(1, &data[..0x3FF], 0, 0),
            Err(Error::InvalidArgument(_))
        ));
        assert!(matches!(
            ufp.flash_sectors(1, &data, 0, 0),
            Err(Error::NoAnswer(_))
        ));

        let transport = ufp.into_inner();
        let written = transport.written();
        assert_eq!(written.len(), 3);
        assert_eq!(written[0].len(), 0x440);
        assert_eq!(
            &written[0][..0x14],
            b"NOKF\0\x01\0\0\0\0\0\x01\x02\x03\x04\x00\x00\x00\x02\x32"
        );
        assert!(written[0][0x14..0x40].iter().all(|&byte| byte == 0));
        assert_eq!(&written[0][0x40..], data);
        assert_eq!(written[1].len(), 0x40);
        assert!(matches!(
            phone([b"NOKU"]).flash_sectors(1, &data, 0, 0),
            Err(Error::NotSupported)
        ));
    }

    #[test]
    fn header_messages() {
        let header = [0xA1u8, 0xA2, 0xA3];
        let mut ufp = phone([OK, OK]);
        ufp.send_ffu_header_v1(&header, 7, 8).unwrap();
        ufp.send_ffu_header_v2(0x0001_0000, 0x0000_8000, &header, 7, 8)
            .unwrap();
        let transport = ufp.into_inner();
        let written = transport.written();
        assert_eq!(
            written[0],
            [
                b'N', b'O', b'K', b'X', b'F', b'S', 0, 1, 7, 0, 0, 1, // header
                0, 0, 0, 0x0B, 0, 0, 0, 0x0F, // sub-block type and length
                0, 0, 0, 0, 0, 0, 0, 3, 8, 0, 0, 0, // header type, length, options
                0xA1, 0xA2, 0xA3
            ]
        );
        let mut expected = vec![
            b'N', b'O', b'K', b'X', b'F', b'S', 0, 2, 7, 0, 0, 1, // header
            0, 0, 0, 0x21, 0, 0, 0, 0x2B, // sub-block type and length
            0, 0, 0, 0, 0, 1, 0, 0, 8, // header type, total length, options
            0, 0, 0x80, 0, 0, 0, 0, 3, 0, // offset, length of the part, erase
        ];
        expected.resize(0x3C, 0);
        expected.extend_from_slice(&header);
        assert_eq!(written[1], expected);
    }

    #[test]
    fn payload_messages() {
        let chunk = [0xC1u8, 0xC2];
        let mut ufp = phone([OK, OK, OK]);
        ufp.send_ffu_payload_v1(&chunk, 33, 1).unwrap();
        ufp.send_ffu_payload_v2(&chunk, 66, 1).unwrap();
        ufp.send_ffu_payload_v3(&chunk, 0x0A0B_0C0D, 0xDEAD_BEEF, 99, 1)
            .unwrap();
        let transport = ufp.into_inner();
        let written = transport.written();
        assert_eq!(
            written[0],
            [
                b'N', b'O', b'K', b'X', b'F', b'S', 0, 1, 33, 0, 0, 1, // header
                0, 0, 0, 0x0C, 0, 0, 0, 0x0A, // sub-block type and length
                0, 0, 0, 2, 1, 0, 0, 0, // length, options
                0xC1, 0xC2
            ]
        );
        assert_eq!(
            written[1],
            [
                b'N', b'O', b'K', b'X', b'F', b'S', 0, 4, 66, 0, 0, 1, // header
                0, 0, 0, 0x1B, 0, 0, 0, 0x0E, // sub-block type and length
                0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0, 0, // length, options
                0xC1, 0xC2
            ]
        );
        let mut expected = vec![
            b'N', b'O', b'K', b'X', b'F', b'S', 0, 16, 99, 0, 0, 1, // header
            0, 0, 0, 0x1D, 0, 0, 0, 0x2E, // sub-block type and length
            0, 0, 0, 2, 1, // length, options
            0x0A, 0x0B, 0x0C, 0x0D, 0xDE, 0xAD, 0xBE, 0xEF, // descriptor, checksum
        ];
        expected.resize(0x40, 0);
        expected.extend_from_slice(&chunk);
        assert_eq!(written[2], expected);
    }

    #[test]
    fn answers_to_flash_messages() {
        type Send = fn(&mut Ufp<ScriptedTransport>) -> Result<(), Error>;
        let messages: [Send; 5] = [
            |ufp| ufp.send_ffu_header_v1(&[1], 0, 0),
            |ufp| ufp.send_ffu_header_v2(1, 0, &[1], 0, 0),
            |ufp| ufp.send_ffu_payload_v1(&[1], 0, 0),
            |ufp| ufp.send_ffu_payload_v2(&[1], 0, 0),
            |ufp| ufp.send_ffu_payload_v3(&[1], 0, 0, 0, 0),
        ];
        for (index, send) in messages.iter().enumerate() {
            assert!(send(&mut phone([OK])).is_ok(), "{index}");
            assert!(
                matches!(
                    send(&mut phone([b"NOKXFS\x10\x03"])),
                    Err(Error::Rejected { code: 0x1003 })
                ),
                "{index}"
            );
            assert!(
                matches!(send(&mut phone([b"NOKXFS\0"])), Err(Error::BadAnswer(_))),
                "{index}"
            );
            assert!(
                matches!(send(&mut phone([])), Err(Error::NoAnswer(_))),
                "{index}"
            );
            // Four bytes mean something else to a header of version 2.
            let unknown = send(&mut phone([b"NOKU"]));
            if index == 1 {
                assert!(matches!(unknown, Err(Error::FlashProtocolV2NotSupported)));
                assert!(matches!(
                    send(&mut phone([b"ABCD"])),
                    Err(Error::FlashProtocolV2NotSupported)
                ));
            } else {
                assert!(matches!(unknown, Err(Error::NotSupported)), "{index}");
            }
        }
    }

    #[test]
    fn image_with_version_1_goes_chunk_by_chunk() {
        let file = build_ffu(2);
        let info = info_answer(FfuProtocol::SyncV1 as u16, 0);
        let mut ufp = phone([&info, OK, OK, OK, OK, OK, OK, OK, OK]);
        let mut seen = Vec::new();
        let mut progress = |done: u64, total: u64| seen.push((done, total));
        let next = ufp
            .flash_ffu(
                open(&file),
                FlashOptions {
                    header_options: FlashOptions::SKIP_SIGNATURE_CHECK,
                    reset_afterwards: true,
                },
                Some(&mut progress),
            )
            .unwrap();
        assert_eq!(next, Some(NextMode::Reboot));
        assert_eq!(seen, (1..=7).map(|done| (done, 7)).collect::<Vec<_>>());

        let transport = ufp.into_inner();
        let written = transport.written();
        assert_eq!(written.len(), 10);
        assert_eq!(written[0], b"NOKV");
        assert_eq!(written[1].len(), 0x20 + 3 * CHUNK);
        assert_eq!(&written[1][..8], b"NOKXFS\0\x01");
        assert_eq!(written[1][0x1C], 8);
        assert_eq!(&written[1][0x20..], &file[..3 * CHUNK]);
        let percentages = [14, 28, 42, 57, 71, 85, 100];
        for (index, percentage) in percentages.into_iter().enumerate() {
            let message = written[2 + index];
            assert_eq!(message.len(), 0x1C + CHUNK);
            assert_eq!(&message[6..9], [0, 1, percentage]);
            assert_eq!(&message[0x0C..0x10], [0, 0, 0, 0x0C]);
            assert_eq!(message[0x18], 0);
            let at = (3 + index) * CHUNK;
            assert_eq!(&message[0x1C..], &file[at..at + CHUNK]);
        }
        assert_eq!(written[9], b"NOKR");
        assert_eq!(transport.unread(), 0);
    }

    #[test]
    fn image_with_version_2_goes_by_write_buffer() {
        let file = build_ffu(2);
        // Three chunks per message: 3, 3 and 1.
        let info = info_answer(5, 3 * CHUNK as u32);
        let mut ufp = phone([&info, OK, OK, OK, OK]);
        let mut seen = Vec::new();
        let mut progress = |done: u64, total: u64| seen.push((done, total));
        let next = ufp
            .flash_ffu(
                open(&file),
                FlashOptions {
                    header_options: 0,
                    reset_afterwards: false,
                },
                Some(&mut progress),
            )
            .unwrap();
        assert_eq!(next, None);
        assert_eq!(seen, [(3, 7), (6, 7), (7, 7)]);

        let transport = ufp.into_inner();
        let written = transport.written();
        assert_eq!(written.len(), 5);
        assert_eq!(&written[1][..8], b"NOKXFS\0\x01");
        let pieces = [(3, 42), (3, 85), (1, 100)];
        let mut at = 3 * CHUNK;
        for (index, (chunks, percentage)) in pieces.into_iter().enumerate() {
            let message = written[2 + index];
            assert_eq!(message.len(), 0x20 + chunks * CHUNK);
            assert_eq!(&message[6..9], [0, 4, percentage]);
            assert_eq!(&message[0x0C..0x10], [0, 0, 0, 0x1B]);
            assert_eq!(&message[0x20..], &file[at..at + chunks * CHUNK]);
            at += chunks * CHUNK;
        }
        assert_eq!(at, file.len());
    }

    #[test]
    fn write_buffer_that_is_not_a_whole_number_of_chunks() {
        let file = build_ffu(2);
        let info = info_answer(4, CHUNK as u32 * 5 / 2);
        let mut ufp = phone([&info, OK, OK, OK, OK, OK]);
        let mut seen = Vec::new();
        let mut progress = |done: u64, total: u64| seen.push((done, total));
        ufp.flash_ffu(
            open(&file),
            FlashOptions {
                header_options: 0,
                reset_afterwards: false,
            },
            Some(&mut progress),
        )
        .unwrap();
        // Two chunks fit, and half of the third.
        assert_eq!(seen, [(2, 7), (4, 7), (6, 7), (7, 7)]);
        let transport = ufp.into_inner();
        let written = transport.written();
        assert_eq!(
            written[2..]
                .iter()
                .map(|message| (message.len() - 0x20, message[8]))
                .collect::<Vec<_>>(),
            [(8192, 28), (8192, 57), (8192, 85), (4096, 100)]
        );
    }

    #[test]
    fn flash_stops_at_the_first_failure() {
        let file = build_ffu(1);
        let v1 = info_answer(1, 0);
        let flash = |ufp: &mut Ufp<ScriptedTransport>| {
            ufp.flash_ffu(open(&file), FlashOptions::default(), None)
        };

        // No protocol in common: only the info query is sent.
        let mut ufp = phone([&info_answer(0x1A, 0x10000)]);
        assert!(matches!(flash(&mut ufp), Err(Error::NoFlashProtocol)));
        assert_eq!(ufp.into_inner().written(), [b"NOKV"]);

        // Version 2 without a write buffer that holds a chunk.
        for size in [0, CHUNK as u32 - 1] {
            let mut ufp = phone([&info_answer(4, size)]);
            assert!(matches!(flash(&mut ufp), Err(Error::BadAnswer(_))));
            assert_eq!(ufp.into_inner().written().len(), 1);
        }

        let mut ufp = phone([b"NOKU"]);
        assert!(matches!(flash(&mut ufp), Err(Error::NotSupported)));

        // The header is refused.
        let mut ufp = phone([&v1, b"NOKXFS\x11\x06"]);
        assert!(matches!(
            flash(&mut ufp),
            Err(Error::Rejected { code: 0x1106 })
        ));
        assert_eq!(ufp.into_inner().written().len(), 2);

        // The third chunk is refused, the fourth gets no answer.
        let mut ufp = phone([&v1, OK, OK, OK, b"NOKXFS\x10\x03"]);
        assert!(matches!(
            flash(&mut ufp),
            Err(Error::Rejected { code: 0x1003 })
        ));
        assert_eq!(ufp.into_inner().written().len(), 5);
        let mut ufp = phone([&v1, OK, OK, OK, OK]);
        assert!(matches!(flash(&mut ufp), Err(Error::NoAnswer(_))));
        assert_eq!(ufp.into_inner().written().len(), 6);
    }

    #[test]
    fn a_failed_restart_after_the_flash_is_told_apart() {
        let file = build_ffu(1);
        let answers = [&info_answer(1, 0)[..], OK, OK, OK, OK, OK, OK, OK];
        let mut transport = ScriptedTransport::new(answers.map(<[u8]>::to_vec));
        // The info query, the header and six chunks go out; the restart does not.
        transport.disconnect_after_writes(8);
        let mut ufp = Ufp::new(transport);
        assert!(matches!(
            ufp.flash_ffu(open(&file), FlashOptions::default(), None),
            Err(Error::ResetAfterFlash(_))
        ));
        assert_eq!(ufp.into_inner().unread(), 0);
    }

    /// An image that says that parts of it may be missing.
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
    fn an_image_that_is_not_all_there_is_refused() {
        let ffu = Ffu::new(Partial(Cursor::new(build_ffu(1)))).unwrap();
        let mut ufp = phone([]);
        assert!(matches!(
            ufp.flash_ffu(ffu, FlashOptions::default(), None),
            Err(Error::Ffu(wpi_ffu::Error::PartialImage))
        ));
        assert!(ufp.into_inner().written().is_empty());
    }
}
