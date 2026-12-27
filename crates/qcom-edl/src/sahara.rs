//! Sahara, the protocol of the boot ROM in emergency download mode: it loads
//! a programmer into the memory of the phone and starts it. Port of
//! `QualcommSahara`.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use wpi_bytes::le;
use wpi_transport::Transport;

use crate::{BadAnswer, Error, QualcommSerial, Result};

/// Number of times the request to start the programmer is sent.
const START_ATTEMPTS: u32 = 3;

/// The largest array the original code can allocate. A phone that names a
/// larger length makes it fail, and this port as well.
const MAX_BUFFER_SIZE: u32 = 0x7FFF_FFC7;

/// Size of a root key hash (SHA-256).
const HASH_SIZE: usize = 0x20;

/// The client commands of command mode that only read: the serial number of
/// the chip, its hardware ID and the hashes of the root keys.
const EXECUTE_READ_SERIAL_NUMBER: u32 = 1;
const EXECUTE_READ_HARDWARE_ID: u32 = 2;
const EXECUTE_READ_ROOT_KEY_HASHES: u32 = 3;

/// The packets of Sahara, by the number in their first four bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SaharaCommand {
    /// The phone announces itself.
    HelloRequest = 0x01,
    /// The computer answers the hello and names the mode it wants.
    HelloResponse = 0x02,
    /// The phone asks for a part of the image.
    ReadData = 0x03,
    /// The phone has the image, or gives up on it.
    EndTransfer = 0x04,
    /// The computer confirms that the image is complete.
    DoneRequest = 0x05,
    /// The phone confirms and starts the image.
    DoneResponse = 0x06,
    /// The computer asks the phone to start Sahara again.
    ResetRequest = 0x07,
    /// The phone confirms the reset.
    ResetResponse = 0x08,
    /// The phone offers its memory for reading.
    MemoryDebug = 0x09,
    /// The computer asks for a part of the memory.
    MemoryRead = 0x0A,
    /// The phone is ready for client commands.
    CommandReady = 0x0B,
    /// The computer asks for another mode.
    SwitchMode = 0x0C,
    /// The computer names a client command.
    ExecuteRequest = 0x0D,
    /// The phone tells how long the result of the client command is.
    ExecuteResponse = 0x0E,
    /// The computer asks for the result of the client command.
    ExecuteData = 0x0F,
    /// [`MemoryDebug`](Self::MemoryDebug) with 64-bit addresses.
    MemoryDebug64 = 0x10,
    /// [`MemoryRead`](Self::MemoryRead) with 64-bit addresses.
    MemoryRead64 = 0x11,
    /// [`ReadData`](Self::ReadData) with a 64-bit offset and length, which
    /// newer chips send. The name is that of the original code, which does
    /// not handle this packet; neither does this port.
    MemoryReadData64 = 0x12,
    /// The computer asks the phone to start its state machine again.
    ResetStateMachineIdentifier = 0x13,
}

impl SaharaCommand {
    /// How a packet of this kind starts.
    fn pattern(self) -> [u8; 4] {
        (self as u32).to_le_bytes()
    }
}

/// What the phone and the computer do with each other in Sahara.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SaharaMode {
    /// The phone asks for an image.
    ImageTransferPending = 0x00,
    /// The phone has the image.
    ImageTransferComplete = 0x01,
    /// The phone offers its memory for reading.
    MemoryDebug = 0x02,
    /// The phone executes client commands, such as the one that reads the
    /// root key hashes.
    Command = 0x03,
}

/// The hello packet that the phone sends when the connection opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaharaHello {
    /// Version of the protocol that the phone speaks.
    pub protocol_version: u32,
    /// Lowest version that the phone accepts.
    pub supported_version: u32,
    /// Largest packet that the phone accepts.
    pub max_packet_length: u32,
    /// The [`SaharaMode`] that the phone wants to be in.
    pub mode: u32,
}

impl SaharaHello {
    /// Size up to the last field that is read. The original code logs these
    /// fields and gives up on a shorter packet before it answers.
    const SIZE: usize = 0x18;

