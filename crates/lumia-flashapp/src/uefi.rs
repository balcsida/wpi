//! What the three applications have in common: how a command is sent and
//! answered, the commands that all of them know, and the mode switches.

use std::time::Duration;

use wpi_bytes::{be, le};
use wpi_gpt::Gpt;
use wpi_transport::Transport;

use crate::error::{Error, FlashError};
use crate::info::{CommonPhoneInfo, FlashAppType, InfoAnswer, PhoneInfoState};
use crate::mode::{ModeChange, PhoneMode};

/// Time limit of a transfer unless the caller sets another one.
pub const DEFAULT_TRANSFER_TIMEOUT: Duration = Duration::from_millis(30_000);

/// Time limit for a first question to a phone that may not answer at all.
pub const FAST_PROBE_TIMEOUT: Duration = Duration::from_millis(3_000);

/// Size of the buffer that every answer is read into. The largest answer,
/// the partition table, is 0x4408 bytes.
pub const ANSWER_BUFFER_SIZE: usize = 0x8000;

/// Length of the answer to `NOKT`: a header of 8 bytes, the sector with the
/// protective MBR, and the 0x21 sectors of the partition table.
const GPT_ANSWER_SIZE: usize = 0x4408;

/// Which of the two key sets for UEFI Secure Boot to provision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecureBootKeyType {
    /// The keys of retail phones.
    Retail,
    /// The keys of engineering phones.
    Engineering,
}

impl SecureBootKeyType {
    /// The value as it is sent to the phone.
    pub fn value(self) -> u8 {
        match self {
            Self::Retail => 0,
            Self::Engineering => 1,
        }
    }
}

/// A request of `size` bytes that starts with `signature`. The rest is zero.
pub(crate) fn request(signature: &[u8], size: usize) -> Vec<u8> {
    let mut request = vec![0; size.max(signature.len())];
    request[..signature.len()].copy_from_slice(signature);
    request
}

/// The error for an answer that is too short to hold what was asked for.
/// The answer of a phone that does not know a command is four bytes.
pub(crate) fn short_answer(answer: &[u8]) -> Error {
    if answer.starts_with(b"NOKU") {
        Error::NotSupported
    } else {
        Error::BadAnswer
    }
}

/// The result code that most answers carry in bytes 6 and 7.
pub(crate) fn result_code(answer: &[u8]) -> Result<u16, Error> {
    be::read_u16(answer, 6).map_err(|_| short_answer(answer))
}

/// Checks the answer to a command of the kind that the original reports
/// with `NotSupportedException`: the mode switches and the parameter write.
pub(crate) fn check_accepted(answer: &[u8], command: &'static str) -> Result<(), Error> {
    if answer.len() < 4 {
        return Err(Error::BadAnswer);
    }
    if answer.starts_with(b"NOKU") {
        return Err(Error::NotSupported);
    }
    match result_code(answer)? {
        0 => Ok(()),
        code => Err(Error::Refused { command, code }),
    }
}

/// Checks the answer to a flash command: a result code other than zero is
/// an error of the flash application.
pub(crate) fn check_flash_result(answer: &[u8]) -> Result<(), Error> {
    match result_code(answer)? {
        0 => Ok(()),
        code => Err(Error::Flash(FlashError {
            code: u32::from(code),
        })),
    }
}

/// The partition table from an answer to `NOKT`.
pub(crate) fn gpt_from_answer(answer: &[u8]) -> Result<Gpt, Error> {
    // The header of the answer and the sector with the MBR are left out.
    // Like in the original the buffer keeps the length of the answer, so a
    // longer answer gives a table with zeros behind it.
    let mut buffer = vec![0; answer.len() - 0x208];
    buffer[..0x4200].copy_from_slice(&answer[0x208..GPT_ANSWER_SIZE]);
    Ok(Gpt::parse(buffer)?)
}

/// The first sectors of the disk from an answer to `NOKT`, in a buffer of
/// `size` bytes.
pub(crate) fn gpt_chunk_from_answer(answer: &[u8], size: u32) -> Result<Vec<u8>, Error> {
    if size < 0x4400 {
        return Err(Error::InvalidArgument(
            "a chunk with the partition table is at least 0x4400 bytes",
        ));
    }
    let mut chunk = vec![0; size as usize];
    chunk[..0x4400].copy_from_slice(&answer[8..GPT_ANSWER_SIZE]);
    Ok(chunk)
}

