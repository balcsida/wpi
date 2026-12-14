//! The pages of the unlock, Root Access, the backups in mass storage mode,
//! the custom flashes and the repository.

use std::path::PathBuf;

use egui::{RichText, Ui};
use wpi_core::Mode;
use wpi_lumiadb::search::FoundKind;

use super::Action;
use super::guide;
use super::screens::{card, title, wrapped};
use crate::content;
use crate::model::assistant::{ASSISTANT_LINK, ASSISTANT_NOTE};
use crate::model::ffu::human_size;
use crate::model::forms::{raw_disk_note, raw_disk_write_note};
use crate::model::info::mode_title;
use crate::model::state::CONNECT_FIRST;
use crate::model::{
    AppState, BackupKind, Command, DownloadRow, DownloadState, FileChoice, ImageCard, ImageFile,
    LumiadbCommand, PageCommand, Part, Readiness, RepoChange, RepositoryFile, Task,
};

fn page(actions: &mut Vec<Action>, command: PageCommand) {
    actions.push(Action::Command(Command::Page(command)));
}

fn warning(ui: &mut Ui, label: &str, text: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(label)
                .strong()
                .color(ui.visuals().error_fg_color),
        );
        ui.label(text);
    });
    ui.add_space(4.0);
}

fn monospace(ui: &mut Ui, path: &std::path::Path) {
    ui.add(egui::Label::new(RichText::new(path.display().to_string()).monospace()).wrap());
}

/// A button that asks for a file, the file that was chosen, and a button
/// that takes the choice back when `clear` is given.
fn file_row(
    ui: &mut Ui,
    state: &AppState,
    actions: &mut Vec<Action>,
    button: &str,
    chosen: Option<&PathBuf>,
    choice: FileChoice,
    clear: Option<PageCommand>,
) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(state.can_start(), egui::Button::new(button))
            .clicked()
        {
            actions.push(Action::Pick(choice));
        }
        if let Some(path) = chosen {
            monospace(ui, path);
            if let Some(clear) = clear
                && ui
                    .add_enabled(state.can_start(), egui::Button::new("Clear").small())
                    .clicked()
            {
                page(actions, clear);
            }
        }
    });
}

/// What is missing and what to know, and the button that starts.
fn start(
    ui: &mut Ui,
    state: &AppState,
    actions: &mut Vec<Action>,
    readiness: &Readiness,
    phone_line: Option<String>,
    button: &str,
    command: PageCommand,
) {
    ui.add_space(6.0);
    for blocker in &readiness.blockers {
        if blocker != CONNECT_FIRST {
            wrapped(ui, RichText::new(blocker.as_str()).weak());
        }
    }
    for note in &readiness.notes {
        wrapped(
            ui,
            RichText::new(note.as_str()).color(ui.visuals().warn_fg_color),
        );
    }
    if let Some(line) = phone_line {
        ui.add_space(4.0);
        wrapped(ui, line);
    }
    ui.add_space(6.0);
    if ui
        .add_enabled(
            readiness.ready() && state.can_start(),
            egui::Button::new(RichText::new(button).strong()),
        )
        .clicked()
    {
        page(actions, command);
    }
}

// ----------------------------------------------------------------------
// Unlock → Unlock bootloader, Restore bootloader
// ----------------------------------------------------------------------

