//! The program: the session, the main window, the message loop, and
//! everything that leaves the window (dialogs of the system, the browser,
//! the clipboard, a restart as administrator) behind the [`Host`] trait.
//!
//! When the window code panics, the panic is caught where Windows called
//! in. From then on no window handles anything; the loop ends, one message
//! says what happened, the session is finished (an operation on the phone
//! is allowed to end), and only then do the windows go.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::ExitCode;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use wpi_app::ui::{Action, Attention, DialogMode, Effect, FileDialog, Frame, Tell, Told, Value};
use wpi_app::{Options, Session};

use crate::geom::{Rect, Size, scale};
use crate::plan::Class;
use crate::style::Appearance;
use crate::surface::{INTENTS, Intent, Outbox};
use crate::sys::{self, Event, Hwnd, Reply, RunError};
use crate::text;
use crate::ui::{Place, Ui};

/// Everything that blocks the window or leaves the program, so that tests
/// can put fakes in its place.
pub trait Host {
    /// Shows a message with an OK button.
    fn tell(&self, owner: Hwnd, title: &str, text: &str);
    /// Asks whether to close the window once the operation that runs has
    /// ended. `false` keeps it open.
    fn close_when_done(&self, owner: Hwnd) -> bool;
    /// Shows a file dialog. `None` when the user gave up.
    fn pick_file(&self, owner: Hwnd, dialog: &FileDialog) -> Option<String>;
    /// Opens an address in the browser.
    fn open_url(&self, owner: Hwnd, url: &str);
    /// Puts a text on the clipboard.
    fn copy(&self, owner: Hwnd, text: &str);
    /// Starts `program` again as administrator with `arguments`.
    fn restart_elevated(&self, owner: Hwnd, program: &str, arguments: &str)
    -> Result<(), RunError>;
}

/// The host of the real program: the dialogs of Windows.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemHost;

impl Host for SystemHost {
    fn tell(&self, owner: Hwnd, title: &str, text: &str) {
        let owner = sys::exists(owner).then_some(owner);
        sys::message_box(owner, title, text);
    }

    fn close_when_done(&self, owner: Hwnd) -> bool {
        const KEEP: i32 = 100;
        const WAIT: i32 = 101;
        sys::task_dialog(
            owner,
            &sys::text(owner),
            text::CLOSE_TITLE,
            text::CLOSE_TEXT,
            &[(KEEP, text::CLOSE_KEEP), (WAIT, text::CLOSE_WAIT)],
            KEEP,
        ) == Some(WAIT)
    }

    fn pick_file(&self, owner: Hwnd, dialog: &FileDialog) -> Option<String> {
        let kind = match dialog.mode {
            DialogMode::Open => sys::FileDialogKind::Open,
            DialogMode::Save => sys::FileDialogKind::Save,
            DialogMode::Folder => sys::FileDialogKind::Folder,
        };
        sys::file_dialog(
            owner,
            kind,
            &dialog.title,
            &file_filters(dialog),
            dialog.file_name.as_deref(),
        )
    }

    fn open_url(&self, owner: Hwnd, url: &str) {
        sys::open_url(owner, url);
    }

    fn copy(&self, owner: Hwnd, text: &str) {
        sys::copy_text(owner, text);
    }

    fn restart_elevated(
        &self,
        owner: Hwnd,
        program: &str,
        arguments: &str,
    ) -> Result<(), RunError> {
        sys::run_as_administrator(owner, program, arguments)
    }
}

/// The filters of a file dialog as Windows wants them: a name and patterns
/// such as `*.ffu;*.bin`.
pub fn file_filters(dialog: &FileDialog) -> Vec<(String, String)> {
    dialog
        .filters
        .iter()
        .map(|filter| {
            let patterns: Vec<String> = filter
                .extensions
                .iter()
                .map(|extension| {
                    if extension == "*" {
                        "*.*".to_owned()
                    } else {
                        format!("*.{extension}")
                    }
                })
                .collect();
            (filter.name.clone(), patterns.join(";"))
        })
        .collect()
}

/// How the window is opened.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    /// Light, dark, or as Windows is set.
    pub appearance: Appearance,
    /// Whether the program runs as administrator.
    pub elevated: bool,
    /// Where the main window goes, outside and on the screen; `None` lets
    /// Windows choose.
    pub rect: Option<Rect>,
    /// For tests: the windows never take the focus, never come to the
    /// front, and have no button on the task bar.
    pub background: bool,
}

