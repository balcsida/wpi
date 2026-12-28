//! Commands that back up the partitions of a phone in Mass Storage mode, or
//! of an image of its disk, to image files or to a ZIP archive (the backup
//! page of the original).
//!
//! On a phone, the phone is restarted in Mass Storage mode first, as the
//! original does, and stays in that mode afterwards. Its disk is only read.

use std::io::Write;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::Duration;

use wpi_backup::{
    Destination, Event, FAILURE_MESSAGE, FileTargets, Job, Plan, Report, backup_phone,
};
use wpi_core::{DISK_TIMEOUT, Lumia, Mode, UsbBus};
use wpi_storage::{Access, MassStorage, SECTOR_SIZE, StreamDisk, SystemDisks};

use crate::CliResult;

/// Where the partitions are read from, and whether to ask first.
#[derive(clap::Args)]
pub(crate) struct SourceArgs {
    /// Image file of the whole disk of a phone, in place of the phone
    #[arg(long, value_name = "FILE")]
    image: Option<PathBuf>,
    /// Seconds to wait for a phone to be plugged in
    #[arg(long, default_value_t = 60, value_name = "SECONDS")]
    wait: u64,
    /// The socket of the phone to use when more than one is plugged in, as `wpi devices` shows it
    #[arg(long, value_name = "SOCKET")]
    socket: Option<String>,
    /// Test Mode package (Secure WIM) for phones that load label mode over USB, when the
    /// repository has none for the firmware of the phone
    #[arg(long, value_name = "FILE")]
    test_mode_package: Option<PathBuf>,
    /// Start without asking first
    #[arg(long)]
    yes: bool,
}

/// The commands of this module.
#[derive(clap::Subcommand)]
pub(crate) enum BackupCommand {
    /// Back up EFIESP, MainOS and Data of the phone to image files. The phone is restarted in
    /// Mass Storage mode
    Backup {
        /// Image file for the partition EFIESP
        #[arg(long, value_name = "FILE")]
        efiesp: Option<PathBuf>,
        /// Image file for the partition MainOS
        #[arg(long, value_name = "FILE")]
        main_os: Option<PathBuf>,
        /// Image file for the partition Data
        #[arg(long, value_name = "FILE")]
        data: Option<PathBuf>,
        #[command(flatten)]
        source: SourceArgs,
    },

    /// Back up the partitions of the operating system and the partition table of the phone to a
    /// ZIP archive. The custom ROM flash does not take such an archive yet. The phone is restarted
    /// in Mass Storage mode
    #[command(name = "backup-archive")]
    BackupArchive {
        /// ZIP archive to write
        archive: PathBuf,
        #[command(flatten)]
        source: SourceArgs,
    },

    /// Back up the provisioning partitions of the phone (calibration, keys, UEFI variables) to a
    /// ZIP archive. The phone is restarted in Mass Storage mode
    #[command(name = "backup-archive-provisioning")]
    BackupArchiveProvisioning {
        /// ZIP archive to write
        archive: PathBuf,
        #[command(flatten)]
        source: SourceArgs,
    },
}

/// Runs a command of this module.
pub(crate) fn run(command: BackupCommand) -> CliResult {
    let (job, source) = match command {
        BackupCommand::Backup {
            efiesp,
            main_os,
            data,
            source,
        } => {
            let targets = FileTargets {
                efiesp,
                main_os,
                data,
            };
            if targets.chosen().is_empty() {
                return Err(
                    "give a file for at least one partition: --efiesp, --main-os or --data".into(),
                );
            }
            (Job::Files(targets), source)
        }
        BackupCommand::BackupArchive { archive, source } => (Job::Archive(archive), source),
        BackupCommand::BackupArchiveProvisioning { archive, source } => {
            (Job::ProvisioningArchive(archive), source)
        }
    };
    match &source.image {
        Some(image) => on_image(image, &job, source.yes),
        None => on_phone(&source, &job),
    }
}

fn on_image(image: &Path, job: &Job, yes: bool) -> CliResult {
    let mut storage = MassStorage::new(StreamDisk::open_image(image, Access::Read)?);
    let plan = Plan::for_job(&storage.read_gpt()?, job)?;
    let mut changes = destinations(job);
    changes.push(String::new());
    changes.extend(describe(&plan));
    for name in plan.encrypted_partitions(&mut storage)? {
        changes.push(format!(
            "{name} is encrypted with BitLocker: the copy can only be used on this phone"
        ));
    }
    confirm(yes, &changes)?;
    let mut printer = Printer::default();
    let result = wpi_backup::run(&mut storage, job, &mut printer.handler());
    printer.end_line();
    finish(&result);
    result?;
    Ok(())
}

