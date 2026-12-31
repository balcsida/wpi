//! The USB devices that are plugged in, and opening the one that is a phone.

use nusb::descriptors::TransferType;
use nusb::transfer::Direction;
use nusb::{Device, DeviceInfo, ErrorKind, Interface, MaybeFuture};

use crate::bulk::{BulkConnection, choose_pipes};
use crate::care::{InterfaceFacts, care_candidates};
use crate::mode::{
    InterfaceChoice, ModeProfile, PhoneMode, PipeChoice, QualcommStage, interface_purpose, profile,
    qualcomm_stage,
};
use crate::msos::{self, OsDescriptors};
use crate::{Connection, Error};

/// Why the interface of a mode with a fixed interface is used.
/// How long the opening of a phone waits for Windows to load the drivers of
/// its interfaces. A phone with several interfaces (a Lumia that runs
/// Windows) shows up on the bus a moment before they are loaded.
#[cfg(windows)]
const FUNCTION_DRIVERS_LIMIT: std::time::Duration = std::time::Duration::from_secs(6);
/// How long a device that the system has not set up yet is tried again.
#[cfg(not(windows))]
const SETUP_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);
/// What macOS answers for a device that it has not set up yet
/// (`kIOReturnNoResources`). The USB library tries again for 5 ms only.
#[cfg(not(windows))]
const MACOS_NO_RESOURCES: u32 = 0xE000_02BE;

/// Whether an opening that failed is worth another try in a moment. udev
/// grants access a moment after the device node appears. macOS has no
/// resources for a phone that just came back: the first command after a
/// Lumia 550 was flashed failed for that, while the phone restarted.
#[cfg(not(windows))]
fn system_may_still_set_up(error: &Error) -> bool {
    match error {
        Error::PermissionDenied => true,
        Error::Open(error) => {
            cfg!(target_os = "macos") && error.os_error() == Some(MACOS_NO_RESOURCES)
        }
        _ => false,
    }
}

/// The driver of a USB device with several interfaces on Windows: each
/// interface has a driver of its own below it.
#[cfg(windows)]
const COMPOSITE_DRIVER: &str = "usbccgp";

/// Whether an opening that failed is worth another try in a moment: on
/// Windows the interfaces of a composite device get their drivers one after
/// the other, after the device itself is on the bus. Until then an interface
/// is not there yet (not found), or has no driver or no path yet, which the
/// USB library reports as not supported: that reads as the wrong driver.
#[cfg(windows)]
fn drivers_may_still_load(parent_driver: &str, error: &Error) -> bool {
    parent_driver.eq_ignore_ascii_case(COMPOSITE_DRIVER)
        && match error {
            Error::WrongDriver { .. } => true,
            Error::Open(error) => matches!(error.kind(), ErrorKind::NotFound | ErrorKind::Other),
            _ => false,
        }
}

const FIXED_REASON: &str = "the interface of this mode";
/// Why the first interface of a single-function device is used.
const WHOLE_REASON: &str = "the first interface of the device";
/// Why an interface is tried as the diagnostic channel.
const DIAGNOSTIC_REASON: &str = "a vendor-specific interface, as the diagnostic channel";

/// Environment variable that names the interface to use for the care
/// connectivity protocol of a running phone, instead of the one this crate
/// would choose. It is there to find out which interface a phone answers on
/// while the choice is not proven on many phones.
pub const CARE_INTERFACE_VARIABLE: &str = "WPI_CARE_INTERFACE";
/// Why the interface of [`CARE_INTERFACE_VARIABLE`] is used.
const FORCED_REASON: &str = "set with WPI_CARE_INTERFACE";

/// The interface number in [`CARE_INTERFACE_VARIABLE`], if it holds one.
fn forced_care_interface() -> Option<u8> {
    parse_forced_interface(std::env::var(CARE_INTERFACE_VARIABLE).ok().as_deref())
}

fn parse_forced_interface(value: Option<&str>) -> Option<u8> {
    value?.trim().parse().ok()
}

/// One endpoint of an interface, for a diagnostic listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointSummary {
    /// Endpoint address; bit 7 set for an endpoint towards the host.
    pub address: u8,
    /// Whether data flows towards the host.
    pub input: bool,
    /// `control`, `isochronous`, `bulk` or `interrupt`.
    pub transfer_type: &'static str,
    /// Largest packet of the endpoint, in bytes.
    pub max_packet_size: usize,
}

/// One interface of the active configuration, for a diagnostic listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceDetails {
    /// Number, class codes and the name the system reports.
    pub summary: InterfaceSummary,
    /// The endpoints of its first alternate setting.
    pub endpoints: Vec<EndpointSummary>,
    /// Its compatible ID from the Microsoft OS descriptors, if it could be read.
    pub compat_id: Option<String>,
    /// Its device interface GUIDs from the Microsoft OS descriptors, if they
    /// could be read.
    pub guids: Vec<String>,
}

