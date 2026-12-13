//! The boot manager.

use std::ops::{Deref, DerefMut};

use wpi_gpt::Gpt;
use wpi_transport::Transport;

use crate::error::Error;
use crate::info::{FlashAppType, InfoAnswer, PhoneInfoState};
use crate::mode::{ModeChange, PhoneMode};
use crate::uefi::{
    NokiaUefi, SecureBootKeyType, check_accepted, gpt_chunk_from_answer, gpt_from_answer,
    result_code,
};

/// What the boot manager tells about itself and the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BootManagerPhoneInfo {
    /// How much was read.
    pub state: PhoneInfoState,
    /// The application that answered. `None` when it did not say.
    pub app: Option<FlashAppType>,
    /// Major version of the flash application on the phone.
    pub flash_app_version_major: u8,
    /// Minor version of the flash application on the phone.
    pub flash_app_version_minor: u8,
    /// Major version of the flash protocol.
    pub flash_app_protocol_version_major: u8,
    /// Minor version of the flash protocol.
    pub flash_app_protocol_version_minor: u8,
    /// Major version of the boot manager.
    pub boot_manager_version_major: u8,
    /// Minor version of the boot manager.
    pub boot_manager_version_minor: u8,
    /// Major version of the protocol of the boot manager.
    pub boot_manager_protocol_version_major: u8,
    /// Minor version of the protocol of the boot manager.
    pub boot_manager_protocol_version_minor: u8,
    /// Largest transfer that the phone takes.
    pub transfer_size: u32,
    /// Whether the manufacturing operating system can be loaded over USB.
    pub mmos_over_usb_supported: bool,
}

impl BootManagerPhoneInfo {
    /// Takes over what an answer to `NOKV` says.
    fn apply(&mut self, answer: &InfoAnswer<'_>) -> Result<(), Error> {
        let app = answer.app()?;
        self.app = Some(app);
        if app == FlashAppType::BootManager {
            let versions = answer.versions()?;
            self.boot_manager_protocol_version_major = versions.protocol_major;
            self.boot_manager_protocol_version_minor = versions.protocol_minor;
            self.boot_manager_version_major = versions.major;
            self.boot_manager_version_minor = versions.minor;
        }

        for block in answer.subblocks()? {
            let payload = block.payload;
            match block.id {
                0x01 => self.transfer_size = answer.u32(payload)?,
                0x04 => {
                    self.flash_app_protocol_version_major = answer.byte(payload)?;
                    self.flash_app_protocol_version_minor = answer.byte(payload + 1)?;
                    self.flash_app_version_major = answer.byte(payload + 2)?;
                    self.flash_app_version_minor = answer.byte(payload + 3)?;
                }
                0x1F => self.mmos_over_usb_supported = answer.byte(payload)? == 1,
                _ => {}
            }
        }
        Ok(())
    }

    /// The lines that the original writes to its log for this information.
    /// The two lines about the flash application come twice there, and here.
    pub fn log_lines(&self) -> Vec<String> {
        if self.app != Some(FlashAppType::BootManager) {
            return Vec::new();
        }
        let flash_app = format!(
            "Flash app: {}.{}",
            self.flash_app_version_major, self.flash_app_version_minor
        );
        let flash_protocol = format!(
            "Flash protocol: {}.{}",
            self.flash_app_protocol_version_major, self.flash_app_protocol_version_minor
        );
        vec![
            format!(
                "Bootmanager: {}.{}",
                self.boot_manager_version_major, self.boot_manager_version_minor
            ),
            format!(
                "Bootmanager protocol: {}.{}",
                self.boot_manager_protocol_version_major, self.boot_manager_protocol_version_minor
            ),
            flash_app.clone(),
            flash_protocol.clone(),
            flash_app,
            flash_protocol,
        ]
    }
}

/// A connection to the boot manager.
///
/// The commands that all applications know are reached through this type as
/// well, see [`NokiaUefi`].
#[derive(Debug)]
pub struct BootManager<T> {
    uefi: NokiaUefi<T>,
    info: BootManagerPhoneInfo,
}

