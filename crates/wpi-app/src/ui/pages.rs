//! The cards of every page.
//!
//! The texts are those of the original program and of the model; nothing
//! here decides what an operation does.

use std::path::Path;

use wpi_core::Mode;
use wpi_lumiadb::search::FoundKind;

use super::build::{
    FLASH_WARNING, bullets, button, buttons, card, check, command, doc, file_row, folder_dialog,
    hint, lines, model_button, model_buttons, mono, name_of, note, numbered, open_dialog,
    path_text, pick, pick_with, progress, rounded, rows, save_dialog, slug, strong, styled,
    term_of, text, tone_of, toned, unique, with_help,
};
use super::{
    Action, Card, CheckEntry, CheckState, Checklist, Details, Field, Input, Item, List, ListRow,
    Step, Steps, TermItem, TextRole, Tone,
};
use crate::content;
use crate::model::assistant::{
    ASSISTANT_LINK, ASSISTANT_NOTE, AssistantBody, CheckItem, CheckStep, ConfirmStep, FinishedStep,
    LineState, WorkingStep,
};
use crate::model::ffu::human_size;
use crate::model::forms::{raw_disk_note, raw_disk_write_note};
use crate::model::guide::{self, FirmwareLink};
use crate::model::info::{mode_title, silent_phone_advice};
use crate::model::state::CONNECT_FIRST;
use crate::model::{
    AppState, BackupKind, Command, Connection, DownloadRow, DownloadState, FfuChoice, FfuSummary,
    FileChoice, Fit, ImageCard, ImageFile, LumiadbCommand, PageCommand, Part, Readiness,
    RepoChange, RepositoryFile, Screen, Section, Target, Task,
};

/// The cards of the page that is chosen.
pub(super) fn cards(state: &AppState) -> Vec<Card> {
    match state.screen {
        Screen::Home => home(state),
        Screen::Help => help(),
        Screen::UnlockAssistant => assistant(state, Task::Unlock),
        Screen::RestoreAssistant => assistant(state, Task::Restore),
        Screen::GettingStarted => getting_started(),
        Screen::About => about(),
        Screen::Info => info(state),
        Screen::ManualMode => manual_mode(state),
        Screen::Flash => flash(state),
        Screen::Dump => dump(state),
        Screen::Backup => backup(state),
        Screen::UnlockBootloader => unlock_bootloader(state),
        Screen::RestoreBootloader => restore_bootloader(state),
        Screen::EnableRootAccess => enable_root_access(state),
        Screen::DisableRootAccess => disable_root_access(state),
        Screen::Download => download(state),
    }
}

fn page(command: PageCommand) -> Command {
    Command::Page(command)
}

fn lumiadb(command: LumiadbCommand) -> Command {
    Command::Page(PageCommand::Lumiadb(command))
}

// ----------------------------------------------------------------------
// Home, Help and the texts
// ----------------------------------------------------------------------

fn home(state: &AppState) -> Vec<Card> {
    let page = state.home_page();

    let mut phone = vec![strong("headline", page.phone.headline.as_str())];
    phone.extend(lines(
        "line",
        &page.phone.lines,
        TextRole::Body,
        Tone::Plain,
    ));
    if !page.phone.help.is_empty() {
        phone.push(bullets("help", &page.phone.help));
    }
    if !page.phone.buttons.is_empty() {
        phone.push(buttons("buttons", model_buttons(&page.phone.buttons)));
    }

    let ids = unique(page.tasks.iter().map(|task| slug(task.title)));
    let tasks = page
        .tasks
        .iter()
        .zip(ids)
        .map(|(task, id)| ListRow {
            id,
            items: vec![
                with_help(strong("title", task.title), task.term),
                text("explanation", task.explanation),
                if task.ready {
                    toned("status", task.status.as_str(), Tone::Good)
                } else {
                    hint("status", task.status.as_str())
                },
                buttons("open", vec![model_button("open", &task.button).main()]),
            ],
        })
        .collect();

    vec![
        card("phone", Some(page.phone_title), phone),
        card(
            "tasks",
            Some(page.tasks_title),
            vec![Item::List(List {
                id: "tasks".to_owned(),
                rows: tasks,
            })],
        ),
    ]
}

fn help() -> Vec<Card> {
    let page = guide::help_page();
    let ids = unique(page.terms.iter().map(|term| slug(term.name())));
    vec![
        card(
            "help",
            Some(page.title),
            vec![buttons("links", model_buttons(&page.links))],
        ),
        card(
            "glossary",
            Some(page.glossary_title),
            page.terms
                .iter()
                .zip(ids)
                .map(|(term, id)| {
                    Item::Term(TermItem {
                        id,
                        name: term.name().to_owned(),
                        explanation: term.explanation().to_owned(),
                    })
                })
                .collect(),
        ),
    ]
}

fn getting_started() -> Vec<Card> {
    content::GETTING_STARTED
        .iter()
        .enumerate()
        .map(|(index, blocks)| card(&format!("part-{index}"), None, vec![doc("text", blocks)]))
        .collect()
}

fn about() -> Vec<Card> {
    vec![card(
        "about",
        None,
        vec![
            doc("title", &content::ABOUT[..1]),
            text("version", content::version()),
            doc("text", &content::ABOUT[1..]),
        ],
    )]
}

// ----------------------------------------------------------------------
// The assistants
// ----------------------------------------------------------------------

fn assistant(state: &AppState, task: Task) -> Vec<Card> {
    let page = state.assistant_page(task);
    let mut head = vec![
        with_help(text("intro", page.intro), Some(page.term)),
        Item::Steps(Steps {
            id: "steps".to_owned(),
            steps: page
                .steps
                .iter()
                .enumerate()
                .map(|(index, step)| Step {
                    id: slug(step.name),
                    label: format!("{}. {}", index + 1, step.name),
                    current: step.current,
                    done: step.done,
                })
                .collect(),
        }),
    ];
    if let Some(advanced) = &page.advanced {
        head.push(buttons(
            "advanced",
            vec![model_button("advanced", advanced)],
        ));
    }
    let mut cards = vec![card("assistant", Some(page.title), head)];
    match &page.body {
        AssistantBody::Check(step) => cards.extend(check_step(step)),
        AssistantBody::Confirm(step) => cards.push(confirm_step(step)),
        AssistantBody::Working(step) => cards.push(working_step(step)),
        AssistantBody::Finished(step) => cards.push(finished_step(step)),
    }
    cards
}

fn check_id(item: CheckItem) -> &'static str {
    match item {
        CheckItem::Phone => "phone",
        CheckItem::PhoneRead => "phone-read",
        CheckItem::DiskAccess => "disk-access",
        CheckItem::StockFfu => "stock-ffu",
        CheckItem::DonorFfu => "donor-ffu",
        CheckItem::EmergencyFiles => "emergency-files",
    }
}

