//! The program in its window: a [`Session`] behind a [`Ui`].
//!
//! The session lives on the main thread only. Background threads call its
//! `wake`, which sends a message through a channel; the main loop takes it,
//! polls the session and puts the new frame on the screen. Nothing else
//! touches a widget.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use wpi_app::model::{AppState, Command, Screen};
use wpi_app::ui::{
    self, Action, Attention, DialogMode, Effect, FileDialog, Frame, Tell, Told, Value,
};
use wpi_app::{Options, Session};

use crate::common::Sender;
use crate::window::Ui;
use crate::{APP_ID, text};

/// How often the session is looked at while something runs in the
/// background, in addition to the wake-ups.
const TICK: Duration = Duration::from_millis(250);

/// The name of the one notification of the program: a new request takes
/// the place of the one before.
const NOTIFICATION: &str = "restart-the-phone";

/// The program in its window.
pub struct Shell {
    ui: Rc<Ui>,
    /// `None` after the end of the program.
    session: RefCell<Option<Session>>,
    /// The revision of the frame that is on the screen, if any.
    shown: Cell<Option<u64>>,
    frame: RefCell<Option<Frame>>,
    /// What the user chose after "close" while an operation ran: the window
    /// closes when the operation has ended.
    closing: Cell<bool>,
    finished: Cell<bool>,
    waiting: RefCell<Option<adw::Dialog>>,
    /// When set, effects are kept here instead of carried out, for tests.
    kept: RefCell<Option<Vec<Effect>>>,
    /// The application, for its notifications.
    application: gio::Application,
    /// Whether the user is told with a notification of the desktop what the
    /// session waits for. The real program does; the tests do not.
    notifies: Cell<bool>,
    /// The request the user was told about.
    told: Cell<Told>,
}

impl Shell {
    /// Starts the session that `options` ask for in a new window of
    /// `application`.
    pub fn start(application: &impl IsA<gtk::Application>, options: Options) -> Rc<Self> {
        let (wake, woken) = async_channel::bounded::<()>(1);
        let shell = Rc::new_cyclic(|weak: &Weak<Shell>| {
            let sender = {
                let weak = weak.clone();
                Rc::new(move |action: Action, value: Option<Value>| {
                    if let Some(shell) = weak.upgrade() {
                        shell.act(action, value);
                    }
                })
            };
            let ui = Ui::new(application, sender as Sender);
            // A full channel already says "look again".
            let session = Session::start(options, move || {
                let _ = wake.try_send(());
            });
            Shell {
                ui,
                session: RefCell::new(Some(session)),
                shown: Cell::new(None),
                frame: RefCell::new(None),
                closing: Cell::new(false),
                finished: Cell::new(false),
                waiting: RefCell::new(None),
                kept: RefCell::new(None),
                application: application.clone().upcast::<gtk::Application>().upcast(),
                notifies: Cell::new(false),
                told: Cell::new(Told::default()),
            }
        });
        {
            let weak = Rc::downgrade(&shell);
            glib::spawn_future_local(async move {
                while woken.recv().await.is_ok() {
                    let Some(shell) = weak.upgrade() else {
                        break;
                    };
                    shell.poll();
                }
            });
        }
        {
            let weak = Rc::downgrade(&shell);
            glib::timeout_add_local(TICK, move || {
                let Some(shell) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if shell.is_active() {
                    shell.poll();
                }
                glib::ControlFlow::Continue
            });
        }
        {
            let weak = Rc::downgrade(&shell);
            shell
                .ui
                .window()
                .connect_close_request(move |_| match weak.upgrade() {
                    Some(shell) => shell.close_requested(),
                    None => glib::Propagation::Proceed,
                });
        }
        shell.refresh();
        shell
    }

    /// The window.
    pub fn ui(&self) -> &Rc<Ui> {
        &self.ui
    }

    /// Keeps the effects of the actions (dialogs, links, the clipboard)
    /// instead of carrying them out. For tests, which must not open
    /// anything.
    pub fn keep_effects(&self) {
        *self.kept.borrow_mut() = Some(Vec::new());
    }

