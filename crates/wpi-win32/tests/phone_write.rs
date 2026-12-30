//! The life cycle of a phone (see [`life_cycle`]) with the Windows program:
//! what changes the phone or its mode is done with the controls of the window
//! of `wpi-win32`, the way a person would do it. `wpi` reads the phone in
//! between. IT ERASES THE PHONE.
//!
//! `cargo phone-write-tests` runs it on Windows, after those of the command
//! line and the terminal app. The driving is also tried on the simulated phone:
//! `cargo test -p wpi-win32 --test phone_write`.
//!
//! The window belongs to this process and lies outside every screen, as in the
//! other window tests. It is there for one [`Task`]. Whatever happens
//! meanwhile, [`drive`] waits for the work on the phone before it goes on.

#![cfg(windows)]

#[path = "../../wpi-cli/tests/life_cycle/mod.rs"]
mod life_cycle;
#[path = "../../wpi-cli/tests/life_cycle/tasks.rs"]
mod tasks;

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use life_cycle::{Runner, Tool, variables};
use tasks::{
    ANYWAY, FITS, FLASH, FLASH_PAGE, HAS_READ, Listener, MANUAL_MODE, READ_THE_PHONE, RESTORE_PAGE,
    TO_FLASH, Task, UNLOCK_PAGE, failed, take_the_phones, task, tests::told_on_the_demo,
};
use wpi_app::Options;
use wpi_app::model::{Downloads, Preferences, UiMode};
use wpi_app::ui::{FileDialog, Frame, Item};
use wpi_win32::geom::Rect;
use wpi_win32::plan::Class;
use wpi_win32::sys::{self, Hwnd, RunError};
use wpi_win32::ui::Place;
use wpi_win32::{App, Appearance, Config, Host};

/// The time for what a real phone does while it runs, and to go to Flash mode.
const READ: Duration = Duration::from_secs(120);
/// A phone may take up to 600 s to start Windows.
const BOOT: Duration = Duration::from_secs(660);

/// What the person at the window has: the file for the next file dialog, and a
/// clipboard.
#[derive(Clone, Default)]
struct Person {
    file: Rc<RefCell<Option<String>>>,
    clipboard: Rc<RefCell<String>>,
}

impl Host for Person {
    /// Only for a window that failed, which [`drive`] tells.
    fn tell(&self, _: Hwnd, _: &str, _: &str) {}

    fn close_when_done(&self, _: Hwnd) -> bool {
        true
    }

    fn pick_file(&self, _: Hwnd, _: &FileDialog) -> Option<String> {
        self.file.take()
    }

    fn open_url(&self, _: Hwnd, _: &str) {}

    fn copy(&self, _: Hwnd, text: &str) {
        self.clipboard.replace(text.to_owned());
    }

    fn restart_elevated(&self, _: Hwnd, _: &str, _: &str) -> Result<(), RunError> {
        Err(RunError::Cancelled)
    }
}

/// Gives the app the settings in `home`, and keeps it away from the service for
/// flashing profiles: it tells nothing, and what it asks for ends at a closed
/// port.
#[allow(unsafe_code)]
fn settle(home: &Path) -> Result<(), String> {
    // SAFETY: on Windows other threads may use the environment meanwhile.
    unsafe {
        for (name, value) in variables(home) {
            std::env::set_var(name, value);
        }
        std::env::set_var("ALL_PROXY", "http://127.0.0.1:9");
        std::env::remove_var("NO_PROXY");
    }
    Downloads::system()
        .set_share_flash_results(false)
        .map_err(|error| format!("the settings of the app cannot be written: {error}"))
}

/// How far the operation is that runs, from the bar over the page.
fn percent(frame: &Frame) -> Option<u8> {
    let mut items = frame.overlay.iter().flat_map(|overlay| &overlay.items);
    let done = items.find_map(|item| match item {
        Item::Progress(progress) => progress.fraction,
        _ => None,
    });
    done.map(|done| (done * 100.0) as u8)
}

struct Driver<'a> {
    app: &'a App,
    person: Person,
    listener: &'a Listener<'a>,
    /// Whether the phone is the simulated one, which answers at once.
    demo: bool,
}

