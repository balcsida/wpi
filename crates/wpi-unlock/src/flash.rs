//! The custom flash: `LumiaV2CustomFlash` with its two methods,
//! `LumiaV3CustomFlash` (newer) and `LumiaV2CustomFlashInternal` (older),
//! and `GetGptChunkFromFlashOrBootMgr`.
//!
//! What is sent and in which order comes from `wpi-customflash`; this module
//! talks to the phone, waits for it and recovers it, step by step as the
//! C# does. The documentation of `wpi_customflash::dispatch`, `v3` and `v2`
//! describes the steps; the comments here only add what that leaves open.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use lumia_flashapp::{
    DEFAULT_TRANSFER_TIMEOUT, FAST_PROBE_TIMEOUT, FlashAppPhoneInfo, FlashOptions,
};
use qcom_edl::{Firehose, Sahara};
use wpi_core::{Bus, Mode, Phone, Session, SwitchOptions};
use wpi_customflash::dispatch::{self, FlashMethod};
use wpi_customflash::payload::{self, FlashPart};
use wpi_customflash::v2::{
    self, AttemptOutcome, ExploitAttempt, NextStep, OlderInput, PhaseEnd, ProfileSearch, Step,
};
use wpi_customflash::v3;
use wpi_customflash::{Command, PhoneFlashInfo, ReferenceFfu, partition_range};
use wpi_ffu::Ffu;
use wpi_gpt::Gpt;

use crate::error::{Error, Result, Wait};
use crate::host::{Activity, Event, Host, Limits, ManualReset};
use crate::operations::GuidSource;
use crate::store::{AttemptReport, PhoneIdentity, ProfileStore};
use crate::tracker::Tracker;

/// How long the C# waits for the phone after it told it to restart.
const RESET_WAIT: Duration = Duration::from_secs(40);
/// How long the C# waits for a phone that is still the same after a failed
/// attempt.
const SAME_PHONE_WAIT: Duration = Duration::from_secs(20);
/// How long the C# gives the phone to drop the connection by itself after
/// it lost it during an attempt.
const PNP_GRACE: Duration = Duration::from_millis(500);
/// How long the C# waits for the flash application after the boot manager
/// was told to start it, and after that call lost the connection.
const BOOT_MANAGER_SWITCH_WAIT: Duration = Duration::from_secs(30);
const BOOT_MANAGER_SWITCH_FAILED_WAIT: Duration = Duration::from_secs(10);
/// How long the C# waits for the flash application after a manual restart
/// that ended in the boot manager.
const AFTER_MANUAL_BOOT_MANAGER_WAIT: Duration = Duration::from_secs(15);
/// The size of the chunk with the partition table that the dispatcher and
/// the newer method read.
const GPT_CHUNK_SIZE: u32 = 0x20000;

/// The phone as it is connected at the end of an operation; `None` when it
/// is not (it usually restarts at the end).
pub type Kept<L> = Option<Phone<L>>;

/// What to write and how: the arguments of `LumiaV2CustomFlash`.
#[derive(Debug, Clone)]
pub struct CustomFlash<'a> {
    /// The FFU image of the phone to borrow signed headers from (older
    /// method). `None`: the store picks one ([`ProfileStore::reference_ffu`]).
    pub ffu: Option<PathBuf>,
    /// Flash the whole reference image first (older method).
    pub perform_full_flash_first: bool,
    /// Tell the phone not to write (engineering phones only; used to search
    /// for a profile without writing).
    pub skip_write: bool,
    /// What to write. `None` writes only the chunk with the partition table
    /// back, which the older method always writes first.
    pub parts: Option<&'a [FlashPart<'a>]>,
    /// Restart the phone before the older method starts.
    pub do_reset_first: bool,
    /// Let the phone clear its flashing status at the end. When false, the
    /// older method makes the phone crash on its restart, so that its NV
    /// variables are not written.
    pub clear_flashing_status_at_end: bool,
    /// Refuse parts that are not whole chunks long.
    pub check_sector_alignment: bool,
    /// Send progress values to the phone.
    pub show_progress: bool,
    /// The experimental variant of the profile search.
    pub experimental: bool,
    /// The emergency programmer for a phone that comes back in emergency
    /// download mode. `None`: the store picks one.
    pub programmer: Option<PathBuf>,
}

impl Default for CustomFlash<'_> {
    /// The defaults of the C#.
    fn default() -> Self {
        CustomFlash {
            ffu: None,
            perform_full_flash_first: false,
            skip_write: false,
            parts: None,
            do_reset_first: true,
            clear_flashing_status_at_end: true,
            check_sector_alignment: true,
            show_progress: true,
            experimental: false,
            programmer: None,
        }
    }
}

/// Which recovery of the C# runs: they differ in what they catch and in the
/// last wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recovery {
    /// After the restart before the older method (`DoResetFirst`).
    Start,
    /// After a failed attempt.
    Attempt,
    /// After the crash at the end that keeps the flashing status.
    End,
}

/// Runs custom flashes and keeps what the C# keeps between them: the
/// platforms whose flash application did not answer the newer method.
pub struct Flasher<'h> {
    host: &'h mut dyn Host,
    store: &'h mut dyn ProfileStore,
    limits: Limits,
    pub(crate) newer_method_failed_for: HashSet<String>,
    pub(crate) guids: Option<GuidSource>,
    /// While set, the host hears of the status only what is about mode
    /// switches, as `LumiaV2FindFlashingProfile` filters it.
    pub(crate) only_mode_switches: bool,
}