impl Config {
    /// The window of the real program.
    pub fn system() -> Self {
        Config {
            appearance: Appearance::System,
            elevated: sys::is_elevated(),
            rect: None,
            background: false,
        }
    }
}

/// Where the frames come from.
enum Source {
    /// A session.
    Live(Box<Session>),
    /// A frame that does not change, whose actions are only noted: for
    /// pictures and tests.
    Still(Vec<(Action, Option<Value>)>),
    /// The session has been finished.
    Gone,
}

struct Core {
    ui: RefCell<Option<Ui>>,
    source: RefCell<Source>,
    host: Box<dyn Host>,
    outbox: Rc<Outbox>,
    waker: RefCell<Option<sys::Waker>>,
    /// A wake-up came while the window was busy.
    again: Cell<bool>,
    /// The main window was destroyed.
    ended: Cell<bool>,
    timer: Cell<bool>,
    main: Cell<Hwnd>,
    arguments: Vec<String>,
    /// Whether the user is told outside the window what the session waits
    /// for. Not in the tests.
    tells: bool,
    /// The request the user was told about: while it lasts, a notification
    /// is shown and the button in the taskbar flashes.
    told: Cell<Told>,
}

/// The timer that polls while the session works.
const POLL_TIMER: usize = 1;

/// How the program ended.
#[derive(Debug)]
pub struct Ending {
    /// The first panic of the window code, if there was one.
    pub panic: Option<String>,
    /// The last frame of the session, once it was finished; `None` for a
    /// window of a still frame.
    pub frame: Option<Frame>,
}

/// A control as a test sees it.
#[derive(Debug, Clone)]
pub struct Shown {
    /// The part of the window.
    pub place: Place,
    /// The key of its leaf.
    pub key: String,
    /// The control.
    pub window: Hwnd,
    /// What it is.
    pub class: Class,
    /// The text it shows.
    pub text: String,
    /// Where it is, in the inside of its top-level window.
    pub rect: Rect,
    /// Whether it is shown, with all its parents.
    pub visible: bool,
    /// Whether it can be used.
    pub enabled: bool,
    /// Its tooltip.
    pub tip: Option<String>,
}

/// The program with its windows.
pub struct App {
    core: Rc<Core>,
    main: Hwnd,
}

impl App {
    /// Opens the window on a session with these options.
    pub fn live(options: Options, host: Box<dyn Host>, config: Config) -> Self {
        Self::open(None, Some(options), host, config)
    }

    /// Opens the window on a frame that does not change.
    pub fn still(frame: Frame, host: Box<dyn Host>, config: Config) -> Self {
        Self::open(Some(frame), None, host, config)
    }

    fn open(
        frame: Option<Frame>,
        options: Option<Options>,
        host: Box<dyn Host>,
        config: Config,
    ) -> Self {
        sys::init();
        let outbox = Outbox::new();
        let core = Rc::new(Core {
            ui: RefCell::new(None),
            source: RefCell::new(Source::Gone),
            host,
            outbox: outbox.clone(),
            waker: RefCell::new(None),
            again: Cell::new(false),
            ended: Cell::new(false),
            timer: Cell::new(false),
            main: Cell::new(Hwnd::NONE),
            arguments: std::env::args().skip(1).collect(),
            tells: !config.background,
            told: Cell::new(Told::default()),
        });
        let weak = Rc::downgrade(&core);
        let rect = config.rect.unwrap_or(Rect::new(i32::MIN, 0, 1000, 720));
        let main = sys::create_window(
            sys::Class::Main,
            None,
            "Windows Phone Internals",
            rect,
            Rc::new(move |window, event| main_event(&weak, window, event)),
        );
        core.main.set(main);
        outbox.set_main(main);
        if config.background {
            sys::keep_in_background(main);
        }
        if config.rect.is_none() {
            // The size above is at 96 DPI; the window knows its DPI now.
            let dpi = sys::dpi_of(main);
            let inside = Size::new(scale(1000, dpi), scale(680, dpi));
            let outer = sys::outer_size(sys::Class::Main, inside, dpi);
            let at = sys::window_rect(main);
            sys::set_rect(main, Rect::new(at.x, at.y, outer.w, outer.h));
        }
        let frame = match (frame, options) {
            (Some(frame), _) => {
                *core.source.borrow_mut() = Source::Still(Vec::new());
                frame
            }
            (None, options) => {
                let waker = sys::Waker::new(main);
                let wake = waker.clone();
                *core.waker.borrow_mut() = Some(waker);
                let session =
                    Session::start(options.unwrap_or_else(Options::system), move || wake.wake());
                let frame = session.frame();
                *core.source.borrow_mut() = Source::Live(Box::new(session));
                frame
            }
        };
        let ui = Ui::new(
            main,
            config.appearance,
            outbox,
            config.elevated,
            config.background,
            frame,
        );
        *core.ui.borrow_mut() = Some(ui);
        refresh(&core, false);
        if config.background {
            sys::show(main, true);
        } else {
            sys::show_and_activate(main);
        }
        App { core, main }
    }