fn check_step(step: &CheckStep) -> Vec<Card> {
    let ids = unique(step.lines.iter().map(|line| check_id(line.item).to_owned()));
    let entries = step
        .lines
        .iter()
        .zip(ids)
        .map(|(line, id)| CheckEntry {
            id,
            state: match line.state {
                LineState::Done => CheckState::Done,
                LineState::Missing => CheckState::Missing,
                LineState::NotNeeded => CheckState::NotNeeded,
                LineState::Checking => CheckState::Checking,
                LineState::Unknown => CheckState::Unknown,
            },
            state_label: line.state.label().to_owned(),
            required: line.required,
            label: line.title.to_owned(),
            explanation: line.explanation.clone(),
            help: line.term.map(term_of),
            fraction: line.fraction.map(rounded),
            progress_text: line.progress_text.clone(),
            buttons: model_buttons(&line.buttons),
        })
        .collect();
    vec![
        card(
            "checklist",
            None,
            vec![Item::Checklist(Checklist {
                id: "checks".to_owned(),
                entries,
            })],
        ),
        card(
            "summary",
            None,
            vec![
                text("summary", step.summary.as_str()),
                buttons("next", vec![model_button("next", &step.next).main()]),
            ],
        ),
    ]
}

/// The box about sharing how custom flashes go, with what it is for and
/// what is sent.
fn share_items(share: bool) -> Vec<Item> {
    let sent: Vec<String> = content::SHARE_FLASH_RESULTS_SENT
        .iter()
        .map(|line| (*line).to_owned())
        .collect();
    vec![
        Item::Check(check(
            "share",
            content::SHARE_FLASH_RESULTS,
            share,
            Input::ShareFlashResults,
        )),
        hint("share-hint", content::SHARE_FLASH_RESULTS_WHY),
        Item::Details(Details {
            id: "share-details".to_owned(),
            title: "What is sent".to_owned(),
            items: vec![bullets("share-sent", &sent)],
        }),
    ]
}

fn confirm_step(step: &ConfirmStep) -> Card {
    let mut items = vec![
        strong("happens-title", step.happens_title),
        numbered("happens", &step.happens),
        toned("no-return", step.no_return.as_str(), Tone::Warning),
    ];
    if let Some(warning) = &step.warning {
        items.push(styled(
            "warning",
            warning.as_str(),
            TextRole::Strong,
            Tone::Warning,
        ));
    }
    items.push(strong("way-back-title", step.way_back_title));
    items.push(bullets("way-back", &step.way_back));
    items.push(Item::Details(Details {
        id: "details".to_owned(),
        title: step.details_title.to_owned(),
        items: vec![bullets("details", &step.details)],
    }));
    if let Some(share) = step.share {
        items.extend(share_items(share));
    }
    items.push(Item::Check(check(
        "read",
        step.read_label,
        step.read,
        Input::AssistantRead,
    )));
    if let Some(blocked) = step.start_blocked {
        items.push(hint("blocked", blocked));
    }
    items.push(buttons(
        "answer",
        vec![
            model_button("start", &step.start)
                .main()
                .because(step.start_blocked.map(str::to_owned)),
            model_button("back", &step.back),
        ],
    ));
    card("confirm", None, items)
}

fn working_step(step: &WorkingStep) -> Card {
    let mut items = vec![
        progress("progress", step.fraction, Some(step.step_line.clone())),
        text("phase", step.phase),
    ];
    // What the user has to do comes first: below the lines of the work it
    // was overlooked.
    if let Some(now) = &step.do_now {
        items.push(styled(
            "do-now",
            now.as_str(),
            TextRole::Strong,
            Tone::Warning,
        ));
    }
    if let Some(said) = &step.said {
        items.push(hint("said", said.as_str()));
    }
    if let Some(detail) = &step.detail {
        items.push(hint("detail", detail.as_str()));
    }
    items.push(bullets("rules", &step.rules));
    // The log has one switch, at the top of the window: no second one here.
    if let Some(cancel) = &step.cancel {
        items.push(buttons("buttons", vec![model_button("cancel", cancel)]));
    }
    card("working", None, items)
}

fn finished_step(step: &FinishedStep) -> Card {
    let mut items = vec![styled(
        "headline",
        step.headline,
        TextRole::Heading,
        if step.success { Tone::Good } else { Tone::Bad },
    )];
    items.extend(lines("said", &step.said, TextRole::Hint, Tone::Plain));
    if let Some(changed) = &step.changed {
        items.push(strong("changed", changed.as_str()));
    }
    items.push(strong("phone-title", step.phone_title));
    items.extend(lines(
        "phone-now",
        &step.phone_now,
        TextRole::Body,
        Tone::Plain,
    ));
    items.push(strong("next-title", step.next_title));
    items.push(numbered("next", &step.next));
    let mut row = model_buttons(&step.buttons);
    if step.success
        && let Some(first) = row.first_mut()
    {
        *first = first.clone().main();
    }
    items.push(buttons("buttons", row));
    card("finished", None, items)
}

// ----------------------------------------------------------------------
// Phone → Info
// ----------------------------------------------------------------------

/// What a page that needs a phone shows while none is used.
fn no_phone(state: &AppState) -> Vec<Card> {
    match &state.connection {
        Connection::NoPhone => vec![card(
            "no-phone",
            Some("No phone connected"),
            vec![text(
                "text",
                "Connect your Lumia with a USB cable. It is found by itself in every mode this \
                 tool knows, and this page shows what it tells about itself.",
            )],
        )],
        Connection::Choose => {
            let ids = unique(state.devices.iter().map(|device| slug(&device.socket)));
            vec![card(
                "choose-phone",
                Some(state.choice_reason()),
                vec![
                    text(
                        "text",
                        "Windows Phone Internals works with one phone at a time. Choose the one \
                         to work with:",
                    ),
                    Item::List(List {
                        id: "phones".to_owned(),
                        rows: state
                            .devices
                            .iter()
                            .zip(ids)
                            .map(|(device, id)| ListRow {
                                id,
                                items: vec![
                                    text(
                                        "phone",
                                        format!("{} (socket {})", device.describe(), device.socket),
                                    ),
                                    buttons(
                                        "use",
                                        vec![
                                            command(
                                                "use",
                                                "Use this phone",
                                                Command::UsePhone(device.socket.clone()),
                                            )
                                            .enabled_if(state.can_start()),
                                        ],
                                    ),
                                ],
                            })
                            .collect(),
                    }),
                ],
            )]
        }
        Connection::Failed { device, error } => vec![card(
            "phone-failed",
            Some("The phone could not be opened"),
            vec![
                text("phone", device.describe()),
                toned("error", error.as_str(), Tone::Bad),
                buttons(
                    "retry",
                    vec![
                        command("retry", "Try again", Command::Refresh)
                            .enabled_if(state.can_start()),
                    ],
                ),
            ],
        )],
        Connection::Connected { .. } => Vec::new(),
    }
}