    fn parse(packet: &[u8]) -> Result<Self> {
        let field = |offset| le::read_u32(packet, offset).map_err(|_| short(packet, Self::SIZE));
        Ok(Self {
            protocol_version: field(0x08)?,
            supported_version: field(0x0C)?,
            max_packet_length: field(0x10)?,
            mode: field(0x14)?,
        })
    }
}

/// How the phone ended the transfer of an image.
///
/// The original code does not look at the status. A phone that refuses the
/// image also ends the transfer, with a status that is not zero, and then
/// does not answer the request to start it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndOfImage {
    /// Number of the image that the phone asked for, when the packet holds it.
    pub image_id: Option<u32>,
    /// Zero when the phone accepted the image, when the packet holds it.
    pub status: Option<u32>,
}

impl EndOfImage {
    /// Whether the phone reports that it accepted the image.
    pub fn accepted(&self) -> bool {
        self.status == Some(0)
    }
}

fn short(packet: &[u8], needed: usize) -> Error {
    Error::ShortAnswer {
        needed,
        received: packet.len(),
    }
}

fn command_packet(command: SaharaCommand, body: &[u8]) -> Vec<u8> {
    let length = u32::try_from(8 + body.len()).unwrap_or(u32::MAX);
    let mut packet = Vec::with_capacity(8 + body.len());
    packet.extend_from_slice(&(command as u32).to_le_bytes());
    packet.extend_from_slice(&length.to_le_bytes());
    packet.extend_from_slice(body);
    packet
}

fn hello_response_packet(mode: SaharaMode) -> Vec<u8> {
    // Version 2, lowest accepted version 1, status 0 (in the place where the
    // hello of the phone has its largest packet length), the mode, and six
    // reserved words.
    let mut body = [0u8; 0x28];
    body[0x00..0x04].copy_from_slice(&2u32.to_le_bytes());
    body[0x04..0x08].copy_from_slice(&1u32.to_le_bytes());
    body[0x0C..0x10].copy_from_slice(&(mode as u32).to_le_bytes());
    command_packet(SaharaCommand::HelloResponse, &body)
}

/// Where the bytes of an image come from.
trait ImageSource {
    /// Copies the bytes from `offset` on into `buffer` and returns how many
    /// there were. Less than the buffer holds means that the image ends.
    fn read_at(&mut self, offset: u32, buffer: &mut [u8]) -> io::Result<usize>;
}

impl ImageSource for &[u8] {
    fn read_at(&mut self, offset: u32, buffer: &mut [u8]) -> io::Result<usize> {
        let rest = usize::try_from(offset)
            .ok()
            .and_then(|offset| self.get(offset..))
            .unwrap_or_default();
        let count = rest.len().min(buffer.len());
        buffer[..count].copy_from_slice(&rest[..count]);
        Ok(count)
    }
}

impl ImageSource for File {
    fn read_at(&mut self, offset: u32, buffer: &mut [u8]) -> io::Result<usize> {
        self.seek(SeekFrom::Start(u64::from(offset)))?;
        let mut count = 0;
        while count < buffer.len() {
            match self.read(&mut buffer[count..]) {
                Ok(0) => break,
                Ok(read) => count += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(count)
    }
}

/// What the boot ROM tells about the chip of the phone in command mode. The
/// serial number and the hardware ID are the bytes as the phone sent them:
/// numbers with the lowest byte first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChipInfo {
    /// The hashes of the root keys that the phone accepts a programmer from.
    pub root_key_hashes: Vec<[u8; HASH_SIZE]>,
    /// The serial number of the chip.
    pub serial_number: Option<Vec<u8>>,
    /// The hardware ID of the chip.
    pub hardware_id: Option<Vec<u8>>,
}

/// A conversation in Sahara.
#[derive(Debug)]
pub struct Sahara<'a, T> {
    serial: &'a mut QualcommSerial<T>,
    hello: Option<SaharaHello>,
}

