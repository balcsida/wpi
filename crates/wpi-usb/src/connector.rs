//! Which USB-C socket of a Mac a device hangs on.
//!
//! A Mac gives the USB 2 and the USB 3 side of one socket two port numbers.
//! A phone that speaks USB 3 in Windows and USB 2 in its boot loader (a
//! Lumia 950) so changes its place on the bus at every restart. The I/O
//! registry tells the socket that both sides belong to.

// The three calls below have no safe wrapper in the crates used here.
#![allow(unsafe_code)]

use core_foundation::base::{CFType, TCFType};
use core_foundation::data::CFData;
use core_foundation::string::CFString;
use io_kit_sys::keys::kIOServicePlane;
use io_kit_sys::{
    IOObjectRelease, IORegistryEntryIDMatching, IORegistryEntrySearchCFProperty,
    IOServiceGetMatchingService, kIOMasterPortDefault, kIORegistryIterateParents,
    kIORegistryIterateRecursively,
};

/// The number that macOS gives the USB-C socket above this entry of the I/O
/// registry, also when hubs are in between. `None` when macOS tells none,
/// which is so for the ports of a Mac that have no such number.
pub(crate) fn number(entry: u64) -> Option<u32> {
    let key = CFString::from_static_string("usb-c-port-number");
    // SAFETY: the matching call takes over the dictionary. The property is
    // a new reference, which `CFType` releases.
    let number = unsafe {
        let service =
            IOServiceGetMatchingService(kIOMasterPortDefault, IORegistryEntryIDMatching(entry));
        if service == 0 {
            return None;
        }
        let number = IORegistryEntrySearchCFProperty(
            service,
            kIOServicePlane,
            key.as_concrete_TypeRef(),
            std::ptr::null(),
            kIORegistryIterateRecursively | kIORegistryIterateParents,
        );
        IOObjectRelease(service);
        if number.is_null() {
            return None;
        }
        CFType::wrap_under_create_rule(number)
    };
    let number = number.downcast::<CFData>()?;
    Some(u32::from_le_bytes(number.bytes().try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_that_is_not_there_has_no_socket() {
        assert_eq!(number(u64::MAX), None);
    }
}
