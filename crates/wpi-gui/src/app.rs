//! The window: joins the [model](crate::model), the [view](crate::view)
//! and the operating system.
//!
//! Each frame the app takes the events of the phone thread into the
//! [`AppState`], draws it, and carries out what the user did: commands go
//! to the state, requests from the state go to the phone thread, and file
//! dialogs and links go to the operating system. Nothing here waits for the
//! phone.

use std::time::Instant;

use wpi_core::Bus;

use crate::model::{
    AppState, Command, DialogKind, Environment, FileChoice, PreferencesFile, Worker,
};
use crate::view::{self, Action, ViewState};

/// Where the acceptance of the disclaimer is stored.
const DISCLAIMER_KEY: &str = "disclaimer accepted";

/// The program in its window.
pub struct App<B: Bus> {
    state: AppState,
    view: ViewState,
    worker: Option<Worker<B>>,
    started: Instant,
    preferences: PreferencesFile,
}

impl<B: Bus + Send + 'static> App<B> {
    /// Starts the phone thread on `bus`, with the disks and the settings of
    /// `environment`. `demo` puts a mark in the header. Simple or Advanced
    /// comes from `preferences`, and goes back there when it changes.
    pub fn new(
        context: &eframe::CreationContext<'_>,
        bus: B,
        environment: Environment,
        demo: bool,
        preferences: PreferencesFile,
    ) -> Self {
        let accepted = context
            .storage
            .and_then(|storage| eframe::get_value::<bool>(storage, DISCLAIMER_KEY))
            .unwrap_or(false);
        let egui_context = context.egui_ctx.clone();
        // The phone thread wakes the window when it has news.
        let worker = Worker::spawn_with(bus, environment, move || egui_context.request_repaint());
        App {
            state: AppState::with_preferences(accepted, preferences.load()),
            view: ViewState {
                demo,
                ..ViewState::default()
            },
            worker: Some(worker),
            started: Instant::now(),
            preferences,
        }
    }

    /// Sends what the state asks for after events, and keeps changed
    /// preferences.
    fn follow_up(&mut self) {
        for request in self.state.take_requests() {
            if let Some(worker) = &self.worker {
                worker.send(request);
            }
        }
        if let Some(preferences) = self.state.take_preferences_change()
            && let Err(error) = self.preferences.save(preferences)
        {
            // The choice still holds for this run.
            self.state.note(
                crate::model::Severity::Warning,
                format!("The choice of Simple or Advanced could not be saved: {error}"),
            );
        }
    }

    fn act(&mut self, ctx: &egui::Context, action: Action) {
        let command = match action {
            Action::Command(command) => Some(command),
            Action::PickFlashImage => ffu_dialog().pick_file().map(Command::ChooseFlashImage),
            Action::PickDumpImage => ffu_dialog().pick_file().map(Command::ChooseDumpImage),
            Action::PickDumpFolder => rfd::FileDialog::new()
                .set_title("Select the target folder")
                .pick_folder()
                .map(Command::ChooseDumpFolder),
            Action::PickBackupFile => rfd::FileDialog::new()
                .set_title("Select the target-file for the partition table")
                .add_filter("XML partition list", &["xml"])
                .set_file_name("Partitions.xml")
                .save_file()
                .map(Command::ChooseBackupFile),
            Action::PickLogsFolder => rfd::FileDialog::new()
                .set_title("Select the folder for the device logs")
                .pick_folder()
                .map(Command::SaveDeviceLogs),
            Action::Pick(choice) => pick(choice).map(|path| Command::Page(choice.command(path))),
            Action::OpenUrl(url) => {
                ctx.open_url(egui::OpenUrl::new_tab(url));
                None
            }
            Action::ShowDisclaimer => {
                self.view.show_disclaimer = true;
                None
            }
            Action::CopyLog => {
                ctx.copy_text(self.state.log_text());
                None
            }
            Action::Exit => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                None
            }
        };
        if let Some(command) = command
            && let Some(request) = self.state.command(command)
            && let Some(worker) = &self.worker
        {
            worker.send(request);
        }
    }
}

/// Shows the file dialog that a page asks for.
fn pick(choice: FileChoice) -> Option<std::path::PathBuf> {
    let wanted = choice.dialog();
    let mut dialog = rfd::FileDialog::new().set_title(wanted.title);
    if let Some((name, extensions)) = wanted.filter {
        dialog = dialog.add_filter(name, extensions);
    }
    match wanted.kind {
        DialogKind::Open => dialog.add_filter("All files", &["*"]).pick_file(),
        DialogKind::Save(name) => dialog.set_file_name(name).save_file(),
        DialogKind::Folder => dialog.pick_folder(),
    }
}

fn ffu_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new()
        .set_title("Select the FFU-file")
        .add_filter("FFU image", &["ffu"])
        .add_filter("All files", &["*"])
}

impl<B: Bus + Send + 'static> eframe::App for App<B> {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.state.now = self.started.elapsed();
        if let Some(worker) = &self.worker {
            for event in worker.events() {
                self.state.apply(event);
            }
        }
        let ctx = ui.ctx().clone();
        self.follow_up();
        for action in view::show(ui, &self.state, &mut self.view) {
            self.act(&ctx, action);
        }
        self.follow_up();
        if self.state.is_busy() || self.state.lumiadb.is_active() {
            // The spinner and the progress bars move on their own.
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, DISCLAIMER_KEY, &self.state.disclaimer_accepted);
    }
}
