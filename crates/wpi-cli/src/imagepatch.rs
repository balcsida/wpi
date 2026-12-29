//! Commands that patch the boot loader and the operating system files of a
//! phone image, a mounted image, or a phone in Mass Storage mode.
//!
//! The commands on a phone work on a phone that is already in Mass Storage
//! mode; nothing is sent over USB. Its disk is found by looking at the disks
//! of the machine, or an image of the whole disk is given with `--image`.
//! Each command that writes says what it is going to change and asks before
//! it starts, unless `--yes` is given.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use wpi_core::{Session, UsbBus};
use wpi_imagepatch::{
    Donor, ImageCommand, ImageReport, VolumeAccess, command_enable_root_access, default_engine,
    fix_boot, restore_gpt_from_file, rewrite_partitions_from_folder, run_image_command,
    run_image_command_on_files,
};
use wpi_patch::{DirTarget, PatchReport, PatchTarget};
use wpi_storage::{Access, FileDisk, MassStorage, StreamDisk, SystemDisks, find_phone_disks};

use crate::CliResult;

/// The disk of the phone, and whether to ask before writing.
#[derive(clap::Args)]
pub(crate) struct DiskArgs {
    /// Image file of the whole disk of a phone, in place of a phone in Mass Storage mode
    #[arg(long, value_name = "FILE")]
    image: Option<PathBuf>,
    /// Root folder of the mounted MainOS volume of the phone, like E:\, to change its files
    /// through the file system of this machine. Needs an elevated prompt on Windows
    #[arg(long, value_name = "FOLDER")]
    mounted: Option<PathBuf>,
    /// Write without asking first
    #[arg(long)]
    yes: bool,
}

/// The commands of this module.
#[derive(clap::Subcommand)]
pub(crate) enum PatchCommand {
    /// Unlock the boot loader in an EFIESP image, and patch the boot files of a MainOS image
    #[command(name = "unlock-bootloader-on-image", alias = "unlockbootloaderonimage")]
    UnlockBootloaderOnImage {
        /// Image of the EFIESP partition
        efiesp: PathBuf,
        /// Image of the MainOS partition, or an FFU image to take the boot files from
        main_os_or_donor: Option<PathBuf>,
        /// FFU image with a supported version of the boot files
        donor: Option<PathBuf>,
        /// Write without asking first
        #[arg(long)]
        yes: bool,
    },

    /// Unlock the boot loader and enable Root Access in the images of EFIESP and MainOS
    #[command(
        name = "enable-root-access-on-image",
        alias = "enablerootaccessonimage"
    )]
    EnableRootAccessOnImage {
        /// Image of the EFIESP partition
        efiesp: PathBuf,
        /// Image of the MainOS partition
        main_os: PathBuf,
        /// FFU image with a supported version of the boot files
        donor: Option<PathBuf>,
        /// Write without asking first
        #[arg(long)]
        yes: bool,
    },

    /// Unlock the boot loader in a mounted EFIESP image, and patch the boot files of a mounted MainOS image
    #[command(
        name = "unlock-bootloader-on-mounted-image",
        alias = "unlockbootloaderonmountedimage"
    )]
    UnlockBootloaderOnMountedImage {
        /// Folder of the mounted EFIESP image
        efiesp: PathBuf,
        /// Folder of the mounted MainOS image, or an FFU image to take the boot files from
        main_os_or_donor: Option<PathBuf>,
        /// FFU image with a supported version of the boot files
        donor: Option<PathBuf>,
        /// Write without asking first
        #[arg(long)]
        yes: bool,
    },

    /// Unlock the boot loader and enable Root Access in mounted images of EFIESP and MainOS
    #[command(
        name = "enable-root-access-on-mounted-image",
        alias = "enablerootaccessonmountedimage"
    )]
    EnableRootAccessOnMountedImage {
        /// Folder of the mounted EFIESP image
        efiesp: PathBuf,
        /// Folder of the mounted MainOS image
        main_os: PathBuf,
        /// FFU image with a supported version of the boot files
        donor: Option<PathBuf>,
        /// Write without asking first
        #[arg(long)]
        yes: bool,
    },

    /// Patch EFIESP and MainOS of a phone in Mass Storage mode for Root Access
    #[command(name = "enable-root-access", alias = "enablerootaccess")]
    EnableRootAccess {
        #[command(flatten)]
        disk: DiskArgs,
    },

    /// Patch the boot files of MainOS of a phone in Mass Storage mode whose boot loader was unlocked
    #[command(name = "fix-boot", alias = "fixbootafterunlockingbootloader")]
    FixBoot {
        #[command(flatten)]
        disk: DiskArgs,
    },

    /// Write the partition images of a folder over the partitions of a phone in Mass Storage mode.
    /// DPP.img goes to the partition DPP
    #[command(
        name = "rewrite-partitions",
        alias = "rewritepartitionsfrommassstorage"
    )]
    RewritePartitions {
        /// Folder with the partition images
        folder: PathBuf,
        #[command(flatten)]
        disk: DiskArgs,
    },

    /// Write a partition table to a phone in Mass Storage mode, from sector 1 on, without any check
    #[command(
        name = "restore-gpt-mass-storage",
        alias = "restoregptusingmassstorage"
    )]
    RestoreGptMassStorage {
        /// The sectors of the partition table, without the sector 0 before them
        gpt: PathBuf,
        #[command(flatten)]
        disk: DiskArgs,
    },
}

