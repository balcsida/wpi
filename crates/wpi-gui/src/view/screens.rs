//! The pages of the program.

use egui::{RichText, Ui};

use super::{Action, doc, guide, pages, tone_color};
use crate::content;
use crate::model::ffu::human_size;
use crate::model::info::mode_title;
use crate::model::state::CONNECT_FIRST;
use crate::model::{
    AppState, Command, Connection, FfuChoice, FfuSummary, Fit, Screen, Section, Target, Task,
};

/// Draws the page of the screen that is chosen.
pub fn show(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    match state.screen {
        Screen::Home => guide::home(ui, state, actions),
        Screen::Help => guide::help(ui, actions),
        Screen::UnlockAssistant => guide::assistant(ui, state, Task::Unlock, actions),
        Screen::RestoreAssistant => guide::assistant(ui, state, Task::Restore, actions),
        Screen::GettingStarted => doc::cards(ui, content::GETTING_STARTED, actions),
        Screen::About => about(ui, actions),
        Screen::Info => info(ui, state, actions),
        Screen::ManualMode => manual_mode(ui, state, actions),
        Screen::Flash => flash(ui, state, actions),
        Screen::Dump => dump(ui, state, actions),
        Screen::Backup => backup(ui, state, actions),
        Screen::UnlockBootloader => pages::unlock_bootloader(ui, state, actions),
        Screen::RestoreBootloader => pages::restore_bootloader(ui, state, actions),
        Screen::EnableRootAccess => pages::enable_root_access(ui, state, actions),
        Screen::DisableRootAccess => pages::disable_root_access(ui, state, actions),
        Screen::Download => pages::download(ui, state, actions),
    }
}

fn command(actions: &mut Vec<Action>, command: Command) {
    actions.push(Action::Command(command));
}

pub(super) fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let inner = egui::Frame::group(ui.style())
        .inner_margin(14.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner;
    ui.add_space(10.0);
    inner
}

pub(super) fn title(ui: &mut Ui, text: &str) {
    let color = if ui.visuals().dark_mode {
        egui::Color32::from_rgb(0x8F, 0xA8, 0xF0)
    } else {
        egui::Color32::from_rgb(0x37, 0x53, 0xA6)
    };
    ui.label(RichText::new(text).size(20.0).strong().color(color));
    ui.add_space(6.0);
}

pub(super) fn wrapped(ui: &mut Ui, text: impl Into<egui::WidgetText>) {
    ui.add(egui::Label::new(text).wrap());
}

fn about(ui: &mut Ui, actions: &mut Vec<Action>) {
    card(ui, |ui| {
        doc::blocks_of(ui, &content::ABOUT[..1], actions);
        ui.label(content::version());
        ui.add_space(8.0);
        doc::blocks_of(ui, &content::ABOUT[1..], actions);
    });
}

// ----------------------------------------------------------------------
// Phone → Info
// ----------------------------------------------------------------------

fn no_phone(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    match &state.connection {
        Connection::NoPhone => card(ui, |ui| {
            title(ui, "No phone connected");
            wrapped(
                ui,
                "Connect your Lumia with a USB cable. It is found by itself in every mode this \
                 tool knows, and this page shows what it tells about itself.",
            );
        }),
        Connection::Choose => card(ui, |ui| {
            title(ui, "Several phones are connected");
            wrapped(
                ui,
                "Windows Phone Internals works with one phone at a time. Choose the one to work \
                 with:",
            );
            ui.add_space(6.0);
            for device in &state.devices {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(state.can_start(), egui::Button::new("Use this phone"))
                        .clicked()
                    {
                        command(actions, Command::UsePhone(device.socket.clone()));
                    }
                    ui.label(format!("{} (socket {})", device.describe(), device.socket));
                });
            }
        }),
        Connection::Failed { device, error } => card(ui, |ui| {
            title(ui, "The phone could not be opened");
            wrapped(ui, device.describe());
            wrapped(
                ui,
                RichText::new(error.as_str()).color(ui.visuals().error_fg_color),
            );
            ui.add_space(6.0);
            if ui
                .add_enabled(state.can_start(), egui::Button::new("Try again"))
                .clicked()
            {
                command(actions, Command::Refresh);
            }
        }),
        Connection::Connected { .. } => {}
    }
}

fn info(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    let Connection::Connected { mode, .. } = &state.connection else {
        no_phone(ui, state, actions);
        return;
    };
    let Some(page) = &state.info else {
        card(ui, |ui| {
            title(ui, mode_title(*mode));
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading the phone...");
            });
        });
        return;
    };
    if let Some(reason) = &page.incomplete {
        card(ui, |ui| {
            wrapped(
                ui,
                RichText::new(format!(
                    "The phone stopped answering while its info was read, so this page is not \
                     complete: {reason}"
                ))
                .color(ui.visuals().warn_fg_color),
            );
        });
    }
    for section in &page.sections {
        info_section(ui, section);
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(state.can_start(), egui::Button::new("Read again"))
            .clicked()
        {
            command(actions, Command::Refresh);
        }
        if !page.log_files.is_empty()
            && ui
                .add_enabled(state.can_start(), egui::Button::new("Save device logs..."))
                .clicked()
        {
            actions.push(Action::PickLogsFolder);
        }
    });
}

