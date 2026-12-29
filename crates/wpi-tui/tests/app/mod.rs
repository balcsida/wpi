//! The terminal program in a terminal of its own: the keys it gets and the
//! screen it draws.

use std::cell::Cell;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::{Duration, Instant};

use tui_test::{Backend, CellColor, KeyAction, Operation, OperationResult, RunOptions, Session};
use wpi_repo::{Locations, Os};

/// Wide enough that no line the tour looks for is broken.
const COLUMNS: u16 = 160;
/// Where the page starts, after the navigation.
const PAGE: usize = 26;
/// The first and the last column of a dialog, which is 76 wide.
const DIALOG: (usize, usize) = (42, 117);

/// The time for what a real phone does while it runs, and to go to Flash mode.
/// The limits of the program itself add up to 90 s.
pub const READ: Duration = Duration::from_secs(120);
/// A phone may take up to 600 s to start Windows.
pub const BOOT: Duration = Duration::from_secs(660);

pub const NORMAL: &str = "The phone is in Normal (Windows Phone OS) mode.";
pub const FLASH: &str = "The phone is in Flash mode.";
/// A button has its brackets only while it can be pressed, which is after the
/// operation that runs.
pub const TO_NORMAL: &str = "[ Switch to Normal-mode ]";
pub const TO_FLASH: &str = "[ Switch to Flash-mode ]";

/// What the terminal shows.
#[derive(PartialEq)]
pub struct Screen {
    pub rows: Vec<Vec<char>>,
    /// The row, the column and the text of the target in focus, which is the
    /// only thing under the header that is drawn in reverse.
    pub focus: Option<(usize, usize, String)>,
    /// The titles of the cards with their rows: what is bold and cyan.
    cards: Vec<(usize, String)>,
}

impl Screen {
    pub fn text(&self) -> String {
        let rows = self.rows.iter().map(|row| row.iter().collect::<String>());
        rows.map(|row| row.trim_end().to_owned() + "\n").collect()
    }

    /// The row where the log starts.
    fn log_top(&self) -> usize {
        let log = |row: &Vec<char>| row.starts_with(&['┌', 'L', 'o', 'g']);
        self.rows.iter().position(log).unwrap_or(self.rows.len())
    }

    /// The lines of the log. Its end is always in view, a long page is not.
    pub fn log(&self) -> Vec<String> {
        let rows = self.rows[self.log_top()..].iter();
        rows.map(|row| row.iter().collect::<String>())
            .map(|row| row.trim_matches([' ', '│']).to_owned())
            .collect()
    }

    /// The page without the log, which has some of the same texts.
    pub fn page(&self) -> String {
        let rows = self.rows[..self.log_top()].iter();
        rows.map(|row| row[PAGE..].iter().collect::<String>() + "\n")
            .collect()
    }

    /// The path that is being typed in the line at the bottom.
    pub fn typed(&self) -> Option<String> {
        let rows = self.rows.iter().map(|row| row.iter().collect::<String>());
        rows.rev().find_map(|row| {
            Some(
                row.trim_end()
                    .strip_prefix("> ")?
                    .strip_suffix('_')?
                    .to_owned(),
            )
        })
    }

    /// Whether the page Manual mode says `mode` and offers `button`.
    pub fn is_in(&self, mode: &str, button: &str) -> bool {
        let page = self.page();
        page.contains(mode) && page.contains(button)
    }

