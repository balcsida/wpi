//! The life cycle of a phone: stock image, unlock, backup, root access on and
//! off, relock. IT ERASES THE PHONE, and a phone can be bricked by it.
//!
//! "The life cycle of a phone" in README.md says what it needs. With
//! `WPI_WRITE_DRY_RUN=1` it only reads the phones and prints every command that
//! it would run.
//!
//! [`life_cycle`] is all that is ever sent to the phone after it was read
//! ([`Runner::read_the_phone`]). The functions that decide something take
//! text and give an answer, and have tests that need no phone.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use wpi_core::{Lumia, SwitchOptions, UsbBus};
use wpi_imagepatch::{ROOT_ACCESS_MAIN_OS, default_engine, supports_os_version, unlock_definition};
use wpi_phone_report::{PluggedIn, Report};
use wpi_storage::{DiskOpener, SystemDisks};

const PHONES: &str = "WPI_WRITE_PHONES";
const FIRMWARE: &str = "WPI_PHONE_TESTS_FIRMWARE";
const DRY_RUN: &str = "WPI_WRITE_DRY_RUN";

/// Keeps `wpi` away from the service of the shared flashing profiles.
pub const NO_SHARING: &str = "WPI_NO_SHARING=1";

/// The names of the steps are published with the result.
const READ: &str = "read the phone";
const SAVE_FIRST: &str = "save the provisioning of an unlocked phone";
const FLASH: &str = "flash the stock image";
const RESTART: &str = "restart the phone once";
const UNLOCK: &str = "unlock the boot loader";
const BACK_UP: &str = "back up in mass storage mode";
const ROOT_ON: &str = "enable root access";
const ROOT_OFF: &str = "disable root access";
const RELOCK: &str = "relock the boot loader";
const FLASH_BACK: &str = "flash the stock image after a failure";
/// Not a step of the plan: only the result has it, when it was needed.
const FLASH_TWICE: &str = "flash the stock image a second time";

/// The modes as `wpi devices` names them. It cannot tell the boot manager
/// from flash mode.
const NORMAL: &str = "normal mode";
const BOOT_LOADER: &str = "boot manager or flash mode";
const MASS_STORAGE: &str = "mass storage mode";
const EMERGENCY: &str = "Qualcomm emergency mode";

/// Seconds that a command waits for a phone that restarts: Windows can take
/// ten minutes to start.
const WAIT: &str = "600";
/// How long the phone may be away between two commands, and how long a person
/// gets to press the power button.
const AWAY: Duration = Duration::from_secs(600);
/// Seconds from the end of a command until the phone it restarted has left.
const LEAVES: u64 = 10;
/// Seconds that Windows gets after it started. The unlock fails half way on a
/// volume that was not shut down cleanly.
const SETTLES: u64 = 120;
/// The same for the first start after a flash, which sets Windows up.
const FIRST_START: u64 = 300;

/// What runs the commands of the plan.
pub struct Tool {
    /// As the log and the result name it.
    pub name: &'static str,
    /// The built `wpi`. It reads the phone, and runs what `app` does not do.
    pub wpi: PathBuf,
    pub app: Option<App>,
}

