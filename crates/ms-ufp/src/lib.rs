//! The Unified Flashing Platform (UFP) protocol: the flashing application of
//! newer Microsoft devices, such as the Lumia 950.
//!
//! Ported from the `UnifiedFlashingPlatformModel` class of WPinternals
//! (`Models/UFP`), Copyright (c) 2024 The DuoWOA authors, MIT licensed. The
//! loop that sends a whole FFU image is the one of `LumiaFlashAppModel`,
//! Copyright (c) 2018, Rene Lergner - @Heathcliff74xda, MIT licensed.
//!
//! The application speaks messages that start with `NOK`, over one pipe out
//! and one pipe in. Every request is one transfer and so is every answer.
//! [`Ufp`] is generic over the [`Transport`] and knows nothing about USB.
//!
//! * Commands, the log and the listing of a directory are in this module.
//! * Parameters are read with [`Ufp::read_param`] and the readers next to it,
//!   one for every parameter that the original knows, and written with
//!   [`Ufp::write_param`].
//! * [`Ufp::flash_ffu`] writes an image; [`Ufp::flash_sectors`] writes raw
//!   sectors.
//! * A command after which the phone leaves the application returns a
//!   [`NextMode`]: what the caller has to wait for.
//!
//! Where the original returns null, hands out a default or crashes on an
//! answer it did not expect, the methods here return an [`Error`]:
//!
//! * [`Error::NoAnswer`] when nothing came back,
//! * [`Error::NotSupported`] when the phone answered `NOKU`, its answer to a
//!   command that it does not know,
//! * [`Error::NoValue`] when a parameter query was answered without a value,
//! * [`Error::BadAnswer`] when the answer is cut off or has another form,
//! * [`Error::Rejected`] when the phone answered with a result code.
//!
//! The original sets no time limits on its pipes, so a read waits until the
//! phone answers or goes away. [`Ufp`] does not touch the time limits of the
//! transport either; set them before handing the transport over, or through
//! [`Ufp::transport_mut`].

mod error;
mod flash;
mod info;
mod params;

pub mod uefi;

use wpi_bytes::{be, text};
use wpi_gpt::Gpt;
use wpi_transport::{Transport, TransportError};

pub use error::{Error, status_message};
pub use flash::FlashOptions;
pub use info::{AppType, BootDevice, DeviceTargetingInfo, FfuProtocol, PhoneInfo};
pub use params::{DeviceLogType, FlashAppInfo, Mode, ResetProtectionInfo, UsbSpeed};
pub use uefi::{
    BootOption, EfiTime, FileAttributes, FileInfo, LoadOptionAttributes, UefiVariable,
    UefiVariableAttributes,
};
pub use wpi_bytes::Guid;

/// Size of the buffer that every answer is read into. The largest answer that
/// is known, the partition table of a disk with sectors of 4096 bytes, is
/// 0x6008 bytes.
pub const ANSWER_BUFFER_SIZE: usize = 0xF000;

/// The USB driver in the firmware of some phones, such as the Lumia 640, cuts a
/// long answer into transfers of this size. Only the last one is shorter.
const ANSWER_PIECE_SIZE: usize = 0x4000;

/// The answer of the phone to a command that it does not know.
const UNKNOWN_COMMAND: &[u8] = b"NOKU";

/// Longest partition name that fits in a request, in UTF-16 code units.
const MAX_PARTITION_NAME: usize = 35;

/// Longest directory name that fits in the request for a listing, in UTF-16
/// code units.
const MAX_DIRECTORY_NAME: usize = 512;

/// What the phone does after a command that makes it leave the flashing
/// application. The connection is of no use any more; the caller has to wait
/// for what is named here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextMode {
    /// The phone restarts and comes back in the mode that it boots to:
    /// normally the boot manager for a moment and then the operating system.
    Reboot,
    /// The phone goes on booting the operating system.
    OperatingSystem,
    /// The phone starts the flashing application and comes back with this
    /// protocol.
    Ufp,
    /// The phone starts the flashing application as a boot application.
    UfpBootApp,
    /// The phone comes back as a USB disk.
    MassStorage,
    /// The phone switches itself off. Wait for it to disappear.
    Off,
}