/// A connection to one of the UEFI applications, with the commands that all
/// three of them know.
///
/// Ask [`flash_app_type`](Self::flash_app_type) which application it is,
/// then take the transport back with [`into_inner`](Self::into_inner) and
/// hand it to [`BootManager`](crate::BootManager), [`FlashApp`](crate::FlashApp)
/// or [`PhoneInfoApp`](crate::PhoneInfoApp). Those give access to everything
/// in here as well.
#[derive(Debug)]
pub struct NokiaUefi<T> {
    transport: T,
    common_info: CommonPhoneInfo,
    last_communication_failed: bool,
}

impl<T: Transport> NokiaUefi<T> {
    /// Takes over a connection and sets the default time limits.
    pub fn new(mut transport: T) -> Result<Self, Error> {
        transport
            .set_timeout(DEFAULT_TRANSFER_TIMEOUT)
            .map_err(Error::BadConnection)?;
        Ok(Self {
            transport,
            common_info: CommonPhoneInfo::default(),
            last_communication_failed: false,
        })
    }

    /// Gives the connection back.
    pub fn into_inner(self) -> T {
        self.transport
    }

    /// Sets how long a transfer in either direction may take.
    pub fn set_transfer_timeout(&mut self, limit: Duration) -> Result<(), Error> {
        self.set_transfer_timeouts(Some(limit), Some(limit))
    }

    /// Sets how long a read and a write may take. `None` leaves that
    /// direction as it is.
    pub fn set_transfer_timeouts(
        &mut self,
        read: Option<Duration>,
        write: Option<Duration>,
    ) -> Result<(), Error> {
        self.transport
            .set_timeouts(read, write)
            .map_err(Error::BadConnection)
    }

    /// Cancels what is pending on both pipes and clears an error state, to
    /// get a phone that stopped answering to listen again.
    pub fn reset_device(&mut self) -> Result<(), Error> {
        self.transport.reset_pipes().map_err(Error::BadConnection)
    }

    /// Whether the last command that waits for an answer got none.
    ///
    /// Some operations go on when a question stays without an answer, as the
    /// original does, and give what they have. This tells such a result from
    /// one of a phone that answered.
    pub fn last_communication_failed(&self) -> bool {
        self.last_communication_failed
    }

    /// Sends a request and reads the answer.
    ///
    /// This is how every command with an answer goes over the wire. It is
    /// public for commands that this crate has no function for.
    pub fn execute(&mut self, request: &[u8]) -> Result<Vec<u8>, Error> {
        self.last_communication_failed = false;
        let answer = match self.transport.write(request) {
            Ok(()) => self.transport.read_vec(ANSWER_BUFFER_SIZE),
            Err(error) => Err(error),
        };
        answer.map_err(|error| {
            self.last_communication_failed = true;
            Error::BadConnection(error)
        })
    }

    /// Sends a request that has no answer.
    pub fn send(&mut self, request: &[u8]) -> Result<(), Error> {
        self.transport.write(request).map_err(Error::BadConnection)
    }

    /// Asks which application is running (`NOKV`).
    pub fn flash_app_type(&mut self) -> Result<FlashAppType, Error> {
        let answer = self.execute(b"NOKV")?;
        if answer.starts_with(b"NOKU") {
            return Err(Error::NotSupported);
        }
        answer
            .get(5)
            .map(|kind| FlashAppType::from(*kind))
            .ok_or(Error::BadAnswer)
    }

    /// Asks the application for its type and versions (`NOKV`).
    ///
    /// The phone is asked once; later calls give what was read. A phone
    /// that does not know the command gives information without an
    /// application type and with versions of zero.
    pub fn read_phone_info_common(&mut self) -> Result<CommonPhoneInfo, Error> {
        if self.common_info.state == PhoneInfoState::Empty {
            let answer = self.execute(b"NOKV")?;
            if let Some(answer) = InfoAnswer::new(&answer)? {
                let app = answer.app()?;
                let versions = answer.versions()?;
                self.common_info.app = Some(app);
                self.common_info.protocol_version_major = versions.protocol_major;
                self.common_info.protocol_version_minor = versions.protocol_minor;
                self.common_info.version_major = versions.major;
                self.common_info.version_minor = versions.minor;
            }
            self.common_info.state = PhoneInfoState::Basic;
        }
        Ok(self.common_info)
    }

