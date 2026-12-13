//! The choice between the two methods (`LumiaV2CustomFlash`).
//!
//! # How the C# drives it
//!
//! 1. `GetGptChunkFromFlashOrBootMgr(0x20000)` and `ReadPhoneInfo`; the
//!    range of `UEFI_BS_NV` from that partition table ([`crate::partition_range`]).
//! 2. [`choose_method`].
//! 3. [`FlashMethod::Older`]: the older method ([`crate::v2`]) with the
//!    arguments as given.
//! 4. [`FlashMethod::OlderThenWaitForRestart`]: the older method, then wait
//!    for the phone to leave (see [`RESTART_WAIT`]).
//! 5. [`FlashMethod::Newer`]: the newer method ([`crate::v3::plan`]). It ends
//!    with `ResetPhone` and a wait for the phone to leave without a time
//!    limit. When the phone does not answer its header or one of its
//!    payloads (`FlashNotAnsweredException`; any error of
//!    `SendFfuHeaderV1` or `SendFfuPayloadV2`), the C#:
//!    - remembers the platform ID, so that this phone gets the older method
//!      for the rest of the run (`newer_method_failed_before`);
//!    - sets the time limit to 3 s, `ResetDevice`, `ResetPhone`, and waits up
//!      to 20 s for the phone to come back; when it does not and is still
//!      the same, asks for a manual reset and waits for it to leave and come
//!      back; then switches it to flash mode;
//!    - runs the older method with `DoResetFirst` set, then waits as in 4.
//!
//!    Any other failure of the newer method fails the custom flash.

use std::time::Duration;

use crate::PhoneFlashInfo;
use crate::{Error, Result};

/// How long the C# waits for the phone to leave for its restart after the
/// older method stood in for the newer one (`WaitForRestartAfterFlash`,
/// polled every [`RESTART_POLL`]). It goes on without an error when the
/// phone is still there.
pub const RESTART_WAIT: Duration = Duration::from_secs(15);

/// How often the C# looks whether the phone has left.
pub const RESTART_POLL: Duration = Duration::from_millis(50);

/// How long the C# waits for a stalled flash app to come back after a reset
/// (`RestartStalledFlashApp`) before it asks for a manual reset.
pub const STALLED_RESTART_WAIT: Duration = Duration::from_secs(20);

/// `IsOlderFlashApp`: flash protocol below 2.41. Such a flash app stops
/// answering when it gets several chunks in one V2 payload, so it gets the
/// older method, with one chunk per V1 payload.
pub fn is_older_flash_app(info: &PhoneFlashInfo) -> bool {
    info.flash_app_protocol_version_major < 2
        || (info.flash_app_protocol_version_major == 2
            && info.flash_app_protocol_version_minor < 41)
}

/// Which method `LumiaV2CustomFlash` uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashMethod {
    /// The older method, and nothing after it.
    Older,
    /// The older method, then wait for the phone to leave for its restart.
    OlderThenWaitForRestart,
    /// The newer method; the older one when the phone does not answer it.
    Newer,
}

/// Chooses the method.
///
/// - `part_start_sectors`: the first sector of every part, or `None` when
///   there are no parts (the C# passes null to flash only the chunk with the
///   partition table).
/// - `uefi_bs_nv`: first and last sector of `UEFI_BS_NV`, if the partition
///   table has it. It is only needed when there are parts, Secure Boot is
///   off and the flashing status is cleared; the C# then dereferences null
///   without it, which is [`Error::MissingPartition`] here.
/// - `newer_method_failed_before`: the newer method did not get an answer
///   from a phone with this platform ID earlier in this run.
///
/// The older method is used when UEFI Secure Boot is on, when the flashing
/// status must stay (it needs the crash at the end of the older method),
/// when there are no parts, or when a part starts inside `UEFI_BS_NV`.
/// Otherwise the older method with a wait when the flash app is older or
/// the newer one failed before, else the newer method.
pub fn choose_method(
    info: &PhoneFlashInfo,
    part_start_sectors: Option<&[u32]>,
    uefi_bs_nv: Option<(u64, u64)>,
    clear_flashing_status_at_end: bool,
    newer_method_failed_before: bool,
) -> Result<FlashMethod> {
    let mut use_older = info.uefi_secure_boot_enabled;
    if !use_older && clear_flashing_status_at_end {
        match part_start_sectors {
            None => use_older = true,
            Some(starts) => {
                for &start in starts {
                    let (first, last) = uefi_bs_nv.ok_or(Error::MissingPartition("UEFI_BS_NV"))?;
                    let start = u64::from(start);
                    if start >= first && start <= last {
                        use_older = true;
                        break;
                    }
                }
            }
        }
    }

    Ok(if use_older || !clear_flashing_status_at_end {
        FlashMethod::Older
    } else if is_older_flash_app(info) || newer_method_failed_before {
        FlashMethod::OlderThenWaitForRestart
    } else {
        FlashMethod::Newer
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(major: u8, minor: u8) -> PhoneFlashInfo {
        PhoneFlashInfo {
            flash_app_protocol_version_major: major,
            flash_app_protocol_version_minor: minor,
            ..PhoneFlashInfo::default()
        }
    }

    #[test]
    fn older_flash_apps_are_below_2_41() {
        assert!(is_older_flash_app(&info(1, 99)));
        assert!(is_older_flash_app(&info(2, 34)));
        assert!(is_older_flash_app(&info(2, 40)));
        assert!(!is_older_flash_app(&info(2, 41)));
        assert!(!is_older_flash_app(&info(3, 0)));
    }

    #[test]
    fn method_choice() {
        let modern = info(2, 41);
        let nv = Some((0x1000, 0x1FFF));
        let parts: &[u32] = &[0x100, 0x2000];
        assert_eq!(
            choose_method(&modern, Some(parts), nv, true, false),
            Ok(FlashMethod::Newer)
        );
        assert_eq!(
            choose_method(&modern, Some(parts), nv, true, true),
            Ok(FlashMethod::OlderThenWaitForRestart)
        );
        assert_eq!(
            choose_method(&info(2, 34), Some(parts), nv, true, false),
            Ok(FlashMethod::OlderThenWaitForRestart)
        );
        assert_eq!(
            choose_method(&modern, Some(parts), nv, false, false),
            Ok(FlashMethod::Older)
        );
        assert_eq!(
            choose_method(&modern, None, None, true, false),
            Ok(FlashMethod::Older)
        );
        assert_eq!(
            choose_method(&modern, Some(&[0x1FFF]), nv, true, false),
            Ok(FlashMethod::Older)
        );
        let mut secure = modern.clone();
        secure.uefi_secure_boot_enabled = true;
        assert_eq!(
            choose_method(&secure, Some(parts), None, true, false),
            Ok(FlashMethod::Older)
        );
        assert_eq!(
            choose_method(&modern, Some(parts), None, true, false),
            Err(Error::MissingPartition("UEFI_BS_NV"))
        );
        // No parts at all: the partition is not looked at.
        assert_eq!(
            choose_method(&modern, Some(&[]), None, true, false),
            Ok(FlashMethod::Newer)
        );
    }
}