/// The partition table of the phone, as the flashing application hands it out.
#[derive(Debug, Clone)]
pub struct PartitionTable {
    /// Size of a sector of the disk: 512 or 4096 bytes.
    pub sector_size: u32,
    /// The table. It starts at the GPT header; the sector before it is left
    /// out.
    ///
    /// For a disk with sectors of 4096 bytes the list of partitions comes out
    /// empty: the parser looks for the entries 512 bytes after the header,
    /// like the original does. The raw sectors are in [`Gpt::buffer`].
    pub gpt: Gpt,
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
/// direction. `None` when one direction is missing; the original refuses
/// such a device.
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

/// A connection to the flashing application.
///
/// A transport for a real phone has to be built on the endpoints that
/// [`select_pipes`] picks.
#[derive(Debug)]
pub struct Ufp<T> {
    transport: T,
    info: Option<PhoneInfo>,
}

/// Bytes as ASCII text. A byte above 0x7F becomes `?`, as in the original.
fn ascii(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&byte| {
            if byte.is_ascii() {
                char::from(byte)
            } else {
                '?'
            }
        })
        .collect()
}

/// A request of `length` bytes that starts with `signature` and is zero after it.
fn request(signature: &[u8], length: usize) -> Vec<u8> {
    let mut request = vec![0; length.max(signature.len())];
    request[..signature.len()].copy_from_slice(signature);
    request
}

/// The UTF-16 form of a partition name, which has a fixed place in requests.
fn partition_name(name: &str) -> Result<Vec<u8>, Error> {
    if name.encode_utf16().count() > MAX_PARTITION_NAME {
        return Err(Error::InvalidArgument(
            "a partition name has at most 35 characters",
        ));
    }
    Ok(text::utf16le_bytes(name))
}

