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

use std::cell::Cell;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use tui_test::{Backend, CellColor, KeyAction, Operation, OperationResult, RunOptions, Session};
use wpi_phone_report::{PluggedIn, Report, each_phone};
use wpi_repo::{Locations, Os};

/// Wide enough that no line the tour looks for is broken.
const COLUMNS: u16 = 160;
/// Where the page starts, after the navigation.
const PAGE: usize = 26;
/// The first and the last column of a dialog, which is 76 wide.
const DIALOG: (usize, usize) = (42, 117);

const NORMAL: &str = "The phone is in Normal (Windows Phone OS) mode.";
const FLASH: &str = "The phone is in Flash mode.";
/// A button has its brackets only while it can be pressed, which is after the
/// operation that runs.
const TO_NORMAL: &str = "[ Switch to Normal-mode ]";
const TO_FLASH: &str = "[ Switch to Flash-mode ]";
/// The title of the only result that the tour expects.
const SAVED: &str = "Partition table saved";

/// The time for what a real phone does while it runs, and to go to Flash mode.
/// The limits of the program itself add up to 90 s.
const READ: Duration = Duration::from_secs(120);
/// A phone may take up to 600 s to start Windows.
const BOOT: Duration = Duration::from_secs(660);

/// The height of the terminal. The Info page of a real phone is longer than
/// the screen, and that of the demo is too on a screen that is lower.
fn rows(demo: bool) -> u16 {
    if demo { 48 } else { 60 }
}

/// What the terminal shows.
#[derive(PartialEq)]
struct Screen {
    rows: Vec<Vec<char>>,
    /// The row, the column and the text of the target in focus, which is the
    /// only thing under the header that is drawn in reverse.
    focus: Option<(usize, usize, String)>,
    /// The titles of the cards with their rows: what is bold and cyan.
    cards: Vec<(usize, String)>,
}

impl Screen {
    fn text(&self) -> String {
        let rows = self.rows.iter().map(|row| row.iter().collect::<String>());
        rows.map(|row| row.trim_end().to_owned() + "\n").collect()
    }

    /// The row where the log starts.
    fn log_top(&self) -> usize {
        let log = |row: &Vec<char>| row.starts_with(&['┌', 'L', 'o', 'g']);
        self.rows.iter().position(log).unwrap_or(self.rows.len())
    }

    /// The lines of the log. Its end is always in view, a long page is not.
    fn log(&self) -> Vec<String> {
        let rows = self.rows[self.log_top()..].iter();
        rows.map(|row| row.iter().collect::<String>())
            .map(|row| row.trim_matches([' ', '│']).to_owned())
            .collect()
    }

    /// The page without the log, which has some of the same texts.
    fn page(&self) -> String {
        let rows = self.rows[..self.log_top()].iter();
        rows.map(|row| row[PAGE..].iter().collect::<String>() + "\n")
            .collect()
    }

    /// Whether the page Manual mode says `mode` and offers `button`.
    fn is_in(&self, mode: &str, button: &str) -> bool {
        let page = self.page();
        page.contains(mode) && page.contains(button)
    }

    /// The text of the dialog over the page. Its frame is looked for from
    /// corner to corner, so that one that is half drawn is none.
    fn dialog(&self) -> Option<String> {
        let edge =
            |left, right| move |row: &Vec<char>| (row[DIALOG.0], row[DIALOG.1]) == (left, right);
        let top = self.rows.iter().position(edge('┌', '┐'))?;
        let bottom = self.rows.iter().rposition(edge('└', '┘'))?;
        let rows = self.rows.get(top + 1..bottom)?.iter();
        Some(
            rows.map(|row| row[DIALOG.0 + 1..DIALOG.1].iter().collect::<String>() + "\n")
                .collect(),
        )
    }

    /// Whether the focus is on `label`: on the page under the title `card`,
    /// or in the navigation without one.
    fn is_on(&self, label: &str, card: Option<&str>) -> bool {
        let Some((row, column, text)) = &self.focus else {
            return false;
        };
        let above = self.cards.iter().rfind(|(at, _)| at <= row);
        text == label
            && match card {
                Some(card) => *column >= PAGE && above.is_some_and(|(_, title)| title == card),
                None => *column < PAGE,
            }
    }
}

