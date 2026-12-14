//! What the interfaces of the Rust port of WPinternals show and do, without
//! any toolkit.
//!
//! - [`model`] knows the phone and the program: the state, the commands of
//!   the user, and a background thread that owns the
//!   [`Lumia`](wpi_core::Lumia) and runs the operations.
//! - [`content`] holds the long texts of the original program.
//! - [`demo`] is a simulated Lumia for `--demo` and for the tests.
//! - [`ui`] describes the screen as plain data, a [`Frame`](ui::Frame), that
//!   any front end can draw.
//! - [`Session`] is the running program behind a front end: it owns the
//!   state and the background thread, gives the frame, and takes what the
//!   user did.
//!
//! - [`protocol`] holds the lines of JSON that the program `wpi-backend` of
//!   this crate and a front end in another language send each other.

pub mod content;
pub mod demo;
pub mod model;
pub mod protocol;
pub mod session;
pub mod ui;

pub use session::{Demo, Options, Session};
