//! The unlock and the relock of the boot loader, and the changes of the
//! phone in mass storage mode that go with them: the flows of
//! `LumiaUnlockBootloaderViewModel`, `LumiaV2UnlockBootViewModel` and
//! `LumiaUnlockRootViewModel`, and the commands of `CommandLine.cs` built on
//! them.
//!
//! Each flow takes the phone as the session found it, the [`SwitchHooks`]
//! with the host that hears what happens (the texts of the original) and
//! the store with the repository, and the files it needs. A flow that uses
//! the disk of the phone also takes a [`DiskOpener`] and says how the
//! volumes are reached ([`VolumeAccess`]). It ends with [`Done`]: the text
//! the original shows at the end, and the phone if it is connected.
//!
//! The original waits for the phone without a time limit in many places;
//! here every wait has one (see [`Limits`] and [`Wait`]).

mod mass;
mod plan;
mod preflight;
mod relock;
mod unlock;
mod v1;

pub use preflight::{
    Finding, Preflight, PreflightPlan, is_complete_ffu_of, preflight, recovery_warning,
};

pub use mass::{
    disable_root_access, enable_root_access, enable_root_access_command, fix_boot,
    switch_to_mass_storage,
};
pub use plan::{
    Generation, PhoneFacts, donor_ffu_needed, ffu_fits_phone, ffu_supported_for_unlock,
    find_donor_ffu, find_loaders_folder, find_profile_ffu, find_programmer, inspect,
};
pub use relock::{RelockUefi, relock_uefi, relock_uefi_and_boot};
pub use unlock::{UnlockUefi, unlock_uefi, unlock_uefi_and_boot};
pub use v1::{
    RelockFirmware, UnlockFirmware, relock_firmware_v1, restore_gpt_with_loader, unlock_firmware_v1,
};

use std::time::Duration;

use wpi_core::{Bus, DISK_TIMEOUT, Mode, OPERATING_SYSTEM_TIMEOUT, Phone, Session};
use wpi_imagepatch::VolumeAccess;
use wpi_storage::{Access, DiskOpener, MassStorage};

use crate::error::{Error, Result, Wait};
use crate::flash::{Flasher, Kept};
use crate::hooks::SwitchHooks;
use crate::host::{Activity, Event, Limits};
use crate::tracker::Tracker;

/// A phone in mass storage mode that leaves the bus and is back in mass
/// storage mode within this time has reconnected, not restarted: after a
/// restart the boot manager alone takes about four seconds to show up, and
/// mass storage mode comes after it (twelve seconds on a Lumia 640). Seen on
/// that phone: its disk dropped off the bus for a second, half a minute
/// after it came up.
const MASS_STORAGE_RECONNECT: Duration = Duration::from_secs(5);

/// The line below the result of a flow whose work was done, when the phone
/// could not be followed while it started Windows.
pub const NOT_WATCHED: &str = "The phone could not be watched while it started Windows. Look at the phone to see that Windows starts.";

/// How a flow ended well.
pub struct Done<L> {
    /// What the original shows at the end (`ExitSuccess`), such as
    /// "Bootloader unlocked successfully!".
    pub message: &'static str,
    /// The line below it, when the original has one.
    pub detail: Option<&'static str>,
    /// The phone, if it is connected at the end.
    pub phone: Kept<L>,
}

/// A flow on the phone: the hooks with the host and the store, and the
/// phone as the notifier of the original sees it.
pub(crate) struct Run<'r, 'h, 's, B: Bus> {
    hooks: &'r mut SwitchHooks<'h>,
    pub(crate) t: Tracker<'s, B>,
}

impl<'r, 'h, 's, B: Bus> Run<'r, 'h, 's, B> {
    pub(crate) fn new(
        hooks: &'r mut SwitchHooks<'h>,
        session: &'s mut Session<B>,
        phone: Phone<B::Link>,
    ) -> Self {
        Run {
            hooks,
            t: Tracker::new(session, Some(phone)),
        }
    }