fn info_section(ui: &mut Ui, section: &Section) {
    card(ui, |ui| {
        title(ui, &section.title);
        for line in &section.intro {
            wrapped(ui, line.as_str());
            ui.add_space(4.0);
        }
        if !section.rows.is_empty() {
            egui::Grid::new(("info", section.title.as_str()))
                .num_columns(2)
                .spacing([24.0, 4.0])
                .striped(true)
                .show(ui, |ui| {
                    for row in &section.rows {
                        ui.label(&row.label);
                        let mut value = RichText::new(&row.value);
                        if let Some(color) = tone_color(ui, row.tone) {
                            value = value.color(color);
                        }
                        ui.add(egui::Label::new(value).wrap().selectable(true));
                        ui.end_row();
                    }
                });
        }
        for line in &section.notes {
            ui.add_space(4.0);
            wrapped(ui, RichText::new(line.as_str()).weak());
        }
    });
}

// ----------------------------------------------------------------------
// Phone → Manual mode
// ----------------------------------------------------------------------

fn manual_mode(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    let (Connection::Connected { mode, .. }, Some(screen)) =
        (&state.connection, state.mode_screen())
    else {
        no_phone(ui, state, actions);
        return;
    };
    card(ui, |ui| {
        title(ui, "Manual mode");
        wrapped(ui, format!("The phone is in {} mode.", mode_title(*mode)));
        if let Some(text) = screen.no_choices {
            ui.add_space(6.0);
            wrapped(ui, text);
        }
    });
    for choice in &screen.choices {
        card(ui, |ui| {
            let button = egui::Button::new(RichText::new(choice.title).strong());
            if ui.add_enabled(state.can_start(), button).clicked() {
                command(actions, Command::Switch(choice.target));
            }
            ui.add_space(4.0);
            wrapped(ui, choice.description.as_str());
        });
    }
    let offers_label = screen
        .choices
        .iter()
        .any(|choice| choice.target == Target::Mode(wpi_core::Mode::Label));
    if offers_label {
        pages::test_mode_package(ui, state, actions);
    }
    if !screen.warnings.is_empty() {
        card(ui, |ui| {
            for (label, text) in &screen.warnings {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(*label)
                            .strong()
                            .color(ui.visuals().error_fg_color),
                    );
                    ui.label(*text);
                });
                ui.add_space(4.0);
            }
        });
    }
}

// ----------------------------------------------------------------------
// Platform → Flash, Dump, Backup
// ----------------------------------------------------------------------

fn ffu_summary(ui: &mut Ui, choice: &FfuChoice) {
    match choice {
        FfuChoice::None => {}
        FfuChoice::Reading(path) => {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(format!("Reading {}...", path.display()));
            });
        }
        FfuChoice::Failed { path, error } => {
            wrapped(ui, RichText::new(path.display().to_string()).monospace());
            wrapped(
                ui,
                RichText::new(error.as_str()).color(ui.visuals().error_fg_color),
            );
        }
        FfuChoice::Read(summary) => summary_grid(ui, summary),
    }
}

fn summary_grid(ui: &mut Ui, summary: &FfuSummary) {
    egui::Grid::new(("ffu", summary.path.display().to_string()))
        .num_columns(2)
        .spacing([24.0, 4.0])
        .show(ui, |ui| {
            ui.label("File");
            ui.add(egui::Label::new(summary.path.display().to_string()).wrap());
            ui.end_row();
            ui.label("Platform");
            ui.label(&summary.platform_id);
            ui.end_row();
            ui.label("Firmware version");
            ui.label(summary.firmware.as_deref().unwrap_or("Not in the image"));
            ui.end_row();
            ui.label("OS version");
            ui.label(summary.os_version.as_deref().unwrap_or("Not found"));
            ui.end_row();
            ui.label("Size");
            ui.label(human_size(summary.size));
            ui.end_row();
            ui.label("Partitions");
            ui.label(format!(
                "{} in the image, {} in the partition table",
                summary
                    .partitions
                    .iter()
                    .filter(|partition| partition.present)
                    .count(),
                summary.partitions.len()
            ));
            ui.end_row();
        });
    if summary.partial {
        wrapped(
            ui,
            RichText::new("This image was only downloaded in part.")
                .color(ui.visuals().error_fg_color),
        );
    }
}

