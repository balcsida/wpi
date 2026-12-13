//! Commands that work with a phone that is plugged in.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lumia_flashapp::LogAudience;
use wpi_core::{Lumia, Mode, SwitchOptions, UsbBus};
use wpi_ffu::Ffu;
use wpi_unlock::{MemoryStore, ProfileStore, SwitchHooks};
use wpi_usb::{PhoneDevice, PhoneMode, QualcommStage};

use crate::CliResult;
use crate::flashparts::Printer;

/// Prints the phones that are plugged in. With `all`, every USB device. With
/// `verbose`, the interfaces of each listed device as well.
pub(crate) fn devices(all: bool, verbose: bool) -> CliResult {
    let show = |device: &PhoneDevice| {
        println!("  {}", line(device));
        if verbose {
            for detail in details(device) {
                println!("    {detail}");
            }
        }
    };
    let devices = wpi_usb::list_devices()?;
    let (phones, others): (Vec<_>, Vec<_>) =
        devices.iter().partition(|device| device.mode().is_some());
    let lookalikes: Vec<_> = others
        .iter()
        .filter(|device| device.looks_like_a_phone())
        .collect();

    if phones.is_empty() {
        println!("No phone found in a mode this tool knows.");
    } else {
        println!("Phones:");
        for device in &phones {
            show(device);
        }
    }

    if !lookalikes.is_empty() {
        println!("Devices that look like a phone in another mode:");
        for device in &lookalikes {
            show(device);
        }
    }

    if all {
        println!("Other USB devices:");
        for device in others.iter().filter(|device| !device.looks_like_a_phone()) {
            show(device);
        }
    }
    Ok(())
}

/// The interfaces of a device, one line each with its endpoints below, and
/// a marker on the one that would be used for the mode of the device.
fn details(device: &PhoneDevice) -> Vec<String> {
    let details = match device.details() {
        Ok(details) => details,
        Err(error) => return vec![format!("cannot read the descriptors: {error}")],
    };
    if details.interfaces.is_empty() {
        return vec!["no interfaces reported".to_owned()];
    }
    let mut lines = Vec::new();
    for interface in &details.interfaces {
        let summary = &interface.summary;
        let mut text = format!(
            "interface {}: class {:02X}/{:02X}/{:02X}",
            summary.number, summary.class, summary.subclass, summary.protocol
        );
        if let Some(purpose) = summary.purpose() {
            text.push_str(&format!(" ({purpose})"));
        }
        if let Some(name) = summary.name.as_deref().filter(|name| !name.is_empty()) {
            text.push_str(&format!(", \"{name}\""));
        }
        if let Some(compat_id) = &interface.compat_id {
            text.push_str(&format!(", compatible ID {compat_id}"));
        }
        if !interface.guids.is_empty() {
            text.push_str(&format!(", GUID {}", interface.guids.join(" ")));
        }
        if let Some((_, reason)) = details
            .chosen
            .as_ref()
            .filter(|(number, _)| *number == summary.number)
        {
            text.push_str(&format!("  <- used: {reason}"));
        }
        lines.push(text);
        for endpoint in &interface.endpoints {
            lines.push(format!(
                "  endpoint {:#04X} {} {}, packets of {} bytes",
                endpoint.address,
                if endpoint.input { "in" } else { "out" },
                endpoint.transfer_type,
                endpoint.max_packet_size
            ));
        }
    }
    if let Some((number, _)) = &details.chosen
        && !details
            .interfaces
            .iter()
            .any(|interface| interface.summary.number == *number)
    {
        lines.push(format!("would use interface {number}, which is not listed"));
    }
    lines
}

fn line(device: &PhoneDevice) -> String {
    let mut text = device.describe();
    if device.mode() == Some(PhoneMode::QualcommEmergency) {
        text.push_str(match device.qualcomm_stage(None) {
            Some(QualcommStage::Download) => " (waiting for a flash programmer)",
            Some(QualcommStage::Flash) => " (a flash programmer is running)",
            None => "",
        });
    }
    text.push_str(&format!(", {}", device.location()));
    text.push_str(&format!(", socket {}", device.socket()));
    if let Some(serial) = device.serial_number().filter(|serial| !serial.is_empty()) {
        text.push_str(&format!(", serial number {serial}"));
    }
    if let Some(driver) = device.driver() {
        text.push_str(&format!(", driver {driver}"));
    }
    text
}

