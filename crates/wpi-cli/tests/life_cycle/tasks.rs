//! The life cycle in an app: what a person does there for each command, and what
//! the test tells about it. The apps show the same pages with the same texts.
//!
//! The tests of `wpi-tui` and `wpi-win32` have this as a module next to
//! [`life_cycle`](crate::life_cycle). Each has a `tool` and a `drive` of its own,
//! which starts the app, does [`Task`]s in it and ends it.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::life_cycle::{App, Runner, Tool, is_private, run_all};

pub const NORMAL: &str = "The phone is in Normal (Windows Phone OS) mode.";
pub const FLASH: &str = "The phone is in Flash mode.";
pub const MASS_STORAGE: &str = "The phone is in Mass Storage mode.";
/// The buttons and boxes are written as the terminal draws them.
pub const TO_NORMAL: &str = "[ Switch to Normal-mode ]";
pub const TO_FLASH: &str = "[ Switch to Flash-mode ]";
pub const TO_MASS_STORAGE: &str = "[ Switch to Mass-Storage-mode ]";

pub const MANUAL_MODE: &str = "Manual mode";
pub const FLASH_PAGE: &str = "Flash";
pub const UNLOCK_PAGE: &str = "Unlock bootloader";
pub const RESTORE_PAGE: &str = "Restore bootloader";

/// Reads what the pages about the boot loader need, in Flash mode.
pub const READ_THE_PHONE: &str = "[ Read the phone ]";
pub const HAS_READ: &str = "[ Read again ]";
/// Said once the image and the phone are both known, and with them whether
/// the phone looks unlocked.
pub const FITS: &str = "The image is made for the platform of this phone.";
pub const ANYWAY: &str = "[ ] Flash anyway";

pub const RESTART_NOW: &str = "Restart the phone now.";

/// What `wpi` says at the end of a command, and the app at the end of the same.
pub const SAYS: &[(&str, &str)] = &[
    ("Phone is in normal mode", NORMAL),
    ("Phone is in flash mode", FLASH),
    ("Phone is in mass storage mode", MASS_STORAGE),
    ("FFU flashed successfully", "Flash successful!"),
    ("Bootloader unlocked!", "Bootloader unlocked successfully!"),
    ("Phone is relocked", "Bootloader restored successfully!"),
];

/// What a person does in the app for one command.
pub struct Task<'a> {
    pub page: &'static str,
    pub card: &'static str,
    /// The buttons that ask for a file, with the file.
    pub files: Vec<(&'static str, &'a str)>,
    /// The button that starts it, and that answers the question after it.
    pub start: &'static str,
    /// The title of the result. On the page Manual mode, which has none, what
    /// the page says then.
    pub done: &'static str,
}

pub fn task(args: &[String]) -> Option<Task<'_>> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let options = |arg: &&str| ["--yes", "--socket"].contains(arg);
    let end = args.iter().position(options).unwrap_or(args.len());
    let switch = |start, done| Task {
        page: MANUAL_MODE,
        card: MANUAL_MODE,
        files: Vec::new(),
        start,
        done,
    };
    let backup = |card, files| Task {
        page: "Backup",
        card,
        files,
        start: "[ Backup phone ]",
        done: wpi_backup::SUCCESS_MESSAGE,
    };
    let root_access = |page, card, start, done| Task {
        page,
        card,
        files: Vec::new(),
        start,
        done,
    };
    const PROFILE: &str = "[ Select your FFU-image... ]";
    const DONOR: &str = "[ Select an FFU-image with supported OS-version... ]";
    const ARCHIVE: &str = "[ Select the target-file for backup... ]";
    Some(match args[..end] {
        ["switch-mode", "normal"] => switch(TO_NORMAL, NORMAL),
        ["switch-mode", "flash"] => switch(TO_FLASH, FLASH),
        ["switch-mode", "mass-storage"] => switch(TO_MASS_STORAGE, MASS_STORAGE),
        ["flash-ffu", image] => Task {
            page: FLASH_PAGE,
            card: "Flash original FFU",
            files: vec![("[ Select the FFU-file to flash to the phone... ]", image)],
            start: "[ Flash FFU image ]",
            done: "Flash successful!",
        },
        ["unlock-bootloader", stock, ref donor @ ..] => Task {
            page: UNLOCK_PAGE,
            card: "SecureBoot Unlock V2",
            files: std::iter::once((PROFILE, stock))
                .chain(donor.iter().map(|donor| (DONOR, *donor)))
                .collect(),
            start: "[ Unlock ]",
            done: "Bootloader unlocked successfully!",
        },
        ["relock-phone", stock] => Task {
            page: RESTORE_PAGE,
            card: "Resources for boot restore",
            files: vec![(PROFILE, stock)],
            start: "[ Continue ]",
            done: "Bootloader restored successfully!",
        },
        ["backup-archive", file] => backup("Backup to archive", vec![(ARCHIVE, file)]),
        ["backup-archive-provisioning", file] => {
            backup("Backup provisioned partitions", vec![(ARCHIVE, file)])
        }
        ["backup", "--efiesp", efiesp, "--main-os", main_os] => backup(
            "Backup separate partitions",
            vec![
                (
                    "[ Select the target-file for backup of the EFIESP partition... ]",
                    efiesp,
                ),
                (
                    "[ Select the target-file for backup of the MainOS partition... ]",
                    main_os,
                ),
            ],
        ),
        ["enable-root-access-on-phone"] => root_access(
            "Enable root access",
            "Enable Root Access directly on phone",
            "[ Unlock phone ]",
            "Root Access successfully enabled!",
        ),
        ["disable-root-access-on-phone"] => root_access(
            "Disable root access",
            "Disable Root Access directly on phone",
            "[ Disable Root Access ]",
            "Root Access successfully disabled!",
        ),
        _ => return None,
    })
}