    /// The text of the dialog over the page. Its frame is looked for from
    /// corner to corner, so that one that is half drawn is none.
    pub fn dialog(&self) -> Option<String> {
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
    pub fn is_on(&self, label: &str, card: Option<&str>) -> bool {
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

/// Accepts the disclaimer and chooses the Advanced pages in the settings that
/// a program with the variables `env` uses. Gives the file with the others.
pub fn settle(env: &[(String, String)]) -> io::Result<PathBuf> {
    let variable = |name: &str| Some(env.iter().find(|(known, _)| known == name)?.1.clone());
    let places = Locations::find_for(Os::HOST, variable).map_err(io::Error::other)?;
    let settings = places.settings_file;
    let accepted = settings.with_file_name("wpi-disclaimer.txt");
    if accepted.exists() {
        return Ok(settings);
    }
    fs::create_dir_all(settings.parent().ok_or(io::ErrorKind::NotFound)?)?;
    fs::write(
        settings.with_file_name("wpi-gui.txt"),
        "mode=advanced\nshow_log=true\n",
    )?;
    fs::write(accepted, "accepted\n")?;
    Ok(settings)
}

/// The program in its terminal. The end of `terminal` ends the program too,
/// also when a test panics.
pub struct App {
    terminal: Session,
    rows: u16,
    /// Whether the phone is the simulated one, which answers at once.
    pub demo: bool,
    /// How often the bell rang before the step that is looked at.
    pub bells: Cell<u64>,
    /// The title of the only result that may come up by itself.
    expected: Option<&'static str>,
}

impl App {
    pub fn start(
        program: &str,
        args: Vec<String>,
        mut env: Vec<(String, String)>,
        rows: u16,
        demo: bool,
        expected: Option<&'static str>,
    ) -> Result<Self, String> {
        // The titles of the cards are told by their colour.
        env.push(("NO_COLOR".to_owned(), String::new()));
        let terminal = Session::new("wpi-tui");
        terminal
            .run(RunOptions {
                backend: Backend::Alacritty,
                program: program.to_owned(),
                args,
                profile: Default::default(),
                cols: COLUMNS,
                rows,
                cwd: None,
                env,
                wait_ready: None,
                restart: false,
                timeouts: Default::default(),
                recording: Default::default(),
                style: Default::default(),
            })
            .map_err(|error| format!("{program} does not start in a terminal: {error}"))?;
        Ok(App {
            terminal,
            rows,
            demo,
            bells: Cell::new(0),
            expected,
        })
    }

    pub fn ask(&self, operation: Operation) -> Result<OperationResult, String> {
        self.terminal
            .execute(operation)
            .map_err(|error| error.to_string())
    }

    /// The exit code of the program when it has ended, and how often it rang
    /// the bell.
    pub fn state(&self) -> Result<(Option<i32>, u64), String> {
        match self.ask(Operation::State)? {
            OperationResult::State(state) => Ok((state.exited, state.bell_count)),
            other => Err(format!("no state: {other:?}")),
        }
    }

    /// The screen as it is, whatever it shows.
    pub fn screen(&self) -> Result<Screen, String> {
        let whole = Operation::Cells {
            x: 0,
            y: 0,
            w: COLUMNS,
            h: self.rows,
        };
        let OperationResult::Cells(cells) = self.ask(whole)? else {
            return Err("no cells".to_owned());
        };
        let mut rows = vec![vec![' '; COLUMNS.into()]; self.rows.into()];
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

    /// The screen when it is drawn completely.
    pub fn still(&self) -> Result<Screen, String> {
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
        match self.state()?.0 {
            Some(code) => Err(format!("the program ended with {code}")),
            None => Ok(screen),
        }
    }

    /// The same, but it fails when the screen shows what must not come up by
    /// itself.
    pub fn look(&self) -> Result<Screen, String> {
        let screen = self.still()?;
        if self.state()?.1 > self.bells.get() {
            return Err("the bell rang: the phone has to be restarted by hand".to_owned());
        }
        match screen.dialog() {
            Some(dialog) if !dialog.contains("[ OK ]") => {
                self.key("escape")?;
                Err(format!("a question came up, and Esc was sent:\n{dialog}"))
            }
            Some(dialog) if !self.expected.is_some_and(|title| dialog.contains(title)) => {
                Err(format!("an operation failed:\n{dialog}"))
            }
            _ => Ok(screen),
        }
    }

    /// How long the tour waits for what may take `real` on a real phone.
    pub fn limit(&self, real: Duration) -> Duration {
        if self.demo {
            Duration::from_secs(20)
        } else {
            real
        }
    }

    /// Waits for `seen`, for `limit` on a real phone.
    pub fn wait(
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

    pub fn key(&self, key: &str) -> Result<(), String> {
        let keys = vec![key.to_owned()];
        let action = KeyAction::Press;
        self.ask(Operation::Key { keys, action }).map(drop)
    }

    /// Presses Enter once the focus is on `label` and stays there: a key that
    /// is still on its way would move it before Enter arrives.
    pub fn enter(&self, label: &str, on: impl Fn(&Screen) -> bool) -> Result<(), String> {
        self.wait(&format!("the focus on {label}"), READ, &on)?;
        sleep(Duration::from_millis(300));
        if !on(&self.look()?) {
            return Err(format!("the focus left {label}"));
        }
        self.key("enter")
    }

    /// Moves the focus to `label` (see [`Screen::is_on`]), one key at a time.
    pub fn focus(&self, label: &str, card: Option<&str>) -> Result<(), String> {
        let start = Instant::now();
        let mut screen = self.look()?;
        while !screen.is_on(label, card) {
            if start.elapsed() > self.limit(READ) {
                return Err(format!("nothing to press is called {label}"));
            }
            self.key("down")?;
            screen = self.wait("the next target in focus", READ, |next| {
                next.focus.is_some() && next.focus != screen.focus
            })?;
        }
        Ok(())
    }

    pub fn press(&self, label: &str, card: Option<&str>) -> Result<(), String> {
        self.focus(label, card)?;
        self.enter(label, |screen| screen.is_on(label, card))
    }

    pub fn open_page(&self, title: &str) -> Result<(), String> {
        self.press(title, None)?;
        let title = format!("┌{title}─");
        self.wait(&title, READ, |screen| screen.page().contains(&title))
            .map(drop)
    }

    /// Presses the button `label`, which asks for a file, and types `path`.
    pub fn choose(&self, label: &str, card: Option<&str>, path: &str) -> Result<(), String> {
        self.press(label, card)?;
        self.wait("the question for the file", READ, |screen| {
            screen.typed().is_some()
        })?;
        // The line may have a name in it already.
        self.key("ctrl+u")?;
        self.wait("an empty line for the file", READ, |screen| {
            screen.typed().is_some_and(|typed| typed.is_empty())
        })?;
        let data = path.to_owned();
        self.ask(Operation::Write { data })?;
        // The line shows the end of a path that is longer.
        let room = usize::from(COLUMNS) - 3;
        let end: String = path
            .chars()
            .skip(path.chars().count().saturating_sub(room))
            .collect();
        self.wait("the path of the file", READ, |screen| {
            screen.typed().as_ref() == Some(&end)
        })?;
        self.key("enter")
    }

    /// The demo keeps no settings: it always starts with the disclaimer, and
    /// with the Simple pages.
    pub fn set_up_the_demo(&self) -> Result<(), String> {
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
}
