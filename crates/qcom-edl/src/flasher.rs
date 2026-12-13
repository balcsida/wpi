//! The streaming download protocol of a flash loader: it writes to the
//! storage of the phone. Port of `QualcommFlasher`.

use std::io::{Read, Seek};

use wpi_transport::Transport;

use crate::download::remaining_in;
use crate::{Error, QualcommSerial, Result};

/// The most bytes of data in one write command.
const CHUNK_SIZE: usize = 0x400;

/// Size of a sector, the unit in which progress is counted.
const SECTOR_SIZE: u64 = 0x200;

/// What the host calls itself in the hello.
const HOST_NAME: &[u8; 32] = b"QCOM fast download protocol host";

const COMMAND_HELLO: u8 = 0x01;
const COMMAND_WRITE: u8 = 0x07;
const COMMAND_REBOOT: u8 = 0x0B;
const COMMAND_CLOSE: u8 = 0x15;
const COMMAND_SECURITY_MODE: u8 = 0x17;
const COMMAND_OPEN: u8 = 0x1B;

/// Number of sectors that `byte_count` bytes take up. Port of
/// `GetSectorCount`.
pub fn sector_count(byte_count: u64) -> u64 {
    byte_count.div_ceil(SECTOR_SIZE)
}

/// A conversation with a flash loader.
///
/// The connection is used as it is. The application switches the framing of
/// commands off before it flashes and leaves the unframing of answers on:
/// its loaders take commands as they are and answer in frames. Do the same
/// with [`QualcommSerial::set_encode_commands`].
#[derive(Debug)]
pub struct Flasher<'a, T> {
    serial: &'a mut QualcommSerial<T>,
}

impl<'a, T: Transport> Flasher<'a, T> {
    /// Starts to speak the streaming download protocol on a connection.
    pub fn new(serial: &'a mut QualcommSerial<T>) -> Self {
        Self { serial }
    }

    fn command(&mut self, command: &[u8], answer: u8) -> Result<()> {
        self.serial.send_command(command, Some(&[answer]))?;
        Ok(())
    }

    /// Greets the loader. Port of `Hello`.
    pub fn hello(&mut self) -> Result<()> {
        let mut command = Vec::with_capacity(1 + HOST_NAME.len() + 3);
        command.push(COMMAND_HELLO);
        command.extend_from_slice(HOST_NAME);
        // Version of the protocol, lowest version that is accepted (it has
        // to be 2 or more), and the features that are asked for.
        command.extend_from_slice(&[0x02, 0x02, 0x01]);
        self.command(&command, 0x02)
    }

    /// Sets the security mode. The application uses mode 0. Port of
    /// `SetSecurityMode`.
    pub fn set_security_mode(&mut self, mode: u8) -> Result<()> {
        self.command(&[COMMAND_SECURITY_MODE, mode], 0x18)
    }

    /// Opens a partition for writing. The application uses 0x21, the whole
    /// eMMC. Port of `OpenPartition`.
    pub fn open_partition(&mut self, partition_id: u8) -> Result<()> {
        self.command(&[COMMAND_OPEN, partition_id], 0x1C)
    }

    /// Closes the partition that was opened. Port of `ClosePartition`.
    pub fn close_partition(&mut self) -> Result<()> {
        self.command(&[COMMAND_CLOSE], 0x16)
    }

    /// Writes `data` to the open partition, starting `start_in_bytes` bytes
    /// into it. Port of `Flash` for a byte array.
    ///
    /// See [`flash_with_progress`](Self::flash_with_progress).
    pub fn flash(&mut self, start_in_bytes: u32, data: &[u8]) -> Result<()> {
        self.flash_with_progress(start_in_bytes, data, |_| {})
    }

    /// Writes `data` to the open partition, 0x400 bytes at a time, and calls
    /// `progress` after each write with the number of sectors it covered.
    /// Port of `Flash` for a byte array.
    ///
    /// The phone has to repeat the position of each write in its answer.
    /// Empty `data` gives [`Error::NoData`] and sends nothing.
    ///
    /// The position is in bytes. (The original code notes that the loaders
    /// of Samsung phones count in sectors.)
    pub fn flash_with_progress(
        &mut self,
        start_in_bytes: u32,
        data: &[u8],
        mut progress: impl FnMut(u64),
    ) -> Result<()> {
        if data.is_empty() {
            return Err(Error::NoData);
        }
        let mut position = start_in_bytes;
        let mut command = Vec::with_capacity(5 + CHUNK_SIZE);
        for chunk in data.chunks(CHUNK_SIZE) {
            command.clear();
            command.push(COMMAND_WRITE);
            command.extend_from_slice(&position.to_le_bytes());
            command.extend_from_slice(chunk);
            self.write_chunk(&command, position)?;
            // A chunk has at most 0x400 bytes.
            position = position.wrapping_add(chunk.len() as u32);
            progress(sector_count(chunk.len() as u64));
        }
        Ok(())
    }

