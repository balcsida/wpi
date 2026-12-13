//! The unlock and the relock of the boot loader, the changes that go with
//! them in mass storage mode, and the restore of the partition table through
//! an emergency loader: the commands `unlockbootloader`, `relockphone`,
//! `fixbootafterunlockingbootloader`, `enablerootaccess` and
//! `restoregptusingedl` of the original, and the Root Access page.
//!
//! Each says what it is going to change and asks before it starts, unless
//! `--yes` is given. Files that are not given are taken from the repository,
//! as the original does.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

use wpi_core::{Mode, Session, UsbBus};
use wpi_imagepatch::VolumeAccess;
use wpi_storage::SystemDisks;
use wpi_unlock::{ConfigStore, Done, Generation, PhoneFacts, ProfileStore, SwitchHooks};

use crate::CliResult;
use crate::flashparts::{Printer, open_store};

/// The phone, and whether to ask before changing it.
#[derive(clap::Args)]
pub(crate) struct PhoneTarget {
    /// Seconds to wait for a phone to be plugged in
    #[arg(long, default_value_t = 60, value_name = "SECONDS")]
    wait: u64,
    /// The socket of the phone to use when more than one is plugged in, as `wpi devices` shows it
    #[arg(long, value_name = "SOCKET")]
    socket: Option<String>,
    /// Change the phone without asking first
    #[arg(long)]
    yes: bool,
}

/// How the volumes of the phone are reached in mass storage mode.
#[derive(clap::Args)]
pub(crate) struct Volumes {
    /// Folder where the operating system mounted the volumes of the phone (with EFIESP and
    /// MainOS below it). Without it the volumes are read from the partitions of the disk,
    /// which needs the disk to have no mounted volumes
    #[arg(long, value_name = "FOLDER")]
    mounted: Option<PathBuf>,
}

impl Volumes {
    fn access(&self) -> VolumeAccess {
        match &self.mounted {
            Some(root) => VolumeAccess::Mounted(root.clone()),
            None => VolumeAccess::Partitions,
        }
    }
}

/// The commands of this module.
#[derive(clap::Subcommand)]
pub(crate) enum UnlockCommand {
    /// Unlock the boot loader of the phone (the UEFI Secure Boot hack). The FFU images may
    /// be given in any order: one for the phone (the profile FFU) and one whose OS version
    /// the unlock supports (the donor FFU). What is missing is taken from the repository
    #[command(name = "unlock-bootloader", alias = "unlockbootloader")]
    UnlockBootloader {
        /// Up to two FFU images
        #[arg(num_args = 0..=2)]
        ffus: Vec<PathBuf>,
        #[command(flatten)]
        volumes: Volumes,
        #[command(flatten)]
        target: PhoneTarget,
    },

    /// Undo the unlock of the boot loader. The FFU image for the phone is taken from the
    /// repository when it is not given
    #[command(name = "relock-phone", alias = "relockphone")]
    RelockPhone {
        /// Up to two FFU images; the first one for the phone is taken
        #[arg(num_args = 0..=2)]
        ffus: Vec<PathBuf>,
        #[command(flatten)]
        volumes: Volumes,
        #[command(flatten)]
        target: PhoneTarget,
    },

    /// Switch the phone to mass storage mode and patch the boot files of MainOS after the
    /// boot loader was unlocked. The phone is left in mass storage mode
    #[command(name = "fix-boot-after-unlock")]
    FixBootAfterUnlock {
        #[command(flatten)]
        volumes: Volumes,
        #[command(flatten)]
        target: PhoneTarget,
    },

    /// Switch the phone to mass storage mode and enable Root Access, as the Root Access
    /// page of the original does. The boot loader must be unlocked
    #[command(name = "enable-root-access-on-phone")]
    EnableRootAccessOnPhone {
        #[command(flatten)]
        volumes: Volumes,
        #[command(flatten)]
        target: PhoneTarget,
    },

    /// Switch the phone to mass storage mode and undo Root Access
    #[command(name = "disable-root-access-on-phone")]
    DisableRootAccessOnPhone {
        #[command(flatten)]
        volumes: Volumes,
        #[command(flatten)]
        target: PhoneTarget,
    },

