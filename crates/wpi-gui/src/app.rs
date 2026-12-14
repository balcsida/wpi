//! The window: a [`Session`] of `wpi-app`, drawn by the [`view`].
//!
//! Each frame the app lets the session take in what the background threads
//! sent, draws its [`Frame`], and gives back what the user did. What only a
//! window can do comes back as [`Effect`]s: file dialogs, links, the
//! clipboard and the end of the program. Nothing here waits for the phone,
//! except the end of the program, which lets a running operation end.

use std::path::PathBuf;

use wpi_app::ui::{Action, DialogMode, Effect, FileDialog, Frame, Tell, Told, Value};
use wpi_app::{Options, Session};

use crate::view;

/// Where the acceptance of the disclaimer is stored.
const DISCLAIMER_KEY: &str = "disclaimer accepted";

/// The program in its window.
pub struct App {
    /// `None` only after the end of the program.
    session: Option<Session>,
    /// The frame of `revision`, kept so that it is not copied every time
    /// the window is drawn.
    frame: Frame,
    revision: u64,
    /// The request to the user that the window asked for attention for.
    told: Told,
}

impl App {
    /// Starts the session that `options` ask for. The acceptance of the
    /// disclaimer comes from the storage of the window as well, where
    /// earlier versions kept it.
    pub fn new(context: &eframe::CreationContext<'_>, mut options: Options) -> Self {
        options.disclaimer_accepted |= context
            .storage
            .and_then(|storage| eframe::get_value::<bool>(storage, DISCLAIMER_KEY))
            .unwrap_or(false);
        let egui_context = context.egui_ctx.clone();
        // The background threads wake the window when they have news.
        let session = Session::start(options, move || egui_context.request_repaint());
        App {
            frame: session.frame(),
            revision: session.revision(),
            session: Some(session),
            told: Told::default(),
        }
    }

    /// Gives the session what the user did, and carries out what comes
    /// back. A file dialog comes back with one more action, which is why
    /// this goes round until nothing is left.
    fn act(&mut self, ctx: &egui::Context, action: Action, value: Option<Value>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let mut todo = vec![(action, value)];
        while let Some((action, value)) = todo.pop() {
            for effect in session.act(action, value) {
                match effect {
                    Effect::OpenUrl { url } => ctx.open_url(egui::OpenUrl::new_tab(url)),
                    Effect::PickFile { dialog, then } => {
                        if let Some(path) = pick(&dialog) {
                            let path = path.to_string_lossy().into_owned();
                            todo.push((then, Some(Value::Path(path))));
                        }
                    }
                    Effect::Copy { text } => ctx.copy_text(text),
                    // This window runs the session itself and does not offer
                    // to restart it with other rights.
                    Effect::UseAdministratorRights => {}
                    Effect::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                }
            }
        }
    }
}

/// Shows the file dialog that the frame asks for.
fn pick(wanted: &FileDialog) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().set_title(wanted.title.as_str());
    for filter in &wanted.filters {
        dialog = dialog.add_filter(filter.name.as_str(), &filter.extensions);
    }
    if let Some(name) = &wanted.file_name {
        dialog = dialog.set_file_name(name.as_str());
    }
    match wanted.mode {
        DialogMode::Open => dialog.pick_file(),
        DialogMode::Save => dialog.save_file(),
        DialogMode::Folder => dialog.pick_folder(),
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(session) = &mut self.session {
            session.poll();
            if session.revision() != self.revision {
                self.frame = session.frame();
                self.revision = session.revision();
            }
        }
        // The phone has to be restarted by hand: the button in the taskbar
        // flashes, or the icon in the Dock jumps, until the window is looked
        // at. This window has no notification of the system.
        let attention = match self.told.next(self.frame.attention.as_ref()) {
            Tell::Start(_) => Some(egui::UserAttentionType::Critical),
            Tell::Stop => Some(egui::UserAttentionType::Reset),
            Tell::Keep => None,
        };
        if let Some(attention) = attention {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(attention));
        }
        for done in view::show(ui, &self.frame) {
            self.act(&ctx, done.action, done.value);
        }
        if let Some(session) = &self.session {
            if session.revision() != self.revision {
                // What the user did shows in the next frame, at once.
                ctx.request_repaint();
            } else if session.is_active() {
                // The spinner and the progress bars move on their own.
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if let Some(session) = &self.session {
            eframe::set_value(
                storage,
                DISCLAIMER_KEY,
                &session.state().disclaimer_accepted,
            );
        }
    }

    fn on_exit(&mut self) {
        if let Some(session) = self.session.take() {
            if session.is_busy() {
                eprintln!("Waiting for the operation on the phone to end.");
            }
            // An operation that writes to the phone is not cut off.
            session.finish();
        }
    }
}