/// Which phone a command works on and how long it waits for it.
#[derive(clap::Args)]
pub(crate) struct PhoneArgs {
    /// Seconds to wait for a phone to be plugged in
    #[arg(long, default_value_t = 60, value_name = "SECONDS")]
    wait: u64,
    /// The socket of the phone to use when more than one is plugged in, as `wpi devices` shows it
    #[arg(long, value_name = "SOCKET")]
    socket: Option<String>,
    /// Test Mode package (Secure WIM) for phones that load label mode over USB, when the
    /// repository has none for the firmware of the phone. It is added to the repository
    #[arg(long, value_name = "FILE")]
    test_mode_package: Option<PathBuf>,
}

/// A mode to switch a phone to, or off.
#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub(crate) enum ModeName {
    /// Windows
    Normal,
    /// The manufacturing operating system
    Label,
    /// The flash application
    Flash,
    /// The boot manager
    #[value(alias = "bootloader")]
    BootManager,
    /// The phone info application
    PhoneInfo,
    /// The storage of the phone as a disk
    MassStorage,
    /// Qualcomm emergency download mode
    Emergency,
    /// Switched off (from the flash application, the boot manager, the flashing platform or
    /// mass storage mode)
    #[value(alias = "shutdown")]
    Off,
}

impl ModeName {
    /// The mode, or `None` for switched off.
    fn mode(self) -> Option<Mode> {
        Some(match self {
            ModeName::Normal => Mode::Normal,
            ModeName::Label => Mode::Label,
            ModeName::Flash => Mode::Flash,
            ModeName::BootManager => Mode::BootManager,
            ModeName::PhoneInfo => Mode::PhoneInfo,
            ModeName::MassStorage => Mode::MassStorage,
            ModeName::Emergency => Mode::QualcommDownload,
            ModeName::Off => return None,
        })
    }
}

/// Finds the phone and says in which mode it is.
fn find(args: &PhoneArgs) -> Result<Lumia<UsbBus>, Box<dyn std::error::Error>> {
    let mut lumia = Lumia::new(UsbBus::new());
    if let Some(socket) = &args.socket {
        lumia.session_mut().follow(socket);
    }
    if lumia.session_mut().candidates()?.is_empty() && args.wait > 0 {
        println!("Waiting for a phone...");
    }
    lumia.set_find_timeout(Duration::from_secs(args.wait));
    let mode = lumia.connect()?;
    println!("Phone found in {mode} mode");
    Ok(lumia)
}

