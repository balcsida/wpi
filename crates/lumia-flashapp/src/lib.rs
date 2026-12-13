//! Talks to the three UEFI applications of a Lumia: the boot manager, the
//! flash application and the phone info application.
//!
//! All three speak the same family of messages. A request is a signature in
//! ASCII that starts with `NOK`, followed by fields in big endian; the phone
//! answers every request but a few with one transfer of at most 0x8000
//! bytes. An answer of `NOKU` means that the application does not know the
//! command.
//!
//! [`NokiaUefi`] holds what the applications have in common. The caller asks
//! it which application is running ([`NokiaUefi::flash_app_type`]) and then
//! hands the connection to [`BootManager`], [`FlashApp`] or
//! [`PhoneInfoApp`]. Those add the commands of one application and still
//! give access to the shared ones.
//!
//! This crate does not look for phones and does not wait for them. A command
//! that makes the phone change its mode returns a [`ModeChange`], which says
//! what the caller has to wait for.
//!
//! Like the original, the types remember what the phone told about itself,
//! so the same question is not sent twice. Make a new value after the phone
//! changed its application.

mod bootmgr;
mod error;
mod flash;
mod info;
mod mode;
mod phoneinfo;
mod progress;
mod terminal;
mod uefi;

pub use bootmgr::{BootManager, BootManagerPhoneInfo};
pub use error::{Error, FlashError};
pub use flash::{
    FfuProtocol, FlashApp, FlashAppPhoneInfo, FlashOptions, FlashVersion, Fuse, SecurityStatus,
};
pub use info::{CommonPhoneInfo, FlashAppType, LogAudience, PhoneInfoState};
pub use mode::{ModeChange, PhoneMode};
pub use phoneinfo::{PhoneInfoApp, PhoneInfoAppPhoneInfo};
pub use progress::Progress;
pub use terminal::TerminalResponse;
pub use uefi::{
    ANSWER_BUFFER_SIZE, DEFAULT_TRANSFER_TIMEOUT, FAST_PROBE_TIMEOUT, NokiaUefi, SecureBootKeyType,
};