fn info(state: &AppState) -> Vec<Card> {
    let Connection::Connected { mode, .. } = &state.connection else {
        return no_phone(state);
    };
    let Some(page) = &state.info else {
        return vec![card(
            "reading",
            Some(mode_title(*mode)),
            vec![progress(
                "reading",
                None,
                Some("Reading the phone...".to_owned()),
            )],
        )];
    };
    let mut cards = Vec::new();
    if let Some(reason) = &page.incomplete {
        let mut items = vec![toned(
            "text",
            format!(
                "The phone stopped answering while its info was read, so this page is not \
                 complete: {reason}"
            ),
            Tone::Warning,
        )];
        if page.silent {
            items.push(toned("advice", silent_phone_advice(), Tone::Warning));
        }
        cards.push(card("incomplete", None, items));
    }
    let ids = unique(
        page.sections
            .iter()
            .map(|section| format!("section-{}", slug(&section.title))),
    );
    for (section, id) in page.sections.iter().zip(ids) {
        cards.push(info_section(&id, section));
    }
    let mut row =
        vec![command("read", "Read again", Command::Refresh).enabled_if(state.can_start())];
    if !page.log_files.is_empty() {
        row.push(
            button(
                "save-logs",
                "Save device logs...",
                pick_with(
                    folder_dialog("Select the folder for the device logs"),
                    Input::LogsFolder,
                ),
            )
            .enabled_if(state.can_start()),
        );
    }
    cards.push(card("actions", None, vec![buttons("actions", row)]));
    cards
}

fn info_section(id: &str, section: &Section) -> Card {
    let mut items = lines("intro", &section.intro, TextRole::Body, Tone::Plain);
    if !section.rows.is_empty() {
        items.push(rows(
            "rows",
            section
                .rows
                .iter()
                .map(|row| {
                    (
                        row.label.clone(),
                        row.value.clone(),
                        tone_of(row.tone),
                        false,
                    )
                })
                .collect(),
        ));
    }
    items.extend(lines("note", &section.notes, TextRole::Hint, Tone::Plain));
    card(id, Some(&section.title), items)
}

// ----------------------------------------------------------------------
// Phone → Manual mode
// ----------------------------------------------------------------------

fn manual_mode(state: &AppState) -> Vec<Card> {
    let (Connection::Connected { mode, .. }, Some(screen)) =
        (&state.connection, state.mode_screen())
    else {
        return no_phone(state);
    };
    let mut head = vec![text(
        "mode",
        format!("The phone is in {} mode.", mode_title(*mode)),
    )];
    if let Some(no_choices) = screen.no_choices {
        head.push(text("no-choices", no_choices));
    }
    let mut cards = vec![card("manual-mode", Some("Manual mode"), head)];
    let ids = unique(screen.choices.iter().map(|choice| name_of(&choice.target)));
    for (choice, id) in screen.choices.iter().zip(ids) {
        cards.push(card(
            &id,
            None,
            vec![
                buttons(
                    "switch",
                    vec![
                        command("switch", choice.title, Command::Switch(choice.target))
                            .main()
                            .enabled_if(state.can_start()),
                    ],
                ),
                text("description", choice.description.as_str()),
            ],
        ));
    }
    let offers_label = screen
        .choices
        .iter()
        .any(|choice| choice.target == Target::Mode(Mode::Label));
    if offers_label {
        cards.push(test_mode_package(state));
    }
    if !screen.warnings.is_empty() {
        cards.push(card(
            "warnings",
            None,
            screen
                .warnings
                .iter()
                .enumerate()
                .map(|(index, (label, text))| {
                    note(&format!("warning-{index}"), label, *text, Tone::Bad)
                })
                .collect(),
        ));
    }
    cards
}

/// The Test Mode package for label mode, on the Manual mode page.
fn test_mode_package(state: &AppState) -> Card {
    card(
        "test-mode-package",
        Some("Test Mode package"),
        vec![
            text(
                "text",
                "Some phones load Label mode from a Test Mode package (Secure WIM) over USB. \
                 The package for the firmware of the phone is taken from the repository; when \
                 it has none, select one here before you switch.",
            ),
            choose(
                state,
                "package",
                "Select the Test Mode package...",
                state.test_mode_package.as_deref(),
                FileChoice::TestModePackage,
                Some(PageCommand::ChooseTestModePackage(None)),
            ),
        ],
    )
}

// ----------------------------------------------------------------------
// The pieces of the pages with files
// ----------------------------------------------------------------------

/// A button that asks for a file, the file that was chosen, and a button
/// that takes the choice back when `clear` is given.
fn choose(
    state: &AppState,
    id: &str,
    label: &str,
    chosen: Option<&Path>,
    choice: FileChoice,
    clear: Option<PageCommand>,
) -> Item {
    file_row(
        id,
        None,
        chosen,
        vec![button("choose", label, pick(choice)).enabled_if(state.can_start())],
        clear.map(|clear| command("clear", "Clear", page(clear)).enabled_if(state.can_start())),
    )
}

/// What is missing and what to know, and the button that starts.
fn start(
    state: &AppState,
    readiness: &Readiness,
    phone_line: Option<String>,
    label: &str,
    command_of: PageCommand,
) -> Vec<Item> {
    let mut items = Vec::new();
    for (index, blocker) in readiness.blockers.iter().enumerate() {
        // The line about the phone says these two itself.
        if blocker != CONNECT_FIRST && Some(blocker) != phone_line.as_ref() {
            items.push(hint(&format!("blocker-{index}"), blocker.as_str()));
        }
    }
    items.extend(lines(
        "note",
        &readiness.notes,
        TextRole::Body,
        Tone::Warning,
    ));
    if let Some(line) = phone_line {
        items.push(text("phone-line", line));
    }
    items.push(buttons(
        "start",
        vec![
            command("start", label, page(command_of))
                .main()
                .enabled_if(readiness.ready() && state.can_start())
                .because(readiness.blockers.first().cloned()),
        ],
    ));
    items
}

/// A link to LumiaDB under a file field, with what its download says.
fn firmware_link(id: &str, link: &FirmwareLink) -> Vec<Item> {
    let mut items = vec![buttons(
        &format!("{id}-find"),
        vec![model_button("find", &link.button).link()],
    )];
    match (link.fraction, &link.status) {
        (Some(fraction), status) => items.push(progress(
            &format!("{id}-download"),
            Some(fraction),
            status.clone(),
        )),
        (None, Some(status)) => items.push(hint(&format!("{id}-download"), status.as_str())),
        (None, None) => {}
    }
    items
}