/// Runs a command of this module.
pub(crate) fn run(command: PatchCommand) -> CliResult {
    match command {
        PatchCommand::UnlockBootloaderOnImage {
            efiesp,
            main_os_or_donor,
            donor,
            yes,
        } => {
            let (main_os, donor) = main_os_and_donor(main_os_or_donor, donor)?;
            image_command(
                ImageCommand::UnlockBootloader,
                &efiesp,
                main_os.as_deref(),
                donor.as_deref(),
                yes,
                false,
            )
        }
        PatchCommand::EnableRootAccessOnImage {
            efiesp,
            main_os,
            donor,
            yes,
        } => image_command(
            ImageCommand::EnableRootAccess,
            &efiesp,
            Some(&main_os),
            donor.as_deref(),
            yes,
            false,
        ),
        PatchCommand::UnlockBootloaderOnMountedImage {
            efiesp,
            main_os_or_donor,
            donor,
            yes,
        } => {
            let (main_os, donor) = main_os_and_donor(main_os_or_donor, donor)?;
            image_command(
                ImageCommand::UnlockBootloader,
                &efiesp,
                main_os.as_deref(),
                donor.as_deref(),
                yes,
                true,
            )
        }
        PatchCommand::EnableRootAccessOnMountedImage {
            efiesp,
            main_os,
            donor,
            yes,
        } => image_command(
            ImageCommand::EnableRootAccess,
            &efiesp,
            Some(&main_os),
            donor.as_deref(),
            yes,
            true,
        ),
        PatchCommand::EnableRootAccess { disk } => {
            let changes = [
                "EFIESP: the boot files, for Root Access (SecureBootHack-V2-EFIESP)".to_owned(),
                "MainOS: the boot files and the system files for Root Access (SecureBootHack-MainOS, RootAccess-MainOS)".to_owned(),
            ];
            on_phone(&disk, &changes, |storage, access| {
                let engine = default_engine()?;
                for (definition, report) in command_enable_root_access(storage, access, &engine)? {
                    print_report(definition, &report);
                }
                println!("Root Access is enabled. Restart the phone.");
                Ok(())
            })
        }
        PatchCommand::FixBoot { disk } => {
            let changes = ["MainOS: the boot files (SecureBootHack-MainOS)".to_owned()];
            on_phone(&disk, &changes, |storage, access| {
                let engine = default_engine()?;
                print_report(
                    wpi_imagepatch::SECURE_BOOT_HACK_MAIN_OS,
                    &fix_boot(storage, access, &engine)?,
                );
                println!("The boot files are patched. Restart the phone.");
                Ok(())
            })
        }
        PatchCommand::RewritePartitions { folder, disk } => {
            let mut changes = Vec::new();
            for entry in std::fs::read_dir(&folder)? {
                let path = entry?.path();
                if path.is_file() {
                    changes.push(format!(
                        "partition {}: overwritten with {}",
                        wpi_imagepatch::partition_name_of(&path),
                        path.display()
                    ));
                }
            }
            changes.sort();
            if changes.is_empty() {
                return Err(format!("{} has no files", folder.display()).into());
            }
            raw_on_phone(&disk, &changes, |storage| {
                let steps = rewrite_partitions_from_folder(storage, &folder, &mut |_, _| {})?;
                let mut failed = 0;
                for step in steps {
                    match step.outcome {
                        Ok(()) => println!("{}: written", step.partition),
                        Err(error) => {
                            failed += 1;
                            println!("{}: not written: {error}", step.partition);
                        }
                    }
                }
                if failed > 0 {
                    return Err(format!("{failed} partitions were not written").into());
                }
                Ok(())
            })
        }
        PatchCommand::RestoreGptMassStorage { gpt, disk } => {
            let size = std::fs::metadata(&gpt)?.len();
            let changes = [format!(
                "{} sectors from sector 1 on: overwritten with {}",
                size / 512,
                gpt.display()
            )];
            raw_on_phone(&disk, &changes, |storage| {
                restore_gpt_from_file(storage, &gpt, &mut |_| {})?;
                println!("The partition table is written.");
                Ok(())
            })
        }
    }
}

/// The original takes the third argument as the donor when it is an FFU
/// image, and as MainOS otherwise.
fn main_os_and_donor(
    main_os_or_donor: Option<PathBuf>,
    donor: Option<PathBuf>,
) -> Result<(Option<PathBuf>, Option<PathBuf>), Box<dyn std::error::Error>> {
    match (main_os_or_donor, donor) {
        (Some(path), None) if path.is_file() && wpi_ffu::is_ffu(&path)? => Ok((None, Some(path))),
        (main_os, donor) => Ok((main_os, donor)),
    }
}