impl fmt::Display for Task<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "page \"{}\"", self.page)?;
        if self.page == MANUAL_MODE {
            return write!(f, ": {}, unless the phone is there", self.start);
        }
        if [UNLOCK_PAGE, RESTORE_PAGE].contains(&self.page) {
            write!(f, ": {READ_THE_PHONE}")?;
        }
        write!(f, ", \"{}\": ", self.card)?;
        for (button, file) in &self.files {
            write!(f, "{button} {file}, ")?;
        }
        if self.page == FLASH_PAGE {
            write!(
                f,
                "from Flash mode, with \"Flash anyway\" if it is offered, "
            )?;
        }
        write!(f, "{} and once more in the question", self.start)
    }
}

/// The lines that came to the end of a log since it showed `before`. The start
/// of what it shows moves out of view.
fn added<'a>(before: &[String], now: &'a [String]) -> &'a [String] {
    let kept = (0..=before.len())
        .map(|from| before.len() - from)
        .find(|kept| now.starts_with(&before[before.len() - kept..]));
    &now[kept.unwrap_or(0)..]
}

/// Why an operation failed, from the title and the text of its result.
pub fn failed(title: &str, detail: Option<&str>) -> String {
    match detail.filter(|detail| !is_private(detail)) {
        // The end is what a second flash of the stock image depends on.
        Some(detail) => format!("the app says \"{title}\": Error: {detail}"),
        None => format!("the app says \"{title}\""),
    }
}

/// Tells what the app shows while it works.
pub struct Listener<'a> {
    runner: &'a Runner<'a>,
    /// The log when it was last looked at.
    log: RefCell<Vec<String>>,
    percent: Cell<u8>,
    start: Instant,
    remind_at: Cell<Duration>,
}

const LONG: Duration = Duration::from_secs(15 * 60);

impl<'a> Listener<'a> {
    pub fn new(runner: &'a Runner<'a>) -> Self {
        Listener {
            runner,
            log: RefCell::default(),
            percent: Cell::new(0),
            start: Instant::now(),
            remind_at: Cell::new(LONG),
        }
    }

    /// Says now and then that nothing is wrong, for the waits without a limit.
    pub fn remind(&self) {
        let at = self.remind_at.get();
        if self.start.elapsed() >= at {
            self.runner.say(&format!(
                "  (The app has run for {} minutes. That can be right. Leave the cable in, and \
                 do not stop anything.)",
                at.as_secs() / 60
            ));
            self.remind_at.set(at + LONG);
        }
    }

    /// Shows what is new in the log and how far the operation is, and calls the
    /// person when the app does.
    pub fn listen(&self, now: Vec<String>, percent: u8) {
        for line in added(&self.log.borrow(), &now) {
            if is_private(line) {
                self.runner.keep(line);
            } else {
                self.runner.say(&format!("  {line}"));
            }
            if line.contains(RESTART_NOW) {
                self.runner.person_acts();
            }
        }
        *self.log.borrow_mut() = now;
        let percent = percent / 10 * 10;
        if self.percent.replace(percent) < percent {
            self.runner.say(&format!("  {percent}%"));
        }
    }
}

