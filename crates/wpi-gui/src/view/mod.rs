//! Draws the [`AppState`] with egui.
//!
//! The view decides nothing: it draws the state as it is and turns what the
//! user does into [`Action`]s. Most actions are [`Command`]s for the model;
//! the others need the operating system (file dialogs, the browser) or the
//! window, and are carried out by [`crate::app`].

mod doc;
mod guide;
mod pages;
mod screens;

use egui::{Color32, RichText, Ui};

use crate::content;
use crate::model::guide::navigation as nav_groups;
use crate::model::{
    Activity, AppState, Command, Connection, FileChoice, Severity, Stage, Task, UiMode,
};

/// Something the user did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// A command for the model.
    Command(Command),
    /// Choose the FFU image to flash.
    PickFlashImage,
    /// Choose the FFU image to dump.
    PickDumpImage,
    /// Choose the folder to dump to.
    PickDumpFolder,
    /// Choose the file to save the partition table to.
    PickBackupFile,
    /// Choose the folder to save the logs of the phone to.
    PickLogsFolder,
    /// Choose a file or folder that a page asks for.
    Pick(FileChoice),
    /// Open a web page.
    OpenUrl(&'static str),
    /// Show the disclaimer again. The view handles this itself.
    ShowDisclaimer,
    /// Copy the whole log to the clipboard. The view handles this itself.
    CopyLog,
    /// Close the program.
    Exit,
}

/// What only the view keeps: things that are not the state of the program.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ViewState {
    /// Whether the disclaimer is shown again, from the link on Getting started.
    pub show_disclaimer: bool,
    /// Whether the program runs on the simulated phone.
    pub demo: bool,
}

/// The width below which the navigation moves to a list at the top.
const NARROW: f32 = 720.0;

/// Colours of the original for flags that are on and off.
pub(crate) fn tone_color(ui: &Ui, tone: crate::model::Tone) -> Option<Color32> {
    use crate::model::Tone;
    let dark = ui.visuals().dark_mode;
    match tone {
        Tone::Plain => None,
        Tone::Open => Some(if dark {
            Color32::from_rgb(0x6C, 0xD0, 0x6C)
        } else {
            Color32::from_rgb(0x1E, 0x7D, 0x22)
        }),
        Tone::Locked => Some(if dark {
            Color32::from_rgb(0xF0, 0x70, 0x6A)
        } else {
            Color32::from_rgb(0xB7, 0x1C, 0x1C)
        }),
        Tone::Missing => Some(ui.visuals().weak_text_color()),
    }
}

/// Draws everything and returns what the user did.
pub fn show(ui: &mut Ui, state: &AppState, view: &mut ViewState) -> Vec<Action> {
    let mut actions = Vec::new();

    if !state.disclaimer_accepted || view.show_disclaimer {
        disclaimer(ui, state, view, &mut actions);
        return actions;
    }

    let narrow = ui.available_width() < NARROW;

    egui::Panel::top("header").show(ui, |ui| header(ui, state, view, narrow, &mut actions));

    if state.preferences.show_log {
        egui::Panel::bottom("log")
            .resizable(true)
            .default_size(150.0)
            .min_size(60.0)
            .show(ui, |ui| log(ui, state, &mut actions));
    }

    if !narrow {
        egui::Panel::left("navigation")
            .resizable(false)
            .exact_size(190.0)
            .show(ui, |ui| navigation(ui, state, &mut actions));
    }

    egui::CentralPanel::default_margins().show(ui, |ui| {
        activity(ui, state, &mut actions);
        egui::ScrollArea::vertical()
            .id_salt("screen")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(900.0));
                screens::show(ui, state, &mut actions);
            });
    });

    flash_confirmation(ui, state, &mut actions);
    confirmation(ui, state, &mut actions);
    result(ui, state, &mut actions);
    actions.retain(|action| match action {
        Action::ShowDisclaimer => {
            view.show_disclaimer = true;
            false
        }
        Action::CopyLog => {
            ui.ctx().copy_text(state.log_text());
            false
        }
        _ => true,
    });
    actions
}

/// Whether the page shows an assistant whose operation runs: it shows the
/// progress itself.
fn assistant_works(state: &AppState) -> bool {
    Task::of(state.screen) == Some(state.assistant.task) && state.assistant.stage == Stage::Working
}

fn disclaimer(ui: &mut Ui, state: &AppState, view: &mut ViewState, actions: &mut Vec<Action>) {
    egui::CentralPanel::default_margins().show(ui, |ui| {
        egui::ScrollArea::vertical()
            .id_salt("disclaimer")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(760.0));
                doc::card(ui, content::DISCLAIMER, actions);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let label = if state.disclaimer_accepted {
                        "Close"
                    } else {
                        "Continue"
                    };
                    let continued = ui.button(label);
                    focus_if_nothing_is(ui, &continued);
                    if continued.clicked() {
                        view.show_disclaimer = false;
                        actions.push(Action::Command(Command::AcceptDisclaimer));
                    }
                    if !state.disclaimer_accepted && ui.button("Exit").clicked() {
                        actions.push(Action::Exit);
                    }
                });
            });
    });
}

