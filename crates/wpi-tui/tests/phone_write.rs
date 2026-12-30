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
#[path = "../../wpi-cli/tests/life_cycle/tasks.rs"]
mod tasks;

use std::thread::sleep;
use std::time::{Duration, Instant};

use app::{App, BOOT, READ, Screen, settle};
use life_cycle::{Runner, Tool, is_private, variables};
use tasks::{
    ANYWAY, FITS, FLASH, FLASH_PAGE, HAS_READ, Listener, MANUAL_MODE, READ_THE_PHONE, RESTORE_PAGE,
    TO_FLASH, Task, UNLOCK_PAGE, failed, take_the_phones, task,
};
use tui_test::{Operation, OperationResult};
use wpi_repo::settings::{FileSettings, SettingsStore};

const TUI: &str = env!("CARGO_BIN_EXE_wpi-tui");

/// What the app shows while an operation runs, whatever it is.
const RUNS: &str = "Do not unplug the phone while";
/// And after `q` meanwhile.
const CLOSES: &str = "The program closes when the operation has ended.";

/// High enough that every page and the log of an operation have room.
const ROWS: u16 = 120;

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
        return failed(title, None);
    };
    // The time is before the text.
    let mut texts = log
        .lines()
        .filter_map(|line| line.split_once("  "))
        .map(|(_, text)| text);
    let detail = texts
        .rfind(|text| text.starts_with(detail) && !is_private(text))
        .unwrap_or(detail);
    failed(title, Some(detail))
}

struct Driver<'a> {
    app: App,
    listener: Listener<'a>,
}

impl<'a> Driver<'a> {
    fn start(runner: &'a Runner<'a>, options: &[&str], disk: bool) -> Result<Self, String> {
        let mut env: Vec<(String, String)> = variables(runner.home)
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value.to_string_lossy().into_owned()))
            .collect();
        // Nothing of a test goes to the service for flashing profiles: the
        // app tells nothing, and what it asks for ends at a closed port.
        env.push(("ALL_PROXY".to_owned(), "http://127.0.0.1:9".to_owned()));
        // One of the tester would lead around that port.
        env.push(("NO_PROXY".to_owned(), String::new()));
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
            listener: Listener::new(runner),
        })
    }

    fn listen(&self, screen: &Screen) {
        let log = screen.log().into_iter().skip(1);
        let log = log.take_while(|line| !line.is_empty() && !line.starts_with('└'));
        self.listener
            .listen(log.collect(), percent(&screen.page()).unwrap_or(0));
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
            self.listener.remind();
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
            self.listener.remind();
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
            runner.say(&format!("  wpi-tui, {task}"));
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

fn tool() -> Tool {
    tasks::tool("tui", TUI, |args| {
        task(args).map(|task| format!("wpi-tui, {task}"))
    })
}

#[test]
#[ignore = "ERASES the phones on USB"]
fn the_terminal_app_takes_a_phone_through_its_life_cycle() {
    take_the_phones(&tool());
}

/// The simulated phone is too fast for it.
#[test]
fn the_app_says_that_it_waits_for_the_end() {
    assert!(include_str!("../src/lib.rs").contains(CLOSES));
}

#[test]
fn the_reason_of_a_failure_is_the_whole_line() {
    let log = "00:07  Switching to Normal mode...\n\
               00:52  Failed to switch to Normal mode\n\
               00:52  the phone is in flash mode, not in normal mode\n";
    let result = "Failed to switch to Normal mode\n\n the phone is in flash mode, not\n in normal \
                  mode\n\n [ OK ]";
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