impl Driver<'_> {
    fn limit(&self, real: Duration) -> Duration {
        if self.demo {
            Duration::from_secs(20)
        } else {
            real
        }
    }

    /// Lets the window work for a moment, and gives what it shows then.
    fn look(&self) -> Result<Frame, String> {
        let works = self.app.pump(Duration::from_millis(50));
        let frame = self.app.frame().ok_or("the app has no window")?;
        let log = frame.log.lines.iter();
        let log = log.map(|line| format!("{} {}", line.time, line.text));
        self.listener
            .listen(log.collect(), percent(&frame).unwrap_or(0));
        self.listener.remind();
        if works {
            Ok(frame)
        } else {
            Err("the window of the app does not work any more".to_owned())
        }
    }

    /// Waits for what `seen` looks for, for `limit` on a real phone.
    fn wait<T>(
        &self,
        what: &str,
        limit: Duration,
        seen: impl Fn(&Frame) -> Option<T>,
    ) -> Result<T, String> {
        let start = Instant::now();
        let limit = self.limit(limit);
        loop {
            if let Some(found) = seen(&self.look()?) {
                return Ok(found);
            }
            if start.elapsed() > limit {
                return Err(format!("not seen in {limit:?}: {what}"));
            }
        }
    }

    /// The key of the button or box `label` that can be used now.
    fn find(&self, place: Place, label: &str, there: impl Fn(&str) -> bool) -> Option<String> {
        let label = label.trim_matches(['[', ']', ' ']);
        let controls = self.app.controls().into_iter();
        let mut usable = controls.filter(|control| {
            control.place == place
                && [Class::Button, Class::Check].contains(&control.class)
                && control.visible
                && control.enabled
        });
        usable
            .find(|control| control.text == label && there(&control.key))
            .map(|control| control.key)
    }

    /// The same on the page, under the title `card`.
    fn on_page(&self, label: &str, card: &str) -> Option<String> {
        let frame = self.app.frame()?;
        // A card without a title belongs to the one above it.
        let mut title = None;
        let cards = frame.page.cards.iter().filter(|shown| {
            title = shown.title.as_deref().or(title);
            title == Some(card)
        });
        let cards: Vec<String> = cards.map(|shown| format!("c:{}/", shown.id)).collect();
        self.find(Place::Page, label, |key| {
            cards.iter().any(|card| key.starts_with(card))
        })
    }

    fn page_says(&self, text: &str) -> bool {
        let controls = self.app.controls();
        let mut shown = controls.iter().filter(|control| control.visible);
        shown.any(|control| control.place == Place::Page && control.text == text)
    }

    fn click(&self, key: &str) -> Result<(), String> {
        if self.app.click(key) {
            Ok(())
        } else {
            Err(format!("{key} cannot be clicked"))
        }
    }

    fn press(&self, label: &str, card: &str) -> Result<(), String> {
        self.click(&self.wait(label, READ, |_| self.on_page(label, card))?)
    }

    fn open_page(&self, title: &str) -> Result<(), String> {
        let frame = self.look()?;
        let mut pages = frame.navigation.iter().flat_map(|group| &group.items);
        let index = pages
            .position(|page| page.title == title)
            .ok_or_else(|| format!("no page is called {title}"))?;
        self.app.select_page(index);
        self.wait(title, READ, |frame| {
            (frame.page.title == title).then_some(())
        })
    }

    /// Presses `button`, which asks for a file, and gives it `path`.
    fn choose(&self, button: &str, card: &str, path: &str) -> Result<(), String> {
        self.person.file.replace(Some(path.to_owned()));
        self.press(button, card)?;
        self.wait("the question for the file", READ, |_| {
            self.person.file.borrow().is_none().then_some(())
        })
    }

    /// The complete log, which the app gives to the clipboard.
    fn whole_log(&self) -> Result<String, String> {
        self.person.clipboard.take();
        self.click("log/b:copy")?;
        self.wait("the log in the clipboard", READ, |_| {
            Some(self.person.clipboard.take()).filter(|log| !log.is_empty())
        })
    }

    /// Waits until the operation that was started has ended, however long it
    /// takes. The end is a result with the title `done`, or what `seen` looks
    /// for when there is none. `limit` is for the time in which nothing runs.
    fn ends(&self, done: &str, limit: Duration, seen: impl Fn() -> bool) -> Result<(), String> {
        let mut ran = Instant::now();
        loop {
            let frame = self.look()?;
            let text = |key: &str| self.app.find(key).map(|control| control.text);
            if frame.phone_line.busy {
                ran = Instant::now();
            } else if let Some(title) = text("o:result/title") {
                let detail = text("o:result/i:detail/text");
                self.click("o:result/answers/b:ok")?;
                self.wait("the page without the result", READ, |frame| {
                    frame.overlay.is_none().then_some(())
                })?;
                if title == done {
                    return Ok(());
                }
                return Err(failed(&title, detail.as_deref()));
            } else if seen() {
                return Ok(());
            } else if ran.elapsed() > self.limit(limit) {
                return Err(format!(
                    "nothing runs in the app, and it does not say {done:?}"
                ));
            }
        }
    }

    fn read_the_phone(&self) -> Result<(), String> {
        const CARD: &str = "General info";
        self.press(READ_THE_PHONE, CARD)?;
        self.ends(HAS_READ, READ, || self.on_page(HAS_READ, CARD).is_some())
    }

    /// Brings the phone to the mode in which the page Manual mode says `done`.
    fn switch(&self, button: &str, done: &str) -> Result<(), String> {
        // After an operation the page can show the old mode, but then no
        // button of it can be used yet.
        let ready = || {
            let controls = self.app.controls();
            let mut buttons = controls.iter().filter(|control| control.enabled);
            buttons.any(|control| control.text.starts_with("Switch to "))
        };
        let there = || ready() && self.page_says(done);
        self.open_page(MANUAL_MODE)?;
        self.wait("a phone and the modes to switch it to", BOOT, |_| {
            ready().then_some(())
        })?;
        if there() {
            return Ok(());
        }
        if button == TO_FLASH && self.on_page(button, MANUAL_MODE).is_none() {
            // The boot manager has no such button. Reading the phone for an
            // unlock goes to Flash mode too, and changes nothing.
            self.open_page(UNLOCK_PAGE)?;
            self.read_the_phone()?;
            self.open_page(MANUAL_MODE)?;
        } else {
            // A phone that was just flashed starts Windows by itself, and the
            // button can be gone before it is pressed.
            let button = self.wait(button, BOOT, |_| {
                let button = self.on_page(button, MANUAL_MODE);
                (button.is_some() || there()).then_some(button)
            })?;
            if let Some(button) = button {
                self.click(&button)?;
            }
        }
        self.ends(done, BOOT, there)
    }

    /// Does the task, and gives the log and what the page said at the end.
    fn work(&self, task: &Task<'_>) -> Result<String, String> {
        if task.page == MANUAL_MODE {
            self.switch(task.start, task.done)?;
            return Ok(format!("{}{}", self.whole_log()?, task.done));
        }
        if task.page == FLASH_PAGE {
            // Only there the phone tells whether it is unlocked.
            self.switch(TO_FLASH, FLASH)?;
        }
        self.open_page(task.page)?;
        if [UNLOCK_PAGE, RESTORE_PAGE].contains(&task.page) {
            self.read_the_phone()?;
        }
        for (button, file) in &task.files {
            self.choose(button, task.card, file)?;
        }
        if task.page == FLASH_PAGE {
            self.wait("that the image fits", READ, |_| {
                self.page_says(FITS).then_some(())
            })?;
            if let Some(anyway) = self.on_page(ANYWAY, task.card) {
                self.click(&anyway)?;
            }
        }
        self.press(task.start, task.card)?;
        let answer = self.wait("the question", READ, |_| {
            self.find(Place::Popup, task.start, |_| true)
        })?;
        self.click(&answer)?;
        self.ends(task.done, READ, || false)?;
        self.whole_log()
    }
}

