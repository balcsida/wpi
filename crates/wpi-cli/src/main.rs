//! Command line tool for Lumia phones: the Rust port of WPinternals.
//!
//! The commands keep the names of the original tool, so `wpi showffu image.ffu`
//! does what `WPinternals.exe -ShowFFU image.ffu` did.

mod archive;
mod backup;
mod ffu;
mod flashparts;
mod gpt;
mod imagepatch;
mod lumiadb;
mod phone;
mod repo;
mod sharing;
mod uefi;
mod unlock;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// Result type of the commands.
type CliResult = Result<(), Box<dyn std::error::Error>>;

#[derive(Parser)]
#[command(name = "wpi", version, about, propagate_version = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the platform, the versions and the partition table of an FFU image
    #[command(name = "show-ffu", alias = "showffu")]
    ShowFfu {
        /// FFU image, complete or partially downloaded
        ffu: PathBuf,
    },

    /// Write the partitions of an FFU image to files
    #[command(name = "dump-ffu", alias = "dumpffu")]
    DumpFfu {
        /// FFU image
        ffu: PathBuf,
        /// Folder for the partition files, created when it does not exist
        destination: PathBuf,
        /// Only this partition. Without it, every partition that is in the image
        partition: Option<String>,
        /// Write compressed partition images, as used in custom ROM archives
        #[arg(long)]
        compress: bool,
    },

    /// Write the EFI drivers and applications of a UEFI image to files
    #[command(name = "dump-uefi", alias = "dumpuefi")]
    DumpUefi {
        /// Image of a UEFI partition, or an FFU image that has one
        source: PathBuf,
        /// Folder for the files, created when it does not exist
        destination: PathBuf,
    },

    /// Convert the raw sectors of a GPT to a partition list in XML
    #[command(name = "convert-gpt", alias = "convertgpt")]
    ConvertGpt {
        /// File that starts with the first 34 sectors of a disk
        gpt: PathBuf,
        /// XML file to write
        xml: PathBuf,
    },

    /// Merge a partition list, or the partitions of a custom ROM archive, into another partition list
    #[command(name = "merge-gpt", alias = "mergegpt")]
    MergeGpt {
        /// XML file with the current partitions
        current: PathBuf,
        /// XML file with the new partitions, or a ZIP archive with partition images
        new: PathBuf,
        /// XML file to write the result to
        output: Option<PathBuf>,
    },

    /// List the phones that are plugged in and the mode they are in
    Devices {
        /// List every USB device, not only phones
        #[arg(long)]
        all: bool,
        /// Also list the interfaces and endpoints of each device and which interface would be
        /// used, and why. This opens each listed device to read its descriptors (on Linux and
        /// macOS also its Microsoft OS descriptors); nothing else is sent to it
        #[arg(long, short)]
        verbose: bool,
    },

    /// Show what the phone tells about itself: versions, platform, firmware and security state
    #[command(name = "phone-info", alias = "showphoneinfo")]
    PhoneInfo {
        #[command(flatten)]
        phone: phone::PhoneArgs,
    },

    /// Show the partition table of the phone
    #[command(name = "read-gpt", alias = "readgpt")]
    ReadGpt {
        #[command(flatten)]
        phone: phone::PhoneArgs,
    },

    /// Write the partition table of the phone to a partition list in XML
    #[command(name = "backup-gpt", alias = "backupgpt")]
    BackupGpt {
        /// XML file to write
        xml: PathBuf,
        #[command(flatten)]
        phone: phone::PhoneArgs,
    },

    /// Flash a signed FFU image to the phone and restart it. Everything on the phone is replaced
    #[command(name = "flash-ffu", alias = "flashffu")]
    FlashFfu {
        /// FFU image
        ffu: PathBuf,
        #[command(flatten)]
        phone: phone::PhoneArgs,
    },

    /// Send an emergency programmer to the phone to see whether the phone accepts it
    #[command(name = "test-programmer", alias = "testprogrammer")]
    TestProgrammer {
        /// Programmer file (.ede, .mbn or .elf)
        programmer: PathBuf,
        #[command(flatten)]
        phone: phone::PhoneArgs,
    },

    /// Restart the phone into another mode
    #[command(name = "switch-mode")]
    SwitchMode {
        /// The mode to switch to
        mode: phone::ModeName,
        #[command(flatten)]
        phone: phone::PhoneArgs,
    },

    #[command(flatten)]
    Flash(flashparts::FlashCommand),

    #[command(flatten)]
    Patch(imagepatch::PatchCommand),

    #[command(flatten)]
    Backup(backup::BackupCommand),

    #[command(flatten)]
    Repo(repo::RepoCommand),

    #[command(flatten)]
    Unlock(unlock::UnlockCommand),

    #[command(flatten)]
    LumiaDb(lumiadb::LumiaDbCommand),

    /// Show whether it is shared with other users how custom flashes go, or turn that on or off
    #[command(after_help = sharing::help())]
    Sharing {
        /// The new setting, which the apps use too. Without it the setting is only shown
        switch: Option<sharing::Switch>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::ShowFfu { ffu } => ffu::show(&ffu),
        Command::DumpFfu {
            ffu,
            destination,
            partition,
            compress,
        } => ffu::dump(&ffu, &destination, partition.as_deref(), compress),
        Command::DumpUefi {
            source,
            destination,
        } => uefi::dump(&source, &destination),
        Command::ConvertGpt { gpt, xml } => gpt::convert(&gpt, &xml),
        Command::MergeGpt {
            current,
            new,
            output,
        } => gpt::merge(&current, &new, output.as_deref()),
        Command::Devices { all, verbose } => phone::devices(all, verbose),
        Command::PhoneInfo { phone } => phone::phone_info(&phone),
        Command::ReadGpt { phone } => phone::read_gpt(&phone),
        Command::BackupGpt { xml, phone } => phone::backup_gpt(&phone, &xml),
        Command::FlashFfu { ffu, phone } => phone::flash_ffu(&phone, &ffu),
        Command::TestProgrammer { programmer, phone } => {
            phone::test_programmer(&phone, &programmer)
        }
        Command::SwitchMode { mode, phone } => phone::switch_mode(&phone, mode),
        Command::Flash(command) => flashparts::run(command),
        Command::Patch(command) => imagepatch::run(command),
        Command::Backup(command) => backup::run(command),
        Command::Repo(command) => repo::run(command),
        Command::Unlock(command) => unlock::run(command),
        Command::LumiaDb(command) => lumiadb::run(command),
        Command::Sharing { switch } => sharing::run(switch),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn command_line_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn original_command_names_are_accepted() {
        for name in ["showffu", "show-ffu"] {
            assert!(Cli::try_parse_from(["wpi", name, "image.ffu"]).is_ok());
        }
        assert!(Cli::try_parse_from(["wpi", "dumpffu", "image.ffu", "out", "EFIESP"]).is_ok());
        assert!(Cli::try_parse_from(["wpi", "convertgpt", "gpt.bin", "gpt.xml"]).is_ok());
        assert!(Cli::try_parse_from(["wpi", "mergegpt", "a.xml", "b.zip"]).is_ok());
        assert!(Cli::try_parse_from(["wpi", "dumpuefi", "uefi.bin", "out"]).is_ok());
        assert!(Cli::try_parse_from(["wpi", "showffu"]).is_err());
        assert!(Cli::try_parse_from(["wpi", "showphoneinfo"]).is_ok());
        assert!(Cli::try_parse_from(["wpi", "readgpt", "--wait", "5"]).is_ok());
        assert!(Cli::try_parse_from(["wpi", "backupgpt", "gpt.xml"]).is_ok());
        assert!(Cli::try_parse_from(["wpi", "flashffu", "image.ffu", "--socket", "1:2"]).is_ok());
        assert!(Cli::try_parse_from(["wpi", "testprogrammer", "prog.ede"]).is_ok());
        assert!(Cli::try_parse_from(["wpi", "switch-mode", "bootloader"]).is_ok());
        assert!(Cli::try_parse_from(["wpi", "switch-mode", "nowhere"]).is_err());
        assert!(Cli::try_parse_from(["wpi", "switch-mode", "off"]).is_ok());
        assert!(Cli::try_parse_from(["wpi", "flashcustomrom", "rom.zip", "--yes"]).is_ok());
        assert!(Cli::try_parse_from(["wpi", "flashpartitions", "--mainos", "m.bin"]).is_ok());
        assert!(Cli::try_parse_from(["wpi", "flashpartition", "EFIESP", "efiesp.bin"]).is_ok());
        assert!(
            Cli::try_parse_from(["wpi", "flashpartitionimmediately", "EFIESP", "e.bin"]).is_err()
        );
        assert!(
            Cli::try_parse_from([
                "wpi",
                "flashpartitionimmediately",
                "EFIESP",
                "e.bin",
                "a.ffu"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from(["wpi", "flashraw", "0x1000", "data.bin", "a.ffu", "--yes"])
                .is_ok()
        );
        assert!(Cli::try_parse_from(["wpi", "restoregpt", "gpt.xml"]).is_ok());
        for name in [
            "clearnv",
            "enabletestsigning",
            "enabletestsigningnorestart",
            "findflashingprofile",
            "findflashingprofileexperimental",
            "findflashingprofilenorestart",
        ] {
            assert!(Cli::try_parse_from(["wpi", name]).is_ok(), "{name}");
            assert!(
                Cli::try_parse_from(["wpi", name, "a.ffu"]).is_ok(),
                "{name}"
            );
        }
        for args in [
            &["unlockbootloaderonimage", "efiesp.bin"][..],
            &[
                "unlockbootloaderonimage",
                "efiesp.bin",
                "mainos.bin",
                "donor.ffu",
                "--yes",
            ],
            &["enablerootaccessonimage", "efiesp.bin", "mainos.bin"],
            &["unlockbootloaderonmountedimage", "F:\\"],
            &[
                "enablerootaccessonmountedimage",
                "F:\\",
                "E:\\",
                "donor.ffu",
            ],
            &["enablerootaccess", "--image", "disk.img"],
            &["fixbootafterunlockingbootloader", "--mounted", "E:\\"],
            &["rewritepartitionsfrommassstorage", "parts", "--yes"],
            &["restoregptusingmassstorage", "gpt.bin"],
        ] {
            assert!(
                Cli::try_parse_from(std::iter::once("wpi").chain(args.iter().copied())).is_ok(),
                "{args:?}"
            );
        }
        assert!(Cli::try_parse_from(["wpi", "enablerootaccessonimage", "efiesp.bin"]).is_err());
    }

    #[test]
    fn lumiadb_commands_parse() {
        for args in [
            &["lumiadb-search", "--product-type", "RM-1077"][..],
            &["lumiadb-search", "--product-code", "059X159", "--wait", "5"],
            &["lumiadb-search"],
            &["download-ffu", "--product-type", "RM-1077", "--partial"],
            &[
                "download-ffu",
                "--product-type",
                "RM-1077",
                "--file",
                "RM1077_x.ffu",
                "--folder",
                "out",
            ],
            &["downloadffu"],
            &["downloadffubyproducttype", "--product-type", "RM-1077"],
            &["downloadffubyproductcode", "--product-code", "059X159"],
            &["download-emergency", "--product-type", "RM-1085"],
            &["downloademergency", "--folder", "out"],
            &[
                "downloademergencybyproducttype",
                "--product-type",
                "RM-1085",
            ],
            &[
                "download-all",
                "--product-type",
                "RM-1085",
                "--product-code",
                "059X4T0",
            ],
            &["downloadall", "--partial"],
            &["downloadallbyproducttype", "--product-type", "RM-1085"],
            &["downloadallbyproductcode", "--product-code", "059X4T0"],
            &["download-donor-ffu"],
            &["download-donor-ffu", "--folder", "out"],
        ] {
            assert!(
                Cli::try_parse_from(std::iter::once("wpi").chain(args.iter().copied())).is_ok(),
                "{args:?}"
            );
        }
        for args in [
            &["download-emergency", "--product-code", "059X4T0"][..],
            &["download-donor-ffu", "--product-type", "RM-1085"],
            &["download-ffu", "--partial", "yes"],
            &["lumiadb-search", "RM-1077"],
            &["downloadffubyoperatorcode", "RM-1077", "X"],
        ] {
            assert!(
                Cli::try_parse_from(std::iter::once("wpi").chain(args.iter().copied())).is_err(),
                "{args:?}"
            );
        }
    }
}
