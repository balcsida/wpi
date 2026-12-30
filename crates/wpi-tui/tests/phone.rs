//! A tour of the terminal program on a phone: the built `wpi-tui` runs in a
//! terminal, gets keys, and what it shows is read from the screen. The tour
//! reads the info of the phone, switches it to Flash mode, saves its
//! partition table and brings it back to Windows. It only reads the phone and
//! restarts it, and writes nothing to it. The settings are those of a
//! temporary folder.
//!
//! - On the simulated phone: `cargo test -p wpi-tui --test phone`.
//! - On every phone on USB, one after the other:
//!   `cargo test -p wpi-tui --test phone -- --ignored --nocapture`.
//!
//! The screen after every step is in `phone-tests/tui.log` in the folder for
//! temporary files of the build (`target/tmp`), or in `tui-demo.log` there.
//! Several phones have a folder each in `phone-tests`.

mod app;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use app::{App, BOOT, READ, Screen, settle};
use tui_test::Operation;
use wpi_phone_report::{PluggedIn, Report, each_phone};

const NORMAL: &str = "The phone is in Normal (Windows Phone OS) mode.";
const FLASH: &str = "The phone is in Flash mode.";
/// A button has its brackets only while it can be pressed, which is after the
/// operation that runs.
const TO_NORMAL: &str = "[ Switch to Normal-mode ]";
const TO_FLASH: &str = "[ Switch to Flash-mode ]";

/// The title of the only result that the tour expects.
const SAVED: &str = "Partition table saved";

/// The height of the terminal. The Info page of a real phone is longer than
/// the screen, and that of the demo is too on a screen that is lower.
fn rows(demo: bool) -> u16 {
    if demo { 48 } else { 60 }
}

struct Tour {
    app: App,
    log: PathBuf,
    /// The file that gets the partition table.
    table: PathBuf,
    report: Report,
    _settings: tempfile::TempDir,
}

impl Tour {
    /// Without a phone on USB it is the simulated one.
    fn start(phone: Option<&PluggedIn>) -> Self {
        let demo = phone.is_none();
        let results = Path::new(env!("CARGO_TARGET_TMPDIR")).join("phone-tests");
        let folder = phone.map_or(results.clone(), |phone| phone.folder(&results));
        fs::create_dir_all(&folder).expect("a folder for the log");
        // The demo leaves the files of a tour of a real phone alone.
        let name = if demo { "tui-demo" } else { "tui" };
        let log = folder.join(format!("{name}.log"));
        let table = folder.join(format!("{name}-gpt.xml"));
        fs::write(&log, "").expect("the log is emptied");
        let _ = fs::remove_file(&table);
        let mut report = Report::start(&results, "tui", demo);
        let mut args = vec!["--demo".to_owned()];
        if let Some(phone) = phone {
            report = report.on(phone);
            args = vec!["--socket".to_owned(), phone.socket.clone()];
        }

        // Settings of its own, with the disclaimer accepted and the Advanced
        // pages chosen.
        let settings = tempfile::tempdir().expect("a temporary folder");
        let place = |name: &str| settings.path().join(name).to_string_lossy().into_owned();
        let env = vec![
            ("ALLUSERSPROFILE".to_owned(), place("all")),
            ("APPDATA".to_owned(), place("AppData")),
            ("LOCALAPPDATA".to_owned(), place("LocalAppData")),
            ("HOME".to_owned(), place("home")),
            ("XDG_CONFIG_HOME".to_owned(), place("config")),
            ("XDG_DATA_HOME".to_owned(), place("data")),
        ];
        settle(&env).expect("the settings are written");
        let app = App::start(
            env!("CARGO_BIN_EXE_wpi-tui"),
            args,
            env,
            rows(demo),
            demo,
            Some(SAVED),
        )
        .unwrap_or_else(|error| panic!("{error}"));
        Tour {
            app,
            log,
            table,
            report,
            _settings: settings,
        }
    }

    /// Runs a step, and writes how it went and the screen after it to the log.
    /// The error of a step that fails has the screen in it.
    fn step(&self, name: &str, work: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        self.report.step(name);
        let start = Instant::now();
        let result = work();
        let took = start.elapsed();
        let screen = self
            .app
            .screen()
            .map_or_else(|error| error, |screen| screen.text());
        let how = result
            .as_ref()
            .map_or_else(|error| error.as_str(), |()| "done");
        println!("tui: {name}: {how} ({took:.1?})");
        fs::OpenOptions::new()
            .append(true)
            .open(&self.log)
            .and_then(|mut log| write!(log, "== {name}: {how} ({took:.1?})\n{screen}\n"))
            .expect("the log is written");
        result.map_err(|error| format!("{name}: {error}\n{screen}"))
    }

    fn find_the_phone(&self) -> Result<(), String> {
        let header = |screen: &Screen| screen.rows[0].iter().collect::<String>();
        let screen = self
            .app
            .wait("a phone and its mode in the header", READ, |screen| {
                let header = header(screen);
                header.contains(" mode") && !header.contains("could not be opened")
            })?;
        self.report.learn(&header(&screen));
        Ok(())
    }

    fn go_to_normal(&self) -> Result<(), String> {
        self.app.open_page("Manual mode")?;
        let normal = |screen: &Screen| screen.is_in(NORMAL, TO_FLASH);
        let screen = self
            .app
            .wait("Normal mode, or the way to it", BOOT, |screen| {
                normal(screen) || screen.page().contains(TO_NORMAL)
            })?;
        if !normal(&screen) {
            self.app.press(TO_NORMAL, Some("Manual mode"))?;
        }
        self.app.wait(NORMAL, BOOT, normal).map(drop)
    }

