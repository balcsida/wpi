//! What a command that changes the mode of the phone leaves for the caller.

use crate::info::FlashAppType;

/// A mode that a command sends the phone to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneMode {
    /// The boot manager.
    BootManager,
    /// The flash application.
    Flash,
    /// The phone info application.
    PhoneInfo,
    /// Mass storage mode: the storage of the phone shows up as a disk.
    MassStorage,
    /// Windows.
    Normal,
    /// The manufacturing operating system (MMOS).
    Mmos,
    /// The emergency download mode of the Qualcomm boot ROM.
    EmergencyDownload,
    /// A restart. Which mode comes up is decided by the phone.
    Restart,
    /// Switched off.
    Off,
}

/// What the caller has to do after a command that changes the mode of the
/// phone. This crate does not wait for the phone and does not look for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeChange {
    /// Another application took over on the connection that is open.
    /// Applications of version 2 and later change places without leaving the
    /// bus. Take the transport back with `into_inner` and hand it to the type
    /// for this application; what was read from the old one no longer holds.
    SameConnection(FlashAppType),
    /// The phone leaves the bus. Wait for it to come back in this mode.
    Reconnect(PhoneMode),
}
