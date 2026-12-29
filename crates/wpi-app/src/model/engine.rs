//! Follows the phones on a bus and runs operations on the one that is
//! connected. Everything here runs on the background thread.

use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;

use wpi_core::{Bus, BusDevice, Lumia, Mode};

use super::env::Environment;
use super::event::{Event, Outcome, Severity};
use super::ffu;
use super::info::{self, InfoPage};
use super::operation::{self, Context, Operation, Request, Sink};
use super::{platform, unlock};

/// Follows the phones on a bus and runs operations on the connected one.
///
/// The engine never waits for a phone by itself: [`poll`](Self::poll) looks
/// at the bus once, and the operations wait as long as `wpi-core` lets them.
/// What happens goes to the [`Sink`] as [`Event`]s.
pub struct Engine<B: Bus> {
    lumia: Lumia<B>,
    sink: Sink,
    /// The phones on the bus when they were last listed.
    devices: Vec<BusDevice>,
    /// Whether the bus failed when it was last listed, so that a failure is
    /// reported once and not every time it is looked at.
    bus_failed: bool,
    /// The phone that was announced as connected, and its mode.
    announced: Option<(BusDevice, Mode)>,
    /// The info that was last read from the connected phone.
    page: Option<InfoPage>,
    /// The socket of the phone the user chose. Only that one is used then.
    chosen: Option<String>,
    /// A phone that could not be opened. It is tried again when the bus
    /// changes or when the user asks for it.
    failed: Option<BusDevice>,
    /// The disks, the settings and the cancel flag of the operations.
    environment: Environment,
}

impl<B: Bus> Engine<B> {
    /// An engine on a bus that reports to `sink`, without disks and with
    /// empty settings in memory. Nothing is looked at yet.
    pub fn new(bus: B, sink: Sink) -> Self {
        Self::with_environment(bus, sink, Environment::default())
    }

    /// An engine on a bus that reports to `sink` and gives its operations
    /// `environment`. Nothing is looked at yet.
    pub fn with_environment(bus: B, sink: Sink, environment: Environment) -> Self {
        Engine {
            environment,
            lumia: Lumia::new(bus),
            sink,
            devices: Vec::new(),
            bus_failed: false,
            announced: None,
            page: None,
            chosen: None,
            failed: None,
        }
    }

    /// The disks, the settings and the cancel flag of the operations.
    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    /// The phone and the operations of `wpi-core` on it.
    pub fn lumia_mut(&mut self) -> &mut Lumia<B> {
        &mut self.lumia
    }

    /// The phone that is connected and its mode, as it was announced.
    pub fn connected(&self) -> Option<&(BusDevice, Mode)> {
        self.announced.as_ref()
    }

    fn emit(&self, event: Event) {
        (self.sink)(event);
    }

    /// Looks at the bus once: notices phones that were plugged in, left or
    /// changed their mode, and connects to the phone to work with.
    pub fn poll(&mut self) {
        let devices = match self.lumia.session_mut().bus_mut().devices() {
            Ok(devices) => devices,
            Err(error) => {
                if !self.bus_failed {
                    self.bus_failed = true;
                    self.emit(Event::BusFailed(error.to_string()));
                }
                return;
            }
        };
        self.bus_failed = false;
        let changed = devices != self.devices;
        if changed {
            self.devices = devices.clone();
            self.emit(Event::Bus(devices.clone()));
        }

        if let Some((device, _)) = &self.announced {
            if devices.iter().any(|other| other.is_same_connection(device)) {
                return;
            }
            // Unplugged, switched off, or back in another mode: the
            // connection is of no use any more.
            self.forget_phone();
        }

        let Some(target) = self.target(&devices) else {
            return;
        };
        if !changed && self.failed.as_ref() == Some(&target) {
            return;
        }
        self.connect(target);
    }

    /// The phone to work with: the one the user chose and no other, also
    /// while it is away, or else the only one.
    fn target(&self, devices: &[BusDevice]) -> Option<BusDevice> {
        if let Some(socket) = &self.chosen {
            return devices
                .iter()
                .find(|device| device.socket == *socket)
                .cloned();
        }
        match devices {
            [only] => Some(only.clone()),
            _ => None,
        }
    }