    /// What was read about the application so far, without asking the phone.
    pub fn common_info(&self) -> &CommonPhoneInfo {
        &self.common_info
    }

    /// Tells the application not to restart the phone when it hears nothing
    /// for a while (`NOKD`).
    pub fn disable_reboot_timeout(&mut self) -> Result<(), Error> {
        self.execute(b"NOKD").map(|_| ())
    }

    /// Checks that the application listens (`NOKI`).
    pub fn hello(&mut self) -> Result<(), Error> {
        let answer = self.execute(b"NOKI")?;
        if answer.starts_with(b"NOKI") {
            Ok(())
        } else {
            Err(short_answer(&answer))
        }
    }

    /// Switches to the flash application (`NOKXCBF`).
    pub fn switch_to_flash_app(&mut self) -> Result<ModeChange, Error> {
        self.switch_application(b'F', FlashAppType::FlashApp, PhoneMode::Flash)
    }

    /// Switches to the phone info application (`NOKXCBP`).
    pub fn switch_to_phone_info_app(&mut self) -> Result<ModeChange, Error> {
        self.switch_application(b'P', FlashAppType::PhoneInfoApp, PhoneMode::PhoneInfo)
    }

    /// Switches to the boot manager (`NOKXCBB`).
    pub fn switch_to_boot_manager(&mut self) -> Result<ModeChange, Error> {
        self.switch_application(b'B', FlashAppType::BootManager, PhoneMode::BootManager)
    }

    /// Switches to the manufacturing operating system (`NOKXCBA`). It has to
    /// be loaded first, see [`FlashApp::flash_mmos`](crate::FlashApp::flash_mmos).
    pub fn switch_to_mmos(&mut self) -> Result<ModeChange, Error> {
        self.send_switch_command(b'A')?;
        Ok(ModeChange::Reconnect(PhoneMode::Mmos))
    }

    /// Switches to Windows (`NOKXCBW`).
    pub fn switch_to_normal_mode(&mut self) -> Result<ModeChange, Error> {
        self.send_switch_command(b'W')?;
        Ok(ModeChange::Reconnect(PhoneMode::Normal))
    }

    /// Switches to mass storage mode (`NOKXCBM`).
    pub fn switch_to_mass_storage_mode(&mut self) -> Result<ModeChange, Error> {
        self.send_switch_command(b'M')?;
        Ok(ModeChange::Reconnect(PhoneMode::MassStorage))
    }

    /// Restarts the phone (`NOKXCBR`).
    pub fn switch_to_reset(&mut self) -> Result<ModeChange, Error> {
        self.send_switch_command(b'R')?;
        Ok(ModeChange::Reconnect(PhoneMode::Restart))
    }

    /// Switches to the emergency download mode of the boot ROM (`NOKXCBE`).
    pub fn switch_to_emergency_mode(&mut self) -> Result<ModeChange, Error> {
        self.send_switch_command(b'E')?;
        Ok(ModeChange::Reconnect(PhoneMode::EmergencyDownload))
    }

    /// Sends the mode switch `NOKXCB` with the letter of a mode and checks
    /// that the phone takes it.
    pub fn send_switch_command(&mut self, mode: u8) -> Result<(), Error> {
        let mut request = request(b"NOKXCB", 7);
        request[6] = mode;
        let answer = self.execute(&request)?;
        check_accepted(&answer, "the mode switch")
    }

    /// The switch between the three applications.
    ///
    /// Applications of version 2 and later change places on the open
    /// connection, and are then told not to restart the phone on their own.
    /// Older ones make the phone leave the bus and come back.
    fn switch_application(
        &mut self,
        letter: u8,
        app: FlashAppType,
        mode: PhoneMode,
    ) -> Result<ModeChange, Error> {
        let modern = self.common_info_or_default()?.version_major >= 2;
        self.send_switch_command(letter)?;
        if !modern {
            return Ok(ModeChange::Reconnect(mode));
        }
        // The original does not look at the answer.
        let _ = self.disable_reboot_timeout();
        if app == FlashAppType::PhoneInfoApp {
            self.common_info.app = Some(app);
        }
        Ok(ModeChange::SameConnection(app))
    }

    /// The information of [`read_phone_info_common`](Self::read_phone_info_common),
    /// with the way the original treats a phone that stays silent: it goes
    /// on as if the application was an old one, and asks again next time.
    fn common_info_or_default(&mut self) -> Result<CommonPhoneInfo, Error> {
        match self.read_phone_info_common() {
            Err(Error::BadConnection(_)) => Ok(self.common_info),
            other => other,
        }
    }

