//! Builds the [`Frame`]: the header, the navigation, the overlay and the
//! log, and the small pieces that the pages are made of.

use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;

use super::pages;
use super::{
    Action, Attention, Badge, Block, Button, ButtonRole, Buttons, Card, Check, Choice,
    ChoiceOption, DialogMode, Doc, FileDialog, FileFilter, FileRow, Frame, Input, Item, Log,
    LogLine, NavGroup, NavItem, Note, Overlay, OverlayKind, Page, PhoneLine, Progress, Row, Rows,
    Span, SpanStyle, Term, Text, TextRole, Tone,
};
use crate::content;
use crate::model::guide::{self, Does};
use crate::model::{
    Activity, AppState, Command, Connection, DialogKind, FileChoice, Stage, Task, UiMode,
};

/// Builds what a front end shows for a state.
pub fn frame(state: &AppState) -> Frame {
    let mode = state.preferences.mode;
    let mut badges = Vec::new();
    if state.demo {
        badges.push(Badge {
            id: "demo".to_owned(),
            text: "DEMO: simulated phone".to_owned(),
            tone: Tone::Warning,
        });
    }
    Frame {
        title: "Windows Phone Internals".to_owned(),
        phone_line: PhoneLine {
            text: state.phone_summary(),
            detail: match &state.connection {
                Connection::Connected { device, .. } => Some(device.describe()),
                _ => None,
            },
            busy: state.is_busy(),
        },
        badges,
        mode: mode_switch(state),
        navigation: navigation(state),
        status: status(state),
        page: Page {
            id: name_of(&state.screen),
            title: guide::nav_label(mode, state.screen)
                .unwrap_or(state.screen.title())
                .to_owned(),
            cards: pages::cards(state),
        },
        overlay: overlay(state),
        log: log(state),
        attention: attention(state),
    }
}

/// What the user has to do now by hand, while an operation waits for it.
fn attention(state: &AppState) -> Option<Attention> {
    let Activity::Busy(busy) = &state.activity else {
        return None;
    };
    let said = busy.manual_reset.as_deref()?;
    Some(Attention::of(state.requests_to_user, said))
}

// ----------------------------------------------------------------------
// The pieces
// ----------------------------------------------------------------------

/// The name of a value of the model in the data, as serde writes it:
/// `unlock_assistant` for a screen, `mode-flash` for a target. Used for ids,
/// so that they follow the names of the actions.
pub(super) fn name_of(value: &impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        Ok(serde_json::Value::Object(map)) => map
            .into_iter()
            .map(|(key, value)| match value {
                serde_json::Value::String(inner) => format!("{key}-{inner}"),
                _ => key,
            })
            .collect::<Vec<_>>()
            .join("-"),
        _ => String::new(),
    }
}

/// An id from a text: its letters and digits in lower case, with dashes.
pub(super) fn slug(text: &str) -> String {
    let mut id = String::new();
    for character in text.chars() {
        if character.is_alphanumeric() {
            id.extend(character.to_lowercase());
        } else if !id.is_empty() && !id.ends_with('-') {
            id.push('-');
        }
    }
    let id = id.trim_end_matches('-');
    if id.is_empty() {
        "x".to_owned()
    } else {
        id.to_owned()
    }
}

/// Makes ids differ: the second of two equal ones gets `#2`, and so on.
pub(super) fn unique(ids: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    ids.into_iter()
        .map(|id| {
            let count = seen.entry(id.clone()).or_insert(0);
            *count += 1;
            if *count == 1 {
                id
            } else {
                format!("{id}#{count}")
            }
        })
        .collect()
}

/// A fraction in steps of a thousandth, so that a frame does not change
/// with every byte that arrives.
pub(super) fn rounded(fraction: f32) -> f32 {
    (fraction.clamp(0.0, 1.0) * 1000.0).round() / 1000.0
}

pub(super) fn path_text(path: &Path) -> String {
    path.display().to_string()
}

