//! The USB devices that are plugged in, and opening the one that is a phone.

use nusb::{Device, DeviceInfo, ErrorKind, Interface, MaybeFuture};

use crate::bulk::{BulkConnection, choose_pipes};
use crate::mode::{
    InterfaceChoice, ModeProfile, PhoneMode, PipeChoice, QualcommStage, interface_purpose, profile,
    qualcomm_stage,
};
use crate::{Connection, Error};

/// One interface of a USB device, as the system lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceSummary {
    /// Number of the interface.
    pub number: u8,
    /// Class code.
    pub class: u8,
    /// Subclass code.
    pub subclass: u8,
    /// Protocol code.
    pub protocol: u8,
    /// Name that the device gives the interface.
    pub name: Option<String>,
}

impl InterfaceSummary {
    /// What the interface is for, when its class is a well-known one.
    pub fn purpose(&self) -> Option<&'static str> {
        interface_purpose(self.class, self.subclass, self.protocol)
    }
}

/// A USB device that is plugged in. It is not opened until
/// [`open`](Self::open) is called.
#[derive(Debug, Clone)]
pub struct PhoneDevice {
    info: DeviceInfo,
    profile: Option<ModeProfile>,
}

/// Every USB device that is plugged in, phone or not.
pub fn list_devices() -> Result<Vec<PhoneDevice>, Error> {
    Ok(nusb::list_devices()
        .wait()
        .map_err(Error::List)?
        .map(|info| PhoneDevice {
            profile: profile(info.vendor_id(), info.product_id()),
            info,
        })
        .collect())
}

/// The devices that are a phone in a mode this tool knows.
pub fn list_phones() -> Result<Vec<PhoneDevice>, Error> {
    Ok(list_devices()?
        .into_iter()
        .filter(|device| device.mode().is_some())
        .collect())
}

impl PhoneDevice {
    /// USB vendor ID.
    pub fn vendor_id(&self) -> u16 {
        self.info.vendor_id()
    }

    /// USB product ID.
    pub fn product_id(&self) -> u16 {
        self.info.product_id()
    }

    /// The mode of the phone, or `None` for a device that is not a phone in
    /// a mode this tool knows.
    pub fn mode(&self) -> Option<PhoneMode> {
        self.profile.map(|profile| profile.mode)
    }

    /// How the protocol of the mode is reached on the device.
    pub fn profile(&self) -> Option<ModeProfile> {
        self.profile
    }

    /// The name that the device reports.
    pub fn product(&self) -> Option<&str> {
        self.info.product_string()
    }

    /// The manufacturer that the device reports.
    pub fn manufacturer(&self) -> Option<&str> {
        self.info.manufacturer_string()
    }

    /// The serial number that the device reports.
    pub fn serial_number(&self) -> Option<&str> {
        self.info.serial_number()
    }

    /// Where the device is plugged in, for messages.
    pub fn location(&self) -> String {
        // Windows names a bus by its place in the machine, which is long and tells little.
        let bus = self.info.bus_id();
        if bus.len() <= 8 {
            format!("bus {bus} device {}", self.info.device_address())
        } else {
            format!("USB device {}", self.info.device_address())
        }
    }

    /// The socket the device is plugged into: the bus and the chain of hub
    /// ports that leads to it. A phone that restarts into another mode comes
    /// back at the same socket, which is how a caller follows one phone among
    /// several.
    pub fn socket(&self) -> String {
        let ports: Vec<String> = self.info.port_chain().iter().map(u8::to_string).collect();
        format!("{}:{}", self.info.bus_id(), ports.join("."))
    }

    /// A name for this connection of the device. It differs between two
    /// devices that are plugged in at the same time. A phone that reconnects
    /// may get the same name again, so a caller that waits for a restart has
    /// to see the phone gone first.
    pub fn connection_id(&self) -> String {
        format!("{:?}/{}", self.info.id(), self.info.device_address())
    }

    /// The interfaces of the device as far as the system lists them without
    /// opening it. On Windows a device with a single function may list none.
    pub fn interfaces(&self) -> Vec<InterfaceSummary> {
        self.info
            .interfaces()
            .map(|interface| InterfaceSummary {
                number: interface.interface_number(),
                class: interface.class(),
                subclass: interface.subclass(),
                protocol: interface.protocol(),
                name: interface.interface_string().map(str::to_owned),
            })
            .collect()
    }

