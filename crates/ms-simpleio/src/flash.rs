//! Sending a whole image to the phone, and single files.
//!
//! The original never got to this. How it works was taken from what
//! Microsoft's own flashing library sends, and from what two boot loaders, an
//! older and a newer one, do with it.
//!
//! The image goes out as it is, cut into packets: a fixed amount of data, its
//! length, the number of the packet and a checksum. The phone answers a
//! packet when it wants the next one. A packet that is not full is the last
//! one, so an image that ends with a full packet is followed by one without
//! data. The phone checks the platform, the signature and the hashes while
//! the data comes in, and restarts when everything is written.
//!
//! When the connection breaks, the phone keeps the packets that it has and
//! drops the one that was coming in. Asked for its id it says how far it got,
//! and it goes on when the command that started the transfer comes again.
//!
//! A command has one byte. A phone that waits for one and gets more restarts
//! its USB controller, so it is gone from the bus for a moment. The same
//! happens to the first transfer after one that failed: the phone forgets how
//! much it may ask for at a time until it is connected again, and takes that
//! for a broken connection.
//!
//! The newer boot loader also knows a fast transfer. Its packets can be
//! larger, are not checked and get no answer. A Lumia 640 asked for packets of
//! the same size, and the fast transfer was not faster than the normal one.

use std::fmt;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::thread;
use std::time::Duration;

use wpi_bytes::{checksum, le};
use wpi_ffu::{Ffu, ImageSource};
use wpi_transport::{Transport, TransportError};

use crate::{DeviceId, Error, SimpleIo, SioOpcode, read_prefixed_string};

/// Bytes of data in a packet.
const PACKET_DATA_SIZE: usize = 0x4_0000;

/// Most bytes of data in a packet of a fast transfer.
const MAX_PACKET_DATA_SIZE: usize = 0x80_0000;

/// What follows the data of a packet: its length, the number of the packet
/// and a checksum over everything before it.
const PACKET_TRAILER_SIZE: usize = 12;

/// Size of the transfers that a packet is cut into, and of the buffer for
/// what the phone says in between.
const TRANSFER_SIZE: usize = 16_376;

/// How long the phone may take for a transfer while an image goes out. It
/// answers only after it has written what it got before.
const FLASH_TIMEOUT: Duration = Duration::from_secs(60);

/// How long the phone may take to say what it is before a flash.
const ID_TIMEOUT: Duration = Duration::from_secs(2);

/// How often it is asked.
const ID_ATTEMPTS: u32 = 3;

/// How long to wait for what the phone says when it gives up a transfer.
const MESSAGE_TIMEOUT: Duration = Duration::from_secs(1);

/// How long to look for such a message after each packet of a fast transfer.
const POLL_TIMEOUT: Duration = Duration::from_millis(1);

/// How long a transfer may take that only gets the phone out of a packet.
const JUNK_TIMEOUT: Duration = Duration::from_millis(100);

/// How long the phone is left alone after that.
pub(crate) const JUNK_PAUSE: Duration = Duration::from_secs(1);

/// How often a packet is sent before the flash fails. The phone refuses one
/// when its checksum is wrong. Microsoft's library sends it without end.
const PACKET_ATTEMPTS: u32 = 10;

/// How often the connection may break before the phone got any further.
const RECONNECTS: u32 = 3;

/// Most characters that the name of a file may have. Its length has to fit
/// into seven bits, as a number of bytes.
const MAX_FILE_NAME: usize = 63;

/// Why the phone gave up a transfer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FlashError {
    /// The number of the event that the phone logged before it gave up. Zero
    /// when it logged none.
    pub code: u16,
    /// What the phone wrote with it. Often this is empty.
    pub text: String,
}

impl FlashError {
    /// What the code means, as far as it is known.
    pub fn description(&self) -> &'static str {
        match self.code {
            8 => "the store header is not valid",
            9 => "there is not enough memory for the write descriptors",
            11 => "the write descriptors could not be read",
            12 => "a block could not be read",
            13 => "a block could not be written",
            14 => "the checksum of a packet is wrong",
            15 => "the security header could not be read",
            16 => "the security header is not valid",
            17 => "the padding of the security header is too short",
            18 => "the image header is not valid",
            19 => "the padding of the image header is too short",
            20 => "the data could not be buffered",
            21 => "there is more data than the headers describe",
            22 => "the image is for another platform",
            23 => "the hash of the data is wrong",
            24 => "the signature of the image is not accepted",
            26 => "the transfer got out of step",
            27 => "the boot configuration could not be read",
            28 => "the write descriptors are not valid",
            29 => "the anti-theft check failed",
            32 => "the check for removable media failed",
            33 => "the optimized settings could not be used",
            _ => "unknown error",
        }
    }
}