fn flash(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    let check = state.flash_check();
    card(ui, |ui| {
        title(ui, "Flash original FFU");
        wrapped(
            ui,
            "When you flash an original FFU, the phone will be restored to its original \
             configuration. All unlocks, apps and data will be removed from the phone!",
        );
        ui.add_space(8.0);
        if ui
            .add_enabled(
                state.can_start(),
                egui::Button::new("Select the FFU-file to flash to the phone..."),
            )
            .clicked()
        {
            actions.push(Action::PickFlashImage);
        }
        ui.add_space(6.0);
        ffu_summary(ui, &state.flash.image);
        ui.add_space(4.0);
        match &check.fit {
            Some(Fit::Fits) => {
                let color = tone_color(ui, crate::model::Tone::Open);
                let mut text = RichText::new("The image is made for the platform of this phone.");
                if let Some(color) = color {
                    text = text.color(color);
                }
                wrapped(ui, text);
            }
            Some(Fit::Unknown) => wrapped(
                ui,
                "The phone tells its platform in Flash mode. The image is compared with it \
                 before anything is written.",
            ),
            Some(Fit::Differs { .. }) | None => {}
        }
        ui.add_space(6.0);
        for blocker in &check.blockers {
            if blocker != CONNECT_FIRST {
                wrapped(ui, RichText::new(blocker.as_str()).weak());
            }
        }
        if !check.warnings.is_empty() {
            for warning in &check.warnings {
                wrapped(
                    ui,
                    RichText::new(warning.as_str()).color(ui.visuals().warn_fg_color),
                );
            }
            let mut anyway = state.flash.anyway;
            if ui
                .add_enabled(
                    state.can_start(),
                    egui::Checkbox::new(&mut anyway, "Flash anyway"),
                )
                .changed()
            {
                command(actions, Command::SetFlashAnyway(anyway));
            }
        }
        ui.add_space(6.0);
        wrapped(ui, check.phone_line);
        ui.add_space(6.0);
        if ui
            .add_enabled(
                check.can_start && state.can_start(),
                egui::Button::new(RichText::new("Flash FFU image").strong()),
            )
            .clicked()
        {
            command(actions, Command::StartFlash);
        }
    });
    pages::custom_flashes(ui, state, actions);
}

fn dump(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    card(ui, |ui| {
        title(ui, "Dump ROM");
        wrapped(
            ui,
            "You can select a source FFU-file and extract its partitions, for example the \
             EFIESP partition and the MainOS partition, to a folder. Each partition is written \
             to a file with its name. Compressed partitions take less space, but cannot be \
             mounted.",
        );
        ui.add_space(8.0);
        if ui
            .add_enabled(
                state.can_start(),
                egui::Button::new("Select the source FFU-file..."),
            )
            .clicked()
        {
            actions.push(Action::PickDumpImage);
        }
        ui.add_space(6.0);
        ffu_summary(ui, &state.dump.image);

        if let Some(summary) = state.dump.image.summary() {
            ui.add_space(6.0);
            ui.label(RichText::new("Partitions to dump").strong());
            ui.horizontal_wrapped(|ui| {
                for partition in summary
                    .partitions
                    .iter()
                    .filter(|partition| partition.present)
                {
                    let mut included = !state.dump.skipped.contains(&partition.name);
                    let text = format!("{} ({})", partition.name, human_size(partition.size));
                    if ui
                        .add_enabled(state.can_start(), egui::Checkbox::new(&mut included, text))
                        .changed()
                    {
                        command(
                            actions,
                            Command::SetDumpPartition(partition.name.clone(), included),
                        );
                    }
                }
            });
        }

        ui.add_space(6.0);
        let mut compress = state.dump.compress;
        if ui
            .add_enabled(
                state.can_start(),
                egui::Checkbox::new(&mut compress, "Compress partitions"),
            )
            .changed()
        {
            command(actions, Command::SetDumpCompress(compress));
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    state.can_start(),
                    egui::Button::new("Select the target folder..."),
                )
                .clicked()
            {
                actions.push(Action::PickDumpFolder);
            }
            if let Some(folder) = &state.dump.folder {
                ui.label(RichText::new(folder.display().to_string()).monospace());
            }
        });
        ui.add_space(6.0);
        if ui
            .add_enabled(
                state.can_start() && state.dump_ready(),
                egui::Button::new(RichText::new("Dump partitions").strong()),
            )
            .clicked()
        {
            command(actions, Command::StartDump);
        }
    });
}

fn backup(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    card(ui, |ui| {
        title(ui, "Backup partition table");
        wrapped(
            ui,
            "Reads the partition table (GPT) of the phone and saves it as an XML partition \
             list. The phone is switched to the boot manager for this, unless its flash \
             application gives the table itself.",
        );
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    state.can_start(),
                    egui::Button::new("Select the target-file for the partition table..."),
                )
                .clicked()
            {
                actions.push(Action::PickBackupFile);
            }
            if let Some(xml) = &state.backup.xml {
                ui.label(RichText::new(xml.display().to_string()).monospace());
            }
        });
        ui.add_space(6.0);
        wrapped(
            ui,
            if state.mode().is_some() {
                "When you continue, the partition table will be read from the phone."
            } else {
                CONNECT_FIRST
            },
        );
        ui.add_space(6.0);
        if ui
            .add_enabled(
                state.can_start() && state.mode().is_some() && state.backup.xml.is_some(),
                egui::Button::new(RichText::new("Save partition table").strong()),
            )
            .clicked()
        {
            command(actions, Command::StartBackup);
        }
    });
    pages::backups(ui, state, actions);
}