impl<T: Transport> Ufp<T> {
    /// Takes over a connection. Nothing is sent.
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            info: None,
        }
    }

    /// Gives the connection back.
    pub fn into_inner(self) -> T {
        self.transport
    }

    /// The connection, for example to set its time limits.
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Sends a request and reads the answer, whatever it is.
    ///
    /// The original only reads the first piece of an answer that comes in
    /// several, and the phone does not listen before the rest is read.
    pub fn execute(&mut self, request: &[u8]) -> Result<Vec<u8>, Error> {
        self.send(request)?;
        let mut answer = Vec::new();
        loop {
            match self.transport.read_vec(ANSWER_BUFFER_SIZE) {
                Ok(piece) => {
                    answer.extend_from_slice(&piece);
                    if piece.len() != ANSWER_PIECE_SIZE {
                        return Ok(answer);
                    }
                }
                // The last piece was a full one.
                Err(TransportError::Timeout) if !answer.is_empty() => return Ok(answer),
                Err(error) => return Err(Error::NoAnswer(error)),
            }
        }
    }

    /// Sends a request that has no answer.
    pub fn send(&mut self, request: &[u8]) -> Result<(), Error> {
        self.transport.write(request).map_err(Error::Send)
    }

    /// Sends a request and reads the answer. `NOKU` is an error.
    fn ask(&mut self, request: &[u8]) -> Result<Vec<u8>, Error> {
        let answer = self.execute(request)?;
        if answer.starts_with(UNKNOWN_COMMAND) {
            return Err(Error::NotSupported);
        }
        Ok(answer)
    }

    /// Sends a request after which the phone leaves the application.
    ///
    /// The phone may be gone before its answer arrives, so a missing answer
    /// is not an error here. The original ignores whatever comes back.
    fn leave(&mut self, request: &[u8], next: NextMode) -> Result<NextMode, Error> {
        match self.ask(request) {
            Ok(_) | Err(Error::NoAnswer(_)) => Ok(next),
            Err(error) => Err(error),
        }
    }

    /// Says hello (`NOKI`) and checks that the phone says it back.
    pub fn hello(&mut self) -> Result<(), Error> {
        let answer = self.ask(b"NOKI")?;
        if answer.get(..4) != Some(b"NOKI") {
            return Err(Error::BadAnswer("this is not the answer to a hello"));
        }
        Ok(())
    }

    /// What the application tells about itself and the phone (`NOKV`).
    ///
    /// The phone is asked once; later calls hand out what it answered then.
    /// The original also remembers a query that failed and hands out empty
    /// info from then on. Here a failed query is an error and the next call
    /// asks again.
    pub fn phone_info(&mut self) -> Result<&PhoneInfo, Error> {
        let info = match self.info.take() {
            Some(info) => info,
            None => PhoneInfo::parse(&self.ask(b"NOKV")?)?,
        };
        Ok(self.info.insert(info))
    }

    /// Reads the partition table (`NOKT`).
    ///
    /// Only works on phones whose flashing application is unlocked.
    pub fn read_gpt(&mut self) -> Result<PartitionTable, Error> {
        // After the header of eight bytes: sector 0 and the sectors of the GPT.
        const WITH_SMALL_SECTORS: usize = 0x4408;
        const WITH_LARGE_SECTORS: usize = 0x6008;

        let answer = self.ask(b"NOKT")?;
        // The original calls every short answer unreadable and only looks at
        // the result code of a long one. An answer that only refuses has no
        // reason to be long, so the code is looked at first.
        if let Ok(code) = be::read_u16(&answer, 6)
            && code != 0
        {
            return Err(Error::Rejected { code });
        }
        let sector_size: u32 = match answer.len() {
            WITH_SMALL_SECTORS => 512,
            WITH_LARGE_SECTORS => 4096,
            length if length < WITH_SMALL_SECTORS => {
                return Err(Error::BadAnswer(
                    "the answer is too short for a partition table",
                ));
            }
            _ => {
                return Err(Error::BadAnswer(
                    "the partition table has an unsupported size",
                ));
            }
        };
        let sectors = answer
            .get(8 + sector_size as usize..)
            .ok_or(Error::BadAnswer(
                "the answer is too short for a partition table",
            ))?;
        Ok(PartitionTable {
            sector_size,
            gpt: Gpt::parse(sectors.to_vec())?,
        })
    }

    /// Sends back what it gets (`NOKXCE`). Returns the echo.
    pub fn echo(&mut self, data: &[u8]) -> Result<Vec<u8>, Error> {
        let length = u32::try_from(data.len())
            .map_err(|_| Error::InvalidArgument("too much data for an echo"))?;
        let mut request = request(b"NOKXCE", 10 + data.len());
        request[6..10].copy_from_slice(&length.to_be_bytes());
        request[10..].copy_from_slice(data);

        let answer = self.ask(&request)?;
        answer
            .get(6..6 + data.len())
            .map(<[u8]>::to_vec)
            .ok_or(Error::BadAnswer("the echo is shorter than what was sent"))
    }

    /// Shows a line of text on the screen of the phone (`NOKXCM`).
    pub fn display_custom_message(&mut self, message: &str, row: u16) -> Result<(), Error> {
        let message = text::utf16le_bytes(message);
        let mut request = request(b"NOKXCM", 8 + message.len());
        request[6..8].copy_from_slice(&row.to_be_bytes());
        request[8..].copy_from_slice(&message);
        self.ask(&request).map(drop)
    }

    /// Clears the screen of the phone (`NOKXCC`).
    pub fn clear_screen(&mut self) -> Result<(), Error> {
        self.ask(b"NOKXCC").map(drop)
    }

    /// Locks the flashing application again (`NOKXFO`).
    pub fn relock(&mut self) -> Result<(), Error> {
        self.ask(&request(b"NOKXFO", 7)).map(drop)
    }

    /// Starts collecting telemetry (`NOKS`). The phone does not answer.
    pub fn telemetry_start(&mut self) -> Result<(), Error> {
        self.send(b"NOKS")
    }

    /// Stops collecting telemetry (`NOKN`). The phone does not answer.
    pub fn telemetry_end(&mut self) -> Result<(), Error> {
        self.send(b"NOKN")
    }

    /// Lists a directory of a partition (`NOKXCD`).
    ///
    /// The size of the listing is asked first, see
    /// [`Ufp::read_directory_entries_size`].
    pub fn directory_entries(
        &mut self,
        partition: &str,
        directory: &str,
    ) -> Result<Vec<FileInfo>, Error> {
        let partition_bytes = partition_name(partition)?;
        let directory_bytes = text::utf16le_bytes(directory);
        // The original puts a longer name over the fields that follow it.
        if directory_bytes.len() > MAX_DIRECTORY_NAME * 2 {
            return Err(Error::InvalidArgument(
                "a directory name has at most 512 characters",
            ));
        }
        let size = self.read_directory_entries_size(partition, directory)?;

        let mut request = request(b"NOKXCD", 1114);
        request[6..6 + partition_bytes.len()].copy_from_slice(&partition_bytes);
        request[78..78 + directory_bytes.len()].copy_from_slice(&directory_bytes);
        // The field has room for 32 bits. Eight more bytes follow that the
        // original leaves empty.
        request[1102..1106].copy_from_slice(&(size as u32).to_be_bytes());

        let answer = self.ask(&request)?;
        if answer.len() < 0x10 {
            return Err(Error::BadAnswer(
                "the answer is too short for a directory listing",
            ));
        }
        flash::check_status(&answer)?;
        let listing = be::read_u32(&answer, 8)
            .ok()
            .and_then(|length| usize::try_from(length).ok())
            .and_then(|length| wpi_bytes::slice(&answer, 12, length).ok())
            .ok_or(Error::BadAnswer("the directory listing is cut off"))?;
        FileInfo::parse_list(listing)
    }

    /// Reads the flashing log of the phone (`NOKXFX`), in as many parts as it
    /// takes. An empty log reads as an empty text.
    pub fn read_log(&mut self) -> Result<String, Error> {
        // What is left of the transfer size of the phone after the header of
        // an answer.
        const HEADER_SIZE: usize = 0x0C;
        const LARGEST_PART: u64 = 0xE000 - HEADER_SIZE as u64;

        let length = self.read_log_size(DeviceLogType::Flashing)?;
        let mut log = String::new();
        let mut offset = 0u64;
        while offset < length {
            let part = LARGEST_PART.min(length - offset);
            let mut request = request(b"NOKXFX", 0x13);
            request[6] = DeviceLogType::Flashing as u8;
            request[7..11].copy_from_slice(&(part as u32).to_be_bytes());
            request[11..19].copy_from_slice(&offset.to_be_bytes());

            let answer = self.ask(&request)?;
            let text = answer
                .get(HEADER_SIZE..)
                .ok_or(Error::BadAnswer("a part of the log has no header"))?;
            // Like the original, a part that comes back shorter than asked
            // for is taken as it is and the next part starts where it should.
            log.push_str(&ascii(text));
            offset += part;
        }
        Ok(log)
    }

    /// Restarts the phone (`NOKR`). The phone does not answer.
    ///
    /// The original ignores a request that cannot be sent, on the assumption
    /// that the phone is restarting already. Here that is [`Error::Send`].
    pub fn reset(&mut self) -> Result<NextMode, Error> {
        self.send(b"NOKR")?;
        Ok(NextMode::Reboot)
    }

    /// Switches the phone off (`NOKZ`). The phone does not answer.
    pub fn shutdown(&mut self) -> Result<NextMode, Error> {
        self.send(b"NOKZ")?;
        Ok(NextMode::Off)
    }

    /// Switches the phone to Mass Storage mode (`NOKM`).
    pub fn mass_storage(&mut self) -> Result<NextMode, Error> {
        self.leave(&request(b"NOKM", 7), NextMode::MassStorage)
    }

    /// Restarts the phone (`NOKXCBR`).
    pub fn reboot(&mut self) -> Result<NextMode, Error> {
        self.leave(b"NOKXCBR", NextMode::Reboot)
    }

    /// Starts the flashing application again (`NOKXCBU`).
    pub fn switch_to_ufp(&mut self) -> Result<NextMode, Error> {
        self.leave(b"NOKXCBU", NextMode::Ufp)
    }

    /// Goes on booting the operating system (`NOKXCBW`).
    pub fn continue_boot(&mut self) -> Result<NextMode, Error> {
        self.leave(b"NOKXCBW", NextMode::OperatingSystem)
    }

    /// Switches the phone off (`NOKXCBZ`). The phone does not answer.
    pub fn power_off(&mut self) -> Result<NextMode, Error> {
        self.send(b"NOKXCBZ")?;
        Ok(NextMode::Off)
    }

    /// Starts the flashing application as a boot application (`NOKXCBT`).
    /// The phone does not answer.
    pub fn transition_to_ufp_boot_app(&mut self) -> Result<NextMode, Error> {
        self.send(b"NOKXCBT")?;
        Ok(NextMode::UfpBootApp)
    }
}

