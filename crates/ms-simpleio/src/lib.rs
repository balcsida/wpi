//! The Simple IO protocol of the Windows Phone boot loader.
//!
//! A phone that waits in its boot loader for an image takes one-byte commands
//! over one pipe out and answers over one pipe in. With them the computer can
//! ask what the phone is, let it go on booting or enter mass storage mode,
//! read and write its disk, and manage the unlock tokens of the boot loader.
//!
//! Ported from `SimpleIOModel.cs` and `SioOpcode.cs` of WPinternals,
//! Copyright (c) 2026 The DuoWOA authors, MIT licensed.
//!
//! The original sets no time limits and says itself that it is not finished.
//! Where it goes on with half an answer, this crate returns an error. What it
//! doesn't have was taken from the behaviour of Microsoft's own library for
//! this protocol, `FFUComponents.dll`.

use std::io;
use std::time::Duration;

use wpi_bytes::text::utf16le_bytes;
use wpi_bytes::{Guid, le, slice};
use wpi_transport::{Transport, TransportError};

mod flash;

pub use flash::FlashError;

/// `bmRequestType` of the control transfer that opens the conversation: a
/// class request to the interface.
pub const LINE_STATE_REQUEST_TYPE: u8 = 0x21;

/// `bRequest` of that control transfer. For a USB serial port this is "set
/// control line state", and the value 1 that goes with it raises DTR. The
/// original does not know why the phone needs it.
pub const SET_CONTROL_LINE_STATE: u8 = 0x22;

/// Size of the buffer that the answer to a command is read into.
const ANSWER_BUFFER_SIZE: usize = 0xF000;

/// Size of the buffer for what the phone says while it ends a transfer.
const END_TRANSFER_BUFFER_SIZE: usize = 16376;

/// Size of the buffer that the servicing logs are read into.
const LOG_BUFFER_SIZE: usize = 262_144;

/// How often the phone is asked what it is before the answer is taken as it
/// is. The original calls this the magic sequence of the compatible fast
/// flash, so asking this often seems to be what makes such a phone say so.
const COMPAT_FLASH_MAGIC_SEQUENCE: u32 = 1000;

/// The data of a transfer of this many bytes, or a multiple of it, is
/// followed by an empty transfer, so that the phone sees its end.
const PACKET_SIZE: usize = 512;

/// Size of the request that sets the boot mode: the mode and 64 UTF-16 units
/// of profile name.
const BOOT_MODE_REQUEST_SIZE: usize = 132;

/// Most bytes that an unlock token file may have.
const MAX_UNLOCK_TOKEN_SIZE: usize = 1_048_576;

/// Highest number that an unlock token file may have.
const MAX_UNLOCK_TOKEN_ID: u32 = 127;

/// The commands and answers of the protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum SioOpcode {
    /// Asks what the phone is.
    Id = 1,
    /// Starts the transfer of an FFU image.
    Flash = 2,
    /// The phone says yes.
    Ack = 3,
    /// The phone says no.
    Nack = 4,
    /// The phone sends a line for the log.
    Log = 5,
    /// The phone reports an error.
    Error = 6,
    /// Ends what is going on and lets the phone go on booting.
    Skip = 7,
    /// Resets the transfer.
    Reset = 8,
    /// Starts the transfer of a file.
    File = 9,
    /// Restarts the phone.
    Reboot = 10,
    /// Puts the phone into mass storage mode.
    MassStorage = 11,
    /// Asks for the geometry of the disk.
    GetDiskInfo = 12,
    /// Reads from the disk.
    ReadDisk = 13,
    /// Writes to the disk.
    WriteDisk = 14,
    /// Makes the phone forget an id that was set over its own.
    ClearIdOverride = 15,
    /// Starts the transfer of a WIM image.
    Wim = 16,
    /// Asks for the serial number.
    SerialNumber = 17,
    /// Starts a WIM image from outside.
    ExternalWim = 18,
    /// Sets the mode of the next boot.
    SetBootMode = 19,
    /// Starts the fast transfer of an FFU image. This and the commands after
    /// it are newer; see [`SimpleIo::is_command_available`].
    FastFlash = 20,
    /// Asks for parameters of the phone.
    DeviceParams = 21,
    /// Asks for the version of the phone.
    DeviceVersion = 22,
    /// Asks whether the phone knows a command.
    QueryForCmd = 23,
    /// Asks for the logs of the last update.
    GetUpdateLogs = 24,
    /// Asks for the ids that an unlock token is made for.
    QueryDeviceUnlockId = 25,
    /// Locks the boot loader again.
    RelockDeviceUnlockId = 26,
    /// Asks which unlock token files the phone has.
    QueryUnlockTokenFiles = 27,
    /// Writes an unlock token file.
    WriteUnlockTokenFile = 28,
    /// Asks whether the disk is encrypted.
    QueryBitlockerState = 29,
}

