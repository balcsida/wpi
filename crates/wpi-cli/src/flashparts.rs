//! Commands that write to the phone through its flash application: a
//! partition, raw sectors, the partition table, the NV variables, and the
//! search for a flashing profile, a custom ROM, and the images of EFIESP,
//! MainOS and Data.
//!
//! Each says what it is going to write and asks before it starts, unless
//! `--yes` is given.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use wpi_core::{Mode, Session, UsbBus};
use wpi_repo::{Config, Locations};
use wpi_unlock::{
    ConfigStore, Event, FindProfileOutcome, Flasher, Host, PartitionImages, RomArchive, SwitchHooks,
};

use crate::CliResult;

/// The phone, and whether to ask before writing.
#[derive(clap::Args)]
pub(crate) struct Target {
    /// Seconds to wait for a phone to be plugged in
    #[arg(long, default_value_t = 60, value_name = "SECONDS")]
    wait: u64,
    /// The socket of the phone to use when more than one is plugged in, as `wpi devices` shows it
    #[arg(long, value_name = "SOCKET")]
    socket: Option<String>,
    /// Write without asking first
    #[arg(long)]
    yes: bool,
}

/// The commands of this module.
#[derive(clap::Subcommand)]
pub(crate) enum FlashCommand {
    /// Write an image over a partition of the phone. The phone restarts first
    #[command(name = "flash-partition", alias = "flashpartition")]
    FlashPartition {
        /// Name of the partition, as in the partition table of the phone
        partition: String,
        /// Raw image with exactly the size of the partition
        file: PathBuf,
        /// FFU image of the phone, for phones that need the older flash method
        ffu: Option<PathBuf>,
        #[command(flatten)]
        target: Target,
    },

    /// Write an image over a partition of the phone without restarting it first
    #[command(
        name = "flash-partition-immediately",
        alias = "flashpartitionimmediately"
    )]
    FlashPartitionImmediately {
        /// Name of the partition, as in the partition table of the phone
        partition: String,
        /// Raw image with exactly the size of the partition
        file: PathBuf,
        /// FFU image of the phone
        ffu: PathBuf,
        #[command(flatten)]
        target: Target,
    },

    /// Write a file to the disk of the phone from a sector on
    #[command(name = "flash-raw", alias = "flashraw")]
    FlashRaw {
        /// First sector, decimal or hexadecimal with 0x
        #[arg(value_parser = parse_sector)]
        start_sector: u64,
        /// The data to write
        file: PathBuf,
        /// FFU image of the phone, for phones that need the older flash method
        ffu: Option<PathBuf>,
        #[command(flatten)]
        target: Target,
    },

    /// Merge a partition list into the partition table of the phone and write it
    #[command(name = "restore-gpt", alias = "restoregpt")]
    RestoreGpt {
        /// XML file with the partitions
        xml: PathBuf,
        #[command(flatten)]
        target: Target,
    },

    /// Erase the NV variables of the phone; the old ones stay in a partition of their own
    #[command(name = "clear-nv", alias = "clearnv")]
    ClearNv {
        /// FFU image of the phone, for the older flash method
        ffu: Option<PathBuf>,
        #[command(flatten)]
        target: Target,
    },

    /// Turn Secure Boot off in the NV variables, so that test-signed code runs
    #[command(name = "enable-test-signing", alias = "enabletestsigning")]
    EnableTestSigning {
        /// FFU image of the phone, for the older flash method
        ffu: Option<PathBuf>,
        #[command(flatten)]
        target: Target,
    },

    /// Like enable-test-signing, without restarting the phone first
    #[command(
        name = "enable-test-signing-no-restart",
        alias = "enabletestsigningnorestart"
    )]
    EnableTestSigningNoRestart {
        /// FFU image of the phone, for the older flash method
        ffu: Option<PathBuf>,
        #[command(flatten)]
        target: Target,
    },

    /// Find and save the settings with which the older flash method works on this phone
    #[command(name = "find-flashing-profile", alias = "findflashingprofile")]
    FindFlashingProfile {
        /// FFU image of the phone
        ffu: Option<PathBuf>,
        #[command(flatten)]
        target: Target,
    },

    /// Like find-flashing-profile, with the experimental search
    #[command(
        name = "find-flashing-profile-experimental",
        alias = "findflashingprofileexperimental"
    )]
    FindFlashingProfileExperimental {
        /// FFU image of the phone
        ffu: Option<PathBuf>,
        #[command(flatten)]
        target: Target,
    },

    /// Like find-flashing-profile, without restarting the phone first
    #[command(
        name = "find-flashing-profile-no-restart",
        alias = "findflashingprofilenorestart"
    )]
    FindFlashingProfileNoRestart {
        /// FFU image of the phone
        ffu: Option<PathBuf>,
        #[command(flatten)]
        target: Target,
    },

    /// Flash a custom ROM: the partition images in a ZIP archive, with its Partitions.xml if
    /// it has one. The phone restarts first
    #[command(name = "flash-custom-rom", alias = "flashcustomrom")]
    FlashCustomRom {
        /// ZIP archive with partition images, raw or compressed, named after their partitions
        archive: PathBuf,
        #[command(flatten)]
        target: Target,
    },

    /// Flash images of EFIESP, MainOS and Data. MainOS and Data are moved to make room
    /// when one of them grows
    #[command(name = "flash-partitions", alias = "flashpartitions")]
    FlashPartitions {
        /// Image of EFIESP
        #[arg(long, value_name = "FILE")]
        efiesp: Option<PathBuf>,
        /// Image of MainOS
        #[arg(long = "main-os", alias = "mainos", value_name = "FILE")]
        main_os: Option<PathBuf>,
        /// Image of Data
        #[arg(long, value_name = "FILE")]
        data: Option<PathBuf>,
        #[command(flatten)]
        target: Target,
    },
}

