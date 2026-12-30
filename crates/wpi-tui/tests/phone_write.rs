//! The life cycle of a phone (see [`life_cycle`]) with the terminal program:
//! what changes the phone or its mode is done in the built `wpi-tui`, which
//! gets its keys in a terminal, the way a person would do it. `wpi` reads the
//! phone in between. IT ERASES THE PHONE.
//!
//! `cargo phone-write-tests` runs it after the one of the command line. The
//! driving is also tried on the simulated phone:
//! `cargo test -p wpi-tui --test phone_write`.
//!
//! The program does one [`Task`] and is ended then. It is never ended while it
//! works on the phone: [`Driver::quit`] waits for it.

mod app;
#[path = "../../wpi-cli/tests/life_cycle/mod.rs"]
mod life_cycle;

use std::cell::{Cell, RefCell};
use std::fmt;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use app::{App, BOOT, FLASH, NORMAL, READ, Screen, TO_FLASH, TO_NORMAL, settle};
use life_cycle::{Runner, Tool, is_private, run_all, variables};
use tui_test::{Operation, OperationResult};
use wpi_app::demo::firmware::{FfuSpec, ffu_image};
use wpi_phone_report::PluggedIn;
use wpi_repo::settings::{FileSettings, SettingsStore};

const TUI: &str = env!("CARGO_BIN_EXE_wpi-tui");

const MASS_STORAGE: &str = "The phone is in Mass Storage mode.";
const TO_MASS_STORAGE: &str = "[ Switch to Mass-Storage-mode ]";

const MANUAL_MODE: &str = "Manual mode";
const FLASH_PAGE: &str = "Flash";
const UNLOCK_PAGE: &str = "Unlock bootloader";
const RESTORE_PAGE: &str = "Restore bootloader";

/// Reads what the pages about the boot loader need, in Flash mode.
const READ_THE_PHONE: &str = "[ Read the phone ]";
const HAS_READ: &str = "[ Read again ]";
/// Said once the image and the phone are both known, and with them whether
/// the phone looks unlocked.
const FITS: &str = "The image is made for the platform of this phone.";
const ANYWAY: &str = "[ ] Flash anyway";

/// What the app shows while an operation runs, whatever it is.
const RUNS: &str = "Do not unplug the phone while";
/// And after `q` meanwhile.
const CLOSES: &str = "The program closes when the operation has ended.";
const RESTART_NOW: &str = "Restart the phone now.";

/// High enough that every page and the log of an operation have room.
const ROWS: u16 = 120;

/// What `wpi` says at the end of a command, and the app at the end of the same.
const SAYS: &[(&str, &str)] = &[
    ("Phone is in normal mode", NORMAL),
    ("Phone is in flash mode", FLASH),
    ("Phone is in mass storage mode", MASS_STORAGE),
    ("FFU flashed successfully", "Flash successful!"),
    ("Bootloader unlocked!", "Bootloader unlocked successfully!"),
    ("Phone is relocked", "Bootloader restored successfully!"),
];

/// What a person does in the app for one command.
struct Task<'a> {
    page: &'static str,
    card: &'static str,
    /// The buttons that ask for a file, with the file.
    files: Vec<(&'static str, &'a str)>,
    /// The button that starts it, and that answers the question after it.
    start: &'static str,
    /// The title of the result. On the page Manual mode, which has none, what
    /// the page says then.
    done: &'static str,
}

fn task(args: &[String]) -> Option<Task<'_>> {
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
        write!(f, "wpi-tui, page \"{}\"", self.page)?;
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

/// How far the operation is that runs, from the bar in its page.
fn percent(page: &str) -> Option<u8> {
    let row = page.lines().find(|row| row.contains(['█', '░']))?;
    let row = row.trim_end_matches([' ', '│']).strip_suffix('%')?;
    row.rsplit(' ').next()?.parse().ok()
}

/// Why an operation failed, from its result and the whole log. The text of the
/// result is broken into lines, the one in the log is not.
fn failure(result: &str, log: &str) -> String {
    let mut rows = result
        .lines()
        .map(str::trim)
        .filter(|row| !row.is_empty() && *row != "[ OK ]");
    let title = rows.next().unwrap_or_default();
    let Some(detail) = rows.next().filter(|row| !is_private(row)) else {
        return format!("the app says \"{title}\"");
    };
    // The time is before the text.
    let mut texts = log
        .lines()
        .filter_map(|line| line.split_once("  "))
        .map(|(_, text)| text);
    let detail = texts
        .rfind(|text| text.starts_with(detail) && !is_private(text))
        .unwrap_or(detail);
    format!("the app says \"{title}\": Error: {detail}")
}