    /// Writes data from a stream to the open partition: `length` bytes from
    /// the current position of the stream, or everything up to its end when
    /// that is less or `length` is `None`. Port of `Flash` for a stream.
    ///
    /// `progress` is called as in
    /// [`flash_with_progress`](Self::flash_with_progress).
    pub fn flash_stream<R: Read + Seek>(
        &mut self,
        start_in_bytes: u32,
        data: &mut R,
        length: Option<u32>,
        mut progress: impl FnMut(u64),
    ) -> Result<()> {
        let rest = remaining_in(data)?;
        // The original takes a length of all ones as "everything".
        let mut remaining = match length {
            None | Some(u32::MAX) => rest,
            Some(length) => rest.min(u64::from(length)),
        };
        let mut position = start_in_bytes;
        let mut command = [0u8; 5 + CHUNK_SIZE];
        command[0] = COMMAND_WRITE;
        while remaining > 0 {
            command[1..5].copy_from_slice(&position.to_le_bytes());
            let length = remaining.min(CHUNK_SIZE as u64) as usize;
            data.read_exact(&mut command[5..5 + length])?;
            self.write_chunk(&command[..5 + length], position)?;
            position = position.wrapping_add(length as u32);
            remaining -= length as u64;
            progress(sector_count(length as u64));
        }
        Ok(())
    }

    fn write_chunk(&mut self, command: &[u8], position: u32) -> Result<()> {
        let mut answer = [0x08, 0, 0, 0, 0];
        answer[1..].copy_from_slice(&position.to_le_bytes());
        self.serial.send_command(command, Some(&answer))?;
        Ok(())
    }

    /// Makes the loader restart the phone. Port of `Reboot`.
    pub fn reboot(&mut self) -> Result<()> {
        self.command(&[COMMAND_REBOOT], 0x0C)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use wpi_transport::testing::{RespondingTransport, ScriptedTransport};

    use super::*;
    use crate::BadAnswer;
    use crate::frame::encode_frame;

    fn framed(payload: &[u8]) -> Vec<u8> {
        encode_frame(payload).unwrap()
    }

    #[test]
    fn sectors_are_counted_rounded_up() {
        assert_eq!(sector_count(0), 0);
        assert_eq!(sector_count(1), 1);
        assert_eq!(sector_count(0x200), 1);
        assert_eq!(sector_count(0x201), 2);
        assert_eq!(sector_count(0x41FF), 0x21);
        assert_eq!(sector_count(u64::MAX), 0x0080_0000_0000_0000);
    }

    #[test]
    fn the_commands_of_a_session() {
        let mut phone = ScriptedTransport::new([
            framed(&[0x02, b'Q']),
            framed(&[0x18, 0x00]),
            framed(&[0x1C, 0x00]),
            framed(&[0x16]),
            framed(&[0x0C]),
        ]);
        let mut serial = QualcommSerial::new(&mut phone);
        // The loaders of the application take commands without frames.
        serial.set_encode_commands(false);
        let mut flasher = Flasher::new(&mut serial);
        flasher.hello().unwrap();
        flasher.set_security_mode(0).unwrap();
        flasher.open_partition(0x21).unwrap();
        flasher.close_partition().unwrap();
        flasher.reboot().unwrap();

        let written = phone.written();
        assert_eq!(written[0].len(), 36);
        assert_eq!(written[0][0], 0x01);
        assert_eq!(&written[0][1..33], HOST_NAME);
        assert_eq!(written[0][33..], [0x02, 0x02, 0x01]);
        assert_eq!(
            written[1..],
            [&[0x17, 0x00][..], &[0x1B, 0x21], &[0x15], &[0x0B]]
        );
    }

    /// A loader that confirms every write and keeps what it was given.
    fn storage_phone(
        storage: &mut Vec<(u32, Vec<u8>)>,
    ) -> RespondingTransport<impl FnMut(&[u8]) -> Vec<Vec<u8>> + '_> {
        RespondingTransport::new(move |command: &[u8]| {
            assert_eq!(command[0], COMMAND_WRITE);
            let position = u32::from_le_bytes(command[1..5].try_into().unwrap());
            storage.push((position, command[5..].to_vec()));
            let mut answer = vec![0x08];
            answer.extend_from_slice(&position.to_le_bytes());
            vec![framed(&answer)]
        })
    }