/// `<decimal>` or `0x<hex>`, as the original takes the start sector.
fn parse_sector(text: &str) -> Result<u64, String> {
    let parsed = match text.get(..2) {
        Some(prefix) if prefix.eq_ignore_ascii_case("0x") => {
            u64::from_str_radix(text.get(2..).unwrap_or_default(), 16)
        }
        _ => text.parse(),
    };
    parsed.map_err(|error| format!("not a sector number: {error}"))
}

/// Prints what the custom flash tells.
pub(crate) struct Printer {
    progress_shown: bool,
}

impl Printer {
    pub(crate) fn new() -> Self {
        Printer {
            progress_shown: false,
        }
    }

    pub(crate) fn end_progress(&mut self) {
        if self.progress_shown {
            println!();
            self.progress_shown = false;
        }
    }
}

impl Host for Printer {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Status {
                message, detail, ..
            } => {
                if message.is_none() && detail.is_none() {
                    return;
                }
                self.end_progress();
                if let Some(message) = message {
                    println!("{message}");
                }
                if let Some(detail) = detail {
                    println!("  {detail}");
                }
            }
            Event::Attempt { number, maximum } => {
                self.end_progress();
                println!("Attempt {number} of {maximum}");
            }
            Event::Progress { done, total } => {
                let percent = (done * 100).checked_div(total).unwrap_or(100);
                print!("\r{percent:3}%");
                let _ = std::io::stdout().flush();
                self.progress_shown = true;
            }
            Event::ManualReset(reason) => {
                self.end_progress();
                // The bell of the terminal: someone who looks elsewhere hears
                // that the program waits. Not into a file or a pipe.
                if std::io::stderr().is_terminal() {
                    eprint!("\x07");
                }
                println!("You need to restart the phone by hand now!");
                println!("  {}", wpi_unlock::MANUAL_RESET_HOW);
                println!("  {}", reason.text());
            }
            Event::Log(line) => {
                self.end_progress();
                println!("{line}");
            }
        }
    }
}