    pub(crate) fn finish(
        self,
        message: &'static str,
        detail: Option<&'static str>,
    ) -> Done<B::Link> {
        Done {
            message,
            detail,
            phone: self.t.into_phone(),
        }
    }

    /// The end of an unlock or a relock: the phone is booted to Windows
    /// ([`Run::boot`]), and `done` is the result. `said` goes to the log
    /// first, where the original writes a line there.
    ///
    /// The work on the phone is done when this starts. A phone that does not
    /// come up in Windows is the failure of the original (`failed`, with
    /// `half` below it). A phone that cannot be followed there is not: the
    /// flow ends well and says so ([`NOT_WATCHED`]). Seen on Windows with a
    /// Lumia 640: it arrived in normal mode before its drivers were loaded,
    /// could not be opened, and its finished unlock was reported as failed.
    pub(crate) fn finish_booted(
        mut self,
        wait_first: bool,
        said: Option<&str>,
        done: &'static str,
        failed: &str,
        half: &str,
    ) -> Result<Done<B::Link>> {
        let detail = match self.boot(wait_first) {
            Ok(true) => None,
            Ok(false) => return Err(Error::failed(failed, Some(half))),
            Err(error) => {
                self.log(&format!(
                    "The work on the phone is done, but the phone could not be followed while it started Windows: {error}"
                ));
                Some(NOT_WATCHED)
            }
        };
        if let Some(said) = said {
            self.log(said);
        }
        Ok(self.finish(done, detail))
    }

    pub(crate) fn status(&mut self, activity: Activity, message: &str, detail: Option<&str>) {
        self.hooks.tell(Event::Status {
            activity,
            message: Some(message),
            detail,
        });
    }

    pub(crate) fn log(&mut self, line: &str) {
        self.hooks.tell(Event::Log(line));
    }

    pub(crate) fn limits(&self) -> Limits {
        self.hooks.limits()
    }

    pub(crate) fn mode(&self) -> Option<Mode> {
        self.t.mode()
    }

    /// Runs `run` with a flasher on the phone; see
    /// [`SwitchHooks::with_flasher`].
    pub(crate) fn flasher<R>(
        &mut self,
        flashing: bool,
        run: impl FnOnce(&mut Flasher<'_>, &mut Tracker<'s, B>) -> Result<R>,
    ) -> Result<R> {
        let t = &mut self.t;
        self.hooks.with_flasher(flashing, |flasher| run(flasher, t))
    }

    /// `SwitchModeViewModel.SwitchTo`, with the lines of the switch as
    /// status. A phone that is not connected is waited for first.
    pub(crate) fn switch_to(&mut self, target: Mode) -> Result<()> {
        if self.t.mode().is_none() {
            let limit = self.limits().app_switch;
            self.t.expect_arrival(limit, Wait::AppSwitch)?;
        }
        let mut options = self.hooks.options();
        self.t.switch_to(target, &mut options)
    }

    /// `if (CurrentInterface is not one of modes) await WaitForArrival();`
    /// with a time limit. When it runs out the phone is as it was, and the
    /// check that always follows in the original tells.
    pub(crate) fn wait_unless(&mut self, modes: &[Mode], limit: Duration) -> Result<()> {
        if !self.in_mode(modes) {
            self.t.wait_for_arrival(limit)?;
        }
        Ok(())
    }

    pub(crate) fn in_mode(&self, modes: &[Mode]) -> bool {
        self.t.mode().is_some_and(|mode| modes.contains(&mode))
    }

    /// Waits for flash mode unless the phone is there, then insists on it
    /// ("Unexpected Mode").
    pub(crate) fn expect_flash(&mut self) -> Result<()> {
        let limit = self.limits().app_switch;
        self.wait_unless(&[Mode::Flash], limit)?;
        if self.in_mode(&[Mode::Flash]) {
            Ok(())
        } else {
            Err(self.t.unexpected(Mode::Flash))
        }
    }