impl fmt::Display for FlashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error {}, {}", self.code, self.description())?;
        if self.text.is_empty() {
            Ok(())
        } else {
            write!(f, " ({})", self.text)
        }
    }
}

/// What the phone says while packets go out.
enum Message {
    /// It wants the next packet, or it is done.
    Ack,
    /// A line of its log, with what went wrong if the line says that.
    Log(Option<FlashError>),
    /// It gave up.
    Error,
    /// Nothing.
    Empty,
    /// It wants the packet again.
    Other,
}

impl Message {
    fn parse(answer: &[u8]) -> Self {
        let Some(first) = answer.first() else {
            return Self::Empty;
        };
        match SioOpcode::from_byte(*first) {
            Some(SioOpcode::Ack) => Self::Ack,
            Some(SioOpcode::Log) => Self::Log(logged_error(answer)),
            Some(SioOpcode::Error) => Self::Error,
            _ => Self::Other,
        }
    }
}

/// Reads a line of the log of the phone. `None` when it is no error.
///
/// Such a line describes an event the way Windows does: its number, a
/// version, a channel, a level, an opcode, a task and keywords. A text
/// follows, which may be empty.
fn logged_error(line: &[u8]) -> Option<FlashError> {
    /// The highest level that is an error. The ones above it are warnings
    /// and less.
    const ERROR_LEVEL: u8 = 2;

    let code = le::read_u16(line, 1).ok()?;
    let level = *line.get(5)?;
    let text = line
        .get(17..)
        .and_then(|text| read_prefixed_string(text).ok())
        .unwrap_or_default();
    (level <= ERROR_LEVEL).then_some(FlashError { code, text })
}

/// How a transfer goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Flow {
    /// Bytes of data in a packet.
    data_size: usize,
    /// Size of the transfers that a packet is cut into.
    transfer_size: usize,
    /// Whether the phone takes the packets without a check and without an
    /// answer. It only says something when it gives up.
    fast: bool,
}

impl Flow {
    const NORMAL: Self = Self {
        data_size: PACKET_DATA_SIZE,
        transfer_size: TRANSFER_SIZE,
        fast: false,
    };

    /// What Microsoft's library takes for a phone that knows the compatible
    /// fast transfer. Such a phone is not asked.
    const COMPATIBLE: Self = Self {
        data_size: MAX_PACKET_DATA_SIZE,
        transfer_size: 8_388_600,
        fast: true,
    };

    /// Reads what the phone answers to the start of a fast transfer: the
    /// length of the answer and the two sizes.
    fn parse(answer: &[u8]) -> Result<Self, Error> {
        let number = |at| le::read_u32(answer, at).map_err(|_| Error::BadAnswer);
        let flow = Self {
            transfer_size: number(5)? as usize,
            data_size: number(9)? as usize,
            fast: true,
        };
        let makes_sense = answer.first() == Some(&u8::from(SioOpcode::DeviceParams))
            && number(1)? == 13
            && flow.transfer_size >= TRANSFER_SIZE
            && (PACKET_DATA_SIZE..=MAX_PACKET_DATA_SIZE).contains(&flow.data_size)
            && flow.data_size.is_multiple_of(PACKET_DATA_SIZE);
        makes_sense.then_some(flow).ok_or(Error::BadAnswer)
    }
}

/// Fills up a packet that has `length` bytes of data.
fn seal(packet: &mut [u8], length: usize, number: u32, with_checksum: bool) {
    let checksum_at = packet.len() - 4;
    let (data, trailer) = packet.split_at_mut(packet.len() - PACKET_TRAILER_SIZE);
    data[length..].fill(0);
    trailer[..4].copy_from_slice(&(length as u32).to_le_bytes());
    trailer[4..8].copy_from_slice(&number.to_le_bytes());
    let checksum = if with_checksum {
        checksum::crc32(&packet[..checksum_at])
    } else {
        0
    };
    packet[checksum_at..].copy_from_slice(&checksum.to_le_bytes());
}

/// What goes to the phone in packets.
struct Outgoing<S> {
    source: S,
    total: u64,
    /// How much of it the phone has.
    done: u64,
    /// The number of the packet that comes next.
    number: u32,
}