/// Asks before writing, unless `--yes` was given.
fn confirm(target: &Target, what: &[String]) -> CliResult {
    println!("This will write to the phone:");
    for line in what {
        println!("  {line}");
    }
    crate::sharing::announce();
    if target.yes {
        return Ok(());
    }
    print!("Continue? [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    if matches!(answer.trim(), "y" | "Y" | "yes" | "Yes") {
        Ok(())
    } else {
        Err("nothing was written".into())
    }
}

fn file_size(path: &Path) -> Result<u64, std::io::Error> {
    Ok(std::fs::metadata(path)?.len())
}

/// The settings of the app, where the profiles and the repository are, with
/// the shared profiles.
pub(crate) fn open_store() -> Result<ConfigStore, Box<dyn std::error::Error>> {
    let places = Locations::find()?;
    let path = places.config_file;
    let config = if path.exists() {
        Config::load(&path)?
    } else {
        Config::default()
    };
    let sharing = crate::sharing::open(&places.settings_file);
    Ok(ConfigStore::new(config, Some(&path))
        .with_sharing(Arc::new(sharing))
        .with_wdrt_folder(places.wdrt_ffu_folder))
}

fn ffu_line(ffu: Option<&Path>) -> String {
    match ffu {
        Some(path) => format!("Headers are borrowed from {} where the older flash method is needed", path.display()),
        None => "Headers are borrowed from an FFU image of the repository where the older flash method is needed".to_owned(),
    }
}

/// Runs a command.
pub(crate) fn run(command: FlashCommand) -> CliResult {
    let mut printer = Printer {
        progress_shown: false,
    };
    let mut store = open_store()?;
    let result = run_with(command, &mut printer, &mut store);
    printer.end_progress();
    if let Some(error) = store.last_save_error() {
        eprintln!("The flashing profile could not be saved: {error}");
    }
    result
}

/// A phone on the USB bus, as a session found it.
type Connected = (
    Session<UsbBus>,
    wpi_core::Phone<<UsbBus as wpi_core::Bus>::Link>,
);

/// Finds the phone. Nothing is sent to it but the question which
/// application runs, as every command of this tool does.
fn connect(target: &Target) -> Result<Connected, Box<dyn std::error::Error>> {
    let mut session = Session::new(UsbBus::new());
    if let Some(socket) = &target.socket {
        session.follow(socket);
    }
    let found = session.connect(Duration::from_secs(target.wait))?;
    Ok((session, found.phone))
}