    /// Write a partition table at sector 1 through an emergency loader. For phones of
    /// Bootloader Spec A whose partition table is broken
    #[command(name = "restore-gpt-edl", alias = "restoregptusingedl")]
    RestoreGptEdl {
        /// The sectors of the partition table, without the sector 0 before them
        gpt: PathBuf,
        /// Folder with the emergency loaders (.hex or .mbn)
        loaders: PathBuf,
        #[command(flatten)]
        target: PhoneTarget,
    },
}

/// Asks before changing the phone, unless `--yes` was given.
fn confirm(target: &PhoneTarget, what: &[String]) -> CliResult {
    println!("This will change the phone:");
    for line in what {
        println!("  {line}");
    }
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
        Err("nothing was changed".into())
    }
}

/// A phone on the USB bus.
type Phone = wpi_core::Phone<<UsbBus as wpi_core::Bus>::Link>;

/// A phone on the USB bus, as a session found it.
type Connected = (Session<UsbBus>, Phone);

/// Finds the phone. Nothing is sent to it but the question which
/// application runs.
fn connect(target: &PhoneTarget) -> Result<Connected, Box<dyn std::error::Error>> {
    let mut session = Session::new(UsbBus::new());
    if let Some(socket) = &target.socket {
        session.follow(socket);
    }
    let found = session.connect(Duration::from_secs(target.wait))?;
    Ok((session, found.phone))
}

fn report<L>(done: &Done<L>) {
    println!("{}", done.message);
    if let Some(detail) = done.detail {
        println!("  {detail}");
    }
}

/// Runs a command.
pub(crate) fn run(command: UnlockCommand) -> CliResult {
    let mut printer = Printer::new();
    let mut store = open_store()?;
    let result = run_with(command, &mut printer, &mut store);
    printer.end_progress();
    if let Some(error) = store.last_save_error() {
        eprintln!("The flashing profile could not be saved: {error}");
    }
    result
}

fn run_with(command: UnlockCommand, printer: &mut Printer, store: &mut ConfigStore) -> CliResult {
    let restarts = "The phone restarts several times; keep it connected until this ends";
    match command {
        UnlockCommand::UnlockBootloader {
            ffus,
            volumes,
            target,
        } => unlock_bootloader(&ffus, &volumes, &target, printer, store),
        UnlockCommand::RelockPhone {
            ffus,
            volumes,
            target,
        } => relock_phone(&ffus, &volumes, &target, printer, store),
        UnlockCommand::FixBootAfterUnlock { volumes, target } => {
            confirm(
                &target,
                &[
                    "The phone goes to mass storage mode and stays there".to_owned(),
                    "SecureBootHack-MainOS: the boot files of MainOS are patched".to_owned(),
                ],
            )?;
            let (mut session, phone) = connect(&target)?;
            let mut hooks = SwitchHooks::new(printer, store);
            let done = wpi_unlock::fix_boot(
                &mut hooks,
                &mut session,
                phone,
                &SystemDisks::new(),
                &volumes.access(),
            )?;
            drop(hooks);
            report(&done);
            Ok(())
        }
        UnlockCommand::EnableRootAccessOnPhone { volumes, target } => {
            confirm(
                &target,
                &[
                    "The phone goes to mass storage mode and stays there".to_owned(),
                    "SecureBootHack-V1-EFIESP on EFIESP, unless the phone has the boot manager of Bootloader Spec B or the unlock of version 1.1".to_owned(),
                    "RootAccess-MainOS and SecureBootHack-MainOS on MainOS".to_owned(),
                ],
            )?;
            let (mut session, phone) = connect(&target)?;
            let mut hooks = SwitchHooks::new(printer, store);
            let done = wpi_unlock::enable_root_access(
                &mut hooks,
                &mut session,
                phone,
                &SystemDisks::new(),
                &volumes.access(),
            )?;
            drop(hooks);
            report(&done);
            Ok(())
        }
        UnlockCommand::DisableRootAccessOnPhone { volumes, target } => {
            confirm(
                &target,
                &[
                    "The phone goes to mass storage mode and stays there".to_owned(),
                    "The files that Root Access patched are put back".to_owned(),
                ],
            )?;
            let (mut session, phone) = connect(&target)?;
            let mut hooks = SwitchHooks::new(printer, store);
            let done = wpi_unlock::disable_root_access(
                &mut hooks,
                &mut session,
                phone,
                &SystemDisks::new(),
                &volumes.access(),
            )?;
            drop(hooks);
            report(&done);
            Ok(())
        }
        UnlockCommand::RestoreGptEdl {
            gpt,
            loaders,
            target,
        } => {
            let table = std::fs::read(&gpt)?;
            confirm(
                &target,
                &[
                    "The phone goes to emergency download mode and gets a loader from the folder"
                        .to_owned(),
                    format!(
                        "{} is written from sector 1 on (0x41FF bytes at most)",
                        gpt.display()
                    ),
                    restarts.to_owned(),
                ],
            )?;
            let (mut session, phone) = connect(&target)?;
            let mut hooks = SwitchHooks::new(printer, store);
            let done = wpi_unlock::restore_gpt_with_loader(
                &mut hooks,
                &mut session,
                phone,
                &table,
                &loaders,
            )?;
            drop(hooks);
            report(&done);
            Ok(())
        }
    }
}