impl<'a, T: Transport> Sahara<'a, T> {
    /// Starts to speak Sahara on a connection. Sahara has no frames, so
    /// framing is switched off in both directions, and it stays off when
    /// this value is dropped.
    pub fn new(serial: &'a mut QualcommSerial<T>) -> Self {
        serial.set_encode_commands(false);
        serial.set_decode_responses(false);
        Self {
            serial,
            hello: None,
        }
    }

    /// The hello packet of the phone, once one of the operations that start
    /// with it has received it.
    pub fn hello(&self) -> Option<SaharaHello> {
        self.hello
    }

    fn receive_hello(&mut self) -> Result<SaharaHello> {
        let packet = self
            .serial
            .get_response(Some(&SaharaCommand::HelloRequest.pattern()))?;
        let hello = SaharaHello::parse(&packet)?;
        self.hello = Some(hello);
        Ok(hello)
    }

    /// Reads a packet and checks that it is of the kind that has to come.
    fn expect_packet(&mut self, expected: SaharaCommand) -> Result<Vec<u8>> {
        let packet = self.serial.get_response(None)?;
        let received = le::read_u32(&packet, 0).map_err(|_| short(&packet, 4))?;
        if received != expected as u32 {
            return Err(Error::BadConnection(BadAnswer::UnexpectedCommand {
                expected,
                received,
            }));
        }
        Ok(packet)
    }

    /// Asks a phone that is in command mode for the hashes of its root keys.
    /// Port of `GetRKHs`.
    ///
    /// The phone first tells the length of its answer. A length that is not
    /// a multiple of 32 gives the whole hashes only, and a length below 32
    /// gives an empty list.
    pub fn get_rkhs(&mut self) -> Result<Vec<[u8; HASH_SIZE]>> {
        let (size, data) = self.execute(EXECUTE_READ_ROOT_KEY_HASHES)?;
        data.get(..size / HASH_SIZE * HASH_SIZE)
            .ok_or_else(|| short(&data, size / HASH_SIZE * HASH_SIZE))?
            .as_chunks::<HASH_SIZE>()
            .0
            .iter()
            .map(|hash| Ok(*hash))
            .collect()
    }

    /// Runs a client command of a phone that is in command mode. Gives the
    /// length that the phone announced and what it sent.
    fn execute(&mut self, command: u32) -> Result<(usize, Vec<u8>)> {
        let request = command.to_le_bytes();
        self.serial
            .send_data(&command_packet(SaharaCommand::ExecuteRequest, &request))?;
        let response = self.expect_packet(SaharaCommand::ExecuteResponse)?;
        let length = le::read_u32(&response, 0x0C).map_err(|_| short(&response, 0x10))?;

        self.serial
            .send_data(&command_packet(SaharaCommand::ExecuteData, &request))?;
        if length > MAX_BUFFER_SIZE {
            return Err(Error::TooLarge(length));
        }
        let size = usize::try_from(length).map_err(|_| Error::TooLarge(length))?;
        Ok((size, self.serial.get_response_sized(None, size)?))
    }

    /// Waits for the hello of the phone and switches it to command mode.
    fn enter_command_mode(&mut self) -> Result<()> {
        self.receive_hello()?;
        self.serial
            .send_data(&hello_response_packet(SaharaMode::Command))?;
        self.expect_packet(SaharaCommand::CommandReady)?;
        Ok(())
    }

    /// Waits for the hello of the phone, switches it to command mode and
    /// asks for the hash of its first root key. Port of `GetRKH`.
    pub fn get_rkh(&mut self) -> Result<[u8; HASH_SIZE]> {
        self.enter_command_mode()?;
        self.get_rkhs()?
            .first()
            .copied()
            .ok_or(Error::NoRootKeyHash)
    }

