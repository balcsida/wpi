//! The download protocol of the boot ROM of older chips (DLOAD): it writes
//! a flash loader into the memory of the phone and starts it. Port of
//! `QualcommDownload`.

use std::io::{Read, Seek, SeekFrom};

use wpi_transport::Transport;

use crate::{Error, QualcommSerial, Result};

/// The address that the emergency download mode of a Lumia loads a flash
/// loader to, and starts it from.
pub const LOADER_ADDRESS: u32 = 0x2A00_0000;

/// The most bytes of data in one write command.
const CHUNK_SIZE: usize = 0x100;

/// How the phone answers a command that it accepted.
const ACK: [u8; 1] = [0x02];

/// Size of a root key hash (SHA-256).
const HASH_SIZE: usize = 0x20;

const COMMAND_START: u8 = 0x05;
const COMMAND_NOP: u8 = 0x06;
const COMMAND_RESET: u8 = 0x0A;
const COMMAND_SHUTDOWN: u8 = 0x0E;
const COMMAND_WRITE: u8 = 0x0F;
const COMMAND_ROOT_KEY_HASH: u8 = 0x18;

/// The bytes from the current position of a stream to its end.
pub(crate) fn remaining_in<R: Seek>(data: &mut R) -> std::io::Result<u64> {
    let position = data.stream_position()?;
    let end = data.seek(SeekFrom::End(0))?;
    data.seek(SeekFrom::Start(position))?;
    Ok(end.saturating_sub(position))
}

/// A conversation in the download protocol.
///
/// Commands and answers are framed; the connection has to have framing on in
/// both directions, as a new [`QualcommSerial`] has.
#[derive(Debug)]
pub struct Download<'a, T> {
    serial: &'a mut QualcommSerial<T>,
}

impl<'a, T: Transport> Download<'a, T> {
    /// Starts to speak the download protocol on a connection.
    pub fn new(serial: &'a mut QualcommSerial<T>) -> Self {
        Self { serial }
    }

    fn command(&mut self, command: &[u8]) -> Result<()> {
        self.serial.send_command(command, Some(&ACK))?;
        Ok(())
    }

    /// Sends a command that does nothing and checks that the phone
    /// acknowledges it. Port of `IsAlive`.
    pub fn check_alive(&mut self) -> Result<()> {
        self.command(&[COMMAND_NOP])
    }

    /// Writes `data` into the memory of the phone from `address` on, 0x100
    /// bytes at a time. Port of `SendToPhoneMemory` for a byte array.
    ///
    /// Empty `data` gives [`Error::NoData`] and sends nothing.
    pub fn send_to_phone_memory(&mut self, address: u32, data: &[u8]) -> Result<()> {
        if data.is_empty() {
            return Err(Error::NoData);
        }
        let mut current_address = address;
        for chunk in data.chunks(CHUNK_SIZE) {
            // A chunk has at most 0x100 bytes, so both conversions are exact.
            let length = chunk.len() as u16;
            let mut command = Vec::with_capacity(7 + chunk.len());
            command.push(COMMAND_WRITE);
            command.extend_from_slice(&current_address.to_be_bytes());
            command.extend_from_slice(&length.to_be_bytes());
            command.extend_from_slice(chunk);
            self.command(&command)?;
            current_address = current_address.wrapping_add(u32::from(length));
        }
        Ok(())
    }

    /// Writes data from a stream into the memory of the phone: `length`
    /// bytes from the current position, or everything up to the end of the
    /// stream when that is less or `length` is `None`. Port of
    /// `SendToPhoneMemory` for a stream.
    ///
    /// Unlike [`send_to_phone_memory`](Self::send_to_phone_memory), and like
    /// the original, every command is 0x100 bytes long, the last one too:
    /// what the stream does not fill of it is what the command before had
    /// there, and the phone is told to write all of it.
    pub fn send_stream_to_phone_memory<R: Read + Seek>(
        &mut self,
        address: u32,
        data: &mut R,
        length: Option<u32>,
    ) -> Result<()> {
        let mut remaining = remaining_in(data)?.min(u64::from(length.unwrap_or(u32::MAX)));
        let mut command = [0u8; 7 + CHUNK_SIZE];
        command[0] = COMMAND_WRITE;
        command[5..7].copy_from_slice(&0x0100u16.to_be_bytes());
        let mut current_address = address;
        while remaining > 0 {
            command[1..5].copy_from_slice(&current_address.to_be_bytes());
            let length = remaining.min(CHUNK_SIZE as u64) as usize;
            data.read_exact(&mut command[7..7 + length])?;
            self.command(&command)?;
            current_address = current_address.wrapping_add(length as u32);
            remaining -= length as u64;
        }
        Ok(())
    }