    /// The main window.
    pub fn window(&self) -> Hwnd {
        self.main
    }

    /// The popup of a question or a result, if one is shown.
    pub fn popup(&self) -> Option<Hwnd> {
        self.core.ui.borrow().as_ref().and_then(Ui::popup)
    }

    /// Handles the messages that wait. `false` once the program has ended
    /// or the window code panicked.
    pub fn step(&self) -> bool {
        while let Some(message) = sys::peek_message() {
            if message.is_quit() {
                self.core.ended.set(true);
                break;
            }
            self.dispatch(&message);
            if sys::panicked().is_some() {
                return false;
            }
        }
        !self.core.ended.get() && sys::panicked().is_none()
    }

    /// Handles messages for a while. `false` once the program has ended.
    pub fn pump(&self, time: Duration) -> bool {
        let end = Instant::now() + time;
        loop {
            if !self.step() {
                return false;
            }
            if Instant::now() >= end {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn dispatch(&self, message: &sys::Message) {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let popup = self.popup();
            let root = sys::root(message.window());
            let dialog = (root == self.main || Some(root) == popup).then_some(root);
            if let Some(key) = message.key()
                && root == self.main
                && !takes_page_keys(sys::focus())
            {
                if let Some(ui) = self
                    .core
                    .ui
                    .try_borrow()
                    .ok()
                    .as_ref()
                    .and_then(|ui| ui.as_ref())
                {
                    ui.page().page(key == sys::Key::PageDown);
                }
                return;
            }
            // A text of several lines takes every key, and when it gets
            // Escape it asks its parent to close: from the log that would
            // end the program. Escape means in a text what it means in the
            // rest of the window.
            if message.is_escape()
                && let Some(dialog) = dialog
                && is_text(message.window())
            {
                sys::send_command(dialog, 2);
                return;
            }
            let before = sys::focus();
            sys::dispatch_message(message, dialog);
            if message.is_key()
                && sys::focus() != before
                && let Ok(ui) = self.core.ui.try_borrow()
                && let Some(ui) = ui.as_ref()
            {
                ui.focus_moved();
            }
        }));
        if let Err(payload) = outcome {
            sys::record_panic(payload);
        }
    }

    /// Runs the message loop until the program ends, then ends it.
    pub fn run(self) -> ExitCode {
        while let Some(message) = sys::next_message() {
            self.dispatch(&message);
            if sys::panicked().is_some() || self.core.ended.get() {
                break;
            }
        }
        if self.end().panic.is_some() {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        }
    }

    /// Ends the program: after a panic it says so once, then it finishes
    /// the session (which waits for an operation) and destroys the windows.
    pub fn end(self) -> Ending {
        let panic = sys::panicked();
        let core = &self.core;
        if let Some(message) = &panic {
            let busy = match &*core.source.borrow() {
                Source::Live(session) => session.is_busy(),
                _ => false,
            };
            core.host.tell(
                self.main,
                text::PANIC_TITLE,
                &text::panic_text(message, busy),
            );
        }
        let source = std::mem::replace(&mut *core.source.borrow_mut(), Source::Gone);
        let frame = match source {
            Source::Live(session) => Some((*session).finish()),
            _ => None,
        };
        if core.timer.get() && sys::exists(self.main) {
            sys::kill_timer(self.main, POLL_TIMER);
        }
        drop(core.ui.borrow_mut().take());
        if sys::exists(self.main) {
            sys::destroy(self.main);
        }
        // What the windows left in the queue, the end of the loop above all,
        // must not end the next loop of this thread.
        while sys::peek_message().is_some() {}
        sys::forget_panic();
        Ending { panic, frame }
    }

