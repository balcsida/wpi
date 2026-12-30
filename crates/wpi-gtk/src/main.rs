//! The Linux interface of the Rust port of WPinternals.
//!
//! `wpi-gtk` works with the phones on the USB bus. `wpi-gtk --demo` works with
//! a simulated Lumia instead, so that the program can be tried without a
//! phone.

use std::process::ExitCode;

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    use wpi_app::Options;
    use wpi_app::session::ArgumentError;

    let options = match Options::from_arguments(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(ArgumentError::Help) => {
            println!("Usage: wpi-gtk [--demo | --demo-unlocked] [--socket SOCKET]");
            println!();
            println!("{}", Options::help());
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    wpi_gtk::run(options)
}

#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    // The library is still used, so that the checks of the pure parts run
    // everywhere.
    let _ = wpi_gtk::APP_ID;
    eprintln!("wpi-gtk is the interface for Linux. Use the wpi command line tool on this system.");
    ExitCode::FAILURE
}