    fn connect(&mut self, device: BusDevice) {
        if !device.socket.is_empty() {
            self.lumia.session_mut().follow(&device.socket);
        }
        match self.lumia.connect() {
            Ok(_) => {
                self.failed = None;
                self.announce();
            }
            Err(error) => {
                self.lumia.disconnect();
                self.failed = Some(device.clone());
                self.emit(Event::ConnectFailed {
                    device,
                    error: error.to_string(),
                });
            }
        }
    }

    /// Closes the connection to the phone and tells the interface.
    fn forget_phone(&mut self) {
        self.lumia.disconnect();
        if self.announced.take().is_some() {
            self.page = None;
            self.emit(Event::Disconnected);
        }
    }

    /// Tells the interface about the phone that `wpi-core` holds now, and
    /// reads its info, when that is another phone or another mode than was
    /// announced before.
    fn announce(&mut self) {
        let now = self
            .lumia
            .mode()
            .zip(self.lumia.session_mut().device().cloned());
        match now {
            None => {
                if self.announced.take().is_some() {
                    self.page = None;
                    self.emit(Event::Disconnected);
                }
            }
            Some((mode, device)) => {
                let same = self.announced.as_ref().is_some_and(|(old, old_mode)| {
                    *old_mode == mode && old.is_same_connection(&device)
                });
                if same {
                    return;
                }
                self.announced = Some((device.clone(), mode));
                self.emit(Event::Connected { device, mode });
                // Which interface and pipes are used is what a report of a
                // phone that does not answer needs most.
                if let Some(link) = self.lumia.session_mut().bus_mut().last_link_description() {
                    self.emit(Event::Log(Severity::Info, format!("Connection: {link}")));
                }
                self.read_info();
            }
        }
    }

    /// Reads the info of the connected phone and sends it to the interface.
    fn read_info(&mut self) {
        let sink = Arc::clone(&self.sink);
        let mut log = move |severity: Severity, line: String| sink(Event::Log(severity, line));
        let Some(phone) = self.lumia.phone_mut() else {
            return;
        };
        let page = info::read(phone, &mut log);
        self.page = Some(page.clone());
        self.emit(Event::Info(Box::new(page)));
    }

    /// Answers a request from the interface.
    pub fn handle(&mut self, request: Request) {
        match request {
            Request::Use(socket) => {
                self.forget_phone();
                // An operation looks for the phone itself when none is
                // connected.
                self.lumia.session_mut().follow(&socket);
                self.chosen = Some(socket);
                self.failed = None;
                self.poll();
            }
            Request::RefreshInfo => {
                self.failed = None;
                if self.lumia.mode().is_some() {
                    self.read_info();
                }
                self.poll();
            }
            Request::InspectFfu(path) => {
                let result = ffu::inspect(&path).map(Box::new);
                self.emit(Event::Ffu { path, result });
            }
            Request::CheckUnlockFfu {
                path,
                platform_id,
                spec_b,
            } => {
                let check = unlock::check_ffu(&path, platform_id.as_deref(), spec_b);
                self.emit(Event::UnlockFfu(Box::new(check)));
            }
            Request::ListRepository => {
                let list = platform::list_repository(&self.environment.settings);
                self.emit(Event::Repository(Box::new(list)));
            }
            Request::FindUnlockFiles(facts) => {
                let mut facts = *facts;
                unlock::find_files(&self.environment, &mut facts);
                self.emit(Event::UnlockFiles(Box::new(facts)));
            }
            Request::CheckRawAccess => {
                use wpi_storage::DiskOpener;
                let result = self
                    .environment
                    .disks
                    .check_raw_access()
                    .map_err(|error| refusal(&error));
                self.emit(Event::RawAccess(result));
            }
            // Nothing runs while a request is answered; while an operation
            // runs, the worker raises the flag without queueing the request.
            Request::Cancel => {}
            // The worker hands these to its downloader. An engine without a
            // worker has none: downloads do not belong on the phone thread.
            Request::Lumiadb(_) => {}
            other => {
                if let Some(operation) = operation::built_in::<B>(other) {
                    self.run(operation);
                }
            }
        }
    }