    /// Shows another still frame.
    pub fn show(&self, frame: Frame) {
        if let Some(ui) = self.core.ui.borrow_mut().as_mut() {
            ui.show(frame);
        }
    }

    /// The actions a still window would have sent.
    pub fn sent(&self) -> Vec<(Action, Option<Value>)> {
        match &*self.core.source.borrow() {
            Source::Still(sent) => sent.clone(),
            _ => Vec::new(),
        }
    }

    /// The frame shown.
    pub fn frame(&self) -> Option<Frame> {
        self.core.ui.borrow().as_ref().map(|ui| ui.frame.clone())
    }

    /// The controls of every part, with what they show.
    pub fn controls(&self) -> Vec<Shown> {
        let ui = self.core.ui.borrow();
        let Some(ui) = ui.as_ref() else {
            return Vec::new();
        };
        ui.controls()
            .into_iter()
            .map(|(place, control)| {
                let top = sys::root(control.window);
                let origin = sys::client_origin(top);
                let screen = sys::window_rect(control.window);
                Shown {
                    place,
                    key: control.key,
                    window: control.window,
                    class: control.class,
                    text: sys::text(control.window),
                    rect: Rect::new(screen.x - origin.0, screen.y - origin.1, screen.w, screen.h),
                    visible: sys::is_visible(control.window),
                    enabled: sys::is_enabled(control.window),
                    tip: control.leaf.tip().map(str::to_owned),
                }
            })
            .collect()
    }

    /// The control of a key, if it is shown.
    pub fn find(&self, key: &str) -> Option<Shown> {
        self.controls()
            .into_iter()
            .find(|control| control.key == key)
    }

    /// The names of the pages in the tree view.
    pub fn nav_texts(&self) -> Vec<String> {
        let ui = self.core.ui.borrow();
        ui.as_ref()
            .map(|ui| sys::tree_texts(ui.nav_and_log().0))
            .unwrap_or_default()
    }

    /// The tree view of the pages and the log.
    pub fn nav_and_log(&self) -> (Hwnd, Hwnd) {
        let ui = self.core.ui.borrow();
        ui.as_ref()
            .map(Ui::nav_and_log)
            .unwrap_or((Hwnd::NONE, Hwnd::NONE))
    }

    /// The control that gets the keyboard focus when the window is active.
    pub fn focus_wanted(&self) -> Option<Hwnd> {
        self.core
            .ui
            .borrow()
            .as_ref()
            .and_then(|ui| ui.focus_wanted)
    }

    /// How far the page is scrolled.
    pub fn page_position(&self) -> i32 {
        self.core
            .ui
            .borrow()
            .as_ref()
            .map_or(0, |ui| ui.page().position())
    }

    /// Scrolls the page.
    pub fn scroll_page(&self, position: i32) {
        if let Some(ui) = self.core.ui.borrow().as_ref() {
            ui.page().scroll_to(position);
        }
    }

    /// Clicks a control as the user would, without moving the focus: a
    /// button is pressed, a check box changes.
    pub fn click(&self, key: &str) -> bool {
        let Some(control) = self.find(key) else {
            return false;
        };
        if !control.enabled {
            return false;
        }
        if control.class == Class::Check {
            sys::set_checked(control.window, !sys::is_checked(control.window));
        }
        sys::report_command(control.window, 0);
        true
    }

    /// Chooses an entry of a drop-down list as the user would.
    pub fn choose(&self, key: &str, index: usize) -> bool {
        let Some(control) = self.find(key) else {
            return false;
        };
        sys::combo_select(control.window, Some(index));
        sys::report_command(control.window, 1);
        true
    }

    /// Types into an edit control as the keyboard does.
    pub fn type_into(&self, key: &str, text: &str) -> bool {
        let Some(control) = self.find(key) else {
            return false;
        };
        sys::type_text(control.window, text);
        true
    }

    /// Chooses the page at `index` of all pages in the tree view, as a
    /// click on it does.
    pub fn select_page(&self, index: usize) -> bool {
        let ui = self.core.ui.borrow();
        let Some(ui) = ui.as_ref() else {
            return false;
        };
        let Some(item) = ui.nav_item(index) else {
            return false;
        };
        sys::tree_select(ui.nav_and_log().0, item);
        true
    }

