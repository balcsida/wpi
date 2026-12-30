//! What the operations need besides the phone: the disks of the computer,
//! the settings file with the repository, the diagnostic channel of a phone
//! in mass storage mode, and the flag that cancels an operation. The
//! firmware downloads find here where their files come from.
//!
//! The program on the USB bus gets [`Environment::system`]. The demo and the
//! tests get [`Environment::simulated`] or [`Environment::default`]: their
//! disks are images in memory, their settings never touch the settings
//! file of the computer, and they have no network.

use std::any::Any;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use wpi_core::switch::DiagnosticSend;
use wpi_core::{Bus, MassStorageDiagnostic, UsbBus};
use wpi_repo::{Change, Config, Locations};
use wpi_storage::{Access, Candidate, DiskOpener, SectorDisk, SystemDisks};
use wpi_unlock::ConfigStore;

use super::download::Downloads;
use super::event::{Event, Severity};
use super::operation::Sink;

/// A disk of any kind, so that the operations need not know which opener
/// made it.
pub struct AnyDisk(Box<dyn InnerDisk>);

/// A disk whose own type can be found again.
trait InnerDisk: SectorDisk + Any {}

impl<D: SectorDisk + Any> InnerDisk for D {}

impl SectorDisk for AnyDisk {
    fn read_sectors(&mut self, first_sector: u64, buffer: &mut [u8]) -> wpi_storage::Result<()> {
        self.0.read_sectors(first_sector, buffer)
    }

    fn write_sectors(&mut self, first_sector: u64, data: &[u8]) -> wpi_storage::Result<()> {
        self.0.write_sectors(first_sector, data)
    }

    fn flush(&mut self) -> wpi_storage::Result<()> {
        self.0.flush()
    }

    fn sector_count(&self) -> Option<u64> {
        self.0.sector_count()
    }
}

/// An opener whose disks are [`AnyDisk`]s.
struct Erased<O>(O);

impl<O> DiskOpener for Erased<O>
where
    O: DiskOpener,
    O::Disk: 'static,
{
    type Disk = AnyDisk;

    fn candidates(&self) -> io::Result<Vec<Candidate>> {
        self.0.candidates()
    }

    fn open(&self, candidate: &Candidate, access: Access) -> io::Result<AnyDisk> {
        Ok(AnyDisk(Box::new(self.0.open(candidate, access)?)))
    }

    fn mounted_volumes(&self, candidate: &Candidate) -> io::Result<Vec<String>> {
        self.0.mounted_volumes(candidate)
    }

    fn unmount_command(&self, candidate: &Candidate) -> Option<String> {
        self.0.unmount_command(candidate)
    }

    fn unmount_volumes(&self, candidate: &Candidate) -> io::Result<()> {
        self.0.unmount_volumes(candidate)
    }

    fn lock_volumes(&self, disk: &mut AnyDisk) -> io::Result<()> {
        let disk: &mut dyn Any = &mut *disk.0;
        match disk.downcast_mut::<O::Disk>() {
            Some(disk) => self.0.lock_volumes(disk),
            None => Err(io::Error::other("the disk is from another opener")),
        }
    }

    fn check_raw_access(&self) -> wpi_storage::Result<()> {
        self.0.check_raw_access()
    }
}

/// A computer without disks to offer.
struct NoDisks;

impl DiskOpener for NoDisks {
    type Disk = AnyDisk;

    fn candidates(&self) -> io::Result<Vec<Candidate>> {
        Ok(Vec::new())
    }

    fn open(&self, _candidate: &Candidate, _access: Access) -> io::Result<AnyDisk> {
        Err(io::ErrorKind::NotFound.into())
    }
}

/// One disk image in memory, shown as a disk of the computer while a
/// condition holds: the disk of a simulated phone, for the demo and the
/// tests. Every open shares the same bytes, so what one operation writes,
/// the next one reads.
#[derive(Clone)]
pub struct MemoryDisks {
    image: Arc<Mutex<Vec<u8>>>,
    present: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl MemoryDisks {
    /// The disk `image`, listed while `present` returns true.
    pub fn new(image: Vec<u8>, present: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        MemoryDisks {
            image: Arc::new(Mutex::new(image)),
            present: Arc::new(present),
        }
    }

    /// A copy of the bytes of the disk as they are now.
    pub fn image(&self) -> Vec<u8> {
        lock(&self.image).clone()
    }
}

/// The name under which [`MemoryDisks`] lists its disk.
pub const MEMORY_DISK: &str = "Memory disk of the simulated phone";

impl DiskOpener for MemoryDisks {
    type Disk = wpi_storage::StreamDisk<SharedImage>;