    /// Waits for the boot manager or flash mode after a flash unless the
    /// phone is in one of them, then insists on it ("Error: Phone is in
    /// wrong mode").
    pub(crate) fn expect_boot_manager_or_flash(&mut self) -> Result<()> {
        let limit = self.limits().app_switch;
        self.wait_unless(&[Mode::BootManager, Mode::Flash], limit)?;
        if self.in_mode(&[Mode::BootManager, Mode::Flash]) {
            Ok(())
        } else {
            Err(Error::WrongMode {
                found: self.t.mode(),
            })
        }
    }

    /// From the boot manager to the flash application the way the original
    /// does it after a restart: on the open connection for a boot manager of
    /// protocol 2 or later, else with a restart (`ResetPhoneToFlashMode`),
    /// after which the caller has to wait for flash mode.
    pub(crate) fn boot_manager_to_flash(&mut self) -> Result<()> {
        let manager = self.t.boot_manager()?;
        let modern = manager
            .read_phone_info()?
            .boot_manager_protocol_version_major
            >= 2;
        let change = if modern {
            manager.switch_to_flash_app()?
        } else {
            manager.reset_phone_to_flash_mode()?
        };
        self.t.follow(change)
    }

    /// The disk of the phone in mass storage mode, opened for writing when
    /// the volumes are reached through its partitions, and for reading only
    /// when they are mounted.
    ///
    /// When the disk does not show up or cannot be opened, the user is
    /// asked whether to look again ([`SwitchHooks::with_disk_retry`]); the
    /// phone waits in mass storage mode meanwhile. Each look waits up to
    /// [`DISK_TIMEOUT`] for the disk.
    pub(crate) fn open_disk<O: DiskOpener>(
        &mut self,
        opener: &O,
        volumes: &VolumeAccess,
    ) -> Result<MassStorage<O::Disk>> {
        let access = match volumes {
            VolumeAccess::Partitions => Access::ReadWrite,
            VolumeAccess::Mounted(_) => Access::Read,
        };
        loop {
            let error =
                match wpi_core::wait_for_phone_disk(self.t.session_mut(), opener, DISK_TIMEOUT) {
                    Ok(disk) => match disk.open(opener, access) {
                        Ok(storage) => return Ok(storage),
                        Err(error) => Error::from(error),
                    },
                    Err(error) => Error::from(error),
                };
            match self.hooks.retry_disk(&error) {
                Some(true) => {
                    self.log(&format!(
                        "The disk of the phone could not be opened: {error}"
                    ));
                    self.log("Looking for the disk of the phone again");
                }
                Some(false) => {
                    self.log(&format!(
                        "The disk of the phone could not be opened: {error}"
                    ));
                    return Err(error);
                }
                None => return Err(error),
            }
        }
    }

    /// Refuses to go on when this program may not open the disk of the
    /// phone or could take that of another phone for it, before anything is
    /// written that would need it.
    pub(crate) fn require_disk_access<O: DiskOpener>(&mut self, opener: &O) -> Result<()> {
        self.t.session_mut().refuse_other_phone_disk()?;
        match preflight::raw_access_problem(opener) {
            Some(problem) => Err(Error::Preflight(vec![problem])),
            None => Ok(()),
        }
    }

    /// Runs `check` on the store of the hooks.
    pub(crate) fn with_store<R>(
        &mut self,
        check: impl FnOnce(&mut dyn crate::store::ProfileStore) -> R,
    ) -> Result<R> {
        self.hooks.with_store(check)
    }