    /// Presses Escape in the popup, or in the main window when there is
    /// none.
    pub fn escape(&self) {
        self.key(self.popup().unwrap_or(self.main), sys::KEY_ESCAPE);
    }

    /// Presses Enter in the popup, or in the main window when there is
    /// none. Returns the number of the default button, if there is one.
    pub fn enter(&self) -> Option<u16> {
        let id = match self.popup() {
            Some(_) => self.core.ui.borrow().as_ref().and_then(Ui::popup_default),
            None => self.core.ui.borrow().as_ref().and_then(Ui::default_id),
        };
        self.key(self.popup().unwrap_or(self.main), sys::KEY_ENTER);
        id
    }

    /// Presses a key in `target`. The message takes the whole way of one
    /// from the keyboard, through `IsDialogMessage` itself: what that sends
    /// for Enter and what a text does with Escape is easy to guess wrong.
    pub fn key(&self, target: Hwnd, key: u16) {
        self.dispatch(&sys::Message::key_down(target, key));
    }

    /// Asks to close the window, as its close box does.
    pub fn close(&self) {
        request_close(&self.core);
    }

    /// Gives the inside of the main window a new size.
    pub fn resize(&self, width: i32, height: i32) {
        let dpi = sys::dpi_of(self.main);
        let outer = sys::outer_size(sys::Class::Main, Size::new(width, height), dpi);
        let at = sys::window_rect(self.main);
        sys::set_rect(self.main, Rect::new(at.x, at.y, outer.w, outer.h));
    }
}

/// Whether a window is an edit control or a rich edit control.
fn is_text(window: Hwnd) -> bool {
    let class = sys::class_name(window).to_ascii_lowercase();
    ["edit", "richedit50w"].contains(&class.as_str())
}

/// Whether a control uses Page Up and Page Down itself.
fn takes_page_keys(focus: Hwnd) -> bool {
    if focus.is_none() {
        return false;
    }
    let class = sys::class_name(focus).to_ascii_lowercase();
    ["edit", "combobox", "systreeview32", "richedit50w"].contains(&class.as_str())
}

/// Runs the program with the dialogs of Windows.
pub fn run(options: Options) -> ExitCode {
    App::live(options, Box::new(SystemHost), Config::system()).run()
}

fn with_ui<R>(core: &Core, work: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let mut ui = core.ui.try_borrow_mut().ok()?;
    ui.as_mut().map(work)
}

/// Takes in the news of the session and shows the frame.
fn refresh(core: &Core, poll: bool) {
    let news = match &mut *core.source.borrow_mut() {
        Source::Live(session) => {
            if poll {
                session.poll();
            }
            Some((session.frame(), session.is_busy(), session.is_active()))
        }
        _ => None,
    };
    let main = core.main.get();
    let Some((frame, busy, active)) = news else {
        with_ui(core, |ui| ui.arrange());
        return;
    };
    tell(core, frame.attention.as_ref());
    let shown = with_ui(core, |ui| {
        ui.busy = busy;
        ui.show(frame);
        ui.closing
    });
    let Some(closing) = shown else {
        core.again.set(true);
        return;
    };
    if active != core.timer.get() {
        if active {
            sys::set_timer(main, POLL_TIMER, Duration::from_millis(250));
        } else {
            sys::kill_timer(main, POLL_TIMER);
        }
        core.timer.set(active);
    }
    if closing && !busy {
        sys::destroy(main);
    }
}

/// Tells the user outside the window what the session waits for: to restart
/// the phone by hand. Someone who started an unlock and went on with other
/// work does not look at the page. Each request is told once, with a
/// notification of Windows and a flashing button in the taskbar; both end
/// with the request.
fn tell(core: &Core, attention: Option<&Attention>) {
    if !core.tells {
        return;
    }
    let main = core.main.get();
    let mut told = core.told.get();
    match told.next(attention) {
        Tell::Start(attention) => {
            sys::tell_user(main, &attention.title, &attention.text);
            sys::flash(main, true);
        }
        Tell::Stop => {
            sys::tell_user_end(main);
            sys::flash(main, false);
        }
        Tell::Keep => {}
    }
    core.told.set(told);
}