/// Switches the phone to flash mode and finds out what it is, reading only.
fn flash_mode_facts(
    target: &PhoneTarget,
    printer: &mut Printer,
    store: &mut ConfigStore,
) -> Result<(Session<UsbBus>, Phone, PhoneFacts), Box<dyn std::error::Error>> {
    let (mut session, phone) = connect(target)?;
    let mut hooks = SwitchHooks::new(printer, store);
    let phone = {
        let mut options = hooks.options();
        wpi_core::switch_to(&mut session, phone, Mode::Flash, &mut options)?
    };
    let (facts, kept) = wpi_unlock::inspect(&mut hooks, &mut session, phone)?;
    let phone = kept.ok_or("the phone left")?;
    Ok((session, phone, facts))
}

/// Which of the given FFU images is for the phone (the first one), and which
/// has an OS version the unlock supports (the last one), as the command of
/// the original decides.
fn sort_ffus(
    ffus: &[PathBuf],
    platform_id: &str,
    spec_b: bool,
) -> (Option<PathBuf>, Option<PathBuf>) {
    let mut profile = None;
    let mut donor = None;
    for ffu in ffus {
        if profile.is_none() && wpi_unlock::ffu_fits_phone(ffu, platform_id).unwrap_or(false) {
            profile = Some(ffu.clone());
        }
        if wpi_unlock::ffu_supported_for_unlock(ffu, spec_b).unwrap_or(false) {
            donor = Some(ffu.clone());
        }
    }
    (profile, donor)
}

fn profile_ffu(
    given: Option<PathBuf>,
    store: &mut dyn ProfileStore,
    platform_id: &str,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    match given {
        Some(path) => Ok(path),
        None => Ok(wpi_unlock::find_profile_ffu(store, platform_id)?),
    }
}

fn unlock_bootloader(
    ffus: &[PathBuf],
    volumes: &Volumes,
    target: &PhoneTarget,
    printer: &mut Printer,
    store: &mut ConfigStore,
) -> CliResult {
    println!("Command: Unlock Bootloader");
    let (mut session, phone, facts) = flash_mode_facts(target, printer, store)?;
    let platform_id = facts.platform_id.clone().unwrap_or_default();
    let spec_b = facts.generation == Generation::SpecB;
    let (given_profile, given_donor) = sort_ffus(ffus, &platform_id, spec_b);
    let profile = profile_ffu(given_profile, store, &platform_id)?;
    println!("Profile FFU: {}", profile.display());
    let donor = match given_donor {
        Some(path) => path,
        None if wpi_unlock::ffu_supported_for_unlock(&profile, spec_b)? => profile.clone(),
        None => wpi_unlock::find_donor_ffu(store, spec_b)?,
    };
    if donor != profile {
        println!("Donor FFU: {}", donor.display());
    }

    let mut lines = vec![
        "Secure Boot is turned off through a new NV partition (UEFI_BS_NV); the old one is kept as BACKUP_BS_NV".to_owned(),
        format!("EFIESP is unlocked, from the one of {}", donor.display()),
        "MainOS is patched in mass storage mode (SecureBootHack-MainOS)".to_owned(),
        "The partition table gets IS_UNLOCKED".to_owned(),
    ];
    if facts.already_unlocked {
        lines.push("The phone was unlocked before: the unlock is done again".to_owned());
    }
    if spec_b {
        lines.push("You will be asked to restart the phone by hand once".to_owned());
    }
    lines.push("The phone restarts several times; keep it connected until this ends".to_owned());
    confirm(target, &lines)?;

    let args = wpi_unlock::UnlockUefi {
        profile_ffu: &profile,
        programmer: None,
        donor_ffu: Some(&donor),
        re_unlock: facts.already_unlocked,
        volumes: volumes.access(),
    };
    let mut hooks = SwitchHooks::new(printer, store);
    let done =
        wpi_unlock::unlock_uefi(&mut hooks, &mut session, phone, &SystemDisks::new(), &args)?;
    drop(hooks);
    report(&done);
    Ok(())
}