    /// Waits for the hello of the phone, asks in command mode what the boot
    /// ROM tells about the chip, and switches back to the mode in which the
    /// phone waits for an image. The phone says hello again after that. That
    /// hello is not read here: what comes next, such as a programmer, starts
    /// as it does on a phone that was just connected.
    ///
    /// This is not in the original, which asks for the root key hash only
    /// and leaves the phone in command mode.
    ///
    /// The hashes have to come. The serial number and the hardware ID are
    /// asked for after them, and what does not come is left out: a boot ROM
    /// that does not know a command takes no more commands after it.
    pub fn chip_info(&mut self) -> Result<ChipInfo> {
        self.enter_command_mode()?;
        let root_key_hashes = self.get_rkhs()?;
        let serial_number = self.execute(EXECUTE_READ_SERIAL_NUMBER).ok();
        let hardware_id = serial_number
            .as_ref()
            .and_then(|_| self.execute(EXECUTE_READ_HARDWARE_ID).ok());
        let pending = (SaharaMode::ImageTransferPending as u32).to_le_bytes();
        self.serial
            .send_data(&command_packet(SaharaCommand::SwitchMode, &pending))?;
        Ok(ChipInfo {
            root_key_hashes,
            serial_number: serial_number.map(|(_, data)| data),
            hardware_id: hardware_id.map(|(_, data)| data),
        })
    }

    /// Waits for the hello of the phone and hands it the parts of `image`
    /// that it asks for, until it ends the transfer. Port of `SendImage`.
    ///
    /// These habits of the original code are kept, because they decide what
    /// goes to the phone:
    ///
    /// - The phone always gets as many bytes as it asked for. When it asks
    ///   for more than the image has left, the rest is zero, or, when the
    ///   request before had the same length, what was sent then.
    /// - Any end of the transfer counts as success; see [`EndOfImage`].
    pub fn send_image(&mut self, image: &[u8]) -> Result<EndOfImage> {
        self.transfer_image(|| Ok(image))
    }

    /// Like [`send_image`](Self::send_image), with the image in a file.
    ///
    /// Like the original code, this opens the file only after it has answered
    /// the hello of the phone.
    pub fn send_image_file(&mut self, path: impl AsRef<Path>) -> Result<EndOfImage> {
        self.transfer_image(|| File::open(path))
    }

    fn transfer_image<S: ImageSource>(
        &mut self,
        open: impl FnOnce() -> io::Result<S>,
    ) -> Result<EndOfImage> {
        self.receive_hello()?;
        self.serial
            .send_data(&hello_response_packet(SaharaMode::ImageTransferPending))?;

        let mut source = open()?;
        let mut buffer: Vec<u8> = Vec::new();
        loop {
            let request = self.serial.get_response(None)?;
            let command = le::read_u32(&request, 0).map_err(|_| short(&request, 4))?;
            if command == SaharaCommand::EndTransfer as u32 {
                return Ok(EndOfImage {
                    image_id: le::read_u32(&request, 0x08).ok(),
                    status: le::read_u32(&request, 0x0C).ok(),
                });
            }
            if command != SaharaCommand::ReadData as u32 {
                return Err(Error::BadConnection(BadAnswer::UnexpectedCommand {
                    expected: SaharaCommand::ReadData,
                    received: command,
                }));
            }
            let offset = le::read_u32(&request, 0x0C).map_err(|_| short(&request, 0x14))?;
            let length = le::read_u32(&request, 0x10).map_err(|_| short(&request, 0x14))?;

            if length > MAX_BUFFER_SIZE {
                return Err(Error::TooLarge(length));
            }
            let size = usize::try_from(length).map_err(|_| Error::TooLarge(length))?;
            // A buffer of the same size is used again as it is, with the
            // bytes of the request before; see `send_image`.
            if buffer.len() != size {
                buffer = Vec::new();
                buffer
                    .try_reserve_exact(size)
                    .map_err(|_| Error::OutOfMemory(size))?;
                buffer.resize(size, 0);
            }
            source.read_at(offset, &mut buffer)?;
            self.serial.send_data(&buffer)?;
        }
    }

    /// Waits for the hello of the phone, answers it and waits for the first
    /// request for a part of the image. Port of `Handshake`.
    ///
    /// That request is read and dropped, so an image cannot be sent after
    /// this: [`send_image`](Self::send_image) starts with the hello itself.
    pub fn handshake(&mut self) -> Result<SaharaHello> {
        let hello = self.receive_hello()?;
        self.serial.send_command(
            &hello_response_packet(SaharaMode::ImageTransferPending),
            Some(&SaharaCommand::ReadData.pattern()),
        )?;
        Ok(hello)
    }