/// The "General info" of the original, and the button that reads it.
fn general_info(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    card(ui, |ui| {
        title(ui, "General info");
        match &state.unlock.facts {
            None => {
                wrapped(
                    ui,
                    "Windows Phone Internals first looks at the phone: which bootloader it has, \
                     its platform and the hash of its root key. The phone is switched to Flash \
                     mode for that; nothing on it is changed.",
                );
                ui.add_space(6.0);
                if state.mode().is_none() {
                    wrapped(ui, CONNECT_FIRST);
                    ui.add_space(6.0);
                }
                if ui
                    .add_enabled(
                        state.can_start() && state.mode().is_some(),
                        egui::Button::new(RichText::new("Read the phone").strong()),
                    )
                    .clicked()
                {
                    page(actions, PageCommand::ReadPhone);
                }
            }
            Some(facts) => {
                egui::Grid::new("unlock facts")
                    .num_columns(2)
                    .spacing([24.0, 4.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label("Operating mode");
                        ui.label(mode_title(facts.mode));
                        ui.end_row();
                        ui.label("Bootloader");
                        ui.label(if facts.spec_b {
                            "Spec B (SecureBoot Unlock V2)"
                        } else {
                            "Spec A (SecureBoot Unlock V1)"
                        });
                        ui.end_row();
                        ui.label("Platform");
                        ui.label(facts.platform_id.as_deref().unwrap_or("Unknown"));
                        ui.end_row();
                        ui.label("Root Key Hash");
                        ui.add(
                            egui::Label::new(
                                RichText::new(facts.root_key_hash.as_deref().unwrap_or("Unknown"))
                                    .monospace(),
                            )
                            .wrap()
                            .selectable(true),
                        );
                        ui.end_row();
                        ui.label("Unlocked before");
                        ui.label(if facts.already_unlocked { "Yes" } else { "No" });
                        ui.end_row();
                    });
                ui.add_space(6.0);
                if ui
                    .add_enabled(
                        state.can_start() && state.mode().is_some(),
                        egui::Button::new("Read again"),
                    )
                    .clicked()
                {
                    page(actions, PageCommand::ReadPhone);
                }
            }
        }
    });
}

/// Where the FFU image for the phone comes from, and the link that
/// downloads it.
fn profile_row(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>, button: &str) {
    let from_repository = state.unlock.profile.is_none() && state.profile_ffu().is_some();
    file_row(
        ui,
        state,
        actions,
        button,
        state.profile_ffu(),
        FileChoice::Profile,
        None,
    );
    if from_repository {
        wrapped(ui, RichText::new("Taken from the repository.").weak());
    }
    guide::firmware_link(ui, &state.firmware_link(false), actions);
}

/// The link to the assistant, on the pages it stands for.
fn assistant_link(ui: &mut Ui, task: Task, actions: &mut Vec<Action>) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(ASSISTANT_NOTE).weak());
        if ui.link(ASSISTANT_LINK).clicked() {
            actions.push(Action::Command(Command::Navigate(task.screen())));
        }
    });
    ui.add_space(6.0);
}

fn mounted_row(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    ui.add_space(6.0);
    wrapped(
        ui,
        "In Mass Storage mode the volumes of the phone are read from the partitions of its disk. \
         If your system mounts them instead, select the folder where it mounts them (with EFIESP \
         and MainOS below it).",
    );
    file_row(
        ui,
        state,
        actions,
        "Select the folder with the mounted volumes...",
        state.unlock.mounted.as_ref(),
        FileChoice::Mounted,
        Some(PageCommand::ChooseMounted(None)),
    );
}

/// Unlock → Unlock bootloader.
pub fn unlock_bootloader(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    assistant_link(ui, Task::Unlock, actions);
    general_info(ui, state, actions);
    if let Some(facts) = &state.unlock.facts {
        card(ui, |ui| {
            if facts.spec_b {
                title(ui, "SecureBoot Unlock V2");
                wrapped(ui, content::UNLOCK_V2);
                ui.add_space(6.0);
                for text in content::UNLOCK_V2_WARNINGS {
                    warning(ui, "Warning:", text);
                }
            } else {
                title(ui, "SecureBoot Unlock V1");
                wrapped(ui, content::UNLOCK_V1);
            }
            ui.add_space(6.0);
            profile_row(ui, state, actions, "Select your FFU-image...");
            if state.needs_donor() {
                ui.add_space(6.0);
                wrapped(ui, content::DONOR_NEEDED);
                file_row(
                    ui,
                    state,
                    actions,
                    "Select an FFU-image with supported OS-version...",
                    state.donor_ffu(),
                    FileChoice::Donor,
                    None,
                );
                guide::firmware_link(ui, &state.firmware_link(true), actions);
            }
            ui.add_space(6.0);
            if facts.spec_b {
                wrapped(
                    ui,
                    "You will also need an emergency programmer for your phone.",
                );
                file_row(
                    ui,
                    state,
                    actions,
                    "Select the EDE-file for your phone...",
                    state.programmer(),
                    FileChoice::Programmer,
                    None,
                );
            } else {
                file_row(
                    ui,
                    state,
                    actions,
                    "Select the folder with Lumia Emergency Flash Loaders...",
                    state.unlock.loaders.as_ref(),
                    FileChoice::Loaders,
                    None,
                );
                ui.add_space(6.0);
                wrapped(ui, content::SBL3);
                file_row(
                    ui,
                    state,
                    actions,
                    "Optionally select an FFU-image or raw image with an Engineering SBL3 \
                     partition...",
                    state.unlock.sbl3.as_ref(),
                    FileChoice::Sbl3,
                    Some(PageCommand::ChooseSbl3(None)),
                );
            }
            mounted_row(ui, state, actions);
            start(
                ui,
                state,
                actions,
                &state.unlock_readiness(false),
                None,
                "Unlock",
                PageCommand::StartUnlock,
            );
        });
    }
    images_card(ui, state, actions, ImageCard::Unlock);
}