    /// On Windows: the driver that is bound to the device. `None` elsewhere.
    pub fn driver(&self) -> Option<String> {
        #[cfg(windows)]
        {
            self.info.driver().map(str::to_owned)
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    /// For a device in Qualcomm emergency mode: whether the boot ROM or a
    /// flash programmer is listening. `previous` is the stage the phone was
    /// in before it reconnected, if it was seen before.
    pub fn qualcomm_stage(&self, previous: Option<QualcommStage>) -> Option<QualcommStage> {
        if self.mode() != Some(PhoneMode::QualcommEmergency) {
            return None;
        }
        qualcomm_stage(self.product(), previous)
    }

    /// Whether `other` is the same connection of the same device. A phone
    /// that reconnects, in the same mode or another, is not the same.
    pub fn is_same(&self, other: &PhoneDevice) -> bool {
        self.info.id() == other.info.id()
    }

    /// Whether the device looks like a Lumia although it is not in a mode
    /// this tool knows: it carries the vendor ID of Nokia, or calls itself a
    /// Lumia.
    pub fn looks_like_a_phone(&self) -> bool {
        self.mode().is_some()
            || self.vendor_id() == crate::mode::VENDOR_NOKIA
            || self
                .product()
                .is_some_and(|name| name.to_ascii_lowercase().contains("lumia"))
    }

    /// Opens the connection that the protocol of the mode runs over.
    pub fn open(&self) -> Result<Connection, Error> {
        let profile = self.profile.ok_or(Error::NothingToOpen)?;
        if profile.mode == PhoneMode::MassStorage {
            return Err(Error::NothingToOpen);
        }
        self.open_with(profile.interface, profile.pipes)
    }

    /// Opens a connection over an interface and pipes of the caller's choice.
    pub fn open_with(
        &self,
        interface: InterfaceChoice,
        pipes: PipeChoice,
    ) -> Result<Connection, Error> {
        #[cfg(windows)]
        if let Some(connection) = self.open_serial_port()? {
            return Ok(connection);
        }

        let device = self.info.open().wait().map_err(open_failure)?;
        let interface = self.claim(&device, interface, pipes)?;
        let connection = BulkConnection::open(interface, pipes)?;
        let description = connection.describe();
        Ok(Connection::new(Box::new(connection), description))
    }

    /// Opens the diagnostic channel of a phone in mass storage mode (the
    /// Qualcomm device 9006), on which the phone takes the packets that make
    /// it restart. See [`crate::diagnostic`].
    ///
    /// On Windows this is the serial port that the installed Qualcomm driver
    /// gives the device, or, without one, a vendor-specific interface bound
    /// to WinUSB. Elsewhere it is the first vendor-specific interface with a
    /// bulk pipe in each direction; on Linux a kernel serial driver that
    /// holds it is detached while the connection is open. Writes have a time
    /// limit of [`crate::diagnostic::DIAGNOSTIC_WRITE_LIMIT`].
    pub fn open_diagnostic(&self) -> Result<Connection, Error> {
        if self.mode() != Some(PhoneMode::MassStorage) {
            return Err(Error::NothingToOpen);
        }

        #[cfg(windows)]
        {
            let ports = crate::serial::usb_ports();
            if let Some(port) = crate::diagnostic::choose_port(
                &ports,
                self.vendor_id(),
                self.product_id(),
                self.serial_number(),
            ) {
                // The serial port has the limit of the original already.
                let connection = crate::serial::SerialConnection::open(&port)?;
                let description = connection.describe();
                return Ok(Connection::new(Box::new(connection), description));
            }
        }

        let device = self.info.open().wait().map_err(open_failure)?;
        let candidates = device
            .active_configuration()
            .map(|configuration| {
                crate::diagnostic::diagnostic_interfaces(configuration.interfaces().map(
                    |interface| {
                        (
                            interface.interface_number(),
                            interface.first_alt_setting().class(),
                        )
                    },
                ))
            })
            .unwrap_or_default();
        let interface = self
            .claim_first(&device, candidates, PipeChoice::First)
            .map_err(|error| match error {
                Error::NoInterface(_) => Error::NoDiagnosticChannel,
                other => other,
            })?;
        let mut connection = BulkConnection::open(interface, PipeChoice::First)?;
        wpi_transport::Transport::set_timeouts(
            &mut connection,
            None,
            Some(crate::diagnostic::DIAGNOSTIC_WRITE_LIMIT),
        )
        .map_err(|_| Error::NoDiagnosticChannel)?;
        let description = connection.describe();
        Ok(Connection::new(Box::new(connection), description))
    }

    /// On Windows a device in Qualcomm emergency mode is a serial port when
    /// the Qualcomm serial driver is bound to it, and a WinUSB device when
    /// the emergency driver of the Lumia driver package is.
    #[cfg(windows)]
    fn open_serial_port(&self) -> Result<Option<Connection>, Error> {
        if self.mode() != Some(PhoneMode::QualcommEmergency) {
            return Ok(None);
        }
        let driver = self.driver().unwrap_or_default();
        if driver.eq_ignore_ascii_case("winusb") {
            return Ok(None);
        }
        let Some(port) = crate::serial::ports_of(self.vendor_id(), self.product_id())
            .into_iter()
            .next()
        else {
            return Err(Error::WrongDriver { driver });
        };
        let connection = crate::serial::SerialConnection::open(&port)?;
        let description = connection.describe();
        Ok(Some(Connection::new(Box::new(connection), description)))
    }

    fn claim(
        &self,
        device: &Device,
        choice: InterfaceChoice,
        pipes: PipeChoice,
    ) -> Result<Interface, Error> {
        match choice {
            InterfaceChoice::Whole => {
                let number = device
                    .active_configuration()
                    .ok()
                    .and_then(|configuration| {
                        configuration
                            .interfaces()
                            .map(|interface| interface.interface_number())
                            .min()
                    })
                    .unwrap_or(0);
                self.claim_number(device, number)
            }
            InterfaceChoice::Number(number) => self.claim_number(device, number),
            InterfaceChoice::Care { preferred } => {
                let mut candidates: Vec<u8> = preferred.to_vec();
                if let Ok(configuration) = device.active_configuration() {
                    for interface in configuration.interfaces() {
                        let number = interface.interface_number();
                        if interface.first_alt_setting().class() == 0xFF
                            && !candidates.contains(&number)
                        {
                            candidates.push(number);
                        }
                    }
                }
                // On Windows only the care connectivity interface is bound to
                // WinUSB, so the others cannot be claimed. Elsewhere the
                // first one with a bulk pipe in each direction is taken.
                self.claim_first(device, candidates, pipes)
                    .map_err(|error| match error {
                        Error::NoInterface(_) => {
                            Error::NoInterface("the care connectivity protocol")
                        }
                        other => other,
                    })
            }
        }
    }

    /// Claims the first of `candidates` that can be claimed and has a bulk
    /// pipe in each direction. Fails with the error of the last one that
    /// could not be claimed, or [`Error::NoInterface`].
    fn claim_first(
        &self,
        device: &Device,
        candidates: Vec<u8>,
        pipes: PipeChoice,
    ) -> Result<Interface, Error> {
        let mut last_error = Error::NoInterface("the protocol");
        for number in candidates {
            match self.claim_number(device, number) {
                Ok(interface) if choose_pipes(&interface, pipes).is_some() => {
                    return Ok(interface);
                }
                Ok(_) => {}
                Err(error) => last_error = error,
            }
        }
        Err(last_error)
    }

    fn claim_number(&self, device: &Device, number: u8) -> Result<Interface, Error> {
        // On Linux a kernel driver may hold the interface: the serial drivers
        // take the Qualcomm emergency port. It gets the interface back when
        // the connection is closed.
        #[cfg(target_os = "linux")]
        let claimed = device.detach_and_claim_interface(number).wait();
        #[cfg(not(target_os = "linux"))]
        let claimed = device.claim_interface(number).wait();

        claimed.map_err(|error| match error.kind() {
            ErrorKind::PermissionDenied => Error::PermissionDenied,
            ErrorKind::Busy => Error::Busy {
                interface: number,
                source: error,
            },
            ErrorKind::Unsupported if cfg!(windows) => Error::WrongDriver {
                driver: self.driver().unwrap_or_default(),
            },
            _ => Error::Open(error),
        })
    }

    /// One line that says what the device is.
    pub fn describe(&self) -> String {
        let mut text = format!("{:04X}:{:04X}", self.vendor_id(), self.product_id());
        if let Some(name) = self.product().filter(|name| !name.is_empty()) {
            text.push_str(&format!(" \"{name}\""));
        }
        match self.mode() {
            Some(mode) => text.push_str(&format!(": {}", mode.name())),
            None => {
                let purposes: Vec<&str> = self
                    .interfaces()
                    .iter()
                    .filter_map(InterfaceSummary::purpose)
                    .collect();
                text.push_str(": not in a mode this tool knows");
                if !purposes.is_empty() {
                    text.push_str(&format!(" (it offers: {})", purposes.join(", ")));
                }
            }
        }
        text
    }
}

fn open_failure(error: nusb::Error) -> Error {
    match error.kind() {
        ErrorKind::PermissionDenied => Error::PermissionDenied,
        _ => Error::Open(error),
    }
}