impl SioOpcode {
    /// The highest command.
    pub const LAST: Self = Self::QueryBitlockerState;
}

impl From<SioOpcode> for u8 {
    fn from(opcode: SioOpcode) -> Self {
        opcode as u8
    }
}

impl SioOpcode {
    /// The command or answer with this number, if there is one.
    pub fn from_byte(value: u8) -> Option<Self> {
        const ALL: [SioOpcode; 29] = [
            SioOpcode::Id,
            SioOpcode::Flash,
            SioOpcode::Ack,
            SioOpcode::Nack,
            SioOpcode::Log,
            SioOpcode::Error,
            SioOpcode::Skip,
            SioOpcode::Reset,
            SioOpcode::File,
            SioOpcode::Reboot,
            SioOpcode::MassStorage,
            SioOpcode::GetDiskInfo,
            SioOpcode::ReadDisk,
            SioOpcode::WriteDisk,
            SioOpcode::ClearIdOverride,
            SioOpcode::Wim,
            SioOpcode::SerialNumber,
            SioOpcode::ExternalWim,
            SioOpcode::SetBootMode,
            SioOpcode::FastFlash,
            SioOpcode::DeviceParams,
            SioOpcode::DeviceVersion,
            SioOpcode::QueryForCmd,
            SioOpcode::GetUpdateLogs,
            SioOpcode::QueryDeviceUnlockId,
            SioOpcode::RelockDeviceUnlockId,
            SioOpcode::QueryUnlockTokenFiles,
            SioOpcode::WriteUnlockTokenFile,
            SioOpcode::QueryBitlockerState,
        ];
        ALL.into_iter().find(|opcode| u8::from(*opcode) == value)
    }
}

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The phone did not answer, or the connection broke.
    #[error("no answer from the phone: {0}")]
    BadConnection(#[source] TransportError),
    /// The answer of the phone is too short or makes no sense.
    #[error("the phone gave an answer that makes no sense")]
    BadAnswer,
    /// The phone answered a command with something other than
    /// [`SioOpcode::Ack`]. The byte is what it answered.
    #[error("the phone did not accept the command, it answered {0:#04X}")]
    NotAcknowledged(u8),
    /// The phone says that it does not know the command.
    #[error("the phone does not know the command {0:?}")]
    CommandNotAvailable(SioOpcode),
    /// The phone did the command and reports that it failed.
    #[error("the phone could not {operation}, its status is {status}")]
    Status {
        /// What was asked of the phone.
        operation: &'static str,
        /// The status that the phone reported; zero would be success.
        status: i32,
    },
    /// The phone took another number of bytes than it was sent.
    #[error("the phone took {reported} of {expected} bytes")]
    WriteIncomplete {
        /// Number of bytes that were sent.
        expected: u64,
        /// Number of bytes that the phone says it took.
        reported: u64,
    },
    /// The caller asked for something that cannot be sent. Nothing was sent.
    #[error("{0}")]
    InvalidArgument(&'static str),
    /// The phone gave up a flash.
    #[error("the phone gave up the flash: {0}")]
    Flash(FlashError),
    /// The phone wants the packet with this number again and again.
    #[error("the phone refuses packet {0} of the image")]
    PacketRefused(u32),
    /// The phone is in the middle of a transfer that somebody else started.
    #[error("the phone is in the middle of a transfer and does not end it")]
    TransferGoesOn,
    /// The connection broke, and the one that took its place leads to another
    /// phone.
    #[error("the connection broke, and another phone took the place of this one")]
    OtherPhone,
    /// The connection broke, and the phone says that it has something else
    /// than what it was sent.
    #[error("the connection broke after {sent} bytes, but the phone says that it has {reported}")]
    WrongPosition {
        /// Number of bytes that the phone had taken before.
        sent: u64,
        /// Number of bytes that the phone says it has.
        reported: i64,
    },
    /// The image to flash is damaged or cannot be read.
    #[error(transparent)]
    Ffu(#[from] wpi_ffu::Error),
    /// The data to send could not be read.
    #[error("cannot read the file to send: {0}")]
    Io(#[from] io::Error),
}

/// The two endpoints of a device that the conversation runs over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pipes {
    /// Address of the endpoint towards the computer.
    pub input: u8,
    /// Address of the endpoint towards the phone.
    pub output: u8,
}

/// Picks the endpoints the way the original does: of all endpoints of the
/// device, in the order in which the device lists them, the last one of each
/// direction. `None` when one direction is missing.
pub fn select_pipes(addresses: &[u8]) -> Option<Pipes> {
    let last = |input: bool| {
        addresses
            .iter()
            .rev()
            .find(|address| (**address & 0x80 != 0) == input)
            .copied()
    };
    Some(Pipes {
        input: last(true)?,
        output: last(false)?,
    })
}

/// What a phone says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceId {
    /// Where the phone is in a transfer. Zero when none is going on.
    pub position: i64,
    /// The id of the kind of device. Three of its bytes are flags; the
    /// following fields are read from them.
    pub id: Guid,
    /// Whether the phone knows the fast transfer of images.
    pub supports_fast_flash: bool,
    /// Whether the phone knows the compatible fast transfer of images. It is
    /// only looked at when the phone does not know the fast one.
    pub supports_compat_fast_flash: bool,
    /// Version of the protocol: 1, or more when the phone can be asked which
    /// commands it knows.
    pub client_version: u16,
    /// The id of this one device.
    pub device_unique_id: Guid,
    /// The name of the platform.
    pub friendly_name: String,
}

impl DeviceId {
    /// Reads the answer to [`SioOpcode::Id`].
    pub fn parse(answer: &[u8]) -> Result<Self, Error> {
        let bad = |_| Error::BadAnswer;
        let position = le::read_u64(answer, 0).map_err(bad)?.cast_signed();
        let id = Guid::read(answer, 8).map_err(bad)?;
        let device_unique_id = Guid::read(answer, 24).map_err(bad)?;
        let friendly_name = read_prefixed_string(answer.get(40..).ok_or(Error::BadAnswer)?)?;

        let flags = id.to_bytes();
        let supports_fast_flash = flags[0] >= 1;
        Ok(Self {
            position,
            id,
            supports_fast_flash,
            supports_compat_fast_flash: !supports_fast_flash && flags[15] == 1,
            client_version: if flags[14] >= 1 {
                u16::from(flags[14]) + 1
            } else {
                1
            },
            device_unique_id,
            friendly_name,
        })
    }

    /// Whether the phone already says what a patient caller waits for; see
    /// [`SimpleIo::id_v2`].
    fn is_settled(&self) -> bool {
        self.supports_fast_flash || self.supports_compat_fast_flash || self.client_version >= 2
    }
}

/// Reads a string the way .NET's `BinaryReader.ReadString` does: the number
/// of bytes, seven bits to a byte with the low bits first, and then UTF-8.
fn read_prefixed_string(data: &[u8]) -> Result<String, Error> {
    let mut length = 0u32;
    let mut at = 0;
    loop {
        let byte = *data.get(at).ok_or(Error::BadAnswer)?;
        if at == 4 {
            // The fifth byte holds the last four bits.
            if byte > 0x0F {
                return Err(Error::BadAnswer);
            }
            length |= u32::from(byte) << 28;
            at += 1;
            break;
        }
        length |= u32::from(byte & 0x7F) << (7 * at);
        at += 1;
        if byte <= 0x7F {
            break;
        }
    }
    // .NET reads the number as a signed one and refuses a negative length.
    let length = i32::try_from(length)
        .ok()
        .and_then(|length| usize::try_from(length).ok())
        .ok_or(Error::BadAnswer)?;
    let bytes = slice(data, at, length).map_err(|_| Error::BadAnswer)?;
    Ok(decode_utf8(bytes))
}

/// Decodes UTF-8 the way that reader does: bytes that are no UTF-8 become
/// U+FFFD.
///
/// A character that is cut off at the end becomes U+FFFD as well when the
/// name has up to 128 bytes. In a longer name it is dropped: .NET decodes such
/// a name piece by piece and never tells its decoder that the end has come.
fn decode_utf8(bytes: &[u8]) -> String {
    /// Most bytes that .NET decodes in one go.
    const ONE_PIECE: usize = 128;

    let mut text = String::new();
    let mut rest = bytes;
    loop {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                text.push_str(valid);
                return text;
            }
            Err(error) => {
                let (valid, broken) = rest.split_at(error.valid_up_to());
                text.push_str(std::str::from_utf8(valid).unwrap_or_default());
                let Some(length) = error.error_len() else {
                    if bytes.len() <= ONE_PIECE {
                        text.push(char::REPLACEMENT_CHARACTER);
                    }
                    return text;
                };
                text.push(char::REPLACEMENT_CHARACTER);
                rest = broken.get(length..).unwrap_or_default();
            }
        }
    }
}