impl<'h> Flasher<'h> {
    /// A flasher that tells `host` what happens and keeps flashing profiles
    /// in `store`.
    pub fn new(host: &'h mut dyn Host, store: &'h mut dyn ProfileStore) -> Self {
        Flasher {
            host,
            store,
            limits: Limits::default(),
            newer_method_failed_for: HashSet::new(),
            guids: None,
            only_mode_switches: false,
        }
    }

    /// The platforms whose flash application did not answer the newer
    /// method in this run; they get the older one from now on.
    pub fn newer_method_failed_for(&self) -> &HashSet<String> {
        &self.newer_method_failed_for
    }

    /// Sets the time limits of the waits that have none in the original.
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// The time limits.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// The host.
    pub fn host(&mut self) -> &mut dyn Host {
        &mut *self.host
    }

    /// Writes what the store has to say into the log: what the shared
    /// flashing profiles answered, or that a result was sent to them.
    fn log_store_notes(&mut self) {
        for note in self.store.notes() {
            self.log(&note);
        }
    }

    /// The store.
    pub fn store(&mut self) -> &mut dyn ProfileStore {
        &mut *self.store
    }

    pub(crate) fn event(&mut self, event: Event<'_>) {
        let hidden = self.only_mode_switches
            && match &event {
                Event::Status { activity, .. } => *activity != Activity::SwitchingMode,
                Event::Attempt { .. } | Event::Progress { .. } => true,
                Event::ManualReset(_) | Event::Log(_) => false,
            };
        if !hidden {
            self.host.event(event);
        }
    }

    pub(crate) fn log(&mut self, line: &str) {
        self.event(Event::Log(line));
    }

    pub(crate) fn status(
        &mut self,
        activity: Activity,
        message: Option<&str>,
        detail: Option<&str>,
    ) {
        self.event(Event::Status {
            activity,
            message,
            detail,
        });
    }