pub(super) fn tone_of(tone: crate::model::Tone) -> Tone {
    match tone {
        crate::model::Tone::Plain => Tone::Plain,
        crate::model::Tone::Open => Tone::Good,
        crate::model::Tone::Locked => Tone::Bad,
        crate::model::Tone::Missing => Tone::Muted,
    }
}

pub(super) fn term_of(term: crate::model::Term) -> Term {
    Term {
        name: term.name().to_owned(),
        explanation: term.explanation().to_owned(),
    }
}

pub(super) fn styled(id: &str, text: impl Into<String>, role: TextRole, tone: Tone) -> Item {
    Item::Text(Text {
        id: id.to_owned(),
        text: text.into(),
        role,
        tone,
        help: None,
    })
}

pub(super) fn text(id: &str, text: impl Into<String>) -> Item {
    styled(id, text, TextRole::Body, Tone::Plain)
}

pub(super) fn toned(id: &str, text: impl Into<String>, tone: Tone) -> Item {
    styled(id, text, TextRole::Body, tone)
}

pub(super) fn hint(id: &str, text: impl Into<String>) -> Item {
    styled(id, text, TextRole::Hint, Tone::Plain)
}

pub(super) fn strong(id: &str, text: impl Into<String>) -> Item {
    styled(id, text, TextRole::Strong, Tone::Plain)
}

pub(super) fn mono(id: &str, text: impl Into<String>) -> Item {
    styled(id, text, TextRole::Monospace, Tone::Plain)
}

/// The same text with a "?" for a term next to it.
pub(super) fn with_help(item: Item, term: Option<crate::model::Term>) -> Item {
    match item {
        Item::Text(mut text) => {
            text.help = term.map(term_of);
            Item::Text(text)
        }
        other => other,
    }
}

/// Texts with ids `{id}-0`, `{id}-1` and so on.
pub(super) fn lines<S: AsRef<str>>(
    id: &str,
    texts: impl IntoIterator<Item = S>,
    role: TextRole,
    tone: Tone,
) -> Vec<Item> {
    texts
        .into_iter()
        .enumerate()
        .map(|(index, line)| styled(&format!("{id}-{index}"), line.as_ref(), role, tone))
        .collect()
}

pub(super) fn note(id: &str, label: &str, text: impl Into<String>, tone: Tone) -> Item {
    Item::Note(Note {
        id: id.to_owned(),
        label: label.to_owned(),
        text: text.into(),
        tone,
    })
}

fn plain(text: &str) -> Vec<Span> {
    vec![Span {
        text: text.to_owned(),
        style: SpanStyle::Plain,
        link: None,
    }]
}

/// A list with bullets.
pub(super) fn bullets<S: AsRef<str>>(id: &str, entries: impl IntoIterator<Item = S>) -> Item {
    Item::Doc(Doc {
        id: id.to_owned(),
        blocks: vec![Block::Bullets {
            entries: entries
                .into_iter()
                .map(|entry| plain(entry.as_ref()))
                .collect(),
        }],
    })
}

/// A numbered list.
pub(super) fn numbered<S: AsRef<str>>(id: &str, entries: impl IntoIterator<Item = S>) -> Item {
    Item::Doc(Doc {
        id: id.to_owned(),
        blocks: vec![Block::Numbered {
            entries: entries
                .into_iter()
                .map(|entry| plain(entry.as_ref()))
                .collect(),
        }],
    })
}

fn spans(inlines: &[content::Inline]) -> Vec<Span> {
    inlines
        .iter()
        .map(|inline| {
            let (text, style, link) = match inline {
                content::Inline::Text(text) => (*text, SpanStyle::Plain, None),
                content::Inline::Bold(text) => (*text, SpanStyle::Bold, None),
                content::Inline::Italic(text) => (*text, SpanStyle::Italic, None),
                content::Inline::Mono(text) => (*text, SpanStyle::Mono, None),
                content::Inline::Link(text, link) => (
                    *text,
                    SpanStyle::Plain,
                    Some(match link {
                        content::Link::Url(url) => Action::OpenUrl {
                            url: (*url).to_owned(),
                        },
                        content::Link::Screen(screen) => {
                            Action::command(Command::Navigate(*screen))
                        }
                        content::Link::Disclaimer => Action::command(Command::ShowDisclaimer),
                    }),
                ),
            };
            Span {
                text: text.to_owned(),
                style,
                link,
            }
        })
        .collect()
}