fn ffu_summary(choice: &FfuChoice) -> Vec<Item> {
    match choice {
        FfuChoice::None => Vec::new(),
        FfuChoice::Reading(path) => vec![progress(
            "image-reading",
            None,
            Some(format!("Reading {}...", path.display())),
        )],
        FfuChoice::Failed { path, error } => vec![
            mono("image-path", path_text(path)),
            toned("image-error", error.as_str(), Tone::Bad),
        ],
        FfuChoice::Read(summary) => summary_rows(summary),
    }
}

fn summary_rows(summary: &FfuSummary) -> Vec<Item> {
    let row = |label: &str, value: String| (label.to_owned(), value, Tone::Plain, false);
    let mut items = vec![rows(
        "image-summary",
        vec![
            row("File", path_text(&summary.path)),
            row("Platform", summary.platform_id.clone()),
            row(
                "Firmware version",
                summary
                    .firmware
                    .clone()
                    .unwrap_or_else(|| "Not in the image".to_owned()),
            ),
            row(
                "OS version",
                summary
                    .os_version
                    .clone()
                    .unwrap_or_else(|| "Not found".to_owned()),
            ),
            row("Size", human_size(summary.size)),
            row(
                "Partitions",
                format!(
                    "{} in the image, {} in the partition table",
                    summary
                        .partitions
                        .iter()
                        .filter(|partition| partition.present)
                        .count(),
                    summary.partitions.len()
                ),
            ),
        ],
    )];
    if summary.partial {
        items.push(toned(
            "image-partial",
            "This image was only downloaded in part.",
            Tone::Bad,
        ));
    }
    items
}

// ----------------------------------------------------------------------
// Platform → Flash, Dump, Backup
// ----------------------------------------------------------------------

const FFU: Option<(&str, &[&str])> = Some(("FFU image", &["ffu"]));

fn flash(state: &AppState) -> Vec<Card> {
    let flash_check = state.flash_check();
    let mut items = vec![
        text("text", FLASH_WARNING),
        file_row(
            "image",
            None,
            None,
            vec![
                button(
                    "choose",
                    "Select the FFU-file to flash to the phone...",
                    pick_with(open_dialog("Select the FFU-file", FFU), Input::FlashImage),
                )
                .enabled_if(state.can_start()),
            ],
            None,
        ),
    ];
    items.extend(ffu_summary(&state.flash.image));
    match &flash_check.fit {
        Some(Fit::Fits) => items.push(toned(
            "fit",
            "The image is made for the platform of this phone.",
            Tone::Good,
        )),
        Some(Fit::Unknown) => items.push(text(
            "fit",
            "The phone tells its platform in Flash mode. The image is compared with it before \
             anything is written.",
        )),
        Some(Fit::Differs { .. }) | None => {}
    }
    for (index, blocker) in flash_check.blockers.iter().enumerate() {
        if blocker != CONNECT_FIRST {
            items.push(hint(&format!("blocker-{index}"), blocker.as_str()));
        }
    }
    if !flash_check.warnings.is_empty() {
        items.extend(lines(
            "warning",
            &flash_check.warnings,
            TextRole::Body,
            Tone::Warning,
        ));
        let mut anyway = check(
            "anyway",
            "Flash anyway",
            state.flash.anyway,
            Input::FlashAnyway,
        );
        anyway.enabled = state.can_start();
        items.push(Item::Check(anyway));
    }
    items.push(text("phone-line", flash_check.phone_line));
    items.push(buttons(
        "start",
        vec![
            command("start", "Flash FFU image", Command::StartFlash)
                .main()
                .enabled_if(flash_check.can_start && state.can_start())
                .because(flash_check.blockers.first().cloned()),
        ],
    ));
    let mut cards = vec![card("flash", Some("Flash original FFU"), items)];
    cards.extend(custom_flashes(state));
    cards
}

fn dump(state: &AppState) -> Vec<Card> {
    let mut items = vec![
        text(
            "text",
            "You can select a source FFU-file and extract its partitions, for example the EFIESP \
             partition and the MainOS partition, to a folder. Each partition is written to a \
             file with its name. Compressed partitions take less space, but cannot be mounted.",
        ),
        file_row(
            "image",
            None,
            None,
            vec![
                button(
                    "choose",
                    "Select the source FFU-file...",
                    pick_with(open_dialog("Select the FFU-file", FFU), Input::DumpImage),
                )
                .enabled_if(state.can_start()),
            ],
            None,
        ),
    ];
    items.extend(ffu_summary(&state.dump.image));
    if let Some(summary) = state.dump.image.summary() {
        items.push(strong("partitions-title", "Partitions to dump"));
        let present: Vec<_> = summary
            .partitions
            .iter()
            .filter(|partition| partition.present)
            .collect();
        let ids = unique(present.iter().map(|partition| slug(&partition.name)));
        items.push(Item::List(List {
            id: "partitions".to_owned(),
            rows: present
                .iter()
                .zip(ids)
                .map(|(partition, id)| {
                    let mut included = check(
                        "include",
                        format!("{} ({})", partition.name, human_size(partition.size)),
                        !state.dump.skipped.contains(&partition.name),
                        Input::DumpPartition(partition.name.clone()),
                    );
                    included.enabled = state.can_start();
                    ListRow {
                        id,
                        items: vec![Item::Check(included)],
                    }
                })
                .collect(),
        }));
    }
    let mut compress = check(
        "compress",
        "Compress partitions",
        state.dump.compress,
        Input::DumpCompress,
    );
    compress.enabled = state.can_start();
    items.push(Item::Check(compress));
    items.push(file_row(
        "folder",
        None,
        state.dump.folder.as_deref(),
        vec![
            button(
                "choose",
                "Select the target folder...",
                pick_with(folder_dialog("Select the target folder"), Input::DumpFolder),
            )
            .enabled_if(state.can_start()),
        ],
        None,
    ));
    items.push(buttons(
        "start",
        vec![
            command("start", "Dump partitions", Command::StartDump)
                .main()
                .enabled_if(state.can_start() && state.dump_ready()),
        ],
    ));
    vec![card("dump", Some("Dump ROM"), items)]
}

fn backup(state: &AppState) -> Vec<Card> {
    let connected = state.mode().is_some();
    let no_way = state.no_way_to(Mode::BootManager);
    let items = vec![
        text(
            "text",
            "Reads the partition table (GPT) of the phone and saves it as an XML partition \
             list. The phone is switched to the boot manager for this, unless its flash \
             application gives the table itself.",
        ),
        file_row(
            "file",
            None,
            state.backup.xml.as_deref(),
            vec![
                button(
                    "choose",
                    "Select the target-file for the partition table...",
                    pick_with(
                        save_dialog(
                            "Select the target-file for the partition table",
                            Some(("XML partition list", &["xml"])),
                            "Partitions.xml",
                        ),
                        Input::BackupFile,
                    ),
                )
                .enabled_if(state.can_start()),
            ],
            None,
        ),
        text(
            "phone-line",
            match &no_way {
                Some(line) => line.as_str(),
                None if connected => {
                    "When you continue, the partition table will be read from the phone."
                }
                None => CONNECT_FIRST,
            },
        ),
        buttons(
            "start",
            vec![
                command("start", "Save partition table", Command::StartBackup)
                    .main()
                    .enabled_if(
                        state.can_start()
                            && connected
                            && no_way.is_none()
                            && state.backup.xml.is_some(),
                    )
                    .because(if connected {
                        no_way.clone()
                    } else {
                        Some(CONNECT_FIRST.to_owned())
                    }),
            ],
        ),
    ];
    let mut cards = vec![card(
        "partition-table",
        Some("Backup partition table"),
        items,
    )];
    cards.extend(backups(state));
    cards
}