/// Unlock → Restore bootloader.
pub fn restore_bootloader(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    assistant_link(ui, Task::Restore, actions);
    general_info(ui, state, actions);
    let Some(facts) = &state.unlock.facts else {
        return;
    };
    card(ui, |ui| {
        title(ui, "Resources for boot restore");
        wrapped(ui, content::RESTORE_BOOT);
        if facts.spec_b {
            ui.add_space(6.0);
            title(ui, "Restore SecureBoot");
            wrapped(ui, content::RESTORE_SECURE_BOOT);
        }
        ui.add_space(6.0);
        profile_row(ui, state, actions, "Select your FFU-image...");
        if state.profile_ffu().is_none() {
            warning(
                ui,
                "WARNING:",
                "No valid profile-FFU could be found. Go to the Download page in this tool and \
                 add an existing FFU-file for your phone to the repository, or select one above.",
            );
        }
        if !facts.spec_b {
            ui.add_space(6.0);
            wrapped(
                ui,
                "You should also select a folder where you have Lumia Emergency Flash Loaders. \
                 This tool will try to select the Loader that is suitable for your phone.",
            );
            file_row(
                ui,
                state,
                actions,
                "Select the folder with Lumia Emergency Flash Loaders...",
                state.unlock.loaders.as_ref(),
                FileChoice::Loaders,
                None,
            );
        }
        mounted_row(ui, state, actions);
        start(
            ui,
            state,
            actions,
            &state.unlock_readiness(true),
            None,
            "Continue",
            PageCommand::StartRestore,
        );
    });
}

// ----------------------------------------------------------------------
// Unlock → Enable root access, Disable root access
// ----------------------------------------------------------------------

/// Unlock → Enable root access.
pub fn enable_root_access(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    card(ui, |ui| {
        title(ui, "Enable Root Access directly on phone");
        wrapped(ui, content::ROOT_ON_PHONE);
        mounted_row(ui, state, actions);
        let readiness = root_readiness(state);
        start(
            ui,
            state,
            actions,
            &readiness,
            Some(state.phone_line(
                Mode::MassStorage,
                "Root Access will be enabled",
                "enable Root Access",
            )),
            "Unlock phone",
            PageCommand::EnableRoot,
        );
    });
    images_card(ui, state, actions, ImageCard::Root);
}

/// Unlock → Disable root access.
pub fn disable_root_access(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    card(ui, |ui| {
        title(ui, "Disable Root Access directly on phone");
        wrapped(ui, content::UNDO_ROOT);
        ui.add_space(6.0);
        warning(ui, "Warning:", content::UNDO_ROOT_WARNING);
        mounted_row(ui, state, actions);
        let readiness = root_readiness(state);
        start(
            ui,
            state,
            actions,
            &readiness,
            Some(state.phone_line(
                Mode::MassStorage,
                "Root Access will be disabled",
                "disable Root Access",
            )),
            "Disable Root Access",
            PageCommand::DisableRoot,
        );
    });
}

fn root_readiness(state: &AppState) -> Readiness {
    let mut readiness = Readiness::default();
    if state.mode().is_none() {
        readiness.blockers.push(CONNECT_FIRST.to_owned());
    }
    if state.unlock.mounted.is_none() {
        readiness.notes.push(raw_disk_write_note());
    }
    readiness
}