    /// Runs an operation, tells the interface when it starts and how it
    /// ends, and afterwards notices where the phone is.
    ///
    /// A panic inside the operation is a bug, but it must not take the
    /// background thread with it: the interface would wait for an answer
    /// forever. It ends the operation like an error, and the phone is
    /// looked for again.
    pub fn run(&mut self, operation: Box<dyn Operation<B>>) {
        self.emit(Event::Started {
            title: operation.title(),
        });
        self.environment.reset_cancel();
        if operation.cancellable() {
            self.emit(Event::Cancellable);
        }
        let environment = self.environment.clone();
        // The operation may write its copy of the settings back at its end;
        // a download waits with its change to the repository until then.
        let turn = environment.settings_turn();
        let page = self.page.clone();
        let sink = Arc::clone(&self.sink);
        let lumia = &mut self.lumia;
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            let mut context = Context::new(lumia, &sink, page.as_ref(), &environment);
            operation.run(&mut context)
        }))
        .unwrap_or_else(|panic| {
            let reason = panic
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown reason".to_owned());
            self.lumia.disconnect();
            Outcome::failure("The operation stopped because of an error in this program")
                .with_detail(reason)
        });
        drop(turn);
        self.emit(Event::Finished(outcome));
        self.reconnect_quietly();
        self.announce();
        self.poll();
    }

    /// The flows of `wpi-unlock` take the phone and do not give it back.
    /// When the phone is still on the bus, it is found again here, so that
    /// a phone that stayed where it was is not announced as gone and back.
    fn reconnect_quietly(&mut self) {
        if self.lumia.mode().is_some() {
            return;
        }
        let Ok(devices) = self.lumia.session_mut().bus_mut().devices() else {
            return;
        };
        let Some(target) = self.target(&devices) else {
            return;
        };
        if !target.socket.is_empty() {
            self.lumia.session_mut().follow(&target.socket);
        }
        // A phone that does not answer is looked at again by the poll.
        if self.lumia.connect().is_err() {
            self.lumia.disconnect();
        }
    }
}

/// Why this program may not open raw disks, without what to do about it:
/// the assistants say that in their own words.
fn refusal(error: &wpi_storage::Error) -> String {
    match error {
        wpi_storage::Error::NoRawDiskAccess { reason, .. } => reason.clone(),
        wpi_storage::Error::AccessDenied { path, .. } => {
            format!("access to {} was denied", path.display())
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use wpi_core::sim::SimBus;

    use super::*;
    use crate::demo::{DemoConfig, DemoLumia};

    fn recorder() -> (Sink, Arc<Mutex<Vec<Event>>>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink_events = Arc::clone(&events);
        let sink: Sink = Arc::new(move |event| sink_events.lock().unwrap().push(event));
        (sink, events)
    }

    #[test]
    fn a_phone_is_found_announced_and_forgotten_when_it_leaves() {
        let bus = SimBus::new();
        bus.plug("1", DemoLumia::new(DemoConfig::default()));
        let (sink, events) = recorder();
        let mut engine = Engine::new(bus.clone(), sink);
        engine.poll();
        {
            let events = events.lock().unwrap();
            assert!(matches!(events[0], Event::Bus(ref devices) if devices.len() == 1));
            assert!(matches!(
                events[1],
                Event::Connected {
                    mode: Mode::Normal,
                    ..
                }
            ));
            assert!(events.iter().any(|event| matches!(event, Event::Info(_))));
        }
        // Nothing changed, nothing is said.
        let said = events.lock().unwrap().len();
        engine.poll();
        assert_eq!(events.lock().unwrap().len(), said);

        bus.unplug("1");
        engine.poll();
        let events = events.lock().unwrap();
        assert!(events.contains(&Event::Disconnected));
        assert!(engine.connected().is_none());
    }

    #[test]
    fn a_refused_disk_is_reported_without_the_hint() {
        let refused = wpi_storage::Error::NoRawDiskAccess {
            reason: "access to /dev/rdisk0 was denied".to_owned(),
            hint: wpi_storage::access_hint(),
        };
        assert_eq!(refusal(&refused), "access to /dev/rdisk0 was denied");
        let denied = wpi_storage::Error::AccessDenied {
            path: "disk".into(),
            hint: wpi_storage::access_hint(),
        };
        assert_eq!(refusal(&denied), "access to disk was denied");
        assert_eq!(
            refusal(&wpi_storage::Error::ReadOnly),
            "the disk is opened for reading only"
        );
    }
}
