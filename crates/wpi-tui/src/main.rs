//! The terminal interface of the Rust port of WPinternals.
//!
//! `wpi-tui` works with the phones on the USB bus. `wpi-tui --demo` works with
//! a simulated Lumia instead, so that the program can be tried without a
//! phone.

use std::process::ExitCode;

use wpi_app::Options;
use wpi_app::session::ArgumentError;

fn main() -> ExitCode {
    let options = match Options::from_arguments(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(ArgumentError::Help) => {
            println!("Usage: wpi-tui [--demo | --demo-unlocked] [--socket SOCKET]");
            println!();
            println!("{}", Options::help());
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    wpi_tui::run(options)
}