fn on_phone(source: &SourceArgs, job: &Job) -> CliResult {
    let mut lumia = Lumia::new(UsbBus::new());
    if let Some(socket) = &source.socket {
        lumia.session_mut().follow(socket);
    }
    if lumia.session_mut().candidates()?.is_empty() && source.wait > 0 {
        println!("Waiting for a phone...");
    }
    lumia.set_find_timeout(Duration::from_secs(source.wait));
    let mode = lumia.connect()?;
    println!("Phone found in {mode} mode");

    let mut changes = destinations(job);
    if mode != Mode::MassStorage {
        changes.push("The phone is restarted in Mass Storage mode, and stays in it".to_owned());
    }
    confirm(source.yes, &changes)?;

    let opener = SystemDisks::new();
    let mut printer = Printer::default();
    let result =
        crate::phone::with_switch_options(source.test_mode_package.as_deref(), |options| {
            Ok(backup_phone(
                &mut lumia,
                &opener,
                job,
                options,
                DISK_TIMEOUT,
                &mut printer.handler(),
            )?)
        });
    printer.end_line();
    let report = match result {
        Ok(report) => report,
        // The original shows the error of a failed mode switch as it is, and
        // its closing message only for the backup itself.
        Err(error) => {
            if !matches!(
                error.downcast_ref::<wpi_backup::Error>(),
                None | Some(wpi_backup::Error::Phone(_))
            ) {
                println!("{FAILURE_MESSAGE}");
            }
            return Err(error);
        }
    };
    println!("Phone disk: {}", report.disk.display());
    println!("{}", report.report.message);
    println!(
        "The phone is still in Mass Storage mode. Restart it with `wpi switch-mode normal`. If it stays, press and hold its power button for about 10 seconds until it vibrates."
    );
    Ok(())
}

/// The files that the backup writes.
fn destinations(job: &Job) -> Vec<String> {
    let replaced = |path: &Path| {
        if path.exists() {
            " (the file that is there is replaced)"
        } else {
            ""
        }
    };
    match job {
        Job::Files(targets) => targets
            .chosen()
            .into_iter()
            .map(|(name, path)| {
                format!(
                    "{}: written with partition {name}{}",
                    path.display(),
                    replaced(path)
                )
            })
            .collect(),
        Job::Archive(path) => vec![format!(
            "{}: written with the partition table and the partitions of the operating system{}",
            path.display(),
            replaced(path)
        )],
        Job::ProvisioningArchive(path) => vec![format!(
            "{}: written with the provisioning partitions{}",
            path.display(),
            replaced(path)
        )],
    }
}

/// The partitions of a plan, one line each.
fn describe(plan: &Plan) -> Vec<String> {
    let mut lines = Vec::new();
    if plan.with_partition_list {
        lines.push(format!(
            "{}: the partition table",
            wpi_backup::PARTITIONS_XML
        ));
    }
    for item in &plan.items {
        let target = match &item.destination {
            Destination::File(path) => path.display().to_string(),
            Destination::Entry(name) => name.clone(),
        };
        let from = if item.partition == item.stored_as {
            String::new()
        } else {
            format!(", read from {}", item.partition)
        };
        lines.push(format!(
            "{target}: {} ({}){from}",
            item.stored_as,
            size_text(item.sector_count)
        ));
    }
    lines.push(format!("In all {}", size_text(plan.total_sectors)));
    lines
}

fn size_text(sectors: u64) -> String {
    let bytes = sectors.saturating_mul(SECTOR_SIZE as u64);
    if bytes >= 1 << 30 {
        format!("{:.1} GiB", bytes as f64 / (1u64 << 30) as f64)
    } else if bytes >= 1 << 20 {
        format!("{:.1} MiB", bytes as f64 / (1u64 << 20) as f64)
    } else {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    }
}

fn finish(result: &Result<Report, wpi_backup::Error>) {
    match result {
        Ok(report) => println!("{}", report.message),
        Err(_) => println!("{FAILURE_MESSAGE}"),
    }
}

/// Prints the messages of the backup, and the progress on one line.
#[derive(Default)]
struct Printer {
    percentage: Option<u64>,
}

impl Printer {
    fn handler(&mut self) -> impl FnMut(Event<'_>) -> ControlFlow<()> + '_ {
        move |event| {
            match event {
                Event::Message(message) => {
                    self.end_line();
                    println!("{message}");
                }
                Event::Progress {
                    sectors_done,
                    sectors_total,
                } => {
                    let percentage = (sectors_done * 100)
                        .checked_div(sectors_total)
                        .unwrap_or(100);
                    if self.percentage != Some(percentage) {
                        self.percentage = Some(percentage);
                        print!("\r{percentage}%");
                        // Nothing can be done about a console that does not take output.
                        let _ = std::io::stdout().flush();
                    }
                }
                Event::Written(path) => {
                    self.end_line();
                    println!("Written: {}", path.display());
                }
            }
            ControlFlow::Continue(())
        }
    }

    fn end_line(&mut self) {
        if self.percentage.take().is_some() {
            println!();
        }
    }
}

/// Asks before starting, unless `--yes` was given.
fn confirm(yes: bool, changes: &[String]) -> CliResult {
    println!("This will do:");
    for line in changes {
        if line.is_empty() {
            println!();
        } else {
            println!("  {line}");
        }
    }
    if yes {
        return Ok(());
    }
    print!("Continue? [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    if matches!(answer.trim(), "y" | "Y" | "yes" | "Yes") {
        Ok(())
    } else {
        Err("nothing was done".into())
    }
}
