//! Follows a Lumia phone through its modes and runs the service operations
//! of Windows Phone Internals on it.
//!
//! The protocol crates each speak one protocol over a connection that is
//! already open. This crate adds what lies between them: finding the phone,
//! telling which mode it is in, waiting for it while it restarts into
//! another mode, and the operations that take several steps.
//!
//! Unlike the original program, every wait here has a time limit.

pub mod bus;
pub mod disk;
pub mod erased;
mod error;
pub mod lumia;
pub mod phone;
pub mod session;
pub mod sim;
pub mod sim_lumia;
pub mod switch;

pub use bus::{Bus, BusDevice, BusError, POLL_INTERVAL, UsbBus, wait_until, wait_until_gone};
pub use disk::{DISK_TIMEOUT, wait_for_phone_disk};
pub use erased::{DynBus, DynLink};
pub use error::{Error, HookError};
pub use lumia::{FlashReport, Lumia, ProgrammerTest};
pub use phone::{DEFAULT_TRANSFER_TIMEOUT, Mode, Phone, Recognised, recognise, take_over};
pub use session::{
    BOOT_LOADER_TIMEOUT, Following, LEAVE_NORMAL_TIMEOUT, LEAVE_TIMEOUT, OPERATING_SYSTEM_TIMEOUT,
    Session,
};
pub use switch::{
    CustomFlash, CustomFlashJob, MassStorageDiagnostic, SwitchOptions, can_switch_off,
    route_exists, switch_off, switch_to,
};