#[cfg(test)]
pub(crate) mod testing {
    //! Helpers for the tests of this crate.

    /// The answer to a parameter query that carries `value`.
    pub(crate) fn param_answer(param: &[u8; 4], value: &[u8]) -> Vec<u8> {
        let mut answer = b"NOKXFR\0".to_vec();
        answer.extend_from_slice(param);
        answer.extend_from_slice(&[0, 0]);
        answer.extend_from_slice(&(value.len() as u32).to_be_bytes());
        answer.extend_from_slice(value);
        answer
    }
}

#[cfg(test)]
mod tests {
    use wpi_transport::testing::{Event, ScriptedTransport};

    use super::testing::param_answer;
    use super::*;

    fn phone<const N: usize>(answers: [&[u8]; N]) -> Ufp<ScriptedTransport> {
        Ufp::new(ScriptedTransport::new(answers.map(<[u8]>::to_vec)))
    }

    #[test]
    fn the_last_pipe_of_each_direction_is_picked() {
        assert_eq!(
            select_pipes(&[0x81, 0x01, 0x82, 0x02]),
            Some(Pipes {
                input: 0x82,
                output: 0x02
            })
        );
        assert_eq!(
            select_pipes(&[0x03, 0x83]),
            Some(Pipes {
                input: 0x83,
                output: 0x03
            })
        );
        assert_eq!(select_pipes(&[0x81, 0x82]), None);
        assert_eq!(select_pipes(&[0x01]), None);
        assert_eq!(select_pipes(&[]), None);
    }