/// The three backups in mass storage mode.
fn backups(state: &AppState) -> Vec<Card> {
    let backup_start = |kind: BackupKind| {
        let mut readiness = state.backup_readiness(kind);
        readiness.notes.push(raw_disk_note(state.can_elevate));
        start(
            state,
            &readiness,
            Some(state.phone_line(
                Mode::MassStorage,
                "a backup will be made from the selected partitions",
                "make a backup",
            )),
            "Backup phone",
            PageCommand::StartBackup(kind),
        )
    };

    let mut archive = vec![
        text("text", content::BACKUP_MASS_STORAGE),
        choose(
            state,
            "archive",
            "Select the target-file for backup...",
            state.backup_files.archive.as_deref(),
            FileChoice::BackupArchive,
            None,
        ),
    ];
    archive.extend(backup_start(BackupKind::Archive));

    let mut files = vec![text("text", content::BACKUP_SEPARATE)];
    for part in [Part::Efiesp, Part::MainOs, Part::Data] {
        files.push(choose(
            state,
            &name_of(&part),
            match part {
                Part::Efiesp => "Select the target-file for backup of the EFIESP partition...",
                Part::MainOs => "Select the target-file for backup of the MainOS partition...",
                Part::Data => "Select the target-file for backup of the Data partition...",
            },
            state
                .backup_files
                .parts
                .get(part)
                .map(|path| path.as_path()),
            FileChoice::BackupPart(part),
            Some(PageCommand::ChooseBackupPart(part, None)),
        ));
    }
    files.extend(backup_start(BackupKind::Files));

    let mut provisioning = vec![
        text(
            "text",
            content::BACKUP_MASS_STORAGE.replace(
                "a backup of the phone",
                "a backup of the phone provisioned partitions",
            ),
        ),
        choose(
            state,
            "archive",
            "Select the target-file for backup...",
            state.backup_files.provisioning.as_deref(),
            FileChoice::ProvisioningArchive,
            None,
        ),
    ];
    provisioning.extend(backup_start(BackupKind::Provisioning));

    vec![
        card("backup-archive", Some("Backup to archive"), archive),
        card("backup-files", Some("Backup separate partitions"), files),
        card(
            "backup-provisioning",
            Some("Backup provisioned partitions"),
            provisioning,
        ),
    ]
}

/// The custom ROM and the separate partitions of the Flash page.
fn custom_flashes(state: &AppState) -> Vec<Card> {
    let mut rom = vec![
        text("text", content::CUSTOM_ROM),
        note("note", "NOTE:", content::CUSTOM_ROM_NOTE, Tone::Plain),
        choose(
            state,
            "rom",
            "Select the source-file to flash to the phone...",
            state.custom_flash.rom.as_deref(),
            FileChoice::Rom,
            None,
        ),
    ];
    rom.extend(start(
        state,
        &state.custom_flash_readiness(true),
        Some(state.phone_line(
            Mode::Flash,
            "the Custom ROM will be flashed",
            "flash the Custom ROM",
        )),
        "Flash custom ROM",
        PageCommand::StartRom,
    ));

    let mut parts = vec![text("text", content::FLASH_SEPARATE)];
    for part in [Part::Efiesp, Part::MainOs, Part::Data] {
        parts.push(choose(
            state,
            &name_of(&part),
            match part {
                Part::Efiesp => "Select the source-file to flash to the EFIESP partition...",
                Part::MainOs => "Select the source-file to flash to the MainOS partition...",
                Part::Data => "Select the source-file to flash to the Data partition...",
            },
            state
                .custom_flash
                .parts
                .get(part)
                .map(|path| path.as_path()),
            FileChoice::FlashPart(part),
            Some(PageCommand::ChooseFlashPart(part, None)),
        ));
    }
    parts.extend(start(
        state,
        &state.custom_flash_readiness(false),
        Some(state.phone_line(
            Mode::Flash,
            "the selected partitions will be flashed",
            "flash selected partitions",
        )),
        "Flash partitions",
        PageCommand::StartPartitions,
    ));

    vec![
        card("custom-rom", Some("Flash Custom ROM"), rom),
        card("flash-partitions", Some("Flash separate partitions"), parts),
        card(
            "flash-mmos",
            Some("Flash MMOS"),
            vec![hint("text", content::MMOS_NOT_AVAILABLE)],
        ),
    ]
}

// ----------------------------------------------------------------------
// Unlock → Unlock bootloader, Restore bootloader
// ----------------------------------------------------------------------

/// The link to the assistant, on the pages it stands for.
fn assistant_link(task: Task) -> Card {
    card(
        "assistant-link",
        None,
        vec![
            hint("note", ASSISTANT_NOTE),
            buttons(
                "open",
                vec![command("open", ASSISTANT_LINK, Command::Navigate(task.screen())).link()],
            ),
        ],
    )
}

/// The "General info" of the original, and the button that reads it.
fn general_info(state: &AppState) -> Card {
    let connected = state.mode().is_some();
    let no_way = state.no_way_to(Mode::Flash);
    let read = |label: &str| {
        command("read", label, page(PageCommand::ReadPhone))
            .enabled_if(state.can_start() && connected && no_way.is_none())
            .because(if connected {
                no_way.clone()
            } else {
                Some(CONNECT_FIRST.to_owned())
            })
    };
    let items = match &state.unlock.facts {
        None => {
            let mut items = vec![text(
                "text",
                "Windows Phone Internals first looks at the phone: which bootloader it has, its \
                 platform and the hash of its root key. The phone is switched to Flash mode for \
                 that; nothing on it is changed.",
            )];
            if !connected {
                items.push(text("connect", CONNECT_FIRST));
            }
            if let Some(line) = &no_way {
                items.push(text("no-way", line.as_str()));
            }
            items.push(buttons("read", vec![read("Read the phone").main()]));
            items
        }
        Some(facts) => {
            let row = |label: &str, value: &str, monospace: bool| {
                (label.to_owned(), value.to_owned(), Tone::Plain, monospace)
            };
            vec![
                rows(
                    "facts",
                    vec![
                        row("Operating mode", mode_title(facts.mode), false),
                        row(
                            "Bootloader",
                            if facts.spec_b {
                                "Spec B (SecureBoot Unlock V2)"
                            } else {
                                "Spec A (SecureBoot Unlock V1)"
                            },
                            false,
                        ),
                        row(
                            "Platform",
                            facts.platform_id.as_deref().unwrap_or("Unknown"),
                            false,
                        ),
                        row(
                            "Root Key Hash",
                            facts.root_key_hash.as_deref().unwrap_or("Unknown"),
                            true,
                        ),
                        row(
                            "Unlocked before",
                            if facts.unlock_stopped {
                                "Started, not finished"
                            } else if facts.already_unlocked {
                                "Yes"
                            } else {
                                "No"
                            },
                            false,
                        ),
                    ],
                ),
                buttons("read", vec![read("Read again")]),
            ]
        }
    };
    card("general-info", Some("General info"), items)
}