impl<T> Deref for BootManager<T> {
    type Target = NokiaUefi<T>;

    fn deref(&self) -> &Self::Target {
        &self.uefi
    }
}

impl<T> DerefMut for BootManager<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.uefi
    }
}

impl<T: Transport> BootManager<T> {
    /// Takes over a connection and sets the default time limits.
    pub fn new(transport: T) -> Result<Self, Error> {
        Ok(Self {
            uefi: NokiaUefi::new(transport)?,
            info: BootManagerPhoneInfo::default(),
        })
    }

    /// Gives the connection back.
    pub fn into_inner(self) -> T {
        self.uefi.into_inner()
    }

    /// What was read about the phone so far, without asking it.
    pub fn info(&self) -> &BootManagerPhoneInfo {
        &self.info
    }

    /// Reads what the boot manager tells about itself and the phone
    /// (`NOKV`).
    ///
    /// The phone is asked once; later calls give what was read. A phone
    /// that does not know the command gives empty information.
    pub fn read_phone_info(&mut self) -> Result<BootManagerPhoneInfo, Error> {
        if self.info.state == PhoneInfoState::Empty {
            let answer = self.uefi.execute(b"NOKV")?;
            if let Some(answer) = InfoAnswer::new(&answer)? {
                // Nothing is kept of an answer that cannot be read to its end.
                let mut info = self.info;
                info.apply(&answer)?;
                self.info = info;
            }
            self.info.state = PhoneInfoState::Basic;
        }
        Ok(self.info)
    }

    /// The information of [`read_phone_info`](Self::read_phone_info), with
    /// the way the original treats a phone that stays silent before a
    /// restart command: it goes on as if the boot manager was an old one.
    fn info_or_default(&mut self) -> Result<BootManagerPhoneInfo, Error> {
        match self.read_phone_info() {
            Err(Error::BadConnection(_)) => Ok(self.info),
            other => other,
        }
    }

    /// Reads the partition table (`NOKT`). The boot manager gives it on
    /// locked phones as well.
    pub fn read_gpt(&mut self) -> Result<Gpt, Error> {
        let answer = self.read_gpt_answer()?;
        gpt_from_answer(&answer)
    }

    /// Reads the first sectors of the disk (`NOKT`): the protective MBR and
    /// the partition table, at the start of a buffer of `size` bytes that is
    /// zero otherwise. `size` is at least 0x4400.
    pub fn gpt_chunk(&mut self, size: u32) -> Result<Vec<u8>, Error> {
        let answer = self.read_gpt_answer()?;
        gpt_chunk_from_answer(&answer, size)
    }

    fn read_gpt_answer(&mut self) -> Result<Vec<u8>, Error> {
        let answer = self.uefi.read_gpt_answer()?;
        match result_code(&answer)? {
            0 => Ok(answer),
            code => Err(Error::Refused {
                command: "reading the partition table",
                code,
            }),
        }
    }

    /// Restarts the phone into mass storage mode (`NOKM`).
    pub fn reset_to_mass_storage_mode(&mut self) -> Result<ModeChange, Error> {
        let answer = self.uefi.execute(b"NOKM")?;
        check_accepted(&answer, "the restart to mass storage mode")?;
        Ok(ModeChange::Reconnect(PhoneMode::MassStorage))
    }

    /// Lets the phone go on to start Windows (`NOKA`). There is no answer.
    pub fn continue_boot(&mut self) -> Result<ModeChange, Error> {
        self.uefi.send(b"NOKA")?;
        Ok(ModeChange::Reconnect(PhoneMode::Normal))
    }

    /// Provisions the keys for UEFI Secure Boot (`NOKXBK`).
    pub fn provision_secure_boot_keys(&mut self, key_type: SecureBootKeyType) -> Result<(), Error> {
        self.uefi.provision_keys(b"NOKXBK", key_type)
    }