/// The app for the plan: one command, on the phone that it is for.
fn run(runner: &Runner<'_>, args: &[String], disk: bool) -> Result<String, String> {
    let task = task(args).ok_or("the app does not do this")?;
    let socket = args.iter().position(|arg| arg == "--socket");
    let socket = socket.and_then(|at| args.get(at + 1)).ok_or("no socket")?;
    crate::drive(runner, &["--socket", socket], &[task], disk)
}

/// The app `program`, which is built next to `wpi`.
pub fn tool(name: &'static str, program: &str, does: fn(&[String]) -> Option<String>) -> Tool {
    Tool {
        name,
        wpi: Path::new(program).with_file_name(format!("wpi{}", std::env::consts::EXE_SUFFIX)),
        app: Some(App {
            program: program.into(),
            does,
            run,
            says: SAYS,
        }),
    }
}

/// Takes the listed phones through their life cycle. IT ERASES THEM.
pub fn take_the_phones(tool: &Tool) {
    assert!(
        tool.wpi.exists(),
        "There is no {}. Run this as `cargo phone-write-tests`, which builds it too.",
        tool.wpi.display()
    );
    if let Err(why) = run_all(tool) {
        panic!("\n\n{why}\n");
    }
}

pub mod tests {
    use wpi_app::demo::firmware::{FfuSpec, ffu_image};
    use wpi_phone_report::PluggedIn;

    use super::*;
    use crate::life_cycle::tests::every_command;
    use crate::{drive, tool};

    #[test]
    fn the_app_does_all_that_changes_the_phone() {
        const WPI_READS: [&str; 3] = ["phone-info", "read-gpt", "enable-root-access-on-image"];
        for args in every_command() {
            let Some(task) = task(&args) else {
                assert!(WPI_READS.contains(&args[0].as_str()), "{args:?} is new");
                continue;
            };
            // Every file is asked for, and nothing else.
            let files: Vec<&str> = task.files.iter().map(|(_, file)| *file).collect();
            let given = args.iter().filter(|arg| arg.starts_with("/fw/"));
            assert_eq!(files, given.collect::<Vec<_>>(), "{args:?}");
        }
    }

    /// The simulated phone does not get as far as these.
    #[test]
    fn the_texts_are_those_of_the_app() {
        let unlock = include_str!("../../../wpi-unlock/src/flow/unlock.rs");
        let relock = include_str!("../../../wpi-unlock/src/flow/relock.rs");
        let mass = include_str!("../../../wpi-unlock/src/flow/mass.rs");
        let restart = include_str!("../../../wpi-app/src/model/env.rs");
        for (text, source) in [
            ("Bootloader unlocked successfully!", unlock),
            ("Bootloader restored successfully!", relock),
            ("Root Access successfully enabled!", mass),
            ("Root Access successfully disabled!", mass),
            (RESTART_NOW, restart),
        ] {
            assert!(source.contains(text), "{text}");
        }
    }

    #[test]
    fn only_new_lines_of_the_log_are_told() {
        let lines = |text: &str| -> Vec<String> { text.split(' ').map(str::to_owned).collect() };
        for (before, now, new) in [
            ("a b", "a b c", "c"),
            // The first lines moved out of view.
            ("a b c", "b c d e", "d e"),
            ("a b", "c d", "c d"),
            // The same text again.
            ("a b b", "b b b", "b"),
        ] {
            assert_eq!(
                added(&lines(before), &lines(now)),
                lines(new),
                "{before} | {now}"
            );
        }
        assert!(added(&lines("a b"), &lines("a b")).is_empty());
        assert_eq!(added(&[], &lines("a b")), lines("a b"));
    }

