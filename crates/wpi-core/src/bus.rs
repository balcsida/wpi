//! The bus that phones are plugged into, as the operations see it.
//!
//! Everything above this module talks to a [`Bus`] and never to USB itself.
//! [`UsbBus`] is the real one. [`crate::sim::SimBus`] holds phones that exist
//! only in memory and a clock that does not wait, which is how the operations
//! are tested, time limits included.

use std::thread;
use std::time::{Duration, Instant};

use wpi_transport::Transport;
use wpi_usb::{PhoneDevice, PhoneMode};

/// How often the list of devices is read while waiting for a phone.
pub const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Why the bus could not do what was asked.
#[derive(Debug, thiserror::Error)]
pub enum BusError {
    /// The USB layer reported a failure.
    #[error(transparent)]
    Usb(#[from] wpi_usb::Error),
    /// The device is no longer plugged in, or has reconnected since it was
    /// listed.
    #[error("the phone ({0}) is no longer connected")]
    Gone(String),
    /// Anything else, in words.
    #[error("{0}")]
    Other(String),
}

/// A phone as the bus shows it, in a mode this tool knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusDevice {
    /// USB vendor ID.
    pub vendor_id: u16,
    /// USB product ID.
    pub product_id: u16,
    /// The mode that the two IDs stand for.
    pub mode: PhoneMode,
    /// The name the device reports, if any.
    pub product: Option<String>,
    /// The serial number the device reports, if any.
    pub serial_number: Option<String>,
    /// Where the device is plugged in. A phone that restarts into another
    /// mode comes back at the same socket. Empty when the system does not
    /// tell.
    pub socket: String,
    /// A name for this connection of the device, different for two devices
    /// that are plugged in at the same time. A phone that reconnects may get
    /// the same name again.
    pub connection: String,
}

impl BusDevice {
    /// Whether `other` is this device as it is connected now. A phone that
    /// restarted fast enough to get the same connection name counts as the
    /// same; a caller that waits for a restart has to see the phone gone
    /// first (see [`wait_until_gone`]).
    pub fn is_same_connection(&self, other: &BusDevice) -> bool {
        self.connection == other.connection
            && self.socket == other.socket
            && self.vendor_id == other.vendor_id
            && self.product_id == other.product_id
    }

    /// Whether `other` sits in the socket of this device. True as well when
    /// the system tells no socket for one of them, because then nothing
    /// speaks against it.
    pub fn shares_socket_with(&self, other: &BusDevice) -> bool {
        self.socket.is_empty() || other.socket.is_empty() || self.socket == other.socket
    }

    /// The device in a few words, for messages.
    pub fn describe(&self) -> String {
        let mut text = format!(
            "{:04X}:{:04X} {}",
            self.vendor_id,
            self.product_id,
            self.mode.name()
        );
        if let Some(product) = self.product.as_deref().filter(|name| !name.is_empty()) {
            text.push_str(&format!(" \"{product}\""));
        }
        text
    }
}

/// A place where phones show up, change their mode and go away.
pub trait Bus {
    /// An open connection to a phone.
    type Link: Transport;

    /// The phones that are plugged in right now, in a mode this tool knows.
    fn devices(&mut self) -> Result<Vec<BusDevice>, BusError>;

    /// Opens the connection that the protocol of the device's mode runs over.
    fn open(&mut self, device: &BusDevice) -> Result<Self::Link, BusError>;

    /// Takes the disk of a phone in mass storage mode away from the system, so
    /// that nothing writes to it when the phone restarts (see
    /// [`PhoneDevice::release_disk`]). [`eject`](Self::eject) does that itself.
    fn release_disk(&mut self, device: &BusDevice) -> Result<(), BusError>;

    /// Asks a phone in mass storage mode that has only a disk to restart, on
    /// Windows by ejecting that disk (see [`PhoneDevice::eject`]). `Ok` when
    /// the phone gave no answer: one that restarts does not.
    fn eject(&mut self, device: &BusDevice) -> Result<(), BusError>;

    /// Lets time pass.
    fn pause(&mut self, duration: Duration);

    /// The time since the bus was made. Only differences mean something.
    fn elapsed(&mut self) -> Duration;

    /// How the connection that was opened last reaches the phone, for the
    /// log: on USB the interface, why that one, and its pipes. `None` when
    /// the bus has nothing to tell.
    fn last_link_description(&self) -> Option<String> {
        None
    }
}

impl<B: Bus + ?Sized> Bus for &mut B {
    type Link = B::Link;

    fn last_link_description(&self) -> Option<String> {
        (**self).last_link_description()
    }

    fn devices(&mut self) -> Result<Vec<BusDevice>, BusError> {
        (**self).devices()
    }

    fn open(&mut self, device: &BusDevice) -> Result<Self::Link, BusError> {
        (**self).open(device)
    }

    fn release_disk(&mut self, device: &BusDevice) -> Result<(), BusError> {
        (**self).release_disk(device)
    }

