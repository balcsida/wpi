//! The Linux interface of the Rust port of WPinternals, with GTK 4 and
//! libadwaita.
//!
//! What the program knows, does and shows is in `wpi-app`, which describes the
//! screen as plain data. This crate draws that data with the controls of
//! GNOME and knows nothing about the pages:
//!
//! - [`shape`] and [`text`] decide, without any toolkit, which control an item
//!   gets, when a control can stay alive for the next frame, and how texts
//!   and styles are named.
//! - `Ui` (Linux only) draws a [`Frame`](wpi_app::ui::Frame) in a window and
//!   gives back the actions of what the user did. It updates the controls in
//!   place, so that the focus, the cursor and the scroll position stay.
//! - `Shell` (Linux only) runs a [`Session`](wpi_app::Session) behind a `Ui`
//!   and carries out what only a window can do: file dialogs, links, the
//!   clipboard and the end of the program.
//!
//! The binary is a stub on the other systems, so that the workspace builds
//! everywhere.

pub mod shape;
pub mod text;

/// The application id, also the name of the desktop file and of the
/// AppStream file in `packaging/linux/`.
pub const APP_ID: &str = "io.github.balcsida.wpi";

#[cfg(target_os = "linux")]
mod common;
#[cfg(target_os = "linux")]
mod header;
#[cfg(target_os = "linux")]
mod items;
#[cfg(target_os = "linux")]
mod log;
#[cfg(target_os = "linux")]
mod nav;
#[cfg(target_os = "linux")]
mod overlay;
#[cfg(target_os = "linux")]
mod rows;
#[cfg(target_os = "linux")]
mod shell;
#[cfg(target_os = "linux")]
mod stack;
#[cfg(target_os = "linux")]
mod style;
#[cfg(target_os = "linux")]
mod window;

#[cfg(target_os = "linux")]
pub use shell::{Shell, icon_name, run};
#[cfg(target_os = "linux")]
pub use window::Ui;