    /// Asks the phone to start Sahara again. Port of `ResetSahara`.
    pub fn reset(&mut self) -> Result<()> {
        self.serial.send_command(
            &command_packet(SaharaCommand::ResetRequest, &[]),
            Some(&SaharaCommand::ResetResponse.pattern()),
        )?;
        Ok(())
    }

    /// Asks the phone to go to another mode. Port of `SwitchMode`.
    ///
    /// The packet that has to come back depends on the mode. For
    /// [`SaharaMode::ImageTransferComplete`] any packet is accepted.
    pub fn switch_mode(&mut self, mode: SaharaMode) -> Result<()> {
        let expected = match mode {
            SaharaMode::ImageTransferPending => Some(SaharaCommand::EndTransfer),
            SaharaMode::MemoryDebug => Some(SaharaCommand::MemoryDebug),
            SaharaMode::Command => Some(SaharaCommand::CommandReady),
            SaharaMode::ImageTransferComplete => None,
        };
        let pattern = expected.map(SaharaCommand::pattern);
        self.serial.send_command(
            &command_packet(SaharaCommand::SwitchMode, &(mode as u32).to_le_bytes()),
            pattern.as_ref().map(<[u8; 4]>::as_slice),
        )?;
        Ok(())
    }

    /// Tells the phone that the image is complete, which makes it start the
    /// programmer. Port of `StartProgrammer`.
    ///
    /// The request is sent up to three times when no usable answer comes.
    pub fn start_programmer(&mut self) -> Result<()> {
        let done = command_packet(SaharaCommand::DoneRequest, &[]);
        let mut attempt = 1;
        loop {
            match self
                .serial
                .send_command(&done, Some(&SaharaCommand::DoneResponse.pattern()))
            {
                Ok(_) => return Ok(()),
                Err(error) if error.is_bad_connection() && attempt < START_ATTEMPTS => {
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Sends a programmer and starts it. Port of `LoadProgrammer`.
    pub fn load_programmer(&mut self, image: &[u8]) -> Result<EndOfImage> {
        let end = self.send_image(image)?;
        self.start_programmer()?;
        Ok(end)
    }

    /// Like [`load_programmer`](Self::load_programmer), with the programmer
    /// in a file.
    pub fn load_programmer_file(&mut self, path: impl AsRef<Path>) -> Result<EndOfImage> {
        let end = self.send_image_file(path)?;
        self.start_programmer()?;
        Ok(end)
    }
}

#[cfg(test)]
mod tests {
    use wpi_transport::TransportError;
    use wpi_transport::testing::{Event, RespondingTransport, ScriptedTransport};

    use super::*;

    fn packet(command: u32, body: &[u32]) -> Vec<u8> {
        let mut packet = Vec::new();
        packet.extend(command.to_le_bytes());
        packet.extend((8 + 4 * body.len() as u32).to_le_bytes());
        for word in body {
            packet.extend(word.to_le_bytes());
        }
        packet
    }

    fn hello() -> Vec<u8> {
        packet(1, &[2, 1, 0x400, 0, 0, 0, 0, 0, 0, 0])
    }

    fn read_data(offset: u32, length: u32) -> Vec<u8> {
        packet(3, &[13, offset, length])
    }

    #[test]
    fn packets_are_built_like_the_original() {
        assert_eq!(
            command_packet(SaharaCommand::DoneRequest, &[]),
            [5, 0, 0, 0, 8, 0, 0, 0]
        );
        let response = hello_response_packet(SaharaMode::Command);
        assert_eq!(response.len(), 0x30);
        assert_eq!(
            &response[..0x18],
            [
                2, 0, 0, 0, 0x30, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0
            ]
        );
        assert!(response[0x18..].iter().all(|&byte| byte == 0));
    }

    #[test]
    fn the_image_is_sent_in_the_parts_the_phone_asks_for() {
        let image: Vec<u8> = (0..=255).collect();
        let mut phone = ScriptedTransport::new([
            hello(),
            read_data(0, 0x10),
            read_data(0x80, 0x20),
            read_data(0xF8, 0x10),
            read_data(0xFC, 0x10),
            read_data(0x200, 0x08),
            packet(4, &[13, 0]),
        ]);
        let mut serial = QualcommSerial::new(&mut phone);
        let mut sahara = Sahara::new(&mut serial);
        let end = sahara.send_image(&image).unwrap();
        assert!(end.accepted());
        assert_eq!(end.image_id, Some(13));
        assert_eq!(
            sahara.hello(),
            Some(SaharaHello {
                protocol_version: 2,
                supported_version: 1,
                max_packet_length: 0x400,
                mode: 0
            })
        );

        let written = phone.written();
        assert_eq!(written.len(), 6);
        assert_eq!(
            written[0],
            hello_response_packet(SaharaMode::ImageTransferPending)
        );
        assert_eq!(written[1], &image[..0x10]);
        assert_eq!(written[2], &image[0x80..0xA0]);
        // Past the end of the image: zeros in a new buffer.
        let mut tail = image[0xF8..].to_vec();
        tail.resize(0x10, 0);
        assert_eq!(written[3], tail);
        // A request of the same length uses the buffer again: the rest is
        // what the request before left there.
        let mut stale = image[0xFC..].to_vec();
        stale.extend_from_slice(&tail[4..]);
        assert_eq!(written[4], stale);
        assert_eq!(written[5], [0; 8]);
    }

    #[test]
    fn a_refused_image_still_ends_the_transfer() {
        let mut phone = ScriptedTransport::new([hello(), packet(4, &[13, 0x1B])]);
        let mut serial = QualcommSerial::new(&mut phone);
        let end = Sahara::new(&mut serial).send_image(&[1, 2, 3]).unwrap();
        assert!(!end.accepted());
        assert_eq!(end.status, Some(0x1B));
    }

    #[test]
    fn a_short_hello_is_not_answered() {
        let mut phone = ScriptedTransport::new([hello()[..0x10].to_vec()]);
        let mut serial = QualcommSerial::new(&mut phone);
        assert!(matches!(
            Sahara::new(&mut serial).send_image(&[0; 4]),
            Err(Error::ShortAnswer {
                needed: 0x18,
                received: 0x10
            })
        ));
        assert!(phone.written().is_empty());
    }

    #[test]
    fn an_unexpected_packet_stops_the_transfer() {
        let mut phone = ScriptedTransport::new([hello(), packet(8, &[])]);
        let mut serial = QualcommSerial::new(&mut phone);
        assert!(matches!(
            Sahara::new(&mut serial).send_image(&[0; 4]),
            Err(Error::BadConnection(BadAnswer::UnexpectedCommand {
                expected: SaharaCommand::ReadData,
                received: 8
            }))
        ));
    }

    #[test]
    fn a_request_for_nothing_or_for_too_much_is_refused() {
        let mut phone = ScriptedTransport::new([hello(), read_data(0, 0)]);
        let mut serial = QualcommSerial::new(&mut phone);
        assert!(matches!(
            Sahara::new(&mut serial).send_image(&[0; 4]),
            Err(Error::EmptyCommand)
        ));
        assert_eq!(phone.written().len(), 1);

        let mut phone = ScriptedTransport::new([hello(), read_data(0, 0x8000_0000)]);
        let mut serial = QualcommSerial::new(&mut phone);
        assert!(matches!(
            Sahara::new(&mut serial).send_image(&[0; 4]),
            Err(Error::TooLarge(0x8000_0000))
        ));
    }

    #[test]
    fn a_missing_file_fails_after_the_hello() {
        let mut phone = ScriptedTransport::new([hello(), read_data(0, 4)]);
        let mut serial = QualcommSerial::new(&mut phone);
        let result = Sahara::new(&mut serial).send_image_file("no/such/programmer.ede");
        assert!(matches!(result, Err(Error::Io(_))));
        assert_eq!(phone.written().len(), 1);
        assert_eq!(phone.unread(), 1);
    }

    #[test]
    fn root_key_hashes_come_in_the_announced_length() {
        let hashes: Vec<u8> = (0..0x60).collect();
        let mut phone = ScriptedTransport::new([
            hello(),
            packet(0x0B, &[]),
            packet(0x0E, &[3, 0x60]),
            hashes.clone(),
        ]);
        let mut serial = QualcommSerial::new(&mut phone);
        let hash = Sahara::new(&mut serial).get_rkh().unwrap();
        assert_eq!(hash, hashes[..0x20]);
        assert_eq!(
            phone.written(),
            [
                hello_response_packet(SaharaMode::Command),
                vec![0x0D, 0, 0, 0, 0x0C, 0, 0, 0, 3, 0, 0, 0],
                vec![0x0F, 0, 0, 0, 0x0C, 0, 0, 0, 3, 0, 0, 0],
            ]
        );
        assert_eq!(
            phone.events().last(),
            Some(&Event::Read {
                max: 0x60,
                data: hashes
            })
        );
    }

    #[test]
    fn the_chip_is_asked_and_the_phone_is_left_to_say_hello_again() {
        let hashes: Vec<u8> = (0..0x20).collect();
        let mut phone = ScriptedTransport::new([
            hello(),
            packet(0x0B, &[]),
            packet(0x0E, &[3, 0x20]),
            hashes.clone(),
            packet(0x0E, &[1, 4]),
            vec![0x8C, 0xDC, 0x4C, 0x5B],
            packet(0x0E, &[2, 8]),
            vec![1, 2, 3, 4, 5, 6, 7, 8],
            // The hello after the switch, which is for whoever comes next.
            hello(),
        ]);
        let mut serial = QualcommSerial::new(&mut phone);
        let info = Sahara::new(&mut serial).chip_info().unwrap();
        assert_eq!(info.root_key_hashes[0][..], hashes[..]);
        assert_eq!(info.serial_number, Some(vec![0x8C, 0xDC, 0x4C, 0x5B]));
        assert_eq!(info.hardware_id, Some(vec![1, 2, 3, 4, 5, 6, 7, 8]));
        assert_eq!(
            phone.written().last().unwrap(),
            &[0x0C, 0, 0, 0, 0x0C, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(phone.unread(), 1, "the new hello is not read");
    }

    #[test]
    fn a_boot_rom_without_a_serial_number_still_gives_its_hashes() {
        // It answers the question it does not know with the end of the
        // transfer, and is not asked anything more.
        let mut phone = ScriptedTransport::new([
            hello(),
            packet(0x0B, &[]),
            packet(0x0E, &[3, 0x20]),
            vec![0xAA; 0x20],
            packet(0x04, &[13, 1]),
        ]);
        let mut serial = QualcommSerial::new(&mut phone);
        let info = Sahara::new(&mut serial).chip_info().unwrap();
        assert_eq!(info.root_key_hashes, [[0xAA; 0x20]]);
        assert_eq!(info.serial_number, None);
        assert_eq!(info.hardware_id, None);
        let asked: Vec<u8> = phone.written().iter().map(|packet| packet[8]).collect();
        assert_eq!(asked[1..], [3, 3, 1, 0], "the hardware ID is not asked for");
    }

    #[test]
    fn hashes_that_do_not_arrive_are_an_error() {
        let mut phone = ScriptedTransport::new([packet(0x0E, &[3, 0x40]), vec![0xAA; 0x30]]);
        let mut serial = QualcommSerial::new(&mut phone);
        assert!(matches!(
            Sahara::new(&mut serial).get_rkhs(),
            Err(Error::ShortAnswer {
                needed: 0x40,
                received: 0x30
            })
        ));

        let mut phone = ScriptedTransport::new([packet(0x0E, &[3, 0x10]), vec![0xAA; 0x10]]);
        let mut serial = QualcommSerial::new(&mut phone);
        assert!(Sahara::new(&mut serial).get_rkhs().unwrap().is_empty());

        let mut phone = ScriptedTransport::new([packet(0x0E, &[3, 0])]);
        let mut serial = QualcommSerial::new(&mut phone);
        assert!(matches!(
            Sahara::new(&mut serial).get_rkhs(),
            Err(Error::BadConnection(BadAnswer::NoRoom))
        ));
        assert_eq!(phone.events().last(), Some(&Event::FlushInput));
    }

    #[test]
    fn the_start_is_asked_for_three_times() {
        let mut phone = ScriptedTransport::default();
        let mut serial = QualcommSerial::new(&mut phone);
        let error = Sahara::new(&mut serial).start_programmer().unwrap_err();
        assert!(matches!(
            error,
            Error::BadConnection(BadAnswer::Receive(TransportError::Timeout))
        ));
        assert_eq!(phone.written(), [[5, 0, 0, 0, 8, 0, 0, 0]; 3]);

        let mut phone = ScriptedTransport::default();
        phone.silence().answer(packet(6, &[0]));
        let mut serial = QualcommSerial::new(&mut phone);
        Sahara::new(&mut serial).start_programmer().unwrap();
        assert_eq!(phone.written().len(), 2);
    }

    #[test]
    fn a_broken_connection_is_not_tried_again() {
        let mut phone = ScriptedTransport::default();
        phone.disconnect_after_writes(0);
        let mut serial = QualcommSerial::new(&mut phone);
        assert!(matches!(
            Sahara::new(&mut serial).start_programmer(),
            Err(Error::Transport(TransportError::Disconnected))
        ));
        assert!(phone.events().is_empty());
    }

    #[test]
    fn a_programmer_is_loaded_by_a_phone_that_follows_the_protocol() {
        let image: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        let expected = image.clone();
        let mut received = vec![0u8; image.len()];
        let mut requests = vec![(0u32, 0x34u32), (0x34, 0x100), (0x134, 4692)].into_iter();
        let mut current = None;
        let mut started = false;
        let mut phone = RespondingTransport::new(|data: &[u8]| {
            if data.starts_with(&[5, 0, 0, 0]) {
                started = true;
                return vec![packet(6, &[0])];
            }
            if let Some((offset, length)) = current.take() {
                assert_eq!(data.len(), length as usize);
                received[offset as usize..][..data.len()].copy_from_slice(data);
            }
            match requests.next() {
                Some((offset, length)) => {
                    current = Some((offset, length));
                    vec![read_data(offset, length)]
                }
                None => vec![packet(4, &[13, 0])],
            }
        });
        // The phone talks first.
        let mut greeted = WithHello {
            inner: &mut phone,
            hello: Some(hello()),
        };
        let mut serial = QualcommSerial::new(&mut greeted);
        let end = Sahara::new(&mut serial).load_programmer(&image).unwrap();
        assert!(end.accepted());
        drop(phone);
        assert!(started);
        assert_eq!(received, expected);
    }

    /// Hands out a hello before the answers of the phone behind it.
    struct WithHello<'a, T> {
        inner: &'a mut T,
        hello: Option<Vec<u8>>,
    }

    impl<T: Transport> Transport for WithHello<'_, T> {
        fn write(&mut self, data: &[u8]) -> wpi_transport::Result<()> {
            self.inner.write(data)
        }

        fn read(&mut self, buffer: &mut [u8]) -> wpi_transport::Result<usize> {
            match self.hello.take() {
                Some(hello) => {
                    buffer[..hello.len()].copy_from_slice(&hello);
                    Ok(hello.len())
                }
                None => self.inner.read(buffer),
            }
        }

        fn set_timeouts(
            &mut self,
            read: Option<std::time::Duration>,
            write: Option<std::time::Duration>,
        ) -> wpi_transport::Result<()> {
            self.inner.set_timeouts(read, write)
        }

        fn flush_input(&mut self) -> wpi_transport::Result<()> {
            self.inner.flush_input()
        }
    }
}