impl<S> Outgoing<S> {
    /// Goes to where the phone says that it is.
    fn go_on_at(&mut self, position: i64) -> Result<(), Error> {
        const PACKET: u64 = PACKET_DATA_SIZE as u64;
        // It may have the packet that was on its way when the connection
        // broke, but nothing after it.
        let most = self.total.min(self.done + PACKET);
        let done = u64::try_from(position)
            .ok()
            .filter(|done| *done <= most && done.is_multiple_of(PACKET));
        let number = done.and_then(|done| u32::try_from(done / PACKET).ok());
        let (Some(done), Some(number)) = (done, number) else {
            return Err(Error::WrongPosition {
                sent: self.done,
                reported: position,
            });
        };
        self.done = done;
        self.number = number;
        Ok(())
    }
}

impl<T: Transport> SimpleIo<T> {
    /// Flashes an FFU image. This erases the phone, and the phone restarts
    /// afterwards.
    ///
    /// With `fast` the packets go out without a checksum and nobody waits for
    /// an answer to them, if the phone knows that. The phone still checks the
    /// hashes of the image. A fast transfer cannot go on after the connection
    /// broke, so a normal one starts again from the beginning.
    ///
    /// `progress` is called after every packet with the number of bytes that
    /// the phone has and the size of the image.
    ///
    /// When the connection breaks, `reconnect` gets it and has to return a
    /// new one to the same phone. It should close the old one first and wait
    /// for the phone as long as it likes. The flash then goes on where the
    /// phone says that it stopped, which is the start when the phone was
    /// restarted.
    ///
    /// After [`Error::Flash`] the phone is still in its boot loader and takes
    /// another image. The connection breaks once when that one starts, so
    /// `reconnect` has to work then.
    pub fn flash_ffu<S: ImageSource>(
        mut self,
        ffu: Ffu<S>,
        mut fast: bool,
        mut progress: Option<&mut dyn FnMut(u64, u64)>,
        mut reconnect: impl FnMut(T) -> Result<T, TransportError>,
    ) -> Result<(), Error> {
        // A flash sends the whole image. Never start one with an image that
        // is not all there.
        if ffu.is_partial() {
            return Err(Error::Ffu(wpi_ffu::Error::PartialImage));
        }
        let mut image = Outgoing {
            total: ffu.total_size(),
            source: ffu.into_source(),
            done: 0,
            number: 0,
        };
        let mut report = |done, total| {
            if let Some(progress) = progress.as_mut() {
                progress(done, total);
            }
        };

        let mut phone = self.get_ready();
        if let Err(Error::BadConnection(TransportError::Disconnected)) = phone {
            // It was in a packet, and what got it out of there made it leave.
            self.transport = reconnect(self.transport).map_err(Error::BadConnection)?;
            self.say_hello()?;
            phone = self.get_ready();
        }
        let mut phone = phone?;
        if fast {
            // It has to be asked many times before it says that it knows the
            // fast transfer.
            phone = self.id_v2()?;
            fast = phone.supports_fast_flash || phone.supports_compat_fast_flash;
        }
        let mut furthest = 0;
        let mut reconnects = 0;
        let mut result = self.send(&phone, &mut image, fast, &mut report);
        while let Err(Error::BadConnection(error)) = result {
            if image.done > furthest {
                furthest = image.done;
                reconnects = 0;
            }
            if reconnects == RECONNECTS {
                return Err(Error::BadConnection(error));
            }
            reconnects += 1;
            self.transport = reconnect(self.transport).map_err(Error::BadConnection)?;
            result = self.go_on(&phone, &mut image, &mut fast, &mut report);
        }
        // The phone has everything, so there is nothing to go on with when
        // the connection breaks from here on.
        self.finish(result?)
    }