    #[test]
    fn a_request_is_one_write_and_one_read_of_the_buffer_size() {
        let mut ufp = phone([b"NOKI"]);
        ufp.hello().unwrap();
        let transport = ufp.into_inner();
        assert_eq!(
            transport.events(),
            [
                Event::Write(b"NOKI".to_vec()),
                Event::Read {
                    max: ANSWER_BUFFER_SIZE,
                    data: b"NOKI".to_vec()
                }
            ]
        );
    }

    #[test]
    fn an_answer_in_pieces_is_put_together() {
        let answer = gpt_answer(512);
        let (first, rest) = answer.split_at(ANSWER_PIECE_SIZE);
        let mut ufp = phone([first, rest, b"NOKI"]);
        assert_eq!(ufp.read_gpt().unwrap().gpt.partitions[0].name, "SBL1");
        ufp.hello().unwrap();

        // Nothing follows when the last piece is a full one as well.
        let answer = [b'x'; 2 * ANSWER_PIECE_SIZE];
        let (first, rest) = answer.split_at(ANSWER_PIECE_SIZE);
        assert_eq!(phone([first, rest]).execute(b"NOKXFX").unwrap(), answer);
    }

    #[test]
    fn hello_wants_its_own_signature_back() {
        assert!(matches!(phone([b"NOKX"]).hello(), Err(Error::BadAnswer(_))));
        assert!(matches!(phone([b"NO"]).hello(), Err(Error::BadAnswer(_))));
        assert!(matches!(phone([b""]).hello(), Err(Error::BadAnswer(_))));
        assert!(matches!(phone([b"NOKU"]).hello(), Err(Error::NotSupported)));
        assert!(matches!(
            phone([]).hello(),
            Err(Error::NoAnswer(TransportError::Timeout))
        ));
    }

    #[test]
    fn a_request_that_cannot_be_sent_is_reported() {
        let mut transport = ScriptedTransport::default();
        transport.disconnect_after_writes(0);
        let mut ufp = Ufp::new(transport);
        assert!(matches!(
            ufp.hello(),
            Err(Error::Send(TransportError::Disconnected))
        ));
        assert!(matches!(ufp.reset(), Err(Error::Send(_))));
        assert!(matches!(ufp.shutdown(), Err(Error::Send(_))));
        assert!(matches!(ufp.reboot(), Err(Error::Send(_))));
        assert!(matches!(ufp.telemetry_start(), Err(Error::Send(_))));
        assert!(ufp.into_inner().written().is_empty());
    }