    /// Makes the phone run what was written to `address`. Port of
    /// `StartBootloader`.
    pub fn start_bootloader(&mut self, address: u32) -> Result<()> {
        let mut command = [COMMAND_START, 0, 0, 0, 0];
        command[1..].copy_from_slice(&address.to_be_bytes());
        self.command(&command)
    }

    /// Writes a flash loader to [`LOADER_ADDRESS`] and starts it, as the
    /// application does with the loader that
    /// `wpi_qcom_image::possible_loaders_for_root_key_hash` picked.
    ///
    /// The phone comes back in the mode of the loader, in which
    /// [`Flasher`](crate::Flasher) is spoken.
    pub fn send_loader(&mut self, loader: &[u8]) -> Result<()> {
        self.send_to_phone_memory(LOADER_ADDRESS, loader)?;
        self.start_bootloader(LOADER_ADDRESS)
    }

    /// Resets the download mode. The phone stops answering. Port of `Reset`.
    pub fn reset(&mut self) -> Result<()> {
        self.command(&[COMMAND_RESET])
    }

    /// Shuts the download mode down. The phone does not restart, but it
    /// stops answering. Port of `Shutdown`.
    pub fn shutdown(&mut self) -> Result<()> {
        self.command(&[COMMAND_SHUTDOWN])
    }

    /// Asks for the hash of the root key that the phone accepts loaders
    /// from. Port of `GetRKH`.
    ///
    /// Only the emergency download mode (9008) knows this command. The
    /// application takes [`Error::BadConnection`] here as the sign of a
    /// phone of the older kind.
    pub fn get_rkh(&mut self) -> Result<[u8; HASH_SIZE]> {
        let response = self.serial.send_command(
            &[COMMAND_ROOT_KEY_HASH],
            Some(&[COMMAND_ROOT_KEY_HASH, 0x01, 0x00]),
        )?;
        response
            .get(3..)
            .and_then(|rest| rest.first_chunk::<HASH_SIZE>())
            .copied()
            .ok_or(Error::ShortAnswer {
                needed: 3 + HASH_SIZE,
                received: response.len(),
            })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use wpi_transport::testing::{Event, RespondingTransport, ScriptedTransport};

    use super::*;
    use crate::BadAnswer;
    use crate::frame::{decode_frame, encode_frame};

    fn ack() -> Vec<u8> {
        encode_frame(&ACK).unwrap()
    }

    /// A phone that acknowledges everything and keeps what it is told to write.
    fn memory_phone(
        memory: &mut Vec<(u32, Vec<u8>)>,
    ) -> RespondingTransport<impl FnMut(&[u8]) -> Vec<Vec<u8>> + '_> {
        RespondingTransport::new(move |data: &[u8]| {
            let command = decode_frame(data).expect("a frame");
            if command[0] == COMMAND_WRITE {
                let address = u32::from_be_bytes(command[1..5].try_into().unwrap());
                let length = usize::from(u16::from_be_bytes(command[5..7].try_into().unwrap()));
                assert_eq!(command.len(), 7 + length);
                memory.push((address, command[7..].to_vec()));
            }
            vec![ack()]
        })
    }

    #[test]
    fn simple_commands_are_one_byte() {
        let mut phone = ScriptedTransport::new([ack(), ack(), ack(), ack()]);
        let mut serial = QualcommSerial::new(&mut phone);
        let mut download = Download::new(&mut serial);
        download.check_alive().unwrap();
        download.reset().unwrap();
        download.shutdown().unwrap();
        download.start_bootloader(0x2A00_0000).unwrap();
        assert_eq!(
            phone.written(),
            [
                encode_frame(&[0x06]).unwrap(),
                encode_frame(&[0x0A]).unwrap(),
                encode_frame(&[0x0E]).unwrap(),
                encode_frame(&[0x05, 0x2A, 0, 0, 0]).unwrap(),
            ]
        );
    }