    /// `LeaveMassStorageMode`: restarts the phone through its diagnostic
    /// channel into flash mode (`DoesDeviceSupportReboot`) or with the patch
    /// of this tool, or, where that does not work, has the user restart it.
    pub(crate) fn leave_mass_storage(&mut self, sequence: &str) -> Result<()> {
        self.status(Activity::Initializing, "Rebooting phone...", None);
        // The patch stands in for the restart by hand, so the phone ends
        // where that leaves it: the callers go on from the boot manager, and
        // look themselves whether the phone came back in another mode.
        let by_patch = self.t.has_only_a_disk();
        let target = if by_patch {
            Mode::BootManager
        } else {
            Mode::Flash
        };
        match self.switch_to(target) {
            Ok(()) => Ok(()),
            Err(error) if cannot_restart_mass_storage(&error) => {
                self.log(&format!("The phone cannot be restarted from here: {error}"));
                self.manual_reset_in_mass_storage(sequence)
            }
            Err(Error::Core(wpi_core::Error::WrongMode { .. })) if by_patch => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Takes the disk of a phone in mass storage mode away from the system,
    /// for a restart by hand that the tool did not try itself. The user has to
    /// restart the phone in any case, so a failure only goes to the log.
    pub(crate) fn release_disk(&mut self) {
        let session = self.t.session_mut();
        // Looked up anew: the phone can have reconnected since it was found.
        let released = session.candidates().and_then(|phones| {
            for phone in &phones {
                session.bus_mut().release_disk(phone)?;
            }
            Ok(())
        });
        if let Err(error) = released {
            self.log(&error.to_string());
        }
    }

    /// The manual restart of a phone in mass storage mode, with the texts of
    /// the original. A phone that only reconnects in mass storage mode
    /// meanwhile is waited for further (see [`MASS_STORAGE_RECONNECT`]).
    pub(crate) fn manual_reset_in_mass_storage(&mut self, sequence: &str) -> Result<()> {
        for line in [
            "The phone is currently in Mass Storage Mode".to_owned(),
            format!("To continue the {sequence}-sequence, the phone needs to be rebooted"),
            "Keep the phone connected to the PC".to_owned(),
            "Reboot the phone manually by pressing and holding the power-button of the phone for about 10 seconds until it vibrates".to_owned(),
            format!("The {sequence}-sequence will resume automatically"),
            "Waiting for manual reset of the phone...".to_owned(),
        ] {
            self.log(&line);
        }
        let detail = format!(
            "The phone is currently in Mass Storage Mode. To continue the {sequence}-sequence, the phone needs to be rebooted. Keep the phone connected to the PC. The {sequence}-sequence will resume automatically."
        );
        let limit = self.limits().manual_reset;
        loop {
            self.status(
                Activity::WaitingForManualReset,
                "You need to manually reset your phone now!",
                Some(&detail),
            );
            if !self.t.wait_for_removal(limit)? {
                return Err(Error::Timeout {
                    what: Wait::ManualResetLeave,
                    waited: limit,
                });
            }
            let left = self.t.elapsed();
            self.status(Activity::Initializing, "Rebooting phone...", None);
            self.t.expect_arrival(limit, Wait::ManualResetReturn)?;
            let away = self.t.elapsed().saturating_sub(left);
            // A phone in mass storage mode can drop off the bus and be back
            // as the same disk a moment later, without a restart. The
            // original takes that for the restart and ends with "Phone is
            // in wrong mode"; here the wait for the restart goes on. A phone
            // that was away for as long as a restart takes and is in mass
            // storage mode again is left to the caller, as in the original.
            if self.t.mode() != Some(Mode::MassStorage) || away >= MASS_STORAGE_RECONNECT {
                return Ok(());
            }
            self.log(
                "The phone reconnected in Mass Storage Mode. That was not a restart: still waiting for the manual reset of the phone...",
            );
        }
    }

    /// `ContinueBoot` on a phone in the boot manager. A boot manager that is
    /// gone already is on its way to Windows; that is no failure.
    fn continue_boot(&mut self) -> Result<()> {
        if self.t.mode() != Some(Mode::BootManager) {
            return Ok(());
        }
        match self.t.boot_manager()?.continue_boot() {
            Ok(change) => self.t.follow(change),
            Err(error) => {
                self.log(&format!(
                    "The boot manager did not take the command to boot: {error}"
                ));
                Ok(())
            }
        }
    }

    /// The end of the unlock and the relock of the view models: "Booting
    /// phone...", then up to three times `ContinueBoot` on the boot manager
    /// and a wait for the phone. Returns whether Windows came up.
    ///
    /// With `wait_first` the phone is waited for first, as the wrappers of
    /// the newer generation do. Each wait has the limit of a start of
    /// Windows; when it runs out the check that follows fails.
    pub(crate) fn boot(&mut self, wait_first: bool) -> Result<bool> {
        self.status(Activity::Initializing, "Booting phone...", None);
        if wait_first {
            self.t.wait_for_arrival(OPERATING_SYSTEM_TIMEOUT)?;
        }
        for _ in 0..2 {
            self.continue_boot()?;
            self.wait_unless(&[Mode::Normal], OPERATING_SYSTEM_TIMEOUT)?;
        }
        self.continue_boot()?;
        Ok(self.t.mode() == Some(Mode::Normal))
    }
}

/// Whether a switch out of mass storage mode failed because the phone could
/// not be told to restart, so that the user has to do it. A phone that is
/// back in that mode only reconnected (see [`MASS_STORAGE_RECONNECT`]), and
/// one that is not back yet is waited for as after a restart by hand.
pub(crate) fn cannot_restart_mass_storage(error: &Error) -> bool {
    matches!(
        error,
        Error::Core(
            wpi_core::Error::Supplied(_)
                | wpi_core::Error::NotSupplied { .. }
                | wpi_core::Error::StillThere { .. }
                | wpi_core::Error::NoPhone { .. }
                | wpi_core::Error::WrongMode {
                    found: Mode::MassStorage,
                    ..
                }
        )
    )
}

/// `true` when a slice holds only zeros (`StructuralEqualityComparer`
/// against a new array).
pub(crate) fn all_zero(data: &[u8]) -> bool {
    data.iter().all(|byte| *byte == 0)
}

/// The name of a mode as the original writes `PhoneInterfaces`, for its
/// messages.
pub(crate) fn interface_name(mode: Option<Mode>) -> &'static str {
    match mode {
        None => "",
        Some(Mode::Normal) => "Lumia_Normal",
        Some(Mode::Label) => "Lumia_Label",
        Some(Mode::BootManager) => "Lumia_Bootloader",
        Some(Mode::Flash) => "Lumia_Flash",
        Some(Mode::PhoneInfo) => "Lumia_PhoneInfo",
        Some(Mode::MassStorage) => "Lumia_MassStorage",
        Some(Mode::QualcommDownload) => "Qualcomm_Download",
        Some(Mode::QualcommFlash) => "Qualcomm_Flash",
        Some(Mode::Ufp) => "Lumia_UFP",
        Some(Mode::SimpleIo) => "Lumia_SimpleIO",
    }
}

/// A time that is long enough for the phone to come back from a restart
/// that the original waits for without a limit.
pub(crate) const RESTART_LIMIT: Duration = wpi_core::BOOT_LOADER_TIMEOUT;

#[cfg(test)]
mod tests {
    use wpi_core::sim::{Presence, SimBus, SimPhone};
    use wpi_core::sim_lumia::{LumiaProfile, OnEject, SimLumia};