/// Opens the window, does the tasks in it and closes it. Gives what the last
/// one said. The last argument is for systems with `sudo`: here the whole test
/// runs as administrator.
fn drive(
    runner: &Runner<'_>,
    options: &[&str],
    tasks: &[Task<'_>],
    _: bool,
) -> Result<String, String> {
    runner.say(&format!("\n> wpi-win32 {}", options.join(" ")));
    let start = Instant::now();
    let demo = options[0].starts_with("--demo");
    if !demo {
        settle(runner.home)?;
    }
    let options = options.iter().map(|option| (*option).to_owned());
    let options = Options::from_arguments(options).map_err(|error| error.to_string())?;
    let preferences = Preferences {
        mode: UiMode::Advanced,
        show_log: true,
    };
    let saved = options.preferences.save(preferences);
    saved.map_err(|error| format!("the settings of the app cannot be written: {error}"))?;

    let person = Person::default();
    let app = App::live(
        Options {
            disclaimer_accepted: true,
            ..options
        },
        Box::new(person.clone()),
        Config {
            appearance: Appearance::System,
            elevated: sys::is_elevated(),
            rect: Some(Rect::new(-20000, -20000, 1040, 940)),
            background: true,
        },
    );
    let driver = Driver {
        app: &app,
        person,
        listener: &Listener::new(runner),
        demo,
    };
    let work = || {
        let mut said = String::new();
        for task in tasks {
            runner.say(&format!("  wpi-win32, {task}"));
            said = driver.work(task)?;
        }
        Ok(said)
    };
    // A panic that left this function would drop the app, which then does not
    // wait for its work on the phone.
    let result = catch_unwind(AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err("the test itself failed, see above".to_owned()));
    // `App::end` waits for that work too, but it would not tell that the phone
    // needs a person.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if result.is_err() {
            for control in app.controls().iter().filter(|control| control.visible) {
                runner.keep(&control.text);
            }
        }
        let mut ran = Instant::now();
        while let Ok(frame) = driver.look() {
            if frame.phone_line.busy {
                ran = Instant::now();
            } else if ran.elapsed() > Duration::from_secs(1) {
                // What was just started is not shown at once.
                break;
            }
        }
    }));
    let ending = app.end();
    runner.say(&format!("  (ended, {:.0?})", start.elapsed()));
    if let Some(why) = ending.panic {
        for line in ending.frame.iter().flat_map(|frame| &frame.log.lines) {
            runner.keep(&line.text);
        }
        return Err(format!("the window of the app failed: {why}"));
    }
    result
}