    /// Switches the phone off (`NOKZ`).
    ///
    /// The original does not care whether an answer comes; here a missing
    /// answer is an error that a caller may well ignore.
    pub fn shutdown(&mut self) -> Result<ModeChange, Error> {
        self.uefi.execute(b"NOKZ")?;
        Ok(ModeChange::Reconnect(PhoneMode::Off))
    }

    /// Restarts the phone (`NOKR`). There is no answer.
    ///
    /// The original takes a failure to send this for a phone that is
    /// already restarting and goes on.
    pub fn reset_phone(&mut self) -> Result<ModeChange, Error> {
        self.uefi.send(b"NOKR")?;
        Ok(ModeChange::Reconnect(PhoneMode::Restart))
    }

    /// Starts the flash application (`NOKS`). There is no answer.
    ///
    /// This only works from the boot manager: a phone that is in the flash
    /// application already does not restart and stops answering. A boot
    /// manager of version 2 or later hands over on the open connection.
    /// Unlike after the other switches, the new application is not told to
    /// keep the phone from restarting on its own; the caller has to send
    /// [`disable_reboot_timeout`](NokiaUefi::disable_reboot_timeout) to it.
    pub fn reset_phone_to_flash_mode(&mut self) -> Result<ModeChange, Error> {
        let modern = self.info_or_default()?.boot_manager_version_major >= 2;
        self.uefi.send(b"NOKS")?;
        if !modern {
            return Ok(ModeChange::Reconnect(PhoneMode::Flash));
        }
        self.info.app = Some(FlashAppType::FlashApp);
        Ok(ModeChange::SameConnection(FlashAppType::FlashApp))
    }

    /// Starts the phone info application with the command of old boot
    /// managers (`NOKP`). There is no answer. A boot manager of version 2
    /// or later hands over on the open connection and the new application
    /// is told not to restart the phone on its own.
    pub fn switch_to_phone_info_app_legacy(&mut self) -> Result<ModeChange, Error> {
        let modern = self.info_or_default()?.boot_manager_version_major >= 2;
        self.uefi.send(b"NOKP")?;
        if !modern {
            return Ok(ModeChange::Reconnect(PhoneMode::PhoneInfo));
        }
        // The original does not look at the answer.
        let _ = self.uefi.disable_reboot_timeout();
        self.info.app = Some(FlashAppType::PhoneInfoApp);
        Ok(ModeChange::SameConnection(FlashAppType::PhoneInfoApp))
    }
}

#[cfg(test)]
mod tests {
    use wpi_transport::testing::ScriptedTransport;

    use super::*;
    use crate::error::FlashError;

    fn boot_manager(answers: &[&[u8]]) -> BootManager<ScriptedTransport> {
        BootManager::new(ScriptedTransport::new(
            answers.iter().map(|answer| answer.to_vec()),
        ))
        .unwrap()
    }

    const INFO_V1: &[u8] =
        b"NOKV\0\x01\x01\x04\x01\x09\x03\x01\x00\x04\x00\x10\x00\x00\x04\x00\x04\x01\x0F\x01\x05\x1F\x00\x01\x01";
    const INFO_V2: &[u8] = b"NOKV\0\x01\x02\x00\x02\x03\x00";

    #[test]
    fn information_of_the_boot_manager() {
        let mut app = boot_manager(&[INFO_V1]);
        let info = app.read_phone_info().unwrap();
        assert_eq!(
            info,
            BootManagerPhoneInfo {
                state: PhoneInfoState::Basic,
                app: Some(FlashAppType::BootManager),
                flash_app_version_major: 1,
                flash_app_version_minor: 5,
                flash_app_protocol_version_major: 1,
                flash_app_protocol_version_minor: 15,
                boot_manager_version_major: 1,
                boot_manager_version_minor: 9,
                boot_manager_protocol_version_major: 1,
                boot_manager_protocol_version_minor: 4,
                transfer_size: 0x0010_0000,
                mmos_over_usb_supported: true,
            }
        );
        assert_eq!(app.read_phone_info().unwrap(), info);
        assert_eq!(app.info(), &info);
        assert_eq!(app.into_inner().written(), [b"NOKV"]);

        assert_eq!(
            info.log_lines(),
            [
                "Bootmanager: 1.9",
                "Bootmanager protocol: 1.4",
                "Flash app: 1.5",
                "Flash protocol: 1.15",
                "Flash app: 1.5",
                "Flash protocol: 1.15",
            ]
        );
    }