    use wpi_transport::Result as TransferResult;

    use super::*;
    use crate::store::MemoryStore;

    #[derive(Default)]
    struct Log(Vec<String>);

    impl crate::host::Host for Log {
        fn event(&mut self, event: Event<'_>) {
            if let Event::Log(line) = event {
                self.0.push(line.to_owned());
            }
        }
    }

    fn lumia(on_eject: OnEject, mode: Mode) -> SimLumia {
        let profile = LumiaProfile {
            on_eject: Some(on_eject),
            ..LumiaProfile::default()
        };
        SimLumia::new(profile, mode)
    }

    /// A phone that ignores the eject. From each of these seconds on it is in
    /// that mode, or off the bus (`None`).
    struct Timeline {
        steps: Vec<(u64, Option<Mode>)>,
        clock: Duration,
        phone: Option<SimLumia>,
    }

    impl Timeline {
        fn new(steps: &[(u64, Option<Mode>)]) -> Self {
            let mut phone = Timeline {
                steps: steps.to_vec(),
                clock: Duration::ZERO,
                phone: None,
            };
            phone.advance(Duration::ZERO);
            phone
        }
    }

    impl SimPhone for Timeline {
        fn presence(&self) -> Option<Presence> {
            self.phone.as_ref()?.presence()
        }

