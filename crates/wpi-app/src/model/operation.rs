//! The operations that run on the background thread, and the place where
//! further ones plug in.
//!
//! An operation is anything that takes a while and talks to the phone or to
//! files: a mode switch, a flash, a dump. It implements [`Operation`], gets
//! a [`Context`] with the phone and with ways to report steps, progress and
//! log lines, and returns an [`Outcome`]. The [`Engine`](super::Engine)
//! runs it and tells the interface when it starts and how it ends; the
//! busy screen, the result screen and the log need nothing more.
//!
//! To add an operation:
//!
//! 1. implement [`Operation`] for a type that holds what the operation
//!    needs;
//! 2. add a variant to [`Request`] and map it in [`built_in`], so that a
//!    screen can start it (or hand the boxed operation to
//!    [`Worker::run`](super::Worker::run) directly);
//! 3. give its screen a form that sends the request.
//!
//! The flows of `wpi-unlock` and `wpi-backup` get the mode switch with all
//! its steps through [`Context::with_hooks`], the disks of the computer and
//! the repository through [`Context::environment`].

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lumia_flashapp::LogAudience;
use wpi_core::{
    Bus, LEAVE_NORMAL_TIMEOUT, LEAVE_TIMEOUT, Lumia, Mode, Phone, Session, SwitchOptions,
};
use wpi_ffu::partition_image::CompressedPartitionWriter;
use wpi_ffu::{Ffu, FileSource, SECTOR_SIZE};
use wpi_gpt::Gpt;
use wpi_unlock::{Flasher, SwitchHooks};

use super::download::LumiadbRequest;
use super::env::{Environment, SinkHost};
use super::event::{Event, Outcome, Severity};
use super::ffu::{self, Fit};
use super::info::InfoPage;
use super::modes::{PowerAction, Target, mode_name};
use super::platform::{self, PartitionPlan, RepoChange};
use super::unlock::{self, ImagePlan, RelockPlan, UnlockPlan};

/// Where the background thread sends what happens.
pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

/// What a screen can ask the background thread for. Plain data, so that a
/// screen needs to know nothing about buses and phones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Work with the phone in this socket and no other. Needed when several
    /// are plugged in.
    Use(String),
    /// Read the info of the connected phone again.
    RefreshInfo,
    /// Send the phone to another mode, restart it or switch it off.
    Switch(Target),
    /// The same, with the Test Mode package that phones which load label
    /// mode over USB need, for when the repository has none.
    SwitchUsing {
        /// Where to.
        target: Target,
        /// The Test Mode package (Secure WIM) the user chose.
        test_mode_package: PathBuf,
    },
    /// Stop the operation that runs, where it can be stopped.
    Cancel,
    /// Look at an FFU file and tell what it holds.
    InspectFfu(PathBuf),
    /// Flash an original FFU image.
    FlashFfu {
        /// The image.
        path: PathBuf,
        /// Go on although the image is made for another platform or the
        /// phone looks unlocked. The user was told and chose so.
        anyway: bool,
    },
    /// Write the partitions of an FFU image to a folder.
    DumpFfu {
        /// The image.
        ffu: PathBuf,
        /// The folder. It is made when it does not exist.
        folder: PathBuf,
        /// Whether the partition images are compressed.
        compress: bool,
        /// The partitions to write. Empty means every partition that the
        /// image holds.
        partitions: Vec<String>,
    },
    /// Read the partition table of the phone and save it as XML.
    BackupPartitionTable {
        /// The file to write.
        xml: PathBuf,
    },
    /// Save the log files that a running phone hands out.
    SaveLogs {
        /// The folder to write them to.
        folder: PathBuf,
    },
    /// Save the log of this program, and the log files of the phone when it
    /// hands out some.
    ExportLogs {
        /// The folder to write them to.
        folder: PathBuf,
        /// The log of this program.
        log: String,
    },
    /// Switch the phone to flash mode and find out what the unlock and the
    /// restore of the boot loader need, with the files the repository has.
    ReadUnlockFacts,
    /// Look at an FFU image that was chosen for an unlock or a restore:
    /// whether it is for the phone and whether the unlock supports its OS.
    CheckUnlockFfu {
        /// The image.
        path: PathBuf,
        /// The platform of the phone, when it is known.
        platform_id: Option<String>,
        /// Whether the phone has Bootloader Spec B.
        spec_b: bool,
    },
    /// Look up the files of the repository for a phone that was read
    /// before, after the repository changed. The phone is not asked.
    FindUnlockFiles(Box<unlock::UnlockFacts>),
    /// Check whether this program may open the disk of the phone in mass
    /// storage mode. Nothing is written and no phone is asked.
    CheckRawAccess,
    /// Unlock the boot loader.
    UnlockBootloader(UnlockPlan),
    /// Restore the boot loader.
    RestoreBootloader(RelockPlan),
    /// Enable or disable Root Access on the phone in mass storage mode.
    RootAccess {
        /// Enable, or else disable.
        enable: bool,
        /// The folder where the system mounted MainOS of the phone, to
        /// change its files there; `None` reaches them through the disk.
        mounted: Option<PathBuf>,
    },
    /// Enable Root Access on images of EFIESP and MainOS.
    RootAccessOnImages(ImagePlan),
    /// Back up partitions of the phone in mass storage mode.
    Backup(wpi_backup::Job),
    /// Flash a custom ROM archive.
    FlashCustomRom(PathBuf),
    /// Flash images of EFIESP, MainOS and Data.
    FlashPartitions(PartitionPlan),
    /// Tell what the repository holds.
    ListRepository,
    /// Add to the repository or remove from it.
    ChangeRepository(RepoChange),
    /// Look a phone up on LumiaDB or download its firmware. This does not
    /// go to the phone thread: the [`Worker`](super::Worker) hands it to
    /// its [`Downloader`](super::Downloader).
    Lumiadb(LumiadbRequest),
}

