//! The diagnostic channel of a phone in mass storage mode.
//!
//! There are two mass storage modes. That of the boot loader (an older phone
//! with an engineering SBL3) shows up as 05C6:9006. Next to its disk it has a
//! second function: a diagnostic port, a variant of the Qualcomm emergency
//! interface that the boot loader offers. The original tool sends two packets
//! there to make the phone restart (`MassStorage.Reboot`), through the serial
//! port that the Qualcomm driver gives that function on Windows, or through
//! WinUSB when another driver is bound (`QualcommSerial`).
//!
//! That of the phone itself shows up as 045E:9006 and has only the disk; see
//! [`PhoneDevice::eject`](crate::PhoneDevice::eject).
//!
//! What is chosen here, without opening anything, is kept apart so that it
//! can be tested without a phone: which serial port belongs to the phone,
//! and which interfaces of the USB device may be the diagnostic one.

use std::time::Duration;

/// The time limit of the original for writes on the port (`WriteTimeout`
/// of its serial port). It is used for the USB pipe as well, where the
/// original has none, so that a phone that has gone cannot hold the caller.
pub const DIAGNOSTIC_WRITE_LIMIT: Duration = Duration::from_millis(1000);

/// A serial port of a USB device, as the system lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortCandidate {
    /// The name to open it by, such as `COM7`.
    pub name: String,
    /// USB vendor ID of the device it belongs to.
    pub vendor_id: u16,
    /// USB product ID of the device it belongs to.
    pub product_id: u16,
    /// The serial number the system reports for it, if any.
    pub serial_number: Option<String>,
}

/// The serial port that is the diagnostic channel of the device with these
/// IDs: one of the ports of a device with the same vendor and product ID.
/// With several of them (more than one phone plugged in) the one with the
/// serial number of the device is taken; when that does not decide, none
/// is, rather than a port of another phone.
pub fn choose_port(
    candidates: &[PortCandidate],
    vendor_id: u16,
    product_id: u16,
    serial_number: Option<&str>,
) -> Option<String> {
    let fitting: Vec<&PortCandidate> = candidates
        .iter()
        .filter(|port| port.vendor_id == vendor_id && port.product_id == product_id)
        .collect();
    match fitting.as_slice() {
        [] => None,
        [only] => Some(only.name.clone()),
        several => {
            let wanted = serial_number.filter(|serial| !serial.is_empty())?;
            let mut same = several.iter().filter(|port| {
                port.serial_number
                    .as_deref()
                    .is_some_and(|serial| serial.eq_ignore_ascii_case(wanted))
            });
            match (same.next(), same.next()) {
                (Some(port), None) => Some(port.name.clone()),
                _ => None,
            }
        }
    }
}

/// The interfaces worth trying as the diagnostic channel, in order: those
/// of the vendor-specific class (0xFF), which is what the Qualcomm
/// interfaces are; the mass storage interface is not. `interfaces` are the
/// numbers and classes of the interfaces of the device.
pub fn diagnostic_interfaces(interfaces: impl IntoIterator<Item = (u8, u8)>) -> Vec<u8> {
    let mut numbers: Vec<u8> = Vec::new();
    for (number, class) in interfaces {
        if class == 0xFF && !numbers.contains(&number) {
            numbers.push(number);
        }
    }
    numbers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(name: &str, product_id: u16, serial: Option<&str>) -> PortCandidate {
        PortCandidate {
            name: name.to_owned(),
            vendor_id: 0x05C6,
            product_id,
            serial_number: serial.map(str::to_owned),
        }
    }

    #[test]
    fn the_port_of_the_phone_is_found_by_its_ids() {
        let ports = [
            port("COM3", 0x9008, None),
            port("COM7", 0x9006, Some("ABC")),
        ];
        assert_eq!(
            choose_port(&ports, 0x05C6, 0x9006, None).as_deref(),
            Some("COM7")
        );
        assert_eq!(choose_port(&ports, 0x045E, 0x9006, None), None);
        assert_eq!(choose_port(&[], 0x05C6, 0x9006, Some("ABC")), None);
    }

    #[test]
    fn with_two_phones_the_serial_number_decides() {
        let ports = [
            port("COM7", 0x9006, Some("abc")),
            port("COM8", 0x9006, Some("DEF")),
        ];
        assert_eq!(
            choose_port(&ports, 0x05C6, 0x9006, Some("ABC")).as_deref(),
            Some("COM7")
        );
        assert_eq!(
            choose_port(&ports, 0x05C6, 0x9006, Some("DEF")).as_deref(),
            Some("COM8")
        );
        // Without a way to tell them apart, no port is better than the
        // port of the other phone.
        assert_eq!(choose_port(&ports, 0x05C6, 0x9006, None), None);
        assert_eq!(choose_port(&ports, 0x05C6, 0x9006, Some("XYZ")), None);
        let twins = [
            port("COM7", 0x9006, Some("A")),
            port("COM8", 0x9006, Some("A")),
        ];
        assert_eq!(choose_port(&twins, 0x05C6, 0x9006, Some("A")), None);
    }

    #[test]
    fn only_vendor_specific_interfaces_are_tried() {
        assert_eq!(
            diagnostic_interfaces([(0, 0x08), (1, 0xFF), (2, 0xFF), (1, 0xFF)]),
            [1, 2]
        );
        assert!(diagnostic_interfaces([(0, 0x08)]).is_empty());
    }
}