    fn read_the_info(&self) -> Result<(), String> {
        const BUTTON: &str = "[ Read again ]";
        const CARD: Option<&str> = Some("Service");
        self.app.open_page("Info")?;
        // The button is there once the phone was read a first time.
        self.app.focus(BUTTON, CARD)?;
        let before = self.app.look()?.log();
        self.app
            .enter(BUTTON, |screen| screen.is_on(BUTTON, CARD))?;
        // The page does not show that it is read again, the log does: a read
        // starts with the operator and always comes to the hardware ID.
        let read = |screen: &Screen| {
            let mut log = screen.log();
            let start = log.iter().rposition(|line| line.contains(" Operator:"));
            log.split_off(start.unwrap_or(0))
        };
        let screen = self.app.wait("the info in the log again", READ, |screen| {
            screen.log() != before && read(screen).iter().any(|line| line.contains(" HWID:"))
        })?;
        let said = read(&screen);
        self.report.learn(&said.join("\n"));
        let firmware = said.iter().find_map(|line| line.split_once(" Firmware:"));
        if firmware.is_none_or(|(_, version)| version.trim().is_empty()) {
            return Err("the phone did not tell its firmware version".to_owned());
        }
        if said.iter().any(|line| line.contains("stopped answering")) {
            return Err("the info is not complete".to_owned());
        }
        Ok(())
    }

    fn go_to_flash(&self) -> Result<(), String> {
        self.app.open_page("Manual mode")?;
        self.app.press(TO_FLASH, Some("Manual mode"))?;
        self.app
            .wait(FLASH, READ, |screen| screen.is_in(FLASH, TO_NORMAL))
            .map(drop)
    }

    fn save_the_partition_table(&self) -> Result<(), String> {
        const CARD: Option<&str> = Some("Backup partition table");
        self.app.open_page("Backup")?;
        self.app.choose(
            "[ Select the target-file for the partition table... ]",
            CARD,
            &self.table.to_string_lossy(),
        )?;
        self.app.press("[ Save partition table ]", CARD)?;
        self.app.wait(SAVED, READ, |screen| {
            screen.dialog().is_some_and(|dialog| dialog.contains(SAVED))
        })?;
        self.app.enter(
            "[ OK ]",
            |screen| matches!(&screen.focus, Some((_, _, text)) if text == "[ OK ]"),
        )?;
        self.app
            .wait("the page without the result", READ, |screen| {
                screen.dialog().is_none()
            })?;
        let table = fs::read_to_string(&self.table).map_err(|error| error.to_string())?;
        if !table.contains("MainOS") {
            return Err(format!("no MainOS in the partition table:\n{table}"));
        }
        Ok(())
    }

    fn quit(&self) -> Result<(), String> {
        self.app.key("q")?;
        let timeout_ms = Some(self.app.limit(READ).as_millis() as u64);
        self.app.ask(Operation::WaitExit { timeout_ms })?;
        match self.app.state()?.0 {
            Some(0) => Ok(()),
            code => Err(format!("the program ended with {code:?}")),
        }
    }

    /// What comes after the phone is in Normal mode.
    fn go_on(&self) -> Result<(), String> {
        self.step("read the info", || self.read_the_info())?;
        self.step("switch to Flash mode", || self.go_to_flash())?;
        self.step("save the partition table", || {
            self.save_the_partition_table()
        })?;
        self.step("back to Normal mode", || self.go_to_normal())?;
        self.step("quit", || self.quit())
    }

    /// Asks a phone back to Windows after a step failed.
    fn clean_up(&self) -> Result<(), String> {
        // The bell that ended the tour does not end this too.
        self.app.bells.set(self.app.state()?.1);
        // Esc closes a dialog or the question for a file, and changes nothing
        // on the phone. An operation that still runs is waited for: its
        // result is closed as well.
        let start = Instant::now();
        loop {
            self.app.key("escape")?;
            sleep(Duration::from_secs(1));
            let screen = self.app.screen()?;
            let runs = screen.page().contains("Do not unplug the phone while");
            if !runs && screen.dialog().is_none() || start.elapsed() > self.app.limit(BOOT) {
                return self.go_to_normal();
            }
        }
    }
}

fn tour(phone: Option<&PluggedIn>) {
    let tour = Tour::start(phone);
    if tour.app.demo {
        tour.step("set up the demo", || tour.app.set_up_the_demo())
            .unwrap_or_else(|error| panic!("{error}"));
    }
    tour.step("find the phone", || tour.find_the_phone())
        .and_then(|()| tour.step("go to Normal mode", || tour.go_to_normal()))
        .unwrap_or_else(|error| panic!("{error}"));
    if let Err(error) = tour.go_on() {
        tour.report.failed();
        let after = match tour.step("clean up: back to Normal mode", || tour.clean_up()) {
            Ok(()) => "The phone is back in Normal mode.".to_owned(),
            Err(error) => format!("The phone was not brought back to Normal mode: {error}"),
        };
        panic!("{error}\n{after}");
    }
    tour.report.passed();
}

#[test]
fn the_tour_goes_through_the_demo_phone() {
    tour(None);
}

#[test]
#[ignore = "needs a phone on USB"]
fn the_terminal_app_tours_the_phone() {
    each_phone(|phone| tour(Some(phone)));
}