fn run_with(command: FlashCommand, printer: &mut Printer, store: &mut ConfigStore) -> CliResult {
    let restart_line =
        "The phone restarts several times; keep it connected until this ends".to_owned();
    match command {
        FlashCommand::FlashPartition {
            partition,
            file,
            ffu,
            target,
        } => flash_partition(
            &partition,
            &file,
            ffu.as_deref(),
            &target,
            true,
            printer,
            store,
        ),
        FlashCommand::FlashPartitionImmediately {
            partition,
            file,
            ffu,
            target,
        } => flash_partition(
            &partition,
            &file,
            Some(&ffu),
            &target,
            false,
            printer,
            store,
        ),
        FlashCommand::FlashRaw {
            start_sector,
            file,
            ffu,
            target,
        } => {
            confirm(
                &target,
                &[
                    format!(
                        "{} (0x{:X} bytes) from sector 0x{start_sector:X} on",
                        file.display(),
                        file_size(&file)?
                    ),
                    ffu_line(ffu.as_deref()),
                    restart_line,
                ],
            )?;
            let (mut session, phone) = connect(&target)?;
            let mut flasher = Flasher::new(printer, store);
            flasher.flash_raw(
                &mut session,
                phone,
                ffu.as_deref(),
                start_sector,
                &file,
                true,
            )?;
            Ok(())
        }
        FlashCommand::RestoreGpt { xml, target } => {
            let text = std::fs::read_to_string(&xml)?;
            confirm(
                &target,
                &[
                    format!("The partition table, merged with {}", xml.display()),
                    restart_line,
                ],
            )?;
            let (mut session, phone) = connect(&target)?;
            let mut flasher = Flasher::new(printer, store);
            flasher.restore_gpt(&mut session, phone, &text)?;
            Ok(())
        }
        FlashCommand::ClearNv { ffu, target } => {
            confirm(
                &target,
                &[
                    "Zeros over UEFI_BS_NV, the NV variables; the old ones are kept as BACKUP_BS_NV".to_owned(),
                    ffu_line(ffu.as_deref()),
                    restart_line,
                ],
            )?;
            let (mut session, phone) = connect(&target)?;
            let mut flasher = Flasher::new(printer, store);
            flasher.clear_nv(&mut session, phone, ffu.as_deref(), true)?;
            Ok(())
        }
        FlashCommand::EnableTestSigning { ffu, target } => {
            enable_test_signing(ffu.as_deref(), &target, true, printer, store)
        }
        FlashCommand::EnableTestSigningNoRestart { ffu, target } => {
            enable_test_signing(ffu.as_deref(), &target, false, printer, store)
        }
        FlashCommand::FindFlashingProfile { ffu, target } => {
            find_flashing_profile(ffu.as_deref(), &target, true, false, printer, store)
        }
        FlashCommand::FindFlashingProfileExperimental { ffu, target } => {
            find_flashing_profile(ffu.as_deref(), &target, true, true, printer, store)
        }
        FlashCommand::FindFlashingProfileNoRestart { ffu, target } => {
            find_flashing_profile(ffu.as_deref(), &target, false, false, printer, store)
        }
        FlashCommand::FlashCustomRom { archive, target } => {
            flash_custom_rom(&archive, &target, printer, store)
        }
        FlashCommand::FlashPartitions {
            efiesp,
            main_os,
            data,
            target,
        } => flash_partitions(
            &PartitionImages {
                efiesp: efiesp.as_deref(),
                main_os: main_os.as_deref(),
                data: data.as_deref(),
            },
            &target,
            printer,
            store,
        ),
    }
}

fn flash_partition(
    partition: &str,
    file: &Path,
    ffu: Option<&Path>,
    target: &Target,
    restart_first: bool,
    printer: &mut Printer,
    store: &mut ConfigStore,
) -> CliResult {
    let mut lines = vec![
        format!(
            "{} (0x{:X} bytes) over the partition {partition}",
            file.display(),
            file_size(file)?
        ),
        ffu_line(ffu),
    ];
    if partition.eq_ignore_ascii_case("EFIESP") {
        lines.push(
            "For EFIESP the partition table gets or loses the IS_UNLOCKED marker to fit the image"
                .to_owned(),
        );
    }
    lines.push("The phone restarts several times; keep it connected until this ends".to_owned());
    confirm(target, &lines)?;
    let (mut session, phone) = connect(target)?;
    let mut flasher = Flasher::new(printer, store);
    flasher.flash_partition(&mut session, phone, ffu, partition, file, restart_first)?;
    Ok(())
}

fn enable_test_signing(
    ffu: Option<&Path>,
    target: &Target,
    restart_first: bool,
    printer: &mut Printer,
    store: &mut ConfigStore,
) -> CliResult {
    confirm(
        target,
        &[
            "NV variables with Secure Boot off over UEFI_BS_NV; the old ones are kept as BACKUP_BS_NV".to_owned(),
            ffu_line(ffu),
            "The phone restarts several times; keep it connected until this ends".to_owned(),
        ],
    )?;
    let (mut session, phone) = connect(target)?;
    let mut flasher = Flasher::new(printer, store);
    flasher.enable_test_signing(&mut session, phone, ffu, restart_first)?;
    Ok(())
}