/// The geometry of the disk of the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskInfo {
    /// Most bytes that the phone moves with one transfer. Pass it to
    /// [`SimpleIo::read_disk`] and [`SimpleIo::write_disk`]. The original
    /// takes this number as a signed one.
    pub transfer_size: u32,
    /// Size of a block in bytes.
    pub block_size: u32,
    /// Number of the last block.
    pub last_block: u64,
}

/// The ids that an unlock token of the boot loader is made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceUnlockId {
    /// The id of this phone.
    pub unlock_id: [u8; 32],
    /// The id of the maker.
    pub oem_id: [u8; 16],
    /// The id of the platform.
    pub platform_id: [u8; 16],
}

/// Checks the status that the phone sends first in its newer answers.
fn check_status(answer: &[u8], operation: &'static str) -> Result<(), Error> {
    match le::read_i32(answer, 0) {
        Ok(0) => Ok(()),
        Ok(status) => Err(Error::Status { operation, status }),
        Err(_) => Err(Error::BadAnswer),
    }
}

/// An answer that has to have exactly this many bytes.
fn exactly<const N: usize>(answer: &[u8]) -> Result<[u8; N], Error> {
    <[u8; N]>::try_from(answer).map_err(|_| Error::BadAnswer)
}

fn acknowledged(answer: &[u8]) -> Result<(), Error> {
    match answer.first() {
        Some(byte) if *byte == u8::from(SioOpcode::Ack) => Ok(()),
        Some(byte) => Err(Error::NotAcknowledged(*byte)),
        None => Err(Error::BadAnswer),
    }
}