struct Driver<'a> {
    app: App,
    runner: &'a Runner<'a>,
    /// The log on the screen when it was last looked at.
    log: RefCell<Vec<String>>,
    percent: Cell<u8>,
    start: Instant,
    remind_at: Cell<Duration>,
}

const LONG: Duration = Duration::from_secs(15 * 60);

impl<'a> Driver<'a> {
    fn start(runner: &'a Runner<'a>, options: &[&str], disk: bool) -> Result<Self, String> {
        let mut env: Vec<(String, String)> = variables(runner.home)
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value.to_string_lossy().into_owned()))
            .collect();
        // Nothing of a test goes to the service for flashing profiles: the
        // app tells nothing, and what it asks for ends at a closed port.
        env.push(("ALL_PROXY".to_owned(), "http://127.0.0.1:9".to_owned()));
        settle(&env)
            .map_err(|error| error.to_string())
            .and_then(|settings| {
                let mut settings = FileSettings::new(settings);
                match settings.share_flash_results() {
                    Ok(Some(false)) => Ok(()),
                    _ => settings.set_share_flash_results(Some(false)),
                }
                .map_err(|error| error.to_string())
            })
            .map_err(|error| format!("the settings of the app cannot be written: {error}"))?;

        let mut command: Vec<String> = Vec::new();
        if cfg!(unix) {
            // The terminal is gone when this test is stopped. The app has to
            // go on then: it waits for the operation before it ends.
            let shield = r#"trap "" HUP; log=$1; shift; exec "$@" 2>>"$log""#;
            command.extend(["sh", "-c", shield, "sh"].map(str::to_owned));
            command.push(runner.log.to_string_lossy().into_owned());
        }
        if disk && runner.sudo {
            command.extend(["sudo", "-n"].map(str::to_owned));
            let kept = ["HOME", "ALL_PROXY"];
            let kept = env.iter().filter(|(name, _)| kept.contains(&name.as_str()));
            command.extend(kept.map(|(name, value)| format!("{name}={value}")));
        }
        command.push(TUI.to_owned());
        command.extend(options.iter().map(|option| (*option).to_owned()));
        let program = command.remove(0);
        let demo = options[0].starts_with("--demo");
        Ok(Driver {
            app: App::start(&program, command, env, ROWS, demo, None)?,
            runner,
            log: RefCell::default(),
            percent: Cell::new(0),
            start: Instant::now(),
            remind_at: Cell::new(LONG),
        })
    }

    /// Says now and then that nothing is wrong, for the waits without a limit.
    fn remind(&self) {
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
    fn listen(&self, screen: &Screen) {
        let now = screen.log().into_iter().skip(1);
        let now: Vec<String> = now
            .take_while(|line| !line.is_empty() && !line.starts_with('└'))
            .collect();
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
        let percent = percent(&screen.page()).unwrap_or(0) / 10 * 10;
        if self.percent.replace(percent) < percent {
            self.runner.say(&format!("  {percent}%"));
        }
    }

    /// Waits until the operation that was started has ended, however long it
    /// takes. The end is a result with the title `done`, or what `seen` looks
    /// for when there is none.
    fn ends(&self, done: &str, seen: impl Fn(&Screen) -> bool) -> Result<(), String> {
        let mut ran = Instant::now();
        // The question can still be there for a moment.
        let result = |text: &String| text.contains("[ OK ]");
        loop {
            let screen = self.app.still()?;
            self.listen(&screen);
            if screen.page().contains(RUNS) {
                ran = Instant::now();
            } else if let Some(result) = screen.dialog().filter(result) {
                // Not the bell of this operation again.
                self.app.bells.set(self.app.state()?.1);
                self.app.key("escape")?;
                // The result can still be there for a moment. `App::wait`
                // would take it for one that came up by itself.
                let start = Instant::now();
                while self.app.still()?.dialog().as_ref() == Some(&result) {
                    if start.elapsed() > self.app.limit(READ) {
                        return Err(format!("the app does not close its result:\n{result}"));
                    }
                }
                if result.lines().any(|row| row.trim() == done) {
                    return Ok(());
                }
                return Err(failure(&result, &self.whole_log()?));
            } else if seen(&screen) {
                self.app.bells.set(self.app.state()?.1);
                return Ok(());
            } else if ran.elapsed() > self.app.limit(READ) {
                return Err(format!(
                    "nothing runs in the app, and it does not say {done:?}"
                ));
            }
            self.remind();
            sleep(Duration::from_millis(200));
        }
    }

    /// The complete log, which the app gives to the clipboard.
    fn whole_log(&self) -> Result<String, String> {
        self.app.press("[ Copy ]", None)?;
        let timeout_ms = Some(READ.as_millis() as u64);
        self.app.ask(Operation::WaitClipboard { timeout_ms })?;
        match self.app.ask(Operation::GetClipboard)? {
            OperationResult::Clipboard(log) => Ok(log),
            other => Err(format!("no clipboard: {other:?}")),
        }
    }

    /// Presses `button` in the question that comes up. The focus starts on the
    /// answer that changes nothing.
    fn answer(&self, button: &str) -> Result<(), String> {
        let on = |screen: &Screen| {
            let focus = screen.focus.as_ref().map(|(_, _, text)| text.as_str());
            screen.dialog().is_some() && focus == Some(button)
        };
        let start = Instant::now();
        while start.elapsed() < self.app.limit(READ) {
            let screen = self.app.still()?;
            if on(&screen) {
                // As in `App::enter`: the focus has to stay there.
                sleep(Duration::from_millis(300));
                if on(&self.app.still()?) {
                    return self.app.key("enter");
                }
            } else if screen.dialog().is_some() {
                self.app.key("down")?;
                sleep(Duration::from_millis(300));
            }
        }
        Err(format!("no question has the answer {button}"))
    }

    fn read_the_phone(&self) -> Result<(), String> {
        self.app.press(READ_THE_PHONE, Some("General info"))?;
        self.ends(HAS_READ, |screen| screen.page().contains(HAS_READ))
    }

    /// Brings the phone to the mode in which the page Manual mode says `done`.
    fn switch(&self, button: &str, done: &str) -> Result<(), String> {
        let there = |screen: &Screen| screen.is_in(done, "[ Switch to ");
        self.app.open_page(MANUAL_MODE)?;
        let screen = self
            .app
            .wait("a phone and the modes to switch it to", BOOT, |screen| {
                screen.page().contains("[ Switch to ")
            })?;
        if screen.page().contains(done) {
            return Ok(());
        }
        if button == TO_FLASH && !screen.page().contains(button) {
            // The boot manager has no such button. Reading the phone for an
            // unlock goes to Flash mode too, and changes nothing.
            self.app.open_page(UNLOCK_PAGE)?;
            self.read_the_phone()?;
            self.app.open_page(MANUAL_MODE)?;
        } else if let Err(error) = self.app.press(button, Some(MANUAL_MODE)) {
            // A phone that was just flashed starts Windows by itself, and the
            // button can be gone before it is pressed.
            return self
                .app
                .wait(done, BOOT, there)
                .map(drop)
                .map_err(|_| error);
        }
        self.ends(done, there)
    }

    /// Does the task, and gives the log and what the page said at the end.
    fn work(&self, task: &Task<'_>) -> Result<String, String> {
        let card = Some(task.card);
        if task.page == MANUAL_MODE {
            self.switch(task.start, task.done)?;
            return Ok(format!("{}{}", self.whole_log()?, task.done));
        }
        if task.page == FLASH_PAGE {
            // Only there the phone tells whether it is unlocked.
            self.switch(TO_FLASH, FLASH)?;
        }
        self.app.open_page(task.page)?;
        if [UNLOCK_PAGE, RESTORE_PAGE].contains(&task.page) {
            self.read_the_phone()?;
        }
        for (button, file) in &task.files {
            self.app.choose(button, card, file)?;
        }
        if task.page == FLASH_PAGE {
            let screen = self.app.wait("that the image fits", READ, |screen| {
                screen.page().contains(FITS)
            })?;
            if screen.page().contains(ANYWAY) {
                self.app.press(ANYWAY, card)?;
            }
        }
        self.app.press(task.start, card)?;
        self.answer(task.start)?;
        self.ends(task.done, |_| false)?;
        self.whole_log()
    }

    /// Ends the app. It first waits for what it still does on the phone, and so
    /// does this, however long that takes: the end of its terminal would end
    /// the app at once.
    fn quit(&self) -> Result<(), String> {
        loop {
            match self.app.state() {
                Ok((Some(0), _)) => return Ok(()),
                Ok((Some(code), _)) => return Err(format!("the app ended with {code}")),
                _ => {}
            }
            if let Ok(screen) = self.app.still() {
                self.listen(&screen);
                if !screen.text().contains(CLOSES) {
                    // A line that is being typed would take the q. The pause
                    // keeps both keys from being taken for one.
                    let _ = self.app.key("escape");
                    sleep(Duration::from_millis(300));
                    let _ = self.app.key("q");
                }
            }
            self.remind();
            sleep(Duration::from_secs(1));
        }
    }
}