/// A text of [`content`].
pub(super) fn doc(id: &str, blocks: &[content::Block]) -> Item {
    Item::Doc(Doc {
        id: id.to_owned(),
        blocks: blocks
            .iter()
            .map(|block| match block {
                content::Block::Heading(text) => Block::Heading {
                    text: (*text).to_owned(),
                },
                content::Block::Subheading(text) => Block::Subheading {
                    text: (*text).to_owned(),
                },
                content::Block::Para(inlines) => Block::Para {
                    spans: spans(inlines),
                },
                content::Block::Bullets(entries) => Block::Bullets {
                    entries: entries.iter().map(|entry| spans(entry)).collect(),
                },
                content::Block::Numbered(entries) => Block::Numbered {
                    entries: entries.iter().map(|entry| spans(entry)).collect(),
                },
                content::Block::Code(text) => Block::Code {
                    text: (*text).to_owned(),
                },
            })
            .collect(),
    })
}

/// A table of names and values. The ids of the rows come from the names.
pub(super) fn rows(id: &str, rows: Vec<(String, String, Tone, bool)>) -> Item {
    let ids = unique(rows.iter().map(|(label, ..)| slug(label)));
    Item::Rows(Rows {
        id: id.to_owned(),
        rows: rows
            .into_iter()
            .zip(ids)
            .map(|((label, value, tone, monospace), id)| Row {
                id,
                label,
                value,
                tone,
                monospace,
            })
            .collect(),
    })
}

pub(super) fn progress(id: &str, fraction: Option<f32>, label: Option<String>) -> Item {
    Item::Progress(Progress {
        id: id.to_owned(),
        fraction: fraction.map(rounded),
        label,
        detail: None,
    })
}

pub(super) fn check(id: &str, label: impl Into<String>, checked: bool, input: Input) -> Check {
    Check {
        id: id.to_owned(),
        label: label.into(),
        checked,
        enabled: true,
        action: Action::input(input),
    }
}

pub(super) fn button(id: &str, label: impl Into<String>, action: Action) -> Button {
    Button {
        id: id.to_owned(),
        label: label.into(),
        hint: None,
        enabled: true,
        why_disabled: None,
        role: ButtonRole::Normal,
        action,
    }
}

/// A button that gives a command.
pub(super) fn command(id: &str, label: impl Into<String>, command: Command) -> Button {
    button(id, label, Action::command(command))
}

impl Button {
    pub(super) fn main(mut self) -> Self {
        self.role = ButtonRole::Main;
        self
    }

    pub(super) fn danger(mut self) -> Self {
        self.role = ButtonRole::Danger;
        self
    }

    pub(super) fn link(mut self) -> Self {
        self.role = ButtonRole::Link;
        self
    }

    pub(super) fn enabled_if(mut self, enabled: bool) -> Self {
        self.enabled = self.enabled && enabled;
        self
    }

    /// Why the button does not work, kept only while it does not.
    pub(super) fn because(mut self, reason: Option<String>) -> Self {
        if !self.enabled {
            self.why_disabled = reason;
        }
        self
    }

    pub(super) fn with_hint(mut self, hint: &str) -> Self {
        self.hint = Some(hint.to_owned());
        self
    }
}

/// A button of the model.
pub(super) fn model_button(id: &str, model: &guide::Button) -> Button {
    let action = match &model.does {
        Does::Command(command) => Action::command(command.clone()),
        Does::Choose(choice) => pick(*choice),
        Does::CopyLog => Action::CopyLog,
        Does::UseAdministratorRights => Action::UseAdministratorRights,
    };
    button(id, model.label.as_str(), action).enabled_if(model.enabled)
}