/// What an [`Operation`] works with.
pub struct Context<'a, B: Bus> {
    lumia: &'a mut Lumia<B>,
    sink: &'a Sink,
    page: Option<&'a InfoPage>,
    environment: &'a Environment,
}

impl<'a, B: Bus> Context<'a, B> {
    /// A context on a phone, reporting to `sink`. `page` is the info that
    /// was last read from the connected phone.
    pub fn new(
        lumia: &'a mut Lumia<B>,
        sink: &'a Sink,
        page: Option<&'a InfoPage>,
        environment: &'a Environment,
    ) -> Self {
        Context {
            lumia,
            sink,
            page,
            environment,
        }
    }

    /// The phone and the operations of `wpi-core` on it.
    pub fn lumia(&mut self) -> &mut Lumia<B> {
        self.lumia
    }

    /// The info that was last read from the connected phone.
    pub fn page(&self) -> Option<&InfoPage> {
        self.page
    }

    /// The disks, the settings and the cancel flag.
    pub fn environment(&self) -> &Environment {
        self.environment
    }

    /// Where the events go.
    pub fn sink(&self) -> &Sink {
        self.sink
    }

    /// Says which step the operation is at. The busy screen shows the line
    /// and the log keeps it.
    pub fn step(&self, line: impl Into<String>) {
        (self.sink)(Event::Step(line.into()));
    }

    /// Writes a line to the log.
    pub fn log(&self, severity: Severity, line: impl Into<String>) {
        (self.sink)(Event::Log(severity, line.into()));
    }

    /// Says how far the current step is.
    pub fn progress(&self, done: u64, total: u64) {
        (self.sink)(Event::Progress { done, total });
    }

    /// Whether the user asked to stop.
    pub fn cancelled(&self) -> bool {
        self.environment.cancelled()
    }