/// Sends an action to the session and does what it asks for.
fn act(core: &Core, action: Action, value: Option<Value>) {
    let effects = match &mut *core.source.borrow_mut() {
        Source::Live(session) => session.act(action, value),
        Source::Still(sent) => {
            sent.push((action, value));
            Vec::new()
        }
        Source::Gone => Vec::new(),
    };
    refresh(core, false);
    let main = core.main.get();
    for effect in effects {
        match effect {
            Effect::OpenUrl { url } => core.host.open_url(main, &url),
            Effect::Copy { text } => core.host.copy(main, &text),
            Effect::PickFile { dialog, then } => {
                if let Some(path) = core.host.pick_file(main, &dialog) {
                    act(core, then, Some(Value::Path(path)));
                }
            }
            // This window runs the session itself and does not offer to
            // restart it with other rights.
            Effect::UseAdministratorRights => {}
            Effect::Quit => request_close(core),
        }
    }
}

fn busy(core: &Core) -> bool {
    match &*core.source.borrow() {
        Source::Live(session) => session.is_busy(),
        _ => false,
    }
}

/// The user (or the session) asks to close the window. While an operation
/// runs the window asks first, and then waits for the operation.
fn request_close(core: &Core) {
    let main = core.main.get();
    let closing = core
        .ui
        .try_borrow()
        .ok()
        .and_then(|ui| ui.as_ref().map(|ui| ui.closing))
        .unwrap_or(false);
    if closing {
        return;
    }
    if !busy(core) {
        sys::destroy(main);
        return;
    }
    if core.host.close_when_done(main) {
        with_ui(core, |ui| {
            ui.closing = true;
            ui.arrange();
        });
        // The operation may have ended while the question was open.
        refresh(core, true);
    }
}

fn restart(core: &Core) {
    if busy(core) {
        return;
    }
    let main = core.main.get();
    let program = std::env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    // The new copy opens on the page the user is on.
    let screen = match &*core.source.borrow() {
        Source::Live(session) => Some(session.state().screen),
        _ => None,
    };
    let arguments = match screen {
        Some(screen) => wpi_app::session::arguments_for_restart(&core.arguments, screen),
        None => core.arguments.clone(),
    };
    let arguments = text::command_line(&arguments);
    match core.host.restart_elevated(main, &program, &arguments) {
        Ok(()) => sys::destroy(main),
        Err(RunError::Cancelled) => {}
        Err(RunError::Failed(why)) => {
            core.host
                .tell(main, "Could not restart as administrator", &why);
        }
    }
}

/// Does what the controls asked for, until nothing is left.
fn drain(core: &Core) {
    loop {
        let intents = core.outbox.take();
        if intents.is_empty() {
            break;
        }
        for intent in intents {
            // After a panic nothing more goes to the session: the loop
            // shows the message and finishes it.
            if sys::panicked().is_some() {
                return;
            }
            match intent {
                Intent::Act(action, value) => act(core, action, value),
                Intent::Toggle(key) => {
                    with_ui(core, |ui| ui.toggle(&key));
                }
                Intent::Restart => restart(core),
                Intent::Close => {
                    let close = core
                        .ui
                        .try_borrow()
                        .ok()
                        .and_then(|ui| ui.as_ref().and_then(|ui| ui.frame.overlay.clone()))
                        .and_then(|overlay| overlay.close);
                    if let Some(action) = close {
                        act(core, action, None);
                    }
                }
                Intent::Press(id) => {
                    with_ui(core, |ui| ui.press(id));
                }
            }
        }
    }
}

fn main_event(core: &Weak<Core>, window: Hwnd, event: &mut Event<'_>) -> Reply {
    let Some(core) = core.upgrade() else {
        return Reply::Default;
    };
    let reply = main_reply(&core, window, event);
    if core.again.take() {
        refresh(&core, true);
    }
    reply
}

