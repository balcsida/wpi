//! Makes a phone with the patch of this tool leave mass storage mode.
//!
//! The mass storage mode of the phone itself (045E:9006) has only a disk, no
//! diagnostic channel. The patch reacts to two things that no system sends on
//! its own, and restarts the phone without an answer. A phone without the
//! patch answers both and stays.
//!
//! - A vendor request on the control pipe. It needs no driver and no right to
//!   the disk. This is what Linux and macOS send.
//! - The SCSI command START STOP UNIT with LoEj set and Start not. Windows
//!   gets this one, because it lets no program send a request to a device
//!   that has the driver of a disk. (macOS could not send it: its driver
//!   ejects only disks that say they are removable, which this one does not.)
//!
//! This is the only module of the crate that may use `unsafe`: no safe
//! interface sends a SCSI command or tells the disk of a USB device. A
//! pointer that a call gets points into a local value that lives until the
//! call returns, and its size is the size given.

#![allow(unsafe_code)]

use std::time::Duration;

use nusb::DeviceInfo;

use crate::Error;

/// How long the system waits for the answer.
const ANSWER_LIMIT: Duration = Duration::from_secs(10);

/// Asks `phone` to restart after writing out what the system still holds for
/// its disk. `Ok` when no answer came: the phone restarts.
#[cfg(windows)]
pub(crate) fn eject(phone: &DeviceInfo) -> Result<(), Error> {
    match system::eject(phone) {
        Ok(()) => Err(Error::EjectIgnored),
        // Windows reports a phone that left during the command as a failure.
        Err(error) => Err(Error::Eject(error)),
    }
}

/// Asks `phone` to restart after writing out what the system still holds for
/// its disk. `Ok` when no answer came: the phone restarts.
#[cfg(not(windows))]
pub(crate) fn eject(phone: &DeviceInfo) -> Result<(), Error> {
    use nusb::MaybeFuture;
    use nusb::transfer::{ControlOut, ControlType, Recipient};

    let device = phone.open().wait().map_err(crate::device::open_failure)?;
    system::write_out(phone).map_err(Error::Eject)?;
    // On the wire this starts with "@WPI", which the patch compares.
    let request = ControlOut {
        control_type: ControlType::Vendor,
        recipient: Recipient::Device,
        request: b'W',
        value: u16::from_le_bytes(*b"PI"),
        index: 0,
        data: &[],
    };
    judge(device.control_out(request, ANSWER_LIMIT).wait())
}

/// What the end of the request says: `Ok` when the phone did not answer.
#[cfg(not(windows))]
fn judge(end: Result<(), nusb::transfer::TransferError>) -> Result<(), Error> {
    use nusb::transfer::TransferError;

    match end {
        Ok(()) | Err(TransferError::Stall) => Err(Error::EjectIgnored),
        Err(TransferError::Disconnected | TransferError::Cancelled | TransferError::Fault) => {
            Ok(())
        }
        Err(error) => Err(Error::Eject(error.into())),
    }
}

#[cfg(target_os = "linux")]
mod system {
    /// Writes out every disk, also what a mounted partition still holds.
    pub(super) fn write_out(_: &nusb::DeviceInfo) -> std::io::Result<()> {
        rustix::fs::sync();
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::io;
    use std::process::Command;

    use core_foundation::base::{CFType, TCFType};
    use core_foundation::string::CFString;
    use io_kit_sys::keys::kIOServicePlane;
    use io_kit_sys::{
        IOObjectRelease, IORegistryEntryIDMatching, IORegistryEntrySearchCFProperty,
        IOServiceGetMatchingService, kIOMasterPortDefault, kIORegistryIterateRecursively,
    };

    /// Unmounts the volumes of the disk of `phone`: `sync` of macOS does not
    /// wait until all is written. Without a disk (the user may have ejected
    /// it) nothing is mounted.
    pub(super) fn write_out(phone: &nusb::DeviceInfo) -> io::Result<()> {
        let Some(disk) = disk_name(phone.registry_entry_id()) else {
            return Ok(());
        };
        let output = Command::new("diskutil")
            .args(["unmountDisk", &disk])
            .output()?;
        if output.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        Err(io::Error::other(said.trim().to_owned()))
    }

    /// The name of the disk below this entry of the I/O registry, such as
    /// `disk4`. The whole disk comes before its partitions.
    fn disk_name(entry: u64) -> Option<String> {
        let key = CFString::from_static_string("BSD Name");
        // SAFETY: the matching call takes over the dictionary. The property is
        // a new reference, which `CFType` releases.
        let name = unsafe {
            let service =
                IOServiceGetMatchingService(kIOMasterPortDefault, IORegistryEntryIDMatching(entry));
            if service == 0 {
                return None;
            }
            let name = IORegistryEntrySearchCFProperty(
                service,
                kIOServicePlane,
                key.as_concrete_TypeRef(),
                std::ptr::null(),
                kIORegistryIterateRecursively,
            );
            IOObjectRelease(service);
            if name.is_null() {
                return None;
            }
            CFType::wrap_under_create_rule(name)
        };
        name.downcast::<CFString>().map(|name| name.to_string())
    }
}

#[cfg(windows)]
mod system {
    use std::ffi::{OsStr, OsString};
    use std::fs::File;
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::ptr;