    fn eject(&mut self, device: &BusDevice) -> Result<(), BusError> {
        (**self).eject(device)
    }

    fn pause(&mut self, duration: Duration) {
        (**self).pause(duration);
    }

    fn elapsed(&mut self) -> Duration {
        (**self).elapsed()
    }
}

/// Reads the list of devices again and again until `pick` finds what it is
/// looking for, and returns that. Returns `Ok(None)` when `timeout` has
/// passed without it.
///
/// The list is read once more when the time is up, so a phone that shows up
/// at the last moment is not missed, and a `timeout` of zero means one look.
pub fn wait_until<B, T>(
    bus: &mut B,
    timeout: Duration,
    mut pick: impl FnMut(&[BusDevice]) -> Option<T>,
) -> Result<Option<T>, BusError>
where
    B: Bus + ?Sized,
{
    let start = bus.elapsed();
    loop {
        if let Some(found) = pick(&bus.devices()?) {
            return Ok(Some(found));
        }
        let waited = bus.elapsed().saturating_sub(start);
        if waited >= timeout {
            return Ok(None);
        }
        bus.pause(POLL_INTERVAL.min(timeout - waited));
    }
}

/// Waits until `device` is no longer on the bus as it was listed: unplugged,
/// switched off, or reconnected in another mode. Returns whether that
/// happened within `timeout`.
pub fn wait_until_gone<B>(
    bus: &mut B,
    device: &BusDevice,
    timeout: Duration,
) -> Result<bool, BusError>
where
    B: Bus + ?Sized,
{
    let gone = wait_until(bus, timeout, |devices| {
        (!devices.iter().any(|other| other.is_same_connection(device))).then_some(())
    })?;
    Ok(gone.is_some())
}

/// The USB bus of this computer.
pub struct UsbBus {
    start: Instant,
    seen: Vec<(BusDevice, PhoneDevice)>,
    last_link: Option<String>,
}

impl UsbBus {
    /// The USB bus of this computer. Nothing is opened or listed yet.
    pub fn new() -> Self {
        UsbBus {
            start: Instant::now(),
            seen: Vec::new(),
            last_link: None,
        }
    }

    fn summary(device: &PhoneDevice, mode: PhoneMode) -> BusDevice {
        BusDevice {
            vendor_id: device.vendor_id(),
            product_id: device.product_id(),
            mode,
            product: device.product().map(str::to_owned),
            serial_number: device.serial_number().map(str::to_owned),
            socket: device.socket(),
            connection: device.connection_id(),
        }
    }

    fn scan(&mut self) -> Result<(), BusError> {
        self.seen = wpi_usb::list_phones()?
            .into_iter()
            .filter_map(|device| {
                let mode = device.mode()?;
                Some((Self::summary(&device, mode), device))
            })
            .collect();
        Ok(())
    }

    fn find(&mut self, device: &BusDevice) -> Result<&PhoneDevice, BusError> {
        // The list may be older than the device that is asked for.
        if !self.seen.iter().any(|(summary, _)| summary == device) {
            self.scan()?;
        }
        self.seen
            .iter()
            .find(|(summary, _)| summary == device)
            .map(|(_, phone)| phone)
            .ok_or_else(|| BusError::Gone(device.describe()))
    }
}

impl Default for UsbBus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus for UsbBus {
    type Link = wpi_usb::Connection;

    fn devices(&mut self) -> Result<Vec<BusDevice>, BusError> {
        self.scan()?;
        Ok(self
            .seen
            .iter()
            .map(|(summary, _)| summary.clone())
            .collect())
    }

    fn open(&mut self, device: &BusDevice) -> Result<Self::Link, BusError> {
        let phone = self.find(device)?;
        // A phone in mass storage mode speaks no protocol of its own; what
        // there is to open is its diagnostic channel, which takes the
        // packets that make it restart (see `switch::MassStorageDiagnostic`).
        let opened = if device.mode == PhoneMode::MassStorage {
            phone.open_diagnostic()
        } else {
            phone.open()
        };
        let link = match opened {
            Ok(link) => link,
            // A phone that leaves while it is opened fails in a way of its
            // own on each system. What counts is that it is not there any more.
            Err(error) => {
                self.scan()?;
                if self.seen.iter().any(|(summary, _)| summary == device) {
                    return Err(error.into());
                }
                return Err(BusError::Gone(device.describe()));
            }
        };
        self.last_link = Some(link.description().to_owned());
        Ok(link)
    }

    fn release_disk(&mut self, device: &BusDevice) -> Result<(), BusError> {
        Ok(self.find(device)?.release_disk()?)
    }

    fn eject(&mut self, device: &BusDevice) -> Result<(), BusError> {
        Ok(self.find(device)?.eject()?)
    }

    fn last_link_description(&self) -> Option<String> {
        self.last_link.clone()
    }

    fn pause(&mut self, duration: Duration) {
        thread::sleep(duration);
    }

    fn elapsed(&mut self) -> Duration {
        self.start.elapsed()
    }
}