fn relock_phone(
    ffus: &[PathBuf],
    volumes: &Volumes,
    target: &PhoneTarget,
    printer: &mut Printer,
    store: &mut ConfigStore,
) -> CliResult {
    println!("Command: Relock phone");
    let (mut session, phone, facts) = flash_mode_facts(target, printer, store)?;
    let platform_id = facts.platform_id.clone().unwrap_or_default();
    let given = ffus
        .iter()
        .find(|ffu| wpi_unlock::ffu_fits_phone(ffu, &platform_id).unwrap_or(false))
        .cloned();
    let profile = profile_ffu(given, store, &platform_id)?;
    println!("Profile FFU: {}", profile.display());
    confirm(
        target,
        &[
            "The patched files of EFIESP and MainOS are put back in mass storage mode".to_owned(),
            format!(
                "The partition table loses IS_UNLOCKED, the original NV variables and the start of EFIESP go back, from {}",
                profile.display()
            ),
            "The phone restarts several times; keep it connected until this ends".to_owned(),
        ],
    )?;
    let args = wpi_unlock::RelockUefi {
        profile_ffu: &profile,
        do_reset_first: true,
        volumes: volumes.access(),
    };
    let mut hooks = SwitchHooks::new(printer, store);
    let done =
        wpi_unlock::relock_uefi(&mut hooks, &mut session, phone, &SystemDisks::new(), &args)?;
    drop(hooks);
    report(&done);
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: UnlockCommand,
    }

    fn parse(args: &[&str]) -> UnlockCommand {
        Cli::try_parse_from(std::iter::once("wpi").chain(args.iter().copied()))
            .unwrap()
            .command
    }

    #[test]
    fn the_names_of_the_original_are_taken() {
        assert!(matches!(
            parse(&["unlockbootloader", "a.ffu", "b.ffu", "--yes"]),
            UnlockCommand::UnlockBootloader { ffus, target, .. } if ffus.len() == 2 && target.yes
        ));
        assert!(matches!(
            parse(&["relockphone"]),
            UnlockCommand::RelockPhone { ffus, .. } if ffus.is_empty()
        ));
        assert!(matches!(
            parse(&["restoregptusingedl", "gpt.bin", "loaders"]),
            UnlockCommand::RestoreGptEdl { .. }
        ));
        assert!(matches!(
            parse(&["fix-boot-after-unlock", "--mounted", "D:\\"]),
            UnlockCommand::FixBootAfterUnlock { volumes, .. } if volumes.mounted.is_some()
        ));
        assert!(matches!(
            parse(&["enable-root-access-on-phone"]),
            UnlockCommand::EnableRootAccessOnPhone { .. }
        ));
        assert!(matches!(
            parse(&["disable-root-access-on-phone", "--socket", "1-2"]),
            UnlockCommand::DisableRootAccessOnPhone { target, .. } if target.socket.as_deref() == Some("1-2")
        ));
    }

    #[test]
    fn missing_files_are_reported() {
        let none: [PathBuf; 0] = [];
        assert_eq!(sort_ffus(&none, "Nokia.MSM8994.P6211", true), (None, None));
        let missing = [PathBuf::from("no such file.ffu")];
        assert_eq!(
            sort_ffus(&missing, "Nokia.MSM8994.P6211", true),
            (None, None)
        );
        let mut store = wpi_unlock::MemoryStore::default();
        let error = profile_ffu(None, &mut store, "Nokia.MSM8994.P6211").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Profile FFU missing No profile FFU has been found in the repository for your device. You can add a profile FFU within the download section of the tool or by using the command line."
        );
    }
}