    #[test]
    fn data_is_written_in_chunks_and_progress_is_reported() {
        let data: Vec<u8> = (0..0x41FFu32).map(|i| (i % 249) as u8).collect();
        let mut storage = Vec::new();
        let mut phone = storage_phone(&mut storage);
        let mut serial = QualcommSerial::new(&mut phone);
        serial.set_encode_commands(false);
        let mut sectors = Vec::new();
        Flasher::new(&mut serial)
            .flash_with_progress(0x200, &data, |count| sectors.push(count))
            .unwrap();
        drop(phone);

        assert_eq!(storage.len(), 17);
        assert_eq!(storage[0], (0x200, data[..0x400].to_vec()));
        assert_eq!(storage[16], (0x4200, data[0x4000..].to_vec()));
        assert_eq!(sectors.iter().sum::<u64>(), 0x21);
        assert_eq!(sectors[..16], [2; 16]);
        assert_eq!(sectors[16], 1);
    }

    #[test]
    fn a_stream_is_written_like_a_slice() {
        let data: Vec<u8> = (0..0x900u32).map(|i| (i % 241) as u8).collect();
        let mut from_slice = Vec::new();
        let mut phone = storage_phone(&mut from_slice);
        let mut serial = QualcommSerial::new(&mut phone);
        serial.set_encode_commands(false);
        Flasher::new(&mut serial)
            .flash(0xFFFF_FC00, &data[0x100..])
            .unwrap();
        drop(phone);

        let mut from_stream = Vec::new();
        let mut phone = storage_phone(&mut from_stream);
        let mut serial = QualcommSerial::new(&mut phone);
        serial.set_encode_commands(false);
        let mut stream = Cursor::new(&data);
        stream.set_position(0x100);
        let mut sectors = 0;
        Flasher::new(&mut serial)
            .flash_stream(0xFFFF_FC00, &mut stream, None, |count| sectors += count)
            .unwrap();
        drop(phone);

        assert_eq!(from_stream, from_slice);
        assert_eq!(
            from_slice
                .iter()
                .map(|(position, _)| *position)
                .collect::<Vec<_>>(),
            [0xFFFF_FC00, 0x0000_0000]
        );
        assert_eq!(sectors, 4);

        let mut limited = Vec::new();
        let mut phone = storage_phone(&mut limited);
        let mut serial = QualcommSerial::new(&mut phone);
        serial.set_encode_commands(false);
        let mut stream = Cursor::new(&data);
        Flasher::new(&mut serial)
            .flash_stream(0, &mut stream, Some(0x401), |_| {})
            .unwrap();
        drop(phone);
        assert_eq!(
            limited,
            [(0, data[..0x400].to_vec()), (0x400, vec![data[0x400]])]
        );
    }

    #[test]
    fn a_write_at_another_position_is_a_bad_connection() {
        let mut phone = ScriptedTransport::new([framed(&[0x08, 0x00, 0x04, 0x00, 0x00])]);
        let mut serial = QualcommSerial::new(&mut phone);
        assert!(matches!(
            Flasher::new(&mut serial).flash(0x200, &[1, 2, 3]),
            Err(Error::BadConnection(BadAnswer::Unexpected { .. }))
        ));
        assert_eq!(
            phone.written(),
            [framed(&[0x07, 0x00, 0x02, 0x00, 0x00, 1, 2, 3])]
        );
    }

    #[test]
    fn nothing_is_not_flashed() {
        let mut phone = ScriptedTransport::default();
        let mut serial = QualcommSerial::new(&mut phone);
        assert!(matches!(
            Flasher::new(&mut serial).flash(0, &[]),
            Err(Error::NoData)
        ));
        assert!(phone.events().is_empty());
    }
}