/// Where the FFU image for the phone comes from, and the link that
/// downloads it.
fn profile_row(state: &AppState, label: &str) -> Vec<Item> {
    let from_repository = state.unlock.profile.is_none() && state.profile_ffu().is_some();
    let mut items = vec![choose(
        state,
        "profile",
        label,
        state.profile_ffu().map(|path| path.as_path()),
        FileChoice::Profile,
        None,
    )];
    if from_repository {
        items.push(hint("profile-source", "Found on this computer."));
    }
    items.extend(firmware_link("profile", &state.firmware_link(false)));
    items
}

fn mounted_row(state: &AppState) -> Vec<Item> {
    vec![
        text(
            "mounted-text",
            "In Mass Storage mode the volumes of the phone are read from the partitions of its \
             disk. To change the files where your system mounts them instead, select the folder \
             of MainOS (with the folder EFIESP in it).",
        ),
        choose(
            state,
            "mounted",
            "Select the folder with the mounted volumes...",
            state.unlock.mounted.as_deref(),
            FileChoice::Mounted,
            Some(PageCommand::ChooseMounted(None)),
        ),
    ]
}

fn loaders_row(state: &AppState) -> Item {
    choose(
        state,
        "loaders",
        "Select the folder with Lumia Emergency Flash Loaders...",
        state.loaders().map(std::path::PathBuf::as_path),
        FileChoice::Loaders,
        None,
    )
}

fn unlock_bootloader(state: &AppState) -> Vec<Card> {
    let mut cards = vec![assistant_link(Task::Unlock), general_info(state)];
    if let Some(facts) = &state.unlock.facts {
        let mut items = Vec::new();
        let title = if facts.spec_b {
            items.push(text("text", content::UNLOCK_V2));
            for (index, warning) in content::UNLOCK_V2_WARNINGS.iter().enumerate() {
                items.push(note(
                    &format!("warning-{index}"),
                    "Warning:",
                    *warning,
                    Tone::Bad,
                ));
            }
            "SecureBoot Unlock V2"
        } else {
            items.push(text("text", content::UNLOCK_V1));
            "SecureBoot Unlock V1"
        };
        items.extend(profile_row(state, "Select your FFU-image..."));
        if state.needs_donor() {
            items.push(text("donor-text", content::DONOR_NEEDED));
            items.push(choose(
                state,
                "donor",
                "Select an FFU-image with supported OS-version...",
                state.donor_ffu().map(|path| path.as_path()),
                FileChoice::Donor,
                None,
            ));
            items.extend(firmware_link("donor", &state.firmware_link(true)));
        }
        if facts.spec_b {
            items.push(text(
                "programmer-text",
                "You will also need an emergency programmer for your phone.",
            ));
            items.push(choose(
                state,
                "programmer",
                "Select the EDE-file for your phone...",
                state.programmer().map(|path| path.as_path()),
                FileChoice::Programmer,
                None,
            ));
        } else {
            items.push(loaders_row(state));
            items.push(text("sbl3-text", content::SBL3));
            items.push(choose(
                state,
                "sbl3",
                "Optionally select an FFU-image or raw image with an Engineering SBL3 \
                 partition...",
                state.unlock.sbl3.as_deref(),
                FileChoice::Sbl3,
                Some(PageCommand::ChooseSbl3(None)),
            ));
        }
        items.extend(mounted_row(state));
        items.extend(start(
            state,
            &state.unlock_readiness(false),
            None,
            "Unlock",
            PageCommand::StartUnlock,
        ));
        cards.push(card("unlock", Some(title), items));
    }
    cards.push(images_card(state, ImageCard::Unlock));
    cards
}

fn restore_bootloader(state: &AppState) -> Vec<Card> {
    let mut cards = vec![assistant_link(Task::Restore), general_info(state)];
    let Some(facts) = &state.unlock.facts else {
        return cards;
    };
    let mut items = vec![text("text", content::RESTORE_BOOT)];
    if facts.spec_b {
        items.push(styled(
            "secure-boot-title",
            "Restore SecureBoot",
            TextRole::Title,
            Tone::Plain,
        ));
        items.push(text("secure-boot-text", content::RESTORE_SECURE_BOOT));
    }
    items.extend(profile_row(state, "Select your FFU-image..."));
    if state.profile_ffu().is_none() {
        items.push(note(
            "profile-missing",
            "WARNING:",
            "No valid profile-FFU could be found. Go to the Download page in this tool and add \
             an existing FFU-file for your phone to the repository, or select one above.",
            Tone::Bad,
        ));
    }
    if !facts.spec_b {
        items.push(text(
            "loaders-text",
            "You should also select a folder where you have Lumia Emergency Flash Loaders. This \
             tool will try to select the Loader that is suitable for your phone.",
        ));
        items.push(loaders_row(state));
    }
    items.extend(mounted_row(state));
    items.extend(start(
        state,
        &state.unlock_readiness(true),
        None,
        "Continue",
        PageCommand::StartRestore,
    ));
    cards.push(card("restore", Some("Resources for boot restore"), items));
    cards
}

// ----------------------------------------------------------------------
// Unlock → Enable root access, Disable root access
// ----------------------------------------------------------------------

fn root_readiness(state: &AppState) -> Readiness {
    let mut readiness = Readiness::default();
    if state.mode().is_none() {
        readiness.blockers.push(CONNECT_FIRST.to_owned());
    }
    if state.unlock.mounted.is_none() {
        readiness.notes.push(raw_disk_write_note(state.can_elevate));
    }
    match &state.unlock.facts {
        // Known: the switch to mass storage mode would refuse.
        Some(facts) if !facts.spec_b && facts.already_unlocked && !facts.engineering_sbl3 => {
            readiness
                .blockers
                .push(content::NO_ROOT_ON_THIS_PHONE.to_owned());
        }
        Some(facts) if !facts.spec_b && !facts.engineering_sbl3 => {
            readiness.notes.push(content::ROOT_ON_SPEC_A.to_owned());
        }
        _ => {}
    }
    readiness
}

