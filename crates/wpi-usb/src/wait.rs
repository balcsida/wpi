//! Waiting for a phone to appear or to go away.

use std::thread;
use std::time::{Duration, Instant};

use crate::Error;
use crate::device::{PhoneDevice, list_devices};

/// How often the list of devices is read while waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Waits until a device is plugged in that `accept` says yes to, and returns
/// it. A device that is already there counts.
///
/// A phone that reboots into another mode disappears and comes back as
/// another USB device; this is how a caller follows it.
pub fn wait_for<F>(mut accept: F, timeout: Duration) -> Result<PhoneDevice, Error>
where
    F: FnMut(&PhoneDevice) -> bool,
{
    let start = Instant::now();
    loop {
        if let Some(device) = list_devices()?.into_iter().find(|device| accept(device)) {
            return Ok(device);
        }
        if start.elapsed() >= timeout {
            return Err(Error::NotFound(timeout));
        }
        thread::sleep(POLL_INTERVAL.min(timeout.saturating_sub(start.elapsed())));
    }
}

/// Waits until `device` is no longer plugged in, or has reconnected as
/// another device.
pub fn wait_for_removal(device: &PhoneDevice, timeout: Duration) -> Result<(), Error> {
    let start = Instant::now();
    loop {
        if !list_devices()?.iter().any(|other| other.is_same(device)) {
            return Ok(());
        }
        if start.elapsed() >= timeout {
            return Err(Error::StillThere(timeout));
        }
        thread::sleep(POLL_INTERVAL.min(timeout.saturating_sub(start.elapsed())));
    }
}