    /// `LumiaV2CustomFlash`: writes `job.parts` with the newer method, or
    /// with the older one where the newer one cannot be used or did not get
    /// an answer.
    ///
    /// `phone` must be in flash mode (or the boot manager), as found by
    /// `session`. Returns the phone as it is at the end, if it is connected;
    /// the phone usually restarts at the end, so the caller looks for it
    /// again with the session. On an error the connection is given up.
    pub fn custom_flash<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        job: &CustomFlash<'_>,
    ) -> Result<Option<Phone<B::Link>>> {
        let mut tracker = Tracker::new(session, Some(phone));
        self.dispatch(&mut tracker, job)?;
        Ok(tracker.into_phone())
    }

    /// `LumiaV3CustomFlash` alone: the newer method, without the fallback.
    /// Fails with [`Error::NotAnswered`] where the dispatcher would fall
    /// back to the older method.
    pub fn newer_method<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        parts: &[FlashPart<'_>],
        check_sector_alignment: bool,
    ) -> Result<Option<Phone<B::Link>>> {
        let mut tracker = Tracker::new(session, Some(phone));
        self.newer(&mut tracker, parts, check_sector_alignment)?;
        Ok(tracker.into_phone())
    }

    /// `LumiaV2CustomFlashInternal` alone: the older method.
    pub fn older_method<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        job: &CustomFlash<'_>,
    ) -> Result<Option<Phone<B::Link>>> {
        let mut tracker = Tracker::new(session, Some(phone));
        self.older(&mut tracker, job, job.do_reset_first)?;
        Ok(tracker.into_phone())
    }

    /// `GetGptChunkFromFlashOrBootMgr`: the first `size` bytes of the disk
    /// as a chunk that can be flashed back. A phone whose boot loader is
    /// secure gives it only in the boot manager: it is switched there and
    /// back.
    pub fn gpt_chunk_from_flash_or_boot_manager<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        size: u32,
    ) -> Result<(Vec<u8>, Kept<B::Link>)> {
        let mut tracker = Tracker::new(session, Some(phone));
        let chunk = self.gpt_chunk(&mut tracker, size)?;
        Ok((chunk, tracker.into_phone()))
    }

    // ------------------------------------------------------------------
    // The dispatcher
    // ------------------------------------------------------------------

    pub(crate) fn dispatch<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        job: &CustomFlash<'_>,
    ) -> Result<()> {
        let chunk = self.gpt_chunk(t, GPT_CHUNK_SIZE)?;
        let flash_info = t.flash()?.read_phone_info(true)?;
        let gpt = Gpt::parse(chunk)?;
        let info = flash_info_of(&flash_info);
        let starts: Option<Vec<u32>> = job
            .parts
            .map(|parts| parts.iter().map(|part| part.start_sector).collect());
        let failed_before = self.newer_method_failed_for.contains(&info.platform_id);
        let method = dispatch::choose_method(
            &info,
            starts.as_deref(),
            partition_range(&gpt, "UEFI_BS_NV"),
            job.clear_flashing_status_at_end,
            failed_before,
        )?;
        match method {
            FlashMethod::Older => self.older(t, job, job.do_reset_first),
            FlashMethod::OlderThenWaitForRestart => {
                self.older(t, job, job.do_reset_first)?;
                t.wait_for_restart(dispatch::RESTART_WAIT, dispatch::RESTART_POLL)
            }
            FlashMethod::Newer => {
                let parts = job.parts.unwrap_or_default();
                match self.newer(t, parts, job.check_sector_alignment) {
                    Err(Error::NotAnswered(_)) => {
                        self.log("Restarting the phone to use the older flash method.");
                        self.newer_method_failed_for
                            .insert(info.platform_id.clone());
                        self.restart_stalled_flash_app(t)?;
                        self.older(t, job, true)?;
                        t.wait_for_restart(dispatch::RESTART_WAIT, dispatch::RESTART_POLL)
                    }
                    other => other,
                }
            }
        }
    }

    /// `RestartStalledFlashApp`.
    fn restart_stalled_flash_app<B: Bus>(&mut self, t: &mut Tracker<'_, B>) -> Result<()> {
        let stalled = t.model();
        if let Some(Phone::Flash(app)) = t.phone_mut() {
            reset_stalled(app);
        }
        let arrived = t.wait_for_arrival(dispatch::STALLED_RESTART_WAIT)?;
        if !arrived && t.model() == stalled {
            self.log("The phone is not responding. Waiting for a manual reset of the phone...");
            self.status(
                Activity::WaitingForManualReset,
                Some("You need to manually reset your phone now!"),
                Some("The phone is not responding. To continue, the phone needs to be rebooted. Keep the phone connected to the PC. The sequence will resume automatically."),
            );
            self.wait_for_manual_removal(t)?;
            self.status(Activity::Initializing, Some("Rebooting phone..."), None);
            self.wait_for_manual_arrival(t)?;
        }
        self.switch_to(t, Mode::Flash)
    }

    /// `SwitchModeViewModel.SwitchTo`, on the phone of the tracker.
    pub(crate) fn switch_to<B: Bus>(&mut self, t: &mut Tracker<'_, B>, target: Mode) -> Result<()> {
        if t.mode().is_none() {
            t.expect_arrival(self.limits.app_switch, Wait::AppSwitch)?;
        }
        let host = &mut *self.host;
        let mut progress = |line: &str| {
            host.event(Event::Status {
                activity: Activity::SwitchingMode,
                message: Some(line),
                detail: None,
            });
        };
        let mut options = SwitchOptions {
            progress: Some(&mut progress),
            ..SwitchOptions::default()
        };
        t.switch_to(target, &mut options)
    }

    // ------------------------------------------------------------------
    // GetGptChunkFromFlashOrBootMgr
    // ------------------------------------------------------------------

    pub(crate) fn gpt_chunk<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        size: u32,
    ) -> Result<Vec<u8>> {
        match t.mode() {
            Some(Mode::BootManager) => Ok(t.boot_manager()?.gpt_chunk(size)?),
            Some(Mode::Flash) => {
                let flash = t.flash()?;
                // `CanReadGPT`, which is true when the boot loader is secure:
                // then only the boot manager gives the partition table.
                let secure = match flash.read_phone_info(false) {
                    Ok(info) => info.is_bootloader_secure,
                    // As `FlashApp::gpt_chunk` decides it: a silent phone is
                    // taken for one that is not secure.
                    Err(lumia_flashapp::Error::BadConnection(_)) => false,
                    Err(error) => return Err(error.into()),
                };
                if !secure {
                    return Ok(flash.gpt_chunk(size)?);
                }
                let change = flash.switch_to_boot_manager()?;
                t.follow(change)?;
                if t.mode() != Some(Mode::BootManager) {
                    t.expect_arrival(self.limits.app_switch, Wait::AppSwitch)?;
                }
                if t.mode() != Some(Mode::BootManager) {
                    return Err(t.unexpected(Mode::BootManager));
                }
                let manager = t.boot_manager()?;
                let chunk = manager.gpt_chunk(size)?;
                let modern = manager
                    .read_phone_info()?
                    .boot_manager_protocol_version_major
                    >= 2;
                let change = if modern {
                    manager.switch_to_flash_app()?
                } else {
                    manager.reset_phone_to_flash_mode()?
                };
                t.follow(change)?;
                if t.mode() != Some(Mode::Flash) {
                    t.expect_arrival(self.limits.app_switch, Wait::AppSwitch)?;
                }
                if t.mode() != Some(Mode::Flash) {
                    return Err(t.unexpected(Mode::Flash));
                }
                Ok(chunk)
            }
            _ => Err(t.unexpected(Mode::Flash)),
        }
    }

    // ------------------------------------------------------------------
    // The newer method
    // ------------------------------------------------------------------

    pub(crate) fn newer<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        parts: &[FlashPart<'_>],
        check_sector_alignment: bool,
    ) -> Result<()> {
        // Before the error handling of the C#: an argument error comes out as it is.
        payload::validate_parts(parts, v3::CHUNK_SIZE, check_sector_alignment)?;
        match self.newer_inner(t, parts, check_sector_alignment) {
            Ok(()) => Ok(()),
            Err(error @ Error::NotAnswered(_)) => Err(error),
            Err(error) => Err(Error::CustomFlashFailed {
                cause: Some(Box::new(error)),
            }),
        }
    }

    fn newer_inner<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        parts: &[FlashPart<'_>],
        check_sector_alignment: bool,
    ) -> Result<()> {
        self.status(Activity::Initializing, Some("Initializing flash..."), None);
        let info = flash_info_of(&t.flash()?.read_phone_info(true)?);
        v3::check_phone(&info)?;
        let chunk = self.gpt_chunk(t, GPT_CHUNK_SIZE)?;
        let gpt = Gpt::parse(chunk)?;
        let plat_last_sector = partition_range(&gpt, "PLAT").map(|(_, last)| last);
        let update_time = self.host.update_time();
        let plan = v3::plan(&v3::V3Input {
            parts,
            check_sector_alignment,
            info: &info,
            plat_last_sector,
            update_time: &update_time,
        })?;

        let not_answered = |error: Error| Error::NotAnswered(Box::new(error));
        self.send(t, &plan.header, parts, None)
            .map_err(not_answered)?;
        self.status(Activity::Flashing, None, None);
        let total = plan.sends.len() as u64;
        for (index, send) in plan.sends.iter().enumerate() {
            self.send(t, send, parts, None).map_err(not_answered)?;
            self.event(Event::Progress {
                done: index as u64 + 1,
                total,
            });
        }
        let _ = t.flash()?.reset_phone();
        if !t.wait_for_removal(self.limits.leave_after_flash)? {
            return Err(Error::Timeout {
                what: Wait::LeaveAfterFlash,
                waited: self.limits.leave_after_flash,
            });
        }
        Ok(())
    }

    /// Makes the call that a command of `wpi-customflash` stands for.
    fn send<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        command: &Command,
        parts: &[FlashPart<'_>],
        ffu_file: Option<&mut File>,
    ) -> Result<()> {
        let flash = t.flash()?;
        match command {
            Command::SendFfuHeaderV1 { header, options } => {
                flash.send_ffu_header_v1(header, FlashOptions(*options))?;
            }
            Command::SendFfuHeaderV2 {
                total_header_length,
                offset,
                data,
                options,
            } => {
                flash.send_ffu_header_v2(
                    *total_header_length,
                    *offset,
                    data,
                    FlashOptions(*options),
                )?;
            }
            Command::SendFullFlashPayload {
                file_offset,
                length,
                progress,
            } => {
                let file = ffu_file.ok_or_else(|| {
                    Error::InvalidArgument("a full flash needs the FFU file".to_owned())
                })?;
                let mut data = vec![0u8; *length as usize];
                file.seek(SeekFrom::Start(*file_offset))
                    .and_then(|_| file.read_exact(&mut data))
                    .map_err(|source| Error::Io {
                        path: PathBuf::from("<FFU file>"),
                        source,
                    })?;
                // The C# casts the progress to a byte.
                flash.send_ffu_payload_v2(&data, *progress as u8, FlashOptions::NONE)?;
            }
            Command::SendFfuPayloadV1 { data, progress, .. } => {
                let data = data.assemble(parts)?;
                flash.send_ffu_payload_v1(&data, *progress as u8, FlashOptions::NONE)?;
            }
            Command::SendFfuPayloadV2 { data, progress, .. } => {
                let data = data.assemble(parts)?;
                flash.send_ffu_payload_v2(&data, *progress as u8, FlashOptions::NONE)?;
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // The older method
    // ------------------------------------------------------------------

    pub(crate) fn older<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        job: &CustomFlash<'_>,
        do_reset_first: bool,
    ) -> Result<()> {
        let mut auto_emergency_reset = true;

        // The product type and code are only told by the phone info application.
        let flash_info = t.flash()?.read_phone_info(true)?;
        let modern = t
            .flash()?
            .read_phone_info(true)?
            .flash_app_protocol_version_major
            >= 2;
        let change = if modern {
            t.flash()?.switch_to_phone_info_app()?
        } else {
            t.flash()?.switch_to_phone_info_app_legacy()?
        };
        t.follow(change)?;
        if t.mode() != Some(Mode::PhoneInfo) {
            t.expect_arrival(self.limits.app_switch, Wait::AppSwitch)?;
        }
        let phone_info_app = t.phone_info()?;
        let phone_info = phone_info_app.read_phone_info(true)?;
        let change = if phone_info.phone_info_app_version_major >= 2 {
            phone_info_app.switch_to_flash_app()?
        } else {
            phone_info_app.continue_boot()?
        };
        t.follow(change)?;
        if t.mode() != Some(Mode::Flash) {
            t.expect_arrival(self.limits.app_switch, Wait::AppSwitch)?;
        }
        if t.mode() != Some(Mode::Flash) {
            return Err(t.unexpected(Mode::Flash));
        }

        let programmer = job.programmer.clone().or_else(|| {
            self.store.programmer(
                flash_info.root_key_hash.as_deref(),
                phone_info.phone_type.as_deref(),
            )
        });
        if programmer.is_none() {
            self.log("WARNING: No emergency programmer file found. Finding flash profile and rebooting phone may take a long time!");
        }
        let platform_id = flash_info.platform_id.clone().unwrap_or_default();
        let ffu_path = match &job.ffu {
            Some(path) => path.clone(),
            None => self
                .store
                .reference_ffu(&platform_id, flash_info.firmware.as_deref())
                .ok_or(Error::NoReferenceFfu)?,
        };
        let mut ffu = Ffu::open(&ffu_path)?;
        let reference = ReferenceFfu::from_ffu(&mut ffu)?;
        // The C# takes a firmware version that cannot be read for none.
        let ffu_firmware = ffu.firmware_version().ok().flatten();
        drop(ffu);
        v2::check_reference(&reference, job.perform_full_flash_first)?;
        if let Some(parts) = job.parts {
            payload::validate_parts(parts, reference.chunk_size, job.check_sector_alignment)?;
        }
        let info = flash_info_of(&flash_info);
        v2::check_phone(&info)?;

        let gpt_chunk = self.gpt_chunk(t, reference.chunk_size)?;

        if do_reset_first {
            self.status(
                Activity::Initializing,
                Some("Initializing flash..."),
                Some("Rebooting phone"),
            );
            // In flash mode the phone cannot restart straight into flash
            // mode: it is caught in the boot manager and switched.
            let _ = t.flash()?.reset_phone();
            self.recover(
                t,
                &mut auto_emergency_reset,
                programmer.as_deref(),
                Recovery::Start,
            )?;
            if !matches!(t.mode(), Some(Mode::Flash | Mode::BootManager)) {
                return Err(Error::WrongMode { found: t.mode() });
            }
            self.status(Activity::Initializing, Some("Initializing flash..."), None);
        }
        if t.mode() == Some(Mode::BootManager) {
            let change = t.boot_manager()?.reset_phone_to_flash_mode()?;
            t.follow(change)?;
        }
        if t.mode() != Some(Mode::Flash) {
            t.expect_arrival(self.limits.app_switch, Wait::AppSwitch)?;
        }
        if t.mode() != Some(Mode::Flash) {
            return Err(t.unexpected(Mode::Flash));
        }

        let parts = job.parts.unwrap_or_default();
        let payloads = match job.parts {
            Some(parts) => payload::payloads_for(parts, reference.chunk_size),
            None => Vec::new(),
        };
        let total_chunks: u64 = payloads
            .iter()
            .map(|payload| u64::from(payload.chunk_count))
            .sum();
        let identity = PhoneIdentity {
            phone_type: phone_info.phone_type.clone(),
            platform_id: flash_info.platform_id.clone(),
            product_code: phone_info.product_code.clone(),
            phone_firmware: flash_info.firmware.clone(),
        };
        let profile = self.store.profile(&identity, ffu_firmware.as_deref());
        self.log_store_notes();
        match profile {
            None => self.log("No flashing profile found"),
            Some(_) if job.show_progress => match self.store.profile_note() {
                Some(note) => self.log(&format!("Flashing profile loaded ({note})")),
                None => self.log("Flashing profile loaded"),
            },
            Some(_) => {}
        }

        let input = OlderInput {
            ffu: &reference,
            gpt_chunk: &gpt_chunk,
            payloads: &payloads,
            info: &info,
            perform_full_flash_first: job.perform_full_flash_first,
            skip_write: job.skip_write,
            clear_flashing_status_at_end: job.clear_flashing_status_at_end,
            show_progress: job.show_progress,
        };
        let mut ffu_file = if job.perform_full_flash_first {
            Some(File::open(&ffu_path).map_err(|source| Error::Io {
                path: ffu_path.clone(),
                source,
            })?)
        } else {
            None
        };
        let mut search = ProfileSearch::new(
            &reference,
            job.experimental,
            job.perform_full_flash_first,
            profile,
        );
        let mut finished: Option<ExploitAttempt<'_>> = None;
        let mut scanning = false;

        'search: loop {
            let settings = search.begin_attempt();
            let from_store = search.profile().is_some() && settings.attempt == 1;
            let attempt_model = t.model();
            if let Some(uefi) = t.uefi() {
                uefi.set_transfer_timeouts(
                    Some(Duration::from_millis(u64::from(settings.input_timeout_ms))),
                    Some(Duration::from_millis(u64::from(settings.output_timeout_ms))),
                )?;
            }
            if settings.scanning {
                let line = format!(
                    "Custom flash attempt: {} of {}",
                    settings.attempt, settings.maximum_attempts
                );
                self.log(&line);
                if !scanning {
                    self.status(
                        Activity::Scanning,
                        Some("Scanning for flashing-profile"),
                        Some("Your phone may appear to be in a reboot-loop. This is expected behavior. Don't interfere this process."),
                    );
                }
                scanning = true;
                self.event(Event::Attempt {
                    number: settings.shown_attempt,
                    maximum: settings.maximum_attempts,
                });
            }

            // Buffers on the phone first, so that the allocations of the
            // attempt land where the memory model expects them.
            let mut init_failed = false;
            let mut wait_for_reset = false;
            let mut needs_reset = false;
            let init = (|| -> Result<()> {
                if settings.allocate_async_buffers {
                    t.pause(settings.delay_before_start_async);
                    t.flash()?.start_async_flash()?;
                    t.pause(settings.delay_before_end_async);
                    t.flash()?.end_async_flash()?;
                }
                if settings.allocate_backup_buffers {
                    for name in v2::BACKUP_PARTITIONS {
                        t.flash()?.backup_partition_to_ram(name)?;
                    }
                }
                Ok(())
            })();
            if let Err(error) = init {
                init_failed = true;
                if error.is_bad_connection() {
                    self.log("Connection to phone is lost during flash initialization");
                    wait_for_reset = true;
                } else {
                    self.log("Flash attempt initialization failed");
                    needs_reset = true;
                }
            }

            // Outside the error handling of the attempt in the C#.
            let mut attempt = ExploitAttempt::new(input, &settings)?;
            let mut success = false;
            let mut abort = false;
            let mut flash_in_progress = false;
            if !init_failed {
                loop {
                    let (failure, headers_full) = match attempt.phase() {
                        Ok(phase) => {
                            let (failure, sent_header) = self.run_phase(
                                t,
                                &phase.steps,
                                parts,
                                ffu_file.as_mut(),
                                &mut flash_in_progress,
                                job.show_progress,
                                payloads.len() as u64,
                            );
                            let headers_full = phase.end == PhaseEnd::MorePhases && sent_header;
                            match (failure, phase.end) {
                                (Some(failure), _) => (Some(failure), headers_full),
                                (None, PhaseEnd::Finished) => {
                                    let settings_used = used_settings(&settings);
                                    self.store.save_profile(
                                        &identity,
                                        ffu_firmware.as_deref(),
                                        settings_used,
                                    );
                                    self.log("Saved flashing profile");
                                    if job.show_progress {
                                        self.log("Custom flash succeeded!");
                                    }
                                    self.store.report(&AttemptReport {
                                        phone: &identity,
                                        ffu_firmware: ffu_firmware.as_deref(),
                                        settings: settings_used,
                                        succeeded: true,
                                        chunks_done: attempt.chunks_done(),
                                        total_chunks,
                                        from_store,
                                    });
                                    self.log_store_notes();
                                    success = true;
                                    (None, false)
                                }
                                (None, PhaseEnd::MorePhases) => {
                                    self.log("Reinitilizing a new flashing attempt because headers were full and we're not quite done yet!");
                                    (None, true)
                                }
                                (None, PhaseEnd::Fails(error)) => (Some(error.into()), true),
                            }
                        }
                        Err(error) => (Some(error.into()), false),
                    };
                    if let Some(failure) = failure {
                        if failure.is_bad_connection() {
                            self.log("Expect phone to reboot");
                            wait_for_reset = true;
                        } else {
                            if flash_in_progress {
                                self.log("Custom flash failed");
                                abort = true;
                            } else {
                                self.log("Custom flash attempt failed");
                            }
                            needs_reset = true;
                        }
                    }
                    if success || !(headers_full && flash_in_progress && !abort) {
                        break;
                    }
                }
            }

            if !success {
                if from_store || flash_in_progress {
                    self.store.report(&AttemptReport {
                        phone: &identity,
                        ffu_firmware: ffu_firmware.as_deref(),
                        settings: used_settings(&settings),
                        succeeded: false,
                        chunks_done: attempt.chunks_done(),
                        total_chunks,
                        from_store,
                    });
                    self.log_store_notes();
                }
                if from_store && !abort {
                    self.log("Flashing profile was loaded, but it is not working");
                    self.log("Attempting to find a working profile");
                }
                if needs_reset {
                    if let Some(Phone::Flash(app)) = t.phone_mut() {
                        reset_stalled(app);
                    }
                    wait_for_reset = true;
                }
                if wait_for_reset
                    && !self.recover_between_attempts(
                        t,
                        attempt_model,
                        needs_reset,
                        &mut auto_emergency_reset,
                        programmer.as_deref(),
                    )?
                {
                    // The phone came back in a mode the search cannot go on in.
                    break 'search;
                }
            }

            let outcome = if success {
                AttemptOutcome::Succeeded
            } else if abort {
                AttemptOutcome::Aborted
            } else if init_failed {
                AttemptOutcome::InitFailed
            } else {
                AttemptOutcome::Failed
            };
            match search.finish_attempt(outcome) {
                NextStep::Done => {
                    finished = Some(attempt);
                    break;
                }
                NextStep::GiveUp => break,
                NextStep::Retry => {}
            }
        }

        if let Some(uefi) = t.uefi() {
            uefi.set_transfer_timeout(DEFAULT_TRANSFER_TIMEOUT)?;
        }
        let success = finished.is_some();
        match finished {
            Some(mut attempt) if !job.clear_flashing_status_at_end => {
                // The phone crashes while it frees the headers on its restart,
                // so that it does not write its NV variables.
                let commands = attempt.hard_exit()?;
                let crash = (|| -> Result<()> {
                    for command in &commands {
                        self.send(t, command, parts, ffu_file.as_mut())?;
                    }
                    let _ = t.flash()?.reset_phone();
                    Ok(())
                })();
                match crash {
                    Err(error) if error.is_bad_connection() => {
                        self.log("Phone dropped connection while triggering hard exit");
                    }
                    other => other?,
                }
                self.log("Phone performs hard exit");
                self.recover(
                    t,
                    &mut auto_emergency_reset,
                    programmer.as_deref(),
                    Recovery::End,
                )?;
            }
            _ => {
                // A normal restart. The C# casts to the flash model here.
                let _ = t.flash()?.reset_phone();
            }
        }
        if success {
            self.status(Activity::Flashing, Some("Flash succeeded!"), None);
            Ok(())
        } else {
            Err(Error::CustomFlashFailed { cause: None })
        }
    }

    /// Runs the steps of one phase. Returns the failure, if one step
    /// failed, and whether the phase got past the headers (the C# only
    /// knows whether the headers are full from there on).
    #[allow(clippy::too_many_arguments)]
    fn run_phase<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        steps: &[Step],
        parts: &[FlashPart<'_>],
        mut ffu_file: Option<&mut File>,
        flash_in_progress: &mut bool,
        show_progress: bool,
        total_payloads: u64,
    ) -> (Option<Error>, bool) {
        // The header and the full flash come first; after the last of them
        // the C# has worked out whether the headers are full.
        let header_end = steps
            .iter()
            .rposition(|step| {
                matches!(
                    step,
                    Step::Send(
                        Command::SendFfuHeaderV1 { .. } | Command::SendFullFlashPayload { .. }
                    )
                )
            })
            .unwrap_or(0);
        for (index, step) in steps.iter().enumerate() {
            match step {
                Step::FlashStarted => {
                    *flash_in_progress = true;
                    if show_progress {
                        self.log("Flashing in progress!");
                    }
                    if let Some(uefi) = t.uefi()
                        && let Err(error) = uefi.set_transfer_timeout(DEFAULT_TRANSFER_TIMEOUT)
                    {
                        return (Some(error.into()), true);
                    }
                    self.status(Activity::Flashing, None, None);
                }
                Step::Send(command) => {
                    if let Err(error) = self.send(t, command, parts, ffu_file.as_deref_mut()) {
                        return (Some(error), index > header_end);
                    }
                    if let Command::SendFfuPayloadV1 { chunks_done, .. }
                    | Command::SendFfuPayloadV2 { chunks_done, .. } = command
                        && *flash_in_progress
                    {
                        self.event(Event::Progress {
                            done: u64::from(*chunks_done).min(total_payloads),
                            total: total_payloads,
                        });
                    }
                }
            }
        }
        (None, true)
    }

    /// What the C# does after an attempt failed and the phone has to
    /// restart: wait for it, recover it, and bring it back into flash mode.
    /// Returns false when the phone came back in a mode the search cannot
    /// go on in.
    fn recover_between_attempts<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        attempt_model: Option<u64>,
        needs_reset: bool,
        auto_emergency_reset: &mut bool,
        programmer: Option<&Path>,
    ) -> Result<bool> {
        if !needs_reset && t.model() == attempt_model {
            // The phone may be dropping the connection already.
            t.pause(PNP_GRACE);
            t.refresh()?;
            if t.model() == attempt_model
                && let Some(Phone::Flash(app)) = t.phone_mut()
            {
                self.log("Phone did not disconnect after timeout; resetting USB pipes and attempting reboot");
                reset_stalled(app);
            }
        }

        let mut timeout = false;
        if t.model() == attempt_model || t.mode().is_none() {
            let limit = if t.model() == attempt_model {
                SAME_PHONE_WAIT
            } else {
                RESET_WAIT
            };
            timeout = !t.wait_for_arrival(limit)?;
        }
        if (t.mode().is_none() || t.model() == attempt_model) && (!*auto_emergency_reset || timeout)
        {
            *auto_emergency_reset = false;
            self.event(Event::ManualReset(ManualReset::NotResponding {
                timed_out: timeout,
            }));
            self.wait_for_manual_removal(t)?;
            self.status(
                Activity::Scanning,
                Some("Scanning for flashing-profile"),
                None,
            );
            self.wait_for_manual_arrival(t)?;
        }
        if t.mode() == Some(Mode::QualcommDownload) {
            self.emergency(t, auto_emergency_reset, programmer, Recovery::Attempt)?;
        }

        if !matches!(t.mode(), Some(Mode::Flash | Mode::BootManager)) {
            return Ok(false);
        }
        if t.mode() == Some(Mode::BootManager) {
            // An engineering phone that is not stuck in flash mode boots to
            // the boot manager.
            let mut switch_failed = false;
            match t.boot_manager()?.switch_to_flash_app() {
                Ok(change) => t.follow(change)?,
                Err(lumia_flashapp::Error::BadConnection(_)) => switch_failed = true,
                Err(error) => return Err(error.into()),
            }
            if t.mode() != Some(Mode::Flash) {
                let limit = if switch_failed {
                    BOOT_MANAGER_SWITCH_FAILED_WAIT
                } else {
                    BOOT_MANAGER_SWITCH_WAIT
                };
                let switch_timeout = !t.wait_for_arrival(limit)?;
                if switch_timeout || t.mode() == Some(Mode::BootManager) {
                    if let Some(Phone::BootManager(manager)) = t.phone_mut() {
                        reset_stalled(manager);
                    }
                    self.event(Event::ManualReset(ManualReset::BootManagerNotResponding));
                    self.wait_for_manual_removal(t)?;
                    self.status(
                        Activity::Scanning,
                        Some("Scanning for flashing-profile"),
                        None,
                    );
                    self.wait_for_manual_arrival(t)?;
                    if t.mode() == Some(Mode::BootManager) {
                        let change = t.boot_manager()?.switch_to_flash_app()?;
                        t.follow(change)?;
                        // A timeout here ends the custom flash in the C# as well.
                        if t.mode() != Some(Mode::Flash)
                            && !t.wait_for_arrival(AFTER_MANUAL_BOOT_MANAGER_WAIT)?
                        {
                            return Err(Error::Timeout {
                                what: Wait::FlashAfterBootManager,
                                waited: AFTER_MANUAL_BOOT_MANAGER_WAIT,
                            });
                        }
                    }
                }
            }
        }
        if t.mode() != Some(Mode::Flash) {
            return Err(t.unexpected(Mode::Flash));
        }
        t.flash()?.disable_reboot_timeout()?;
        Ok(true)
    }

    /// The recovery after the restart before the older method and after the
    /// crash at its end: wait up to 40 s, ask for a manual restart when the
    /// phone is gone, and restart a phone in emergency download mode with
    /// the programmer.
    fn recover<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        auto_emergency_reset: &mut bool,
        programmer: Option<&Path>,
        recovery: Recovery,
    ) -> Result<()> {
        let timeout = !t.wait_for_arrival(RESET_WAIT)?;
        if t.mode().is_none() && (!*auto_emergency_reset || timeout) {
            *auto_emergency_reset = false;
            if timeout {
                self.log("The phone is not responding");
            }
            self.event(Event::ManualReset(ManualReset::NotResponding {
                timed_out: timeout,
            }));
            self.wait_for_manual_removal(t)?;
            if recovery == Recovery::End {
                self.status(Activity::Initializing, Some("Rebooting phone..."), None);
            } else {
                self.status(Activity::Initializing, Some("Initializing flash..."), None);
                self.wait_for_manual_arrival(t)?;
            }
        }
        if t.mode() == Some(Mode::QualcommDownload) {
            self.emergency(t, auto_emergency_reset, programmer, recovery)?;
        }
        Ok(())
    }

    /// A phone in emergency download mode: start the programmer, which
    /// restarts the phone; without one, wait for the phone to restart by
    /// itself, and ask for a manual restart when it does not.
    fn emergency<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        auto_emergency_reset: &mut bool,
        programmer: Option<&Path>,
        recovery: Recovery,
    ) -> Result<()> {
        let mut failed = false;
        if let Some(path) = programmer {
            match self.start_programmer(t, path) {
                Ok(()) => {}
                // Only the recovery before the method takes any failure.
                Err(error) if recovery == Recovery::Start || error.is_bad_connection() => {
                    self.log(&format!(
                        "The emergency programmer could not be started: {error}"
                    ));
                    failed = true;
                }
                Err(error) => return Err(error),
            }
        }
        if programmer.is_none() || failed {
            // Closes the port, so that it is not in use when the phone comes back.
            t.close();
            let mut timeout = false;
            if *auto_emergency_reset {
                match t.wait_for_arrival(RESET_WAIT) {
                    Ok(arrived) => timeout = !arrived,
                    Err(error) => {
                        self.log(&format!("An unexpected error happened: {error}"));
                        failed = true;
                    }
                }
            }
            if !*auto_emergency_reset || timeout {
                *auto_emergency_reset = false;
                self.event(Event::ManualReset(if failed {
                    ManualReset::EmergencyProgrammerFailed
                } else {
                    ManualReset::EmergencyWithoutProgrammer
                }));
                self.wait_for_manual_removal(t)?;
                // At the end the C# does not wait for the phone to come back.
                if recovery != Recovery::End {
                    self.wait_for_manual_arrival(t)?;
                }
            }
        }
        Ok(())
    }

    fn start_programmer<B: Bus>(&mut self, t: &mut Tracker<'_, B>, path: &Path) -> Result<()> {
        let image = std::fs::read(path).map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let Some(Phone::QualcommDownload(serial)) = t.phone_mut() else {
            return Err(t.unexpected(Mode::QualcommDownload));
        };
        Sahara::new(serial).load_programmer(&image)?;
        Firehose::new(serial).reset()?;
        t.expect_arrival(self.limits.after_programmer, Wait::AfterProgrammer)
    }

    pub(crate) fn wait_for_manual_removal<B: Bus>(&mut self, t: &mut Tracker<'_, B>) -> Result<()> {
        if t.wait_for_removal(self.limits.manual_reset)? {
            Ok(())
        } else {
            Err(Error::Timeout {
                what: Wait::ManualResetLeave,
                waited: self.limits.manual_reset,
            })
        }
    }

    pub(crate) fn wait_for_manual_arrival<B: Bus>(&mut self, t: &mut Tracker<'_, B>) -> Result<()> {
        t.expect_arrival(self.limits.manual_reset, Wait::ManualResetReturn)
    }
}