/// The buttons of the model in a row, with ids by their place: the model
/// gives them no names, and their place is what stays.
pub(super) fn model_buttons(models: &[guide::Button]) -> Vec<Button> {
    models
        .iter()
        .enumerate()
        .map(|(index, model)| model_button(&format!("b{index}"), model))
        .collect()
}

pub(super) fn buttons(id: &str, buttons: Vec<Button>) -> Item {
    Item::Buttons(Buttons {
        id: id.to_owned(),
        buttons,
    })
}

const ALL_FILES: &str = "All files";

fn filter(name: &str, extensions: &[&str]) -> FileFilter {
    FileFilter {
        name: name.to_owned(),
        extensions: extensions
            .iter()
            .map(|extension| (*extension).to_owned())
            .collect(),
    }
}

/// A dialog for an existing file of one kind; every file can be chosen as
/// well.
pub(super) fn open_dialog(title: &str, kind: Option<(&str, &[&str])>) -> FileDialog {
    FileDialog {
        mode: DialogMode::Open,
        title: title.to_owned(),
        filters: match kind {
            Some((name, extensions)) => {
                vec![filter(name, extensions), filter(ALL_FILES, &["*"])]
            }
            None => Vec::new(),
        },
        file_name: None,
    }
}

pub(super) fn save_dialog(title: &str, kind: Option<(&str, &[&str])>, name: &str) -> FileDialog {
    FileDialog {
        mode: DialogMode::Save,
        title: title.to_owned(),
        filters: kind
            .map(|(name, extensions)| filter(name, extensions))
            .into_iter()
            .collect(),
        file_name: Some(name.to_owned()),
    }
}

pub(super) fn folder_dialog(title: &str) -> FileDialog {
    FileDialog {
        mode: DialogMode::Folder,
        title: title.to_owned(),
        filters: Vec::new(),
        file_name: None,
    }
}

/// Asks for a file with a dialog and sends its path with an input.
pub(super) fn pick_with(dialog: FileDialog, input: Input) -> Action {
    Action::PickFile {
        dialog,
        then: Box::new(Action::input(input)),
    }
}

/// Asks for a file or folder that a page of the model names.
pub(super) fn pick(choice: FileChoice) -> Action {
    let dialog = choice.dialog();
    let dialog = match dialog.kind {
        DialogKind::Open => open_dialog(dialog.title, dialog.filter),
        DialogKind::Save(name) => save_dialog(dialog.title, dialog.filter, name),
        DialogKind::Folder => folder_dialog(dialog.title),
    };
    pick_with(dialog, Input::File(choice))
}

/// A row that asks for a file: its buttons, what is chosen, and the button
/// that takes the choice back.
pub(super) fn file_row(
    id: &str,
    label: Option<&str>,
    path: Option<&Path>,
    buttons: Vec<Button>,
    clear: Option<Button>,
) -> Item {
    Item::File(FileRow {
        id: id.to_owned(),
        label: label.map(str::to_owned),
        path: path.map(path_text),
        buttons,
        clear: clear.filter(|_| path.is_some()),
    })
}

pub(super) fn card(id: &str, title: Option<&str>, items: Vec<Item>) -> Card {
    Card {
        id: id.to_owned(),
        title: title.map(str::to_owned),
        items,
    }
}

// ----------------------------------------------------------------------
// The header
// ----------------------------------------------------------------------

fn mode_switch(state: &AppState) -> Choice {
    Choice {
        id: "mode".to_owned(),
        label: None,
        options: UiMode::ALL
            .iter()
            .map(|mode| ChoiceOption {
                id: name_of(mode),
                label: mode.title().to_owned(),
                hint: Some(mode.explanation().to_owned()),
            })
            .collect(),
        selected: UiMode::ALL
            .iter()
            .position(|mode| *mode == state.preferences.mode),
        enabled: true,
        action: Action::input(Input::Mode),
    }
}