        fn write(&mut self, data: &[u8]) -> TransferResult<()> {
            self.phone.as_mut().unwrap().write(data)
        }

        fn read(&mut self, max: usize) -> TransferResult<Vec<u8>> {
            self.phone.as_mut().unwrap().read(max)
        }

        fn advance(&mut self, by: Duration) {
            self.clock += by;
            if let Some(phone) = &mut self.phone {
                phone.advance(by);
            }
            while let Some(&(from, mode)) = self.steps.first()
                && self.clock >= Duration::from_secs(from)
            {
                self.phone = mode.map(|mode| lumia(OnEject::Refuse, mode));
                self.steps.remove(0);
            }
        }
    }

    /// Leaves the mass storage mode that has only a disk, and returns how it
    /// ended, the mode of the phone then, and the log.
    fn leave(
        phone: impl SimPhone + 'static,
        sequence: &str,
    ) -> (Result<()>, Option<Mode>, Vec<String>) {
        leave_by(phone, |run| run.leave_mass_storage(sequence))
    }

    /// [`leave`] in the given way.
    fn leave_by(
        phone: impl SimPhone + 'static,
        way: impl FnOnce(&mut Run<'_, '_, '_, SimBus>) -> Result<()>,
    ) -> (Result<()>, Option<Mode>, Vec<String>) {
        let bus = SimBus::new();
        bus.plug("1", phone);
        let mut session = Session::new(bus.clone());
        let phone = session.connect(Duration::ZERO).unwrap().phone;
        let (mut host, mut store) = (Log::default(), MemoryStore::default());
        let (result, mode) = {
            let mut hooks = SwitchHooks::with_bus(&mut host, &mut store, bus);
            let mut run = Run::new(&mut hooks, &mut session, phone);
            assert!(run.t.has_only_a_disk());
            let result = way(&mut run);
            (result, run.mode())
        };
        (result, mode, host.0)
    }

    #[test]
    fn a_phone_with_the_eject_patch_restarts_without_the_user() {
        let phone = lumia(OnEject::Restart, Mode::MassStorage);
        let (result, mode, log) = leave(phone, "unlock");
        result.unwrap();
        assert_eq!(mode, Some(Mode::BootManager));
        assert!(!log.iter().any(|line| line.contains("manual")), "{log:?}");
    }

    #[test]
    fn the_user_restarts_a_phone_that_stays_after_the_eject() {
        for on_eject in [OnEject::Refuse, OnEject::Hang] {
            let phone = lumia(on_eject, Mode::MassStorage);
            let (result, mode, log) = leave(phone, "unlock");
            // Nobody holds the button of the simulated phone.
            assert!(
                matches!(
                    result,
                    Err(Error::Timeout {
                        what: Wait::ManualResetLeave,
                        ..
                    })
                ),
                "{result:?}"
            );
            assert_eq!(mode, Some(Mode::MassStorage));
            assert!(
                log.iter()
                    .any(|line| line == "Waiting for manual reset of the phone..."),
                "{log:?}"
            );
        }
    }

    #[test]
    fn a_disk_that_cannot_be_released_does_not_stop_a_restart_by_hand() {
        let (result, _, log) = leave_by(lumia(OnEject::Refuse, Mode::MassStorage), |run| {
            run.release_disk();
            let bus = run.t.session_mut().bus_mut();
            assert_eq!(bus.disks_released(), 1);
            bus.refuse_to_release_disks("a file is open");
            run.release_disk();
            Ok(())
        });
        result.unwrap();
        assert_eq!(log, ["a file is open"]);
    }

    #[test]
    fn the_disk_of_a_phone_that_reconnected_is_released_before_a_restart_by_hand() {
        let phone = || lumia(OnEject::Refuse, Mode::MassStorage);
        let (result, _, log) = leave_by(phone(), |run| {
            let bus = run.t.session_mut().bus_mut();
            bus.rename_on_reconnect();
            bus.plug("1", phone());
            run.release_disk();
            assert_eq!(run.t.session_mut().bus_mut().disks_released(), 1);
            Ok(())
        });
        result.unwrap();
        assert!(log.is_empty(), "{log:?}");
    }

    fn asked_the_user(log: &[String]) -> bool {
        log.iter()
            .any(|line| line == "Waiting for manual reset of the phone...")
    }

    #[test]
    fn a_phone_that_only_reconnects_after_the_eject_is_restarted_by_the_user() {
        for sequence in ["unlock", "relock"] {
            let phone = Timeline::new(&[
                (0, Some(Mode::MassStorage)),
                (2, None),
                (3, Some(Mode::MassStorage)),
                // The user holds the button.
                (60, None),
                (64, Some(Mode::BootManager)),
            ]);
            let (result, mode, log) = leave(phone, sequence);
            assert!(result.is_ok(), "{sequence}: {result:?}");
            assert_eq!(mode, Some(Mode::BootManager), "{sequence}");
            assert!(asked_the_user(&log), "{log:?}");
        }
    }

    #[test]
    fn a_phone_that_stays_away_after_the_eject_is_waited_for() {
        for sequence in ["unlock", "relock"] {
            let phone = Timeline::new(&[
                (0, Some(Mode::MassStorage)),
                (2, None),
                (300, Some(Mode::BootManager)),
            ]);
            let (result, mode, log) = leave(phone, sequence);
            assert!(result.is_ok(), "{sequence}: {result:?}");
            assert_eq!(mode, Some(Mode::BootManager), "{sequence}");
            assert!(asked_the_user(&log), "{log:?}");
        }
    }

    #[test]
    fn a_patched_phone_that_reconnected_restarts_without_the_user() {
        let patched = || lumia(OnEject::Restart, Mode::MassStorage);
        let (result, mode, log) = leave_by(patched(), |run| {
            let bus = run.t.session_mut().bus_mut();
            bus.rename_on_reconnect();
            bus.plug("1", patched());
            run.leave_mass_storage("relock")
        });
        result.unwrap();
        assert_eq!(mode, Some(Mode::BootManager));
        assert!(!asked_the_user(&log), "{log:?}");
    }

    #[test]
    fn the_newer_unlock_goes_on_after_a_phone_dropped_off_the_bus() {
        for back in [
            // Back a moment later, and then the user holds the button.
            &[
                (3, Some(Mode::MassStorage)),
                (60, None),
                (64, Some(Mode::BootManager)),
            ][..],
            &[(300, Some(Mode::BootManager))],
        ] {
            let steps = [&[(0, Some(Mode::MassStorage)), (2, None)], back].concat();
            let (result, mode, log) =
                leave_by(Timeline::new(&steps), unlock::mass_storage_to_flash);
            assert!(result.is_ok(), "{steps:?}: {result:?}");
            assert_eq!(mode, Some(Mode::Flash), "{steps:?}");
            assert!(asked_the_user(&log), "{log:?}");
        }
    }

    #[test]
    fn a_phone_that_comes_back_in_windows_after_the_eject_has_restarted() {
        for sequence in ["unlock", "relock"] {
            let phone = Timeline::new(&[
                (0, Some(Mode::MassStorage)),
                (2, None),
                (30, Some(Mode::Normal)),
            ]);
            let (result, mode, log) = leave(phone, sequence);
            assert!(result.is_ok(), "{sequence}: {result:?}");
            assert_eq!(mode, Some(Mode::Normal), "{sequence}");
            assert!(!asked_the_user(&log), "{log:?}");
        }
    }
}