    #[test]
    fn commands_after_which_the_phone_leaves() {
        // With an answer, without one, and when the phone does not know the command.
        let mut ufp = phone([b"NOKXCBR\0\0"]);
        assert_eq!(ufp.reboot().unwrap(), NextMode::Reboot);
        assert_eq!(ufp.reboot().unwrap(), NextMode::Reboot);
        assert_eq!(ufp.switch_to_ufp().unwrap(), NextMode::Ufp);
        assert_eq!(ufp.continue_boot().unwrap(), NextMode::OperatingSystem);
        assert_eq!(ufp.mass_storage().unwrap(), NextMode::MassStorage);
        assert_eq!(
            ufp.into_inner().written(),
            [
                b"NOKXCBR".as_slice(),
                b"NOKXCBR",
                b"NOKXCBU",
                b"NOKXCBW",
                b"NOKM\0\0\0"
            ]
        );
        assert!(matches!(
            phone([b"NOKU"]).mass_storage(),
            Err(Error::NotSupported)
        ));

        // These have no answer: nothing is read.
        let mut ufp = phone([]);
        assert_eq!(ufp.reset().unwrap(), NextMode::Reboot);
        assert_eq!(ufp.shutdown().unwrap(), NextMode::Off);
        assert_eq!(ufp.power_off().unwrap(), NextMode::Off);
        assert_eq!(
            ufp.transition_to_ufp_boot_app().unwrap(),
            NextMode::UfpBootApp
        );
        ufp.telemetry_start().unwrap();
        ufp.telemetry_end().unwrap();
        let transport = ufp.into_inner();
        assert_eq!(
            transport.written(),
            [
                b"NOKR".as_slice(),
                b"NOKZ",
                b"NOKXCBZ",
                b"NOKXCBT",
                b"NOKS",
                b"NOKN"
            ]
        );
        assert_eq!(transport.events().len(), 6);
    }

    #[test]
    fn commands_that_stay_need_an_answer() {
        let mut ufp = phone([b"NOKXFO\0\0", b"NOKXCC\0\0", b"NOKXCM\0\0"]);
        ufp.relock().unwrap();
        ufp.clear_screen().unwrap();
        ufp.display_custom_message("Hi \u{1F600}", 0x0102).unwrap();
        assert!(matches!(ufp.relock(), Err(Error::NoAnswer(_))));
        let transport = ufp.into_inner();
        let written = transport.written();
        assert_eq!(written[0], b"NOKXFO\0");
        assert_eq!(written[1], b"NOKXCC");
        assert_eq!(
            written[2],
            [
                b'N', b'O', b'K', b'X', b'C', b'M', 0x01, 0x02, b'H', 0, b'i', 0, b' ', 0, 0x3D,
                0xD8, 0x00, 0xDE
            ]
        );
        assert!(matches!(
            phone([b"NOKU"]).clear_screen(),
            Err(Error::NotSupported)
        ));
    }

    #[test]
    fn echo_returns_what_follows_the_signature() {
        let mut ufp = phone([b"NOKXCEabcd", b"NOKXCEab", b"NOKXCE"]);
        assert_eq!(ufp.echo(b"abc").unwrap(), b"abc");
        assert!(matches!(ufp.echo(b"abc"), Err(Error::BadAnswer(_))));
        assert_eq!(ufp.echo(b"").unwrap(), b"");
        assert_eq!(ufp.into_inner().written()[0], b"NOKXCE\x00\x00\x00\x03abc");
    }

    #[test]
    fn phone_info_is_asked_once() {
        let answer = b"NOKV\0\x02\x02\x00\x01\x05\x01\x10\x00\x03\x01\x00\x05";
        let mut ufp = phone([answer]);
        assert_eq!(
            ufp.phone_info().unwrap().secure_ffu_supported_protocol_mask,
            5
        );
        assert!(ufp.phone_info().unwrap().is_flash_app());
        assert_eq!(ufp.into_inner().written(), [b"NOKV"]);

        // A failed query is not remembered.
        let mut ufp = phone([b"NOKU", b"NOKV", answer]);
        assert!(matches!(ufp.phone_info(), Err(Error::NotSupported)));
        assert!(matches!(ufp.phone_info(), Err(Error::BadAnswer(_))));
        assert!(ufp.phone_info().is_ok());
        assert!(ufp.phone_info().is_ok());
        assert_eq!(ufp.into_inner().written().len(), 3);
    }

    fn gpt_answer(sector_size: usize) -> Vec<u8> {
        let mut answer = vec![0u8; 8 + sector_size * 2 + 0x4000];
        answer[..4].copy_from_slice(b"NOKT");
        let header = 8 + sector_size;
        answer[header..header + 8].copy_from_slice(b"EFI PART");
        answer[header + 0x0C] = 0x5C;
        answer[header + 0x50] = 0x80;
        answer[header + 0x54] = 0x80;
        // With small sectors the entries follow one sector after the header.
        if sector_size == 512 {
            let entry = header + 0x200;
            answer[entry + 0x20] = 0x22;
            answer[entry + 0x28] = 0x41;
            answer[entry + 0x38..entry + 0x40].copy_from_slice(&text::utf16le_bytes("SBL1"));
        }
        answer
    }

