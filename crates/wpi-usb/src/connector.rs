//! Which USB-C socket of a Mac a device hangs on.
//!
//! A Mac gives the USB 2 and the USB 3 side of one socket two port numbers.
//! A phone that speaks USB 3 in Windows and USB 2 in its boot loader (a
//! Lumia 950) so changes its place on the bus at every restart. The I/O
//! registry tells the socket that both sides belong to.
//!
//! The socket is read from the port, not from the device below it: the
//! entry of a device that has just arrived or is about to leave is not
//! found, and a phone would get another socket name for that moment.

// The calls below have no safe wrapper in the crates used here.
#![allow(unsafe_code)]

use core_foundation::base::{CFType, TCFType, kCFAllocatorDefault};
use core_foundation::data::CFData;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use io_kit_sys::{
    IOIteratorNext, IOObjectRelease, IORegistryEntryCreateCFProperty, IOServiceGetMatchingServices,
    kIOMasterPortDefault,
};

/// The bus and the port of its root hub in a location ID. The rest of it
/// are the ports of the hubs in between.
const ROOT_PORT: u32 = 0xFFF0_0000;

/// The number that macOS gives the USB-C socket of the root port that leads
/// to `location`, also when hubs are in between. `None` when macOS tells
/// none, which is so for the ports of a Mac that have no such number.
pub(crate) fn number(location: u32) -> Option<u32> {
    let key = CFString::from_static_string("usb-c-port-number");
    let place = CFDictionary::from_CFType_pairs(&[(
        CFString::from_static_string("locationID").as_CFType(),
        CFNumber::from(i64::from(location & ROOT_PORT)).as_CFType(),
    )]);
    let matching = CFDictionary::from_CFType_pairs(&[(
        CFString::from_static_string("IOPropertyMatch").as_CFType(),
        place.as_CFType(),
    )]);
    // SAFETY: the matching call takes over the dictionary, so it is not
    // released here. Every object of the iterator and the iterator itself
    // are released. The property is a new reference, which `CFType` releases.
    let number = unsafe {
        let mut found = None;
        let mut services = 0;
        let matching_ref = matching.as_concrete_TypeRef();
        std::mem::forget(matching);
        if IOServiceGetMatchingServices(kIOMasterPortDefault, matching_ref, &mut services) != 0 {
            return None;
        }
        // The port and the device in it have the same location; only the
        // port has the number.
        loop {
            let service = IOIteratorNext(services);
            if service == 0 {
                break;
            }
            let number = IORegistryEntryCreateCFProperty(
                service,
                key.as_concrete_TypeRef(),
                kCFAllocatorDefault,
                0,
            );
            IOObjectRelease(service);
            if !number.is_null() {
                found = Some(CFType::wrap_under_create_rule(number));
                break;
            }
        }
        IOObjectRelease(services);
        found?
    };
    let number = number.downcast::<CFData>()?;
    Some(u32::from_le_bytes(number.bytes().try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_without_a_port_has_no_socket() {
        assert_eq!(number(0xFFF0_0000), None);
    }

    /// The socket of a device does not depend on the device itself: any
    /// place below its root port gives the same one. A build machine may
    /// have no USB device; then only the above is checked.
    #[test]
    fn the_socket_comes_from_the_root_port() {
        for device in nusb::MaybeFuture::wait(nusb::list_devices()).unwrap() {
            let location = device.location_id();
            let socket = number(location);
            assert_eq!(number(location & ROOT_PORT), socket);
            assert_eq!(number(location | 0x000F_FFFF), socket);
        }
    }
}
