//! The graphical interface of the Rust port of WPinternals.
//!
//! `wpi-gui` works with the phones on the USB bus. `wpi-gui --demo` works
//! with a simulated Lumia instead, so that the program can be tried, and
//! looked at, without a phone.

use std::process::ExitCode;

use wpi_gui::app::App;
use wpi_gui::demo::{self, DemoBus, DemoConfig};
use wpi_gui::model::{Environment, PreferencesFile, Settings};

/// What the program works with.
enum Run {
    /// The phones on the USB bus and the disks of the computer.
    Usb,
    /// A simulated phone; `unlocked` makes it one whose boot loader security
    /// is off, which goes to mass storage mode.
    Demo { unlocked: bool },
}

fn main() -> ExitCode {
    let mut run = Run::Usb;
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--demo" => run = Run::Demo { unlocked: false },
            "--demo-unlocked" => run = Run::Demo { unlocked: true },
            "--help" | "-h" => {
                println!("Usage: wpi-gui [--demo | --demo-unlocked]");
                println!();
                println!("  --demo           Work with a simulated Lumia instead of the USB bus.");
                println!(
                    "  --demo-unlocked  The same, with a Lumia whose boot loader security is \
                     off, so that it goes to Mass Storage mode."
                );
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("Unknown argument: {other}. Try --help.");
                return ExitCode::FAILURE;
            }
        }
    }

    let demo = matches!(run, Run::Demo { .. });
    let title = if demo {
        "Windows Phone Internals (demo)"
    } else {
        "Windows Phone Internals"
    };
    let options = eframe::NativeOptions {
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
        options,
        Box::new(move |context| {
            let app: Box<dyn eframe::App> = match run {
                Run::Demo { unlocked } => {
                    let bus = DemoBus::with(DemoConfig {
                        unlocked,
                        ..DemoConfig::default()
                    });
                    let environment = demo::environment(&bus);
                    // The demo starts as a first start does, every time.
                    Box::new(App::new(
                        context,
                        bus,
                        environment,
                        true,
                        PreferencesFile::in_memory(),
                    ))
                }
                Run::Usb => Box::new(App::new(
                    context,
                    wpi_core::UsbBus::new(),
                    Environment::system(system_settings()),
                    false,
                    PreferencesFile::system(),
                )),
            };
            Ok(app)
        }),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("The window could not be opened: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The settings file that the original uses, shared with it. When it cannot
/// be found or read, the program goes on with settings in memory and says
/// why.
fn system_settings() -> Settings {
    let found = wpi_repo::Locations::find()
        .map_err(|error| error.to_string())
        .and_then(|places| {
            Settings::from_file(&places.config_file).map_err(|error| error.to_string())
        });
    found.unwrap_or_else(|error| {
        eprintln!("The settings file cannot be used, so the repository is empty: {error}");
        Settings::in_memory(wpi_repo::Config::default())
    })
}