/// Starts the app, does the tasks in it and ends it. Gives what the last one
/// said.
fn drive(
    runner: &Runner<'_>,
    options: &[&str],
    tasks: &[Task<'_>],
    disk: bool,
) -> Result<String, String> {
    let root = if disk && runner.sudo { "sudo " } else { "" };
    runner.say(&format!("\n> {root}wpi-tui {}", options.join(" ")));
    let start = Instant::now();
    let driver = Driver::start(runner, options, disk)?;
    let work = || {
        if driver.app.demo {
            driver.app.set_up_the_demo()?;
        }
        let mut said = String::new();
        for task in tasks {
            runner.say(&format!("  {task}"));
            said = driver.work(task)?;
        }
        Ok(said)
    };
    let result = work();
    if result.is_err()
        && let Ok(screen) = driver.app.screen()
    {
        runner.keep(&screen.text());
    }
    let ended = driver.quit();
    runner.say(&format!("  (ended, {:.0?})", start.elapsed()));
    result.and_then(|said| ended.map(|()| said))
}

/// The app for the plan: one command, on the phone that it is for.
fn run(runner: &Runner<'_>, args: &[String], disk: bool) -> Result<String, String> {
    let task = task(args).ok_or("the app does not do this")?;
    let socket = args.iter().position(|arg| arg == "--socket");
    let socket = socket.and_then(|at| args.get(at + 1)).ok_or("no socket")?;
    drive(runner, &["--socket", socket], &[task], disk)
}

fn tool() -> Tool {
    Tool {
        name: "tui",
        wpi: Path::new(TUI).with_file_name(format!("wpi{}", std::env::consts::EXE_SUFFIX)),
        app: Some(life_cycle::App {
            program: TUI.into(),
            does: |args| task(args).map(|task| task.to_string()),
            run,
            says: SAYS,
        }),
    }
}

#[test]
#[ignore = "ERASES the phones on USB"]
fn the_terminal_app_takes_a_phone_through_its_life_cycle() {
    let tool = tool();
    assert!(
        tool.wpi.exists(),
        "There is no {}. Run this as `cargo phone-write-tests`, which builds it too.",
        tool.wpi.display()
    );
    if let Err(why) = run_all(&tool) {
        panic!("\n\n{why}\n");
    }
}

#[test]
fn the_app_does_all_that_changes_the_phone() {
    const WPI_READS: [&str; 3] = ["phone-info", "read-gpt", "enable-root-access-on-image"];
    for args in life_cycle::tests::every_command() {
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
    let unlock = include_str!("../../wpi-unlock/src/flow/unlock.rs");
    let relock = include_str!("../../wpi-unlock/src/flow/relock.rs");
    let mass = include_str!("../../wpi-unlock/src/flow/mass.rs");
    let restart = include_str!("../../wpi-app/src/model/env.rs");
    let program = include_str!("../src/lib.rs");
    for (text, source) in [
        ("Bootloader unlocked successfully!", unlock),
        ("Bootloader restored successfully!", relock),
        ("Root Access successfully enabled!", mass),
        ("Root Access successfully disabled!", mass),
        (RESTART_NOW, restart),
        (CLOSES, program),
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

#[test]
fn the_reason_of_a_failure_is_the_whole_line() {
    let log = "00:07  Switching to Normal mode...\n\
               00:52  Failed to switch to Normal mode\n\
               00:52  the phone is in flash mode, not in normal mode\n";
    let result = "Failed to switch to Normal mode\n\n the phone is in flash mode, not\n in normal \
                  mode\n\n [ OK ]";
    // The end is what a second flash of the stock image depends on.
    assert_eq!(
        failure(result, log),
        "the app says \"Failed to switch to Normal mode\": Error: the phone is in flash mode, not \
         in normal mode"
    );
    assert_eq!(failure("Failed\n[ OK ]", log), "the app says \"Failed\"");
    let private = "Failed\nIMEI: 123\n[ OK ]";
    assert_eq!(failure(private, log), "the app says \"Failed\"");
}

#[test]
fn the_bar_tells_how_far_it_is() {
    assert_eq!(percent("Flash\n  ████░░░░  47%    │\n"), Some(47));
    assert_eq!(percent("  ████████ 100%"), Some(100));
    assert_eq!(percent("Flash\n"), None);
}

/// Does the tasks in one run of the app on the simulated phone, and gives what
/// the last one said.
fn on_the_demo(folder: &Path, demo: &str, tasks: &[Task<'_>]) -> Result<String, String> {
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
        print: |text| println!("{text}"),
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