    fn candidates(&self) -> io::Result<Vec<Candidate>> {
        if !(self.present)() {
            return Ok(Vec::new());
        }
        Ok(vec![Candidate {
            path: PathBuf::from(MEMORY_DISK),
            usb: Some(true),
            removable: Some(true),
            vendor: Some("Qualcomm".to_owned()),
            model: Some("MMC Storage".to_owned()),
        }])
    }

    fn open(&self, candidate: &Candidate, access: Access) -> io::Result<Self::Disk> {
        if candidate.path != Path::new(MEMORY_DISK) || !(self.present)() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let disk = wpi_storage::StreamDisk::new(SharedImage {
            image: Arc::clone(&self.image),
            present: Arc::clone(&self.present),
            position: 0,
        });
        Ok(match access {
            Access::Read => disk.read_only(),
            Access::ReadWrite => disk,
        })
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while the lock was held leaves bytes that are as good as any.
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The bytes of a [`MemoryDisks`] as a stream, with a position of its own.
pub struct SharedImage {
    image: Arc<Mutex<Vec<u8>>>,
    present: Arc<dyn Fn() -> bool + Send + Sync>,
    position: u64,
}

impl SharedImage {
    /// A disk that left with its phone fails as a real one does.
    fn still_there(&self) -> io::Result<()> {
        if (self.present)() {
            Ok(())
        } else {
            Err(io::ErrorKind::NotConnected.into())
        }
    }
}

impl io::Read for SharedImage {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.still_there()?;
        let image = lock(&self.image);
        let start = usize::try_from(self.position)
            .unwrap_or(usize::MAX)
            .min(image.len());
        let count = buffer.len().min(image.len() - start);
        buffer[..count].copy_from_slice(&image[start..start + count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl io::Write for SharedImage {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.still_there()?;
        let mut image = lock(&self.image);
        let start = usize::try_from(self.position)
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // A disk does not grow: what goes past its end is refused.
        let count = data.len().min(image.len().saturating_sub(start));
        if count == 0 && !data.is_empty() {
            return Err(io::ErrorKind::WriteZero.into());
        }
        image[start..start + count].copy_from_slice(&data[..count]);
        self.position += count as u64;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl io::Seek for SharedImage {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        let len = lock(&self.image).len() as i128;
        let target = match to {
            io::SeekFrom::Start(offset) => i128::from(offset),
            io::SeekFrom::End(offset) => len + i128::from(offset),
            io::SeekFrom::Current(offset) => i128::from(self.position) + i128::from(offset),
        };
        self.position =
            u64::try_from(target).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.position)
    }
}

/// The disks that the operations look at for the phone in mass storage
/// mode. Cloning shares the opener.
#[derive(Clone)]
pub struct Disks(Arc<dyn DiskOpener<Disk = AnyDisk> + Send + Sync>);

impl Disks {
    /// The disks of `opener`.
    pub fn new<O>(opener: O) -> Self
    where
        O: DiskOpener + Send + Sync + 'static,
        O::Disk: 'static,
    {
        Disks(Arc::new(Erased(opener)))
    }

    /// No disks at all: a phone in mass storage mode is never found.
    pub fn none() -> Self {
        Disks(Arc::new(NoDisks))
    }
}

impl DiskOpener for Disks {
    type Disk = AnyDisk;

    fn candidates(&self) -> io::Result<Vec<Candidate>> {
        self.0.candidates()
    }

    fn open(&self, candidate: &Candidate, access: Access) -> io::Result<AnyDisk> {
        self.0.open(candidate, access)
    }

    fn mounted_volumes(&self, candidate: &Candidate) -> io::Result<Vec<String>> {
        self.0.mounted_volumes(candidate)
    }

    fn unmount_command(&self, candidate: &Candidate) -> Option<String> {
        self.0.unmount_command(candidate)
    }

    fn unmount_volumes(&self, candidate: &Candidate) -> io::Result<()> {
        self.0.unmount_volumes(candidate)
    }

    fn lock_volumes(&self, disk: &mut AnyDisk) -> io::Result<()> {
        self.0.lock_volumes(disk)
    }

    fn check_raw_access(&self) -> wpi_storage::Result<()> {
        self.0.check_raw_access()
    }
}

/// The settings with the repository and the flashing profiles, and the file
/// they are kept in, if any.
#[derive(Debug)]
pub struct Settings {
    config: Mutex<Config>,
    file: Option<PathBuf>,
    wdrt: Option<Locations>,
}

impl Settings {
    /// Settings that live in memory only.
    pub fn in_memory(config: Config) -> Self {
        Settings {
            config: Mutex::new(config),
            file: None,
            wdrt: None,
        }
    }

    /// The settings of the file at `path`, which are written back to it on
    /// every change. A file that is not there gives empty settings.
    pub fn from_file(path: &Path) -> Result<Self, wpi_repo::Error> {
        Ok(Settings {
            config: Mutex::new(Config::load(path)?),
            file: Some(path.to_owned()),
            wdrt: None,
        })
    }

    /// The same settings, whose stores also find the FFU images of the
    /// Windows Device Recovery Tool (see [`ConfigStore::with_wdrt`]).
    pub fn with_wdrt(mut self, places: Locations) -> Self {
        self.wdrt = Some(places);
        self
    }

    /// The file the settings are kept in, if any.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    fn lock(&self) -> MutexGuard<'_, Config> {
        // A panic while the lock was held left the settings as they were
        // before the change that panicked, which is fine to go on with.
        self.config
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A copy of the settings as they are now.
    pub fn config(&self) -> Config {
        self.lock().clone()
    }

    /// The settings as a store for the flows of `wpi-unlock`. Give it back
    /// with [`Settings::keep`] afterwards.
    pub fn store(&self) -> ConfigStore {
        ConfigStore::new(self.config(), self.file.as_deref()).with_wdrt(self.wdrt.clone())
    }

    /// Takes over what a flow changed in a store from [`Settings::store`],
    /// and returns why the store could not write the file, if it could not.
    pub fn keep(&self, store: ConfigStore) -> Option<String> {
        let error = store.last_save_error().map(str::to_owned);
        *self.lock() = store.config;
        error
    }

    /// Changes the settings and writes the file when something changed.
    pub fn change(
        &self,
        change: impl FnOnce(&mut Config) -> Result<Change, wpi_repo::Error>,
    ) -> Result<Change, String> {
        let mut config = self.lock();
        let mut changed = config.clone();
        let result = change(&mut changed).map_err(|error| error.to_string())?;
        if result.changed()
            && let Some(file) = &self.file
        {
            changed.save(file).map_err(|error| error.to_string())?;
        }
        *config = changed;
        Ok(result)
    }

    /// Like [`Settings::change`], for changes that report otherwise.
    pub fn change_with<T>(
        &self,
        change: impl FnOnce(&mut Config) -> Result<T, wpi_repo::Error>,
        changed: impl FnOnce(&T) -> bool,
    ) -> Result<T, String> {
        let mut config = self.lock();
        let mut copy = config.clone();
        let result = change(&mut copy).map_err(|error| error.to_string())?;
        if changed(&result)
            && let Some(file) = &self.file
        {
            copy.save(file).map_err(|error| error.to_string())?;
        }
        *config = copy;
        Ok(result)
    }
}

/// Makes the sender of the packets that end mass storage mode.
type Diagnostic = Arc<dyn Fn() -> Box<DiagnosticSend<'static>> + Send + Sync>;

/// What the operations work with besides the phone. Cloning shares it.
#[derive(Clone)]
pub struct Environment {
    /// The disks to look for the phone in mass storage mode on.
    pub disks: Disks,
    /// The settings with the repository.
    pub settings: Arc<Settings>,
    /// Where the firmware downloads come from and where they go.
    pub downloads: Downloads,
    diagnostic: Diagnostic,
    cancel: Arc<AtomicBool>,
    disk_retry: DiskRetry,
    /// See [`Environment::settings_turn`].
    turn: Arc<Mutex<()>>,
}

/// How often and after how long the flows look for the disk of the phone
/// again when they cannot open it (see [`Environment::with_disk_retry`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiskRetry {
    /// How many more looks; none gives up at once, as the original does.
    pub tries: u32,
    /// How long the user has to fix the cause, or to cancel, before each.
    pub wait: std::time::Duration,
}

impl DiskRetry {
    /// What the program on the USB bus does: the user gets half a minute,
    /// ten times, to unmount the volumes or grant the right, and can cancel
    /// meanwhile.
    pub const SYSTEM: DiskRetry = DiskRetry {
        tries: 10,
        wait: std::time::Duration::from_secs(30),
    };
}

impl Default for Environment {
    /// No disks, empty settings in memory, no diagnostic channel and no
    /// network: what the tests of the screens need.
    fn default() -> Self {
        Environment {
            disks: Disks::none(),
            settings: Arc::new(Settings::in_memory(Config::default())),
            downloads: Downloads::offline(),
            diagnostic: Arc::new(|| {
                Box::new(|_: &wpi_core::BusDevice, _: &[u8]| {
                    Err("this program has no diagnostic channel here".into())
                })
            }),
            cancel: Arc::default(),
            disk_retry: DiskRetry::default(),
            turn: Arc::default(),
        }
    }
}

impl Environment {
    /// The computer this program runs on: its disks, the settings file of
    /// the app (see [`wpi_repo::Locations`]), the diagnostic channel on the
    /// USB bus, and LumiaDB over the internet. Nothing is opened or
    /// requested until an operation or a download needs it.
    pub fn system(settings: Settings) -> Self {
        Environment {
            disks: Disks::new(SystemDisks::new()),
            settings: Arc::new(settings),
            downloads: Downloads::system(),
            diagnostic: Arc::new(|| {
                let mut channel = MassStorageDiagnostic::new(UsbBus::new());
                Box::new(move |device: &wpi_core::BusDevice, packet: &[u8]| {
                    channel.send(device, packet)
                })
            }),
            cancel: Arc::default(),
            disk_retry: DiskRetry::SYSTEM,
            turn: Arc::default(),
        }
    }

    /// A simulated computer: the diagnostic channel goes over a copy of
    /// `bus`, the disks are those of `disks`, and there is no network
    /// unless [`Environment::with_downloads`] gives it one.
    pub fn simulated<B>(bus: &B, disks: Disks, settings: Settings) -> Self
    where
        B: Bus + Clone + Send + Sync + 'static,
    {
        let bus = bus.clone();
        Environment {
            disks,
            settings: Arc::new(settings),
            downloads: Downloads::offline(),
            diagnostic: Arc::new(move || {
                let mut channel = MassStorageDiagnostic::new(bus.clone());
                Box::new(move |device: &wpi_core::BusDevice, packet: &[u8]| {
                    channel.send(device, packet)
                })
            }),
            cancel: Arc::default(),
            disk_retry: DiskRetry::default(),
            turn: Arc::default(),
        }
    }

    /// The settings as a store for the flows of `wpi-unlock`, which also
    /// looks up shared flashing profiles, and reports how a flash went unless
    /// the user turned that off (see [`Sharing`](wpi_unlock::Sharing)).
    /// Give it back with [`Settings::keep`] afterwards.
    pub fn store(&self) -> ConfigStore {
        self.settings
            .store()
            .with_sharing(Arc::new(super::sharing::of(&self.downloads)))
    }

    /// The same computer, with another [`DiskRetry`].
    pub fn with_disk_retry(mut self, retry: DiskRetry) -> Self {
        self.disk_retry = retry;
        self
    }

    /// The same computer, with other firmware downloads: those of the demo
    /// or of a test.
    pub fn with_downloads(mut self, downloads: Downloads) -> Self {
        self.downloads = downloads;
        self
    }

    /// Waits for the turn to change the settings over a longer time, and
    /// keeps it until the guard is dropped.
    ///
    /// An operation on the phone works on a copy of the settings and writes
    /// the copy back when it ends (see [`Settings::store`]). What a
    /// download added to the repository in the meantime would be lost, so
    /// the engine holds the turn while an operation runs and a download
    /// takes it before it changes the repository.
    pub(crate) fn settings_turn(&self) -> MutexGuard<'_, ()> {
        // The lock guards no data, so a panic while it was held broke nothing.
        self.turn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// How the flows look for the disk of the phone again.
    pub fn disk_retry(&self) -> DiskRetry {
        self.disk_retry
    }

    /// A new sender on the diagnostic channel.
    pub fn diagnostic(&self) -> Box<DiagnosticSend<'static>> {
        (self.diagnostic)()
    }

    /// Asks the operation that runs to stop, if it can.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// Whether the operation that runs was asked to stop.
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Forgets an earlier request to stop, before an operation starts.
    pub(crate) fn reset_cancel(&self) {
        self.cancel.store(false, Ordering::SeqCst);
    }
}

/// What the page shows when the user has to restart the phone: what to do
/// first, then why. The texts of the original say that the phone needs to
/// be rebooted, and not how.
pub(crate) fn restart_request(reason: &str) -> String {
    format!(
        "Restart the phone now. {} {reason}",
        wpi_unlock::MANUAL_RESET_HOW
    )
}

/// The [`wpi_unlock::Host`] of the operations: what the flows say becomes
/// steps, details, progress and log lines of the busy screen.
pub(crate) struct SinkHost {
    sink: Sink,
}

impl SinkHost {
    pub(crate) fn new(sink: &Sink) -> Self {
        SinkHost {
            sink: Arc::clone(sink),
        }
    }
}

impl wpi_unlock::Host for SinkHost {
    fn event(&mut self, event: wpi_unlock::Event<'_>) {
        use wpi_unlock::Event as Heard;
        match event {
            Heard::Status {
                activity,
                message,
                detail,
            } => {
                if let Some(message) = message {
                    (self.sink)(Event::Step(message.to_owned()));
                }
                match detail {
                    // The flows that ask for the restart with a status: it
                    // stands out like the request of the custom flash.
                    Some(detail) if activity == wpi_unlock::Activity::WaitingForManualReset => {
                        (self.sink)(Event::ManualReset(restart_request(detail)));
                    }
                    Some(detail) => (self.sink)(Event::Detail(detail.to_owned())),
                    None => {}
                }
            }
            Heard::Attempt { number, maximum } => {
                (self.sink)(Event::Detail(format!("Attempt {number} of {maximum}")));
            }
            Heard::Progress { done, total } => (self.sink)(Event::Progress { done, total }),
            Heard::ManualReset(reason) => {
                (self.sink)(Event::ManualReset(restart_request(reason.text())));
            }
            Heard::Log(line) => (self.sink)(Event::Log(Severity::Info, line.to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use wpi_unlock::{Activity, Event as Heard, Host, ManualReset};

    use super::*;

    fn heard(events: &[Heard<'_>]) -> Vec<Event> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink: Sink = {
            let seen = Arc::clone(&seen);
            Arc::new(move |event| seen.lock().unwrap().push(event))
        };
        let mut host = SinkHost::new(&sink);
        for event in events {
            host.event(event.clone());
        }
        let seen = seen.lock().unwrap();
        seen.clone()
    }

    /// On Windows the volumes of the phone are locked by its opener. The
    /// wrappers around that must not lose the call.
    #[test]
    fn the_volumes_are_locked_by_the_opener_of_the_disk() {
        struct Locking(MemoryDisks, Arc<AtomicBool>);

        impl DiskOpener for Locking {
            type Disk = wpi_storage::StreamDisk<SharedImage>;

            fn candidates(&self) -> io::Result<Vec<Candidate>> {
                self.0.candidates()
            }

            fn open(&self, candidate: &Candidate, access: Access) -> io::Result<Self::Disk> {
                self.0.open(candidate, access)
            }

            fn lock_volumes(&self, _disk: &mut Self::Disk) -> io::Result<()> {
                self.1.store(true, Ordering::Relaxed);
                Ok(())
            }
        }

        let locked = Arc::new(AtomicBool::new(false));
        let memory = MemoryDisks::new(crate::demo::disk_image(), || true);
        let disks = Disks::new(Locking(memory, Arc::clone(&locked)));
        let phone = wpi_storage::find_phone_disks(&disks).unwrap();
        let phone = phone.single().unwrap();
        phone.open(&disks, Access::ReadWrite).unwrap();
        assert!(locked.load(Ordering::Relaxed));
    }

    /// The original says that the phone needs to be rebooted, and how only
    /// in the log of its console. On a real Lumia 640 the user did not know
    /// what to do: every request says it, as the first thing.
    #[test]
    fn a_restart_request_says_how_to_restart_the_phone() {
        let how = "Hold the power button of the phone for about 10 seconds";

        // The request of the custom flash.
        let reason = ManualReset::NotResponding { timed_out: true };
        let events = heard(&[Heard::ManualReset(reason)]);
        let [Event::ManualReset(text)] = events.as_slice() else {
            panic!("{events:?}");
        };
        assert!(text.starts_with("Restart the phone now. "), "{text}");
        assert!(text.contains(how), "{text}");
        assert!(text.ends_with(reason.text()), "{text}");

        // The request out of mass storage mode comes as a status: it stands
        // out like the other one, instead of being a small line.
        let detail = "The phone is currently in Mass Storage Mode.";
        let events = heard(&[Heard::Status {
            activity: Activity::WaitingForManualReset,
            message: Some("You need to manually reset your phone now!"),
            detail: Some(detail),
        }]);
        let [Event::Step(step), Event::ManualReset(text)] = events.as_slice() else {
            panic!("{events:?}");
        };
        assert_eq!(step, "You need to manually reset your phone now!");
        assert!(text.contains(how), "{text}");
        assert!(text.ends_with(detail), "{text}");

        // Any other status stays a step with its detail.
        let events = heard(&[Heard::Status {
            activity: Activity::Initializing,
            message: Some("Rebooting phone..."),
            detail: Some("Wait"),
        }]);
        assert_eq!(
            events,
            [
                Event::Step("Rebooting phone...".to_owned()),
                Event::Detail("Wait".to_owned())
            ]
        );
    }

    #[test]
    fn the_images_of_the_recovery_tool_are_found_after_those_of_the_repository() {
        use crate::demo::firmware::{FfuSpec, ffu_image};
        use wpi_unlock::ProfileStore;

        const PHONE: &str = "Nokia.MSM8226.P6036.1.2";
        let folder = tempfile::tempdir().unwrap();
        let places = |all: &str| {
            let all = folder.path().join(all).to_str().unwrap().to_owned();
            Locations::find_for(wpi_repo::Os::Windows, |_| Some(all.clone())).unwrap()
        };
        let products = places("all").wdrt_ffu_folder.unwrap();
        let write = |place: &Path, name: &str, platform_id: &str, os_version: [u16; 4]| {
            let image = ffu_image(&FfuSpec {
                platform_id,
                firmware: "3058.50000.1425.0005",
                os_version,
                seed: 1,
            });
            std::fs::create_dir_all(place).unwrap();
            let path = place.join(name);
            std::fs::write(&path, &image).unwrap();
            (path, image)
        };
        let phone = "Nokia.MSM8226.P6036";
        let old = [8, 10, 14234, 375];
        let rm976 = products.join("RM-976");
        write(&rm976, "RM976_1.ffu", phone, old);
        let (newest, image) = write(&rm976, "RM976_2.FFU", phone, old);
        let new = [10, 0, 10586, 107];
        let (donor, _) = write(&products.join("RM-1085"), "a.ffu", "Nokia.MSM8992", new);
        // A download that stopped half way, and a file of another kind.
        std::fs::write(rm976.join("RM976_3.ffu"), &image[..image.len() / 2]).unwrap();
        std::fs::write(rm976.join("RM976_4.xml"), &image).unwrap();

        let settings = Settings::in_memory(Config::default()).with_wdrt(places("all"));
        let mut store = settings.store();
        assert_eq!(store.profile_ffu(PHONE), Some(newest.clone()));
        assert_eq!(store.reference_ffu(PHONE, None), Some(newest.clone()));
        let supports = |version: &str| version == "10.0.10586.107";
        assert_eq!(store.donor_ffu(&supports), Some(donor));
        assert_eq!(store.ffus_for(PHONE).len(), 2);
        assert_eq!(store.profile_ffu("Nokia.MSM8974.P6180"), None);
        // Finding them does not change the repository.
        assert!(store.config.ffu_repository.is_empty());

        // An image of the repository goes first.
        let (own, _) = write(folder.path(), "own.ffu", phone, old);
        settings
            .change(|config| Ok(config.add_ffu(own.to_str().unwrap(), Some(phone), None, None)))
            .unwrap();
        let mut store = settings.store();
        assert_eq!(store.profile_ffu(PHONE), Some(own.clone()));
        assert_eq!(store.reference_ffu(PHONE, None), Some(own));
        assert_eq!(store.ffus_for(PHONE).len(), 3);

        // Without the tool there is nothing to find.
        let settings = Settings::in_memory(Config::default()).with_wdrt(places("missing"));
        assert_eq!(settings.store().profile_ffu(PHONE), None);
    }
}