fn images_card(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>, card_of: ImageCard) {
    let form = state.image_form(card_of);
    card(ui, |ui| {
        match card_of {
            ImageCard::Root => {
                title(ui, "Enable Root Access on ROM images");
                wrapped(ui, content::ROOT_ON_IMAGES);
            }
            ImageCard::Unlock => {
                title(ui, "Unlock the bootloader on ROM images");
                wrapped(
                    ui,
                    "The bootloader patch can also be put on ROM images: the EFIESP partition \
                     and, optionally, the MainOS partition, dumped from an FFU file on the Dump \
                     page or mounted by a tool like OSFMount. Flash the images to the phone \
                     afterwards on the Flash page.",
                );
            }
        }
        ui.add_space(6.0);
        warning(ui, "WARNING:", content::IMAGES_SPEC_A_ONLY);
        for (file, label, chosen) in [
            (ImageFile::Efiesp, "EFIESP", form.efiesp.as_ref()),
            (ImageFile::MainOs, "MainOS", form.main_os.as_ref()),
        ] {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(label).strong());
                if ui
                    .add_enabled(state.can_start(), egui::Button::new("Image file..."))
                    .clicked()
                {
                    actions.push(Action::Pick(FileChoice::Image(card_of, file, false)));
                }
                if ui
                    .add_enabled(state.can_start(), egui::Button::new("Mounted folder..."))
                    .clicked()
                {
                    actions.push(Action::Pick(FileChoice::Image(card_of, file, true)));
                }
                if let Some(path) = chosen {
                    monospace(ui, path);
                    if ui
                        .add_enabled(state.can_start(), egui::Button::new("Clear").small())
                        .clicked()
                    {
                        page(actions, PageCommand::ChooseImage(card_of, file, None));
                    }
                }
            });
        }
        ui.add_space(4.0);
        wrapped(
            ui,
            "Optionally, an FFU-image whose boot files replace those of EFIESP, when its OS \
             version is not supported:",
        );
        file_row(
            ui,
            state,
            actions,
            "Select an FFU-image with supported OS-version...",
            form.donor.as_ref(),
            FileChoice::Image(card_of, ImageFile::Donor, false),
            Some(PageCommand::ChooseImage(card_of, ImageFile::Donor, None)),
        );
        start(
            ui,
            state,
            actions,
            &state.image_readiness(card_of),
            None,
            "Unlock images",
            PageCommand::StartImages(card_of),
        );
    });
}

// ----------------------------------------------------------------------
// Platform → Backup, Flash
// ----------------------------------------------------------------------

/// The three backups in mass storage mode.
pub fn backups(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    let phone_line = || {
        state.phone_line(
            Mode::MassStorage,
            "a backup will be made from the selected partitions",
            "make a backup",
        )
    };
    card(ui, |ui| {
        title(ui, "Backup to archive");
        wrapped(ui, content::BACKUP_MASS_STORAGE);
        ui.add_space(6.0);
        file_row(
            ui,
            state,
            actions,
            "Select the target-file for backup...",
            state.backup_files.archive.as_ref(),
            FileChoice::BackupArchive,
            None,
        );
        backup_start(ui, state, actions, BackupKind::Archive, phone_line());
    });
    card(ui, |ui| {
        title(ui, "Backup separate partitions");
        wrapped(ui, content::BACKUP_SEPARATE);
        ui.add_space(6.0);
        for part in [Part::Efiesp, Part::MainOs, Part::Data] {
            file_row(
                ui,
                state,
                actions,
                match part {
                    Part::Efiesp => "Select the target-file for backup of the EFIESP partition...",
                    Part::MainOs => "Select the target-file for backup of the MainOS partition...",
                    Part::Data => "Select the target-file for backup of the Data partition...",
                },
                state.backup_files.parts.get(part),
                FileChoice::BackupPart(part),
                Some(PageCommand::ChooseBackupPart(part, None)),
            );
        }
        backup_start(ui, state, actions, BackupKind::Files, phone_line());
    });
    card(ui, |ui| {
        title(ui, "Backup provisioned partitions");
        wrapped(
            ui,
            content::BACKUP_MASS_STORAGE.replace(
                "a backup of the phone",
                "a backup of the phone provisioned partitions",
            ),
        );
        ui.add_space(6.0);
        file_row(
            ui,
            state,
            actions,
            "Select the target-file for backup...",
            state.backup_files.provisioning.as_ref(),
            FileChoice::ProvisioningArchive,
            None,
        );
        backup_start(ui, state, actions, BackupKind::Provisioning, phone_line());
    });
}

