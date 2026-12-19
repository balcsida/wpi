//! What the caller hears about a running operation, and the time limits it
//! sets on the waits that have none in the original.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// What the operation is busy with (`WPinternalsStatus` of the original).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    /// Getting the phone ready.
    Initializing,
    /// Searching for a flashing profile; the phone restarts after every try.
    Scanning,
    /// Writing.
    Flashing,
    /// Moving the phone to another mode.
    SwitchingMode,
    /// The user has to restart the phone by hand.
    WaitingForManualReset,
    /// Changing files on the phone in mass storage mode.
    Patching,
}

/// How the user restarts a phone by hand. The original says it only in the
/// log of its console; a host shows it with every request, whether that
/// comes as [`Event::ManualReset`] or as a status with
/// [`Activity::WaitingForManualReset`].
pub const MANUAL_RESET_HOW: &str =
    "Hold the power button of the phone for about 10 seconds, until it vibrates.";

/// Why the user has to restart the phone by hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManualReset {
    /// The phone did not come back after it was told to restart. `timed_out`
    /// is false when it left but nothing came back in time.
    NotResponding {
        /// Whether the wait for the phone ran out (the original then adds
        /// that the phone may be in emergency mode without a driver).
        timed_out: bool,
    },
    /// The phone is in emergency download mode and no programmer was there
    /// to restart it.
    EmergencyWithoutProgrammer,
    /// The phone is in emergency download mode and the programmer could not
    /// be started.
    EmergencyProgrammerFailed,
    /// The boot manager does not hand over to the flash application.
    BootManagerNotResponding,
}

impl ManualReset {
    /// The text the original shows for this.
    pub fn text(self) -> &'static str {
        match self {
            ManualReset::NotResponding { timed_out: true } => {
                "The phone is not responding. It might be in emergency mode, while you have no matching driver installed. To continue the unlock-sequence, the phone needs to be rebooted. Keep the phone connected to the PC. The unlock-sequence will resume automatically."
            }
            ManualReset::NotResponding { timed_out: false } => {
                "To continue the unlock-sequence, the phone needs to be rebooted. Keep the phone connected to the PC. The unlock-sequence will resume automatically."
            }
            ManualReset::EmergencyWithoutProgrammer => {
                "The phone is in emergency mode and you didn't provide an emergency programmer. This phone also doesn't seem to reboot after a timeout, so you got to help a bit. Keep the phone connected to the PC. The unlock-sequence will resume automatically. To prevent this, provide an emergency programmer next time you will unlock a bootloader."
            }
            ManualReset::EmergencyProgrammerFailed => {
                "The phone is in emergency mode and we couldn't start the emergency programmer. This phone also doesn't seem to reboot after a timeout, so you got to help a bit. Keep the phone connected to the PC. The unlock-sequence will resume automatically."
            }
            ManualReset::BootManagerNotResponding => {
                "The phone in BootMgr mode is not responding. To continue the unlock-sequence, keep the phone connected and reboot it manually by holding Power + Volume Down for about 10 seconds until it vibrates."
            }
        }
    }
}

/// Something the user should hear about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event<'a> {
    /// The headline changed (`SetWorkingStatus` / `UpdateWorkingStatus`).
    Status {
        /// What is going on.
        activity: Activity,
        /// The headline, when the original sets one.
        message: Option<&'a str>,
        /// The line below it.
        detail: Option<&'a str>,
    },
    /// An attempt of the search for a flashing profile starts.
    Attempt {
        /// The number of the attempt, from 1, never above `maximum`.
        number: u32,
        /// What the original shows as the number of attempts. The search
        /// does not stop there.
        maximum: i32,
    },
    /// Progress of the writing: `done` of `total`.
    Progress {
        /// How much is done.
        done: u64,
        /// How much there is.
        total: u64,
    },
    /// The user has to restart the phone now. The operation goes on by
    /// itself once the phone left and came back, within
    /// [`Limits::manual_reset`].
    ManualReset(ManualReset),
    /// A line for the log, as the original writes it.
    Log(&'a str),
}

/// The side of the caller: hears what happens.
pub trait Host {
    /// Something happened. The default does nothing.
    fn event(&mut self, event: Event<'_>) {
        let _ = event;
    }

    /// The time for the description of the FFU that the newer method makes:
    /// `DateTime.Now` with the format `u` in the original (`2026-12-13
    /// 18:30:00Z`, local time with a `Z`). The default gives the UTC time
    /// in that format; this crate has no way to know the time zone.
    fn update_time(&mut self) -> String {
        utc_now_text()
    }
}

/// A host that hears nothing.
#[derive(Debug, Default, Clone, Copy)]
pub struct Quiet;

impl Host for Quiet {}

/// The present time in UTC, written as `yyyy-MM-dd HH:mm:ssZ`.
pub fn utc_now_text() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let days = (seconds / 86_400) as i64;
    let rest = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// Year, month and day of a count of days since 1970-01-01 (the algorithm
/// of Howard Hinnant).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Time limits for the waits that the original makes without one. A wait
/// that runs out ends the operation with [`crate::Error::Timeout`].
///
/// The waits that do have a limit in the original (20 s, 40 s and so on)
/// keep it and are not set here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// For the phone to come back after it was told to start another of its
    /// applications (flash, phone info, boot manager) and had to restart for
    /// it.
    pub app_switch: Duration,
    /// For the phone to come back after the emergency programmer restarted
    /// it.
    pub after_programmer: Duration,
    /// For each of the two halves of a manual restart: the phone leaving,
    /// and the phone coming back.
    pub manual_reset: Duration,
    /// For the phone to leave after the newer method told it to restart.
    pub leave_after_flash: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            app_switch: wpi_core::BOOT_LOADER_TIMEOUT,
            after_programmer: wpi_core::BOOT_LOADER_TIMEOUT,
            manual_reset: Duration::from_secs(600),
            leave_after_flash: wpi_core::LEAVE_TIMEOUT,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_become_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(20_800), (2026, 12, 13));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
    }

    #[test]
    fn the_time_has_the_format_of_the_original() {
        let text = utc_now_text();
        assert_eq!(text.len(), 20);
        assert_eq!(&text[4..5], "-");
        assert!(text.ends_with('Z'));
    }
}