/// The program in its terminal. The end of `terminal` ends the program too,
/// also when a test panics.
struct Tour {
    terminal: Session,
    demo: bool,
    /// How often the bell rang before the step that is looked at.
    bells: Cell<u64>,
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
        let mut env = vec![
            ("ALLUSERSPROFILE".to_owned(), place("all")),
            ("APPDATA".to_owned(), place("AppData")),
            ("HOME".to_owned(), place("home")),
            ("XDG_CONFIG_HOME".to_owned(), place("config")),
            ("XDG_DATA_HOME".to_owned(), place("data")),
        ];
        let variable = |name: &str| Some(env.iter().find(|(known, _)| known == name)?.1.clone());
        let places = Locations::find_for(Os::HOST, variable).expect("the settings have a place");
        let kept = places.settings_file.parent().expect("a settings folder");
        fs::create_dir_all(kept).expect("the settings folder is made");
        fs::write(kept.join("wpi-gui.txt"), "mode=advanced\nshow_log=true\n")
            .expect("the preferences are written");
        fs::write(kept.join("wpi-disclaimer.txt"), "accepted\n")
            .expect("the disclaimer is accepted");
        // The titles of the cards are told by their colour.
        env.push(("NO_COLOR".to_owned(), String::new()));

        let terminal = Session::new("wpi-tui");
        terminal
            .run(RunOptions {
                backend: Backend::Alacritty,
                program: env!("CARGO_BIN_EXE_wpi-tui").to_owned(),
                args,
                profile: Default::default(),
                cols: COLUMNS,
                rows: rows(demo),
                cwd: None,
                env,
                wait_ready: None,
                restart: false,
                timeouts: Default::default(),
                recording: Default::default(),
                style: Default::default(),
            })
            .expect("the program starts in a terminal");
        Tour {
            terminal,
            demo,
            bells: Cell::new(0),
            log,
            table,
            report,
            _settings: settings,
        }
    }

    fn ask(&self, operation: Operation) -> Result<OperationResult, String> {
        self.terminal
            .execute(operation)
            .map_err(|error| error.to_string())
    }

    /// The exit code of the program when it has ended, and how often it rang
    /// the bell.
    fn state(&self) -> Result<(Option<i32>, u64), String> {
        match self.ask(Operation::State)? {
            OperationResult::State(state) => Ok((state.exited, state.bell_count)),
            other => Err(format!("no state: {other:?}")),
        }
    }

    /// The screen as it is, whatever it shows.
    fn screen(&self) -> Result<Screen, String> {
        let whole = Operation::Cells {
            x: 0,
            y: 0,
            w: COLUMNS,
            h: rows(self.demo),
        };
        let OperationResult::Cells(cells) = self.ask(whole)? else {
            return Err("no cells".to_owned());
        };
        let mut rows = vec![vec![' '; COLUMNS.into()]; rows(self.demo).into()];
        let mut focus: Option<(usize, usize, String)> = None;
        let mut cards: Vec<(usize, String)> = Vec::new();
        for cell in &cells {
            let (row, column) = (usize::from(cell.y), usize::from(cell.x));
            rows[row][column] = cell.char.chars().next().unwrap_or(' ');
            if cell.inverse && row > 0 {
                let focus = focus.get_or_insert((row, column, String::new()));
                focus.2.push_str(&cell.char);
            } else if cell.bold && cell.fg == CellColor::Indexed(6) && column >= PAGE {
                match cards.last_mut() {
                    Some((at, title)) if *at == row => title.push_str(&cell.char),
                    _ => cards.push((row, cell.char.clone())),
                }
            }
        }
        if let Some((_, _, text)) = &mut focus {
            // The page that is open has a mark in the navigation.
            *text = text.trim().trim_start_matches("> ").to_owned();
        }
        Ok(Screen { rows, focus, cards })
    }

    /// The screen when it is drawn completely. Fails when it shows what must
    /// not come up on the tour.
    fn look(&self) -> Result<Screen, String> {
        let mut screen = self.screen()?;
        for _ in 0..100 {
            sleep(Duration::from_millis(20));
            let next = self.screen()?;
            let still = next == screen;
            screen = next;
            if still {
                break;
            }
        }
        let (exited, bells) = self.state()?;
        if let Some(code) = exited {
            return Err(format!("the program ended with {code}"));
        }
        if bells > self.bells.get() {
            return Err("the bell rang: the phone has to be restarted by hand".to_owned());
        }
        match screen.dialog() {
            Some(dialog) if !dialog.contains("[ OK ]") => {
                self.key("escape")?;
                Err(format!("a question came up, and Esc was sent:\n{dialog}"))
            }
            Some(dialog) if !dialog.contains(SAVED) => {
                Err(format!("an operation failed:\n{dialog}"))
            }
            _ => Ok(screen),
        }
    }

    /// How long the tour waits for what may take `real` on a real phone.
    fn limit(&self, real: Duration) -> Duration {
        if self.demo {
            Duration::from_secs(20)
        } else {
            real
        }
    }

    /// Waits for `seen`, for `limit` on a real phone.
    fn wait(
        &self,
        what: &str,
        limit: Duration,
        seen: impl Fn(&Screen) -> bool,
    ) -> Result<Screen, String> {
        let limit = self.limit(limit);
        let start = Instant::now();
        loop {
            let screen = self.look()?;
            if seen(&screen) {
                return Ok(screen);
            }
            if start.elapsed() > limit {
                return Err(format!("not seen in {limit:?}: {what}"));
            }
        }
    }

    fn key(&self, key: &str) -> Result<(), String> {
        let keys = vec![key.to_owned()];
        let action = KeyAction::Press;
        self.ask(Operation::Key { keys, action }).map(drop)
    }

    /// Presses Enter once the focus is on `label` and stays there: a key that
    /// is still on its way would move it before Enter arrives.
    fn enter(&self, label: &str, on: impl Fn(&Screen) -> bool) -> Result<(), String> {
        self.wait(&format!("the focus on {label}"), READ, &on)?;
        sleep(Duration::from_millis(300));
        if !on(&self.look()?) {
            return Err(format!("the focus left {label}"));
        }
        self.key("enter")
    }

    /// Moves the focus to `label` (see [`Screen::is_on`]), one key at a time.
    fn focus(&self, label: &str, card: Option<&str>) -> Result<(), String> {
        let start = Instant::now();
        loop {
            let screen = self.look()?;
            if screen.is_on(label, card) {
                return Ok(());
            }
            if start.elapsed() > self.limit(READ) {
                return Err(format!("nothing to press is called {label}"));
            }
            self.key("down")?;
            self.wait("the next target in focus", READ, |next| {
                next.focus.is_some() && next.focus != screen.focus
            })?;
        }
    }

    fn press(&self, label: &str, card: Option<&str>) -> Result<(), String> {
        self.focus(label, card)?;
        self.enter(label, |screen| screen.is_on(label, card))
    }

    fn open_page(&self, title: &str) -> Result<(), String> {
        self.press(title, None)?;
        let title = format!("┌{title}─");
        self.wait(&title, READ, |screen| screen.page().contains(&title))
            .map(drop)
    }

    /// Runs a step, and writes how it went and the screen after it to the log.
    /// The error of a step that fails has the screen in it.
    fn step(&self, name: &str, work: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        self.report.step(name);
        let start = Instant::now();
        let result = work();
        let took = start.elapsed();
        let screen = self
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

    /// The demo keeps no settings: it always starts with the disclaimer, and
    /// with the Simple pages.
    fn set_up_the_demo(&self) -> Result<(), String> {
        self.wait("the disclaimer", READ, |screen| {
            screen.text().contains("Disclaimer and warning!")
        })?;
        self.enter(
            "[ Continue ]",
            |screen| matches!(&screen.focus, Some((_, _, text)) if text == "[ Continue ]"),
        )?;
        self.press("< Simple >", None)?;
        self.wait("the Advanced pages", READ, |screen| {
            screen.is_on("< Advanced >", None)
        })
        .map(drop)
    }

    fn find_the_phone(&self) -> Result<(), String> {
        let header = |screen: &Screen| screen.rows[0].iter().collect::<String>();
        let screen = self.wait("a phone and its mode in the header", READ, |screen| {
            let header = header(screen);
            header.contains(" mode") && !header.contains("could not be opened")
        })?;
        self.report.learn(&header(&screen));
        Ok(())
    }

    fn go_to_normal(&self) -> Result<(), String> {
        self.open_page("Manual mode")?;
        let normal = |screen: &Screen| screen.is_in(NORMAL, TO_FLASH);
        let screen = self.wait("Normal mode, or the way to it", BOOT, |screen| {
            normal(screen) || screen.page().contains(TO_NORMAL)
        })?;
        if !normal(&screen) {
            self.press(TO_NORMAL, Some("Manual mode"))?;
        }
        self.wait(NORMAL, BOOT, normal).map(drop)
    }

    fn read_the_info(&self) -> Result<(), String> {
        const BUTTON: &str = "[ Read again ]";
        const CARD: Option<&str> = Some("Service");
        self.open_page("Info")?;
        // The button is there once the phone was read a first time.
        self.focus(BUTTON, CARD)?;
        let before = self.look()?.log();
        self.enter(BUTTON, |screen| screen.is_on(BUTTON, CARD))?;
        // The page does not show that it is read again, the log does: a read
        // starts with the operator and always comes to the hardware ID.
        let read = |screen: &Screen| {
            let mut log = screen.log();
            let start = log.iter().rposition(|line| line.contains(" Operator:"));
            log.split_off(start.unwrap_or(0))
        };
        let screen = self.wait("the info in the log again", READ, |screen| {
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
        self.open_page("Manual mode")?;
        self.press(TO_FLASH, Some("Manual mode"))?;
        self.wait(FLASH, READ, |screen| screen.is_in(FLASH, TO_NORMAL))
            .map(drop)
    }

    fn save_the_partition_table(&self) -> Result<(), String> {
        const CARD: Option<&str> = Some("Backup partition table");
        self.open_page("Backup")?;
        self.press(
            "[ Select the target-file for the partition table... ]",
            CARD,
        )?;
        // The line at the bottom has a name in it already.
        let typed = |screen: &Screen, end: &str| screen.text().contains(&format!("{end}_\n"));
        self.wait("the question for the file", READ, |screen| {
            typed(screen, "> Partitions.xml")
        })?;
        self.key("ctrl+u")?;
        self.wait("an empty line for the file", READ, |screen| {
            typed(screen, "\n> ")
        })?;
        let data = self.table.to_string_lossy().into_owned();
        self.ask(Operation::Write { data })?;
        self.wait("the path of the file", READ, |screen| {
            typed(screen, "-gpt.xml")
        })?;
        self.key("enter")?;

        self.press("[ Save partition table ]", CARD)?;
        self.wait(SAVED, READ, |screen| {
            screen.dialog().is_some_and(|dialog| dialog.contains(SAVED))
        })?;
        self.enter(
            "[ OK ]",
            |screen| matches!(&screen.focus, Some((_, _, text)) if text == "[ OK ]"),
        )?;
        self.wait("the page without the result", READ, |screen| {
            screen.dialog().is_none()
        })?;
        let table = fs::read_to_string(&self.table).map_err(|error| error.to_string())?;
        if !table.contains("MainOS") {
            return Err(format!("no MainOS in the partition table:\n{table}"));
        }
        Ok(())
    }

    fn quit(&self) -> Result<(), String> {
        self.key("q")?;
        let timeout_ms = Some(self.limit(READ).as_millis() as u64);
        self.ask(Operation::WaitExit { timeout_ms })?;
        match self.state()?.0 {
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
        self.bells.set(self.state()?.1);
        // Esc closes a dialog or the question for a file, and changes nothing
        // on the phone. An operation that still runs is waited for: its
        // result is closed as well.
        let start = Instant::now();
        loop {
            self.key("escape")?;
            sleep(Duration::from_secs(1));
            let screen = self.screen()?;
            let runs = screen.page().contains("Do not unplug the phone while");
            if !runs && screen.dialog().is_none() || start.elapsed() > self.limit(BOOT) {
                return self.go_to_normal();
            }
        }
    }
}

fn tour(phone: Option<&PluggedIn>) {
    let tour = Tour::start(phone);
    if tour.demo {
        tour.step("set up the demo", || tour.set_up_the_demo())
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