/// An app in which the test does what a person would do there, instead of
/// running the command.
pub struct App {
    pub program: PathBuf,
    /// What is done for a command, to read, or `None` when `wpi` runs it.
    pub does: fn(&[String]) -> Option<String>,
    /// Does it, as root if the last argument says so, and gives what the app
    /// said. It returns only when the app has ended: the app and `wpi` never
    /// have the phone at the same time.
    pub run: fn(&Runner<'_>, &[String], bool) -> Result<String, String>,
    /// The texts of `wpi` that the plan looks for, with those of the app.
    pub says: &'static [(&'static str, &'static str)],
}

// ---------------------------------------------------------------------------
// The plan
// ---------------------------------------------------------------------------

struct Step {
    name: &'static str,
    actions: Vec<Action>,
    on_failure: OnFailure,
}

#[derive(Clone, Copy)]
enum OnFailure {
    Stop,
    /// On to [`FLASH_BACK`], but only while the phone takes an image.
    FlashAgain,
    GoTo(&'static str),
}

enum Action {
    /// A command, and what has to be true after it besides exit code 0.
    Wpi {
        args: Vec<String>,
        /// It opens the disk of the phone or a file that such a command
        /// wrote, which on macOS only root may.
        disk: bool,
        checks: Vec<Check>,
    },
    Pause(u64, &'static str),
    Remove(String),
}

enum Check {
    Says(String),
    NeverSays(&'static str),
    /// What `read-gpt` tells about the unlock.
    Table(Lock),
    NotEmpty(String),
    ZipHas(String, &'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lock {
    Locked,
    Unlocked,
    /// Some of the partitions of an unlock, but not those of a finished one.
    HalfWay,
}

/// What the plan is made for. All paths are absolute.
struct Target<'a> {
    socket: &'a str,
    stock: &'a str,
    donor: Option<&'a str>,
    /// A new folder for what belongs to this phone and this run.
    backups: &'a Path,
    /// What the partition table said before the first write.
    found: Lock,
    /// Whether it can work with the stock image.
    root_access: bool,
    /// See [`App::says`].
    says: &'a [(&'a str, &'a str)],
}

/// Everything that writes to the phone, in order. [`FLASH_BACK`] is the last
/// step and runs only after a failure.
fn life_cycle(target: &Target<'_>) -> Vec<Step> {
    use Check::{NeverSays, NotEmpty, Table, ZipHas};
    let says = |text: &str| {
        let app = target.says.iter().find(|(wpi, _)| *wpi == text);
        Check::Says(app.map_or(text, |(_, app)| app).to_owned())
    };
    let file = |name: &str| target.backups.join(name).display().to_string();
    let command = |args: &[&str], disk, checks| Action::Wpi {
        args: args
            .iter()
            .chain(&["--socket", target.socket, "--wait", WAIT])
            .map(|arg| (*arg).to_owned())
            .collect(),
        disk,
        checks,
    };
    let phone = |args: &[&str], checks| command(args, false, checks);
    let disk = |args: &[&str], checks| command(args, true, checks);
    let start_windows = |as_disk| {
        command(
            &["switch-mode", "normal"],
            as_disk,
            vec![
                says("Phone is in normal mode"),
                NeverSays("Windows on the phone may not be ready"),
            ],
        )
    };
    let settle = || Action::Pause(SETTLES, "Windows on the phone settles");
    let first_start = || Action::Pause(FIRST_START, "Windows on the phone sets itself up");
    let leaves = || Action::Pause(LEAVES, "the phone restarts");
    // As a disk command: the phone can still be a disk, after a failure or
    // without the steps for root access.
    let to_flash_mode = || {
        disk(
            &["switch-mode", "flash"],
            vec![says("Phone is in flash mode")],
        )
    };
    let read_gpt = |lock| phone(&["read-gpt"], vec![Table(lock)]);
    let secure_boot = |state| {
        let text = format!("UEFI Secure Boot: {state}");
        phone(&["phone-info"], vec![Check::Says(text)])
    };
    let backed_up = || says(wpi_backup::SUCCESS_MESSAGE);
    let save_provisioning = |archive: &str| {
        disk(
            &["backup-archive-provisioning", archive, "--yes"],
            vec![backed_up(), ZipHas(archive.to_owned(), "DPP.bin")],
        )
    };
    let copy = |efiesp: &str, main_os: &str| {
        disk(
            &["backup", "--efiesp", efiesp, "--main-os", main_os, "--yes"],
            vec![
                backed_up(),
                NotEmpty(efiesp.to_owned()),
                NotEmpty(main_os.to_owned()),
            ],
        )
    };
    let (check_efiesp, check_main_os) = (file("check-efiesp.img"), file("check-main-os.img"));
    // No command says whether root access is on. The one that turns it on in
    // image files says whether it was on, so it runs on copies.
    let root_access = |state: &str| Action::Wpi {
        args: [
            "enable-root-access-on-image",
            &check_efiesp,
            &check_main_os,
            "--yes",
        ]
        .map(str::to_owned)
        .to_vec(),
        disk: true,
        checks: vec![Check::Says(format!("{ROOT_ACCESS_MAIN_OS}: {state}"))],
    };

    let mut steps = Vec::new();
    if target.found == Lock::Unlocked {
        steps.push(Step {
            name: SAVE_FIRST,
            actions: vec![
                save_provisioning(&file("provisioning-before.zip")),
                start_windows(true),
                settle(),
            ],
            on_failure: OnFailure::Stop,
        });
    }
    let mut unlock = vec!["unlock-bootloader", target.stock];
    unlock.extend(target.donor);
    unlock.push("--yes");
    let flash_stock = || {
        phone(
            &["flash-ffu", target.stock],
            vec![says("FFU flashed successfully")],
        )
    };
    steps.extend([
        // First, because it shows that the way back works while the phone is
        // still locked.
        Step {
            name: FLASH,
            actions: vec![
                flash_stock(),
                leaves(),
                start_windows(false),
                first_start(),
                read_gpt(Lock::Locked),
            ],
            on_failure: OnFailure::FlashAgain,
        },
        Step {
            name: RESTART,
            actions: vec![to_flash_mode(), start_windows(false), settle()],
            on_failure: OnFailure::Stop,
        },
        Step {
            name: UNLOCK,
            actions: vec![
                disk(&unlock, vec![says("Bootloader unlocked!")]),
                start_windows(false),
                settle(),
                secure_boot("Disabled"),
                read_gpt(Lock::Unlocked),
            ],
            on_failure: OnFailure::GoTo(FLASH_BACK),
        },
        Step {
            name: BACK_UP,
            actions: vec![
                disk(
                    &["switch-mode", "mass-storage"],
                    vec![says("Phone is in mass storage mode")],
                ),
                save_provisioning(&file("provisioning.zip")),
                copy(&file("efiesp.img"), &file("main-os.img")),
                disk(
                    &["backup-archive", &file("system.zip"), "--yes"],
                    vec![
                        backed_up(),
                        ZipHas(file("system.zip"), wpi_backup::PARTITIONS_XML),
                    ],
                ),
            ],
            on_failure: OnFailure::GoTo(RELOCK),
        },
        // Goes on in mass storage mode: every visit to it writes to the phone
        // and may need the power button.
        Step {
            name: ROOT_ON,
            actions: vec![
                disk(
                    &["enable-root-access-on-phone", "--yes"],
                    vec![says("Root Access successfully enabled!")],
                ),
                copy(&check_efiesp, &check_main_os),
                root_access("was already patched"),
                start_windows(true),
                settle(),
            ],
            on_failure: OnFailure::GoTo(ROOT_OFF),
        },
        Step {
            name: ROOT_OFF,
            actions: vec![
                // Says so too when a file could not be put back.
                disk(
                    &["disable-root-access-on-phone", "--yes"],
                    vec![says("Root Access successfully disabled!")],
                ),
                copy(&check_efiesp, &check_main_os),
                root_access("patched"),
                Action::Remove(check_efiesp.clone()),
                Action::Remove(check_main_os.clone()),
                start_windows(true),
                settle(),
            ],
            on_failure: OnFailure::GoTo(RELOCK),
        },
        Step {
            name: RELOCK,
            actions: vec![
                to_flash_mode(),
                disk(
                    &["relock-phone", target.stock, "--yes"],
                    vec![
                        says("Phone is relocked"),
                        // It goes on and reports success after these.
                        NeverSays("Skipping Mass Storage mode"),
                        NeverSays("The storage of the phone is encrypted"),
                    ],
                ),
                leaves(),
                start_windows(false),
                settle(),
                secure_boot("Enabled"),
                read_gpt(Lock::Locked),
                start_windows(false),
            ],
            on_failure: OnFailure::GoTo(FLASH_BACK),
        },
        Step {
            name: FLASH_BACK,
            actions: vec![
                to_flash_mode(),
                flash_stock(),
                leaves(),
                start_windows(false),
                first_start(),
                read_gpt(Lock::Locked),
                start_windows(false),
            ],
            on_failure: OnFailure::Stop,
        },
    ]);
    if !target.root_access {
        steps.retain(|step| ![ROOT_ON, ROOT_OFF].contains(&step.name));
    }
    steps
}

/// The step after one that failed, with the phone in `mode`, or why nothing
/// more may be sent to it.
fn after_failure(steps: &[Step], failed: usize, mode: &str) -> Result<usize, String> {
    let next = match steps[failed].on_failure {
        OnFailure::Stop => {
            return Err("there is no next step that would help by itself".to_owned());
        }
        OnFailure::FlashAgain if mode != BOOT_LOADER => {
            return Err(format!("the phone is in {mode} and takes no image there"));
        }
        OnFailure::FlashAgain => FLASH_BACK,
        OnFailure::GoTo(name) => name,
    };
    steps
        .iter()
        .position(|step| step.name == next)
        .ok_or_else(|| format!("there is no step \"{next}\""))
}

impl Check {
    fn holds(&self, output: &str) -> Result<(), String> {
        let holds = match self {
            Check::Says(text) => output.contains(text),
            Check::NeverSays(text) => !output.contains(text),
            Check::Table(lock) => lock_in(output) == Some(*lock),
            Check::NotEmpty(file) => fs::metadata(file).is_ok_and(|file| file.len() > 0),
            Check::ZipHas(archive, entry) => File::open(archive)
                .ok()
                .and_then(|file| zip::ZipArchive::new(file).ok())
                .is_some_and(|mut zip| zip.by_name(entry).is_ok_and(|entry| entry.size() > 0)),
        };
        if holds {
            Ok(())
        } else {
            Err(format!("this did not hold: {self}"))
        }
    }
}

impl fmt::Display for Check {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Check::Says(text) => write!(f, "it says \"{text}\""),
            Check::NeverSays(text) => write!(f, "it does not say \"{text}\""),
            Check::Table(Lock::Unlocked) => f.write_str(
                "the partition table has IS_UNLOCKED and BACKUP_BS_NV, and no BACKUP_EFIESP",
            ),
            Check::Table(Lock::Locked) => f.write_str(
                "the partition table has no IS_UNLOCKED, no BACKUP_BS_NV and no BACKUP_EFIESP",
            ),
            Check::Table(Lock::HalfWay) => f.write_str("the partition table is half unlocked"),
            Check::NotEmpty(file) => write!(f, "{file} is not empty"),
            Check::ZipHas(archive, entry) => write!(f, "{archive} holds {entry}"),
        }
    }
}

/// A command as someone would type it.
fn typed(args: &[String]) -> String {
    let quoted = args.iter().map(|arg| {
        if arg.contains([' ', '(', '#']) {
            format!("\"{arg}\"")
        } else {
            arg.clone()
        }
    });
    quoted.collect::<Vec<_>>().join(" ")
}

/// The plan for a person to read.
fn describe(steps: &[Step], app: Option<&App>, sudo: bool) -> String {
    let mut text = String::new();
    for (number, step) in steps.iter().enumerate() {
        text += &format!("\nStep {}: {}\n", number + 1, step.name);
        if step.name == FLASH_BACK {
            text += "  (only when a step before it failed)\n";
        }
        for action in &step.actions {
            match action {
                Action::Wpi { args, disk, checks } => {
                    let root = if *disk && sudo { "sudo " } else { "" };
                    text += &match app.and_then(|app| (app.does)(args)) {
                        Some(how) => format!("  {root}{how}\n"),
                        None => format!("  {root}wpi {}\n", typed(args)),
                    };
                    for check in checks {
                        text += &format!("      passed when {check}\n");
                    }
                    if args[0] == "flash-ffu" {
                        text += "      an unlocked phone may need the image twice: if it then \
                                 stays in flash mode, it is flashed once more\n";
                    }
                }
                Action::Pause(seconds, why) => text += &format!("  wait {seconds} s: {why}\n"),
                Action::Remove(file) => text += &format!("  delete {file}\n"),
            }
        }
        text += &match step.on_failure {
            OnFailure::Stop => {
                "  if it fails: STOP, nothing more is sent to the phone\n".to_owned()
            }
            OnFailure::FlashAgain => {
                format!(
                    "  if it fails: go to \"{FLASH_BACK}\" if the phone is in {BOOT_LOADER}, else STOP\n"
                )
            }
            OnFailure::GoTo(name) => format!("  if it fails: go to \"{name}\"\n"),
        };
    }
    text
}

// ---------------------------------------------------------------------------
// What the output of `wpi` says
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct Device {
    /// Only Windows tells it.
    product_type: Option<String>,
    mode: String,
    socket: String,
    /// All that was said about it.
    line: String,
}

/// The phones in the output of `wpi devices`, which has a line such as
/// `  0421:06FC "Lumia 730 (RM-1040)": normal mode, bus 02 device 1, socket 02:1`
/// for each.
fn phones_in(devices: &str) -> Vec<Device> {
    devices
        .lines()
        .skip_while(|line| *line != "Phones:")
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .map(|line| {
            let (name, rest) = line
                .split_once("\": ")
                .or_else(|| line.split_once(": "))
                .unwrap_or(("", line));
            let product_type = name
                .strip_suffix(')')
                .and_then(|name| name.rsplit_once('('))
                .map(|(_, product_type)| product_type)
                .filter(|product_type| product_type.starts_with("RM-"));
            let socket = rest
                .split_once(", socket ")
                .and_then(|(_, rest)| rest.split(", ").next());
            Device {
                product_type: product_type.map(str::to_owned),
                mode: rest.split(", ").next().unwrap_or_default().to_owned(),
                socket: socket.unwrap_or_default().to_owned(),
                line: line.to_owned(),
            }
        })
        .collect()
}

/// The phones that are plugged in, or what to do before the test can start.
fn all_phones(devices: &str) -> Result<Vec<PluggedIn>, String> {
    let phones = phones_in(devices);
    if phones.is_empty() {
        return Err("No phone is plugged in. Plug in one with Windows running on it.".to_owned());
    }
    if devices.contains("Devices that look like a phone in another mode:") {
        return Err("Another device that looks like a phone is plugged in. Unplug it.".to_owned());
    }
    // Only Windows tells the type, and a phone in another mode can be a disk.
    if let Some(phone) = phones.iter().find(|phone| phone.mode != NORMAL) {
        return Err(format!(
            "The phone in socket {} is in {} and does not tell its type (such as RM-1077). \
             If a `wpi` still works on it, wait until that has ended. Then start Windows on it, \
             or unplug it, and run this again.",
            phone.socket, phone.mode
        ));
    }
    let found = phones
        .into_iter()
        .map(|phone| (phone.socket, phone.product_type));
    Ok(PluggedIn::all(found.collect()))
}

/// Whether the person wrote down that this type of phone may be erased.
fn is_listed(phone: &PluggedIn, list: &str) -> bool {
    let product_type = phone.product_type.as_deref().unwrap_or_default();
    list.split([' ', ','])
        .any(|listed| !listed.is_empty() && listed.eq_ignore_ascii_case(product_type))
}

fn names(phones: &[PluggedIn]) -> String {
    let names: Vec<String> = phones.iter().map(ToString::to_string).collect();
    names.join(", ")
}

/// The phones that may be erased, and those that are left alone.
fn split_by_list(
    phones: &[PluggedIn],
    list: &str,
) -> Result<(Vec<PluggedIn>, Vec<PluggedIn>), String> {
    let (listed, others): (Vec<_>, Vec<_>) = phones
        .iter()
        .cloned()
        .partition(|phone| is_listed(phone, list));
    if listed.is_empty() {
        return Err(format!(
            "This test ERASES phones, and no plugged-in phone is in {PHONES}. There is: {}. If you \
             want one erased, set {PHONES} to its type, such as RM-1077, and run this again. A \
             phone that does not tell its type is never erased.",
            names(&others)
        ));
    }
    Ok((listed, others))
}

/// Takes the phones one after the other with `run`, and gives what failed. A
/// failure does not stop the others, but a phone that stays a disk does: its
/// disk could be taken for that of the next one.
fn take_turns(
    listed: &[PluggedIn],
    run: impl Fn(&PluggedIn) -> Result<(), String>,
    devices: impl Fn() -> String,
) -> Vec<String> {
    let mut failures = Vec::new();
    for (index, phone) in listed.iter().enumerate() {
        if let Err(why) = run(phone) {
            failures.push(format!("{phone}: {why}"));
        }
        let is_disk = |shown: &Device| shown.socket == phone.socket && shown.mode == MASS_STORAGE;
        if phones_in(&devices()).iter().any(is_disk) {
            let mut why = format!(
                "The {phone} is still in mass storage mode. Hold its power button for about 10 \
                 seconds."
            );
            if let rest @ [_, ..] = &listed[index + 1..] {
                why += &format!(" Because of that these were not started: {}.", names(rest));
            }
            failures.push(why);
            break;
        }
    }
    failures
}

enum Look {
    /// The phone of this run, in this mode.
    There(String),
    /// It may be restarting.
    Away,
    Stop(String),
}

/// Whether `wpi devices` still shows `phone`, in a state in which a command
/// may be sent to it, and no other of `all` as a disk.
fn look_at(devices: &str, phone: &PluggedIn, all: &[PluggedIn]) -> Look {
    let shown = phones_in(devices);
    let other_disk = shown
        .iter()
        .find(|other| other.socket != phone.socket && other.mode == MASS_STORAGE);
    if let Some(other) = other_disk {
        let known = all.iter().find(|known| known.socket == other.socket);
        return Look::Stop(format!(
            "another phone is in mass storage mode, and nobody can tell its disk from the one of \
             this phone. Restart the {}: hold its power button for about 10 seconds",
            known.map_or_else(
                || format!("phone in socket {}", other.socket),
                ToString::to_string
            )
        ));
    }
    let Some(found) = shown.iter().find(|found| found.socket == phone.socket) else {
        return Look::Away;
    };
    if found.mode.starts_with(EMERGENCY) {
        return Look::Stop("the phone is in emergency download mode".to_owned());
    }
    if found.product_type.is_some() && found.product_type != phone.product_type {
        return Look::Stop("another phone is in the USB port of this one".to_owned());
    }
    Look::There(found.mode.clone())
}

/// What `read-gpt` says about the unlock, or `None` when it is no partition
/// table of a phone.
fn lock_in(table: &str) -> Option<Lock> {
    let has = |name: &str| {
        table
            .lines()
            .any(|line| line.contains(" - 0x") && line.split_whitespace().next() == Some(name))
    };
    if !has("MainOS") || !has("EFIESP") {
        return None;
    }
    Some(
        match (
            has("IS_UNLOCKED"),
            has("BACKUP_BS_NV"),
            has("BACKUP_EFIESP"),
        ) {
            (false, false, false) => Lock::Locked,
            (true, true, false) => Lock::Unlocked,
            _ => Lock::HalfWay,
        },
    )
}

/// Whether `phone-info` is about a phone with Bootloader Spec B: the tool
/// goes by the major version of the flash protocol.
fn is_spec_b(info: &str) -> Option<bool> {
    let version = info
        .lines()
        .find_map(|line| line.strip_prefix("Flash protocol: "))?;
    let major: u8 = version.split('.').next()?.parse().ok()?;
    Some(major >= 2)
}

/// An FFU image as `show-ffu` tells about it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Image {
    path: String,
    complete: bool,
    platform_id: String,
    os_version: String,
}

fn image_in(path: &str, shown: &str) -> Result<Image, String> {
    let value = |key: &str| {
        shown
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("`wpi show-ffu` has no \"{key}\" for {path}"))
    };
    Ok(Image {
        path: path.to_owned(),
        complete: !shown.contains("This image was only downloaded in part."),
        platform_id: value("Platform ID: ")?,
        os_version: value("OS version: ")?,
    })
}

