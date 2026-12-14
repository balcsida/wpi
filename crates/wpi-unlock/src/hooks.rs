//! The steps of a mode switch that `wpi-core` leaves to its caller, as the
//! original takes them: the custom flash on the way to mass storage mode
//! (`LumiaV2CustomFlash` with the arguments of `SwitchModeViewModel`), the
//! packets on the diagnostic channel that end mass storage mode
//! (`MassStorage.Reboot`), and the Test Mode package from the repository
//! (`BootMMOSFromLocalPackage`).
//!
//! [`SwitchHooks`] holds all three, with the host that hears of the switch
//! and the store with the repository; [`SwitchHooks::options`] hands them to
//! [`wpi_core::switch_to`]. The command line and the GUI both build their
//! switches on it.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use wpi_core::switch::{DiagnosticSend, FindTestModePackage, ProgressDetail};
use wpi_core::{
    Bus, BusDevice, CustomFlashJob, DynBus, DynLink, HookError, MassStorageDiagnostic, Phone,
    Session, SwitchOptions, UsbBus,
};

use crate::FlashPart;
use crate::error::Error;
use crate::flash::{CustomFlash, Flasher};
use crate::host::{Activity, Event, Host, Limits};
use crate::store::ProfileStore;

/// Asks the user for the Test Mode package of a phone when the repository
/// has none: the phone type and the firmware version. This is the file
/// dialog of the original; `None` is a user who cancelled it.
pub type ChooseTestModePackage<'h> = dyn FnMut(&str, &str) -> Option<PathBuf> + 'h;

/// Asks the user what to do when the disk of the phone in mass storage
/// mode did not show up or could not be opened, with the error: `true` to
/// look again (after the user fixed what the error names), `false` to give
/// up. The phone stays in mass storage mode while the user decides.
pub type RetryDisk<'h> = dyn FnMut(&Error) -> bool + 'h;

/// What the hooks share: the host and the store, and what the custom flash
/// keeps between runs.
struct Shared<'h> {
    host: &'h mut dyn Host,
    store: &'h mut dyn ProfileStore,
    limits: Limits,
    newer_method_failed_for: HashSet<String>,
    choose_package: Option<Box<ChooseTestModePackage<'h>>>,
    retry_disk: Option<Box<RetryDisk<'h>>>,
}

/// The three steps of a mode switch that the caller supplies, built the way
/// the original does them, with the host that hears of the switch.
///
/// The host hears each line of the switch as [`Event::Status`] with
/// [`Activity::SwitchingMode`] (a second line as its `detail`), and the
/// loading of a Test Mode package as [`Event::Progress`]. During the custom
/// flash it hears only what the original lets through there: the search
/// for a flashing profile, the requests for a manual restart, and the log.
pub struct SwitchHooks<'h> {
    shared: Rc<RefCell<Shared<'h>>>,
    progress: Box<dyn FnMut(&str) + 'h>,
    progress_detail: Box<ProgressDetail<'h>>,
    flash_progress: Box<dyn FnMut(u64, u64) + 'h>,
    custom_flash: MassStorageFlash<'h>,
    diagnostic: Box<DiagnosticSend<'h>>,
    test_mode_package: Box<FindTestModePackage<'h>>,
}

impl<'h> SwitchHooks<'h> {
    /// The hooks for phones on the USB bus of this computer: the packets
    /// that end mass storage mode go out through the diagnostic channel of
    /// [`UsbBus`] (the serial port of the Qualcomm driver on Windows, the
    /// USB interface elsewhere).
    pub fn new(host: &'h mut dyn Host, store: &'h mut dyn ProfileStore) -> Self {
        Self::with_bus(host, store, UsbBus::new())
    }