    /// The effects kept since the last call.
    pub fn take_effects(&self) -> Vec<Effect> {
        self.kept
            .borrow_mut()
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// The frame that is on the screen.
    pub fn frame(&self) -> Option<Frame> {
        self.frame.borrow().clone()
    }

    /// Whether an operation or a download runs.
    pub fn is_active(&self) -> bool {
        self.session
            .borrow()
            .as_ref()
            .is_some_and(Session::is_active)
    }

    /// Whether an operation on the phone runs.
    pub fn is_busy(&self) -> bool {
        self.session.borrow().as_ref().is_some_and(Session::is_busy)
    }

    /// Takes in what the background threads sent and shows the new frame.
    pub fn poll(self: &Rc<Self>) {
        if let Some(session) = self.session.borrow_mut().as_mut() {
            session.poll();
        }
        self.refresh();
        self.close_when_done();
    }

    /// Puts the frame of the session on the screen when it is not there yet.
    pub fn refresh(&self) {
        let frame = {
            let session = self.session.borrow();
            let Some(session) = session.as_ref() else {
                return;
            };
            if self.shown.get() == Some(session.revision()) {
                return;
            }
            self.shown.set(Some(session.revision()));
            session.frame()
        };
        self.ui.show(&frame);
        self.tell(frame.attention.as_ref());
        *self.frame.borrow_mut() = Some(frame);
    }

    /// Lets the shell tell the user with notifications of the desktop what
    /// the session waits for.
    pub fn notify_user(&self, on: bool) {
        self.notifies.set(on);
    }

    /// Tells the user outside the window what the session waits for: to
    /// restart the phone by hand. Someone who started an unlock and went on
    /// with other work does not look at the page. Each request is one
    /// notification, which is taken away when the request is over.
    fn tell(&self, attention: Option<&Attention>) {
        let mut told = self.told.get();
        let what = told.next(attention);
        self.told.set(told);
        if !self.notifies.get() {
            return;
        }
        match what {
            Tell::Start(attention) => {
                let notification = gio::Notification::new(&attention.title);
                notification.set_body(Some(&attention.text));
                notification.set_priority(gio::NotificationPriority::Urgent);
                self.application
                    .send_notification(Some(NOTIFICATION), &notification);
            }
            Tell::Stop => self.application.withdraw_notification(NOTIFICATION),
            Tell::Keep => {}
        }
    }

    /// Gives the session what the user did, carries out what comes back, and
    /// shows the result.
    pub fn act(self: &Rc<Self>, action: Action, value: Option<Value>) {
        let effects = match self.session.borrow_mut().as_mut() {
            Some(session) => session.act(action, value),
            None => return,
        };
        for effect in effects {
            self.carry_out(effect);
        }
        self.refresh();
    }

    fn carry_out(self: &Rc<Self>, effect: Effect) {
        if let Some(kept) = self.kept.borrow_mut().as_mut() {
            kept.push(effect);
            return;
        }
        let window = self.ui.window();
        match effect {
            Effect::OpenUrl { url } => {
                gtk::UriLauncher::new(&url).launch(
                    Some(window),
                    gio::Cancellable::NONE,
                    move |result| {
                        if let Err(error) = result {
                            eprintln!("The link {url} could not be opened: {error}");
                        }
                    },
                );
            }
            Effect::Copy { text } => window.clipboard().set_text(&text),
            // This window runs the session itself and does not offer to
            // restart it with other rights.
            Effect::UseAdministratorRights => {}
            Effect::Quit => window.close(),
            Effect::PickFile { dialog, then } => self.pick_file(&dialog, then),
        }
    }

    /// Shows the file dialog of the system; the path that it gives goes back
    /// to the session with the action of the button.
    fn pick_file(self: &Rc<Self>, wanted: &FileDialog, then: Action) {
        let dialog = gtk::FileDialog::builder()
            .title(wanted.title.as_str())
            .modal(true)
            .build();
        if !wanted.filters.is_empty() {
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            for each in &wanted.filters {
                let filter = gtk::FileFilter::new();
                filter.set_name(Some(&each.name));
                for extension in &each.extensions {
                    if extension == "*" {
                        filter.add_pattern("*");
                    } else {
                        // Without a dot, and whatever the case.
                        filter.add_suffix(extension);
                    }
                }
                filters.append(&filter);
            }
            dialog.set_filters(Some(&filters));
            if let Some(first) = filters.item(0).and_downcast::<gtk::FileFilter>() {
                dialog.set_default_filter(Some(&first));
            }
        }
        if let Some(name) = &wanted.file_name {
            dialog.set_initial_name(Some(name));
        }
        let weak = Rc::downgrade(self);
        let done = move |result: Result<gio::File, glib::Error>| {
            // The user gave up: nothing is sent.
            let Ok(file) = result else {
                return;
            };
            let Some(path) = file.path().map(PathBuf::into_os_string) else {
                return;
            };
            if let Some(shell) = weak.upgrade() {
                let path = path.to_string_lossy().into_owned();
                shell.act(then.clone(), Some(Value::Path(path)));
            }
        };
        let window = self.ui.window();
        match wanted.mode {
            DialogMode::Open => dialog.open(Some(window), gio::Cancellable::NONE, done),
            DialogMode::Save => dialog.save(Some(window), gio::Cancellable::NONE, done),
            DialogMode::Folder => dialog.select_folder(Some(window), gio::Cancellable::NONE, done),
        }
    }

    // ------------------------------------------------------------------
    // Closing
    // ------------------------------------------------------------------

    /// The user closes the window. While an operation writes to the phone
    /// the window asks first, and when the user insists it stays open until
    /// the operation has ended.
    fn close_requested(self: &Rc<Self>) -> glib::Propagation {
        if self.finished.get() {
            return glib::Propagation::Proceed;
        }
        if self.closing.get() {
            return glib::Propagation::Stop;
        }
        if self.is_busy() {
            self.ask_to_close();
            return glib::Propagation::Stop;
        }
        self.finish_session();
        glib::Propagation::Proceed
    }

    fn ask_to_close(self: &Rc<Self>) {
        let dialog = adw::AlertDialog::new(
            Some("An operation is still running"),
            Some(
                "The phone is being written to. If you close the window now, the program waits \
                 until the operation has ended. Do not unplug the phone.",
            ),
        );
        dialog.add_responses(&[("keep", "Keep Open"), ("wait", "Close When Done")]);
        dialog.set_response_appearance("wait", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("keep"));
        dialog.set_close_response("keep");
        let weak = Rc::downgrade(self);
        dialog.connect_response(None, move |_, response| {
            if response == "wait"
                && let Some(shell) = weak.upgrade()
            {
                shell.wait_for_the_operation();
            }
        });
        dialog.present(Some(self.ui.window()));
    }

    fn wait_for_the_operation(self: &Rc<Self>) {
        self.closing.set(true);
        let spinner = gtk::Spinner::new();
        spinner.set_spinning(true);
        let label = gtk::Label::builder()
            .label(
                "Waiting for the operation to end. The window closes by itself. \
                 Do not unplug the phone.",
            )
            .wrap(true)
            .max_width_chars(36)
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
        content.set_margin_top(24);
        content.set_margin_bottom(24);
        content.set_margin_start(24);
        content.set_margin_end(24);
        content.append(&spinner);
        content.append(&label);
        let dialog = adw::Dialog::builder()
            .can_close(false)
            .child(&content)
            .build();
        dialog.present(Some(self.ui.window()));
        *self.waiting.borrow_mut() = Some(dialog);
        self.close_when_done();
    }

    fn close_when_done(self: &Rc<Self>) {
        if self.closing.get() && !self.is_busy() {
            self.finish_session();
            self.ui.window().close();
        }
    }

    /// Ends the session. An operation that still runs is waited for: the
    /// phone is not left half written.
    fn finish_session(&self) {
        self.finished.set(true);
        let session = self.session.borrow_mut().take();
        if let Some(session) = session {
            if session.is_busy() {
                eprintln!("Waiting for the operation on the phone to end.");
            }
            session.finish();
        }
    }

    // ------------------------------------------------------------------
    // The About dialog
    // ------------------------------------------------------------------

    /// Shows the About dialog, with the credits of the About page.
    pub fn show_about(&self) {
        let mut state = AppState::new(true);
        state.command(Command::Navigate(Screen::About));
        let credits = text::credits(&ui::frame(&state));
        let about = adw::AboutDialog::builder()
            .application_name(if credits.name.is_empty() {
                "Windows Phone Internals"
            } else {
                credits.name.as_str()
            })
            .version(env!("CARGO_PKG_VERSION"))
            .copyright(credits.copyright.as_str())
            .comments(credits.version.as_str())
            .license_type(gtk::License::MitX11)
            .developer_name("Heathcliff74 and contributors")
            .build();
        // Only an icon that `icon_name` found: see there.
        if let Some(icon) = gtk::Window::default_icon_name() {
            about.set_application_icon(&icon);
        }
        if let Some((_, url)) = credits
            .links
            .iter()
            .find(|(name, _)| name.contains("github"))
        {
            about.set_website(url);
            about.set_issue_url(&format!("{url}/issues"));
        }
        if !credits.notes.is_empty() {
            let notes: Vec<&str> = credits.notes.iter().map(String::as_str).collect();
            about.add_acknowledgement_section(Some("Thanks"), &notes);
        }
        let links: Vec<String> = credits
            .links
            .iter()
            .map(|(name, url)| format!("{name} {url}"))
            .collect();
        if !links.is_empty() {
            let links: Vec<&str> = links.iter().map(String::as_str).collect();
            about.add_acknowledgement_section(Some("Links"), &links);
        }
        about.present(Some(self.ui.window()));
    }

    /// Shows or hides the log, as the button in the header does.
    pub fn toggle_log(self: &Rc<Self>) {
        let toggle = self
            .frame
            .borrow()
            .as_ref()
            .map(|frame| frame.log.toggle.action.clone());
        if let Some(action) = toggle {
            self.act(action, None);
        }
    }
}

/// The name of the icon of the program, if this system can draw it. GTK draws
/// a name that the icon theme doesn't know as a broken picture: in the About
/// dialog, and in the title bar on a desktop that shows the icon there (KDE).
///
/// `install.sh` puts the icon into the icon theme. In the unpacked archive it
/// lies next to the program, so its folder is searched when the theme has
/// none. `program` is the path of the program.
pub fn icon_name(theme: &gtk::IconTheme, program: Option<&Path>) -> Option<&'static str> {
    if theme.has_icon(APP_ID) {
        return Some(APP_ID);
    }
    let folder = program?.parent()?;
    if !folder.join(format!("{APP_ID}.svg")).is_file() {
        return None;
    }
    theme.add_search_path(folder);
    Some(APP_ID)
}