    #[test]
    fn information_from_another_application_or_none() {
        let mut app = boot_manager(&[b"NOKV\0\x02\x02\x00\x02\x1B\x00"]);
        let info = app.read_phone_info().unwrap();
        assert_eq!(info.app, Some(FlashAppType::FlashApp));
        assert_eq!(info.boot_manager_version_major, 0);
        assert!(info.log_lines().is_empty());

        let mut app = boot_manager(&[b"NOKU"]);
        let info = app.read_phone_info().unwrap();
        assert_eq!((info.state, info.app), (PhoneInfoState::Basic, None));

        // A block that is cut off: nothing is kept and the phone is asked again.
        let mut app = boot_manager(&[b"NOKV\0\x01\x01\x04\x01\x09\x01\x04\x00\x04\x01", INFO_V2]);
        assert!(matches!(app.read_phone_info(), Err(Error::BadAnswer)));
        assert_eq!(app.info(), &BootManagerPhoneInfo::default());
        assert_eq!(app.read_phone_info().unwrap().boot_manager_version_major, 2);

        let mut app = boot_manager(&[]);
        assert!(matches!(
            app.read_phone_info(),
            Err(Error::BadConnection(_))
        ));
        assert_eq!(app.info().state, PhoneInfoState::Empty);
    }

    #[test]
    fn the_partition_table_needs_no_unlocked_phone() {
        let mut answer = b"NOKT\0\0\0\0".to_vec();
        answer.resize(0x4408, 0);
        answer[0x208..0x210].copy_from_slice(b"EFI PART");
        answer[0x208 + 0x50] = 0x80;
        answer[0x208 + 0x54] = 0x80;
        let mut refused = answer.clone();
        refused[7] = 0x12;

        let mut app = boot_manager(&[&answer[..], &answer, &refused, &answer[..0x4407], b"NOKU"]);
        let gpt = app.read_gpt().unwrap();
        assert_eq!(gpt.buffer().len(), 0x4200);
        assert_eq!(app.gpt_chunk(0x4400).unwrap()[0x200..0x208], *b"EFI PART");
        assert!(matches!(
            app.read_gpt(),
            Err(Error::Refused { code: 0x12, .. })
        ));
        assert!(matches!(app.read_gpt(), Err(Error::BadAnswer)));
        assert!(matches!(app.gpt_chunk(0x8000), Err(Error::NotSupported)));
        assert!(matches!(app.read_gpt(), Err(Error::BadConnection(_))));
        // Only NOKT went out: the boot manager is not asked about itself first.
        assert!(app.into_inner().written().iter().all(|w| *w == b"NOKT"));
    }