/// The 16 bytes that say where on the disk a transfer starts and how long it is.
fn disk_range(disk_offset: u64, count: usize) -> [u8; 16] {
    let mut range = [0u8; 16];
    range[..8].copy_from_slice(&disk_offset.to_le_bytes());
    // A usize fits 64 bits on every platform.
    range[8..].copy_from_slice(&(count as u64).to_le_bytes());
    range
}

/// A connection to a phone that speaks Simple IO.
pub struct SimpleIo<T> {
    transport: T,
    cached_id: Option<DeviceId>,
    /// How long the phone is left alone after its pipes were cleared.
    junk_pause: Duration,
}

impl<T: Transport> SimpleIo<T> {
    /// Takes over a connection and makes the control transfer that the
    /// original makes when it opens the device.
    ///
    /// The connection has to use the endpoints that [`select_pipes`] picks.
    ///
    /// The original sets no time limits, and neither does this. The caller
    /// should set limits on the connection, or a phone that stays silent
    /// blocks a read forever.
    pub fn new(transport: T) -> Result<Self, Error> {
        let mut phone = Self {
            transport,
            cached_id: None,
            junk_pause: flash::JUNK_PAUSE,
        };
        phone.say_hello()?;
        Ok(phone)
    }

    /// Makes the control transfer that opens the conversation.
    fn say_hello(&mut self) -> Result<(), Error> {
        self.transport
            .control_out(LINE_STATE_REQUEST_TYPE, SET_CONTROL_LINE_STATE, 1, 0, &[])
            .map_err(Error::BadConnection)
    }

