//! The Windows interface of the Rust port of WPinternals, made of the
//! controls of Windows itself.
//!
//! The parts that do not need Windows ([`plan`], [`layout`], [`diff`],
//! [`text`], [`palette`], [`geom`]) are built and tested everywhere; the
//! windows themselves only on Windows.

pub mod diff;
pub mod geom;
pub mod layout;
pub mod palette;
pub mod plan;
pub mod text;

#[cfg(windows)]
pub mod app;
#[cfg(windows)]
pub mod style;
#[cfg(windows)]
pub mod surface;
#[cfg(windows)]
pub mod sys;
#[cfg(windows)]
pub mod ui;
#[cfg(windows)]
pub mod viewport;

#[cfg(windows)]
pub use app::{App, Config, Ending, Host, Shown, SystemHost, run};
#[cfg(windows)]
pub use style::Appearance;