/// The stock image for a phone with this platform ID, and the donor when the
/// unlock needs one.
fn choose<'a>(
    images: &'a [Image],
    platform_id: &str,
) -> Result<(&'a Image, Option<&'a Image>), String> {
    // The same comparison as the unlock makes.
    let fits = |image: &Image| {
        platform_id
            .get(..image.platform_id.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(&image.platform_id))
    };
    let stock: Vec<&Image> = images
        .iter()
        .filter(|image| image.complete && fits(image))
        .collect();
    let [stock] = stock[..] else {
        return Err(format!(
            "There are {} complete FFU images for this phone ({platform_id}) in its folder of \
             {FIRMWARE}. Keep exactly one.",
            stock.len()
        ));
    };
    let engine = default_engine().map_err(|error| error.to_string())?;
    let knows = |image: &Image| {
        supports_os_version(&engine, unlock_definition(true), &image.os_version).unwrap_or(false)
    };
    if knows(stock) {
        return Ok((stock, None));
    }
    match images.iter().find(|image| knows(image)) {
        Some(donor) => Ok((stock, Some(donor))),
        None => Err(format!(
            "The unlock does not know Windows {} of the stock image and needs a donor image. \
             Run `wpi download-donor-ffu --folder <the folder of this phone in {FIRMWARE}>`.",
            stock.os_version
        )),
    }
}

/// Whether root access can work, by how `enable-root-access-on-image` ended
/// on the partitions of the stock image. `None` when that does not tell.
fn root_access_works(success: bool, output: &str) -> Option<bool> {
    if success && output.contains(&format!("{ROOT_ACCESS_MAIN_OS}: patched")) {
        Some(true)
    } else if !success && output.contains("Failed to patch MainOS") {
        Some(false)
    } else {
        None
    }
}

/// Whether the image has to be flashed once more: a phone that had an unlocked
/// boot loader can stay in flash mode after the first time. `flash` is the
/// output of that flash, `failure` why Windows did not start after it.
fn needs_second_flash(flash: &str, failure: &str) -> bool {
    flash.contains("UEFI Secure Boot: Disabled")
        && failure.ends_with(": Error: the phone is in flash mode, not in normal mode")
}

/// Whether `wpi` waits for someone to restart the phone by hand. It has two
/// texts for that.
fn asks_for_a_person(line: &str) -> bool {
    line.contains("You need to restart the phone by hand now!")
        || line.contains("You need to manually reset your phone now!")
}

/// Whether a line has a number of the phone, which stays in the log.
pub fn is_private(line: &str) -> bool {
    [
        "Volume{",
        "Root key hash:",
        "Root Key Hash:",
        "RootKeyHash:",
        "serial number",
        "IMEI",
        "Public ID:",
        " MAC",
    ]
    .iter()
    .any(|word| line.contains(word))
}

/// Takes the lines that are complete out of what came so far. Progress ends
/// with a carriage return.
fn take_lines(pending: &mut Vec<u8>) -> Vec<String> {
    let is_end = |byte: &u8| matches!(byte, b'\n' | b'\r');
    let Some(end) = pending.iter().rposition(is_end) else {
        return Vec::new();
    };
    let lines: Vec<u8> = pending.drain(..=end).collect();
    String::from_utf8_lossy(&lines)
        .split(['\n', '\r'])
        .filter(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

// ---------------------------------------------------------------------------
// What must be there before anything is sent to the phone
// ---------------------------------------------------------------------------

fn text_of(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("Rename {}: its name is not text.", path.display()))
}

/// The FFU images in a folder and below it, without the backups.
fn find_images(folder: &Path) -> Result<Vec<String>, String> {
    let cannot = |error| format!("{} cannot be read: {error}", folder.display());
    let mut images = Vec::new();
    for entry in fs::read_dir(folder).map_err(cannot)? {
        let path = entry.map_err(cannot)?.path();
        if path.is_dir() {
            if !path.ends_with("backups") {
                images.extend(find_images(&path)?);
            }
        } else if path.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("ffu") || extension.eq_ignore_ascii_case("ffupart")
        }) {
            images.push(text_of(&path)?);
        }
    }
    images.sort();
    Ok(images)
}

/// The folder of this phone in the folder of the person.
fn firmware_folder(product_type: &str) -> Result<PathBuf, String> {
    let help = "See \"The life cycle of a phone\" in README.md.";
    let folder = std::env::var(FIRMWARE)
        .map(PathBuf::from)
        .map_err(|_| format!("{FIRMWARE} does not name the folder with the firmware. {help}"))?;
    if !folder.is_absolute() {
        return Err(format!("Give the full path of the folder in {FIRMWARE}."));
    }
    let folder = folder.join(product_type);
    if !folder.is_dir() {
        return Err(format!("There is no folder {}. {help}", folder.display()));
    }
    Ok(folder)
}

