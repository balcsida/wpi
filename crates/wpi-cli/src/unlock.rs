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
use std::path::{Path, PathBuf};
use std::time::Duration;

use wpi_core::{Bus, Mode, Session, UsbBus};
use wpi_imagepatch::VolumeAccess;
use wpi_repo::{Locations, Repository};
use wpi_storage::{DiskOpener, SystemDisks};
use wpi_unlock::{
    ConfigStore, Done, Finding, Generation, PhoneFacts, PreflightPlan, ProfileStore, SwitchHooks,
};

use crate::CliResult;
use crate::flashparts::{Printer, open_store};

/// What the unlock confirmation says about the point after which the phone
/// is not simply as it was.
const NO_EASY_RETURN: &str = "After the first step the boot configuration of the phone is changed. If a later step fails, the phone may not start Windows until it is relocked (`wpi relock-phone`) or its stock FFU image is flashed in flash mode (`wpi flash-ffu`)";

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
    /// Folder where the operating system mounted MainOS of the phone, like the drive letter
    /// that Windows gives it. EFIESP is taken from the folder EFIESP in it, when a patch needs
    /// it. Without it the volumes are read from the partitions of the disk, which cannot read
    /// files that Windows stores compressed with LZX. No volume may be mounted then: on
    /// Windows and macOS the tool unmounts them, on Linux you have to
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

/// The hooks of the flows of this module: every flow that waits for the
/// disk of the phone asks on the console whether to look again when it
/// does not get it.
fn hooks<'h>(printer: &'h mut Printer, store: &'h mut ConfigStore) -> SwitchHooks<'h> {
    SwitchHooks::new(printer, store).with_disk_retry(ask_disk_retry)
}

/// Asks whether to look for the disk of the phone again. Without an answer
/// (no console, end of input) the flow gives up.
fn ask_disk_retry(error: &wpi_unlock::Error) -> bool {
    eprintln!();
    eprintln!("The disk of the phone could not be opened: {error}");
    eprintln!(
        "The phone waits in mass storage mode. Fix what is named above, then look again; giving up ends the command with the phone in mass storage mode."
    );
    loop {
        eprint!("[r]etry or [g]ive up? ");
        // Nothing can be done about a console that does not take output.
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        match std::io::stdin().lock().read_line(&mut line) {
            Ok(0) | Err(_) => return false,
            Ok(_) => {}
        }
        if let Some(answer) = retry_answer(&line) {
            return answer;
        }
    }
}

/// What an answer to [`ask_disk_retry`] means; `None` asks again.
fn retry_answer(line: &str) -> Option<bool> {
    match line.trim().to_ascii_lowercase().as_str() {
        "r" | "retry" | "y" | "yes" => Some(true),
        "g" | "give up" | "n" | "no" | "q" => Some(false),
        _ => None,
    }
}

/// Adds the FFU images that the user gave to the repository before a flow
/// starts, as the unlock page of the original does (`StorePaths`), with
/// what `wpi add-ffu` does; the store then finds them, also for the switch
/// to mass storage mode. Returns the lines to show. A file that cannot be
/// added is reported and left out; the checks before the flow tell whether
/// it is needed.
fn add_to_repository(store: &mut ConfigStore, config_file: &Path, ffus: &[&Path]) -> Vec<String> {
    let mut lines = Vec::new();
    if ffus.is_empty() {
        return lines;
    }
    let mut repository = match Repository::open(config_file) {
        Ok(repository) => repository,
        Err(error) => {
            lines.push(format!(
                "The repository cannot be read ({error}); the FFU files are not added to it"
            ));
            return lines;
        }
    };
    for ffu in ffus {
        let Some(text) = ffu.to_str() else {
            lines.push(format!(
                "{} is not added to the repository: its path is not text",
                ffu.display()
            ));
            continue;
        };
        match repository.add_ffu(text) {
            Ok(change) => lines.extend(change.messages()),
            Err(error) => lines.push(format!(
                "{} was not added to the repository: {error}",
                ffu.display()
            )),
        }
    }
    store.config = repository.config().clone();
    lines
}