    /// Runs `action` with the hooks of `wpi-unlock` on the settings: every
    /// step of a mode switch that the original takes (the custom flash on
    /// the way to mass storage mode, the diagnostic channel out of it, the
    /// Test Mode package from the repository or `test_mode_package`), with
    /// what the flows say going to the busy screen. Profiles that the flows
    /// find are kept in the settings.
    pub fn with_hooks<T>(
        &mut self,
        test_mode_package: Option<PathBuf>,
        action: impl FnOnce(&mut SwitchHooks<'_>, &mut Lumia<B>) -> T,
    ) -> T {
        let mut host = SinkHost::new(self.sink);
        let mut store = self.environment.store();
        let environment = self.environment;
        let sink = self.sink;
        let result = {
            let mut hooks =
                SwitchHooks::with_diagnostic(&mut host, &mut store, self.environment.diagnostic());
            if let Some(package) = test_mode_package {
                hooks = hooks.with_test_mode_package_choice(move |_, _| Some(package.clone()));
            }
            let retry = environment.disk_retry();
            if retry.tries > 0 {
                let mut left = retry.tries;
                hooks = hooks.with_disk_retry(move |error| {
                    if left == 0 {
                        return false;
                    }
                    left -= 1;
                    ask_disk_retry(sink, environment, retry.wait, error)
                });
            }
            action(&mut hooks, self.lumia)
        };
        self.keep(store);
        result
    }

    /// Runs `action` with a [`Flasher`] that reports to the busy screen and
    /// keeps the profiles it finds in the settings.
    pub fn with_flasher<T>(
        &mut self,
        action: impl FnOnce(&mut Flasher<'_>, &mut Lumia<B>) -> T,
    ) -> T {
        let mut host = SinkHost::new(self.sink);
        let mut store = self.environment.store();
        let result = {
            let mut flasher = Flasher::new(&mut host, &mut store);
            action(&mut flasher, self.lumia)
        };
        self.keep(store);
        result
    }

    fn keep(&self, store: wpi_unlock::ConfigStore) {
        if let Some(error) = self.environment.settings.keep(store) {
            self.log(
                Severity::Warning,
                format!("The settings file could not be written: {error}"),
            );
        }
    }

    /// Runs a flow of `wpi-unlock` on the phone: finds it, hands it over
    /// with the session and the hooks, and gives the connection up
    /// afterwards (the engine looks for the phone again).
    pub fn run_flow<T>(
        &mut self,
        test_mode_package: Option<PathBuf>,
        flow: impl FnOnce(
            &mut SwitchHooks<'_>,
            &mut Session<B>,
            Phone<B::Link>,
        ) -> Result<T, wpi_unlock::Error>,
    ) -> Result<T, wpi_unlock::Error> {
        self.with_hooks(test_mode_package, |hooks, lumia| {
            lumia.connect()?;
            let phone = lumia.take_phone().ok_or(wpi_core::Error::NoPhone {
                waited: std::time::Duration::ZERO,
            })?;
            flow(hooks, lumia.session_mut(), phone)
        })
    }

    /// Runs something that may have to switch the mode of the phone, with
    /// every step of the switch (see [`Context::with_hooks`]). The lines
    /// that the switch reports become steps.
    pub fn with_switching<T>(
        &mut self,
        action: impl FnOnce(&mut Lumia<B>, &mut SwitchOptions<'_>) -> T,
    ) -> T {
        self.with_hooks(None, |hooks, lumia| {
            let mut options = hooks.options();
            action(lumia, &mut options)
        })
    }

    /// Brings the phone into `target` mode, reporting the steps.
    pub fn switch_to(&mut self, target: Mode) -> Result<&mut Phone<B::Link>, wpi_core::Error> {
        self.with_switching(|lumia, options| lumia.switch_to(target, options).map(|_| ()))?;
        self.lumia.phone_mut().ok_or(wpi_core::Error::NoPhone {
            waited: std::time::Duration::ZERO,
        })
    }
}

/// Shows on the busy screen why the disk of the phone could not be opened,
/// gives the user `wait` to fix it, and looks again unless the user
/// cancels meanwhile. A dialog that waits for an answer would need the
/// screen thread; the cancel button of the busy screen is already there.
fn ask_disk_retry(
    sink: &Sink,
    environment: &Environment,
    wait: std::time::Duration,
    error: &wpi_unlock::Error,
) -> bool {
    sink(Event::ManualReset(format!(
        "The disk of the phone could not be opened: {error}. The phone waits in Mass Storage \
         mode: fix that now. The disk is looked for again in {} seconds; cancel to give up.",
        wait.as_secs()
    )));
    sink(Event::Cancellable);
    let step = std::time::Duration::from_millis(100);
    let mut waited = std::time::Duration::ZERO;
    while waited < wait {
        if environment.cancelled() {
            return false;
        }
        std::thread::sleep(step);
        waited += step;
    }
    !environment.cancelled()
}

/// Something that takes a while and runs on the background thread.
///
/// This is the seam for further operations: see the
/// [module documentation](self).
pub trait Operation<B: Bus>: Send {
    /// What the busy screen says while the operation runs, for example
    /// `Flashing original FFU...`.
    fn title(&self) -> String;

    /// Whether the operation looks at [`Context::cancelled`] and stops when
    /// the user asks for it. The busy screen then offers to.
    fn cancellable(&self) -> bool {
        false
    }

    /// Does the work. Errors do not leave this function: they become the
    /// [`Outcome`] that the result screen shows.
    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome;
}

/// The operation behind a request, for the requests that are operations.
/// The others are answered by the [`Engine`](super::Engine) itself.
pub fn built_in<B: Bus>(request: Request) -> Option<Box<dyn Operation<B>>> {
    Some(match request {
        Request::Switch(Target::Mode(mode)) => Box::new(SwitchMode {
            mode,
            test_mode_package: None,
        }),
        Request::SwitchUsing {
            target: Target::Mode(mode),
            test_mode_package,
        } => Box::new(SwitchMode {
            mode,
            test_mode_package: Some(test_mode_package),
        }),
        Request::Switch(Target::Power(action))
        | Request::SwitchUsing {
            target: Target::Power(action),
            ..
        } => Box::new(Power(action)),
        Request::FlashFfu { path, anyway } => Box::new(FlashFfu { path, anyway }),
        Request::DumpFfu {
            ffu,
            folder,
            compress,
            partitions,
        } => Box::new(DumpFfu {
            ffu,
            folder,
            compress,
            partitions,
        }),
        Request::BackupPartitionTable { xml } => Box::new(BackupPartitionTable { xml }),
        Request::SaveLogs { folder } => Box::new(SaveLogs { folder }),
        Request::ExportLogs { folder, log } => Box::new(ExportLogs { folder, log }),
        Request::ReadUnlockFacts => Box::new(unlock::ReadFacts),
        Request::UnlockBootloader(plan) => Box::new(unlock::Unlock(plan)),
        Request::RestoreBootloader(plan) => Box::new(unlock::Relock(plan)),
        Request::RootAccess { enable, mounted } => Box::new(unlock::RootAccess { enable, mounted }),
        Request::RootAccessOnImages(plan) => Box::new(unlock::RootOnImages(plan)),
        Request::Backup(job) => Box::new(platform::Backup(job)),
        Request::FlashCustomRom(path) => Box::new(platform::CustomRom(path)),
        Request::FlashPartitions(plan) => Box::new(platform::Partitions(plan)),
        Request::ChangeRepository(change) => Box::new(platform::ChangeRepository(change)),
        Request::Use(_)
        | Request::RefreshInfo
        | Request::Cancel
        | Request::InspectFfu(_)
        | Request::CheckUnlockFfu { .. }
        | Request::FindUnlockFiles(_)
        | Request::CheckRawAccess
        | Request::ListRepository
        | Request::Lumiadb(_) => return None,
    })
}

/// The title of the operation behind a request, for the moment between the
/// click and the start of the operation.
pub fn title_of(request: &Request) -> Option<String> {
    built_in::<wpi_core::sim::SimBus>(request.clone()).map(|operation| operation.title())
}

/// Sends the phone to another mode with [`Lumia::switch_to`].
struct SwitchMode {
    mode: Mode,
    test_mode_package: Option<PathBuf>,
}

impl<B: Bus> Operation<B> for SwitchMode {
    fn title(&self) -> String {
        format!("Switching to {} mode...", mode_name(self.mode))
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        let name = mode_name(self.mode);
        let target = self.mode;
        let switched = context.with_hooks(self.test_mode_package, |hooks, lumia| {
            let mut options = hooks.options();
            lumia.switch_to(target, &mut options).map(|_| ())
        });
        match switched {
            Ok(()) => Outcome::success(format!("The phone is in {name} mode.")).quietly(),
            Err(error) => Outcome::failure(format!("Failed to switch to {name} mode"))
                .with_detail(error.to_string()),
        }
    }
}

/// Restarts the phone or switches it off, with the one command that the
/// mode of the phone has for it.
struct Power(PowerAction);

impl<B: Bus> Operation<B> for Power {
    fn title(&self) -> String {
        match self.0 {
            PowerAction::Restart => "Rebooting phone to Normal mode...".to_owned(),
            PowerAction::Off => "Switching the phone off...".to_owned(),
        }
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        let failed = match self.0 {
            PowerAction::Restart => "Failed to restart the phone",
            PowerAction::Off => "Failed to switch the phone off",
        };
        let mode = match context.lumia().connect() {
            Ok(mode) => mode,
            Err(error) => return Outcome::failure(failed).with_detail(error.to_string()),
        };
        // The modes that `wpi-core` switches off itself, mass storage mode
        // with a restart to the boot manager.
        if self.0 == PowerAction::Off && wpi_core::can_switch_off(mode) {
            return match context.with_switching(|lumia, options| lumia.switch_off(options)) {
                Ok(()) => Outcome::success("The phone was switched off.").quietly(),
                Err(error) => Outcome::failure(failed).with_detail(error.to_string()),
            };
        }
        if let Err(error) = context.with_switching(|lumia, options| lumia.wait_for_windows(options))
        {
            return Outcome::failure(failed).with_detail(error.to_string());
        }
        let sent: Result<(), String> = match (context.lumia().phone_mut(), self.0) {
            (Some(Phone::Normal(suite) | Phone::Label(suite)), PowerAction::Restart) => {
                suite.reboot().map_err(|error| error.to_string())
            }
            (Some(Phone::Normal(suite) | Phone::Label(suite)), PowerAction::Off) => {
                suite.power_off().map_err(|error| error.to_string())
            }
            (Some(phone), _) => Err(format!(
                "this cannot be done from {} mode",
                mode_name(phone.mode())
            )),
            (None, _) => Err("no phone is connected".to_owned()),
        };
        if let Err(error) = sent {
            return Outcome::failure(failed).with_detail(error);
        }

        context.lumia().disconnect();
        if self.0 == PowerAction::Off {
            context.step("Please disconnect your device. Waiting...");
        }
        let leave_within = if mode == Mode::Normal {
            LEAVE_NORMAL_TIMEOUT
        } else {
            LEAVE_TIMEOUT
        };
        match context.lumia().session_mut().wait_until_gone(leave_within) {
            Ok(()) => match self.0 {
                PowerAction::Restart => Outcome::success("The phone is restarting.").quietly(),
                PowerAction::Off => Outcome::success("The phone was switched off.").quietly(),
            },
            Err(error) => Outcome::failure(failed).with_detail(error.to_string()),
        }
    }
}

/// The outcome of a flow of `wpi-unlock` that failed: the message of the
/// original where the flow has one, else `headline` with the error as it
/// is.
pub(crate) fn flow_failure(headline: &str, error: &wpi_unlock::Error) -> Outcome {
    match error {
        wpi_unlock::Error::Failed { message, detail } => {
            let outcome = Outcome::failure(message.clone());
            match detail {
                Some(detail) => outcome.with_detail(detail.clone()),
                None => outcome,
            }
        }
        other => Outcome::failure(headline).with_detail(other.to_string()),
    }
}

/// The outcome of a flow of `wpi-unlock` that went well.
pub(crate) fn flow_success<L>(done: &wpi_unlock::Done<L>) -> Outcome {
    let outcome = Outcome::success(done.message);
    match done.detail {
        Some(detail) => outcome.with_detail(detail),
        None => outcome,
    }
}

const FLASH_TITLE: &str = "Flashing original FFU...";
const FLASH_FAILED: &str = "Flash failed!";

/// Flashes an original FFU image with [`Lumia::flash_ffu`].
struct FlashFfu {
    path: PathBuf,
    anyway: bool,
}

impl<B: Bus> Operation<B> for FlashFfu {
    fn title(&self) -> String {
        FLASH_TITLE.to_owned()
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        let failure = |detail: String| Outcome::failure(FLASH_FAILED).with_detail(detail);
        context.step("Initializing flash...");

        // Everything that can be wrong with the file is found before the
        // phone is touched.
        let image = match Ffu::open(&self.path) {
            Ok(image) => image,
            Err(error) => return failure(error.to_string()),
        };
        if image.is_partial() {
            return failure(
                "The FFU image was only downloaded in part. Nothing was sent to the phone."
                    .to_owned(),
            );
        }
        let image_platform = image.platform_id().to_owned();
        context.log(
            Severity::Info,
            format!(
                "FFU image: {} (platform {image_platform})",
                self.path.display()
            ),
        );

        if let Err(error) = context.lumia().connect() {
            return failure(error.to_string());
        }
        let phone_platform;
        let mut looks_unlocked = false;
        match context.lumia().phone_mut() {
            // The phone takes the image in this mode, which tells nothing
            // about its boot loader. After a flash that was cut off it may
            // not answer until the next one starts.
            Some(Phone::SimpleIo(phone)) => {
                phone_platform = phone.id().ok().map(|id| id.friendly_name);
            }
            // Here it takes the image too.
            Some(Phone::Ufp(phone)) => match phone.phone_info() {
                Ok(info) => {
                    looks_unlocked = !info.uefi_secure_boot_enabled;
                    phone_platform = info.platform_id.clone();
                }
                Err(error) => return failure(error.to_string()),
            },
            _ => {
                let info = match context.with_switching(|lumia, options| lumia.phone_info(options))
                {
                    Ok(info) => info,
                    Err(error) => return failure(error.to_string()),
                };
                for line in info.log_lines(LogAudience::File) {
                    context.log(Severity::Info, line);
                }
                looks_unlocked =
                    info.flash_app_protocol_version_major >= 2 && !info.uefi_secure_boot_enabled;
                phone_platform = info.platform_id;
            }
        }

        match ffu::fit(&image_platform, phone_platform.as_deref()) {
            Fit::Fits => {}
            Fit::Unknown => context.log(
                Severity::Warning,
                "The phone does not tell its platform, so the image could not be compared with \
                 it. The phone checks the image itself.",
            ),
            Fit::Differs { phone, image } => {
                let text = format!(
                    "The FFU image is made for platform {image}, and the phone is {phone}."
                );
                if !self.anyway {
                    return failure(format!("{text} Nothing was sent to the phone."));
                }
                context.log(Severity::Warning, text);
            }
        }

        // The original first puts the original NV variables and partition
        // table back on a phone with boot loader spec B that looks unlocked
        // (`FlashFFUTask`). No library has that step on its own; the
        // Restore bootloader page does the whole restore.
        if looks_unlocked {
            if !self.anyway {
                return failure(UNLOCKED_REFUSAL.to_owned());
            }
            context.log(Severity::Warning, UNLOCKED_WARNING);
        }

        context.step(FLASH_TITLE);
        let sink = Arc::clone(context.sink);
        let mut chunks = move |done: u64, total: u64| sink(Event::Progress { done, total });
        let report = context
            .with_switching(|lumia, options| lumia.flash_ffu(image, Some(&mut chunks), options));
        match report {
            Ok(report) => {
                if report.signature_check_skipped {
                    context.log(
                        Severity::Info,
                        "The boot loader of the phone is not secure: the signature check was \
                         skipped.",
                    );
                }
                // The phone restarts. Wait until it has left, so that the
                // look at the bus that follows does not take the leaving
                // phone for a new one.
                if let Err(error) = context.lumia().session_mut().wait_until_gone(LEAVE_TIMEOUT) {
                    context.log(Severity::Warning, error.to_string());
                }
                let mut detail =
                    "The phone restarts. The first start after a flash takes a few minutes."
                        .to_owned();
                if let Some(hint) = report.hint() {
                    detail = format!("{detail} {hint}");
                }
                Outcome::success("Flash successful!").with_detail(detail)
            }
            Err(error) => failure(error.to_string()),
        }
    }
}

/// Said when a flash is refused because the phone looks unlocked.
pub const UNLOCKED_REFUSAL: &str = "The phone looks unlocked: UEFI Secure Boot is off. The \
    original program first restores the bootloader of such a phone before it flashes, which \
    this program does not do on its own. Restore the bootloader on the Restore bootloader page \
    first, or choose to flash anyway. Nothing was sent to the phone.";

/// Said when a flash goes on although the phone looks unlocked.
pub const UNLOCKED_WARNING: &str = "The phone looks unlocked: UEFI Secure Boot is off. The \
    original program first restores the bootloader of such a phone before it flashes; this \
    program leaves that to the Restore bootloader page, and it was left out.";

const DUMP_TITLE: &str = "Dumping partitions...";

/// Writes the partitions of an FFU image to a folder, as `wpi-cli dump-ffu`
/// does.
struct DumpFfu {
    ffu: PathBuf,
    folder: PathBuf,
    compress: bool,
    partitions: Vec<String>,
}

impl DumpFfu {
    fn dump<B: Bus>(&self, context: &Context<'_, B>) -> Result<usize, String> {
        let text = |error: &dyn std::fmt::Display| error.to_string();
        let mut image = Ffu::open(&self.ffu).map_err(|error| text(&error))?;
        fs::create_dir_all(&self.folder).map_err(|error| text(&error))?;
        let names: Vec<String> = image
            .gpt()
            .partitions
            .iter()
            .map(|partition| partition.name.clone())
            .collect();
        let mut written = 0;
        for name in names {
            if !self.partitions.is_empty() && !self.partitions.contains(&name) {
                continue;
            }
            if !image
                .is_partition_present(&name)
                .map_err(|error| text(&error))?
            {
                continue;
            }
            context.step(format!("Dumping partition {name}..."));
            dump_partition(&mut image, &name, &self.folder, self.compress, context)
                .map_err(|error| format!("{name}: {error}"))?;
            written += 1;
        }
        Ok(written)
    }
}

/// Writes one partition. The data goes to a temporary name first, so that a
/// failure never leaves something behind that looks like a whole partition.
fn dump_partition<B: Bus>(
    image: &mut Ffu<FileSource>,
    name: &str,
    folder: &Path,
    compress: bool,
    context: &Context<'_, B>,
) -> Result<(), Box<dyn std::error::Error>> {
    let target = folder.join(format!("{name}.bin"));
    let temporary = folder.join(format!("{name}.bin.part"));
    let size = image
        .gpt()
        .partition(name)
        .map_or(0, |partition| partition.size_in_sectors() * SECTOR_SIZE);

    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let file = BufWriter::new(File::create(&temporary)?);
        let mut last = u64::MAX;
        let mut progress = |done: u64, total: u64| {
            // One report for every percent is plenty for a progress bar.
            let percent = done * 100 / total.max(1);
            if percent != last {
                last = percent;
                context.progress(done, total);
            }
        };
        if compress {
            let mut writer = CompressedPartitionWriter::new(file, size)?;
            image.write_partition(name, &mut writer, Some(&mut progress))?;
            writer.finish()?.flush()?;
        } else {
            let mut writer = file;
            image.write_partition(name, &mut writer, Some(&mut progress))?;
            writer.flush()?;
        }
        Ok(())
    })();

    match result {
        Ok(()) => {
            fs::rename(&temporary, &target)?;
            Ok(())
        }
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            Err(error)
        }
    }
}

