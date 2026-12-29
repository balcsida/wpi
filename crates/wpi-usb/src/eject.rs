//! Ejects the disk of a phone in mass storage mode, which makes a phone with
//! the patch of this tool restart.
//!
//! The mass storage mode of the phone itself (045E:9006) has only a disk, no
//! diagnostic channel. The patch reacts to the one command a system does not
//! send on its own: START STOP UNIT with LoEj set and Start not. A phone that
//! restarts gives no answer; one without the patch answers and stays.
//!
//! This is the only module of the crate that may use `unsafe`: no safe
//! interface sends a SCSI command. A pointer that a call gets points into a
//! local value that lives until the call returns, and its size is the size
//! given.

#![allow(unsafe_code)]

use nusb::DeviceInfo;

use crate::Error;

/// START STOP UNIT that ejects.
#[cfg(any(target_os = "linux", windows))]
const EJECT: [u8; 6] = [0x1B, 0, 0, 0, 0x02, 0];

/// How long the system waits for the answer, in seconds.
#[cfg(any(target_os = "linux", windows))]
const ANSWER_LIMIT: u32 = 10;

/// Ejects the disk of `phone` after writing out what the system still holds
/// for it. `Ok` when no answer came: the phone restarts.
pub(crate) fn eject(phone: &DeviceInfo) -> Result<(), Error> {
    match system::eject(phone) {
        Ok(true) => Err(Error::EjectIgnored),
        Ok(false) => Ok(()),
        Err(error) => Err(Error::Eject(error)),
    }
}

/// The disk among the entries of `block` (`/sys/block`) that belongs to the
/// USB device at `phone`. Each entry is a link into the tree of devices.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn disk_below(
    block: &std::path::Path,
    phone: &std::path::Path,
) -> std::io::Result<Option<std::ffi::OsString>> {
    for entry in std::fs::read_dir(block)? {
        let entry = entry?;
        if entry
            .path()
            .canonicalize()
            .is_ok_and(|disk| disk.starts_with(phone))
        {
            return Ok(Some(entry.file_name()));
        }
    }
    Ok(None)
}

#[cfg(target_os = "linux")]
mod system {
    use std::ffi::c_void;
    use std::fs::File;
    use std::path::Path;
    use std::{io, ptr};

    use nusb::DeviceInfo;
    use rustix::ioctl::{Updater, ioctl};

    use super::{ANSWER_LIMIT, EJECT, disk_below};

    /// `SG_IO` of `<scsi/sg.h>`.
    const SG_IO: rustix::ioctl::Opcode = 0x2285;
    const SG_DXFER_NONE: i32 = -1;

    /// `struct sg_io_hdr` of `<scsi/sg.h>`.
    #[repr(C)]
    struct SgIoHeader {
        interface_id: i32,
        dxfer_direction: i32,
        cmd_len: u8,
        mx_sb_len: u8,
        iovec_count: u16,
        dxfer_len: u32,
        dxferp: *mut c_void,
        cmdp: *const u8,
        sbp: *mut u8,
        timeout: u32,
        flags: u32,
        pack_id: i32,
        usr_ptr: *mut c_void,
        status: u8,
        masked_status: u8,
        msg_status: u8,
        sb_len_wr: u8,
        host_status: u16,
        driver_status: u16,
        resid: i32,
        duration: u32,
        info: u32,
    }
    #[cfg(target_pointer_width = "64")]
    const _: () = assert!(
        size_of::<SgIoHeader>() == 88 && std::mem::offset_of!(SgIoHeader, host_status) == 68
    );

    /// Whether the phone answered.
    pub(super) fn eject(phone: &DeviceInfo) -> io::Result<bool> {
        let name = disk_below(Path::new("/sys/block"), phone.sysfs_path())?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Linux lists no disk for it"))?;
        // Only an open for writing may send the command without being root.
        let disk = File::options()
            .read(true)
            .write(true)
            .open(Path::new("/dev").join(name))?;
        // Also what a mounted partition of the disk still holds.
        rustix::fs::sync();

        let mut header = SgIoHeader {
            interface_id: 'S' as i32,
            dxfer_direction: SG_DXFER_NONE,
            cmd_len: EJECT.len() as u8,
            mx_sb_len: 0,
            iovec_count: 0,
            dxfer_len: 0,
            dxferp: ptr::null_mut(),
            cmdp: EJECT.as_ptr(),
            sbp: ptr::null_mut(),
            timeout: ANSWER_LIMIT * 1000,
            flags: 0,
            pack_id: 0,
            usr_ptr: ptr::null_mut(),
            status: 0,
            masked_status: 0,
            msg_status: 0,
            sb_len_wr: 0,
            host_status: 0,
            driver_status: 0,
            resid: 0,
            duration: 0,
            info: 0,
        };
        // SAFETY: SG_IO reads and writes one `sg_io_hdr`, which this is, and
        // reads the command it points to. It has no data and no sense buffer.
        unsafe { ioctl(&disk, Updater::<SG_IO, _>::new(&mut header)) }?;
        // Anything but 0 says that the command did not get to its end.
        Ok(header.host_status == 0)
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
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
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

    use super::{ANSWER_LIMIT, EJECT};

    /// Whether the phone answered.
    pub(super) fn eject(phone: &DeviceInfo) -> io::Result<bool> {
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
                TimeOutValue: ANSWER_LIMIT,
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
        Ok(true)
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
    /// that cannot be done, so that the phone is not restarted.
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
            // SAFETY: `search` is open, and the size is that of the buffer.
            if result.is_err()
                || unsafe { FindNextVolumeW(search, name.as_mut_ptr(), name.len() as u32) } == 0
            {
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

#[cfg(not(any(target_os = "linux", windows)))]
mod system {
    use std::io;

    use nusb::DeviceInfo;

    /// The disk driver of macOS sends the command with LoEj only to a disk
    /// that says its medium can be removed. This one does not say so, and
    /// `diskutil eject` only stops it.
    pub(super) fn eject(_: &DeviceInfo) -> io::Result<bool> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this system cannot send the command to a disk that is not removable",
        ))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::disk_below;

    #[test]
    fn the_disk_is_the_one_below_the_phone() {
        let root = std::env::temp_dir().join(format!("wpi-usb-eject-{}", std::process::id()));
        let devices = root.join("devices/usb1");
        // Ports 1-1 and 1-10: the start of the name alone does not decide.
        for (port, disk) in [("1-10", "sda"), ("1-1", "sdb")] {
            let target = devices
                .join(port)
                .join("1:1.0/host0/target0/block")
                .join(disk);
            fs::create_dir_all(&target).unwrap();
            fs::create_dir_all(root.join("block")).unwrap();
            symlink(&target, root.join("block").join(disk)).unwrap();
        }
        fs::create_dir_all(devices.join("1-2")).unwrap();
        let devices = devices.canonicalize().unwrap();
        let find = |port: &str| disk_below(&root.join("block"), &devices.join(port)).unwrap();
        let found = [find("1-1"), find("1-10"), find("1-2")];
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, [Some("sdb".into()), Some("sda".into()), None]);
    }
}