/// Runs the checks before the first write. Every problem is printed; with
/// any, nothing is started. Returns the warnings for the confirmation.
fn check_before_start<O: DiskOpener>(
    store: &mut ConfigStore,
    opener: &O,
    plan: &PreflightPlan<'_>,
) -> Result<Vec<Finding>, Box<dyn std::error::Error>> {
    let found = wpi_unlock::preflight(store, opener, plan);
    for problem in &found.problems {
        eprintln!("Problem: {problem}");
    }
    if found.is_clear() {
        Ok(found.warnings)
    } else {
        Err("nothing was changed on the phone; fix the problems above and start again".into())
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
            let mut hooks = hooks(printer, store);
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
            let mut hooks = hooks(printer, store);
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
            let mut hooks = hooks(printer, store);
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

const SPEC_A_REFUSED: &str = "the command line cannot unlock or relock a phone with the older boot loader (Spec A); the apps can. Nothing was written to the phone. It is in flash mode now, `wpi switch-mode normal` starts Windows";

/// A phone in flash mode and what it is.
type Inspected<L> = (wpi_core::Phone<L>, PhoneFacts);

/// Switches the phone to flash mode and finds out what it is, reading only.
/// A phone with the older boot loader is refused.
fn flash_mode_facts<B: Bus>(
    session: &mut Session<B>,
    phone: wpi_core::Phone<B::Link>,
    printer: &mut Printer,
    store: &mut ConfigStore,
) -> Result<Inspected<B::Link>, Box<dyn std::error::Error>> {
    let mut hooks = SwitchHooks::new(printer, store);
    let phone = {
        let mut options = hooks.options();
        wpi_core::switch_to(session, phone, Mode::Flash, &mut options)?
    };
    let (facts, kept) = wpi_unlock::inspect(&mut hooks, session, phone)?;
    let phone = kept.ok_or("the phone left")?;
    // Only the flows of Spec B are wired up here; on a Spec A phone they
    // write the wrong things to the boot loader.
    if facts.generation == Generation::SpecA {
        return Err(SPEC_A_REFUSED.into());
    }
    Ok((phone, facts))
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
    let (mut session, phone) = connect(target)?;
    let (phone, facts) = flash_mode_facts(&mut session, phone, printer, store)?;
    let platform_id = facts.platform_id.clone().unwrap_or_default();
    let spec_b = facts.generation == Generation::SpecB;
    let (given_profile, given_donor) = sort_ffus(ffus, &platform_id, spec_b);
    let profile = profile_ffu(given_profile.clone(), store, &platform_id)?;
    println!("Profile FFU: {}", profile.display());
    let donor = match given_donor.clone() {
        Some(path) => path,
        None if wpi_unlock::ffu_supported_for_unlock(&profile, spec_b)? => profile.clone(),
        None => wpi_unlock::find_donor_ffu(store, spec_b)?,
    };
    if donor != profile {
        println!("Donor FFU: {}", donor.display());
    }

    let given: Vec<&Path> = [given_profile.as_deref(), given_donor.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    for line in add_to_repository(store, &Locations::find()?.config_file, &given) {
        println!("{line}");
    }
    let disks = SystemDisks::new();
    let warnings = check_before_start(
        store,
        &disks,
        &PreflightPlan {
            platform_id: Some(&platform_id),
            mass_storage: spec_b,
            reference_ffu: spec_b && !facts.boot_loader_unlocked,
            profile_ffu: Some(&profile),
            donor_ffu: Some(&donor),
            given_ffus: given.clone(),
            recovery_warning: true,
            ..PreflightPlan::default()
        },
    )?;

    let mut lines = vec![
        "Secure Boot is turned off through a new NV partition (UEFI_BS_NV); the old one is kept as BACKUP_BS_NV".to_owned(),
        format!("EFIESP is unlocked, from the one of {}", donor.display()),
        "MainOS is patched in mass storage mode (SecureBootHack-MainOS)".to_owned(),
        "The partition table gets IS_UNLOCKED".to_owned(),
    ];
    if facts.unlock_stopped {
        lines.push(
            "An earlier unlock of this phone stopped half way: this run finishes it".to_owned(),
        );
    } else if facts.already_unlocked {
        lines.push("The phone was unlocked before: the unlock is done again".to_owned());
    }
    if spec_b {
        lines.push("You will be asked to restart the phone by hand once".to_owned());
    }
    lines.push("The phone restarts several times; keep it connected until this ends".to_owned());
    lines.push(NO_EASY_RETURN.to_owned());
    lines.extend(warnings.iter().map(|warning| format!("WARNING: {warning}")));
    confirm(target, &lines)?;

    let args = wpi_unlock::UnlockUefi {
        profile_ffu: &profile,
        programmer: None,
        donor_ffu: Some(&donor),
        re_unlock: facts.already_unlocked,
        volumes: volumes.access(),
    };
    let mut hooks = hooks(printer, store);
    let done = wpi_unlock::unlock_uefi(&mut hooks, &mut session, phone, &disks, &args)?;
    drop(hooks);
    report(&done);
    // `unlockbootloader` of the original runs `LumiaUnlockUEFI`, which
    // does not boot the phone either.
    println!(
        "The phone is left in flash mode or in the boot manager, as the command line of the original leaves it. Start Windows with `wpi switch-mode normal`."
    );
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
    let (mut session, phone) = connect(target)?;
    let (phone, facts) = flash_mode_facts(&mut session, phone, printer, store)?;
    let platform_id = facts.platform_id.clone().unwrap_or_default();
    let given = ffus
        .iter()
        .find(|ffu| wpi_unlock::ffu_fits_phone(ffu, &platform_id).unwrap_or(false))
        .cloned();
    let profile = profile_ffu(given.clone(), store, &platform_id)?;
    println!("Profile FFU: {}", profile.display());
    let given: Vec<&Path> = given.as_deref().into_iter().collect();
    for line in add_to_repository(store, &Locations::find()?.config_file, &given) {
        println!("{line}");
    }
    let spec_b = facts.generation == Generation::SpecB;
    let disks = SystemDisks::new();
    check_before_start(
        store,
        &disks,
        &PreflightPlan {
            platform_id: Some(&platform_id),
            mass_storage: spec_b,
            profile_ffu: Some(&profile),
            given_ffus: given.clone(),
            ..PreflightPlan::default()
        },
    )?;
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
    let mut hooks = hooks(printer, store);
    let done = wpi_unlock::relock_uefi(&mut hooks, &mut session, phone, &disks, &args)?;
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
    fn the_answers_to_the_second_look_are_read() {
        assert_eq!(retry_answer("r\n"), Some(true));
        assert_eq!(retry_answer(" Retry "), Some(true));
        assert_eq!(retry_answer("g\r\n"), Some(false));
        assert_eq!(retry_answer("give up"), Some(false));
        assert_eq!(retry_answer(""), None);
        assert_eq!(retry_answer("maybe"), None);
    }

    #[test]
    fn a_phone_of_spec_a_is_refused() {
        use wpi_core::sim::SimBus;
        use wpi_core::sim_lumia::{LumiaProfile, SimLumia};

        let bus = SimBus::new();
        bus.plug("1", SimLumia::new(LumiaProfile::legacy(), Mode::Flash));
        let mut session = Session::new(bus);
        let phone = session.connect(Duration::from_secs(1)).unwrap().phone;
        let mut store = ConfigStore::new(wpi_repo::Config::default(), None);

        let Err(error) = flash_mode_facts(&mut session, phone, &mut Printer::new(), &mut store)
        else {
            panic!("the command went on with a phone of Spec A");
        };
        assert!(error.to_string().contains("Spec A"), "{error}");
    }

    #[test]
    fn given_files_go_to_the_repository_of_the_settings_file() {
        let dir = tempfile::tempdir().unwrap();
        let config_file = dir.path().join("WPInternals.config");
        let junk = dir.path().join("junk.ffu");
        std::fs::write(&junk, b"not an image").unwrap();
        let mut store = ConfigStore::new(wpi_repo::Config::default(), Some(&config_file));

        // Nothing given: the settings file is not even read.
        assert!(add_to_repository(&mut store, &config_file, &[]).is_empty());
        // A file that is no FFU image is reported and left out.
        let lines = add_to_repository(&mut store, &config_file, &[&junk]);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains("was not added to the repository"),
            "{lines:?}"
        );
        assert!(store.config.ffu_repository.is_empty());
        assert!(!config_file.exists());

        // What is in the settings file already stays in the store.
        let present = dir.path().join("present.ffu");
        std::fs::write(&present, b"x").unwrap();
        let mut config = wpi_repo::Config::default();
        config.add_ffu(
            present.to_str().unwrap(),
            Some("Nokia.MSM8x26"),
            None,
            Some("8.10.14234.375"),
        );
        config.save(&config_file).unwrap();
        let lines = add_to_repository(&mut store, &config_file, &[&junk]);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(store.config.ffu_repository.len(), 1);
        assert_eq!(
            store.profile_ffu("Nokia.MSM8x26.P6018"),
            Some(present.clone())
        );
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
