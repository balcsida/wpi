//! The Windows interface of the Rust port of WPinternals.
//!
//! `wpi-win32` works with the phones on the USB bus. `wpi-win32 --demo`
//! works with a simulated Lumia instead, so that the program can be tried
//! without a phone.

// No console window next to the program on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

#[cfg(windows)]
fn main() -> ExitCode {
    use wpi_app::Options;
    use wpi_app::session::ArgumentError;

    let options = match Options::from_arguments(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(ArgumentError::Help) => {
            let help = format!(
                "Usage: wpi-win32 [--demo | --demo-unlocked] [--socket SOCKET]\n\n{}",
                Options::help()
            );
            wpi_win32::sys::message_box_info("wpi-win32", &help);
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            wpi_win32::sys::message_box(None, "wpi-win32", &error.to_string());
            return ExitCode::FAILURE;
        }
    };
    wpi_win32::run(options)
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    // The library is still used, so that the checks of the pure parts run
    // everywhere.
    let _ = wpi_win32::plan::RESTART_LABEL;
    eprintln!(
        "wpi-win32 is the interface for Windows. Use wpi-gtk on Linux, or the wpi command line tool."
    );
    ExitCode::FAILURE
}