    /// Sends `NOKT` and gives the whole answer when it is long enough to
    /// hold the partition table. The result code is left to the caller: the
    /// applications report it in different ways.
    pub(crate) fn read_gpt_answer(&mut self) -> Result<Vec<u8>, Error> {
        let answer = self.execute(b"NOKT")?;
        if answer.len() < GPT_ANSWER_SIZE {
            return Err(short_answer(&answer));
        }
        Ok(answer)
    }

    /// Provisions the keys for UEFI Secure Boot. `signature` is the command
    /// of the application that is asked.
    pub(crate) fn provision_keys(
        &mut self,
        signature: &[u8; 6],
        key_type: SecureBootKeyType,
    ) -> Result<(), Error> {
        let mut request = request(signature, 8);
        request[7] = key_type.value();
        let answer = self.execute(&request)?;
        if answer.len() < 10 {
            return Err(short_answer(&answer));
        }
        // The original reads this status as 32 bits little endian, unlike
        // the result codes of all other answers, which are 16 bits big
        // endian at the same place. Kept as it is.
        match le::read_u32(&answer, 6)? {
            0 => Ok(()),
            code => Err(Error::Flash(FlashError { code })),
        }
    }
}

#[cfg(test)]
mod tests {
    use wpi_transport::testing::{Event, ScriptedTransport};

    use super::*;

    fn connect(answers: &[&[u8]]) -> NokiaUefi<ScriptedTransport> {
        NokiaUefi::new(ScriptedTransport::new(answers.iter().map(|a| a.to_vec()))).unwrap()
    }

    #[test]
    fn a_new_connection_gets_the_default_time_limits() {
        let mut uefi = connect(&[]);
        uefi.set_transfer_timeout(FAST_PROBE_TIMEOUT).unwrap();
        uefi.set_transfer_timeouts(Some(Duration::from_secs(10)), None)
            .unwrap();
        uefi.reset_device().unwrap();
        let limit = Some(DEFAULT_TRANSFER_TIMEOUT);
        let probe = Some(FAST_PROBE_TIMEOUT);
        assert_eq!(
            uefi.into_inner().events(),
            [
                Event::SetTimeouts(limit, limit),
                Event::SetTimeouts(probe, probe),
                Event::SetTimeouts(Some(Duration::from_secs(10)), None),
                Event::ResetPipes,
            ]
        );
    }

    #[test]
    fn a_command_is_one_write_and_one_read_of_0x8000_bytes() {
        let mut uefi = connect(&[b"NOKV\0\x02\x01\x0F\x02\x05\0"]);
        assert_eq!(uefi.flash_app_type().unwrap(), FlashAppType::FlashApp);
        assert!(!uefi.last_communication_failed());
        let phone = uefi.into_inner();
        assert_eq!(phone.written(), [b"NOKV"]);
        assert!(matches!(phone.events()[2], Event::Read { max: 0x8000, .. }));
    }

    #[test]
    fn the_application_type_needs_six_bytes() {
        assert!(matches!(
            connect(&[b"NOKU"]).flash_app_type(),
            Err(Error::NotSupported)
        ));
        assert!(matches!(
            connect(&[b"NOKV\0"]).flash_app_type(),
            Err(Error::BadAnswer)
        ));
        let mut silent = connect(&[]);
        assert!(matches!(
            silent.flash_app_type(),
            Err(Error::BadConnection(_))
        ));
        assert!(silent.last_communication_failed());

        let mut gone = ScriptedTransport::default();
        gone.disconnect_after_writes(0);
        let mut gone = NokiaUefi::new(gone).unwrap();
        assert!(matches!(gone.hello(), Err(Error::BadConnection(_))));
        assert!(gone.last_communication_failed());
        assert!(matches!(gone.send(b"NOKR"), Err(Error::BadConnection(_))));
        // Nothing was read after the write that failed.
        assert_eq!(gone.into_inner().events().len(), 1);
    }

