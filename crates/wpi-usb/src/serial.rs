//! A connection over a serial port, for Qualcomm emergency mode on Windows
//! when the Qualcomm serial driver is bound to the device.

use std::io::{self, Read, Write};
use std::time::Duration;

use serialport::{ClearBuffer, SerialPort, SerialPortType};
use wpi_transport::{Result, Transport, TransportError};

use crate::Error;

/// Line speed that the original tool opens the port with. The device is a
/// USB function, so the value has no effect on the transfer rate.
const BAUD_RATE: u32 = 115_200;

/// Time limit of the original tool for reads and writes on the port.
const DEFAULT_LIMIT: Duration = Duration::from_millis(1000);

/// The longest time a serial port can be told to wait.
const NO_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) struct SerialConnection {
    port: Box<dyn SerialPort>,
    name: String,
    read_limit: Duration,
    write_limit: Duration,
}

/// Names of the serial ports that belong to USB devices with this identity.
pub(crate) fn ports_of(vendor_id: u16, product_id: u16) -> Vec<String> {
    serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .filter(|port| match &port.port_type {
            SerialPortType::UsbPort(usb) => usb.vid == vendor_id && usb.pid == product_id,
            _ => false,
        })
        .map(|port| port.port_name)
        .collect()
}

/// The serial ports that belong to USB devices, as the system lists them.
pub(crate) fn usb_ports() -> Vec<crate::diagnostic::PortCandidate> {
    serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|port| match port.port_type {
            SerialPortType::UsbPort(usb) => Some(crate::diagnostic::PortCandidate {
                name: port.port_name,
                vendor_id: usb.vid,
                product_id: usb.pid,
                serial_number: usb.serial_number,
            }),
            _ => None,
        })
        .collect()
}

impl SerialConnection {
    pub(crate) fn open(name: &str) -> std::result::Result<Self, Error> {
        let port = serialport::new(name, BAUD_RATE)
            .timeout(DEFAULT_LIMIT)
            .open()
            .map_err(|error| Error::SerialPort {
                port: name.to_owned(),
                message: error.to_string(),
            })?;
        Ok(Self {
            port,
            name: name.to_owned(),
            read_limit: DEFAULT_LIMIT,
            write_limit: DEFAULT_LIMIT,
        })
    }

    pub(crate) fn describe(&self) -> String {
        format!("serial port {}", self.name)
    }

    fn use_limit(&mut self, limit: Duration) -> Result<()> {
        if self.port.timeout() != limit {
            self.port.set_timeout(limit).map_err(port_failure)?;
        }
        Ok(())
    }
}

fn port_failure(error: serialport::Error) -> TransportError {
    match error.kind() {
        serialport::ErrorKind::NoDevice => TransportError::Disconnected,
        _ => TransportError::Io(io::Error::other(error)),
    }
}

fn io_failure(error: io::Error) -> TransportError {
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => TransportError::Timeout,
        io::ErrorKind::BrokenPipe | io::ErrorKind::NotConnected | io::ErrorKind::NotFound => {
            TransportError::Disconnected
        }
        _ => TransportError::Io(error),
    }
}

impl Transport for SerialConnection {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        self.use_limit(self.write_limit)?;
        self.port.write_all(data).map_err(io_failure)?;
        self.port.flush().map_err(io_failure)
    }

    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        self.use_limit(self.read_limit)?;
        match self.port.read(buffer) {
            Ok(0) => Err(TransportError::Timeout),
            Ok(length) => Ok(length),
            Err(error) => Err(io_failure(error)),
        }
    }

    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> Result<()> {
        let limit = |requested: Duration| {
            if requested.is_zero() {
                NO_LIMIT
            } else {
                requested.min(NO_LIMIT)
            }
        };
        if let Some(read) = read {
            self.read_limit = limit(read);
        }
        if let Some(write) = write {
            self.write_limit = limit(write);
        }
        Ok(())
    }

    fn flush_input(&mut self) -> Result<()> {
        self.port.clear(ClearBuffer::Input).map_err(port_failure)
    }

    fn reset_pipes(&mut self) -> Result<()> {
        self.port.clear(ClearBuffer::All).map_err(port_failure)
    }
}