impl<B: Bus> Operation<B> for DumpFfu {
    fn title(&self) -> String {
        DUMP_TITLE.to_owned()
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        match self.dump(context) {
            Ok(written) => {
                Outcome::success("Successfully dumped ROM partitions!").with_detail(format!(
                    "{written} partition{} written to {}",
                    if written == 1 { "" } else { "s" },
                    self.folder.display()
                ))
            }
            Err(error) => Outcome::failure("Failed to dump ROM partitions!").with_detail(error),
        }
    }
}

const BACKUP_TITLE: &str = "Reading the partition table...";

/// Reads the partition table of the phone and saves it as XML.
struct BackupPartitionTable {
    xml: PathBuf,
}

impl BackupPartitionTable {
    fn read<B: Bus>(context: &mut Context<'_, B>) -> Result<Gpt, String> {
        context
            .lumia()
            .connect()
            .map_err(|error| error.to_string())?;
        // The flash application of an unlocked phone gives the table as
        // well, which saves a restart.
        if let Some(Phone::Flash(app)) = context.lumia().phone_mut()
            && let Ok(table) = app.read_gpt()
        {
            return Ok(table);
        }
        context
            .with_switching(|lumia, options| lumia.read_gpt(options))
            .map_err(|error| error.to_string())
    }

