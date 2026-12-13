//! The graphical interface of the Rust port of WPinternals.
//!
//! The crate is split so that everything but the drawing can be tested
//! without a window:
//!
//! - [`model`] knows the phone and the program: the state the screens show,
//!   the commands of the user, and a background thread that owns the
//!   [`Lumia`](wpi_core::Lumia) and runs the operations. It has no egui
//!   types in it.
//! - [`view`] draws the state with egui and turns clicks into commands.
//! - [`app`] joins the two in an eframe window and adds file dialogs.
//! - [`demo`] is a simulated Lumia for `--demo` and for the tests.
//! - [`content`] holds the long texts of the original program.

pub mod app;
pub mod content;
pub mod demo;
pub mod model;
pub mod view;