fn enable_root_access(state: &AppState) -> Vec<Card> {
    let mut items = vec![text("text", content::ROOT_ON_PHONE)];
    items.extend(mounted_row(state));
    items.extend(start(
        state,
        &root_readiness(state),
        Some(state.phone_line(
            Mode::MassStorage,
            "Root Access will be enabled",
            "enable Root Access",
        )),
        "Unlock phone",
        PageCommand::EnableRoot,
    ));
    vec![
        card("root", Some("Enable Root Access directly on phone"), items),
        images_card(state, ImageCard::Root),
    ]
}

fn disable_root_access(state: &AppState) -> Vec<Card> {
    let mut items = vec![
        text("text", content::UNDO_ROOT),
        note("warning", "Warning:", content::UNDO_ROOT_WARNING, Tone::Bad),
    ];
    items.extend(mounted_row(state));
    items.extend(start(
        state,
        &root_readiness(state),
        Some(state.phone_line(
            Mode::MassStorage,
            "Root Access will be disabled",
            "disable Root Access",
        )),
        "Disable Root Access",
        PageCommand::DisableRoot,
    ));
    vec![card(
        "root",
        Some("Disable Root Access directly on phone"),
        items,
    )]
}

fn images_card(state: &AppState, card_of: ImageCard) -> Card {
    let form = state.image_form(card_of);
    let (title, intro) = match card_of {
        ImageCard::Root => ("Enable Root Access on ROM images", content::ROOT_ON_IMAGES),
        ImageCard::Unlock => (
            "Unlock the bootloader on ROM images",
            "The bootloader patch can also be put on ROM images: the EFIESP partition and, \
             optionally, the MainOS partition, dumped from an FFU file on the Dump page or \
             mounted by a tool like OSFMount. Flash the images to the phone afterwards on the \
             Flash page.",
        ),
    };
    let mut items = vec![
        text("text", intro),
        note(
            "warning",
            "WARNING:",
            content::IMAGES_SPEC_A_ONLY,
            Tone::Bad,
        ),
    ];
    for (file, label, chosen) in [
        (ImageFile::Efiesp, "EFIESP", form.efiesp.as_deref()),
        (ImageFile::MainOs, "MainOS", form.main_os.as_deref()),
    ] {
        items.push(file_row(
            &name_of(&file),
            Some(label),
            chosen,
            vec![
                button(
                    "image",
                    "Image file...",
                    pick(FileChoice::Image(card_of, file, false)),
                )
                .enabled_if(state.can_start()),
                button(
                    "mounted",
                    "Mounted folder...",
                    pick(FileChoice::Image(card_of, file, true)),
                )
                .enabled_if(state.can_start()),
            ],
            Some(
                command(
                    "clear",
                    "Clear",
                    page(PageCommand::ChooseImage(card_of, file, None)),
                )
                .enabled_if(state.can_start()),
            ),
        ));
    }
    // The patch for Root Access also covers bootarm.efi, which a donor does not replace.
    if card_of == ImageCard::Unlock {
        items.push(text(
            "donor-text",
            "Optionally, an FFU-image whose boot files replace those of EFIESP, when its OS \
             version is not supported:",
        ));
        items.push(choose(
            state,
            "donor",
            "Select an FFU-image with supported OS-version...",
            form.donor.as_deref(),
            FileChoice::Image(card_of, ImageFile::Donor, false),
            Some(PageCommand::ChooseImage(card_of, ImageFile::Donor, None)),
        ));
    }
    items.extend(start(
        state,
        &state.image_readiness(card_of),
        None,
        "Unlock images",
        PageCommand::StartImages(card_of),
    ));
    card("images", Some(title), items)
}

// ----------------------------------------------------------------------
// Platform → Download
// ----------------------------------------------------------------------

fn download(state: &AppState) -> Vec<Card> {
    let mut cards = vec![download_search(state)];
    cards.extend(download_results(state));
    cards.extend(download_list(state));
    cards.push(repository(state));
    cards.push(card(
        "sharing",
        Some("Shared flashing profiles"),
        share_items(state.lumiadb.share),
    ));
    cards
}

fn field(id: &str, label: &str, example: &str, value: &str, input: Input) -> Item {
    Item::Field(Field {
        id: id.to_owned(),
        label: label.to_owned(),
        text: value.to_owned(),
        placeholder: Some(example.to_owned()),
        enabled: true,
        action: Action::input(input),
    })
}

/// The phone to look up, how and where to download, and the two buttons.
/// None of it waits for the phone: a download runs next to an operation.
fn download_search(state: &AppState) -> Card {
    let form = &state.lumiadb;
    let mut items = vec![
        text("text", content::DOWNLOAD),
        field(
            "product-type",
            "Product type",
            "RM-1077",
            &form.product_type,
            Input::ProductType,
        ),
        field(
            "product-code",
            "Product code",
            "059X159",
            &form.product_code,
            Input::ProductCode,
        ),
        hint("fields-hint", content::DOWNLOAD_FIELDS),
        Item::Check(check(
            "partial",
            "Download only the needed part of an FFU-file",
            form.partial,
            Input::DownloadPartial,
        )),
        hint("partial-hint", content::DOWNLOAD_PARTIAL),
        file_row(
            "folder",
            Some("Download folder:"),
            form.folder.as_deref(),
            vec![button(
                "choose",
                "Choose another folder...",
                pick(FileChoice::DownloadFolder),
            )],
            None,
        ),
        buttons(
            "search",
            vec![
                command("search", "Search", lumiadb(LumiadbCommand::Search))
                    .enabled_if(!form.searching),
                command(
                    "download-all",
                    "Download all",
                    lumiadb(LumiadbCommand::DownloadAll),
                )
                .main()
                .enabled_if(!form.searching),
            ],
        ),
    ];
    if let Some(status) = &form.status {
        items.push(if form.searching {
            progress("status", None, Some(status.clone()))
        } else {
            text("status", status.as_str())
        });
    }
    card("search", Some("Download"), items)
}

/// What the last search found, to tick and download.
fn download_results(state: &AppState) -> Option<Card> {
    let form = &state.lumiadb;
    if form.found.is_empty() {
        return None;
    }
    let mut items = Vec::new();
    for (kind, id, heading) in [
        (FoundKind::Ffu, "ffu", "FFU-files, newest first"),
        (FoundKind::Emergency, "emergency", "Emergency files"),
        (FoundKind::Sbl3, "sbl3", "Engineering SBL3"),
    ] {
        let found: Vec<_> = form
            .found
            .iter()
            .enumerate()
            .filter(|(_, row)| row.file.kind == kind)
            .collect();
        if found.is_empty() {
            continue;
        }
        items.push(strong(&format!("{id}-title"), heading));
        let ids = unique(found.iter().map(|(_, row)| slug(&row.file.name)));
        items.push(Item::List(List {
            id: id.to_owned(),
            rows: found
                .iter()
                .zip(ids)
                .map(|((index, row), id)| {
                    let mut items = vec![Item::Check(check(
                        "select",
                        row.file.name.as_str(),
                        row.selected,
                        Input::FoundFile(*index),
                    ))];
                    if let Some(size) = row.size {
                        items.push(hint("size", human_size(size)));
                    }
                    ListRow { id, items }
                })
                .collect(),
        }));
    }
    items.push(buttons(
        "download",
        vec![
            command(
                "download-selected",
                "Download selected",
                lumiadb(LumiadbCommand::DownloadSelected),
            )
            .main()
            .enabled_if(form.any_selected()),
        ],
    ));
    Some(card("results", Some("Search results"), items))
}