    /// The hooks with the diagnostic channel opened on `bus`, which should
    /// be the bus the switch runs on (a copy of a simulated bus, in tests).
    pub fn with_bus<D: Bus + 'h>(
        host: &'h mut dyn Host,
        store: &'h mut dyn ProfileStore,
        bus: D,
    ) -> Self {
        let mut diagnostic = MassStorageDiagnostic::new(bus);
        Self::with_diagnostic(
            host,
            store,
            Box::new(move |device: &BusDevice, packet: &[u8]| diagnostic.send(device, packet)),
        )
    }

    /// The hooks with another way to send on the diagnostic channel.
    pub fn with_diagnostic(
        host: &'h mut dyn Host,
        store: &'h mut dyn ProfileStore,
        diagnostic: Box<DiagnosticSend<'h>>,
    ) -> Self {
        let shared = Rc::new(RefCell::new(Shared {
            host,
            store,
            limits: Limits::default(),
            newer_method_failed_for: HashSet::new(),
            choose_package: None,
            retry_disk: None,
        }));
        let progress = {
            let shared = Rc::clone(&shared);
            Box::new(move |line: &str| {
                with_host(&shared, |host| {
                    host.event(Event::Status {
                        activity: Activity::SwitchingMode,
                        message: Some(line),
                        detail: None,
                    });
                });
            })
        };
        let progress_detail = {
            let shared = Rc::clone(&shared);
            Box::new(move |line: &str, detail: &str| {
                with_host(&shared, |host| {
                    host.event(Event::Status {
                        activity: Activity::SwitchingMode,
                        message: Some(line),
                        detail: Some(detail),
                    });
                });
            })
        };
        let flash_progress = {
            let shared = Rc::clone(&shared);
            Box::new(move |done: u64, total: u64| {
                with_host(&shared, |host| host.event(Event::Progress { done, total }));
            })
        };
        let test_mode_package = {
            let shared = Rc::clone(&shared);
            Box::new(move |phone_type: &str, firmware: &str| {
                let mut shared = shared.try_borrow_mut().ok()?;
                find_test_mode_package(&mut shared, phone_type, firmware)
            })
        };
        SwitchHooks {
            custom_flash: MassStorageFlash {
                shared: Rc::clone(&shared),
            },
            shared,
            progress,
            progress_detail,
            flash_progress,
            diagnostic,
            test_mode_package,
        }
    }

    /// Sets the time limits of the custom flash.
    pub fn with_limits(self, limits: Limits) -> Self {
        if let Ok(mut shared) = self.shared.try_borrow_mut() {
            shared.limits = limits;
        }
        self
    }

    /// Sets who is asked for the Test Mode package when the repository has
    /// none for the firmware of the phone (the file dialog of the
    /// original). A package chosen there is added to the repository.
    pub fn with_test_mode_package_choice(
        self,
        choose: impl FnMut(&str, &str) -> Option<PathBuf> + 'h,
    ) -> Self {
        if let Ok(mut shared) = self.shared.try_borrow_mut() {
            shared.choose_package = Some(Box::new(choose));
        }
        self
    }

    /// Sets who is asked whether to look for the disk of the phone again
    /// when it did not show up or could not be opened in mass storage mode
    /// (see [`RetryDisk`]). Without it the flow gives up at once, as the
    /// original does.
    pub fn with_disk_retry(self, ask: impl FnMut(&Error) -> bool + 'h) -> Self {
        if let Ok(mut shared) = self.shared.try_borrow_mut() {
            shared.retry_disk = Some(Box::new(ask));
        }
        self
    }

    /// Asks whether to look for the disk again; `None` when nobody is
    /// asked.
    pub(crate) fn retry_disk(&mut self, error: &Error) -> Option<bool> {
        let mut shared = self.shared.try_borrow_mut().ok()?;
        let ask = shared.retry_disk.as_mut()?;
        Some(ask(error))
    }

    /// Runs `check` on the store.
    pub(crate) fn with_store<R>(
        &mut self,
        check: impl FnOnce(&mut dyn ProfileStore) -> R,
    ) -> Result<R, Error> {
        let mut shared = self
            .shared
            .try_borrow_mut()
            .map_err(|_| Error::InvalidArgument("the custom flash is already running".into()))?;
        Ok(check(&mut *shared.store))
    }

    /// The options of a switch with all three steps and the progress
    /// reports wired to the host. The time limits are the defaults; change
    /// them on the result.
    pub fn options(&mut self) -> SwitchOptions<'_> {
        SwitchOptions {
            progress: Some(&mut *self.progress),
            progress_detail: Some(&mut *self.progress_detail),
            custom_flash: Some(&mut self.custom_flash),
            diagnostic: Some(&mut *self.diagnostic),
            test_mode_package: Some(&mut *self.test_mode_package),
            flash_progress: Some(&mut *self.flash_progress),
            ..SwitchOptions::default()
        }
    }

    /// The platforms whose flash application did not answer the newer
    /// method of the custom flash; they get the older one from now on.
    pub fn newer_method_failed_for(&self) -> HashSet<String> {
        self.shared
            .try_borrow()
            .map(|shared| shared.newer_method_failed_for.clone())
            .unwrap_or_default()
    }

    /// The time limits.
    pub(crate) fn limits(&self) -> Limits {
        self.shared
            .try_borrow()
            .map(|shared| shared.limits)
            .unwrap_or_default()
    }

    /// Lets the host hear something.
    pub(crate) fn tell(&mut self, event: Event<'_>) {
        with_host(&self.shared, |host| host.event(event));
    }

    /// Runs `run` with a [`Flasher`] on the host and the store of the hooks,
    /// so that a flow writes with the same profiles and the same memory of
    /// failed methods as its mode switches. With `flashing` the host hears
    /// the status of the custom flash the way `LumiaRelockUEFI` filters it
    /// (see [`FlashingStatus`]).
    pub(crate) fn with_flasher<R>(
        &mut self,
        flashing: bool,
        run: impl FnOnce(&mut Flasher<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut shared = self
            .shared
            .try_borrow_mut()
            .map_err(|_| Error::InvalidArgument("the custom flash is already running".into()))?;
        let shared = &mut *shared;
        let mut filter = FlashingStatus {
            host: &mut *shared.host,
            last: None,
        };
        let host: &mut dyn Host = if flashing {
            &mut filter
        } else {
            &mut *filter.host
        };
        let mut flasher = Flasher::new(host, &mut *shared.store).with_limits(shared.limits);
        flasher.newer_method_failed_for = shared.newer_method_failed_for.clone();
        let result = run(&mut flasher);
        shared.newer_method_failed_for = flasher.newer_method_failed_for.clone();
        result
    }
}