fn navigation(state: &AppState) -> Vec<NavGroup> {
    let groups = guide::navigation(state.preferences.mode);
    let ids = unique(
        groups
            .iter()
            .map(|group| group.title.map_or_else(|| "pages".to_owned(), slug)),
    );
    groups
        .into_iter()
        .zip(ids)
        .map(|(group, id)| NavGroup {
            id,
            title: group.title.map(str::to_owned),
            items: group
                .entries
                .into_iter()
                .map(|entry| NavItem {
                    id: name_of(&entry.screen),
                    title: entry.label.to_owned(),
                    // An assistant is part of its task in the list.
                    selected: state.screen == entry.screen,
                    action: Action::command(Command::Navigate(entry.screen)),
                })
                .collect(),
        })
        .collect()
}

fn status(state: &AppState) -> Vec<Item> {
    let mut items = Vec::new();
    if let Some(error) = &state.bus_error {
        items.push(toned(
            "bus-error",
            format!("The list of USB devices cannot be read: {error}"),
            Tone::Bad,
        ));
    }
    if state.devices.len() > 1 {
        let current = match &state.connection {
            Connection::Connected { device, .. } | Connection::Failed { device, .. } => {
                Some(device.socket.as_str())
            }
            _ => None,
        };
        let sockets: Vec<String> = state
            .devices
            .iter()
            .map(|device| device.socket.clone())
            .collect();
        let ids = unique(sockets.iter().map(|socket| slug(socket)));
        items.push(Item::Choice(Choice {
            id: "phone".to_owned(),
            label: Some("Phone:".to_owned()),
            options: state
                .devices
                .iter()
                .zip(ids)
                .map(|(device, id)| ChoiceOption {
                    id,
                    label: format!("{} (socket {})", device.describe(), device.socket),
                    hint: None,
                })
                .collect(),
            selected: current
                .and_then(|current| sockets.iter().position(|socket| socket == current)),
            enabled: state.can_start(),
            action: Action::input(Input::Phone(sockets)),
        }));
    }
    items
}

// ----------------------------------------------------------------------
// The log
// ----------------------------------------------------------------------

fn log(state: &AppState) -> Log {
    let shown = state.preferences.show_log;
    Log {
        shown,
        title: "Log".to_owned(),
        toggle: command(
            "toggle-log",
            if shown { "Hide log" } else { "Show log" },
            Command::SetShowLog(!shown),
        ),
        buttons: vec![
            command("clear", "Clear", Command::ClearLog),
            button("copy", "Copy", Action::CopyLog)
                .with_hint("Copy the whole log to the clipboard"),
            button(
                "export",
                "Export...",
                pick_with(
                    folder_dialog("Select the folder for the logs"),
                    Input::ExportFolder,
                ),
            )
            .with_hint("Save this log and the log files of the phone to a folder")
            .enabled_if(state.can_start()),
        ],
        lines: if shown {
            state
                .log
                .iter()
                .map(|line| LogLine {
                    time: line.time(),
                    severity: line.severity,
                    text: line.text.clone(),
                })
                .collect()
        } else {
            Vec::new()
        },
    }
}

// ----------------------------------------------------------------------
// The overlay
// ----------------------------------------------------------------------

/// What the Flash page and its question say before an original FFU image
/// is flashed.
pub(super) const FLASH_WARNING: &str = "When you flash an original FFU, the phone will be \
                                        restored to its original configuration. All unlocks, \
                                        apps and data will be removed from the phone!";

/// Whether the page shows an assistant whose operation runs: it shows the
/// progress itself.
fn assistant_works(state: &AppState) -> bool {
    Task::of(state.screen) == Some(state.assistant.task) && state.assistant.stage == Stage::Working
}