    use nusb::DeviceInfo;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Child, CM_Get_Device_IDW,
        CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW,
        CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CONFIGRET, CR_SUCCESS, MAX_DEVICE_ID_LEN,
    };
    use windows_sys::Win32::Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        FindFirstVolumeW, FindNextVolumeW, FindVolumeClose,
    };
    use windows_sys::Win32::Storage::IscsiDisc::{
        IOCTL_SCSI_PASS_THROUGH, SCSI_IOCTL_DATA_UNSPECIFIED, SCSI_PASS_THROUGH,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        GUID_DEVINTERFACE_DISK, IOCTL_STORAGE_GET_DEVICE_NUMBER, STORAGE_DEVICE_NUMBER,
    };

    /// START STOP UNIT that ejects.
    const EJECT: [u8; 6] = [0x1B, 0, 0, 0, 0x02, 0];

    /// Ejects the disk of `phone`, after writing out what Windows still holds
    /// for it. `Ok` when the phone answered, which one that restarts does not.
    pub(super) fn eject(phone: &DeviceInfo) -> io::Result<()> {
        let disk = File::options()
            .read(true)
            .write(true)
            .open(disk_path(phone.instance_id())?)?;
        write_out_volumes(&disk)?;

        #[repr(C)]
        struct WithSense {
            command: SCSI_PASS_THROUGH,
            sense: [u8; 32],
        }
        let mut request = WithSense {
            command: SCSI_PASS_THROUGH {
                Length: size_of::<SCSI_PASS_THROUGH>() as u16,
                CdbLength: EJECT.len() as u8,
                SenseInfoLength: 32,
                DataIn: SCSI_IOCTL_DATA_UNSPECIFIED as u8,
                TimeOutValue: super::ANSWER_LIMIT.as_secs() as u32,
                SenseInfoOffset: std::mem::offset_of!(WithSense, sense) as u32,
                ..Default::default()
            },
            sense: [0; 32],
        };
        request.command.Cdb[..EJECT.len()].copy_from_slice(&EJECT);
        let size = size_of::<WithSense>() as u32;
        let data = ptr::from_mut(&mut request).cast();
        let mut returned = 0;
        // SAFETY: both buffers are `request`, of the size given.
        let done = unsafe {
            DeviceIoControl(
                disk.as_raw_handle(),
                IOCTL_SCSI_PASS_THROUGH,
                data,
                size,
                data,
                size,
                &mut returned,
                ptr::null_mut(),
            )
        };
        // Windows reports a phone that left during the command as a failure.
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// The path that opens the disk of the USB device `phone`: the disk is
    /// the child of the device.
    fn disk_path(phone: &OsStr) -> io::Result<OsString> {
        let phone: Vec<u16> = phone.encode_wide().chain([0]).collect();
        let (mut parent, mut child) = (0, 0);
        let mut id = [0u16; MAX_DEVICE_ID_LEN as usize + 1];
        let mut length = 0;
        // SAFETY: the texts end with 0, and the sizes are those of the buffers.
        unsafe {
            check(CM_Locate_DevNodeW(
                &mut parent,
                phone.as_ptr(),
                CM_LOCATE_DEVNODE_NORMAL,
            ))?;
            check(CM_Get_Child(&mut child, parent, 0))?;
            check(CM_Get_Device_IDW(
                child,
                id.as_mut_ptr(),
                id.len() as u32,
                0,
            ))?;
            check(CM_Get_Device_Interface_List_SizeW(
                &mut length,
                &GUID_DEVINTERFACE_DISK,
                id.as_ptr(),
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            ))?;
        }
        let mut paths = vec![0u16; length as usize];
        // SAFETY: as above.
        unsafe {
            check(CM_Get_Device_Interface_ListW(
                &GUID_DEVINTERFACE_DISK,
                id.as_ptr(),
                paths.as_mut_ptr(),
                length,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            ))?;
        }
        let path = until_zero(&paths);
        if path.is_empty() {
            return Err(no_disk());
        }
        Ok(path)
    }

    fn check(result: CONFIGRET) -> io::Result<()> {
        if result == CR_SUCCESS {
            Ok(())
        } else {
            Err(no_disk())
        }
    }

    fn no_disk() -> io::Error {
        io::Error::new(io::ErrorKind::NotFound, "Windows lists no disk for it")
    }

    fn until_zero(text: &[u16]) -> OsString {
        OsString::from_wide(text.split(|unit| *unit == 0).next().unwrap_or_default())
    }

    /// Writes out the mounted volumes of `disk`: the patches go through them,
    /// and the restart does not wait for the cache of Windows. Fails when
    /// that cannot be done, so that the phone is not restarted. A volume that
    /// does not tell its disk is not one of the phone: a drive without a
    /// medium and a volume on several disks have no number.
    fn write_out_volumes(disk: &File) -> io::Result<()> {
        let number = device_number(disk)?;
        let mut name = [0u16; 64];
        // SAFETY: the size is that of the buffer.
        let search = unsafe { FindFirstVolumeW(name.as_mut_ptr(), name.len() as u32) };
        if search == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut result = Ok(());
        loop {
            let name_text = until_zero(&name);
            // With the backslash at the end it is the root folder.
            let volume = name_text.to_string_lossy();
            let volume = volume.trim_end_matches('\\');
            // Without any access right a volume of another disk is only asked
            // for its number.
            let is_ours = File::options()
                .access_mode(0)
                .open(volume)
                .and_then(|volume| device_number(&volume))
                .is_ok_and(|other| other == number);
            if is_ours {
                result = File::options()
                    .read(true)
                    .write(true)
                    .open(volume)
                    .and_then(|volume| volume.sync_all());
            }
            if result.is_err() {
                break;
            }
            // SAFETY: `search` is open, and the size is that of the buffer.
            if unsafe { FindNextVolumeW(search, name.as_mut_ptr(), name.len() as u32) } == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
                    result = Err(error);
                }
                break;
            }
        }
        // SAFETY: `search` is open and not used after this.
        unsafe { FindVolumeClose(search) };
        result
    }

    /// The type and the number that Windows gives the disk of `file`.
    fn device_number(file: &File) -> io::Result<(u32, u32)> {
        let mut number = STORAGE_DEVICE_NUMBER::default();
        let mut returned = 0;
        // SAFETY: the buffer is `number`, of the size given.
        let done = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                IOCTL_STORAGE_GET_DEVICE_NUMBER,
                ptr::null(),
                0,
                ptr::from_mut(&mut number).cast(),
                size_of::<STORAGE_DEVICE_NUMBER>() as u32,
                &mut returned,
                ptr::null_mut(),
            )
        };
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((number.DeviceType, number.DeviceNumber))
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use nusb::transfer::TransferError;

    use super::judge;
    use crate::Error;

    #[test]
    fn a_phone_that_answers_does_not_restart() {
        for answer in [Ok(()), Err(TransferError::Stall)] {
            assert!(matches!(judge(answer), Err(Error::EjectIgnored)));
        }
        for silence in [TransferError::Disconnected, TransferError::Cancelled] {
            assert!(judge(Err(silence)).is_ok());
        }
        let not_sent = judge(Err(TransferError::InvalidArgument));
        assert!(matches!(not_sent, Err(Error::Eject(_))));
    }
}