    #[test]
    fn a_phone_that_refuses_is_a_bad_connection() {
        let nak = encode_frame(&[0x03, 0x00, 0x06]).unwrap();
        let mut phone = ScriptedTransport::new([nak]);
        let mut serial = QualcommSerial::new(&mut phone);
        assert!(matches!(
            Download::new(&mut serial).check_alive(),
            Err(Error::BadConnection(BadAnswer::Unexpected { .. }))
        ));
        assert_eq!(phone.events().last(), Some(&Event::FlushInput));
    }

    #[test]
    fn memory_is_written_in_chunks_with_a_short_last_one() {
        let data: Vec<u8> = (0..0x234u32).map(|i| (i * 7) as u8).collect();
        let mut memory = Vec::new();
        let mut phone = memory_phone(&mut memory);
        let mut serial = QualcommSerial::new(&mut phone);
        Download::new(&mut serial)
            .send_to_phone_memory(0xFFFF_FF00, &data)
            .unwrap();
        drop(phone);
        assert_eq!(
            memory,
            [
                (0xFFFF_FF00, data[..0x100].to_vec()),
                (0x0000_0000, data[0x100..0x200].to_vec()),
                (0x0000_0100, data[0x200..].to_vec()),
            ]
        );
    }

    #[test]
    fn nothing_is_not_written() {
        let mut phone = ScriptedTransport::default();
        let mut serial = QualcommSerial::new(&mut phone);
        assert!(matches!(
            Download::new(&mut serial).send_to_phone_memory(0, &[]),
            Err(Error::NoData)
        ));
        assert!(phone.events().is_empty());
    }

    #[test]
    fn a_stream_is_written_in_full_commands() {
        let data: Vec<u8> = (0..0x180u32).map(|i| (i % 253) as u8 + 1).collect();
        let mut memory = Vec::new();
        let mut phone = memory_phone(&mut memory);
        let mut serial = QualcommSerial::new(&mut phone);
        let mut stream = Cursor::new(&data);
        stream.set_position(0x10);
        Download::new(&mut serial)
            .send_stream_to_phone_memory(0x1000, &mut stream, None)
            .unwrap();
        drop(phone);
        assert_eq!(stream.position(), 0x180);

        let mut last = data[0x110..].to_vec();
        last.extend_from_slice(&data[0x80..0x110]);
        assert_eq!(
            memory,
            [(0x1000, data[0x10..0x110].to_vec()), (0x1100, last)]
        );
    }

    #[test]
    fn a_stream_is_written_up_to_the_length() {
        let data = vec![0x11u8; 0x300];
        let mut memory = Vec::new();
        let mut phone = memory_phone(&mut memory);
        let mut serial = QualcommSerial::new(&mut phone);
        let mut stream = Cursor::new(&data);
        Download::new(&mut serial)
            .send_stream_to_phone_memory(0, &mut stream, Some(0x100))
            .unwrap();
        drop(phone);
        assert_eq!(memory.len(), 1);
        assert_eq!(stream.position(), 0x100);
    }

    #[test]
    fn a_loader_is_written_and_started() {
        let loader = vec![0xEAu8; 0x150];
        let mut phone = ScriptedTransport::new([ack(), ack(), ack()]);
        let mut serial = QualcommSerial::new(&mut phone);
        Download::new(&mut serial).send_loader(&loader).unwrap();
        let written = phone.written();
        assert_eq!(written.len(), 3);
        assert_eq!(
            decode_frame(written[1]).unwrap()[..7],
            [0x0F, 0x2A, 0x00, 0x01, 0x00, 0x00, 0x50]
        );
        assert_eq!(
            decode_frame(written[2]).unwrap(),
            [0x05, 0x2A, 0x00, 0x00, 0x00]
        );
    }

    #[test]
    fn the_root_key_hash_follows_three_bytes() {
        let mut answer = vec![0x18, 0x01, 0x00];
        answer.extend(0x40..0x60u8);
        answer.push(0xFF);
        let mut phone = ScriptedTransport::new([
            encode_frame(&answer).unwrap(),
            encode_frame(&answer[..0x22]).unwrap(),
        ]);
        let mut serial = QualcommSerial::new(&mut phone);
        let mut download = Download::new(&mut serial);
        assert_eq!(download.get_rkh().unwrap()[..], answer[3..0x23]);
        assert!(matches!(
            download.get_rkh(),
            Err(Error::ShortAnswer {
                needed: 0x23,
                received: 0x22
            })
        ));
        assert_eq!(phone.written(), vec![encode_frame(&[0x18]).unwrap(); 2]);
    }
}
