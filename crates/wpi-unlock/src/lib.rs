//! Writes partitions of a Lumia phone through its flash application, and the
//! operations of Windows Phone Internals that are built on that: flashing a
//! partition or raw sectors, restoring the partition table, clearing the NV
//! variables, enabling test signing, and finding a flashing profile.
//!
//! The heart is the custom flash of the original (`LumiaV2CustomFlash`),
//! in [`Flasher`]: the newer method for flash applications that take it,
//! the older one, which borrows the signed headers of an FFU image of the
//! phone, for the rest, and the fall back from the one to the other.
//! `wpi-customflash` works out what to send; this crate sends it, waits for
//! the phone and gets it back when it stops answering.
//!
//! Everything talks to the phone through a [`wpi_core::Session`], so it
//! runs on a real USB bus as well as on phones simulated in memory.

mod archive;
mod customrom;
mod error;
mod flash;
mod flashparts;
mod flow;
mod hooks;
mod host;
mod operations;
mod sharing;
mod store;
mod tracker;

pub use archive::{MAX_ENTRIES, MAX_PARTITIONS_XML, PARTITIONS_XML, RomArchive, RomEntry};
pub use customrom::PartitionImages;
pub use error::{Error, Result, Wait};
pub use flash::{CustomFlash, Flasher, Kept, flash_info_of};
pub use flow::*;
pub use hooks::{ChooseTestModePackage, RetryDisk, SwitchHooks};
pub use host::{Activity, Event, Host, Limits, MANUAL_RESET_HOW, ManualReset, Quiet, utc_now_text};
pub use operations::{
    FindProfileOutcome, nv_backup_layout, secure_boot_policy, secure_boot_policy_spec_a,
};
pub use sharing::{APP_VERSION, REPORT_SENDS, SharedSettings, Sharing};
pub use store::{
    AttemptReport, ConfigStore, KnownFfu, KnownProgrammer, KnownTestModePackage, MemoryStore,
    PhoneIdentity, ProfileSharing, ProfileStore, SavedProfile, SharedLookup, profile_of,
    settings_of,
};

pub use wpi_customflash::payload::FlashPart;