/// Runs `work` with the options of a mode switch that has every step the
/// original takes ([`SwitchHooks`]): the custom flash on the way to mass
/// storage mode, the diagnostic channel out of it, and the Test Mode
/// package from the repository or `--test-mode-package`. Each step is
/// printed.
pub(crate) fn with_switch_options<T>(
    test_mode_package: Option<&Path>,
    work: impl FnOnce(&mut SwitchOptions<'_>) -> Result<T, Box<dyn std::error::Error>>,
) -> Result<T, Box<dyn std::error::Error>> {
    let mut printer = Printer::new();
    let mut config = crate::flashparts::open_store()
        .map_err(|error| {
            eprintln!("The settings of the app cannot be read ({error}); going on without them");
        })
        .ok();
    let mut memory = MemoryStore::default();
    let store: &mut dyn ProfileStore = match config.as_mut() {
        Some(config) => config,
        None => &mut memory,
    };
    let package = test_mode_package.map(Path::to_path_buf);
    let result = {
        let mut hooks = SwitchHooks::new(&mut printer, store).with_test_mode_package_choice(
            move |phone_type, firmware| {
                if package.is_none() {
                    eprintln!(
                        "Label mode on this phone needs the Test Mode package (Secure WIM) for {phone_type} with firmware {firmware}; give it with --test-mode-package"
                    );
                }
                package.clone()
            },
        );
        let mut options = hooks.options();
        work(&mut options)
    };
    printer.end_progress();
    if let Some(error) = config.as_ref().and_then(|config| config.last_save_error()) {
        eprintln!("The repository could not be saved: {error}");
    }
    result
}

/// `phone-info`: what the flash application tells about the phone.
pub(crate) fn phone_info(args: &PhoneArgs) -> CliResult {
    let mut lumia = find(args)?;
    let info = with_switch_options(args.test_mode_package.as_deref(), |options| {
        Ok(lumia.phone_info(options)?)
    })?;
    for line in info.log_lines(LogAudience::Console) {
        println!("{line}");
    }
    Ok(())
}

/// `read-gpt`: the partition table of the phone.
pub(crate) fn read_gpt(args: &PhoneArgs) -> CliResult {
    let mut lumia = find(args)?;
    let gpt = with_switch_options(args.test_mode_package.as_deref(), |options| {
        Ok(lumia.read_gpt(options)?)
    })?;
    for partition in &gpt.partitions {
        println!(
            "{:<20}0x{:08X} - 0x{:08X}    {}",
            partition.name,
            partition.first_sector(),
            partition.last_sector(),
            partition.volume()
        );
    }
    Ok(())
}

/// `backup-gpt`: the partition table of the phone as a partition list in XML.
pub(crate) fn backup_gpt(args: &PhoneArgs, xml: &Path) -> CliResult {
    let mut lumia = find(args)?;
    let gpt = with_switch_options(args.test_mode_package.as_deref(), |options| {
        Ok(lumia.read_gpt(options)?)
    })?;
    crate::gpt::write_xml(xml, &gpt.partitions)?;
    println!("Partition table written to {}", xml.display());
    Ok(())
}

/// `flash-ffu`: writes a signed FFU image to the phone.
pub(crate) fn flash_ffu(args: &PhoneArgs, path: &Path) -> CliResult {
    // The image is read before the phone is touched, so that a bad file
    // costs nothing.
    let ffu = Ffu::open(path)?;
    println!("FFU file: {}", path.display());
    let mut lumia = find(args)?;
    let mut last = None;
    let mut show = |done: u64, total: u64| {
        let percentage = (done * 100).checked_div(total).unwrap_or(100);
        if last != Some(percentage) {
            last = Some(percentage);
            print!("\rFlashing FFU... {percentage}%");
            // Nothing can be done about a console that does not take output.
            let _ = std::io::stdout().flush();
        }
    };
    let report = with_switch_options(args.test_mode_package.as_deref(), |options| {
        Ok(lumia.flash_ffu(ffu, Some(&mut show), options)?)
    });
    println!();
    let report = report?;
    for line in report.info.log_lines(LogAudience::Console) {
        println!("{line}");
    }
    if report.signature_check_skipped {
        println!("The boot loader is not secure: the signature of the image was not checked");
    }
    println!("FFU flashed successfully");
    Ok(())
}

/// `test-programmer`: sends an emergency programmer and lets it restart the phone.
pub(crate) fn test_programmer(args: &PhoneArgs, path: &Path) -> CliResult {
    let programmer = std::fs::read(path)?;
    println!("Starting Firehose Test");
    let mut lumia = find(args)?;
    let test = with_switch_options(args.test_mode_package.as_deref(), |options| {
        Ok(lumia.test_programmer(&programmer, options)?)
    });
    match test {
        Ok(test) => {
            if let Some(info) = &test.info {
                for line in info.log_lines(LogAudience::Console) {
                    println!("{line}");
                }
            }
            println!("Emergency programmer test succeeded");
            Ok(())
        }
        Err(error) => {
            println!("Emergency programmer test failed");
            Err(error)
        }
    }
}

/// `switch-mode`: restarts the phone into another mode, or switches it off.
pub(crate) fn switch_mode(args: &PhoneArgs, mode: ModeName) -> CliResult {
    let mut lumia = find(args)?;
    with_switch_options(args.test_mode_package.as_deref(), |options| {
        match mode.mode() {
            Some(target) => {
                lumia.switch_to(target, options)?;
                println!("Phone is in {target} mode");
            }
            None => {
                lumia.switch_off(options)?;
                println!("Phone is switched off");
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_name_but_off_is_a_mode() {
        use clap::ValueEnum;
        for name in ModeName::value_variants() {
            assert_eq!(name.mode().is_none(), *name == ModeName::Off, "{name:?}");
        }
        assert_eq!(ModeName::Emergency.mode(), Some(Mode::QualcommDownload));
    }
}
