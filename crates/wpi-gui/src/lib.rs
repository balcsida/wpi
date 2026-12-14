//! The graphical interface of the Rust port of WPinternals, with egui.
//!
//! What the program knows, does and shows is in `wpi-app`, which describes
//! the screen as plain data. This crate draws that data and knows nothing
//! about the pages:
//!
//! - [`view`] draws a [`Frame`](wpi_app::ui::Frame) with egui and gives back
//!   the actions of what the user did.
//! - [`app`] runs a [`Session`](wpi_app::Session) in an eframe window and
//!   adds file dialogs, links and the clipboard.

pub mod app;
pub mod view;