    fn on_the_demo(folder: &Path, demo: &str, tasks: &[Task<'_>]) -> Result<String, String> {
        told_on_the_demo(folder, demo, tasks, |text| println!("{text}"))
    }

    /// Does the tasks in one run of the app on the simulated phone, and gives
    /// what the last one said.
    pub fn told_on_the_demo(
        folder: &Path,
        demo: &str,
        tasks: &[Task<'_>],
        print: fn(&str),
    ) -> Result<String, String> {
        let tool = tool();
        let log = folder.join("log");
        std::fs::write(&log, "").unwrap();
        let phone = &PluggedIn::all(vec![("demo".to_owned(), Some("RM-976".to_owned()))])[0];
        let runner = Runner {
            tool: &tool,
            home: folder,
            log: &log,
            sudo: false,
            phone,
            all: &[],
            report: None,
            print,
        };
        drive(&runner, &[demo], tasks, false)
    }

    fn args(command: &[&str]) -> Vec<String> {
        command.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn the_app_switches_the_demo_phone() {
        let folder = tempfile::tempdir().unwrap();
        let [normal, flash, disk] =
            ["normal", "flash", "mass-storage"].map(|to| args(&["switch-mode", to]));
        // Where `wpi read-gpt` leaves a phone.
        let boot_manager = Task {
            start: "[ Switch to Boot-Manager-mode ]",
            done: "The phone is in Bootloader mode.",
            ..task(&flash).unwrap()
        };
        let to = |args| task(args).unwrap();
        let tasks = [
            to(&normal),
            to(&flash),
            boot_manager,
            to(&flash),
            to(&normal),
            to(&disk),
        ];
        let said = on_the_demo(folder.path(), "--demo-unlocked", &tasks).unwrap();
        assert!(said.ends_with(MASS_STORAGE), "{said}");
        // The log is the whole one, and every line was told once.
        let told = std::fs::read_to_string(folder.path().join("log")).unwrap();
        for text in [
            "Switching to Flash mode...\n",
            "Switching to Boot Manager mode...\n",
        ] {
            assert_eq!(said.matches(text).count(), 1, "{text}\n{said}");
            assert_eq!(told.matches(text).count(), 1, "{text}\n{told}");
        }
    }

    /// A Windows that the unlock does not know, so that it needs a donor image.
    const OLD: [u16; 4] = [8, 10, 14234, 375];

    /// An image for the simulated phone.
    fn image(folder: &Path, name: &str, os_version: [u16; 4]) -> String {
        let path = folder.join(name);
        let spec = FfuSpec {
            platform_id: "Nokia.MSM8226.P6036",
            firmware: "3058.50000.1425.0005",
            os_version,
            seed: 1,
        };
        std::fs::write(&path, ffu_image(&spec)).unwrap();
        path.to_str().unwrap().to_owned()
    }

    #[test]
    fn the_app_flashes_the_demo_phone() {
        let folder = tempfile::tempdir().unwrap();
        let image = image(folder.path(), "stock image.ffu", OLD);
        let flash = args(&["flash-ffu", &image]);
        for (demo, secure_boot) in [("--demo", "Enabled"), ("--demo-unlocked", "Disabled")] {
            let said = on_the_demo(folder.path(), demo, &[task(&flash).unwrap()]).unwrap();
            assert!(said.contains("Flash successful!"), "{said}");
            // What a second flash depends on.
            let line = format!("UEFI Secure Boot: {secure_boot}");
            assert!(said.contains(&line), "{said}");
        }
    }

    #[test]
    fn the_app_backs_up_the_demo_phone() {
        let folder = tempfile::tempdir().unwrap();
        let file = |name: &str| folder.path().join(name).to_str().unwrap().to_owned();
        let (efiesp, main_os, zip) = (file("efiesp.img"), file("main-os.img"), file("system.zip"));
        let provisioning = file("provisioning.zip");
        let some = args(&["backup-archive-provisioning", &provisioning, "--yes"]);
        let parts = args(&["backup", "--efiesp", &efiesp, "--main-os", &main_os]);
        let all = args(&["backup-archive", &zip, "--yes"]);
        // The plan makes the files of the partitions twice.
        let tasks = [&some, &parts, &parts, &all].map(|args| task(args).unwrap());
        let said = on_the_demo(folder.path(), "--demo-unlocked", &tasks).unwrap();
        assert_eq!(
            said.matches(wpi_backup::SUCCESS_MESSAGE).count(),
            4,
            "{said}"
        );
        for file in [efiesp, main_os, provisioning, zip] {
            assert!(std::fs::metadata(&file).unwrap().len() > 0, "{file}");
        }
    }

    /// The simulated phone has no files to patch, so these fail in the end: the
    /// app is there with all that was chosen, and the reason comes out.
    #[test]
    fn what_fails_in_the_app_is_told() {
        let folder = tempfile::tempdir().unwrap();
        let stock = image(folder.path(), "stock image.ffu", OLD);
        let donor = image(folder.path(), "donor.ffu", [10, 0, 10586, 318]);
        let commands: [&[&str]; 4] = [
            &["unlock-bootloader", &stock, &donor, "--yes"],
            &["relock-phone", &stock, "--yes"],
            &["enable-root-access-on-phone", "--yes"],
            &["disable-root-access-on-phone", "--yes"],
        ];
        for command in commands {
            let command = args(command);
            let why = on_the_demo(folder.path(), "--demo-unlocked", &[task(&command).unwrap()]);
            let why = why.unwrap_err();
            assert!(
                why.starts_with("the app says \"Failed to "),
                "{command:?}: {why}"
            );
        }
    }
}
