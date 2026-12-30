//! The phone as the notifier of the original sees it: the current model,
//! which is replaced when the phone arrives anew or another application
//! takes over the connection, and gone while the phone is off the bus.
//!
//! The original waits for events (`WaitForArrival`, `WaitForRemoval`); a
//! [`Bus`] is looked at instead. A phone that left and came back between
//! two looks at the bus in the same mode is not seen to have left.

use std::time::Duration;

use lumia_flashapp::{BootManager, FlashApp, ModeChange, NokiaUefi, PhoneInfoApp};
use wpi_core::{Bus, BusDevice, Mode, Phone, Session, SwitchOptions};

use crate::error::{Error, Result, Wait};

/// The phone that an operation follows.
pub(crate) struct Tracker<'s, B: Bus> {
    session: &'s mut Session<B>,
    phone: Option<Phone<B::Link>>,
    /// The device the phone was last seen as, until it is seen to leave. It
    /// outlives `phone` when the connection is closed on purpose: an arrival
    /// only counts once this device has left.
    watched: Option<BusDevice>,
    /// Counts the models: a new one for every arrival and every change of
    /// application. Comparing two counts is `ReferenceEquals(CurrentModel, X)`.
    model: u64,
}

impl<'s, B: Bus> Tracker<'s, B> {
    pub(crate) fn new(session: &'s mut Session<B>, phone: Option<Phone<B::Link>>) -> Self {
        let watched = phone.as_ref().and_then(|_| session.device().cloned());
        Tracker {
            session,
            phone,
            watched,
            model: 0,
        }
    }

    /// Gives up the phone, as far as it is connected.
    pub(crate) fn into_phone(self) -> Option<Phone<B::Link>> {
        self.phone
    }

    /// The mode of the phone; `None` while it is off the bus or closed.
    pub(crate) fn mode(&self) -> Option<Mode> {
        self.phone.as_ref().map(Phone::mode)
    }

    /// Which model is current; `None` while there is none.
    pub(crate) fn model(&self) -> Option<u64> {
        self.phone.as_ref().map(|_| self.model)
    }

    pub(crate) fn phone_mut(&mut self) -> Option<&mut Phone<B::Link>> {
        self.phone.as_mut()
    }

    /// Closes the connection, as the original closes the serial port of a
    /// phone in emergency mode. The phone still has to leave before it can
    /// arrive again.
    pub(crate) fn close(&mut self) {
        self.phone = None;
    }

    pub(crate) fn unexpected(&self, wanted: Mode) -> Error {
        Error::UnexpectedMode {
            wanted,
            found: self.mode(),
        }
    }

    /// The flash application, or "Unexpected Mode".
    pub(crate) fn flash(&mut self) -> Result<&mut FlashApp<B::Link>> {
        let found = self.mode();
        match self.phone.as_mut() {
            Some(Phone::Flash(app)) => Ok(app),
            _ => Err(Error::UnexpectedMode {
                wanted: Mode::Flash,
                found,
            }),
        }
    }

    /// The boot manager, or "Unexpected Mode".
    pub(crate) fn boot_manager(&mut self) -> Result<&mut BootManager<B::Link>> {
        let found = self.mode();
        match self.phone.as_mut() {
            Some(Phone::BootManager(manager)) => Ok(manager),
            _ => Err(Error::UnexpectedMode {
                wanted: Mode::BootManager,
                found,
            }),
        }
    }

    /// The phone info application, or "Unexpected Mode".
    pub(crate) fn phone_info(&mut self) -> Result<&mut PhoneInfoApp<B::Link>> {
        let found = self.mode();
        match self.phone.as_mut() {
            Some(Phone::PhoneInfo(app)) => Ok(app),
            _ => Err(Error::UnexpectedMode {
                wanted: Mode::PhoneInfo,
                found,
            }),
        }
    }

    /// The UEFI application, whichever of the three it is
    /// (`NokiaPhoneModel` of the original).
    pub(crate) fn uefi(&mut self) -> Option<&mut NokiaUefi<B::Link>> {
        match self.phone.as_mut() {
            Some(Phone::Flash(app)) => Some(app),
            Some(Phone::BootManager(manager)) => Some(manager),
            Some(Phone::PhoneInfo(app)) => Some(app),
            _ => None,
        }
    }

    /// Whether the phone is in the mass storage mode that is left with the
    /// patch of this tool.
    pub(crate) fn has_only_a_disk(&self) -> bool {
        self.watched
            .as_ref()
            .is_some_and(wpi_core::switch::has_only_a_disk)
    }

    /// Lets time pass (`Task.Delay`).
    pub(crate) fn pause(&mut self, duration: Duration) {
        self.session.bus_mut().pause(duration);
    }

    /// The session, to look for the disk of a phone in mass storage mode.
    pub(crate) fn session_mut(&mut self) -> &mut Session<B> {
        self.session
    }

    pub(crate) fn elapsed(&mut self) -> Duration {
        self.session.bus_mut().elapsed()
    }

