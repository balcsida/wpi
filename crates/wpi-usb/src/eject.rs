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
//! This module uses `unsafe`: no safe interface sends a SCSI command or tells
//! the disk of a USB device. A pointer that a call gets points into a local
//! value that lives until the call returns, and its size is the size given.

#![allow(unsafe_code)]

use std::time::Duration;

use nusb::DeviceInfo;

use crate::Error;

/// How long the system waits for the answer.
const ANSWER_LIMIT: Duration = Duration::from_secs(10);

/// Takes the disk of `phone` away from the system before the phone restarts.
#[cfg(windows)]
pub(crate) fn release_disk(_: &DeviceInfo) -> Result<(), Error> {
    Ok(())
}

/// Takes the disk of `phone` away from the system before the phone restarts.
#[cfg(not(windows))]
pub(crate) fn release_disk(phone: &DeviceInfo) -> Result<(), Error> {
    system::release_disk(phone).map_err(Error::Eject)
}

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

/// Asks `phone` to restart after taking its disk away from the system. `Ok`
/// when no answer came: the phone restarts.
#[cfg(not(windows))]
pub(crate) fn eject(phone: &DeviceInfo) -> Result<(), Error> {
    use nusb::MaybeFuture;
    use nusb::transfer::{ControlOut, ControlType, Recipient};

    let device = phone.open().wait().map_err(crate::device::open_failure)?;
    release_disk(phone)?;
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
    pub(super) fn release_disk(_: &nusb::DeviceInfo) -> std::io::Result<()> {
        rustix::fs::sync();
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::io;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use core_foundation::base::{CFType, TCFType};
    use core_foundation::string::CFString;
    use io_kit_sys::keys::kIOServicePlane;
    use io_kit_sys::{
        IOObjectRelease, IORegistryEntryIDMatching, IORegistryEntrySearchCFProperty,
        IOServiceGetMatchingService, kIOMasterPortDefault, kIORegistryIterateRecursively,
    };

    /// How long a disk with a volume that stays mounted is tried again.
    const LIMIT: Duration = Duration::from_secs(10);

    /// How long one call of a program may take. The slowest unmount of a disk
    /// image took 9 seconds, a hung eject on a Lumia 820 minutes. This is
    /// longer than [`LIMIT`], so a call that hangs is not repeated.
    const CALL_LIMIT: Duration = Duration::from_secs(20);

    /// How long no volume may be mounted after the eject. The volumes of a
    /// Lumia 820 were mounted within 2 seconds after its disk was closed.
    const QUIET: Duration = Duration::from_secs(2);

    const PAUSE: Duration = Duration::from_millis(250);

    /// Ejects the disk of `phone`. Without a disk (the user may have ejected
    /// it) nothing is mounted.
    pub(super) fn release_disk(phone: &nusb::DeviceInfo) -> io::Result<()> {
        let disk = || disk_name(phone.registry_entry_id());
        let run = |program: &str, args: &[&str]| run(program, args, CALL_LIMIT);
        keep_ejected(disk, run, LIMIT, QUIET)
    }

    /// Ejects the disk until it is gone, or nothing of it was mounted for
    /// `quiet`: macOS keeps a disk that is not removable in its list, and
    /// can mount it after the eject because a program has just closed it.
    ///
    /// An eject that failed is tried again only while a volume is mounted.
    /// macOS does not know the disk of a phone for a while after the phone
    /// arrived (about 40 seconds on a Lumia 550): every eject then fails at
    /// once, nothing is mounted, and nothing has to be taken away.
    pub(super) fn keep_ejected(
        disk_name: impl Fn() -> Option<String>,
        mut run: impl FnMut(&str, &[&str]) -> io::Result<String>,
        limit: Duration,
        quiet: Duration,
    ) -> io::Result<()> {
        let start = Instant::now();
        let mut result = Ok(());
        let mut tried: Option<Instant> = None;
        while let Some(disk) = disk_name() {
            if start.elapsed() >= limit {
                return result;
            }
            match tried {
                Some(at) if !run("mount", &[])?.contains(&format!("/dev/{disk}s")) => {
                    if at.elapsed() >= quiet {
                        return Ok(());
                    }
                }
                _ => {
                    result = run("diskutil", &["eject", &disk]).map(drop);
                    tried = Some(Instant::now());
                }
            }
            std::thread::sleep(PAUSE);
        }
        Ok(())
    }

    /// Runs a program and returns what it prints, or fails with what it
    /// reports. One that takes longer than `limit` is stopped.
    pub(super) fn run(program: &str, args: &[&str], limit: Duration) -> io::Result<String> {
        let start = Instant::now();
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        // shortcut: output that fills the pipe (64 KB, `mount` prints about 1)
        // looks like a hang, read it meanwhile if a program prints that much.
        while child.try_wait()?.is_none() {
            if start.elapsed() >= limit {
                // Not waited for: one that hangs in the system may not end.
                child.kill()?;
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{program} did not end within {limit:?} and was stopped"),
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let output = child.wait_with_output()?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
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
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::ptr;

    use nusb::DeviceInfo;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Child, CM_Get_Device_IDW,
        CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW,
        CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CONFIGRET, CR_SUCCESS, MAX_DEVICE_ID_LEN,
    };
    use windows_sys::Win32::Storage::IscsiDisc::{
        IOCTL_SCSI_PASS_THROUGH, SCSI_IOCTL_DATA_UNSPECIFIED, SCSI_PASS_THROUGH,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::GUID_DEVINTERFACE_DISK;

    use crate::volumes::{until_zero, volumes_of};

    /// START STOP UNIT that ejects.
    const EJECT: [u8; 6] = [0x1B, 0, 0, 0, 0x02, 0];

    /// Ejects the disk of `phone`, after writing out what Windows still holds
    /// for it. `Ok` when the phone answered, which one that restarts does not.
    pub(super) fn eject(phone: &DeviceInfo) -> io::Result<()> {
        let disk = File::options()
            .read(true)
            .write(true)
            .open(disk_path(phone.instance_id())?)?;
        // The patches go through the mounted volumes, and the restart does not
        // wait for the cache of Windows. A phone whose volumes cannot be
        // written out is not restarted.
        for volume in volumes_of(&disk)? {
            volume.write_out()?;
        }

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

#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use std::cell::Cell;
    use std::io;
    use std::time::{Duration, Instant};

    use super::system::{keep_ejected, run};

    const QUIET: Duration = Duration::from_millis(500);

    fn disk() -> Option<String> {
        Some("disk4".to_owned())
    }

    #[test]
    fn a_volume_that_is_mounted_after_the_eject_is_ejected_too() {
        let (ejects, looks) = (Cell::new(0), Cell::new(0));
        let run = |program: &str, args: &[&str]| {
            if program == "diskutil" {
                assert_eq!(args, ["eject", "disk4"]);
                ejects.set(ejects.get() + 1);
                return Ok(String::new());
            }
            looks.set(looks.get() + 1);
            Ok(if looks.get() == 2 {
                "/dev/disk4s1 on /Volumes/EFIESP (msdos)\n".to_owned()
            } else {
                "/dev/disk41s1 on /Volumes/Other (hfs)\n".to_owned()
            })
        };
        keep_ejected(disk, run, Duration::from_secs(10), QUIET).unwrap();
        assert_eq!(ejects.get(), 2);
    }

    #[test]
    fn a_disk_in_use_is_tried_again_and_then_reported() {
        let ejects = Cell::new(0);
        let run = |program: &str, _: &[&str]| {
            if program == "diskutil" {
                ejects.set(ejects.get() + 1);
                return Err(io::Error::other("dissented"));
            }
            Ok("/dev/disk4s1 on /Volumes/EFIESP (msdos)\n".to_owned())
        };
        let error = keep_ejected(disk, run, QUIET, QUIET).unwrap_err();
        assert_eq!(error.to_string(), "dissented");
        assert!(ejects.get() > 1);
    }

    /// What stopped a Lumia 550: macOS did not know its disk yet, every
    /// eject failed at once, and the time was over when the disk appeared.
    #[test]
    fn a_disk_that_the_system_does_not_know_yet_is_no_error() {
        let ejects = Cell::new(0);
        let run = |program: &str, _: &[&str]| {
            if program == "diskutil" {
                ejects.set(ejects.get() + 1);
                return Err(io::Error::other("Failed to find disk disk4"));
            }
            Ok(String::new())
        };
        keep_ejected(disk, run, Duration::from_secs(2), QUIET).unwrap();
        assert_eq!(ejects.get(), 1);
    }

    #[test]
    fn an_eject_that_met_volumes_being_mounted_is_tried_again() {
        let ejects = Cell::new(0);
        let run = |program: &str, _: &[&str]| {
            if program == "diskutil" {
                ejects.set(ejects.get() + 1);
                return match ejects.get() {
                    1 => Err(io::Error::other("Volume failed to eject")),
                    _ => Ok(String::new()),
                };
            }
            Ok(if ejects.get() == 1 {
                "/dev/disk4s1 on /Volumes/EFIESP (msdos)\n".to_owned()
            } else {
                String::new()
            })
        };
        keep_ejected(disk, run, Duration::from_secs(10), QUIET).unwrap();
        assert_eq!(ejects.get(), 2);
    }

    #[test]
    fn a_program_that_hangs_is_stopped_and_reported() {
        let mark = std::env::temp_dir().join(format!("wpi-eject-{}", std::process::id()));
        let script = format!("sleep 2; touch '{}'", mark.display());
        let hang = |_: &str, _: &[&str]| run("sh", &["-c", &script], QUIET);
        let start = Instant::now();
        let error = keep_ejected(disk, hang, QUIET, QUIET).unwrap_err();
        assert_eq!(
            error.to_string(),
            "sh did not end within 500ms and was stopped"
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        // It would have left its mark by then.
        std::thread::sleep(Duration::from_secs(2));
        assert!(!mark.exists());
    }

    #[test]
    fn a_disk_that_is_gone_is_no_error() {
        let gone = Cell::new(false);
        let disk = || disk().filter(|_| !gone.get());
        let run = |_: &str, _: &[&str]| {
            gone.set(true);
            Err(io::Error::other("Failed to find disk disk4"))
        };
        keep_ejected(disk, run, QUIET, QUIET).unwrap();
        keep_ejected(disk, |_, _| panic!("nothing to run"), QUIET, QUIET).unwrap();
    }
}