    #[test]
    fn partition_table_with_small_and_large_sectors() {
        let small = gpt_answer(512);
        assert_eq!(small.len(), 0x4408);
        let table = phone([&small]).read_gpt().unwrap();
        assert_eq!(table.sector_size, 512);
        assert_eq!(table.gpt.partitions.len(), 1);
        assert_eq!(table.gpt.partitions[0].name, "SBL1");
        assert_eq!(table.gpt.partitions[0].first_sector(), 0x22);
        assert_eq!(table.gpt.header_offset(), 0);
        assert_eq!(table.gpt.buffer().len(), 0x4200);

        let large = gpt_answer(4096);
        assert_eq!(large.len(), 0x6008);
        let table = phone([&large]).read_gpt().unwrap();
        assert_eq!(table.sector_size, 4096);
        assert!(table.gpt.partitions.is_empty());
    }

    #[test]
    fn partition_table_errors() {
        let good = gpt_answer(512);

        let mut rejected = good.clone();
        rejected[7] = 0x02;
        assert!(matches!(
            phone([&rejected]).read_gpt(),
            Err(Error::Rejected { code: 2 })
        ));
        // A short answer with a result code names the code.
        assert!(matches!(
            phone([b"NOKT\0\0\x00\x12"]).read_gpt(),
            Err(Error::Rejected { code: 0x12 })
        ));
        assert!(matches!(
            phone([&good[..0x4407]]).read_gpt(),
            Err(Error::BadAnswer(_))
        ));
        assert!(matches!(
            phone([b"NOKT"]).read_gpt(),
            Err(Error::BadAnswer(_))
        ));
        let mut odd = good.clone();
        odd.push(0);
        assert!(matches!(phone([&odd]).read_gpt(), Err(Error::BadAnswer(_))));
        let mut unsigned = good.clone();
        unsigned[8 + 512] = b'X';
        assert!(matches!(
            phone([&unsigned]).read_gpt(),
            Err(Error::Gpt(wpi_gpt::Error::SignatureNotFound))
        ));
        assert!(matches!(
            phone([b"NOKU"]).read_gpt(),
            Err(Error::NotSupported)
        ));
        assert!(matches!(phone([]).read_gpt(), Err(Error::NoAnswer(_))));
    }

    fn listing_answer(listing: &[u8]) -> Vec<u8> {
        let mut answer = b"NOKXCD\0\0".to_vec();
        answer.extend_from_slice(&(listing.len() as u32).to_be_bytes());
        answer.extend_from_slice(listing);
        answer.resize(answer.len().max(0x10), 0);
        answer
    }

    fn entry(name: &str) -> Vec<u8> {
        let name = text::utf16le_bytes(&format!("{name}\0"));
        let mut entry = vec![0u8; 80];
        entry[0] = (80 + name.len()) as u8;
        entry.extend_from_slice(&name);
        entry
    }