fn backup_start(
    ui: &mut Ui,
    state: &AppState,
    actions: &mut Vec<Action>,
    kind: BackupKind,
    phone_line: String,
) {
    let mut readiness = state.backup_readiness(kind);
    readiness.notes.push(raw_disk_note());
    start(
        ui,
        state,
        actions,
        &readiness,
        Some(phone_line),
        "Backup phone",
        PageCommand::StartBackup(kind),
    );
}

/// The custom ROM and the separate partitions of the Flash page.
pub fn custom_flashes(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    card(ui, |ui| {
        title(ui, "Flash Custom ROM");
        wrapped(ui, content::CUSTOM_ROM);
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("NOTE:").strong());
            ui.label(content::CUSTOM_ROM_NOTE);
        });
        ui.add_space(6.0);
        file_row(
            ui,
            state,
            actions,
            "Select the source-file to flash to the phone...",
            state.custom_flash.rom.as_ref(),
            FileChoice::Rom,
            None,
        );
        start(
            ui,
            state,
            actions,
            &state.custom_flash_readiness(true),
            Some(state.phone_line(
                Mode::Flash,
                "the Custom ROM will be flashed",
                "flash the Custom ROM",
            )),
            "Flash custom ROM",
            PageCommand::StartRom,
        );
    });
    card(ui, |ui| {
        title(ui, "Flash separate partitions");
        wrapped(ui, content::FLASH_SEPARATE);
        ui.add_space(6.0);
        for part in [Part::Efiesp, Part::MainOs, Part::Data] {
            file_row(
                ui,
                state,
                actions,
                match part {
                    Part::Efiesp => "Select the source-file to flash to the EFIESP partition...",
                    Part::MainOs => "Select the source-file to flash to the MainOS partition...",
                    Part::Data => "Select the source-file to flash to the Data partition...",
                },
                state.custom_flash.parts.get(part),
                FileChoice::FlashPart(part),
                Some(PageCommand::ChooseFlashPart(part, None)),
            );
        }
        start(
            ui,
            state,
            actions,
            &state.custom_flash_readiness(false),
            Some(state.phone_line(
                Mode::Flash,
                "the selected partitions will be flashed",
                "flash selected partitions",
            )),
            "Flash partitions",
            PageCommand::StartPartitions,
        );
    });
    card(ui, |ui| {
        title(ui, "Flash MMOS");
        wrapped(ui, RichText::new(content::MMOS_NOT_AVAILABLE).weak());
    });
}

// ----------------------------------------------------------------------
// Platform → Download
// ----------------------------------------------------------------------

/// Platform → Download.
pub fn download(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    download_search(ui, state, actions);
    download_results(ui, state, actions);
    download_list(ui, state, actions);
    card(ui, |ui| {
        title(ui, "Repository");
        wrapped(ui, content::REPOSITORY);
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            for (text, choice) in [
                ("Add existing FFU-file...", FileChoice::RepositoryFfu),
                (
                    "Add existing Secure WIM-file...",
                    FileChoice::RepositorySecWim,
                ),
                (
                    "Import emergency files from folder...",
                    FileChoice::RepositoryEmergency,
                ),
            ] {
                if ui
                    .add_enabled(state.can_start(), egui::Button::new(text))
                    .clicked()
                {
                    actions.push(Action::Pick(choice));
                }
            }
        });
        let Some(list) = &state.download.list else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading the repository...");
            });
            return;
        };
        for line in &list.last_change {
            wrapped(ui, RichText::new(line.as_str()).weak());
        }
        ui.add_space(6.0);
        wrapped(
            ui,
            RichText::new(match &list.file {
                Some(file) => format!("Kept in {}", file.display()),
                None => "Kept in memory for this run only.".to_owned(),
            })
            .weak(),
        );
        repository_list(
            ui,
            state,
            actions,
            "FFU-files",
            &list.ffus,
            RepoChange::RemoveFfu,
        );
        repository_list(
            ui,
            state,
            actions,
            "Secure WIM-files",
            &list.sec_wims,
            RepoChange::RemoveSecWim,
        );
        repository_list(
            ui,
            state,
            actions,
            "Emergency programmers",
            &list.emergency,
            RepoChange::RemoveEmergency,
        );
    });
}