    fn save(&self, table: &Gpt) -> std::io::Result<()> {
        if let Some(parent) = self
            .xml
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(&self.xml, wpi_gpt::partitions_to_xml(&table.partitions))
    }
}

impl<B: Bus> Operation<B> for BackupPartitionTable {
    fn title(&self) -> String {
        BACKUP_TITLE.to_owned()
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        const FAILED: &str = "The partition table could not be saved";
        let table = match Self::read(context) {
            Ok(table) => table,
            Err(error) => return Outcome::failure(FAILED).with_detail(error),
        };
        match self.save(&table) {
            Ok(()) => Outcome::success("Partition table saved").with_detail(format!(
                "{} partitions written to {}",
                table.partitions.len(),
                self.xml.display()
            )),
            Err(error) => Outcome::failure(FAILED).with_detail(error.to_string()),
        }
    }
}

const LOGS_TITLE: &str = "Saving device logs...";

/// Saves the log files that a running phone hands out.
struct SaveLogs {
    folder: PathBuf,
}

impl<B: Bus> Operation<B> for SaveLogs {
    fn title(&self) -> String {
        LOGS_TITLE.to_owned()
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        const FAILED: &str = "Error: The device logs could not be saved.";
        let names = context
            .page()
            .map(|page| page.log_files.clone())
            .unwrap_or_default();
        if let Err(error) = fs::create_dir_all(&self.folder) {
            return Outcome::failure(FAILED).with_detail(error.to_string());
        }
        let mut saved = 0;
        for name in &names {
            context.step(format!("Reading {name}..."));
            let Some(Phone::Normal(suite) | Phone::Label(suite)) = context.lumia().phone_mut()
            else {
                return Outcome::failure(FAILED)
                    .with_detail("The phone is not in Normal mode.".to_owned());
            };
            let log = match suite.read_log_file(name) {
                Ok(log) => log,
                Err(error) => {
                    context.log(Severity::Warning, format!("{name}: {error}"));
                    continue;
                }
            };
            // The name comes from the phone: keep only its last part, so
            // that nothing is written outside the folder.
            let Some(file_name) = Path::new(name).file_name() else {
                continue;
            };
            if let Err(error) = fs::write(self.folder.join(file_name), &log.data) {
                return Outcome::failure(FAILED).with_detail(error.to_string());
            }
            if log.is_complete() {
                saved += 1;
            } else {
                context.log(
                    Severity::Warning,
                    format!("{name} could not be read completely."),
                );
            }
        }
        let folder = self.folder.display();
        if names.is_empty() || saved == 0 {
            Outcome::failure(FAILED)
        } else if saved == names.len() {
            Outcome::success(format!("Saved {saved} device log(s) to {folder}"))
        } else {
            Outcome::success(format!(
                "Saved {saved} of {} device logs to {folder}. The others could not be read \
                 completely.",
                names.len()
            ))
        }
    }
}