fn main_reply(core: &Core, window: Hwnd, event: &mut Event<'_>) -> Reply {
    match event {
        Event::Size(_) => {
            with_ui(core, |ui| ui.arrange());
            Reply::Value(0)
        }
        Event::Wake => {
            if let Some(waker) = core.waker.borrow().as_ref() {
                waker.woken();
            }
            refresh(core, true);
            Reply::Value(0)
        }
        Event::Timer(POLL_TIMER) => {
            refresh(core, true);
            Reply::Value(0)
        }
        Event::Posted(INTENTS) => {
            drain(core);
            Reply::Value(0)
        }
        Event::Close => {
            request_close(core);
            Reply::Value(0)
        }
        // Logging off or shutting down ends the process at once, and with
        // it an operation in the middle of its work on the phone.
        Event::QueryEndSession if busy(core) => Reply::Value(0),
        Event::NotificationClicked => {
            sys::bring_to_front(window);
            Reply::Value(0)
        }
        Event::Destroy => {
            // The icon of a notification would stay behind the program.
            if core.told.take().asking() {
                sys::tell_user_end(window);
            }
            core.ended.set(true);
            sys::quit();
            Reply::Value(0)
        }
        Event::DpiChanged { suggested, .. } => {
            sys::set_rect(window, *suggested);
            with_ui(core, |ui| ui.restyle());
            Reply::Value(0)
        }
        Event::SettingChange(area) => {
            if matches!(area.as_deref(), Some("ImmersiveColorSet" | "WindowMetrics")) {
                with_ui(core, |ui| ui.restyle());
            }
            Reply::Default
        }
        Event::ThemeChanged => {
            with_ui(core, |ui| ui.restyle());
            Reply::Default
        }
        Event::MinSize(size) => {
            let dpi = sys::dpi_of(window);
            **size = Size::new(scale(380, dpi), scale(420, dpi));
            Reply::Value(0)
        }
        Event::CtlColor { control, dc } => core
            .ui
            .try_borrow()
            .ok()
            .and_then(|ui| ui.as_ref().map(|ui| ui.log_colours(*control, dc)))
            .unwrap_or(Reply::Default),
        Event::TreeSelect {
            param, changing, ..
        } => {
            if *changing {
                // A heading of a group is not a page.
                return Reply::Value(isize::from(*param < 0));
            }
            let chosen = core
                .ui
                .try_borrow()
                .ok()
                .and_then(|ui| ui.as_ref().and_then(|ui| ui.nav_chosen(*param)));
            if let Some(action) = chosen {
                core.outbox.send(Intent::Act(action, None));
            }
            Reply::Value(0)
        }
        Event::DefaultId => {
            let id = core
                .ui
                .try_borrow()
                .ok()
                .and_then(|ui| ui.as_ref().and_then(Ui::default_id));
            match id {
                Some(id) => sys::default_id_reply(id),
                None => Reply::Value(0),
            }
        }
        // The keys of `IsDialogMessage`: Escape comes as number 2 without a
        // control, Enter as the number of the default button together with
        // its window. No control of the main window itself sends code 0.
        Event::Command { id, code: 0, .. } => {
            if *id == 2 {
                core.outbox.send(Intent::Close);
            } else if *id >= 100 {
                core.outbox.send(Intent::Press(*id));
            }
            Reply::Value(0)
        }
        Event::Activate(true) => {
            if let Ok(ui) = core.ui.try_borrow()
                && let Some(ui) = ui.as_ref()
            {
                ui.apply_focus();
            }
            Reply::Default
        }
        Event::Paint(canvas) => {
            match core.ui.try_borrow() {
                Ok(ui) if ui.is_some() => {
                    if let Some(ui) = ui.as_ref() {
                        ui.paint(canvas);
                    }
                }
                _ => {
                    let size = canvas.size();
                    canvas.fill(
                        Rect::new(0, 0, size.w, size.h),
                        sys::sys_color(sys::SysColor::ButtonFace),
                    );
                }
            }
            Reply::Value(0)
        }
        _ => Reply::Default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wpi_app::ui::FileFilter;

    #[test]
    fn filters_become_patterns() {
        let dialog = FileDialog {
            mode: DialogMode::Open,
            title: "Pick".to_owned(),
            filters: vec![
                FileFilter {
                    name: "Images".to_owned(),
                    extensions: vec!["ffu".to_owned(), "bin".to_owned()],
                },
                FileFilter {
                    name: "All files".to_owned(),
                    extensions: vec!["*".to_owned()],
                },
            ],
            file_name: None,
        };
        assert_eq!(
            file_filters(&dialog),
            [
                ("Images".to_owned(), "*.ffu;*.bin".to_owned()),
                ("All files".to_owned(), "*.*".to_owned())
            ]
        );
    }
}