/// The text the relock shows while it writes.
const FLASHING: &str = "Flashing...";
const FLASHING_DETAIL: &str = "The phone may reboot a couple of times. Just wait for it.";

/// The status filter of `LumiaRelockUEFI` around its custom flash: the
/// search for a profile and the requests for a manual restart are shown as
/// they are; any other status becomes "Flashing...", once after each of
/// those (and at the start).
struct FlashingStatus<'a> {
    host: &'a mut dyn Host,
    last: Option<Activity>,
}

impl Host for FlashingStatus<'_> {
    fn event(&mut self, event: Event<'_>) {
        if let Event::Status { activity, .. } = event {
            if shown(activity) {
                self.host.event(event);
            } else if self.last.is_none_or(shown) {
                self.host.event(Event::Status {
                    activity: Activity::Flashing,
                    message: Some(FLASHING),
                    detail: Some(FLASHING_DETAIL),
                });
            }
            self.last = Some(activity);
        } else {
            self.host.event(event);
        }
    }

    fn update_time(&mut self) -> String {
        self.host.update_time()
    }
}

/// Lets the host hear something, unless it is busy already (which it never
/// is between two steps of a switch).
fn with_host(shared: &Rc<RefCell<Shared<'_>>>, tell: impl FnOnce(&mut dyn Host)) {
    if let Ok(mut shared) = shared.try_borrow_mut() {
        tell(&mut *shared.host);
    }
}

/// `BootMMOSFromLocalPackage`: the package of the repository for the
/// firmware, else the one the user chooses, which is then remembered.
fn find_test_mode_package(
    shared: &mut Shared<'_>,
    phone_type: &str,
    firmware: &str,
) -> Option<PathBuf> {
    let firmware_key = Some(firmware).filter(|firmware| !firmware.is_empty());
    let path = match shared.store.test_mode_package(firmware_key) {
        Some(path) => path,
        None => {
            let choose = shared.choose_package.as_mut()?;
            let path = choose(phone_type, firmware)?;
            shared.store.remember_test_mode_package(&path, firmware_key);
            path
        }
    };
    let line = format!("Test Mode package: {}", path.display());
    shared.host.event(Event::Log(&line));
    Some(path)
}

/// The custom flash of the mass storage switch.
struct MassStorageFlash<'h> {
    shared: Rc<RefCell<Shared<'h>>>,
}