    /// Starts the transfer of an image, or goes on with it, and sends what
    /// the phone does not have.
    fn send<S: Read + Seek>(
        &mut self,
        phone: &DeviceId,
        image: &mut Outgoing<S>,
        fast: bool,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<Flow, Error> {
        self.set_limit(FLASH_TIMEOUT)?;
        let flow = if fast {
            self.start_fast(phone)?
        } else {
            self.command(SioOpcode::Flash)?;
            Flow::NORMAL
        };
        self.send_packets(flow, image, progress)?;
        Ok(flow)
    }

    fn start_fast(&mut self, phone: &DeviceId) -> Result<Flow, Error> {
        self.command(SioOpcode::FastFlash)?;
        if !phone.supports_fast_flash {
            return Ok(Flow::COMPATIBLE);
        }
        let mut cause = None;
        loop {
            let answer = self.read(TRANSFER_SIZE)?;
            match Message::parse(&answer) {
                Message::Log(error) => cause = cause.or(error),
                Message::Error => return Err(Error::Flash(cause.unwrap_or_default())),
                _ => return Flow::parse(&answer),
            }
        }
    }

    /// Waits for the end of a transfer that went out completely.
    fn finish(&mut self, flow: Flow) -> Result<(), Error> {
        if !flow.fast {
            return if self.wants_next()? {
                Ok(())
            } else {
                Err(Error::BadAnswer)
            };
        }
        // When all is well the phone says nothing and restarts.
        match self.look_for_error(FLASH_TIMEOUT) {
            Err(Error::BadConnection(_)) => Ok(()),
            result => result,
        }
    }

    /// Goes on with the transfer of an image over a new connection.
    fn go_on<S: Read + Seek>(
        &mut self,
        phone: &DeviceId,
        image: &mut Outgoing<S>,
        fast: &mut bool,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<Flow, Error> {
        self.say_hello()?;
        self.set_limit(ID_TIMEOUT)?;
        let mut id = self.id();
        if id.is_err() {
            // It did not notice that the connection broke, and took the
            // question for a part of the packet.
            self.clear_junk();
            // It answers when it is done with the packet that it has.
            self.set_limit(FLASH_TIMEOUT)?;
            id = self.id();
        }
        let mut id = id?;
        if (id.device_unique_id, &id.friendly_name)
            != (phone.device_unique_id, &phone.friendly_name)
        {
            return Err(Error::OtherPhone);
        }
        if *fast {
            // It would take the start of a normal transfer for an error.
            self.cancel_transfer()?;
            id = self.id()?;
            if id.position != 0 {
                return Err(Error::TransferGoesOn);
            }
            *fast = false;
        }
        image.go_on_at(id.position)?;
        self.send(phone, image, false, progress)
    }

    /// Sends a file. The phone writes it to the folder `\junk` of its first
    /// file system and goes on waiting for commands.
    ///
    /// Be careful with the name `bcd`: the older boot loader puts a file with
    /// this name in the place of its own boot configuration.
    ///
    /// `name` has at most 63 ASCII characters. The phone cannot read longer
    /// ones, and it loses a part of each other character.
    pub fn flash_data_file(&mut self, name: &str, data: &[u8]) -> Result<(), Error> {
        let fits = (1..=MAX_FILE_NAME).contains(&name.len());
        if !fits || !name.is_ascii() || name.contains(['\\', '/']) {
            return Err(Error::InvalidArgument(
                "the name of the file has to be 1 to 63 ASCII characters without a folder",
            ));
        }
        // The number of bytes that follow, and UTF-16 with the high byte first.
        let mut name_with_length = vec![(name.len() * 2) as u8];
        name_with_length.extend(name.bytes().flat_map(|byte| [0, byte]));

        self.get_ready()?;
        self.set_limit(FLASH_TIMEOUT)?;
        self.command(SioOpcode::File)?;
        // The numbers of the packets run on.
        self.send_part(&name_with_length, 0)?;
        self.send_part(data, 1)
    }

    /// Sends one part of a file transfer, and waits until the phone is done
    /// with it.
    fn send_part(&mut self, data: &[u8], number: u32) -> Result<(), Error> {
        let mut data = Outgoing {
            total: data.len() as u64,
            source: Cursor::new(data),
            done: 0,
            number,
        };
        self.send_packets(Flow::NORMAL, &mut data, &mut |_, _| {})?;
        self.finish(Flow::NORMAL)
    }

    fn set_limit(&mut self, limit: Duration) -> Result<(), Error> {
        self.transport
            .set_timeout(limit)
            .map_err(Error::BadConnection)
    }

    /// Gets the phone to where a transfer can start, also when an earlier one
    /// was cut off.
    pub(crate) fn get_ready(&mut self) -> Result<DeviceId, Error> {
        self.cached_id = None;
        let mut attempts = 1;
        loop {
            self.set_limit(ID_TIMEOUT)?;
            match self.id() {
                Ok(id) if id.position == 0 => return Ok(id),
                Ok(_) if attempts == ID_ATTEMPTS => return Err(Error::TransferGoesOn),
                Err(error) if attempts == ID_ATTEMPTS => return Err(error),
                Ok(_) => {}
                // It may be in the middle of a packet and take the question
                // for a part of it.
                Err(_) => self.clear_junk(),
            }
            self.cancel_transfer()?;
            attempts += 1;
        }
    }

    /// Ends the transfer that the phone is in, if there is one.
    fn cancel_transfer(&mut self) -> Result<(), Error> {
        self.command(SioOpcode::Reset)?;
        self.set_limit(MESSAGE_TIMEOUT)?;
        // It says that the transfer failed. Without one it says nothing.
        loop {
            match self.transport.read_vec(TRANSFER_SIZE) {
                Ok(answer) if matches!(Message::parse(&answer), Message::Log(_)) => {}
                Ok(_) | Err(TransportError::Timeout) => return Ok(()),
                Err(error) => return Err(Error::BadConnection(error)),
            }
        }
    }

    /// Gets a phone out of a packet that will not be finished, so that it
    /// takes commands again.
    ///
    /// A transfer that is longer than what is missing makes the phone drop
    /// the packet. What is missing is not known, but these are more transfers
    /// than a packet has. The next one makes the phone leave the bus, and it
    /// has to be connected again. The numbers are those of Microsoft's
    /// library.
    ///
    /// Nothing in here has to work: the phone is asked where it is afterwards.
    fn clear_junk(&mut self) {
        let junk = [0u8; TRANSFER_SIZE];
        let mut answer = [0u8; TRANSFER_SIZE];
        let _ = self.transport.set_timeout(JUNK_TIMEOUT);
        let _ = self.transport.reset_pipes();
        for _ in 0..3 {
            for _ in 0..17 {
                let _ = self.transport.write(&junk);
            }
            for _ in 0..5 {
                let _ = self.transport.read(&mut answer);
            }
        }
        let _ = self.transport.reset_pipes();
        thread::sleep(self.junk_pause);
    }

    /// Sends everything from where `data` is, and waits until the phone has it.
    fn send_packets<S: Read + Seek>(
        &mut self,
        flow: Flow,
        data: &mut Outgoing<S>,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(), Error> {
        data.source.seek(SeekFrom::Start(data.done))?;
        let mut packet = vec![0u8; flow.data_size + PACKET_TRAILER_SIZE];
        loop {
            let length = usize::try_from(data.total - data.done)
                .map_or(flow.data_size, |left| left.min(flow.data_size));
            data.source.read_exact(&mut packet[..length])?;
            // Microsoft's library makes a checksum for the packet without
            // data in a fast transfer too.
            seal(&mut packet, length, data.number, !flow.fast || length == 0);
            self.send_packet(flow, &packet, data.number)?;
            data.done += length as u64;
            data.number += 1;
            if length > 0 {
                progress(data.done, data.total);
            }
            if length < flow.data_size {
                return Ok(());
            }
            if flow.fast {
                self.look_for_error(POLL_TIMEOUT)?;
            }
        }
    }

    fn send_packet(&mut self, flow: Flow, packet: &[u8], number: u32) -> Result<(), Error> {
        for _ in 0..PACKET_ATTEMPTS {
            for part in packet.chunks(flow.transfer_size) {
                if let Err(error) = self.write(part) {
                    // A phone that gave up takes nothing more, and has said why.
                    self.look_for_error(MESSAGE_TIMEOUT)?;
                    return Err(error);
                }
            }
            if flow.fast || self.wants_next()? {
                return Ok(());
            }
        }
        Err(Error::PacketRefused(number))
    }

    /// Waits until the phone is done with a packet. Returns whether it wants
    /// the next one and not the same one again.
    fn wants_next(&mut self) -> Result<bool, Error> {
        let mut cause = None;
        loop {
            match Message::parse(&self.read(TRANSFER_SIZE)?) {
                Message::Ack => return Ok(true),
                // One failure can bring more than one line. The first is the
                // cause of the others.
                Message::Log(error) => cause = cause.or(error),
                Message::Error => return Err(Error::Flash(cause.unwrap_or_default())),
                Message::Empty => {}
                Message::Other => return Ok(false),
            }
        }
    }

    /// Returns an error if the phone has said that it gave up.
    fn look_for_error(&mut self, mut limit: Duration) -> Result<(), Error> {
        let mut cause = None;
        loop {
            self.transport
                .set_timeouts(Some(limit), None)
                .map_err(Error::BadConnection)?;
            let answer = match self.transport.read_vec(TRANSFER_SIZE) {
                Ok(answer) => answer,
                Err(error) => {
                    return match (cause, error) {
                        (Some(cause), _) => Err(Error::Flash(cause)),
                        (None, TransportError::Timeout) => Ok(()),
                        (None, error) => Err(Error::BadConnection(error)),
                    };
                }
            };
            match Message::parse(&answer) {
                Message::Log(error) => cause = cause.or(error),
                Message::Error => return Err(Error::Flash(cause.unwrap_or_default())),
                Message::Ack | Message::Empty | Message::Other => {}
            }
            // The rest of the message follows at once.
            limit = MESSAGE_TIMEOUT;
        }
    }
}

#[cfg(test)]
mod tests;
