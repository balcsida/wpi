//! The settings file of WPinternals, its repository of firmware images and
//! emergency files, and the flashing profiles.
//!
//! Ported from `Config\WPinternalsConfig.cs`, `Config\FlashProfile.cs`,
//! `Config\FlashProfileStore.cs`, `Config\EmergencyFileImporter.cs` and
//! `Config\SharedFlashProfiles.cs` of WPinternals,
//! Copyright (c) 2018, Rene Lergner - @Heathcliff74xda, MIT licensed.

mod config;
pub mod emergency;
mod error;
mod json;
mod locations;
mod paths;
mod profile;
pub mod profiles;
mod repository;
pub mod settings;
pub mod shared;
mod text;
mod wdrt;
mod xml;

pub use config::{Change, Config, EmergencyFileEntry, FfuEntry, SecWimEntry, file_exists};
pub use error::{Error, Result};
pub use locations::{Locations, Os};
pub use profile::{
    FlashProfile, FlashSettings, MAXIMUM_FILL_SIZE, MAXIMUM_HEADER_SURPLUS, ProfileSource,
};
pub use repository::{FfuIdentity, Repository, identify_ffu, programmer_root_key_hash};
pub use wdrt::wdrt_ffus;