    #[test]
    fn common_information_is_asked_once() {
        let mut uefi = connect(&[b"NOKV\0\x01\x01\x02\x03\x04"]);
        let info = uefi.read_phone_info_common().unwrap();
        assert_eq!(
            info,
            CommonPhoneInfo {
                state: PhoneInfoState::Basic,
                app: Some(FlashAppType::BootManager),
                version_major: 3,
                version_minor: 4,
                protocol_version_major: 1,
                protocol_version_minor: 2,
            }
        );
        assert_eq!(uefi.read_phone_info_common().unwrap(), info);
        assert_eq!(uefi.common_info(), &info);
        assert_eq!(uefi.into_inner().written().len(), 1);
    }

    #[test]
    fn common_information_of_a_silent_or_short_phone() {
        let mut uefi = connect(&[b"NOKV\0\x01\x01\x02\x03", b"NOKU"]);
        assert!(matches!(
            uefi.read_phone_info_common(),
            Err(Error::BadAnswer)
        ));
        assert_eq!(uefi.common_info(), &CommonPhoneInfo::default());
        // A phone that does not know the command is not asked again.
        let info = uefi.read_phone_info_common().unwrap();
        assert_eq!(info.state, PhoneInfoState::Basic);
        assert_eq!(info.app, None);
        uefi.read_phone_info_common().unwrap();
        assert_eq!(uefi.into_inner().written().len(), 2);

        let mut silent = connect(&[]);
        assert!(matches!(
            silent.read_phone_info_common(),
            Err(Error::BadConnection(_))
        ));
        assert_eq!(silent.common_info().state, PhoneInfoState::Empty);
    }

    #[test]
    fn hello_and_the_reboot_timeout() {
        let mut uefi = connect(&[b"NOKI", b"NOKD", b"NOKU", b"NOK", b"NOKX"]);
        uefi.hello().unwrap();
        uefi.disable_reboot_timeout().unwrap();
        assert!(matches!(uefi.hello(), Err(Error::NotSupported)));
        assert!(matches!(uefi.hello(), Err(Error::BadAnswer)));
        assert!(matches!(uefi.hello(), Err(Error::BadAnswer)));
        assert!(matches!(
            uefi.disable_reboot_timeout(),
            Err(Error::BadConnection(_))
        ));
        assert_eq!(
            uefi.into_inner().written(),
            [b"NOKI", b"NOKD", b"NOKI", b"NOKI", b"NOKI", b"NOKD"]
        );
    }

    #[test]
    fn old_applications_leave_the_bus_on_a_switch() {
        let mut uefi = connect(&[b"NOKV\0\x01\x01\x00\x01\x09", b"NOKXCB\0\0"]);
        assert_eq!(
            uefi.switch_to_flash_app().unwrap(),
            ModeChange::Reconnect(PhoneMode::Flash)
        );
        assert_eq!(uefi.into_inner().written(), [&b"NOKV"[..], b"NOKXCBF"]);
    }

    #[test]
    fn new_applications_switch_on_the_same_connection() {
        let mut uefi = connect(&[
            b"NOKV\0\x02\x02\x00\x02\x00",
            b"NOKXCB\0\0",
            b"NOKD",
            b"NOKXCB\0\0",
            b"NOKD",
            b"NOKXCB\0\0",
        ]);
        assert_eq!(
            uefi.switch_to_phone_info_app().unwrap(),
            ModeChange::SameConnection(FlashAppType::PhoneInfoApp)
        );
        assert_eq!(uefi.common_info().app, Some(FlashAppType::PhoneInfoApp));
        // The answer to NOKD may be missing, and the versions are not asked for again.
        assert_eq!(
            uefi.switch_to_boot_manager().unwrap(),
            ModeChange::SameConnection(FlashAppType::BootManager)
        );
        assert_eq!(
            uefi.switch_to_flash_app().unwrap(),
            ModeChange::SameConnection(FlashAppType::FlashApp)
        );
        assert_eq!(
            uefi.into_inner().written(),
            [
                &b"NOKV"[..],
                b"NOKXCBP",
                b"NOKD",
                b"NOKXCBB",
                b"NOKD",
                b"NOKXCBF",
                b"NOKD"
            ]
        );
    }

    #[test]
    fn a_switch_goes_on_when_the_versions_stay_unknown() {
        let mut phone = ScriptedTransport::default();
        phone.silence().answer(*b"NOKXCB\0\0");
        let mut uefi = NokiaUefi::new(phone).unwrap();
        assert_eq!(
            uefi.switch_to_boot_manager().unwrap(),
            ModeChange::Reconnect(PhoneMode::BootManager)
        );
        assert_eq!(uefi.common_info().state, PhoneInfoState::Empty);

        // A garbled answer to NOKV stops it before the switch is sent.
        let mut garbled = connect(&[b"NOKV\0\x02", b"NOKXCB\0\0"]);
        assert!(matches!(
            garbled.switch_to_boot_manager(),
            Err(Error::BadAnswer)
        ));
        assert_eq!(garbled.into_inner().written(), [b"NOKV"]);
    }

