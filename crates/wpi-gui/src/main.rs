//! The graphical interface of the Rust port of WPinternals.
//!
//! `wpi-gui` works with the phones on the USB bus. `wpi-gui --demo` works
//! with a simulated Lumia instead, so that the program can be tried, and
//! looked at, without a phone.

use std::process::ExitCode;

use wpi_app::Options;
use wpi_app::session::ArgumentError;
use wpi_gui::app::App;

fn main() -> ExitCode {
    let options = match Options::from_arguments(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(ArgumentError::Help) => {
            println!("Usage: wpi-gui [--demo | --demo-unlocked]");
            println!();
            println!("{}", Options::help());
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };

    let demo = options.demo.is_some();
    let title = if demo {
        "Windows Phone Internals (demo)"
    } else {
        "Windows Phone Internals"
    };
    let window = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([1000.0, 720.0])
            .with_min_inner_size([420.0, 360.0]),
        ..Default::default()
    };
    // The demo keeps its own storage, so that trying it does not accept the
    // disclaimer for the real program.
    let name = if demo {
        "WPinternals demo"
    } else {
        "WPinternals"
    };
    let result = eframe::run_native(
        name,
        window,
        Box::new(move |context| Ok(Box::new(App::new(context, options)) as Box<dyn eframe::App>)),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("The window could not be opened: {error}");
            ExitCode::FAILURE
        }
    }
}