fn tool() -> Tool {
    tasks::tool("win32", env!("CARGO_BIN_EXE_wpi-win32"), |args| {
        task(args).map(|task| format!("wpi-win32, {task}"))
    })
}

#[test]
#[ignore = "ERASES the phones on USB"]
fn the_windows_app_takes_a_phone_through_its_life_cycle() {
    take_the_phones(&tool());
}

/// The test panics each time that it tells something, from when the phone
/// restarts for the backup, which is written after that.
#[test]
fn a_panic_of_the_test_does_not_cut_off_the_app() {
    let folder = tempfile::tempdir().unwrap();
    let archive = folder.path().join("system.zip");
    let args = ["backup-archive", archive.to_str().unwrap()].map(str::to_owned);
    let tasks = [task(&args).unwrap()];
    let panics = |text: &str| assert!(!text.contains("rebooting phone"), "{text}");
    let why = told_on_the_demo(folder.path(), "--demo-unlocked", &tasks, panics).unwrap_err();
    assert_eq!(why, "the test itself failed, see above");
    zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
}

#[test]
fn the_app_has_the_settings_of_the_run_and_reaches_no_service() {
    use std::net::TcpListener;
    use wpi_lumiadb::http::{HttpClient, Limits, UreqClient};

    let home = tempfile::tempdir().unwrap();
    settle(home.path()).unwrap();
    let preferences = Options::system().preferences;
    assert!(preferences.path().unwrap().starts_with(home.path()));
    assert!(!Downloads::system().share_flash_results());

    // The client of the app does not get to a server that is there.
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    let limits = Limits::whole(Duration::from_secs(10));
    assert!(UreqClient::new().get(&url, None, limits).is_err());
    assert!(server.accept().is_err(), "the app reaches {url}");
}

#[test]
fn the_bar_tells_how_far_it_is() {
    let frame = |scene| wpi_app::ui::frame(&wpi_app::demo::scenes::named(scene).unwrap());
    assert_eq!(percent(&frame("operation")), Some(40));
    assert_eq!(percent(&frame("operation-reset")), None);
}