fn image_command(
    command: ImageCommand,
    efiesp: &Path,
    main_os: Option<&Path>,
    donor: Option<&Path>,
    yes: bool,
    mounted: bool,
) -> CliResult {
    let mut changes = vec![format!(
        "EFIESP {}: the boot loader is unlocked (SecureBootHack-V2-EFIESP, BCD){}",
        efiesp.display(),
        match donor {
            Some(donor) => format!(", with mobilestartup.efi of {}", donor.display()),
            None => String::new(),
        }
    )];
    if let Some(main_os) = main_os {
        changes.push(format!(
            "MainOS {}: {}",
            main_os.display(),
            match command {
                ImageCommand::UnlockBootloader => "the boot files (SecureBootHack-MainOS)",
                ImageCommand::EnableRootAccess =>
                    "the boot files and the system files for Root Access (SecureBootHack-MainOS, RootAccess-MainOS)",
            }
        ));
    }
    confirm(yes, &changes)?;

    let engine = default_engine()?;
    let donor = donor.map(Donor::Ffu);
    let report = if mounted {
        let mut efiesp = wpi_imagepatch::DirVolume::new(efiesp);
        let mut main_os = main_os.map(main_os_folder);
        run_image_command(
            &engine,
            command,
            &mut efiesp,
            main_os
                .as_mut()
                .map(|target| target.as_mut() as &mut dyn PatchTarget),
            donor.as_ref(),
        )?
    } else {
        run_image_command_on_files(&engine, command, efiesp, main_os, donor.as_ref())?
    };
    print_image_report(&report);
    Ok(())
}

/// The files of a mounted MainOS image. On Windows they belong to
/// TrustedInstaller, so each one is taken over while it is written and
/// given back afterwards, as the original does.
fn main_os_folder(root: &Path) -> Box<dyn PatchTarget> {
    #[cfg(windows)]
    {
        Box::new(wpi_imagepatch::OwnershipTarget::new(DirTarget::new(root)))
    }
    #[cfg(not(windows))]
    {
        Box::new(DirTarget::new(root))
    }
}

/// Opens the disk of the phone, or the image given in its place.
fn open_disk(
    disk: &DiskArgs,
    access: Access,
) -> Result<MassStorage<FileDisk>, Box<dyn std::error::Error>> {
    if let Some(image) = &disk.image {
        return Ok(MassStorage::new(StreamDisk::open_image(image, access)?));
    }
    let opener = SystemDisks::new();
    let found = find_phone_disks(&opener)?;
    // Which phone is meant is not asked, so there may only be one.
    Session::new(UsbBus::new()).refuse_other_phone_disk()?;
    let phone = found.single()?;
    println!("Phone disk: {}", phone.path().display());
    Ok(phone.open(&opener, access)?)
}

/// A command that patches files on the volumes of the phone.
fn on_phone(
    disk: &DiskArgs,
    changes: &[String],
    action: impl FnOnce(&mut MassStorage<FileDisk>, &VolumeAccess) -> CliResult,
) -> CliResult {
    // Through a mounted volume the disk itself is only read.
    let (access, volumes) = match &disk.mounted {
        Some(root) => (Access::Read, VolumeAccess::Mounted(root.clone())),
        None => (Access::ReadWrite, VolumeAccess::Partitions),
    };
    let mut storage = open_disk(disk, access)?;
    confirm(disk.yes, changes)?;
    action(&mut storage, &volumes)
}

/// A command that writes sectors of the disk.
fn raw_on_phone(
    disk: &DiskArgs,
    changes: &[String],
    action: impl FnOnce(&mut MassStorage<FileDisk>) -> CliResult,
) -> CliResult {
    if disk.mounted.is_some() {
        return Err("this command writes the disk itself; --mounted does not apply".into());
    }
    let mut storage = open_disk(disk, Access::ReadWrite)?;
    confirm(disk.yes, changes)?;
    action(&mut storage)
}

fn print_report(definition: &str, report: &PatchReport) {
    let state = if report.changed() {
        "patched"
    } else {
        "was already patched"
    };
    println!("{definition}: {state} (version {})", report.description);
}

fn print_image_report(report: &ImageReport) {
    if report.used_donor {
        println!("mobilestartup.efi of the donor was written");
    }
    print_report(wpi_imagepatch::SECURE_BOOT_HACK_V2_EFIESP, &report.efiesp);
    println!(
        "BCD: {}",
        if report.bcd_changed {
            "nointegritychecks set"
        } else {
            "was already set"
        }
    );
    for (definition, report) in &report.main_os {
        print_report(definition, report);
    }
}

/// Asks before writing, unless `--yes` was given.
fn confirm(yes: bool, changes: &[String]) -> CliResult {
    println!("This will change:");
    for line in changes {
        println!("  {line}");
    }
    if yes {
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
