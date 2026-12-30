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
use windows_sys::Win32::Storage::FileSystem::{
    FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, IOCTL_STORAGE_GET_DEVICE_NUMBER,
    STORAGE_DEVICE_NUMBER, VOLUME_DISK_EXTENTS,
};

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
        // A volume of another disk is only asked for its number.
        let volume = Volume { path };
        if volume
            .open_to_ask()
            .and_then(|volume| device_number(&volume))
            .is_ok_and(|other| other == number)
        {
            found.push(volume);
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
    /// Where the volume starts on its disk, in bytes.
    pub fn start(&self) -> io::Result<u64> {
        let extents: VOLUME_DISK_EXTENTS =
            request(&self.open_to_ask()?, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS)?;
        Ok(extents.Extents[0].StartingOffset as u64)
    }

    /// Dismounts the volume and locks it: no other program reaches it, and
    /// its sectors can be written through the disk, until the file that this
    /// returns is dropped. Then Windows mounts the volume afresh.
    ///
    /// Access is denied while another program has a file of the volume open,
    /// except with `force`, which closes these files under their programs.
    pub fn lock(&self, force: bool) -> io::Result<File> {
        if force {
            request::<()>(&self.open()?, FSCTL_DISMOUNT_VOLUME)?;
        }
        // Not the handle from above: it belongs to the mount that is gone.
        let volume = self.open()?;
        request::<()>(&volume, FSCTL_LOCK_VOLUME)?;
        request::<()>(&volume, FSCTL_DISMOUNT_VOLUME)?;
        Ok(volume)
    }

    /// Writes out what Windows still holds for the volume.
    pub fn write_out(&self) -> io::Result<()> {
        self.open()?.sync_all()
    }

    /// Opens the volume without any access right, which does not mount it.
    fn open_to_ask(&self) -> io::Result<File> {
        File::options().access_mode(0).open(&self.path)
    }

    fn open(&self) -> io::Result<File> {
        File::options().read(true).write(true).open(&self.path)
    }
}

/// The type and the number that Windows gives the disk of `file`.
fn device_number(file: &File) -> io::Result<(u32, u32)> {
    let number: STORAGE_DEVICE_NUMBER = request(file, IOCTL_STORAGE_GET_DEVICE_NUMBER)?;
    Ok((number.DeviceType, number.DeviceNumber))
}

/// Sends a request without input. Its answer `T` consists of integers only,
/// or is `()`.
fn request<T: Default>(file: &File, code: u32) -> io::Result<T> {
    let mut answer = T::default();
    let mut returned = 0;
    // SAFETY: the buffer is `answer`, of the size given.
    let done = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            code,
            ptr::null(),
            0,
            ptr::from_mut(&mut answer).cast(),
            size_of::<T>() as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(answer)
}

pub(crate) fn until_zero(text: &[u16]) -> OsString {
    OsString::from_wide(text.split(|unit| *unit == 0).next().unwrap_or_default())
}
