//! The service operations, each started from whatever mode the phone is in.

use std::time::Duration;

use lumia_flashapp::{FlashAppPhoneInfo, FlashOptions, ModeChange, PhoneMode, Progress};
use qcom_edl::{Firehose, Sahara};
use wpi_ffu::{Ffu, ImageSource};
use wpi_gpt::Gpt;
use wpi_transport::TransportError;

use crate::bus::Bus;
use crate::error::Error;
use crate::phone::{Mode, Phone};
use crate::session::Session;
use crate::switch::{SwitchOptions, switch_to};

/// How long a phone gets to come back when its connection broke in the
/// middle of a flash over Simple IO.
const FLASH_RETURN_TIMEOUT: Duration = Duration::from_secs(30);

/// What flashing an FFU image left behind.
#[derive(Debug, Clone)]
pub struct FlashReport {
    /// What the flash application told about the phone before the image was
    /// sent. `None` when the phone took the image in Simple IO or UFP mode.
    pub info: Option<FlashAppPhoneInfo>,
    /// Whether the signature check was skipped, which is done when the boot
    /// loader of the phone is not secure.
    pub signature_check_skipped: bool,
    /// What the phone does after the flash: it was told to restart.
    pub then: Option<ModeChange>,
}

impl FlashReport {
    /// What to tell the user after the flash, when something is to be told.
    pub fn hint(&self) -> Option<&'static str> {
        // Seen on a Lumia 640: only a second flash of the image helped. Its
        // flash application still checked the signature.
        let info = self.info.as_ref()?;
        let unlocked = info.flash_app_protocol_version_major >= 2 && !info.uefi_secure_boot_enabled;
        unlocked.then_some(
            "The phone had an unlocked boot loader. It may come back in flash mode instead of \
             starting Windows. If it does, flash the same image once more.",
        )
    }
}

/// What the test of an emergency programmer showed.
#[derive(Debug, Clone)]
pub struct ProgrammerTest {
    /// What the flash application told about the phone, when the phone had
    /// to be switched to emergency mode first.
    pub info: Option<FlashAppPhoneInfo>,
    /// The answer of the programmer to the command that restarts the phone.
    pub answer: String,
}

/// One phone and the operations on it.
///
/// Every operation first brings the phone into the mode it needs, which can
/// mean that the phone restarts once or twice. When an operation fails on
/// the way, the connection is given up, and the next operation looks for
/// the phone again.
pub struct Lumia<B: Bus> {
    session: Session<B>,
    phone: Option<Phone<B::Link>>,
    find_within: Duration,
}

impl<B: Bus> Lumia<B> {
    /// The phone on a bus. Nothing is looked for yet.
    pub fn new(bus: B) -> Self {
        Lumia {
            session: Session::new(bus),
            phone: None,
            find_within: Duration::ZERO,
        }
    }

    /// Sets how long an operation waits for a phone to be plugged in when
    /// none is connected. The default is not to wait.
    pub fn set_find_timeout(&mut self, timeout: Duration) {
        self.find_within = timeout;
    }

    /// The session that follows the phone.
    pub fn session_mut(&mut self) -> &mut Session<B> {
        &mut self.session
    }

    /// The mode of the phone, when it is connected.
    pub fn mode(&self) -> Option<Mode> {
        self.phone.as_ref().map(Phone::mode)
    }

    /// The connected phone with the protocol of its mode, for what this type
    /// has no operation for.
    pub fn phone_mut(&mut self) -> Option<&mut Phone<B::Link>> {
        self.phone.as_mut()
    }

    /// Closes the connection to the phone. The next operation looks for the
    /// phone again.
    pub fn disconnect(&mut self) {
        self.phone = None;
    }

    /// Finds the phone, when that was not done yet, and returns its mode.
    pub fn connect(&mut self) -> Result<Mode, Error> {
        if self.phone.is_none() {
            let found = self.session.connect(self.find_within)?;
            self.phone = Some(found.phone);
        }
        Ok(self.mode().unwrap_or(Mode::Normal))
    }

    /// Brings the phone into `target` mode.
    pub fn switch_to(
        &mut self,
        target: Mode,
        options: &mut SwitchOptions<'_>,
    ) -> Result<&mut Phone<B::Link>, Error> {
        self.connect()?;
        let phone = self.phone.take().ok_or(Error::NoPhone {
            waited: self.find_within,
        })?;
        let phone = switch_to(&mut self.session, phone, target, options)?;
        if phone.mode() != target {
            let found = phone.mode();
            self.phone = Some(phone);
            return Err(Error::WrongMode {
                wanted: target,
                found,
            });
        }
        Ok(self.phone.insert(phone))
    }