fn header(
    ui: &mut Ui,
    state: &AppState,
    view: &mut ViewState,
    narrow: bool,
    actions: &mut Vec<Action>,
) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Windows Phone Internals").strong().size(16.0));
        if view.demo {
            ui.label(
                RichText::new("DEMO: simulated phone")
                    .color(ui.visuals().warn_fg_color)
                    .strong(),
            );
        }
        if !narrow {
            ui.separator();
            phone_line(ui, state);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                log_toggle(ui, state, actions);
                mode_switch(ui, state, actions);
            });
        }
    });
    if narrow {
        ui.horizontal_wrapped(|ui| phone_line(ui, state));
        ui.horizontal_wrapped(|ui| {
            mode_switch(ui, state, actions);
            log_toggle(ui, state, actions);
        });
    }
    if let Some(error) = &state.bus_error {
        ui.colored_label(
            ui.visuals().error_fg_color,
            format!("The list of USB devices cannot be read: {error}"),
        );
    }
    if state.devices.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            ui.label("Phone:");
            let current = match &state.connection {
                Connection::Connected { device, .. } | Connection::Failed { device, .. } => {
                    Some(device.socket.clone())
                }
                _ => None,
            };
            for device in &state.devices {
                let selected = current.as_deref() == Some(device.socket.as_str());
                let text = format!("{} (socket {})", device.describe(), device.socket);
                let clicked = ui
                    .add_enabled(state.can_start(), egui::Button::selectable(selected, text))
                    .clicked();
                if clicked && !selected {
                    actions.push(Action::Command(Command::UsePhone(device.socket.clone())));
                }
            }
        });
    }
    if narrow {
        ui.horizontal(|ui| {
            let label = ui.label("Page:");
            let mode = state.preferences.mode;
            let shown =
                crate::model::guide::nav_label(mode, state.screen).unwrap_or(state.screen.title());
            egui::ComboBox::from_id_salt("page")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    for group in nav_groups(mode) {
                        if let Some(title) = group.title {
                            ui.label(RichText::new(title).weak());
                        }
                        for entry in group.entries {
                            if ui
                                .selectable_label(state.screen == entry.screen, entry.label)
                                .clicked()
                            {
                                actions.push(Action::Command(Command::Navigate(entry.screen)));
                            }
                        }
                    }
                })
                .response
                .labelled_by(label.id);
        });
    }
    ui.add_space(2.0);
}

fn mode_switch(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    // Drawn right to left in the wide header, so the order is turned there.
    let mut modes = UiMode::ALL.to_vec();
    if ui.layout().main_dir() == egui::Direction::RightToLeft {
        modes.reverse();
    }
    for mode in modes {
        let selected = state.preferences.mode == mode;
        let clicked = ui
            .add(egui::Button::selectable(selected, mode.title()))
            .on_hover_text(mode.explanation())
            .clicked();
        if clicked && !selected {
            actions.push(Action::Command(Command::SetMode(mode)));
        }
    }
}

fn phone_line(ui: &mut Ui, state: &AppState) {
    if state.is_busy() {
        ui.spinner();
    }
    let response = ui.label(state.phone_summary());
    if let Connection::Connected { device, .. } = &state.connection {
        response.on_hover_text(device.describe());
    }
}

fn log_toggle(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    let (text, show) = if state.preferences.show_log {
        ("Hide log", false)
    } else {
        ("Show log", true)
    };
    if ui.button(text).clicked() {
        actions.push(Action::Command(Command::SetShowLog(show)));
    }
}

fn navigation(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    egui::ScrollArea::vertical()
        .id_salt("navigation")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(6.0);
            // Full-width entries with their text on the left, like a list.
            ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                for group in navigation_of(state) {
                    if let Some(title) = group.title {
                        ui.label(RichText::new(title).strong());
                    }
                    for entry in group.entries {
                        // An assistant is part of its task in the list.
                        let selected = state.screen == entry.screen;
                        let response = ui.add(
                            egui::Button::selectable(selected, entry.label)
                                .min_size(egui::vec2(0.0, 24.0)),
                        );
                        if response.clicked() {
                            actions.push(Action::Command(Command::Navigate(entry.screen)));
                        }
                    }
                    ui.add_space(8.0);
                }
            });
        });
}

fn navigation_of(state: &AppState) -> Vec<crate::model::NavGroup> {
    nav_groups(state.preferences.mode)
}