fn find_flashing_profile(
    ffu: Option<&Path>,
    target: &Target,
    restart_first: bool,
    experimental: bool,
    printer: &mut Printer,
    store: &mut ConfigStore,
) -> CliResult {
    confirm(
        target,
        &[
            "Flash commands with the phone's own partition table, as often as the search needs; phones with an unlocked boot loader are told not to write".to_owned(),
            ffu_line(ffu),
            "The phone restarts many times; keep it connected until this ends".to_owned(),
        ],
    )?;
    let (mut session, phone) = connect(target)?;
    let mut flasher = Flasher::new(printer, store);
    let (outcome, _) =
        flasher.find_flashing_profile(&mut session, phone, ffu, restart_first, experimental)?;
    if outcome == FindProfileOutcome::Found {
        println!("The flashing profile was saved.");
    }
    Ok(())
}

/// Finds the phone and brings it to flash mode, with every step of a mode
/// switch that the original has (out of mass storage mode, for one).
fn connect_in_flash_mode(
    target: &Target,
    printer: &mut Printer,
    store: &mut ConfigStore,
) -> Result<Connected, Box<dyn std::error::Error>> {
    let (mut session, phone) = connect(target)?;
    let phone = {
        let mut hooks = SwitchHooks::new(printer, store);
        let mut options = hooks.options();
        wpi_core::switch_to(&mut session, phone, Mode::Flash, &mut options)?
    };
    Ok((session, phone))
}

/// `flashcustomrom`.
fn flash_custom_rom(
    archive: &Path,
    target: &Target,
    printer: &mut Printer,
    store: &mut ConfigStore,
) -> CliResult {
    // The archive is checked before the phone is touched.
    let rom = RomArchive::open(archive)?;
    let mut lines: Vec<String> = rom
        .entries()
        .iter()
        .map(|entry| {
            format!(
                "{} (0x{:X} bytes) over the partition {}, if the phone has one",
                entry.name, entry.size, entry.partition
            )
        })
        .collect();
    if rom.partitions_xml().is_some() {
        lines.push(format!(
            "The partition table, merged with the {} of the archive",
            wpi_unlock::PARTITIONS_XML
        ));
    } else {
        lines.push(
            "The partition table, where partitions take the length of their images".to_owned(),
        );
    }
    lines.push(
        "For EFIESP the partition table gets or loses the IS_UNLOCKED marker to fit the image"
            .to_owned(),
    );
    lines.push("The phone restarts several times; keep it connected until this ends".to_owned());
    confirm(target, &lines)?;
    let (mut session, phone) = connect_in_flash_mode(target, printer, store)?;
    let mut flasher = Flasher::new(printer, store);
    flasher.flash_custom_rom(&mut session, phone, archive)?;
    Ok(())
}

/// `flash-partitions` (the "Flash partitions" page of the original).
fn flash_partitions(
    images: &PartitionImages<'_>,
    target: &Target,
    printer: &mut Printer,
    store: &mut ConfigStore,
) -> CliResult {
    let mut lines = Vec::new();
    for (name, path) in [
        ("EFIESP", images.efiesp),
        ("MainOS", images.main_os),
        ("Data", images.data),
    ] {
        if let Some(path) = path {
            lines.push(format!(
                "{} (0x{:X} bytes) over the partition {name}",
                path.display(),
                file_size(path)?
            ));
        }
    }
    if lines.is_empty() {
        return Err("give at least one of --efiesp, --main-os and --data".into());
    }
    lines.push(
        "The partition table, where MainOS and Data need more room or EFIESP changes the IS_UNLOCKED marker"
            .to_owned(),
    );
    lines.push("The phone restarts several times; keep it connected until this ends".to_owned());
    confirm(target, &lines)?;
    let (mut session, phone) = connect_in_flash_mode(target, printer, store)?;
    let mut flasher = Flasher::new(printer, store);
    flasher.flash_partitions(&mut session, phone, images)?;
    println!("Flash successful! Make sure you disable Windows Update on the phone!");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sectors_are_read_like_the_original() {
        assert_eq!(parse_sector("4096"), Ok(4096));
        assert_eq!(parse_sector("0x1000"), Ok(0x1000));
        assert_eq!(parse_sector("0X1a"), Ok(0x1A));
        assert!(parse_sector("1000h").is_err());
        assert!(parse_sector("0x").is_err());
    }
}
