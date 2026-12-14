//! Draws the pages for a novice: Home, Help and the assistants. Every text
//! and every choice comes from [`crate::model::guide`] and
//! [`crate::model::assistant`].

use egui::{RichText, Ui};

use super::screens::{card, title, wrapped};
use super::{Action, tone_color};
use crate::model::assistant::{
    AssistantBody, CheckStep, ConfirmStep, FinishedStep, LineState, Task, WorkingStep,
};
use crate::model::guide::{self, Button, Does, FirmwareLink};
use crate::model::{AppState, AssistantCommand, Command, Term, Tone};

/// Draws a button of the model and turns its click into an action.
pub(super) fn button(ui: &mut Ui, button: &Button, strong: bool, actions: &mut Vec<Action>) {
    let text = if strong {
        RichText::new(button.label.as_str()).strong()
    } else {
        RichText::new(button.label.as_str())
    };
    if ui
        .add_enabled(button.enabled, egui::Button::new(text))
        .clicked()
    {
        actions.push(match &button.does {
            Does::Command(command) => Action::Command(command.clone()),
            Does::Choose(choice) => Action::Pick(*choice),
            Does::CopyLog => Action::CopyLog,
        });
    }
}

/// A small "?" that explains a term when the pointer rests on it.
pub(super) fn term_hint(ui: &mut Ui, term: Term) {
    ui.add(egui::Label::new(RichText::new("(?)").weak()).sense(egui::Sense::hover()))
        .on_hover_text(format!("{}: {}", term.name(), term.explanation()));
}

fn heading_with_term(ui: &mut Ui, text: &str, term: Option<Term>) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(text).strong());
        if let Some(term) = term {
            term_hint(ui, term);
        }
    });
}

fn tone(ui: &Ui, tone: Tone, text: impl Into<String>) -> RichText {
    let text = RichText::new(text.into());
    match tone_color(ui, tone) {
        Some(color) => text.color(color),
        None => text,
    }
}

// ----------------------------------------------------------------------
// Home
// ----------------------------------------------------------------------

/// Home.
pub fn home(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    let page = state.home_page();
    card(ui, |ui| {
        title(ui, page.phone_title);
        wrapped(ui, RichText::new(page.phone.headline.as_str()).strong());
        for line in &page.phone.lines {
            wrapped(ui, line.as_str());
        }
        if !page.phone.help.is_empty() {
            ui.add_space(6.0);
            for line in &page.phone.help {
                ui.horizontal_wrapped(|ui| {
                    ui.label("-");
                    ui.add(egui::Label::new(line.as_str()).wrap());
                });
            }
        }
        if !page.phone.buttons.is_empty() {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for each in &page.phone.buttons {
                    button(ui, each, false, actions);
                }
            });
        }
    });
    title(ui, page.tasks_title);
    for task in &page.tasks {
        card(ui, |ui| {
            heading_with_term(ui, task.title, task.term);
            wrapped(ui, task.explanation);
            ui.add_space(4.0);
            let status = if task.ready {
                tone(ui, Tone::Open, task.status.as_str())
            } else {
                RichText::new(task.status.as_str()).weak()
            };
            wrapped(ui, status);
            ui.add_space(4.0);
            button(ui, &task.button, true, actions);
        });
    }
}

// ----------------------------------------------------------------------
// Help
// ----------------------------------------------------------------------

/// Help.
pub fn help(ui: &mut Ui, actions: &mut Vec<Action>) {
    let page = guide::help_page();
    card(ui, |ui| {
        title(ui, page.title);
        ui.horizontal_wrapped(|ui| {
            for link in &page.links {
                button(ui, link, false, actions);
            }
        });
    });
    card(ui, |ui| {
        title(ui, page.glossary_title);
        for term in &page.terms {
            ui.label(RichText::new(term.name()).strong());
            wrapped(ui, term.explanation());
            ui.add_space(6.0);
        }
    });
}

// ----------------------------------------------------------------------
// The assistants
// ----------------------------------------------------------------------

/// An assistant.
pub fn assistant(ui: &mut Ui, state: &AppState, task: Task, actions: &mut Vec<Action>) {
    let page = state.assistant_page(task);
    card(ui, |ui| {
        title(ui, page.title);
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::Label::new(page.intro).wrap());
            term_hint(ui, page.term);
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            for (index, step) in page.steps.iter().enumerate() {
                if index > 0 {
                    ui.label(RichText::new(">").weak());
                }
                let text = format!("{}. {}", index + 1, step.name);
                let text = if step.current {
                    RichText::new(text).strong().underline()
                } else if step.done {
                    tone(ui, Tone::Open, text)
                } else {
                    RichText::new(text).weak()
                };
                ui.label(text);
            }
        });
        if let Some(advanced) = &page.advanced {
            ui.add_space(4.0);
            button(ui, advanced, false, actions);
        }
    });
    match &page.body {
        AssistantBody::Check(step) => check(ui, step, actions),
        AssistantBody::Confirm(step) => confirm(ui, step, actions),
        AssistantBody::Working(step) => working(ui, step, actions),
        AssistantBody::Finished(step) => finished(ui, step, actions),
    }
}

fn state_text(ui: &Ui, state: LineState, required: bool) -> RichText {
    let text = RichText::new(state.label()).strong();
    match state {
        LineState::Done | LineState::NotNeeded => tone(ui, Tone::Open, state.label()).strong(),
        LineState::Missing if required => tone(ui, Tone::Locked, state.label()).strong(),
        LineState::Missing | LineState::Unknown => text.color(ui.visuals().weak_text_color()),
        LineState::Checking => text,
    }
}