fn activity(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    let Activity::Busy(busy) = &state.activity else {
        return;
    };
    if assistant_works(state) {
        return;
    }
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new(&busy.title).strong());
        });
        if let Some(step) = &busy.step {
            ui.label(step);
        }
        if let Some(detail) = &busy.detail {
            ui.label(RichText::new(detail).weak());
        }
        if let Some(reset) = &busy.manual_reset {
            ui.add(
                egui::Label::new(
                    RichText::new(reset)
                        .strong()
                        .color(ui.visuals().warn_fg_color),
                )
                .wrap(),
            );
        }
        if let Some(fraction) = busy.fraction() {
            ui.add(egui::ProgressBar::new(fraction).show_percentage());
        }
        ui.label(
            RichText::new(
                "Do not unplug the phone while this runs. The other pages can be looked at \
                 meanwhile.",
            )
            .weak(),
        );
        if busy.cancellable {
            let text = if busy.cancelling {
                "Cancelling..."
            } else {
                "Cancel"
            };
            if ui
                .add_enabled(!busy.cancelling, egui::Button::new(text))
                .clicked()
            {
                actions.push(Action::Command(Command::CancelOperation));
            }
        }
    });
    ui.add_space(6.0);
}

fn flash_confirmation(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    if !state.flash.confirming {
        return;
    }
    let modal = egui::Modal::new(egui::Id::unique("confirm flash")).show(ui.ctx(), |ui| {
        ui.set_max_width(420.0);
        ui.heading("Flash original FFU");
        ui.label(
            "When you flash an original FFU, the phone will be restored to its original \
             configuration. All unlocks, apps and data will be removed from the phone!",
        );
        if let Some(path) = state.flash.image.path() {
            ui.label(RichText::new(path.display().to_string()).monospace());
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Flash FFU image").clicked() {
                actions.push(Action::Command(Command::ConfirmFlash));
            }
            let cancel = ui.button("Cancel");
            if cancel.clicked() {
                actions.push(Action::Command(Command::CancelFlash));
            }
        });
    });
    if modal.should_close() {
        actions.push(Action::Command(Command::CancelFlash));
    }
}

fn confirmation(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    let Some(question) = &state.confirmation else {
        return;
    };
    let modal = egui::Modal::new(egui::Id::unique("confirm operation")).show(ui.ctx(), |ui| {
        ui.set_max_width(520.0);
        ui.heading(&question.title);
        ui.add_space(4.0);
        for line in &question.lines {
            ui.horizontal_wrapped(|ui| {
                ui.label("•");
                ui.add(egui::Label::new(line.as_str()).wrap());
            });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(question.button.as_str()).clicked() {
                actions.push(Action::Command(Command::Confirm));
            }
            if ui.button("Cancel").clicked() {
                actions.push(Action::Command(Command::Decline));
            }
        });
    });
    if modal.should_close() {
        actions.push(Action::Command(Command::Decline));
    }
}

fn result(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    let Activity::Done(outcome) = &state.activity else {
        return;
    };
    let modal = egui::Modal::new(egui::Id::unique("result")).show(ui.ctx(), |ui| {
        ui.set_max_width(460.0);
        let color = if outcome.success {
            tone_color(ui, crate::model::Tone::Open)
        } else {
            tone_color(ui, crate::model::Tone::Locked)
        };
        let mut headline = RichText::new(&outcome.message).heading();
        if let Some(color) = color {
            headline = headline.color(color);
        }
        ui.label(headline);
        if let Some(detail) = &outcome.detail {
            ui.label(detail);
        }
        ui.add_space(8.0);
        let ok = ui.button("OK");
        focus_if_nothing_is(ui, &ok);
        if ok.clicked() {
            actions.push(Action::Command(Command::DismissResult));
        }
    });
    if modal.should_close() {
        actions.push(Action::Command(Command::DismissResult));
    }
}

fn log(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Log").strong());
        if ui.small_button("Clear").clicked() {
            actions.push(Action::Command(Command::ClearLog));
        }
        if ui
            .small_button("Copy")
            .on_hover_text("Copy the whole log to the clipboard")
            .clicked()
        {
            actions.push(Action::CopyLog);
        }
    });
    egui::ScrollArea::vertical()
        .id_salt("log lines")
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            for line in &state.log {
                let mut text = RichText::new(format!("{}  {}", line.time(), line.text)).monospace();
                text = match line.severity {
                    Severity::Info => text,
                    Severity::Warning => text.color(ui.visuals().warn_fg_color),
                    Severity::Error => text.color(ui.visuals().error_fg_color),
                };
                ui.add(egui::Label::new(text).wrap());
            }
        });
}

/// Puts the keyboard focus on a button when nothing else has it, so that a
/// keyboard user lands on the answer of a question and can still move on
/// with Tab.
fn focus_if_nothing_is(ui: &Ui, response: &egui::Response) {
    if ui.memory(|memory| memory.focused().is_none()) {
        response.request_focus();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::model::LogLine;

    #[test]
    fn the_copied_log_has_the_time_and_text_of_every_line() {
        let mut state = AppState::new(true);
        state.log = vec![
            LogLine {
                at: Duration::from_secs(5),
                severity: Severity::Info,
                text: "Connected device: Lumia".to_owned(),
            },
            LogLine {
                at: Duration::from_secs(75),
                severity: Severity::Error,
                text: "the answer of the phone is not JSON".to_owned(),
            },
        ];
        assert_eq!(
            state.log_text(),
            "00:05  Connected device: Lumia\n01:15  the answer of the phone is not JSON\n"
        );
    }
}