    /// Gives the connection back.
    pub fn into_inner(self) -> T {
        self.transport
    }

    fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        self.transport.write(data).map_err(Error::BadConnection)
    }

    fn read(&mut self, max: usize) -> Result<Vec<u8>, Error> {
        self.transport.read_vec(max).map_err(Error::BadConnection)
    }

    fn command(&mut self, opcode: SioOpcode) -> Result<(), Error> {
        self.write(&[u8::from(opcode)])
    }

    fn require(&mut self, opcode: SioOpcode) -> Result<(), Error> {
        if self.is_command_available(opcode)? {
            Ok(())
        } else {
            Err(Error::CommandNotAvailable(opcode))
        }
    }

    /// Sends bytes and returns the answer of the phone.
    pub fn execute_raw(&mut self, request: &[u8]) -> Result<Vec<u8>, Error> {
        self.write(request)?;
        self.read(ANSWER_BUFFER_SIZE)
    }

    /// Sends bytes and does not wait for an answer.
    pub fn send_raw(&mut self, request: &[u8]) -> Result<(), Error> {
        self.write(request)
    }

    /// Asks the phone what it is.
    pub fn id(&mut self) -> Result<DeviceId, Error> {
        let answer = self.execute_raw(&[u8::from(SioOpcode::Id)])?;
        DeviceId::parse(&answer)
    }

    /// Asks the phone what it is, until it says that it knows a fast transfer
    /// or the newer commands, at most a thousand times. The answer is kept
    /// for later calls.
    pub fn id_v2(&mut self) -> Result<DeviceId, Error> {
        if let Some(id) = &self.cached_id {
            return Ok(id.clone());
        }
        let mut attempts = 0;
        let id = loop {
            let id = self.id()?;
            attempts += 1;
            if id.is_settled() || attempts >= COMPAT_FLASH_MAGIC_SEQUENCE {
                break id;
            }
        };
        self.cached_id = Some(id.clone());
        Ok(id)
    }

    /// Lets the phone go on booting.
    pub fn continue_boot(&mut self) -> Result<(), Error> {
        let answer = self.execute_raw(&[u8::from(SioOpcode::Skip)])?;
        acknowledged(&answer)
    }

    /// Ends a transfer that is going on. Returns whether the phone is back
    /// at the start afterwards.
    ///
    /// The phone is asked for its position. When that is not zero it is told
    /// to reset the transfer; its log lines are read and thrown away, and
    /// when it then reports an error it is asked for its position again.
    pub fn end_transfer(&mut self) -> Result<bool, Error> {
        self.cached_id = None;
        if self.id_v2()?.position == 0 {
            return Ok(true);
        }

        // The original sends "skip" here, which lets the phone boot, although
        // it calls this command 8. Microsoft's own library sends "reset", 8.
        self.command(SioOpcode::Reset)?;
        // One buffer for all reads, like the original: after an empty transfer
        // the first byte is still the one of the transfer before it.
        let mut buffer = vec![0u8; END_TRANSFER_BUFFER_SIZE];
        loop {
            self.transport
                .read(&mut buffer)
                .map_err(Error::BadConnection)?;
            if buffer.first() != Some(&u8::from(SioOpcode::Log)) {
                break;
            }
        }

        if buffer.first() == Some(&u8::from(SioOpcode::Error)) {
            self.cached_id = None;
            if self.id_v2()?.position == 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Announces the transfer of a file. The original is not finished: it
    /// sends the command and nothing of the file.
    pub fn flash_data_file(&mut self) -> Result<(), Error> {
        self.command(SioOpcode::File)
    }

    /// Restarts the phone. It does not answer.
    pub fn reboot(&mut self) -> Result<(), Error> {
        self.command(SioOpcode::Reboot)
    }

    /// Puts the phone into mass storage mode.
    pub fn enter_mass_storage(&mut self) -> Result<(), Error> {
        let answer = self.execute_raw(&[u8::from(SioOpcode::MassStorage)])?;
        acknowledged(&answer)
    }

    /// Asks for the geometry of the disk.
    pub fn read_disk_info(&mut self) -> Result<DiskInfo, Error> {
        self.command(SioOpcode::GetDiskInfo)?;
        let answer: [u8; 16] = exactly(&self.read(16)?)?;
        let bad = |_| Error::BadAnswer;
        Ok(DiskInfo {
            transfer_size: le::read_u32(&answer, 0).map_err(bad)?,
            block_size: le::read_u32(&answer, 4).map_err(bad)?,
            last_block: le::read_u64(&answer, 8).map_err(bad)?,
        })
    }

    /// Reads from the disk, from the byte `disk_offset` on, until `buffer` is
    /// full. `transfer_size` is how many bytes are asked for with one read;
    /// take it from [`DiskInfo`].
    ///
    /// Phones with the MSM8960 chip send an empty transfer after a part that
    /// ends with a full packet. Only the name of the platform tells, so call
    /// [`id_v2`](Self::id_v2) before this.
    pub fn read_disk(
        &mut self,
        disk_offset: u64,
        buffer: &mut [u8],
        transfer_size: usize,
    ) -> Result<(), Error> {
        if transfer_size == 0 {
            return Err(Error::InvalidArgument("the transfer size cannot be zero"));
        }
        // From Microsoft's own library; the original doesn't know this.
        let sends_empty_transfers = self
            .cached_id
            .as_ref()
            .is_some_and(|id| id.friendly_name.contains(".MSM8960"));
        self.command(SioOpcode::ReadDisk)?;
        self.write(&disk_range(disk_offset, buffer.len()))?;
        for part in buffer.chunks_mut(transfer_size) {
            let length = self.transport.read(part).map_err(Error::BadConnection)?;
            // The original does not look at the length and goes on with a part that is half filled.
            if length != part.len() {
                return Err(Error::BadAnswer);
            }
            if sends_empty_transfers && length.is_multiple_of(PACKET_SIZE) {
                self.read(1)?;
            }
        }
        Ok(())
    }

    /// Writes `data` to the disk, from the byte `disk_offset` on.
    /// `transfer_size` is how many bytes go into one transfer; take it from
    /// [`DiskInfo`].
    pub fn write_disk(
        &mut self,
        disk_offset: u64,
        data: &[u8],
        transfer_size: usize,
    ) -> Result<(), Error> {
        if transfer_size == 0 {
            return Err(Error::InvalidArgument("the transfer size cannot be zero"));
        }
        self.command(SioOpcode::WriteDisk)?;
        self.write(&disk_range(disk_offset, data.len()))?;
        for part in data.chunks(transfer_size) {
            self.write(part)?;
            if part.len().is_multiple_of(PACKET_SIZE) {
                self.write(&[])?;
            }
        }
        let reported = u64::from_le_bytes(exactly(&self.read(8)?)?);
        let expected = data.len() as u64;
        if reported == expected {
            Ok(())
        } else {
            Err(Error::WriteIncomplete { expected, reported })
        }
    }

    /// Makes the phone forget an id that was set over its own, and asks it
    /// again what it is.
    pub fn clear_id_override(&mut self) -> Result<(), Error> {
        let answer = self.execute_raw(&[u8::from(SioOpcode::ClearIdOverride)])?;
        acknowledged(&answer)?;
        self.cached_id = None;
        self.id_v2()?;
        Ok(())
    }

    /// Asks for the serial number.
    pub fn serial_number(&mut self) -> Result<Guid, Error> {
        let answer = self.execute_raw(&[u8::from(SioOpcode::SerialNumber)])?;
        Ok(Guid::from_bytes(exactly(&answer)?))
    }

    /// Sets the mode of the next boot and the name of its profile, which has
    /// to be shorter than 64 UTF-16 units. Returns the status that the phone
    /// answers with; zero is success.
    pub fn set_boot_mode(&mut self, boot_mode: u32, profile_name: &str) -> Result<u32, Error> {
        let name = utf16le_bytes(profile_name);
        // The field takes 64 units, and the original wants a free one at the end.
        if name.len() >= BOOT_MODE_REQUEST_SIZE - 4 {
            return Err(Error::InvalidArgument("the profile name is too long"));
        }
        let mut request = [0u8; BOOT_MODE_REQUEST_SIZE];
        request[..4].copy_from_slice(&boot_mode.to_le_bytes());
        request[4..4 + name.len()].copy_from_slice(&name);

        self.command(SioOpcode::SetBootMode)?;
        self.write(&request)?;
        Ok(u32::from_le_bytes(exactly(&self.read(4)?)?))
    }

    /// Asks for the version of the phone and returns the answer as it is.
    /// The original only prints it.
    pub fn device_version(&mut self) -> Result<Vec<u8>, Error> {
        self.execute_raw(&[u8::from(SioOpcode::DeviceVersion)])
    }

    /// Whether the phone knows a command.
    ///
    /// A phone of protocol version 1 cannot be asked: it knows the commands
    /// before [`SioOpcode::FastFlash`], and the others when it knows the fast
    /// transfer.
    pub fn is_command_available(&mut self, command: SioOpcode) -> Result<bool, Error> {
        let id = self.id_v2()?;
        if id.client_version < 2 {
            return Ok(command < SioOpcode::FastFlash || id.supports_fast_flash);
        }
        self.command(SioOpcode::QueryForCmd)?;
        let answer = self.execute_raw(&[u8::from(command)])?;
        answer
            .first()
            .map(|byte| *byte != 0)
            .ok_or(Error::BadAnswer)
    }

    /// Reads the logs of the last update. They are one CAB file.
    ///
    /// The original writes them to a file and fills every part up to the
    /// size of its buffer with zeros. This returns the bytes of the phone.
    pub fn servicing_logs(&mut self) -> Result<Vec<u8>, Error> {
        self.require(SioOpcode::GetUpdateLogs)?;
        self.command(SioOpcode::GetUpdateLogs)?;
        let length = i32::from_le_bytes(exactly(&self.read(4)?)?);
        let mut logs = Vec::new();
        loop {
            // Also for a length of zero the original reads once.
            logs.extend_from_slice(&self.read(LOG_BUFFER_SIZE)?);
            match i64::try_from(logs.len()) {
                Ok(read) if read == i64::from(length) => return Ok(logs),
                Ok(read) if read < i64::from(length) => {}
                // More than announced. The original would read on forever.
                _ => return Err(Error::BadAnswer),
            }
        }
    }

    /// Asks for the ids that an unlock token is made for.
    pub fn device_unlock_id(&mut self) -> Result<DeviceUnlockId, Error> {
        self.require(SioOpcode::QueryDeviceUnlockId)?;
        self.command(SioOpcode::QueryDeviceUnlockId)?;
        // Like the original, everything is read before the status is looked
        // at. The four bytes after the status are read and not used.
        let status = self.read(4)?;
        self.read(4)?;
        let unlock_id = self.read(32)?;
        let oem_id = self.read(16)?;
        let platform_id = self.read(16)?;
        check_status(&status, "read the device unlock id")?;
        Ok(DeviceUnlockId {
            unlock_id: exactly(&unlock_id)?,
            oem_id: exactly(&oem_id)?,
            platform_id: exactly(&platform_id)?,
        })
    }

    /// Locks the boot loader again.
    pub fn relock_device_unlock_id(&mut self) -> Result<(), Error> {
        self.require(SioOpcode::RelockDeviceUnlockId)?;
        self.command(SioOpcode::RelockDeviceUnlockId)?;
        let status = self.read(4)?;
        check_status(&status, "relock the device unlock id")
    }

    /// Asks which unlock token files the phone has, and returns their numbers.
    pub fn unlock_token_files(&mut self) -> Result<Vec<u32>, Error> {
        self.require(SioOpcode::QueryUnlockTokenFiles)?;
        self.command(SioOpcode::QueryUnlockTokenFiles)?;
        let status = self.read(4)?;
        // Four bytes that the original reads and does not use.
        self.read(4)?;
        let bitmap = self.read(16)?;
        check_status(&status, "query the unlock token files")?;
        // One bit for each file, the low bit of a byte first.
        let bitmap: [u8; 16] = exactly(&bitmap)?;
        Ok((0u32..)
            .zip(
                bitmap
                    .iter()
                    .flat_map(|byte| (0..8).map(move |bit| byte >> bit & 1 == 1)),
            )
            .filter_map(|(number, present)| present.then_some(number))
            .collect())
    }

    /// Writes an unlock token file. Its number is at most 127 and it has at
    /// most 1 MiB.
    pub fn write_unlock_token_file(&mut self, id: u32, data: &[u8]) -> Result<(), Error> {
        let size = u32::try_from(data.len())
            .ok()
            .filter(|_| data.len() <= MAX_UNLOCK_TOKEN_SIZE)
            .ok_or(Error::InvalidArgument(
                "an unlock token file has at most 1 MiB",
            ))?;
        if id > MAX_UNLOCK_TOKEN_ID {
            return Err(Error::InvalidArgument(
                "the number of an unlock token file is at most 127",
            ));
        }
        self.require(SioOpcode::WriteUnlockTokenFile)?;
        self.command(SioOpcode::WriteUnlockTokenFile)?;
        self.write(&0u32.to_le_bytes())?;
        self.write(&size.to_le_bytes())?;
        self.write(&id.to_le_bytes())?;
        self.write(data)?;
        let status = self.read(4)?;
        check_status(&status, "write the unlock token file")
    }

    /// Asks whether the disk is encrypted with BitLocker.
    pub fn bitlocker_state(&mut self) -> Result<bool, Error> {
        self.require(SioOpcode::QueryBitlockerState)?;
        self.command(SioOpcode::QueryBitlockerState)?;
        let status = self.read(4)?;
        let flag = self.read(1)?;
        check_status(&status, "read the BitLocker state")?;
        flag.first().map(|byte| *byte != 0).ok_or(Error::BadAnswer)
    }
}

#[cfg(test)]
mod tests;