/// Saves the log of this program, and next to it the log files that a
/// running phone hands out.
struct ExportLogs {
    folder: PathBuf,
    log: String,
}

impl ExportLogs {
    /// Writes the log under the first name that is free: the log of an
    /// earlier run cannot be made again.
    fn write(&self) -> std::io::Result<PathBuf> {
        fs::create_dir_all(&self.folder)?;
        let mut number = 1;
        loop {
            let path = self.folder.join(format!("wpi-log-{number}.txt"));
            match File::create_new(&path) {
                Ok(mut file) => {
                    file.write_all(self.log.as_bytes())?;
                    return Ok(path);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
                Err(error) => return Err(error),
            }
        }
    }
}

impl<B: Bus> Operation<B> for ExportLogs {
    fn title(&self) -> String {
        "Exporting logs...".to_owned()
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        let saved = match self.write() {
            Ok(path) => Outcome::success(format!("The log was saved to {}", path.display())),
            Err(error) => {
                return Outcome::failure("The log could not be saved")
                    .with_detail(error.to_string());
            }
        };
        if context.page().is_none_or(|page| page.log_files.is_empty()) {
            return saved;
        }
        // The log of this program is saved, whatever the phone does now.
        let phone = Box::new(SaveLogs {
            folder: self.folder,
        })
        .run(context);
        saved.with_detail(match phone.detail {
            Some(detail) => format!("{} {detail}", phone.message),
            None => phone.message,
        })
    }
}