    /// Waits until Windows on a phone in normal mode has finished starting.
    /// [`switch_to`](Self::switch_to) does this by itself; it is needed
    /// before a restart command that goes to the phone directly. Does nothing
    /// in another mode.
    pub fn wait_for_windows(&mut self, options: &mut SwitchOptions<'_>) -> Result<(), Error> {
        match &mut self.phone {
            Some(Phone::Normal(care)) => {
                crate::switch::wait_for_windows(&mut self.session, care, options)
            }
            _ => Ok(()),
        }
    }

    /// Switches the phone off (see [`crate::switch_off`]). The connection is
    /// given up whatever comes of it.
    pub fn switch_off(&mut self, options: &mut SwitchOptions<'_>) -> Result<(), Error> {
        self.connect()?;
        let phone = self.phone.take().ok_or(Error::NoPhone {
            waited: self.find_within,
        })?;
        crate::switch::switch_off(&mut self.session, phone, options)
    }

    /// Takes the connected phone out, for an operation that this type has
    /// none for and that needs the phone by value; the session stays here.
    /// The next operation looks for the phone again.
    pub fn take_phone(&mut self) -> Option<Phone<B::Link>> {
        self.phone.take()
    }

    /// Reads what the flash application tells about the phone: versions,
    /// platform, firmware, the hash of the root key and the security state.
    /// The phone is restarted into flash mode when it is in another mode.
    ///
    /// This is `-ShowPhoneInfo` of the original; [`FlashAppPhoneInfo::log_lines`]
    /// gives the lines that it prints.
    pub fn phone_info(
        &mut self,
        options: &mut SwitchOptions<'_>,
    ) -> Result<FlashAppPhoneInfo, Error> {
        let Phone::Flash(app) = self.switch_to(Mode::Flash, options)? else {
            unreachable!("switch_to gives the mode that was asked for");
        };
        Ok(app.read_phone_info(true)?)
    }

    /// Reads the partition table of the phone through the boot manager. The
    /// phone is restarted into the boot manager when it is in another mode.
    ///
    /// This is what `-ReadGPT` and `-BackupGPT` of the original do.
    pub fn read_gpt(&mut self, options: &mut SwitchOptions<'_>) -> Result<Gpt, Error> {
        let Phone::BootManager(manager) = self.switch_to(Mode::BootManager, options)? else {
            unreachable!("switch_to gives the mode that was asked for");
        };
        Ok(manager.read_gpt()?)
    }

    /// Flashes a signed FFU image and restarts the phone. The phone is
    /// restarted into flash mode first when it is in another mode. Only a
    /// phone in Simple IO or UFP mode, which has no way to flash mode, takes
    /// the image where it is.
    ///
    /// `progress` is called with how much is written and how much there is:
    /// bytes over Simple IO, chunks in the other modes. The signature check
    /// is skipped when the boot loader of the phone is not secure, as the
    /// original does.
    ///
    /// This is `-FlashFFU` of the original, which only flashes in flash mode.
    /// The connection is closed afterwards, because the phone restarts.
    pub fn flash_ffu<S: ImageSource>(
        &mut self,
        ffu: Ffu<S>,
        progress: Option<&mut dyn FnMut(u64, u64)>,
        options: &mut SwitchOptions<'_>,
    ) -> Result<FlashReport, Error> {
        match self.connect()? {
            Mode::SimpleIo => return self.flash_over_simple_io(ffu, progress, options),
            Mode::Ufp => return self.flash_over_ufp(ffu, progress),
            _ => {}
        }
        let Phone::Flash(app) = self.switch_to(Mode::Flash, options)? else {
            unreachable!("switch_to gives the mode that was asked for");
        };
        let info = app.read_phone_info(true)?;
        let signature_check_skipped = !info.is_bootloader_secure;
        let flash_options = if signature_check_skipped {
            FlashOptions::SKIP_SIGNATURE_CHECK
        } else {
            FlashOptions::NONE
        };
        let mut counter =
            progress.map(|report| Progress::with_report(ffu.total_chunk_count(), report));
        let result = app.flash_ffu(ffu, true, flash_options, counter.as_mut());
        drop(counter);
        // Whether it worked or not, the phone is not left in a state to go on with.
        self.disconnect();
        Ok(FlashReport {
            info: Some(info),
            signature_check_skipped,
            then: result?,
        })
    }