/// A new folder for what this run saves of the phone.
fn new_backups_folder(folder: &Path, sudo: bool) -> Result<PathBuf, String> {
    let backups = (1..)
        .map(|number: u32| folder.join("backups").join(number.to_string()))
        .find(|folder| !folder.exists())
        .ok_or("there is no free name for the backups")?;
    let cannot = |why: String| format!("{} cannot be used: {why}", backups.display());
    fs::create_dir_all(&backups).map_err(|error| cannot(error.to_string()))?;
    if sudo {
        // A backup made by root can only be read by root. The checks and the
        // person need to read it too.
        let user = std::env::var("USER").map_err(|error| cannot(error.to_string()))?;
        let rights = format!("user:{user} allow read,file_inherit");
        let output = Command::new("/bin/chmod")
            .args(["+a", &rights])
            .arg(&backups)
            .output()
            .map_err(|error| cannot(error.to_string()))?;
        if !output.status.success() {
            return Err(cannot(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
    }
    Ok(backups)
}

/// The line for `/etc/sudoers.d` with which the disk commands need no
/// password.
fn sudo_rule(user: &str, tool: &Tool) -> String {
    let programs = std::iter::once(&tool.wpi).chain(tool.app.as_ref().map(|app| &app.program));
    let programs: Vec<String> = programs
        .map(|program| program.display().to_string().replace(' ', "\\ "))
        .collect();
    format!(
        "{user} ALL=(root) NOPASSWD:SETENV: {}, /bin/dd if\\=/dev/rdisk0 of\\=/dev/null bs\\=4096 count\\=1",
        programs.join(", ")
    )
}

// ---------------------------------------------------------------------------
// The runner
// ---------------------------------------------------------------------------

fn log_folder() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("phone-tests")
}

/// To the screen only. A closed terminal must not end the test while `wpi`
/// writes, so this never fails.
fn print(text: &str) {
    let _ = writeln!(std::io::stdout(), "{text}");
}

/// Ctrl+C ends this test, but must not end a `wpi` that writes to the phone.
fn shield_from_ctrl_c(command: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    // CREATE_NEW_PROCESS_GROUP
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(command, 0x200);
}

/// Runs a command with its output in the log, gives every line to `show` as
/// it comes, and returns all of them. It never kills the command, and never
/// returns before the command has ended.
pub fn run_shown(
    command: &mut Command,
    log: &Path,
    show: impl Fn(&str),
) -> Result<(ExitStatus, String), String> {
    // Into a file, not a pipe: a pipe would break under `wpi` when this test
    // ends early, and `wpi` would end with it.
    let cannot = |error| format!("{} cannot be used: {error}", log.display());
    let mut output = File::open(log).map_err(cannot)?;
    output.seek(SeekFrom::End(0)).map_err(cannot)?;
    let log = OpenOptions::new().append(true).open(log).map_err(cannot)?;
    shield_from_ctrl_c(command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(cannot)?)
        .stderr(log)
        .spawn()
        .map_err(|error| format!("wpi does not start: {error}"))?;

    const LONG: Duration = Duration::from_secs(15 * 60);
    let start = Instant::now();
    let mut remind_at = LONG;
    let (mut pending, mut lines) = (Vec::new(), Vec::new());
    loop {
        // Before the output is read, so that its end is not missed.
        let status = child.try_wait().ok().flatten();
        let _ = output.read_to_end(&mut pending);
        if status.is_some() {
            pending.push(b'\n');
        }
        for line in take_lines(&mut pending) {
            show(&line);
            lines.push(line);
        }
        if let Some(status) = status {
            return Ok((status, lines.join("\n")));
        }
        if start.elapsed() >= remind_at {
            show(&format!(
                "(wpi has worked for {} minutes. That can be right. Leave the cable in, and do \
                 not stop anything.)",
                remind_at.as_secs() / 60
            ));
            remind_at += LONG;
        }
        sleep(Duration::from_millis(100));
    }
}

/// The program `wpi` with the settings in `home`, with `sudo` as root. It
/// never looks up or reports a flashing profile.
pub fn wpi_command(wpi: &Path, home: &Path, root: bool) -> Command {
    let mut command = if root {
        let mut home_is = std::ffi::OsString::from("HOME=");
        home_is.push(home);
        let mut command = Command::new("sudo");
        // sudo passes on only the variables on its own command line.
        command.arg("-n").arg(home_is).arg(NO_SHARING).arg(wpi);
        command
    } else {
        Command::new(wpi)
    };
    command.env("WPI_NO_SHARING", "1").envs(variables(home));
    command
}

/// `wpi devices`: lists what the system knows, and sends nothing to a phone.
fn devices(wpi: &Path) -> String {
    let output = Command::new(wpi)
        .arg("devices")
        .env("WPI_NO_SHARING", "1")
        .output();
    output.map_or_else(
        |_| String::new(),
        |output| String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

/// `phone-info` does not print the platform ID, so this asks with the call
/// behind that command. The phone has to be in flash mode.
fn platform_id(socket: &str) -> Result<String, String> {
    let mut lumia = Lumia::new(UsbBus::new());
    lumia.session_mut().follow(socket);
    let info = lumia
        .phone_info(&mut SwitchOptions::default())
        .map_err(|error| format!("the platform ID cannot be read: {error}"))?;
    info.platform_id
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "the phone does not tell its platform ID".to_owned())
}

/// The variables that keep the settings of a program in `home`.
pub fn variables(home: &Path) -> [(&'static str, PathBuf); 5] {
    [
        ("ALLUSERSPROFILE", home.to_owned()),
        ("APPDATA", home.join("AppData")),
        ("HOME", home.to_owned()),
        ("XDG_CONFIG_HOME", home.join("config")),
        ("XDG_DATA_HOME", home.join("data")),
    ]
}

pub struct Runner<'a> {
    pub tool: &'a Tool,
    /// The folder with the settings of this run.
    pub home: &'a Path,
    pub log: &'a Path,
    pub sudo: bool,
    pub phone: &'a PluggedIn,
    /// All that were plugged in at the start, with this one.
    pub all: &'a [PluggedIn],
    /// `None` until everything is there that has to be.
    pub report: Option<&'a Report>,
    /// Shows a text on the screen.
    pub print: fn(&str),
}

impl Runner<'_> {
    /// To the screen and to the log. This never fails either.
    pub fn say(&self, text: &str) {
        (self.print)(text);
        self.keep(text);
    }

    /// To the log alone.
    pub fn keep(&self, text: &str) {
        let _ = OpenOptions::new()
            .append(true)
            .open(self.log)
            .and_then(|mut log| writeln!(log, "{text}"));
    }

    /// Runs `wpi`, and gives its output when the exit code is 0.
    fn wpi(&self, args: &[String], disk: bool) -> Result<String, String> {
        let (status, output) = self.wpi_ends(args, disk)?;
        if status.success() {
            Ok(output)
        } else {
            let error = output
                .lines()
                .rfind(|line| line.starts_with("Error: ") && !is_private(line))
                .map(|line| format!(": {line}"))
                .unwrap_or_default();
            Err(format!("`wpi {}` failed ({status}){error}", args[0]))
        }
    }

    /// Runs `wpi`, shows its output as it comes, and gives it with the exit
    /// code. Whatever happens here, `wpi` is never killed and nothing returns
    /// before it has ended.
    fn wpi_ends(&self, args: &[String], disk: bool) -> Result<(ExitStatus, String), String> {
        let root = disk && self.sudo;
        self.say(&format!(
            "\n> {}wpi {}",
            if root { "sudo " } else { "" },
            typed(args)
        ));
        let mut command = wpi_command(&self.tool.wpi, self.home, root);
        command.args(args);
        let start = Instant::now();
        let (status, output) = run_shown(&mut command, self.log, |line| self.show(line))?;
        self.say(&format!("  ({status}, {:.0?})", start.elapsed()));
        Ok((status, output))
    }

    /// One line of `wpi` on the screen. It is in the log already.
    fn show(&self, line: &str) {
        if !is_private(line) {
            print(&format!("  {line}"));
        }
        if asks_for_a_person(line) {
            self.person_acts();
        }
    }

    pub fn person_acts(&self) {
        let line = "#".repeat(70);
        self.say(&format!(
            "\x07\n{line}\n{line}\n##\n\
             ##   THE PHONE NEEDS YOU NOW\n##\n\
             ##   It is the {}.\n\
             ##   Hold its power button for about 10 seconds, until it vibrates.\n\
             ##   Keep the cable plugged in. The test goes on by itself.\n\
             ##   (If wpi itself names other buttons, press those.)\n##\n\
             {line}\n{line}\n",
            self.phone
        ));
        if let Some(report) = self.report {
            report.person_acted();
        }
    }

    /// The mode of the phone, once it is there. An error means that nothing
    /// more may be sent to it.
    fn look(&self) -> Result<String, String> {
        let start = Instant::now();
        loop {
            match look_at(&devices(&self.tool.wpi), self.phone, self.all) {
                Look::There(mode) => return Ok(mode),
                Look::Stop(why) => return Err(why),
                Look::Away if start.elapsed() >= AWAY => {
                    return Err("the phone is not seen on USB any more".to_owned());
                }
                Look::Away => sleep(Duration::from_secs(1)),
            }
        }
    }

    /// Runs a command on the phone, after a look at it. A phone that cannot
    /// be told to leave mass storage mode is left to the person.
    fn on_phone(&self, args: &[String], disk: bool) -> Result<String, String> {
        let run = || match &self.tool.app {
            Some(app) if (app.does)(args).is_some() => (app.run)(self, args, disk),
            _ => self.wpi(args, disk),
        };
        self.look()?;
        let result = run();
        let leaves = args[0] == "switch-mode" && args[1] != "mass-storage";
        if result.is_ok() || !leaves || self.look()? != MASS_STORAGE {
            return result;
        }
        self.person_acts();
        let start = Instant::now();
        while self.look()? == MASS_STORAGE {
            if start.elapsed() >= AWAY {
                return result;
            }
            sleep(Duration::from_secs(1));
        }
        run()
    }

    fn on_computer(&self, args: &[&str]) -> Result<String, String> {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        self.wpi(&args, false)
    }

    /// Puts what is in the folder of the phone into the settings of this run.
    fn add_firmware(&self, folder: &Path) -> Result<Vec<Image>, String> {
        let mut images = Vec::new();
        for path in find_images(folder)? {
            self.on_computer(&["add-ffu", &path])?;
            let image = image_in(&path, &self.on_computer(&["show-ffu", &path])?)?;
            // Half an image would only be noticed half way through the flash.
            if image.complete {
                self.say("  Checking the image against its checksums. This can take minutes.");
                match wpi_lumiadb::download::verify_ffu(Path::new(&path), None, None) {
                    Ok(true) => {}
                    Ok(false) => return Err(format!("{path} is damaged. Download it again.")),
                    Err(error) => return Err(error.to_string()),
                }
            }
            images.push(image);
        }
        if !images.iter().any(|image| image.complete) {
            return Err(format!(
                "There is no complete FFU image in {}. See \"The life cycle of a phone\" in README.md.",
                folder.display()
            ));
        }
        self.on_computer(&["import-emergency", &text_of(folder)?])?;
        let profiles = folder.join("flashing-profiles.xml");
        if profiles.exists() {
            self.on_computer(&["import-flashing-profiles", &text_of(&profiles)?])?;
        }
        Ok(images)
    }

    /// Whether the disk commands have to run through `sudo`, or what is
    /// missing for them.
    fn needs_sudo(&self) -> Result<bool, String> {
        let Err(error) = SystemDisks::new().check_raw_access() else {
            return Ok(false);
        };
        if !cfg!(target_os = "macos") {
            return Err(format!(
                "The disk of the phone cannot be opened later: {error}."
            ));
        }
        // `-k`: a password that was typed a moment ago does not count. It
        // would run out half way through the test.
        let sudo = |args: &[&str]| {
            let mut command = Command::new("sudo");
            shield_from_ctrl_c(&mut command);
            let output = command.args(["-n", "-k"]).args(args).output();
            output
                .ok()
                .filter(|output| output.status.success())
                .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        };
        let home = format!("HOME={}", text_of(self.home)?);
        // Root has to see the settings of this run, which have an image.
        let wpi = sudo(&[
            &home,
            NO_SHARING,
            &text_of(&self.tool.wpi)?,
            "list-repository",
        ]);
        let app = match &self.tool.app {
            Some(app) => sudo(&[&home, &text_of(&app.program)?, "--help"]).is_some(),
            None => true,
        };
        if !app || !wpi.is_some_and(|list| list.contains("FFU 0:")) {
            return Err(format!(
                "The commands that open the disk of the phone have to run as root, without a \
                 password. Run\n  sudo visudo -f /etc/sudoers.d/wpi-phone-tests\nand write this \
                 one line into it:\n  {}\nDelete that file after the tests: with it, any program \
                 of yours can become root.",
                sudo_rule(
                    &std::env::var("USER").unwrap_or_else(|_| "<you>".to_owned()),
                    self.tool
                )
            ));
        }
        // What the tool opens for the same question.
        let first_disk = ["if=/dev/rdisk0", "of=/dev/null", "bs=4096", "count=1"];
        if sudo(&[&["/bin/dd"], &first_disk[..]].concat()).is_none() {
            return Err(
                "Not even root may open a disk here. Give your terminal Full Disk Access (System \
                 Settings > Privacy & Security), start it again and run this again."
                    .to_owned(),
            );
        }
        Ok(true)
    }

    /// Reads what the plan depends on and saves the partition table: whether
    /// the phone has Bootloader Spec B, its platform ID, and the state of its
    /// boot loader. It writes nothing to the phone and leaves it in the boot
    /// manager.
    fn read_the_phone(&self, backups: &Path) -> Result<(bool, String, Lock), String> {
        let phone = |args: &[&str]| {
            let args: Vec<String> = args
                .iter()
                .chain(&["--socket", &self.phone.socket, "--wait", WAIT])
                .map(|arg| (*arg).to_owned())
                .collect();
            self.on_phone(&args, false)
        };
        phone(&["switch-mode", "normal"])?;
        let info = phone(&["phone-info"])?;
        if let Some(report) = self.report {
            report.learn(&info);
        }
        let spec_b = is_spec_b(&info).ok_or("`phone-info` does not tell the flash protocol")?;
        let platform_id = platform_id(&self.phone.socket)?;
        let lock = lock_in(&phone(&["read-gpt"])?)
            .ok_or("the partition table has no MainOS and EFIESP")?;

        let xml = backups.join("gpt.xml");
        phone(&["backup-gpt", &text_of(&xml)?])?;
        if !fs::read_to_string(&xml).is_ok_and(|xml| xml.contains("MainOS")) {
            return Err(format!(
                "{} has no partition table in it",
                backups.display()
            ));
        }
        Ok((spec_b, platform_id, lock))
    }

    /// Whether root access can work after the flash, tried on the partitions
    /// of the stock image. The version in its header does not tell: the
    /// patches go by the files.
    fn try_root_access(
        &self,
        folder: &Path,
        stock: &Image,
        donor: Option<&Image>,
    ) -> Result<bool, String> {
        self.say("\nTrying root access on a copy of the stock image. This can take minutes.");
        // Deleted at every way out of here.
        let copy = tempfile::Builder::new()
            .prefix("root-access-")
            .tempdir_in(folder)
            .map_err(|error| format!("{} cannot be written: {error}", folder.display()))?;
        for partition in ["EFIESP", "MainOS"] {
            self.on_computer(&["dump-ffu", &stock.path, &text_of(copy.path())?, partition])?;
        }
        let mut args = vec![
            "enable-root-access-on-image".to_owned(),
            text_of(&copy.path().join("EFIESP.bin"))?,
            text_of(&copy.path().join("MainOS.bin"))?,
        ];
        args.extend(donor.map(|donor| donor.path.clone()));
        args.push("--yes".to_owned());
        let (status, output) = self.wpi_ends(&args, false)?;
        root_access_works(status.success(), &output).ok_or_else(|| {
            format!(
                "`wpi {}` does not tell whether root access can work ({status}):\n{output}",
                args[0]
            )
        })
    }

    fn run_command(&self, args: &[String], disk: bool, checks: &[Check]) -> Result<String, String> {
        let output = if args.iter().any(|arg| arg == "--socket") {
            self.on_phone(args, disk)?
        } else {
            self.wpi(args, disk)?
        };
        for check in checks {
            check.holds(&output)?;
            self.say(&format!("  checked: {check}"));
        }
        Ok(output)
    }

    fn run_step(&self, step: &Step) -> Result<(), String> {
        // The flash right before a command, with its output.
        let mut flashed = None;
        for action in &step.actions {
            match action {
                Action::Wpi { args, disk, checks } => {
                    let before = flashed.take();
                    match self.run_command(args, *disk, checks) {
                        Ok(output) if args[0] == "flash-ffu" => {
                            flashed = Some((args, checks, output));
                        }
                        Ok(_) => {}
                        Err(why) => {
                            let Some((flash, flash_checks, _)) =
                                before.filter(|(.., output)| needs_second_flash(output, &why))
                            else {
                                return Err(why);
                            };
                            self.say(
                                "\n  The phone was unlocked and is still in flash mode: flashing \
                                 the same image a second time.",
                            );
                            if let Some(report) = self.report {
                                report.step(FLASH_TWICE);
                            }
                            self.run_command(flash, false, flash_checks)?;
                            sleep(Duration::from_secs(LEAVES));
                            self.run_command(args, *disk, checks)?;
                        }
                    }
                }
                Action::Pause(seconds, why) => {
                    self.say(&format!("\n  Waiting {seconds} s: {why}."));
                    sleep(Duration::from_secs(*seconds));
                }
                Action::Remove(file) => fs::remove_file(file)
                    .map_err(|error| format!("{file} cannot be deleted: {error}"))?,
            }
        }
        Ok(())
    }

    /// Runs the plan. Gives what failed, and why the test stopped if it did.
    fn run_steps(&self, steps: &[Step]) -> Vec<String> {
        let mut failures = Vec::new();
        let mut index = 0;
        while let Some(step) = steps.get(index) {
            if step.name == FLASH_BACK && failures.is_empty() {
                break;
            }
            self.say(&format!("\n===== {} =====", step.name));
            if let Some(report) = self.report {
                report.step(step.name);
            }
            let Err(why) = self.run_step(step) else {
                index += 1;
                continue;
            };
            if let Some(report) = self.report {
                report.failed();
            }
            self.say(&format!("\n!!!!! FAILED: {}: {why}", step.name));
            failures.push(format!("{}: {why}", step.name));
            match self
                .look()
                .and_then(|mode| after_failure(steps, index, &mode))
            {
                Ok(next) => index = next,
                Err(why) => {
                    failures.push(format!(
                        "STOPPED, nothing more is sent to the phone: {why}. \
                         See \"When it stops\" in README.md."
                    ));
                    break;
                }
            }
        }
        failures
    }
}

/// Takes one phone through its life cycle. `line` is what `wpi devices` said
/// about it.
fn run(
    tool: &Tool,
    phone: &PluggedIn,
    all: &[PluggedIn],
    line: &str,
    log: &Path,
) -> Result<(), String> {
    // Any value: someone who writes "true" does not want the phone erased.
    let dry_run = std::env::var_os(DRY_RUN).is_some_and(|value| !value.is_empty());

    let product_type = phone.product_type.as_deref().unwrap_or_default();
    let home = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut runner = Runner {
        tool,
        home: home.path(),
        log,
        sudo: false,
        phone,
        all,
        report: None,
        print,
    };
    runner.say("===== check the files and the rights =====");
    // The phones before this one took hours.
    runner.look()?;
    let folder = firmware_folder(product_type)?;
    let images = runner.add_firmware(&folder)?;
    runner.sudo = runner.needs_sudo()?;
    let backups = new_backups_folder(&folder, runner.sudo)?;

    // From here on there is a result. A dry run is none, so it goes where
    // those of the simulated phone go.
    let report = Report::start(&log_folder(), tool.name, dry_run)
        .on(phone)
        .life_cycle();
    report.learn(line);
    runner.report = Some(&report);
    runner.say(&format!("\n===== {READ} ====="));
    report.step(READ);
    let (spec_b, platform_id, found) = runner.read_the_phone(&backups)?;
    runner.say(&format!(
        "\nThe partition table is in {}",
        backups.display()
    ));

    let normal = ["switch-mode", "normal", "--socket", &phone.socket].map(str::to_owned);
    if !spec_b {
        for step in [
            SAVE_FIRST, FLASH, RESTART, UNLOCK, BACK_UP, ROOT_ON, ROOT_OFF, RELOCK,
        ] {
            report.skip(step, "older boot loader");
        }
        runner.on_phone(&normal, false)?;
        report.passed();
        runner.say("\nThis phone has the older boot loader (Spec A). Nothing is written to it.");
        return Ok(());
    }

    let chosen = choose(&images, &platform_id).and_then(|(stock, donor)| {
        let root_access = runner.try_root_access(&folder, stock, donor)?;
        Ok((stock, donor, root_access))
    });
    let (stock, donor, root_access) = match chosen {
        Ok(chosen) => chosen,
        Err(why) => {
            return Err(match runner.on_phone(&normal, false) {
                Ok(_) => why,
                Err(more) => format!("{why}\n{more}"),
            });
        }
    };
    let steps = life_cycle(&Target {
        socket: &phone.socket,
        stock: &stock.path,
        donor: donor.map(|donor| donor.path.as_str()),
        backups: &backups,
        found,
        root_access,
        says: tool.app.as_ref().map_or(&[], |app| app.says),
    });
    if !root_access {
        const WHY: &str = "the patches do not know the Windows of the stock image";
        runner.say(&format!("\nThis run leaves out root access: {WHY}."));
        for step in [ROOT_ON, ROOT_OFF] {
            report.skip(step, WHY);
        }
    }
    runner.say(&format!(
        "\nThe plan for this {product_type}. Before each command the test looks at the phone, and \
         stops for good when\nit is in emergency mode, away for {} minutes, not the same phone, or \
         when another phone is in mass storage mode.\n{}",
        AWAY.as_secs() / 60,
        describe(&steps, tool.app.as_ref(), runner.sudo)
    ));
    if found != Lock::Unlocked {
        report.skip(SAVE_FIRST, "no finished unlock on the phone");
    }
    if dry_run {
        for step in steps.iter().filter(|step| step.name != FLASH_BACK) {
            report.skip(step.name, "dry run");
        }
        runner.on_phone(&normal, false)?;
        report.passed();
        runner.say(&format!(
            "\nDry run: nothing was written to the phone. Run it without {DRY_RUN} to do the above."
        ));
        return Ok(());
    }

    let mut failures = runner.run_steps(&steps);
    // Also after a failure: the search for a profile can take hours.
    let profiles = text_of(&folder.join("flashing-profiles.xml"))?;
    if let Err(why) = runner.on_computer(&["export-flashing-profiles", &profiles]) {
        failures.push(why);
    }
    if failures.is_empty() {
        report.passed();
        return Ok(());
    }
    report.failed();
    Err(failures.join("\n"))
}

/// Takes the listed phones, one after the other.
pub fn run_all(tool: &Tool) -> Result<(), String> {
    let shown = devices(&tool.wpi);
    let all = all_phones(&shown)?;
    let (listed, others) = split_by_list(&all, &std::env::var(PHONES).unwrap_or_default())?;
    if !others.is_empty() {
        print(&format!("Skipped, not in {PHONES}: {}", names(&others)));
    }
    let failures = take_turns(
        &listed,
        |phone| {
            print(&format!("\n########## {phone} ##########"));
            let folder = phone.folder(&log_folder());
            let log = folder.join(format!("{}-life-cycle.log", tool.name));
            fs::create_dir_all(&folder)
                .and_then(|()| fs::write(&log, ""))
                .map_err(|error| format!("{} cannot be written: {error}", log.display()))?;
            let line = phones_in(&shown)
                .into_iter()
                .find(|device| device.socket == phone.socket)
                .map(|device| device.line);
            let result = run(tool, phone, &all, &line.unwrap_or_default(), &log);
            print(&format!("\nLog: {}", log.display()));
            result
        },
        || devices(&tool.wpi),
    );
    if failures.is_empty() {
        return Ok(());
    }
    Err(failures.join("\n\n"))
}

pub mod tests {
    use lumia_flashapp::{FlashAppPhoneInfo, FlashAppType, LogAudience};

    use super::*;

    const SOCKET: &str = "02:1";

    /// The output of `wpi devices` with these lines about phones.
    fn listed(phones: &[&str]) -> String {
        if phones.is_empty() {
            return "No phone found in a mode this tool knows.\n".to_owned();
        }
        let lines: String = phones.iter().map(|line| format!("  {line}\n")).collect();
        format!("Phones:\n{lines}")
    }

    fn windows(product_type: &str, socket: &str) -> String {
        format!(
            "0421:06FC \"Lumia 640 Dual SIM ({product_type})\": normal mode, bus 02 device 1, \
             socket {socket}, serial number 5E71A1"
        )
    }

    fn boot_loader(mode: &str) -> String {
        format!("0421:066E \"Lumia\": {mode}, bus 02 device 4, socket {SOCKET}")
    }

    /// The output of `wpi read-gpt` with these partitions besides the usual.
    fn table(more: &[&str]) -> String {
        let names = ["DPP", "UEFI_BS_NV", "BACKUP_SBL1", "EFIESP", "MainOS"];
        let rows = names.iter().chain(more).map(|name| {
            format!(
                "{name:<20}0x{:08X} - 0x{:08X}    \\\\?\\Volume{{b36a}}\\\n",
                0x1000, 0x4FFF
            )
        });
        format!("Phone found in flash mode\n{}", rows.collect::<String>())
    }

    fn target(found: Lock, donor: Option<&str>) -> Target<'_> {
        Target {
            socket: SOCKET,
            stock: "/fw/RM-1077/stock.ffu",
            donor,
            backups: Path::new("/fw/RM-1077/backups/1"),
            found,
            root_access: true,
            says: &[],
        }
    }

    fn plan(found: Lock, donor: Option<&str>) -> Vec<Step> {
        life_cycle(&target(found, donor))
    }

    /// The commands of the plan with the most steps and files.
    pub fn every_command() -> Vec<Vec<String>> {
        plan(Lock::Unlocked, Some("/fw/RM-1077/donor.ffupart"))
            .into_iter()
            .flat_map(|step| step.actions)
            .filter_map(|action| match action {
                Action::Wpi { args, .. } => Some(args),
                _ => None,
            })
            .collect()
    }

    fn position(steps: &[Step], name: &str) -> usize {
        steps.iter().position(|step| step.name == name).unwrap()
    }

    /// Phones in Windows, by type and socket.
    fn plugged(phones: &[(&str, &str)]) -> Vec<PluggedIn> {
        let lines: Vec<String> = phones
            .iter()
            .map(|(product_type, socket)| windows(product_type, socket))
            .collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        all_phones(&listed(&lines)).unwrap()
    }

    #[test]
    fn the_test_starts_only_with_phones_that_run_windows() {
        // The name of a bus on Windows has brackets.
        let long = "PCIROOT(0)#PCI(1400)#USBROOT(0):1.2";
        let phones = plugged(&[("RM-1077", long), ("RM-1040", SOCKET)]);
        assert_eq!(
            names(&phones),
            format!("RM-1040 in socket {SOCKET}, RM-1077 in socket {long}")
        );

        let one = windows("RM-1077", SOCKET);
        for devices in [
            listed(&[]),
            listed(&[&boot_loader(BOOT_LOADER)]),
            listed(&[&windows("RM-1077", "02:2"), &boot_loader(BOOT_LOADER)]),
            listed(&[&windows("RM-1077", "02:2"), &boot_loader(MASS_STORAGE)]),
            format!(
                "{}Devices that look like a phone in another mode:\n  0421:0001: not in a mode\n",
                listed(&[&one])
            ),
        ] {
            assert!(all_phones(&devices).is_err(), "{devices}");
        }
    }

    #[test]
    fn only_listed_phones_are_taken() {
        let split = |phones: &[(&str, &str)], list| {
            split_by_list(&plugged(phones), list)
                .map(|(listed, others)| (names(&listed), names(&others)))
        };
        let one = [("RM-1077", SOCKET)];
        let its_name = || "RM-1077 in socket 02:1".to_owned();
        for list in [
            "RM-1077",
            "RM-1040, rm-1077",
            "RM-1040 RM-1077",
            "RM-1040,RM-1077",
        ] {
            assert_eq!(split(&one, list), Ok((its_name(), String::new())), "{list}");
        }
        for list in [
            "", " ", ",", "all", "*", "RM-107", "RM-10777", "1077", "RM-1040",
        ] {
            assert!(split(&one, list).is_err(), "{list}");
        }

        let three = [
            ("RM-1040", "02:3"),
            ("RM-1077", "02:1"),
            ("RM-1077", "02:2"),
        ];
        assert_eq!(
            split(&three, "RM-1077"),
            Ok((
                "RM-1077 in socket 02:1, RM-1077 in socket 02:2".to_owned(),
                "RM-1040 in socket 02:3".to_owned()
            ))
        );
        // One without a type is no listed one, whatever the list says.
        let silent = "0421:0661: normal mode, bus 02 device 1, socket 02:2";
        let phones = all_phones(&listed(&[&windows("RM-1077", SOCKET), silent])).unwrap();
        for list in ["RM-1077,", "RM-1077, ,"] {
            let (listed, others) = split_by_list(&phones, list).unwrap();
            assert_eq!(names(&listed), its_name());
            assert_eq!(names(&others), "phone of unknown type in socket 02:2");
        }
    }

    #[test]
    fn a_phone_that_stays_a_disk_ends_the_test() {
        let phones = plugged(&[("RM-1040", SOCKET), ("RM-1077", "02:2"), ("RM-976", "02:3")]);
        let turns = |devices: &dyn Fn() -> String| {
            let turns = std::cell::RefCell::new(Vec::new());
            let run = |phone: &PluggedIn| {
                turns.borrow_mut().push(phone.socket.clone());
                Err("it failed".to_owned())
            };
            let failures = take_turns(&phones, run, devices);
            (turns.into_inner(), failures)
        };

        // A failure alone does not stop the others.
        let (taken, failures) = turns(&|| listed(&[&boot_loader(BOOT_LOADER)]));
        assert_eq!(taken, [SOCKET, "02:2", "02:3"]);
        assert_eq!(failures.len(), 3);
        assert_eq!(failures[1], "RM-1077 in socket 02:2: it failed");

        let (taken, failures) = turns(&|| listed(&[&boot_loader(MASS_STORAGE)]));
        assert_eq!(taken, [SOCKET]);
        assert!(failures[1].contains("The RM-1040 in socket 02:1 is still in mass storage mode"));
        assert!(
            failures[1].ends_with("not started: RM-1077 in socket 02:2, RM-976 in socket 02:3."),
            "{failures:?}"
        );
    }

    #[test]
    fn the_test_stops_at_a_phone_it_may_not_touch() {
        let all = plugged(&[("RM-1077", SOCKET), ("RM-1040", "02:2")]);
        let look = |phones: &[&str]| look_at(&listed(phones), &all[0], &all);
        let stops = |phones: &[&str]| match look(phones) {
            Look::Stop(why) => why,
            _ => panic!("it goes on with {phones:?}"),
        };
        let mine = windows("RM-1077", SOCKET);
        let other = windows("RM-1040", "02:2");
        assert!(matches!(look(&[]), Look::Away));
        assert!(matches!(look(&[&other]), Look::Away));
        assert!(matches!(look(&[&mine]), Look::There(mode) if mode == NORMAL));
        assert!(matches!(look(&[&other, &mine]), Look::There(mode) if mode == NORMAL));
        // Outside Windows the phone does not tell its type.
        for mode in [BOOT_LOADER, MASS_STORAGE] {
            let mine = boot_loader(mode);
            assert!(matches!(look(&[&mine, &other]), Look::There(found) if found == mode));
        }
        stops(&[&windows("RM-1040", SOCKET)]);
        stops(&[&boot_loader(
            "Qualcomm emergency mode (waiting for a flash programmer)",
        )]);

        // Whatever this phone does, no other one may be a disk.
        for mine in [&mine, &boot_loader(BOOT_LOADER), &boot_loader(MASS_STORAGE)] {
            for (socket, name) in [
                ("02:2", "Restart the RM-1040 in socket 02:2:"),
                ("02:3", "Restart the phone in socket 02:3:"),
            ] {
                let disk = boot_loader(MASS_STORAGE).replace(SOCKET, socket);
                let why = stops(&[mine, &disk]);
                assert!(why.contains(name), "{why}");
            }
        }
        // Also while this one is away.
        stops(&[&boot_loader(MASS_STORAGE).replace(SOCKET, "02:2")]);
    }

    #[test]
    fn the_partition_table_tells_the_unlock() {
        assert_eq!(lock_in(&table(&[])), Some(Lock::Locked));
        assert_eq!(
            lock_in(&table(&["IS_UNLOCKED", "BACKUP_BS_NV"])),
            Some(Lock::Unlocked)
        );
        for stopped in [
            &["BACKUP_BS_NV"][..],
            &["IS_UNLOCKED"],
            &["BACKUP_BS_NV", "BACKUP_EFIESP"],
            &["IS_UNLOCKED", "BACKUP_BS_NV", "BACKUP_EFIESP"],
        ] {
            assert_eq!(lock_in(&table(stopped)), Some(Lock::HalfWay), "{stopped:?}");
        }
        assert_eq!(lock_in(""), None);
        assert_eq!(lock_in("MainOS and EFIESP cannot be read"), None);
    }

    #[test]
    fn the_phone_info_tells_the_boot_loader() {
        let info = |major, secure_boot| {
            let info = FlashAppPhoneInfo {
                app: Some(FlashAppType::FlashApp),
                flash_app_protocol_version_major: major,
                flash_app_protocol_version_minor: 34,
                platform_secure_boot_enabled: true,
                uefi_secure_boot_enabled: secure_boot,
                ..FlashAppPhoneInfo::default()
            };
            info.log_lines(LogAudience::Console).join("\n")
        };
        assert_eq!(is_spec_b(&info(2, true)), Some(true));
        assert_eq!(is_spec_b(&info(1, true)), Some(false));
        assert_eq!(is_spec_b("Flash app: 2.57"), None);
        let on = Check::Says("UEFI Secure Boot: Enabled".to_owned());
        let off = Check::Says("UEFI Secure Boot: Disabled".to_owned());
        assert!(on.holds(&info(2, true)).is_ok() && off.holds(&info(2, true)).is_err());
        assert!(on.holds(&info(2, false)).is_err() && off.holds(&info(2, false)).is_ok());
    }

    #[test]
    fn the_stock_image_is_the_complete_one_for_the_phone() {
        let image = |path: &str, platform_id: &str, os_version: &str, partial: bool| {
            let part = if partial {
                "This image was only downloaded in part.\n"
            } else {
                ""
            };
            let shown = format!(
                "FFU: {path}\n{part}Platform ID: {platform_id}\nFirmware version: 02177.0\n\
                 OS version: {os_version}\n\nPartition table:\n"
            );
            image_in(path, &shown).unwrap()
        };
        const PHONE: &str = "Nokia.MSM8226.P6036.1.2";
        const MINE: &str = "Nokia.MSM8226.P6036";
        let new = image("new.ffu", MINE, "10.0.10586.318", false);
        // What the header of Windows Phone 8.10.15127 says.
        let old = image("old.ffu", MINE, "6.3.9651.2", false);
        let part = image("part.ffupart", MINE, "10.0.10586.318", true);
        let other = image("other.ffu", "Nokia.MSM8974.P6081", "10.0.10586.318", false);
        let donor = image("donor.ffupart", "Microsoft.X", "10.0.10586.318", true);

        let images = [part.clone(), other.clone(), new.clone()];
        assert_eq!(choose(&images, PHONE), Ok((&images[2], None)));
        let images = [donor, old.clone()];
        assert_eq!(choose(&images, PHONE), Ok((&images[1], Some(&images[0]))));
        for images in [
            &[][..],
            &[part, other],
            &[new, old.clone()],
            // No donor.
            &[old],
        ] {
            assert!(choose(images, PHONE).is_err(), "{images:?}");
        }
        assert!(image_in("x.ffu", "FFU: x.ffu\nPlatform ID: \n").is_err());
    }

    #[test]
    fn the_stock_image_tells_whether_root_access_can_work() {
        let start = "This will change:\n  MainOS MainOS.bin: the boot files and the system files \
                     for Root Access (SecureBootHack-MainOS, RootAccess-MainOS)\n";
        let ends = |success, end: &str| root_access_works(success, &format!("{start}{end}"));
        let patched = "RootAccess-MainOS: patched (version 10.0.10586.107)";
        let unknown = "Error: Failed to patch MainOS: An error occured while patching";
        assert_eq!(ends(true, patched), Some(true));
        assert_eq!(ends(false, unknown), Some(false));
        for (success, end) in [
            (false, "Error: Failed to patch bootloader: An error occured"),
            (false, "Error: No space left on device (os error 28)"),
            (false, patched),
            (true, unknown),
            (true, "RootAccess-MainOS: was already patched (version 1)"),
            (true, ""),
        ] {
            assert_eq!(ends(success, end), None, "{success} {end}");
        }
    }

    #[test]
    fn the_plan_has_every_step_in_order() {
        let names = |steps: &[Step]| steps.iter().map(|step| step.name).collect::<Vec<_>>();
        let rest = [
            FLASH, RESTART, UNLOCK, BACK_UP, ROOT_ON, ROOT_OFF, RELOCK, FLASH_BACK,
        ];
        assert_eq!(names(&plan(Lock::Locked, None)), rest);
        assert_eq!(names(&plan(Lock::HalfWay, None)), rest);
        let unlocked = names(&plan(Lock::Unlocked, None));
        assert_eq!((unlocked[0], &unlocked[1..]), (SAVE_FIRST, &rest[..]));
    }

    #[test]
    fn the_plan_works_without_root_access() {
        let steps = life_cycle(&Target {
            root_access: false,
            ..target(Lock::Locked, None)
        });
        let names: Vec<_> = steps.iter().map(|step| step.name).collect();
        assert_eq!(names, [FLASH, RESTART, UNLOCK, BACK_UP, RELOCK, FLASH_BACK]);
        for (index, step) in steps.iter().enumerate() {
            let next = after_failure(&steps, index, BOOT_LOADER).map(|next| steps[next].name);
            match step.on_failure {
                OnFailure::Stop => assert!(next.is_err(), "{}", step.name),
                OnFailure::FlashAgain => assert_eq!(next, Ok(FLASH_BACK)),
                OnFailure::GoTo(name) => assert_eq!(next, Ok(name)),
            }
        }
    }

    #[test]
    fn every_command_of_the_plan_is_for_this_phone_and_asks_nothing() {
        const ASK: [&str; 7] = [
            "unlock-bootloader",
            "relock-phone",
            "enable-root-access-on-phone",
            "disable-root-access-on-phone",
            "enable-root-access-on-image",
            "backup",
            "backup-archive",
        ];
        const NEVER_ASK: [&str; 4] = ["flash-ffu", "switch-mode", "phone-info", "read-gpt"];
        for step in plan(Lock::Unlocked, Some("/fw/RM-1077/donor.ffupart")) {
            for action in &step.actions {
                let Action::Wpi { args, checks, .. } = action else {
                    continue;
                };
                let name = args[0].trim_end_matches("-provisioning");
                assert!(!checks.is_empty(), "{args:?} is not checked");
                let asks = ASK.contains(&name);
                assert!(asks || NEVER_ASK.contains(&name), "{args:?} is new");
                assert_eq!(args.iter().any(|arg| arg == "--yes"), asks, "{args:?}");
                if name != "enable-root-access-on-image" {
                    assert!(
                        args.ends_with(&["--socket", SOCKET, "--wait", WAIT].map(str::to_owned))
                    );
                }
                if name == "switch-mode" {
                    assert!(["normal", "flash", "mass-storage"].contains(&&*args[1]));
                }
            }
        }
    }

    #[test]
    fn a_step_after_a_failure_can_leave_mass_storage_mode() {
        let steps = plan(Lock::Locked, None);
        for name in [ROOT_OFF, RELOCK, FLASH_BACK] {
            let first = &steps[position(&steps, name)].actions[0];
            assert!(matches!(first, Action::Wpi { disk: true, .. }), "{name}");
        }
    }

    #[test]
    fn a_failure_leads_to_the_step_that_helps() {
        let steps = plan(Lock::Unlocked, None);
        let next = |failed, mode| {
            after_failure(&steps, position(&steps, failed), mode).map(|next| steps[next].name)
        };
        assert_eq!(next(UNLOCK, MASS_STORAGE), Ok(FLASH_BACK));
        assert_eq!(next(BACK_UP, MASS_STORAGE), Ok(RELOCK));
        assert_eq!(next(ROOT_ON, MASS_STORAGE), Ok(ROOT_OFF));
        assert_eq!(next(ROOT_OFF, NORMAL), Ok(RELOCK));
        assert_eq!(next(RELOCK, NORMAL), Ok(FLASH_BACK));
        // Once more only while the phone takes an image.
        assert_eq!(next(FLASH, BOOT_LOADER), Ok(FLASH_BACK));
        assert!(next(FLASH, NORMAL).is_err());
        for step in [SAVE_FIRST, RESTART, FLASH_BACK] {
            assert!(next(step, BOOT_LOADER).is_err(), "{step}");
        }
        // No failure leads back, so the test cannot go round in circles.
        for (index, step) in steps.iter().enumerate() {
            if let Ok(next) = after_failure(&steps, index, BOOT_LOADER) {
                assert!(next > index, "{}", step.name);
            }
        }
    }

    #[test]
    fn only_an_unlocked_phone_left_in_flash_mode_gets_a_second_flash() {
        let flash = |uefi| format!("SecureBoot: Disabled (UEFI Secure Boot: {uefi})\n");
        let failed = |error| format!("`wpi switch-mode` failed (exit status: 1){error}");
        let stuck = failed(": Error: the phone is in flash mode, not in normal mode");
        assert!(needs_second_flash(&flash("Disabled"), &stuck));
        assert!(!needs_second_flash(&flash("Enabled"), &stuck));
        for error in [
            "",
            ": Error: the phone is in mass storage mode, not in normal mode",
            ": Error: the phone is in flash mode, not in mass storage mode",
        ] {
            assert!(
                !needs_second_flash(&flash("Disabled"), &failed(error)),
                "{error}"
            );
        }
        let unmet = "this did not hold: it says \"Phone is in normal mode\"";
        assert!(!needs_second_flash(&flash("Disabled"), unmet));
    }

    #[test]
    fn exit_code_0_is_not_enough() {
        let steps = plan(Lock::Locked, None);
        let holds = |step: &str, command: &str, output: &str| {
            let actions = &steps[position(&steps, step)].actions;
            let checks = actions.iter().find_map(|action| match action {
                Action::Wpi { args, checks, .. } if args[0] == command => Some(checks),
                _ => None,
            });
            checks
                .unwrap()
                .iter()
                .all(|check| check.holds(output).is_ok())
        };
        let relocked = "Command: Relock phone\nEdit BCD\nPhone is relocked";
        assert!(holds(RELOCK, "relock-phone", relocked));
        let skipped = format!("Skipping Mass Storage mode\n{relocked}");
        assert!(!holds(RELOCK, "relock-phone", &skipped));

        let on = "RootAccess-MainOS: was already patched (version 10.0.10586.318)";
        let off = "RootAccess-MainOS: patched (version 10.0.10586.318)";
        let command = "enable-root-access-on-image";
        assert!(holds(ROOT_ON, command, on) && !holds(ROOT_ON, command, off));
        assert!(holds(ROOT_OFF, command, off) && !holds(ROOT_OFF, command, on));
    }

    #[test]
    fn files_are_looked_into() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name).display().to_string();
        let mut zip = zip::ZipWriter::new(File::create(path("a.zip")).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("Partitions.xml", options).unwrap();
        zip.write_all(b"<Partitions/>").unwrap();
        zip.start_file("DPP.bin", options).unwrap();
        zip.finish().unwrap();
        fs::write(path("empty.img"), "").unwrap();

        let has = |file: &str, entry| Check::ZipHas(path(file), entry).holds("").is_ok();
        assert!(has("a.zip", "Partitions.xml"));
        // An empty entry, no entry, no archive, no file.
        assert!(!has("a.zip", "DPP.bin") && !has("a.zip", "x"));
        assert!(!has("empty.img", "DPP.bin") && !has("missing.zip", "DPP.bin"));
        assert!(Check::NotEmpty(path("a.zip")).holds("").is_ok());
        assert!(Check::NotEmpty(path("empty.img")).holds("").is_err());

        // Images below the folder count, those next to the backups do not.
        for file in ["b.FFU", "RM-1085/a.ffupart", "backups/1/c.ffu", "d.xml"] {
            let file = folder.path().join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }
        let images = find_images(folder.path()).unwrap();
        assert_eq!(images.len(), 2, "{images:?}");
    }

    /// The checks look for texts of the tool. When one is changed there, a
    /// real run would take a success for a failure.
    #[test]
    fn the_texts_are_those_of_the_tool() {
        let relock = include_str!("../../../wpi-unlock/src/flow/relock.rs");
        let unlock = include_str!("../../../wpi-unlock/src/flow/unlock.rs");
        let mass = include_str!("../../../wpi-unlock/src/flow/mass.rs");
        let flow = include_str!("../../../wpi-unlock/src/flow/mod.rs");
        let switch = include_str!("../../../wpi-core/src/switch.rs");
        let phone = include_str!("../../src/phone.rs");
        let printer = include_str!("../../src/flashparts.rs");
        let on_image = include_str!("../../src/imagepatch.rs");
        let efiesp = include_str!("../../../wpi-imagepatch/src/efiesp.rs");
        let error = include_str!("../../../wpi-core/src/error.rs");
        let info = include_str!("../../../lumia-flashapp/src/flash/types.rs");
        for (text, source) in [
            ("Bootloader unlocked!", unlock),
            ("Phone is relocked", relock),
            ("Skipping Mass Storage mode", relock),
            ("The storage of the phone is encrypted", relock),
            ("Root Access successfully enabled!", mass),
            ("Root Access successfully disabled!", mass),
            ("You need to manually reset your phone now!", flow),
            ("You need to restart the phone by hand now!", printer),
            ("Windows on the phone may not be ready", switch),
            ("Phone is in {target} mode", phone),
            ("FFU flashed successfully", phone),
            ("{definition}: {state} (version", on_image),
            ("patched\"", on_image),
            ("was already patched\"", on_image),
            ("Failed to patch MainOS\"", efiesp),
            ("the phone is in {found} mode, not in {wanted} mode", error),
            (
                "SecureBoot: {} (Platform Secure Boot: {}, UEFI Secure Boot: {})",
                info,
            ),
        ] {
            assert!(
                source.contains(&format!("\"{text}"))
                    || source.contains(&format!("WARNING: {text}")),
                "{text}"
            );
        }
        for (mode, name) in [
            (wpi_usb::PhoneMode::Normal, NORMAL),
            (wpi_usb::PhoneMode::Uefi, BOOT_LOADER),
            (wpi_usb::PhoneMode::MassStorage, MASS_STORAGE),
            (wpi_usb::PhoneMode::QualcommEmergency, EMERGENCY),
        ] {
            assert_eq!(mode.name(), name);
        }
    }

    #[test]
    fn the_plan_can_be_read_beforehand() {
        let text = describe(
            &plan(Lock::Locked, Some("/fw/RM-1077/my donor.ffupart")),
            None,
            true,
        );
        for part in [
            "Step 1: flash the stock image\n  wpi flash-ffu /fw/RM-1077/stock.ffu --socket 02:1",
            "  sudo wpi unlock-bootloader /fw/RM-1077/stock.ffu \"/fw/RM-1077/my donor.ffupart\" --yes",
            "      passed when it does not say \"Skipping Mass Storage mode\"\n",
            "      an unlocked phone may need the image twice",
            "  if it fails: go to \"flash the stock image after a failure\"\n",
        ] {
            assert!(text.contains(part), "no {part}\n{text}");
        }
        println!("{text}");
    }

    #[test]
    fn an_app_does_its_part_of_the_plan() {
        let does =
            |args: &[String]| (args[0] == "flash-ffu").then(|| "Flash in the app".to_owned());
        let tool = Tool {
            name: "app",
            wpi: "/built/wpi".into(),
            app: Some(App {
                program: "/built/my app".into(),
                does,
                run: |_, _, _| Err("not here".to_owned()),
                says: &[("FFU flashed successfully", "Flash successful!")],
            }),
        };
        let app = tool.app.as_ref().unwrap();
        let steps = life_cycle(&Target {
            says: app.says,
            ..target(Lock::Locked, None)
        });
        let text = describe(&steps, Some(app), false);
        assert!(
            text.contains("  Flash in the app\n      passed when it says \"Flash successful!\"\n")
        );
        assert!(text.contains("  wpi read-gpt --socket 02:1") && !text.contains("wpi flash-ffu"));
        assert!(sudo_rule("me", &tool).contains("SETENV: /built/wpi, /built/my\\ app, /bin/dd"));
    }

    /// Root makes the backups on macOS, readable for root alone.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_backup_made_by_root_can_be_read() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        for (sudo, number) in [(true, "1"), (false, "2")] {
            let backups = new_backups_folder(folder.path(), sudo).unwrap();
            assert!(backups.ends_with(number));
            let file = backups.join("a.zip");
            fs::write(&file, "x").unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
            assert_eq!(fs::read(&file).is_ok(), sudo);
        }
    }

    #[test]
    fn output_is_shown_line_by_line() {
        let mut pending = b"Flashing\n\r  1%\r  2".to_vec();
        assert_eq!(take_lines(&mut pending), ["Flashing", "  1%"]);
        assert_eq!(pending, b"  2");
        assert!(take_lines(&mut pending).is_empty());
        pending.extend(b"%\r\nDone\n");
        assert_eq!(take_lines(&mut pending), ["  2%", "Done"]);

        assert!(asks_for_a_person(
            "You need to manually reset your phone now!"
        ));
        assert!(asks_for_a_person(
            "You need to restart the phone by hand now!"
        ));
        assert!(!asks_for_a_person(
            "Waiting for manual reset of the phone..."
        ));
        assert!(table(&[]).lines().skip(1).all(is_private));
        for line in ["Bluetooth MAC: A8 A1", "WLAN MAC 1: A8", "Public ID: 3A 91"] {
            assert!(is_private(line), "{line}");
        }
        assert!(!is_private("Flash protocol: 2.34"));
    }
}