fn repository_list(
    ui: &mut Ui,
    state: &AppState,
    actions: &mut Vec<Action>,
    heading: &str,
    files: &[RepositoryFile],
    remove: fn(String) -> RepoChange,
) {
    ui.add_space(8.0);
    ui.label(RichText::new(heading).strong());
    if files.is_empty() {
        wrapped(ui, RichText::new("None.").weak());
        return;
    }
    // One entry per file, its description under the path: a grid squeezed
    // the long paths and descriptions into narrow columns.
    for file in files {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(state.can_start(), egui::Button::new("Remove").small())
                .clicked()
            {
                page(
                    actions,
                    PageCommand::ChangeRepository(remove(file.path.clone())),
                );
            }
            let mut path = RichText::new(file.path.as_str()).monospace();
            if !file.exists {
                path = path.color(ui.visuals().warn_fg_color);
            }
            ui.add(egui::Label::new(path).wrap());
        });
        let about = if file.exists {
            file.about.clone()
        } else {
            format!("{} (file is missing)", file.about)
        };
        wrapped(ui, RichText::new(about).weak());
    }
}

fn lumiadb(actions: &mut Vec<Action>, command: LumiadbCommand) {
    page(actions, PageCommand::Lumiadb(command));
}

/// A row of the grid with a name and a text field. The text lives in the
/// state: the field shows a copy, and what was typed into it is returned.
fn download_field(ui: &mut Ui, name: &str, example: &str, text: &str) -> Option<String> {
    let label = ui.label(name);
    let mut typed = text.to_owned();
    let field = egui::TextEdit::singleline(&mut typed)
        .hint_text(example)
        .desired_width(150.0);
    let changed = ui.add(field).labelled_by(label.id).changed();
    ui.end_row();
    changed.then_some(typed)
}

/// The phone to look up, how and where to download, and the two buttons.
/// None of it waits for the phone: a download runs next to an operation.
fn download_search(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    let form = &state.lumiadb;
    card(ui, |ui| {
        title(ui, "Download");
        wrapped(ui, content::DOWNLOAD);
        ui.add_space(6.0);
        // A grid keeps the two fields under each other in a narrow window.
        egui::Grid::new("download phone")
            .num_columns(2)
            .show(ui, |ui| {
                if let Some(typed) =
                    download_field(ui, "Product type", "RM-1077", &form.product_type)
                {
                    lumiadb(actions, LumiadbCommand::SetProductType(typed));
                }
                if let Some(typed) =
                    download_field(ui, "Product code", "059X159", &form.product_code)
                {
                    lumiadb(actions, LumiadbCommand::SetProductCode(typed));
                }
            });
        wrapped(ui, RichText::new(content::DOWNLOAD_FIELDS).weak());

        ui.add_space(8.0);
        let mut partial = form.partial;
        if ui
            .checkbox(&mut partial, "Download only the needed part of an FFU-file")
            .changed()
        {
            lumiadb(actions, LumiadbCommand::SetPartial(partial));
        }
        wrapped(ui, RichText::new(content::DOWNLOAD_PARTIAL).weak());

        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("Download folder:");
            if let Some(folder) = &form.folder {
                monospace(ui, folder);
            }
            if ui.button("Choose another folder...").clicked() {
                actions.push(Action::Pick(FileChoice::DownloadFolder));
            }
        });

        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!form.searching, egui::Button::new("Search"))
                .clicked()
            {
                lumiadb(actions, LumiadbCommand::Search);
            }
            let all = egui::Button::new(RichText::new("Download all").strong());
            if ui.add_enabled(!form.searching, all).clicked() {
                lumiadb(actions, LumiadbCommand::DownloadAll);
            }
        });
        if let Some(status) = &form.status {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if form.searching {
                    ui.spinner();
                }
                ui.label(status.as_str());
            });
        }
    });
}

