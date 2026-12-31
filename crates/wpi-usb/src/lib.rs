//! Finds Lumia phones on USB, tells which mode they are in and opens a
//! connection to them.
//!
//! The protocol crates talk to a [`wpi_transport::Transport`]. This crate
//! makes one out of a real device:
//!
//! * [`list_devices`] and [`list_phones`] enumerate what is plugged in,
//!   [`PhoneDevice::mode`] tells the mode from the USB identity, and
//!   [`wait_for`] waits for a phone to appear, for example after a reboot
//!   into another mode.
//! * [`PhoneDevice::open`] claims the interface of the mode and returns a
//!   [`Connection`].
//!
//! # Drivers
//!
//! No driver is installed by this crate on any system.
//!
//! * **Windows.** The interface has to be bound to WinUSB, which is what the
//!   Windows Phone and Lumia driver packages of Microsoft and Nokia do, and
//!   what newer phones ask for themselves. Qualcomm emergency mode is also
//!   reached through a serial port when the Qualcomm serial driver is bound
//!   to it.
//! * **Linux.** The device is used directly through usbfs. A kernel serial
//!   driver that has taken the Qualcomm emergency port is detached for as
//!   long as the connection is open. The user needs access to the device
//!   node; `packaging/linux/60-wpinternals.rules` grants it.
//! * **macOS.** The device is used directly through IOKit.

#[cfg(windows)]
mod arrival;
mod bulk;
pub mod care;
#[cfg(target_os = "macos")]
mod connector;
mod device;
pub mod diagnostic;
mod eject;
pub mod mode;
pub mod msos;
#[cfg(windows)]
mod serial;
#[cfg(windows)]
pub mod volumes;
mod wait;

use std::time::Duration;

pub use device::{
    CARE_INTERFACE_VARIABLE, DeviceDetails, EndpointSummary, InterfaceDetails, InterfaceSummary,
    PhoneDevice, list_devices, list_phones,
};
pub use mode::{InterfaceChoice, ModeProfile, PhoneMode, PipeChoice, QualcommStage};
pub use wait::{wait_for, wait_for_removal};
use wpi_transport::{Result as TransferResult, Transport};

/// Why a device could not be found or opened.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The devices could not be listed.
    #[error("cannot list the USB devices: {0}")]
    List(#[source] nusb::Error),
    /// The device could not be opened.
    #[error("cannot open the USB device: {0}")]
    Open(#[source] nusb::Error),
    /// The user may not use the device.
    #[error(
        "no permission to use the USB device; on Linux install the udev rules file 60-wpinternals.rules and plug the phone in again"
    )]
    PermissionDenied,
    /// Another driver or program holds the interface.
    #[error(
        "interface {interface} of the USB device is in use by another program or driver: {source}"
    )]
    Busy {
        /// Number of the interface.
        interface: u8,
        /// What the system reported.
        #[source]
        source: nusb::Error,
    },
    /// On Windows: the interface is bound to a driver that this crate cannot use.
    #[error(
        "Windows uses the driver {driver:?} for this device, not WinUSB; install the Windows Phone USB drivers of Microsoft or Nokia"
    )]
    WrongDriver {
        /// Name of the driver service that is bound.
        driver: String,
    },
    /// The device has no interface that fits the mode.
    #[error("the USB device has no interface for {0}")]
    NoInterface(&'static str),
    /// The interface has no bulk pipe in each direction.
    #[error("interface {0} of the USB device has no bulk pipe in each direction")]
    NoPipes(u8),
    /// The device is not in a mode that is spoken over USB pipes.
    #[error("the device is not in a mode with a connection to open")]
    NothingToOpen,
    /// A phone in mass storage mode offers no diagnostic channel that can
    /// be opened: no serial port of the Qualcomm driver on Windows, and no
    /// vendor-specific interface with a bulk pipe in each direction.
    #[error(
        "the phone in mass storage mode offers no diagnostic channel; as 045E:9006 it has none, as 05C6:9006 it needs the Qualcomm serial driver on Windows. Hold its power button for about 10 seconds, until it vibrates"
    )]
    NoDiagnosticChannel,
    /// The phone was asked to restart, and it stays in mass storage mode: it
    /// does not have the patch for that.
    #[error(
        "the phone does not have the patch that lets the computer restart it from mass storage mode; press and hold its power button for about 10 seconds until it vibrates"
    )]
    EjectIgnored,
    /// The phone could not be asked to restart.
    #[error(
        "cannot restart the phone from the computer ({0}); press and hold the power button of the phone for about 10 seconds until it vibrates"
    )]
    Eject(#[source] std::io::Error),
    /// On Windows: the serial port of the device could not be opened.
    #[error("cannot open the serial port {port}: {message}")]
    SerialPort {
        /// Name of the port.
        port: String,
        /// What the system reported.
        message: String,
    },
    /// No device showed up in time.
    #[error("no matching phone appeared within {0:?}")]
    NotFound(Duration),
    /// The device did not go away in time.
    #[error("the phone did not disconnect within {0:?}")]
    StillThere(Duration),
}

/// An open connection to a phone.
///
/// The interface stays claimed until the value is dropped.
pub struct Connection {
    inner: Box<dyn Transport + Send>,
    description: String,
}

impl Connection {
    pub(crate) fn new(inner: Box<dyn Transport + Send>, description: String) -> Self {
        Self { inner, description }
    }

    /// How the device is reached, for messages: the device, the interface,
    /// why that interface, and its pipes; or the serial port.
    pub fn description(&self) -> &str {
        &self.description
    }
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Connection")
            .field("description", &self.description)
            .finish_non_exhaustive()
    }
}

impl Transport for Connection {
    fn write(&mut self, data: &[u8]) -> TransferResult<()> {
        self.inner.write(data)
    }

    fn read(&mut self, buffer: &mut [u8]) -> TransferResult<usize> {
        self.inner.read(buffer)
    }

    fn set_timeouts(
        &mut self,
        read: Option<Duration>,
        write: Option<Duration>,
    ) -> TransferResult<()> {
        self.inner.set_timeouts(read, write)
    }

    fn flush_input(&mut self) -> TransferResult<()> {
        self.inner.flush_input()
    }

    fn reset_pipes(&mut self) -> TransferResult<()> {
        self.inner.reset_pipes()
    }

    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> TransferResult<()> {
        self.inner
            .control_out(request_type, request, value, index, data)
    }
}