/// The downloads: those that wait or run, and those that have ended.
fn download_list(state: &AppState) -> Option<Card> {
    let form = &state.lumiadb;
    if form.downloads.is_empty() {
        return None;
    }
    let mut items = vec![
        hint(
            "text",
            "The files are downloaded one after the other, also while you look at another page. \
             A download that was stopped or that failed goes on where it was when it is started \
             again.",
        ),
        Item::List(List {
            id: "downloads".to_owned(),
            rows: form.downloads.iter().map(download_row).collect(),
        }),
    ];
    if form.any_finished() {
        items.push(buttons(
            "clear",
            vec![command(
                "clear-finished",
                "Clear finished",
                lumiadb(LumiadbCommand::ClearFinished),
            )],
        ));
    }
    Some(card("downloads", Some("Downloads"), items))
}

fn download_row(row: &DownloadRow) -> ListRow {
    let mut items = vec![strong("name", row.name.as_str())];
    if row.partial {
        items.push(hint("partial", "(needed part only)"));
    }
    let progress_text = Some(row.progress_text()).filter(|text| !text.is_empty());
    match &row.state {
        DownloadState::Done(_) => items.push(strong("state", "Done")),
        DownloadState::Failed(_) => {
            items.push(styled("state", "Failed", TextRole::Strong, Tone::Bad));
        }
        state if state.is_active() && *state != DownloadState::Waiting => {
            // Without a total there is no part to show, only that it runs.
            items.push(Item::Progress(super::Progress {
                id: "progress".to_owned(),
                fraction: row.fraction().map(rounded),
                label: Some(state.name().to_owned()),
                detail: progress_text.clone(),
            }));
        }
        state => items.push(strong("state", state.name())),
    }
    let shows_progress = matches!(items.last(), Some(Item::Progress(_)));
    if !shows_progress && let Some(progress_text) = progress_text {
        items.push(text("progress-text", progress_text));
    }
    if row.state.is_active() {
        items.push(buttons(
            "buttons",
            vec![
                command(
                    "stop",
                    if row.stopping { "Stopping..." } else { "Stop" },
                    lumiadb(LumiadbCommand::Stop(row.id)),
                )
                .enabled_if(!row.stopping),
            ],
        ));
    } else if matches!(row.state, DownloadState::Failed(_) | DownloadState::Stopped) {
        items.push(buttons(
            "buttons",
            vec![command(
                "restart",
                "Start again",
                lumiadb(LumiadbCommand::Restart(row.id)),
            )],
        ));
    }
    match &row.state {
        DownloadState::Done(said) => items.push(hint("said", said.as_str())),
        DownloadState::Failed(reason) => items.push(text("said", reason.as_str())),
        DownloadState::Stopped => {
            items.push(hint("said", "What arrived is kept in the download folder."))
        }
        _ => {}
    }
    ListRow {
        id: row.id.to_string(),
        items,
    }
}

fn repository(state: &AppState) -> Card {
    let mut items = vec![
        text("text", content::REPOSITORY),
        buttons(
            "add",
            [
                (
                    "add-ffu",
                    "Add existing FFU-file...",
                    FileChoice::RepositoryFfu,
                ),
                (
                    "add-secwim",
                    "Add existing Secure WIM-file...",
                    FileChoice::RepositorySecWim,
                ),
                (
                    "import-emergency",
                    "Import emergency files from folder...",
                    FileChoice::RepositoryEmergency,
                ),
            ]
            .into_iter()
            .map(|(id, label, choice)| {
                button(id, label, pick(choice)).enabled_if(state.can_start())
            })
            .collect(),
        ),
    ];
    let Some(list) = &state.download.list else {
        items.push(progress(
            "reading",
            None,
            Some("Reading the repository...".to_owned()),
        ));
        return card("repository", Some("Repository"), items);
    };
    items.extend(lines(
        "last-change",
        &list.last_change,
        TextRole::Hint,
        Tone::Plain,
    ));
    items.push(hint(
        "kept",
        match &list.file {
            Some(file) => format!("Kept in {}", file.display()),
            None => "Kept in memory for this run only.".to_owned(),
        },
    ));
    let remove_ffu: fn(String) -> RepoChange = RepoChange::RemoveFfu;
    let remove_sec_wim: fn(String) -> RepoChange = RepoChange::RemoveSecWim;
    let remove_emergency: fn(String) -> RepoChange = RepoChange::RemoveEmergency;
    for (id, heading, files, remove) in [
        ("ffus", "FFU-files", &list.ffus, remove_ffu),
        (
            "sec-wims",
            "Secure WIM-files",
            &list.sec_wims,
            remove_sec_wim,
        ),
        (
            "emergency",
            "Emergency programmers",
            &list.emergency,
            remove_emergency,
        ),
    ] {
        items.extend(repository_list(state, id, heading, files, remove));
    }
    card("repository", Some("Repository"), items)
}

fn repository_list(
    state: &AppState,
    id: &str,
    heading: &str,
    files: &[RepositoryFile],
    remove: fn(String) -> RepoChange,
) -> Vec<Item> {
    let mut items = vec![strong(&format!("{id}-title"), heading)];
    if files.is_empty() {
        items.push(hint(&format!("{id}-none"), "None."));
        return items;
    }
    let ids = unique(files.iter().map(|file| slug(&file.path)));
    items.push(Item::List(List {
        id: id.to_owned(),
        rows: files
            .iter()
            .zip(ids)
            .map(|(file, id)| ListRow {
                id,
                items: vec![
                    styled(
                        "path",
                        file.path.as_str(),
                        TextRole::Monospace,
                        if file.exists {
                            Tone::Plain
                        } else {
                            Tone::Warning
                        },
                    ),
                    hint(
                        "about",
                        if file.exists {
                            file.about.clone()
                        } else {
                            format!("{} (file is missing)", file.about)
                        },
                    ),
                    buttons(
                        "buttons",
                        vec![
                            command(
                                "remove",
                                "Remove",
                                page(PageCommand::ChangeRepository(remove(file.path.clone()))),
                            )
                            .enabled_if(state.can_start()),
                        ],
                    ),
                ],
            })
            .collect(),
    }));
    items
}