/// What a device consists of and which interface this crate would use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceDetails {
    /// The interfaces of the active configuration.
    pub interfaces: Vec<InterfaceDetails>,
    /// The interface that would be tried first for the mode of the device,
    /// and why. `None` for a device that is not a phone in a mode this tool
    /// knows, or one with no fitting interface.
    pub chosen: Option<(u8, String)>,
}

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
    /// When it was plugged in or came back, as read when it was listed.
    #[cfg(windows)]
    arrival: Option<u64>,
    /// The USB-C socket of the Mac that it hangs on, as read when it was
    /// listed.
    #[cfg(target_os = "macos")]
    connector: Option<u32>,
}

/// The name of a socket. Where the system tells which socket of the computer
/// the first port belongs to, the number of that socket stands in its place:
/// a Mac has one port for the USB 2 side of a socket and one for the USB 3
/// side, and a phone can come back on the other one.
fn socket_name(bus: &str, ports: &[u8], connector: Option<u32>) -> String {
    let mut ports: Vec<String> = ports.iter().map(u8::to_string).collect();
    if let (Some(first), Some(connector)) = (ports.first_mut(), connector) {
        *first = format!("c{connector}");
    }
    format!("{bus}:{}", ports.join("."))
}

/// Every USB device that is plugged in, phone or not.
pub fn list_devices() -> Result<Vec<PhoneDevice>, Error> {
    Ok(nusb::list_devices()
        .wait()
        .map_err(Error::List)?
        .map(|info| PhoneDevice {
            profile: profile(info.vendor_id(), info.product_id()),
            #[cfg(windows)]
            arrival: crate::arrival::last_arrival(info.instance_id()),
            #[cfg(target_os = "macos")]
            connector: crate::connector::number(info.location_id()),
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
        #[cfg(target_os = "macos")]
        let connector = self.connector;
        #[cfg(not(target_os = "macos"))]
        let connector = None;
        socket_name(self.info.bus_id(), self.info.port_chain(), connector)
    }

    /// A name for this connection of the device. It differs between two
    /// devices that are plugged in at the same time. A phone that reconnects
    /// may get the same name again, so a caller that waits for a restart has
    /// to see the phone gone first.
    pub fn connection_id(&self) -> String {
        let id = format!("{:?}/{}", self.info.id(), self.info.device_address());
        // Windows gives a phone that restarted in the same socket the same
        // two again, and the gap can be shorter than the time between looks.
        #[cfg(windows)]
        let id = format!("{id}/{}", self.arrival.unwrap_or_default());
        id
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
        self.connection_id() == other.connection_id()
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
    ///
    /// On Windows a phone that just arrived with several interfaces is tried
    /// again for a few seconds while their drivers are loaded: a Lumia 640
    /// that started Windows after its unlock was opened in that moment, and
    /// the finished unlock was reported as failed.
    pub fn open_with(
        &self,
        interface: InterfaceChoice,
        pipes: PipeChoice,
    ) -> Result<Connection, Error> {
        #[cfg(windows)]
        {
            let started = std::time::Instant::now();
            loop {
                match self.open_once(interface, pipes) {
                    Err(error)
                        if started.elapsed() < FUNCTION_DRIVERS_LIMIT
                            && drivers_may_still_load(
                                &self.driver().unwrap_or_default(),
                                &error,
                            ) =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                    result => return result,
                }
            }
        }
        // A phone opened right as it comes back (the switch to mass storage
        // mode of an unlock, the restart after a flash) is refused for a moment.
        #[cfg(not(windows))]
        {
            let started = std::time::Instant::now();
            loop {
                match self.open_once(interface, pipes) {
                    Err(error)
                        if started.elapsed() < SETUP_LIMIT && system_may_still_set_up(&error) =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    result => return result,
                }
            }
        }
    }

    fn open_once(
        &self,
        interface: InterfaceChoice,
        pipes: PipeChoice,
    ) -> Result<Connection, Error> {
        #[cfg(windows)]
        if let Some(connection) = self.open_serial_port()? {
            return Ok(connection);
        }

        let device = self.info.open().wait().map_err(open_failure)?;
        let (interface, reason) = self.claim(&device, interface, pipes)?;
        let connection = BulkConnection::open(interface, pipes)?;
        let description = connection.describe(self.vendor_id(), self.product_id(), reason);
        Ok(Connection::new(Box::new(connection), description))
    }

    /// Reads what the device consists of: the interfaces of its active
    /// configuration with their endpoints, the Microsoft OS descriptors
    /// where the system lets them be read (not on Windows), and which
    /// interface would be used for the mode of the device.
    ///
    /// The device is opened to read its descriptors. No interface is claimed
    /// and nothing goes over a bulk pipe.
    pub fn details(&self) -> Result<DeviceDetails, Error> {
        let device = self.info.open().wait().map_err(open_failure)?;
        let numbers: Vec<u8> = device
            .active_configuration()
            .map(|configuration| {
                configuration
                    .interfaces()
                    .map(|interface| interface.interface_number())
                    .collect()
            })
            .unwrap_or_default();
        let descriptors = msos::read(&device, &numbers);
        let names = self.interfaces();

        let mut interfaces = Vec::new();
        if let Ok(configuration) = device.active_configuration() {
            for group in configuration.interfaces() {
                let number = group.interface_number();
                let setting = group.first_alt_setting();
                interfaces.push(InterfaceDetails {
                    summary: InterfaceSummary {
                        number,
                        class: setting.class(),
                        subclass: setting.subclass(),
                        protocol: setting.protocol(),
                        name: names
                            .iter()
                            .find(|known| known.number == number)
                            .and_then(|known| known.name.clone()),
                    },
                    endpoints: setting
                        .endpoints()
                        .map(|endpoint| EndpointSummary {
                            address: endpoint.address(),
                            input: endpoint.direction() == Direction::In,
                            transfer_type: match endpoint.transfer_type() {
                                TransferType::Control => "control",
                                TransferType::Isochronous => "isochronous",
                                TransferType::Bulk => "bulk",
                                TransferType::Interrupt => "interrupt",
                            },
                            max_packet_size: endpoint.max_packet_size(),
                        })
                        .collect(),
                    compat_id: descriptors.compat_id(number).map(str::to_owned),
                    guids: descriptors.guids(number).to_vec(),
                });
            }
        }

        let chosen = self.profile.and_then(|profile| {
            let plan = if profile.mode == PhoneMode::MassStorage {
                diagnostic_plan(&device)
            } else {
                plan(&device, profile.interface, &descriptors)
            };
            plan.into_iter()
                .next()
                .map(|(number, reason)| (number, reason.to_owned()))
        });
        Ok(DeviceDetails { interfaces, chosen })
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
        let (interface, reason) = self
            .claim_first(&device, diagnostic_plan(&device), PipeChoice::First)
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
        let description = connection.describe(self.vendor_id(), self.product_id(), reason);
        Ok(Connection::new(Box::new(connection), description))
    }

    /// Takes the disk of a phone in mass storage mode away from the system
    /// before the phone restarts: ejects it on macOS, writes it out on Linux.
    /// Does nothing on Windows.
    pub fn release_disk(&self) -> Result<(), Error> {
        crate::eject::release_disk(&self.info)
    }

    /// Makes a phone in mass storage mode restart, if it has the patch of
    /// this tool: by ejecting its disk on Windows, by a USB request on other
    /// systems. `Ok` when the phone gave no answer, as it does when it
    /// restarts; the caller waits for it to leave.
    pub fn eject(&self) -> Result<(), Error> {
        if self.mode() != Some(PhoneMode::MassStorage) {
            return Err(Error::NothingToOpen);
        }
        crate::eject::eject(&self.info)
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

    /// Claims the interface of `choice`, and says why it is that one.
    fn claim(
        &self,
        device: &Device,
        choice: InterfaceChoice,
        pipes: PipeChoice,
    ) -> Result<(Interface, &'static str), Error> {
        match choice {
            InterfaceChoice::Whole | InterfaceChoice::Number(_) => {
                let (number, reason) = plan(device, choice, &OsDescriptors::default())
                    .into_iter()
                    .next()
                    .unwrap_or((0, WHOLE_REASON));
                Ok((self.claim_number(device, number)?, reason))
            }
            InterfaceChoice::Care => {
                // Several interfaces of a running phone can be claimed on
                // every system (on Windows the phone asks for WinUSB on each
                // of its vendor-specific interfaces), and only one of them
                // answers. The OS descriptors tell which, where they can be
                // read; they are only asked for when there is a choice.
                let mut candidates = plan(device, choice, &OsDescriptors::default());
                if candidates.len() > 1 {
                    let numbers: Vec<u8> = candidates.iter().map(|(number, _)| *number).collect();
                    let descriptors = msos::read(device, &numbers);
                    if descriptors != OsDescriptors::default() {
                        candidates = plan(device, choice, &descriptors);
                    }
                }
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
        candidates: Vec<(u8, &'static str)>,
        pipes: PipeChoice,
    ) -> Result<(Interface, &'static str), Error> {
        let mut last_error = Error::NoInterface("the protocol");
        for (number, reason) in candidates {
            match self.claim_number(device, number) {
                Ok(interface) if choose_pipes(&interface, pipes).is_some() => {
                    return Ok((interface, reason));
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

/// What is known about the interfaces of the active configuration, with the
/// OS descriptors that could be read.
fn interface_facts(device: &Device, descriptors: &OsDescriptors) -> Vec<InterfaceFacts> {
    let Ok(configuration) = device.active_configuration() else {
        return Vec::new();
    };
    configuration
        .interfaces()
        .map(|group| {
            let number = group.interface_number();
            let setting = group.first_alt_setting();
            let bulk = |direction| {
                setting.endpoints().any(|endpoint| {
                    endpoint.transfer_type() == TransferType::Bulk
                        && endpoint.direction() == direction
                })
            };
            InterfaceFacts {
                number,
                class: setting.class(),
                bulk_in: bulk(Direction::In),
                bulk_out: bulk(Direction::Out),
                compat_id: descriptors.compat_id(number).map(str::to_owned),
                guids: descriptors.guids(number).to_vec(),
            }
        })
        .collect()
}

/// The interfaces to try for `choice`, in order, each with the reason.
fn plan(
    device: &Device,
    choice: InterfaceChoice,
    descriptors: &OsDescriptors,
) -> Vec<(u8, &'static str)> {
    match choice {
        InterfaceChoice::Whole => {
            let first = interface_facts(device, descriptors)
                .iter()
                .map(|interface| interface.number)
                .min()
                .unwrap_or(0);
            vec![(first, WHOLE_REASON)]
        }
        InterfaceChoice::Number(number) => vec![(number, FIXED_REASON)],
        InterfaceChoice::Care => match forced_care_interface() {
            Some(number) => vec![(number, FORCED_REASON)],
            None => care_candidates(&interface_facts(device, descriptors))
                .into_iter()
                .map(|(number, reason)| (number, reason.text()))
                .collect(),
        },
    }
}

/// The interfaces to try as the diagnostic channel of a phone in mass
/// storage mode.
fn diagnostic_plan(device: &Device) -> Vec<(u8, &'static str)> {
    crate::diagnostic::diagnostic_interfaces(
        interface_facts(device, &OsDescriptors::default())
            .iter()
            .map(|interface| (interface.number, interface.class)),
    )
    .into_iter()
    .map(|number| (number, DIAGNOSTIC_REASON))
    .collect()
}

pub(crate) fn open_failure(error: nusb::Error) -> Error {
    match error.kind() {
        ErrorKind::PermissionDenied => Error::PermissionDenied,
        _ => Error::Open(error),
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_forced_interface, socket_name};

    /// A Lumia 950 on a Mac: port 2 of its bus in Windows, with USB 3, and
    /// port 1 in the boot manager and in flash mode, with USB 2.
    #[test]
    fn both_sides_of_a_usb_c_socket_have_one_name() {
        assert_eq!(socket_name("01", &[2], Some(2)), "01:c2");
        assert_eq!(socket_name("01", &[1], Some(2)), "01:c2");
        assert_eq!(socket_name("00", &[2, 3], Some(1)), "00:c1.3");
        // A port that the system tells nothing about keeps its number, and
        // is never taken for a socket with that number.
        assert_eq!(socket_name("01", &[2], None), "01:2");
        assert_eq!(socket_name("001", &[2, 3], None), "001:2.3");
    }

    #[test]
    fn the_forced_interface_is_a_plain_number() {
        assert_eq!(parse_forced_interface(None), None);
        assert_eq!(parse_forced_interface(Some("")), None);
        assert_eq!(parse_forced_interface(Some("3")), Some(3));
        assert_eq!(parse_forced_interface(Some(" 2\n")), Some(2));
        assert_eq!(parse_forced_interface(Some("three")), None);
        assert_eq!(parse_forced_interface(Some("-1")), None);
        assert_eq!(parse_forced_interface(Some("256")), None);
    }

    /// A Lumia that starts Windows is a composite device. Its interfaces get
    /// their drivers a moment after it is on the bus: an opening that fails
    /// with the wrong driver then is tried again. A device that has one
    /// driver for the whole of it has it from the start.
    #[cfg(windows)]
    #[test]
    fn only_a_composite_device_is_waited_for() {
        use super::drivers_may_still_load;
        use crate::Error;

        let wrong = Error::WrongDriver {
            driver: "usbccgp".to_owned(),
        };
        assert!(drivers_may_still_load("usbccgp", &wrong));
        assert!(drivers_may_still_load("USBCCGP", &wrong));
        assert!(!drivers_may_still_load("usbser", &wrong));
        assert!(!drivers_may_still_load("", &wrong));
        assert!(!drivers_may_still_load("usbccgp", &Error::PermissionDenied));
        assert!(!drivers_may_still_load("usbccgp", &Error::NothingToOpen));
    }
}