    /// Whether the watched device is on the bus.
    fn present(&mut self) -> Result<bool> {
        let Some(device) = self.watched.clone() else {
            return Ok(false);
        };
        Ok(self
            .session
            .bus_mut()
            .devices()
            .map_err(wpi_core::Error::from)?
            .iter()
            .any(|other| other.is_same_connection(&device)))
    }

    /// Looks once whether the phone left; the notifier of the original
    /// would have told by now.
    pub(crate) fn refresh(&mut self) -> Result<()> {
        if self.watched.is_some() && !self.present()? {
            self.watched = None;
            self.phone = None;
        }
        Ok(())
    }

    /// Takes over what a command that changes the application did: when
    /// another application took over the open connection, the model is
    /// replaced the way the notifier of the original does it
    /// (`InterfaceChanged`, see [`wpi_core::phone::take_over`]). When the
    /// phone restarts for it, nothing changes until it is seen to leave.
    pub(crate) fn follow(&mut self, change: ModeChange) -> Result<()> {
        let ModeChange::SameConnection(app) = change else {
            return Ok(());
        };
        let Some(phone) = self.phone.take() else {
            return Ok(());
        };
        let link = match phone {
            Phone::Flash(app) => app.into_inner(),
            Phone::BootManager(manager) => manager.into_inner(),
            Phone::PhoneInfo(app) => app.into_inner(),
            other => {
                self.phone = Some(other);
                return Ok(());
            }
        };
        let phone = wpi_core::phone::take_over(link, app)?.phone;
        self.session.note_mode(phone.mode());
        self.phone = Some(phone);
        self.model += 1;
        Ok(())
    }

    /// Waits up to `limit` for the phone to leave. Returns whether it did,
    /// or was gone already.
    pub(crate) fn wait_for_removal(&mut self, limit: Duration) -> Result<bool> {
        let Some(device) = self.watched.clone() else {
            self.phone = None;
            return Ok(true);
        };
        let gone = wpi_core::wait_until_gone(self.session.bus_mut(), &device, limit)
            .map_err(wpi_core::Error::from)?;
        if gone {
            self.watched = None;
            self.phone = None;
        }
        Ok(gone)
    }

    /// `WaitForArrival` with a time limit: waits until the phone leaves, if
    /// it is still there, and comes back, all within `limit`. Returns
    /// whether it came back. When it did not, the phone is either still the
    /// one it was or gone ([`Self::mode`] tells).
    pub(crate) fn wait_for_arrival(&mut self, limit: Duration) -> Result<bool> {
        let start = self.elapsed();
        if !self.wait_for_removal(limit)? {
            return Ok(false);
        }
        let left = limit.saturating_sub(self.elapsed().saturating_sub(start));
        match self.session.connect(left) {
            Ok(found) => {
                self.phone = Some(found.phone);
                self.watched = self.session.device().cloned();
                self.model += 1;
                Ok(true)
            }
            Err(wpi_core::Error::NoPhone { .. }) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// Waits for the phone to come back, or fails with [`Error::Timeout`].
    pub(crate) fn expect_arrival(&mut self, limit: Duration, what: Wait) -> Result<()> {
        if self.wait_for_arrival(limit)? {
            Ok(())
        } else {
            Err(Error::Timeout {
                what,
                waited: limit,
            })
        }
    }

    /// `WaitForRestartAfterFlash`: looks every `poll` for up to `limit`
    /// whether the phone left, and goes on in any case.
    pub(crate) fn wait_for_restart(&mut self, limit: Duration, poll: Duration) -> Result<()> {
        if self.phone.is_none() {
            return Ok(());
        }
        let start = self.elapsed();
        loop {
            self.refresh()?;
            if self.phone.is_none() || self.elapsed().saturating_sub(start) >= limit {
                return Ok(());
            }
            self.pause(poll);
        }
    }

    /// Takes the phone that is on the bus now, if there is one, without
    /// waiting for it; else the phone is gone.
    fn reattach(&mut self) -> Result<()> {
        self.phone = None;
        self.watched = None;
        match self.session.connect(Duration::ZERO) {
            Ok(found) => {
                self.phone = Some(found.phone);
                self.watched = self.session.device().cloned();
                self.model += 1;
                Ok(())
            }
            Err(wpi_core::Error::NoPhone { .. }) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// `SwitchModeViewModel.SwitchTo` on the phone.
    pub(crate) fn switch_to(
        &mut self,
        target: Mode,
        options: &mut SwitchOptions<'_>,
    ) -> Result<()> {
        let phone = self.phone.take().ok_or(Error::UnexpectedMode {
            wanted: target,
            found: None,
        })?;
        let before = phone.mode();
        let phone = match wpi_core::switch_to(self.session, phone, target, options) {
            Ok(phone) => phone,
            Err(error) => {
                // The notifier of the original still knows the phone after a
                // failed switch; so does this, when the phone is there.
                self.reattach()?;
                return Err(error.into());
            }
        };
        if phone.mode() != before {
            self.model += 1;
            self.watched = self.session.device().cloned();
        }
        self.phone = Some(phone);
        Ok(())
    }
}