    fn flash_over_simple_io<S: ImageSource>(
        &mut self,
        ffu: Ffu<S>,
        progress: Option<&mut dyn FnMut(u64, u64)>,
        options: &mut SwitchOptions<'_>,
    ) -> Result<FlashReport, Error> {
        let Some(Phone::SimpleIo(phone)) = self.phone.take() else {
            unreachable!("the caller looked at the mode");
        };
        let session = &mut self.session;
        let mut say = |message: &str| {
            if let Some(progress) = options.progress.as_deref_mut() {
                progress(message);
            }
        };
        let mut lost = None;
        // Not the fast transfer: with that one a flash cannot go on after the
        // connection broke.
        let result = phone.flash_ffu(ffu, false, progress, |link| {
            // The phone cannot be opened again before this.
            drop(link);
            say(&format!(
                "The connection to the phone broke. Waiting {} seconds for the phone to come back...",
                FLASH_RETURN_TIMEOUT.as_secs()
            ));
            match back_in_simple_io(session) {
                Ok(link) => {
                    say("The phone is back, the flash goes on...");
                    Ok(link)
                }
                Err(error) => {
                    lost = Some(error);
                    Err(TransportError::Disconnected)
                }
            }
        });
        if let Some(error) = lost {
            return Err(error);
        }
        result?;
        Ok(FlashReport {
            info: None,
            signature_check_skipped: false,
            then: Some(ModeChange::Reconnect(PhoneMode::Restart)),
        })
    }

    fn flash_over_ufp<S: ImageSource>(
        &mut self,
        ffu: Ffu<S>,
        progress: Option<&mut dyn FnMut(u64, u64)>,
    ) -> Result<FlashReport, Error> {
        let Some(Phone::Ufp(mut ufp)) = self.phone.take() else {
            unreachable!("the caller looked at the mode");
        };
        let signature_check_skipped = !ufp.phone_info()?.is_bootloader_secure;
        let mut flash_options = ms_ufp::FlashOptions::default();
        if signature_check_skipped {
            flash_options.header_options = ms_ufp::FlashOptions::SKIP_SIGNATURE_CHECK;
        }
        ufp.flash_ffu(ffu, flash_options, progress)?;
        Ok(FlashReport {
            info: None,
            signature_check_skipped,
            then: Some(ModeChange::Reconnect(PhoneMode::Restart)),
        })
    }

    /// Sends an emergency programmer to the phone and tells it to restart
    /// the phone, which shows that the phone accepts and runs this
    /// programmer. A phone that is not in emergency mode is restarted into
    /// flash mode and from there into emergency mode.
    ///
    /// This is `-TestProgrammer` of the original. The connection is closed
    /// afterwards, because the phone restarts.
    pub fn test_programmer(
        &mut self,
        programmer: &[u8],
        options: &mut SwitchOptions<'_>,
    ) -> Result<ProgrammerTest, Error> {
        let mut info = None;
        if self.connect()? != Mode::QualcommDownload {
            info = Some(self.phone_info(options)?);
        }
        let Phone::QualcommDownload(serial) = self.switch_to(Mode::QualcommDownload, options)?
        else {
            unreachable!("switch_to gives the mode that was asked for");
        };
        let result = Sahara::new(serial)
            .load_programmer(programmer)
            .and_then(|_| Firehose::new(serial).reset());
        self.disconnect();
        Ok(ProgrammerTest {
            info,
            answer: result?,
        })
    }
}

/// Opens a phone again whose connection broke in the middle of a flash.
fn back_in_simple_io<B: Bus>(session: &mut Session<B>) -> Result<B::Link, Error> {
    // A phone that was unplugged may stay in the list for a moment. When it
    // does not leave, only the connection broke.
    let _ = session.wait_until_gone(Duration::from_secs(1));
    match session.connect(FLASH_RETURN_TIMEOUT)?.phone {
        Phone::SimpleIo(phone) => Ok(phone.into_inner()),
        other => Err(Error::WrongMode {
            wanted: Mode::SimpleIo,
            found: other.mode(),
        }),
    }
}

#[cfg(test)]
mod tests;