/// What the last search found, to tick and download.
fn download_results(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    let form = &state.lumiadb;
    if form.found.is_empty() {
        return;
    }
    card(ui, |ui| {
        title(ui, "Search results");
        for (kind, heading) in [
            (FoundKind::Ffu, "FFU-files, newest first"),
            (FoundKind::Emergency, "Emergency files"),
            (FoundKind::Sbl3, "Engineering SBL3"),
        ] {
            let mut rows = form
                .found
                .iter()
                .enumerate()
                .filter(|(_, row)| row.file.kind == kind)
                .peekable();
            if rows.peek().is_none() {
                continue;
            }
            ui.label(RichText::new(heading).strong());
            for (index, row) in rows {
                ui.horizontal_wrapped(|ui| {
                    let mut selected = row.selected;
                    if ui.checkbox(&mut selected, row.file.name.as_str()).changed() {
                        lumiadb(actions, LumiadbCommand::Select(index, selected));
                    }
                    if let Some(size) = row.size {
                        // In one piece: a narrow window broke it between
                        // the number and the unit.
                        ui.add(egui::Label::new(RichText::new(human_size(size)).weak()).extend());
                    }
                });
            }
            ui.add_space(6.0);
        }
        let selected = egui::Button::new(RichText::new("Download selected").strong());
        if ui.add_enabled(form.any_selected(), selected).clicked() {
            lumiadb(actions, LumiadbCommand::DownloadSelected);
        }
    });
}

/// The downloads: those that wait or run, and those that have ended.
fn download_list(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    let form = &state.lumiadb;
    if form.downloads.is_empty() {
        return;
    }
    card(ui, |ui| {
        title(ui, "Downloads");
        wrapped(
            ui,
            RichText::new(
                "The files are downloaded one after the other, also while you look at another \
                 page. A download that was stopped or that failed goes on where it was when it \
                 is started again.",
            )
            .weak(),
        );
        for row in &form.downloads {
            ui.add_space(8.0);
            download_row(ui, row, actions);
        }
        if form.any_finished() {
            ui.add_space(8.0);
            if ui.button("Clear finished").clicked() {
                lumiadb(actions, LumiadbCommand::ClearFinished);
            }
        }
    });
}

fn download_row(ui: &mut Ui, row: &DownloadRow, actions: &mut Vec<Action>) {
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::Label::new(RichText::new(row.name.as_str()).strong()).wrap());
        if row.partial {
            ui.label(RichText::new("(needed part only)").weak());
        }
    });
    if row.state.is_active()
        && let Some(fraction) = row.fraction()
    {
        ui.add(egui::ProgressBar::new(fraction).show_percentage());
    }
    ui.horizontal_wrapped(|ui| {
        let progress = row.progress_text();
        match &row.state {
            DownloadState::Done(_) => {
                ui.label(RichText::new("Done").strong());
            }
            DownloadState::Failed(_) => {
                ui.label(
                    RichText::new("Failed")
                        .strong()
                        .color(ui.visuals().error_fg_color),
                );
            }
            state => {
                // Without a total there is no bar to show that it runs.
                if state.is_active() && *state != DownloadState::Waiting && row.total == 0 {
                    ui.spinner();
                }
                ui.label(RichText::new(state.name()).strong());
            }
        }
        if !progress.is_empty() {
            ui.label(progress);
        }
        if row.state.is_active() {
            let text = if row.stopping { "Stopping..." } else { "Stop" };
            if ui
                .add_enabled(!row.stopping, egui::Button::new(text).small())
                .clicked()
            {
                lumiadb(actions, LumiadbCommand::Stop(row.id));
            }
        } else if matches!(row.state, DownloadState::Failed(_) | DownloadState::Stopped)
            && ui.small_button("Start again").clicked()
        {
            lumiadb(actions, LumiadbCommand::Restart(row.id));
        }
    });
    match &row.state {
        DownloadState::Done(said) => wrapped(ui, RichText::new(said.as_str()).weak()),
        DownloadState::Failed(reason) => wrapped(ui, reason.as_str()),
        DownloadState::Stopped => wrapped(
            ui,
            RichText::new("What arrived is kept in the download folder.").weak(),
        ),
        _ => {}
    }
}

// ----------------------------------------------------------------------
// Phone → Manual mode
// ----------------------------------------------------------------------

/// The Test Mode package for label mode, on the Manual mode page.
pub fn test_mode_package(ui: &mut Ui, state: &AppState, actions: &mut Vec<Action>) {
    card(ui, |ui| {
        title(ui, "Test Mode package");
        wrapped(
            ui,
            "Some phones load Label mode from a Test Mode package (Secure WIM) over USB. The \
             package for the firmware of the phone is taken from the repository; when it has \
             none, select one here before you switch.",
        );
        file_row(
            ui,
            state,
            actions,
            "Select the Test Mode package...",
            state.test_mode_package.as_ref(),
            FileChoice::TestModePackage,
            Some(PageCommand::ChooseTestModePackage(None)),
        );
    });
}