fn check(ui: &mut Ui, step: &CheckStep, actions: &mut Vec<Action>) {
    for line in &step.lines {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if line.state == LineState::Checking {
                    ui.spinner();
                }
                ui.label(state_text(ui, line.state, line.required));
                ui.label(RichText::new(line.title).strong());
                if let Some(term) = line.term {
                    term_hint(ui, term);
                }
            });
            wrapped(ui, line.explanation.as_str());
            if let Some(fraction) = line.fraction {
                ui.add(egui::ProgressBar::new(fraction).show_percentage());
            }
            if let Some(text) = &line.progress_text {
                wrapped(ui, RichText::new(text.as_str()).weak());
            }
            if !line.buttons.is_empty() {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for each in &line.buttons {
                        button(ui, each, false, actions);
                    }
                });
            }
        });
    }
    card(ui, |ui| {
        wrapped(ui, step.summary.as_str());
        ui.add_space(4.0);
        button(ui, &step.next, true, actions);
    });
}

fn numbered(ui: &mut Ui, index: usize, text: &str) {
    ui.horizontal(|ui| {
        ui.add_sized([22.0, 14.0], egui::Label::new(format!("{index}.")));
        ui.add(egui::Label::new(text).wrap());
    });
}

fn bullet(ui: &mut Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add_sized([22.0, 14.0], egui::Label::new("-"));
        ui.add(egui::Label::new(text).wrap());
    });
}

fn confirm(ui: &mut Ui, step: &ConfirmStep, actions: &mut Vec<Action>) {
    card(ui, |ui| {
        ui.label(RichText::new(step.happens_title).strong());
        for (index, text) in step.happens.iter().enumerate() {
            numbered(ui, index + 1, text);
        }
        ui.add_space(6.0);
        wrapped(
            ui,
            RichText::new(step.no_return.as_str()).color(ui.visuals().warn_fg_color),
        );
        if let Some(warning) = &step.warning {
            ui.add_space(4.0);
            wrapped(
                ui,
                RichText::new(warning.as_str())
                    .strong()
                    .color(ui.visuals().warn_fg_color),
            );
        }
        ui.add_space(6.0);
        ui.label(RichText::new(step.way_back_title).strong());
        for text in &step.way_back {
            bullet(ui, text);
        }
        ui.add_space(4.0);
        egui::CollapsingHeader::new(step.details_title)
            .id_salt("confirm details")
            .show(ui, |ui| {
                for text in &step.details {
                    bullet(ui, text);
                }
            });
        ui.add_space(6.0);
        let mut read = step.read;
        if ui.checkbox(&mut read, step.read_label).changed() {
            actions.push(Action::Command(Command::Assistant(
                AssistantCommand::SetRead(read),
            )));
        }
        if let Some(blocked) = step.start_blocked {
            wrapped(ui, RichText::new(blocked).weak());
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            button(ui, &step.start, true, actions);
            button(ui, &step.back, false, actions);
        });
    });
}

fn working(ui: &mut Ui, step: &WorkingStep, actions: &mut Vec<Action>) {
    card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spinner();
            ui.label(RichText::new(step.step_line.as_str()).strong());
        });
        wrapped(ui, step.phase);
        if let Some(said) = &step.said {
            wrapped(ui, RichText::new(said.as_str()).weak());
        }
        if let Some(detail) = &step.detail {
            wrapped(ui, RichText::new(detail.as_str()).weak());
        }
        if let Some(fraction) = step.fraction {
            ui.add(egui::ProgressBar::new(fraction).show_percentage());
        }
        if let Some(now) = &step.do_now {
            ui.add_space(4.0);
            wrapped(
                ui,
                RichText::new(now.as_str())
                    .strong()
                    .color(ui.visuals().warn_fg_color),
            );
        }
        ui.add_space(6.0);
        for rule in &step.rules {
            bullet(ui, rule);
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            button(ui, &step.log, false, actions);
            if let Some(cancel) = &step.cancel {
                button(ui, cancel, false, actions);
            }
        });
    });
}

fn finished(ui: &mut Ui, step: &FinishedStep, actions: &mut Vec<Action>) {
    card(ui, |ui| {
        let headline = if step.success {
            tone(ui, Tone::Open, step.headline)
        } else {
            tone(ui, Tone::Locked, step.headline)
        };
        ui.label(headline.size(18.0).strong());
        ui.add_space(4.0);
        for line in &step.said {
            wrapped(ui, RichText::new(line.as_str()).weak());
        }
        if let Some(changed) = &step.changed {
            ui.add_space(4.0);
            wrapped(ui, RichText::new(changed.as_str()).strong());
        }
        ui.add_space(6.0);
        ui.label(RichText::new(step.phone_title).strong());
        for line in &step.phone_now {
            wrapped(ui, line.as_str());
        }
        ui.add_space(6.0);
        ui.label(RichText::new(step.next_title).strong());
        for (index, text) in step.next.iter().enumerate() {
            numbered(ui, index + 1, text);
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            for (index, each) in step.buttons.iter().enumerate() {
                button(ui, each, index == 0 && step.success, actions);
            }
        });
    });
}

// ----------------------------------------------------------------------
// The links of the Advanced unlock pages
// ----------------------------------------------------------------------

/// A link to LumiaDB under a file field, with what its download says.
pub(super) fn firmware_link(ui: &mut Ui, link: &FirmwareLink, actions: &mut Vec<Action>) {
    let clicked = ui
        .add_enabled(
            link.button.enabled,
            egui::Link::new(link.button.label.as_str()),
        )
        .clicked();
    if clicked && let Does::Command(command) = &link.button.does {
        actions.push(Action::Command(command.clone()));
    }
    if let Some(fraction) = link.fraction {
        ui.add(egui::ProgressBar::new(fraction).show_percentage());
    }
    if let Some(status) = &link.status {
        wrapped(ui, RichText::new(status.as_str()).weak());
    }
}