/// `SetTransferTimeout(FastProbeTimeoutMs)`, `ResetDevice`, `ResetPhone` on
/// a phone that stopped answering. The C# goes on whatever happens here.
fn reset_stalled<L: wpi_transport::Transport>(uefi: &mut lumia_flashapp::NokiaUefi<L>) {
    let _ = uefi.set_transfer_timeout(FAST_PROBE_TIMEOUT);
    let _ = uefi.reset_device();
    let _ = uefi.send(b"NOKR");
}

/// The four settings of an attempt, as they are saved.
fn used_settings(settings: &v2::AttemptSettings) -> v2::FlashProfile {
    v2::FlashProfile {
        fill_size: settings.gap_fill,
        header_size: settings.exploit_header_allocation_size,
        assume_image_header_falls_in_gap: settings.assume_image_header_falls_in_gap,
        allocate_async_buffers_on_phone: settings.allocate_async_buffers,
    }
}

/// What `wpi-customflash` needs of the information of the flash application.
pub fn flash_info_of(info: &FlashAppPhoneInfo) -> PhoneFlashInfo {
    PhoneFlashInfo {
        platform_id: info.platform_id.clone().unwrap_or_default(),
        write_buffer_size: info.write_buffer_size,
        emmc_size_in_sectors: info.emmc_size_in_sectors,
        flash_app_protocol_version_major: info.flash_app_protocol_version_major,
        flash_app_protocol_version_minor: info.flash_app_protocol_version_minor,
        secure_ffu_supported_protocol_mask: info.secure_ffu_supported_protocol_mask,
        uefi_secure_boot_enabled: info.uefi_secure_boot_enabled,
        is_bootloader_secure: info.is_bootloader_secure,
    }
}