/// Runs the program: the application, one window, and the session behind it.
pub fn run(options: Options) -> ExitCode {
    let application = adw::Application::builder()
        .application_id(APP_ID)
        // A demo next to the real program, or two demos, are fine.
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let options = RefCell::new(Some(options));
    let shell: Rc<RefCell<Option<Rc<Shell>>>> = Rc::default();
    application.connect_activate(move |application| {
        if let Some(shell) = shell.borrow().as_ref() {
            shell.ui().window().present();
            return;
        }
        let Some(options) = options.borrow_mut().take() else {
            return;
        };
        // A desktop may take the icon of a window from the window and not
        // from the desktop file: on X11, and KDE for its title bar.
        if let Some(display) = gtk::gdk::Display::default()
            && let Some(icon) = icon_name(
                &gtk::IconTheme::for_display(&display),
                std::env::current_exe().ok().as_deref(),
            )
        {
            gtk::Window::set_default_icon_name(icon);
        }
        let started = Shell::start(application, options);
        started.notify_user(true);
        install_actions(application, &started);
        started.ui().window().present();
        *shell.borrow_mut() = Some(started);
    });
    let code = application.run_with_args(&["wpi-gtk"]);
    ExitCode::from(code.get())
}

/// The actions of the menu and their shortcuts.
fn install_actions(application: &adw::Application, shell: &Rc<Shell>) {
    let quit = gio::SimpleAction::new("quit", None);
    {
        let application = application.downgrade();
        quit.connect_activate(move |_, _| {
            if let Some(application) = application.upgrade() {
                for window in application.windows() {
                    window.close();
                }
            }
        });
    }
    let about = gio::SimpleAction::new("about", None);
    {
        let weak = Rc::downgrade(shell);
        about.connect_activate(move |_, _| {
            if let Some(shell) = weak.upgrade() {
                shell.show_about();
            }
        });
    }
    let log = gio::SimpleAction::new("toggle-log", None);
    {
        let weak = Rc::downgrade(shell);
        log.connect_activate(move |_, _| {
            if let Some(shell) = weak.upgrade() {
                shell.toggle_log();
            }
        });
    }
    application.add_action(&quit);
    application.add_action(&about);
    application.add_action(&log);
    application.set_accels_for_action("app.quit", &["<Control>q"]);
    application.set_accels_for_action("app.toggle-log", &["<Control>l"]);

    let menu = gio::Menu::new();
    let section = gio::Menu::new();
    section.append(Some("Show or Hide the Log"), Some("app.toggle-log"));
    menu.append_section(None, &section);
    let last = gio::Menu::new();
    last.append(Some("About Windows Phone Internals"), Some("app.about"));
    last.append(Some("Quit"), Some("app.quit"));
    menu.append_section(None, &last);
    shell.ui().menu_button().set_menu_model(Some(&menu));
}