    #[test]
    fn directory_listing_asks_for_the_size_first() {
        let listing = [entry("."), entry("mobilestartup.efi")].concat();
        let size = param_answer(b"DES\0", &0x0000_0001_0000_0168u64.to_be_bytes());
        let mut ufp = phone([&size, &listing_answer(&listing)]);
        let entries = ufp
            .directory_entries("EFIESP", "\\Windows\\System32\\Boot")
            .unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.file_name.as_str())
                .collect::<Vec<_>>(),
            [".", "mobilestartup.efi"]
        );

        let transport = ufp.into_inner();
        let written = transport.written();
        assert_eq!(written.len(), 2);
        let directory = text::utf16le_bytes("\\Windows\\System32\\Boot");
        assert_eq!(written[0].len(), 87 + directory.len() + 2);
        assert_eq!(&written[0][..11], b"NOKXFR\0DES\0");
        assert_eq!(&written[0][15..27], text::utf16le_bytes("EFIESP"));
        assert_eq!(&written[0][87..87 + directory.len()], directory);

        assert_eq!(written[1].len(), 1114);
        assert_eq!(&written[1][..6], b"NOKXCD");
        assert_eq!(&written[1][6..18], text::utf16le_bytes("EFIESP"));
        assert_eq!(&written[1][78..78 + directory.len()], directory);
        // Only the low 32 bits of the size fit.
        assert_eq!(&written[1][1102..1106], [0x00, 0x00, 0x01, 0x68]);
        assert_eq!(&written[1][1106..], [0; 8]);
    }

    #[test]
    fn directory_listing_errors() {
        let size = param_answer(b"DES\0", &0x168u64.to_be_bytes());

        let mut ufp = phone([]);
        assert!(matches!(
            ufp.directory_entries(&"P".repeat(36), "\\"),
            Err(Error::InvalidArgument(_))
        ));
        assert!(matches!(
            ufp.directory_entries("EFIESP", &"d".repeat(513)),
            Err(Error::InvalidArgument(_))
        ));
        assert!(ufp.into_inner().written().is_empty());

        // An empty directory.
        let listing = phone([&size, &listing_answer(&[])])
            .directory_entries("EFIESP", "\\")
            .unwrap();
        assert!(listing.is_empty());

        let mut rejected = listing_answer(&[]);
        rejected[7] = 0x02;
        assert!(matches!(
            phone([&size, &rejected]).directory_entries("EFIESP", "\\"),
            Err(Error::Rejected { code: 2 })
        ));
        assert!(matches!(
            phone([&size, b"NOKXCD\0\0"]).directory_entries("EFIESP", "\\"),
            Err(Error::BadAnswer(_))
        ));
        let mut cut = listing_answer(&entry("a"));
        cut.pop();
        assert!(matches!(
            phone([&size, &cut]).directory_entries("EFIESP", "\\"),
            Err(Error::BadAnswer(_))
        ));
        // An entry of size zero, which the original never gets past.
        assert!(matches!(
            phone([&size, &listing_answer(&[0; 80])]).directory_entries("EFIESP", "\\"),
            Err(Error::BadAnswer(_))
        ));
        assert!(matches!(
            phone([&size]).directory_entries("EFIESP", "\\"),
            Err(Error::NoAnswer(_))
        ));
        assert!(matches!(
            phone([b"NOKXFR\0\0\0\x0E"]).directory_entries("EFIESP", "\\"),
            Err(Error::NoValue)
        ));
    }

    fn log_part(text: &[u8]) -> Vec<u8> {
        let mut answer = b"NOKXFX\0\0\0\0\0\0".to_vec();
        answer.extend_from_slice(text);
        answer
    }

    #[test]
    fn log_is_read_in_parts() {
        const PART: usize = 0xDFF4;
        let text: Vec<u8> = (0..PART * 2 + 10)
            .map(|index| b'a' + (index % 26) as u8)
            .collect();
        let size = param_answer(b"LZ\0\0", &(text.len() as u64).to_be_bytes());
        let mut ufp = phone([
            &size,
            &log_part(&text[..PART]),
            &log_part(&text[PART..PART * 2]),
            &log_part(&text[PART * 2..]),
        ]);
        assert_eq!(ufp.read_log().unwrap().as_bytes(), text);

        let transport = ufp.into_inner();
        let written = transport.written();
        assert_eq!(written.len(), 4);
        assert_eq!(written[0], b"NOKXFR\0LZ\0\0\0\0\0\0\x01");
        assert_eq!(
            written[1],
            b"NOKXFX\x01\x00\x00\xDF\xF4\0\0\0\0\0\0\0\0".as_slice()
        );
        assert_eq!(
            written[2],
            b"NOKXFX\x01\x00\x00\xDF\xF4\0\0\0\0\0\0\xDF\xF4".as_slice()
        );
        assert_eq!(
            written[3],
            b"NOKXFX\x01\x00\x00\x00\x0A\0\0\0\0\0\x01\xBF\xE8".as_slice()
        );
    }

    #[test]
    fn log_edge_cases() {
        let size = |length: u64| param_answer(b"LZ\0\0", &length.to_be_bytes());

        // An empty log: only the size is asked.
        let mut ufp = phone([&size(0)]);
        assert_eq!(ufp.read_log().unwrap(), "");
        assert_eq!(ufp.into_inner().written().len(), 1);

        // Bytes that are not ASCII become question marks.
        assert_eq!(
            phone([&size(3), &log_part(b"a\xFFb")]).read_log().unwrap(),
            "a?b"
        );
        assert!(matches!(
            phone([&size(3), b"NOKXFX\0\0\0\0\0"]).read_log(),
            Err(Error::BadAnswer(_))
        ));
        assert!(matches!(
            phone([&size(3)]).read_log(),
            Err(Error::NoAnswer(_))
        ));
        assert!(matches!(phone([]).read_log(), Err(Error::NoAnswer(_))));
        assert!(matches!(
            phone([b"NOKU"]).read_log(),
            Err(Error::NotSupported)
        ));
    }
}