fn overlay(state: &AppState) -> Option<Overlay> {
    if !state.disclaimer_accepted || state.disclaimer_open {
        return Some(disclaimer(state));
    }
    if state.flash.confirming {
        let mut items = vec![text("text", FLASH_WARNING)];
        if let Some(path) = state.flash.image.path() {
            items.push(mono("image", path_text(path)));
        }
        return Some(Overlay {
            id: "confirm-flash".to_owned(),
            kind: OverlayKind::Confirmation,
            title: Some("Flash original FFU".to_owned()),
            tone: Tone::Plain,
            items,
            buttons: vec![
                command("confirm", "Flash FFU image", Command::ConfirmFlash).danger(),
                command("cancel", "Cancel", Command::CancelFlash),
            ],
            close: Some(Action::command(Command::CancelFlash)),
        });
    }
    if let Some(question) = &state.confirmation {
        return Some(Overlay {
            id: "confirm".to_owned(),
            kind: OverlayKind::Confirmation,
            title: Some(question.title.clone()),
            tone: Tone::Plain,
            items: vec![bullets("text", &question.lines)],
            buttons: vec![
                command("confirm", question.button.as_str(), Command::Confirm).danger(),
                command("cancel", "Cancel", Command::Decline),
            ],
            close: Some(Action::command(Command::Decline)),
        });
    }
    match &state.activity {
        Activity::Idle => None,
        Activity::Done(outcome) => Some(Overlay {
            id: "result".to_owned(),
            kind: OverlayKind::Result,
            title: Some(outcome.message.clone()),
            tone: if outcome.success {
                Tone::Good
            } else {
                Tone::Bad
            },
            items: outcome
                .detail
                .iter()
                .map(|detail| text("detail", detail.as_str()))
                .collect(),
            buttons: vec![command("ok", "OK", Command::DismissResult).main()],
            close: Some(Action::command(Command::DismissResult)),
        }),
        Activity::Busy(_) if assistant_works(state) => None,
        Activity::Busy(busy) => {
            let mut items = Vec::new();
            if let Some(step) = &busy.step {
                items.push(text("step", step.as_str()));
            }
            if let Some(detail) = &busy.detail {
                items.push(hint("detail", detail.as_str()));
            }
            if let Some(reset) = &busy.manual_reset {
                items.push(styled(
                    "do-now",
                    reset.as_str(),
                    TextRole::Strong,
                    Tone::Warning,
                ));
            }
            items.push(progress("progress", busy.fraction(), None));
            items.push(hint(
                "rule",
                "Do not unplug the phone while this runs. The other pages can be looked at \
                 meanwhile.",
            ));
            let mut buttons = Vec::new();
            if busy.cancellable {
                buttons.push(
                    command(
                        "cancel",
                        if busy.cancelling {
                            "Cancelling..."
                        } else {
                            "Cancel"
                        },
                        Command::CancelOperation,
                    )
                    .enabled_if(!busy.cancelling),
                );
            }
            Some(Overlay {
                id: "operation".to_owned(),
                kind: OverlayKind::Operation,
                title: Some(busy.title.clone()),
                tone: Tone::Plain,
                items,
                buttons,
                close: None,
            })
        }
    }
}

fn disclaimer(state: &AppState) -> Overlay {
    let accept = Command::AcceptDisclaimer;
    let mut buttons = Vec::new();
    if state.disclaimer_accepted {
        buttons.push(command("continue", "Close", accept.clone()).main());
    } else {
        buttons.push(command("continue", "Continue", accept.clone()).main());
        buttons.push(button("exit", "Exit", Action::Quit));
    }
    Overlay {
        id: "disclaimer".to_owned(),
        kind: OverlayKind::Disclaimer,
        title: None,
        tone: Tone::Plain,
        items: vec![doc("text", content::DISCLAIMER)],
        buttons,
        // Read once, it can be closed like any dialog; before that only an
        // answer goes on.
        close: state.disclaimer_accepted.then(|| Action::command(accept)),
    }
}