impl wpi_core::CustomFlash for MassStorageFlash<'_> {
    fn custom_flash<'b>(
        &mut self,
        session: &mut Session<DynBus<'b>>,
        phone: Phone<DynLink<'b>>,
        job: &CustomFlashJob<'_>,
    ) -> Result<(), wpi_core::Error> {
        let mut shared = self
            .shared
            .try_borrow_mut()
            .map_err(|_| wpi_core::Error::Supplied("the custom flash is already running".into()))?;
        let shared = &mut *shared;
        let mut host = MassStorageStatus {
            host: &mut *shared.host,
            progress_text: job.progress_text,
            warning: job.warning,
            last: None,
        };
        let parts = [FlashPart {
            start_sector: job.start_sector,
            data: job.data,
            progress_text: None,
        }];
        let arguments = CustomFlash {
            ffu: None,
            perform_full_flash_first: job.perform_full_flash_first,
            skip_write: job.skip_write,
            parts: Some(&parts),
            do_reset_first: job.do_reset_first,
            clear_flashing_status_at_end: job.clear_flashing_status_at_end,
            check_sector_alignment: true,
            show_progress: job.show_progress,
            experimental: false,
            programmer: None,
        };
        let mut flasher = Flasher::new(&mut host, &mut *shared.store).with_limits(shared.limits);
        flasher.newer_method_failed_for = shared.newer_method_failed_for.clone();
        let result = flasher.custom_flash(session, phone, &arguments);
        shared.newer_method_failed_for = flasher.newer_method_failed_for.clone();
        result.map(drop).map_err(into_core)
    }
}

/// An error of this crate as the mode switch reports it.
fn into_core(error: Error) -> wpi_core::Error {
    match error {
        Error::Core(error) => error,
        other => wpi_core::Error::Supplied(Box::new(other) as HookError),
    }
}

/// The status filter of the mass storage switch: of the custom flash the
/// user sees only the search for a profile and the requests for a manual
/// restart; when one of those ends, the message of the switch with its
/// warning comes back.
struct MassStorageStatus<'a> {
    host: &'a mut dyn Host,
    progress_text: &'a str,
    warning: &'a str,
    last: Option<Activity>,
}

fn shown(activity: Activity) -> bool {
    matches!(
        activity,
        Activity::Scanning | Activity::WaitingForManualReset
    )
}

impl Host for MassStorageStatus<'_> {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Status { activity, .. } => {
                if shown(activity) {
                    self.host.event(event);
                } else if self.last.is_some_and(shown) {
                    self.host.event(Event::Status {
                        activity: Activity::SwitchingMode,
                        message: Some(self.progress_text),
                        detail: Some(self.warning),
                    });
                }
                self.last = Some(activity);
            }
            // The writing itself is not shown.
            Event::Progress { .. } => {}
            Event::Attempt { .. } | Event::ManualReset(_) | Event::Log(_) => {
                self.host.event(event);
            }
        }
    }

    fn update_time(&mut self) -> String {
        self.host.update_time()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Heard(Vec<String>);

    impl Host for Heard {
        fn event(&mut self, event: Event<'_>) {
            self.0.push(format!("{event:?}"));
        }
    }

    #[test]
    fn the_custom_flash_shows_only_the_search_and_manual_restarts() {
        let mut heard = Heard::default();
        let mut filter = MassStorageStatus {
            host: &mut heard,
            progress_text: "Rebooting phone to Mass Storage mode...",
            warning: "warning",
            last: None,
        };
        let status = |activity| Event::Status {
            activity,
            message: Some("m"),
            detail: None,
        };
        filter.event(status(Activity::Initializing));
        filter.event(Event::Progress { done: 1, total: 2 });
        filter.event(status(Activity::Scanning));
        filter.event(Event::Attempt {
            number: 1,
            maximum: 3,
        });
        filter.event(status(Activity::Flashing));
        filter.event(status(Activity::Flashing));
        filter.event(status(Activity::WaitingForManualReset));
        filter.event(status(Activity::Initializing));
        filter.event(Event::Log("line"));
        assert_eq!(
            heard.0,
            [
                "Status { activity: Scanning, message: Some(\"m\"), detail: None }",
                "Attempt { number: 1, maximum: 3 }",
                "Status { activity: SwitchingMode, message: Some(\"Rebooting phone to Mass Storage mode...\"), detail: Some(\"warning\") }",
                "Status { activity: WaitingForManualReset, message: Some(\"m\"), detail: None }",
                "Status { activity: SwitchingMode, message: Some(\"Rebooting phone to Mass Storage mode...\"), detail: Some(\"warning\") }",
                "Log(\"line\")",
            ]
        );
    }
}