    #[test]
    fn the_other_switches_are_one_command() {
        type Switch = fn(&mut NokiaUefi<ScriptedTransport>) -> Result<ModeChange, Error>;
        let cases: [(Switch, u8, PhoneMode); 5] = [
            (NokiaUefi::switch_to_mmos, b'A', PhoneMode::Mmos),
            (NokiaUefi::switch_to_normal_mode, b'W', PhoneMode::Normal),
            (
                NokiaUefi::switch_to_mass_storage_mode,
                b'M',
                PhoneMode::MassStorage,
            ),
            (NokiaUefi::switch_to_reset, b'R', PhoneMode::Restart),
            (
                NokiaUefi::switch_to_emergency_mode,
                b'E',
                PhoneMode::EmergencyDownload,
            ),
        ];
        for (switch, letter, mode) in cases {
            let mut uefi = connect(&[b"NOKXCB\0\0"]);
            assert_eq!(switch(&mut uefi).unwrap(), ModeChange::Reconnect(mode));
            let mut expected = b"NOKXCB".to_vec();
            expected.push(letter);
            assert_eq!(uefi.into_inner().written(), [&expected[..]]);
        }
    }

    #[test]
    fn answers_to_a_switch() {
        let refused = connect(&[b"NOKXCB\x12\x34"]).send_switch_command(b'F');
        assert!(matches!(
            refused,
            Err(Error::Refused {
                code: 0x1234,
                command: "the mode switch"
            })
        ));
        assert!(matches!(
            connect(&[b"NOKU"]).send_switch_command(b'F'),
            Err(Error::NotSupported)
        ));
        assert!(matches!(
            connect(&[b"NOK"]).send_switch_command(b'F'),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(
            connect(&[b"NOKXCB\0"]).send_switch_command(b'F'),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(
            connect(&[]).send_switch_command(b'F'),
            Err(Error::BadConnection(_))
        ));
    }

    #[test]
    fn key_provisioning_reads_its_status_little_endian() {
        let mut uefi = connect(&[b"NOKXFK\0\0\0\0", b"NOKXFK\x08\0\0\0", b"NOKXFK\0\0\0"]);
        uefi.provision_keys(b"NOKXFK", SecureBootKeyType::Engineering)
            .unwrap();
        assert!(matches!(
            uefi.provision_keys(b"NOKXBK", SecureBootKeyType::Retail),
            Err(Error::Flash(FlashError { code: 8 }))
        ));
        assert!(matches!(
            uefi.provision_keys(b"NOKXBK", SecureBootKeyType::Retail),
            Err(Error::BadAnswer)
        ));
        assert_eq!(
            uefi.into_inner().written(),
            [b"NOKXFK\0\x01", b"NOKXBK\0\0", b"NOKXBK\0\0"]
        );
    }

    #[test]
    fn the_partition_table_is_cut_out_of_the_answer() {
        let mut answer = vec![0u8; GPT_ANSWER_SIZE + 0x10];
        answer[..4].copy_from_slice(b"NOKT");
        answer[8] = 0xAA;
        answer[0x208..0x210].copy_from_slice(b"EFI PART");
        answer[0x208 + 0x50] = 0x80;
        answer[0x208 + 0x54] = 0x80;

        let gpt = gpt_from_answer(&answer).unwrap();
        assert_eq!(gpt.buffer().len(), 0x4210);
        assert_eq!(gpt.header_offset(), 0);
        assert!(gpt.partitions.is_empty());

        let chunk = gpt_chunk_from_answer(&answer, 0x5000).unwrap();
        assert_eq!(chunk.len(), 0x5000);
        assert_eq!(chunk[0], 0xAA);
        assert_eq!(&chunk[0x200..0x208], b"EFI PART");
        assert!(matches!(
            gpt_chunk_from_answer(&answer, 0x43FF),
            Err(Error::InvalidArgument(_))
        ));

        answer[0x208] = 0;
        assert!(matches!(gpt_from_answer(&answer), Err(Error::Gpt(_))));
    }
}
