//! When Windows saw a device arrive on the bus.
//!
//! A phone that restarts comes back under the same device node and often with
//! the same address, also when its USB IDs stay the same (the boot manager and
//! flash mode share them). The time of its arrival is what differs.

// The two calls below have no safe wrapper in the crates used here.
#![allow(unsafe_code)]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
};
use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_LastArrivalDate, DEVPROP_TYPE_FILETIME,
};

/// The time at which the device last arrived, in units of 100 ns. `None` when
/// it is not plugged in or Windows does not tell.
pub(crate) fn last_arrival(instance_id: &OsStr) -> Option<u64> {
    let id: Vec<u16> = instance_id.encode_wide().chain([0]).collect();
    let mut node = 0;
    // SAFETY: `id` ends with a zero and both pointers are valid for the call.
    let found = unsafe { CM_Locate_DevNodeW(&mut node, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) };
    if found != CR_SUCCESS {
        return None;
    }
    let mut time = [0u8; 8];
    let mut size = time.len() as u32;
    let mut kind = 0;
    // SAFETY: `size` is the length of `time`, and every pointer is valid for
    // the call.
    let read = unsafe {
        CM_Get_DevNode_PropertyW(
            node,
            &DEVPKEY_Device_LastArrivalDate,
            &mut kind,
            time.as_mut_ptr(),
            &mut size,
            0,
        )
    };
    (read == CR_SUCCESS && kind == DEVPROP_TYPE_FILETIME).then(|| u64::from_ne_bytes(time))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugged_in_device_keeps_its_arrival_time() {
        assert_eq!(
            last_arrival(OsStr::new("USB\\VID_0000&PID_0000\\none")),
            None
        );
        // A build machine may have no USB device; then only the above is checked.
        for device in nusb::MaybeFuture::wait(nusb::list_devices()).unwrap() {
            let first = last_arrival(device.instance_id());
            assert!(first.is_some_and(|time| time > 0), "{device:?}");
            assert_eq!(first, last_arrival(device.instance_id()));
        }
    }
}