    #[test]
    fn mass_storage_mode_needs_an_answer() {
        let mut app = boot_manager(&[b"NOKM\0\0\0\0", b"NOKM\0\0\0\x07", b"NOKU", b"NOKM"]);
        assert_eq!(
            app.reset_to_mass_storage_mode().unwrap(),
            ModeChange::Reconnect(PhoneMode::MassStorage)
        );
        assert!(matches!(
            app.reset_to_mass_storage_mode(),
            Err(Error::Refused { code: 7, .. })
        ));
        assert!(matches!(
            app.reset_to_mass_storage_mode(),
            Err(Error::NotSupported)
        ));
        assert!(matches!(
            app.reset_to_mass_storage_mode(),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(
            app.reset_to_mass_storage_mode(),
            Err(Error::BadConnection(_))
        ));
    }

    #[test]
    fn commands_without_an_answer() {
        let mut app = boot_manager(&[b"NOKZ"]);
        assert_eq!(
            app.continue_boot().unwrap(),
            ModeChange::Reconnect(PhoneMode::Normal)
        );
        assert_eq!(
            app.reset_phone().unwrap(),
            ModeChange::Reconnect(PhoneMode::Restart)
        );
        assert_eq!(
            app.shutdown().unwrap(),
            ModeChange::Reconnect(PhoneMode::Off)
        );
        assert!(matches!(app.shutdown(), Err(Error::BadConnection(_))));
        let phone = app.into_inner();
        assert_eq!(phone.written(), [b"NOKA", b"NOKR", b"NOKZ", b"NOKZ"]);
        // Only the shutdown waits for an answer.
        assert_eq!(phone.events().len(), 1 + 4 + 2);
    }

    #[test]
    fn keys_are_provisioned_with_the_command_of_the_boot_manager() {
        let mut app = boot_manager(&[b"NOKXBK\0\0\0\0", b"NOKXBK\x12\0\0\0"]);
        app.provision_secure_boot_keys(SecureBootKeyType::Retail)
            .unwrap();
        assert!(matches!(
            app.provision_secure_boot_keys(SecureBootKeyType::Engineering),
            Err(Error::Flash(FlashError { code: 0x12 }))
        ));
        assert_eq!(app.into_inner().written(), [b"NOKXBK\0\0", b"NOKXBK\0\x01"]);
    }

    #[test]
    fn an_old_boot_manager_restarts_into_the_other_applications() {
        let mut app = boot_manager(&[INFO_V1]);
        assert_eq!(
            app.reset_phone_to_flash_mode().unwrap(),
            ModeChange::Reconnect(PhoneMode::Flash)
        );
        assert_eq!(
            app.switch_to_phone_info_app_legacy().unwrap(),
            ModeChange::Reconnect(PhoneMode::PhoneInfo)
        );
        assert_eq!(app.info().app, Some(FlashAppType::BootManager));
        assert_eq!(app.into_inner().written(), [b"NOKV", b"NOKS", b"NOKP"]);
    }

    #[test]
    fn a_new_boot_manager_hands_over_on_the_same_connection() {
        let mut app = boot_manager(&[INFO_V2]);
        assert_eq!(
            app.reset_phone_to_flash_mode().unwrap(),
            ModeChange::SameConnection(FlashAppType::FlashApp)
        );
        assert_eq!(app.info().app, Some(FlashAppType::FlashApp));
        assert_eq!(app.into_inner().written(), [b"NOKV", b"NOKS"]);

        let mut app = boot_manager(&[INFO_V2, b"NOKD"]);
        assert_eq!(
            app.switch_to_phone_info_app_legacy().unwrap(),
            ModeChange::SameConnection(FlashAppType::PhoneInfoApp)
        );
        assert_eq!(app.info().app, Some(FlashAppType::PhoneInfoApp));
        assert_eq!(app.into_inner().written(), [b"NOKV", b"NOKP", b"NOKD"]);
    }

    #[test]
    fn a_silent_boot_manager_is_taken_for_an_old_one() {
        let mut app = boot_manager(&[]);
        assert_eq!(
            app.reset_phone_to_flash_mode().unwrap(),
            ModeChange::Reconnect(PhoneMode::Flash)
        );
        assert_eq!(app.into_inner().written(), [b"NOKV", b"NOKS"]);

        let mut gone = ScriptedTransport::default();
        gone.disconnect_after_writes(0);
        let mut app = BootManager::new(gone).unwrap();
        assert!(matches!(
            app.switch_to_phone_info_app_legacy(),
            Err(Error::BadConnection(_))
        ));
    }

    #[test]
    fn the_shared_commands_are_within_reach() {
        let mut app = boot_manager(&[b"NOKI", INFO_V2]);
        app.hello().unwrap();
        assert_eq!(app.flash_app_type().unwrap(), FlashAppType::BootManager);
        assert!(!app.last_communication_failed());
    }
}
