//! The volumes of a disk. Windows mounts those of a phone by itself.

// The calls below have no safe wrapper in the crates used here.
#![allow(unsafe_code)]

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{FindFirstVolumeW, FindNextVolumeW, FindVolumeClose};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{IOCTL_STORAGE_GET_DEVICE_NUMBER, STORAGE_DEVICE_NUMBER};

/// A volume of a disk.
#[derive(Debug)]
pub struct Volume {
    /// Opens the volume. With a backslash at the end it would be the root folder.
    path: String,
}

/// The volumes of `disk`, an open physical drive. A volume that does not tell
/// its disk is not one of a phone: a drive without a medium and a volume on
/// several disks have no number.
pub fn volumes_of(disk: &File) -> io::Result<Vec<Volume>> {
    let number = device_number(disk)?;
    let mut found = Vec::new();
    let mut name = [0u16; 64];
    // SAFETY: the size is that of the buffer.
    let search = unsafe { FindFirstVolumeW(name.as_mut_ptr(), name.len() as u32) };
    if search == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let result = loop {
        let path = until_zero(&name).to_string_lossy().into_owned();
        let path = path.trim_end_matches('\\').to_owned();
        // Without any access right a volume of another disk is only asked
        // for its number.
        let is_ours = File::options()
            .access_mode(0)
            .open(&path)
            .and_then(|volume| device_number(&volume))
            .is_ok_and(|other| other == number);
        if is_ours {
            found.push(Volume { path });
        }
        // SAFETY: `search` is open, and the size is that of the buffer.
        if unsafe { FindNextVolumeW(search, name.as_mut_ptr(), name.len() as u32) } == 0 {
            let error = io::Error::last_os_error();
            break if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                Ok(found)
            } else {
                Err(error)
            };
        }
    };
    // SAFETY: `search` is open and not used after this.
    unsafe { FindVolumeClose(search) };
    result
}

impl Volume {
    /// Writes out what Windows still holds for the volume.
    pub fn write_out(&self) -> io::Result<()> {
        self.open()?.sync_all()
    }

    fn open(&self) -> io::Result<File> {
        File::options().read(true).write(true).open(&self.path)
    }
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

pub(crate) fn until_zero(text: &[u16]) -> OsString {
    OsString::from_wide(text.split(|unit| *unit == 0).next().unwrap_or_default())
}
