//! Draws a [`Frame`] with egui.
//!
//! The view knows nothing about the pages: it draws the cards and items of
//! the frame as they come, and gives back the [`Action`]s of the controls
//! the user touched, with the value of the control. What an action means is
//! decided in `wpi-app`; file dialogs, links and the clipboard are carried
//! out by [`crate::app`].

use egui::{Color32, RichText, Ui};
use wpi_app::ui::{
    Action, Block, Button, ButtonRole, Card, Check, CheckEntry, CheckState, Choice, Doc, Field,
    FileRow, Frame, Item, List, Log, Note, Overlay, OverlayKind, Progress, Rows, Severity, Span,
    SpanStyle, Steps, Term, Text, TextRole, Tone, Value,
};

/// Something the user did: the action of a control and what was entered.
#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    /// The action of the control, as the frame gave it.
    pub action: Action,
    /// The text that was typed, the state of the box, or the option.
    pub value: Option<Value>,
}

/// What the user did while a frame was drawn.
type Out = Vec<Done>;

fn send(out: &mut Out, action: &Action) {
    out.push(Done {
        action: action.clone(),
        value: None,
    });
}

fn send_with(out: &mut Out, action: &Action, value: Value) {
    out.push(Done {
        action: action.clone(),
        value: Some(value),
    });
}

/// The width below which the navigation moves to a list at the top.
const NARROW: f32 = 720.0;

/// The colour of a tone. `None` leaves the colour of the text around it.
fn tone_color(ui: &Ui, tone: Tone) -> Option<Color32> {
    let dark = ui.visuals().dark_mode;
    match tone {
        Tone::Plain => None,
        // The colours of the original for flags that are on and off.
        Tone::Good => Some(if dark {
            Color32::from_rgb(0x6C, 0xD0, 0x6C)
        } else {
            Color32::from_rgb(0x1E, 0x7D, 0x22)
        }),
        Tone::Bad => Some(if dark {
            Color32::from_rgb(0xF0, 0x70, 0x6A)
        } else {
            Color32::from_rgb(0xB7, 0x1C, 0x1C)
        }),
        Tone::Warning => Some(ui.visuals().warn_fg_color),
        Tone::Muted => Some(ui.visuals().weak_text_color()),
    }
}

/// The colour of the titles of the original.
fn title_color(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(0x8F, 0xA8, 0xF0)
    } else {
        Color32::from_rgb(0x37, 0x53, 0xA6)
    }
}

fn toned(ui: &Ui, text: RichText, tone: Tone) -> RichText {
    match tone_color(ui, tone) {
        Some(color) => text.color(color),
        None => text,
    }
}

fn wrapped(ui: &mut Ui, text: impl Into<egui::WidgetText>) {
    ui.add(egui::Label::new(text).wrap());
}

/// Puts the keyboard focus on a button when nothing else has it, so that a
/// keyboard user lands on the answer of a question and can still move on
/// with Tab.
fn focus_if_nothing_is(ui: &Ui, response: &egui::Response) {
    if ui.memory(|memory| memory.focused().is_none()) {
        response.request_focus();
    }
}

/// Draws a frame and returns what the user did.
pub fn show(ui: &mut Ui, frame: &Frame) -> Vec<Done> {
    let mut out = Vec::new();

    // The disclaimer takes the whole window.
    if let Some(overlay) = &frame.overlay
        && overlay.kind == OverlayKind::Disclaimer
    {
        whole_window(ui, overlay, &mut out);
        return out;
    }

    let narrow = ui.available_width() < NARROW;
    egui::Panel::top("header").show(ui, |ui| header(ui, frame, narrow, &mut out));
    if frame.log.shown {
        egui::Panel::bottom("log")
            .resizable(true)
            .default_size(150.0)
            .min_size(60.0)
            .show(ui, |ui| log(ui, &frame.log, &mut out));
    }
    if !narrow {
        egui::Panel::left("navigation")
            .resizable(false)
            .exact_size(190.0)
            .show(ui, |ui| navigation(ui, frame, &mut out));
    }
    egui::CentralPanel::default_margins().show(ui, |ui| {
        if let Some(overlay) = &frame.overlay
            && overlay.kind == OverlayKind::Operation
        {
            band(ui, overlay, &mut out);
        }
        egui::ScrollArea::vertical()
            // A scroll position of its own for each page.
            .id_salt(("page", frame.page.id.as_str()))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(900.0));
                for each in &frame.page.cards {
                    card(ui, each, &mut out);
                }
            });
    });
    if let Some(overlay) = &frame.overlay
        && matches!(
            overlay.kind,
            OverlayKind::Confirmation | OverlayKind::Result
        )
    {
        dialog(ui, overlay, &mut out);
    }
    out
}

// ----------------------------------------------------------------------
// The overlays
// ----------------------------------------------------------------------

fn whole_window(ui: &mut Ui, overlay: &Overlay, out: &mut Out) {
    egui::CentralPanel::default_margins().show(ui, |ui| {
        egui::ScrollArea::vertical()
            .id_salt(("overlay", overlay.id.as_str()))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(760.0));
                framed(ui, |ui| {
                    if let Some(title) = &overlay.title {
                        card_title(ui, title);
                    }
                    items(ui, &overlay.items, out);
                });
                ui.add_space(8.0);
                answers(ui, overlay, true, out);
            });
    });
}

/// The operation that runs, above the page.
fn band(ui: &mut Ui, overlay: &Overlay, out: &mut Out) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.push_id(("overlay", overlay.id.as_str()), |ui| {
            if let Some(title) = &overlay.title {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(title).strong());
                });
            }
            for each in &overlay.items {
                // The spinner next to the title already says that it runs.
                if let Item::Progress(progress) = each
                    && progress.fraction.is_none()
                    && progress.label.is_none()
                {
                    continue;
                }
                ui.push_id(each.id(), |ui| item(ui, each, out));
            }
            answers(ui, overlay, false, out);
        });
    });
    ui.add_space(6.0);
}

fn dialog(ui: &mut Ui, overlay: &Overlay, out: &mut Out) {
    let modal =
        egui::Modal::new(egui::Id::unique(("overlay", overlay.id.as_str()))).show(ui.ctx(), |ui| {
            let wanted: f32 = match overlay.kind {
                OverlayKind::Confirmation => 520.0,
                _ => 460.0,
            };
            // A narrow window has less room than that, less the margins of
            // the dialog.
            let room = ui.ctx().content_rect().width() - 48.0;
            ui.set_max_width(wanted.min(room).max(200.0));
            if let Some(title) = &overlay.title {
                let title = toned(ui, RichText::new(title).heading(), overlay.tone);
                wrapped(ui, title);
                ui.add_space(4.0);
            }
            items(ui, &overlay.items, out);
            ui.add_space(8.0);
            // The answer of a question is the dangerous one: the keyboard
            // does not start on it.
            answers(ui, overlay, overlay.kind == OverlayKind::Result, out);
        });
    if modal.should_close()
        && let Some(close) = &overlay.close
    {
        send(out, close);
    }
}

fn answers(ui: &mut Ui, overlay: &Overlay, focus_first: bool, out: &mut Out) {
    if overlay.buttons.is_empty() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        for (index, each) in overlay.buttons.iter().enumerate() {
            let response = button(ui, each, out);
            if index == 0 && focus_first {
                focus_if_nothing_is(ui, &response);
            }
        }
    });
}

// ----------------------------------------------------------------------
// The header, the navigation and the log
// ----------------------------------------------------------------------

fn header(ui: &mut Ui, frame: &Frame, narrow: bool, out: &mut Out) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(&frame.title).strong().size(16.0));
        for badge in &frame.badges {
            ui.label(toned(ui, RichText::new(&badge.text).strong(), badge.tone));
        }
        if !narrow {
            ui.separator();
            phone_line(ui, frame);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                button(ui, &frame.log.toggle, out);
                choice(ui, &frame.mode, out);
            });
        }
    });
    if narrow {
        ui.horizontal_wrapped(|ui| phone_line(ui, frame));
        ui.horizontal_wrapped(|ui| {
            choice(ui, &frame.mode, out);
            button(ui, &frame.log.toggle, out);
        });
    }
    ui.push_id("status", |ui| items(ui, &frame.status, out));
    if narrow {
        ui.horizontal(|ui| {
            let label = ui.label("Page:");
            egui::ComboBox::from_id_salt("page")
                .selected_text(frame.page.title.as_str())
                .show_ui(ui, |ui| {
                    for group in &frame.navigation {
                        if let Some(title) = &group.title {
                            ui.label(RichText::new(title).weak());
                        }
                        for entry in &group.items {
                            if ui
                                .selectable_label(entry.selected, entry.title.as_str())
                                .clicked()
                            {
                                send(out, &entry.action);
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

fn phone_line(ui: &mut Ui, frame: &Frame) {
    if frame.phone_line.busy {
        ui.spinner();
    }
    let response = ui.label(&frame.phone_line.text);
    if let Some(detail) = &frame.phone_line.detail {
        response.on_hover_text(detail);
    }
}

fn navigation(ui: &mut Ui, frame: &Frame, out: &mut Out) {
    egui::ScrollArea::vertical()
        .id_salt("navigation")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(6.0);
            // Full-width entries with their text on the left, like a list.
            ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                for group in &frame.navigation {
                    if let Some(title) = &group.title {
                        ui.label(RichText::new(title).strong());
                    }
                    for entry in &group.items {
                        let response = ui.add(
                            egui::Button::selectable(entry.selected, entry.title.as_str())
                                .min_size(egui::vec2(0.0, 24.0)),
                        );
                        if response.clicked() {
                            send(out, &entry.action);
                        }
                    }
                    ui.add_space(8.0);
                }
            });
        });
}

fn log(ui: &mut Ui, log: &Log, out: &mut Out) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(&log.title).strong());
        for each in &log.buttons {
            small_button(ui, each, out);
        }
    });
    egui::ScrollArea::vertical()
        .id_salt("log lines")
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            for line in &log.lines {
                let mut text = RichText::new(format!("{}  {}", line.time, line.text)).monospace();
                text = match line.severity {
                    Severity::Info => text,
                    Severity::Warning => text.color(ui.visuals().warn_fg_color),
                    Severity::Error => text.color(ui.visuals().error_fg_color),
                };
                wrapped(ui, text);
            }
        });
}

// ----------------------------------------------------------------------
// Cards and items
// ----------------------------------------------------------------------

fn framed<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::group(ui.style())
        .inner_margin(14.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn card_title(ui: &mut Ui, text: &str) {
    let color = title_color(ui);
    wrapped(ui, RichText::new(text).size(20.0).strong().color(color));
    ui.add_space(6.0);
}

fn card(ui: &mut Ui, card: &Card, out: &mut Out) {
    ui.push_id(("card", card.id.as_str()), |ui| {
        framed(ui, |ui| {
            if let Some(title) = &card.title {
                card_title(ui, title);
            }
            items(ui, &card.items, out);
        });
    });
    ui.add_space(10.0);
}

fn items(ui: &mut Ui, items: &[Item], out: &mut Out) {
    for (index, each) in items.iter().enumerate() {
        if index > 0 {
            ui.add_space(4.0);
        }
        ui.push_id(each.id(), |ui| item(ui, each, out));
    }
}

fn item(ui: &mut Ui, item: &Item, out: &mut Out) {
    match item {
        Item::Text(each) => text(ui, each),
        Item::Note(each) => note(ui, each),
        Item::Doc(each) => doc(ui, each, out),
        Item::Rows(each) => rows(ui, each),
        Item::Field(each) => field(ui, each, out),
        Item::Check(each) => check(ui, each, out),
        Item::Choice(each) => {
            ui.horizontal_wrapped(|ui| choice(ui, each, out));
        }
        Item::File(each) => file(ui, each, out),
        Item::Buttons(each) => {
            ui.horizontal_wrapped(|ui| {
                for each in &each.buttons {
                    button(ui, each, out);
                }
            });
        }
        Item::Progress(each) => progress(ui, each),
        Item::Checklist(each) => {
            for entry in &each.entries {
                ui.push_id(entry.id.as_str(), |ui| check_entry(ui, entry, out));
            }
        }
        Item::Steps(each) => steps(ui, each),
        Item::List(each) => list(ui, each, out),
        Item::Term(each) => {
            ui.label(RichText::new(&each.name).strong());
            wrapped(ui, each.explanation.as_str());
            ui.add_space(2.0);
        }
        Item::Details(each) => {
            egui::CollapsingHeader::new(each.title.as_str())
                .id_salt("details")
                .show(ui, |ui| items(ui, &each.items, out));
        }
    }
}

/// A small "?" that explains a term when the pointer rests on it.
fn help(ui: &mut Ui, term: &Term) {
    ui.add(egui::Label::new(RichText::new("(?)").weak()).sense(egui::Sense::hover()))
        .on_hover_text(format!("{}: {}", term.name, term.explanation));
}

fn text(ui: &mut Ui, text: &Text) {
    let rich = RichText::new(&text.text);
    let rich = match text.role {
        TextRole::Body => rich,
        TextRole::Strong => rich.strong(),
        TextRole::Heading => rich.size(18.0).strong(),
        TextRole::Title => rich.size(20.0).strong().color(title_color(ui)),
        TextRole::Hint => rich.weak(),
        TextRole::Monospace => rich.monospace(),
    };
    let rich = toned(ui, rich, text.tone);
    match &text.help {
        Some(term) => {
            ui.horizontal_wrapped(|ui| {
                wrapped(ui, rich);
                help(ui, term);
            });
        }
        None => wrapped(ui, rich),
    }
}

fn note(ui: &mut Ui, note: &Note) {
    ui.horizontal_wrapped(|ui| {
        ui.label(toned(ui, RichText::new(&note.label).strong(), note.tone));
        ui.label(&note.text);
    });
}

fn doc(ui: &mut Ui, doc: &Doc, out: &mut Out) {
    for block in &doc.blocks {
        match block {
            Block::Heading { text } => card_title(ui, text),
            Block::Subheading { text } => {
                ui.add_space(4.0);
                let color = title_color(ui);
                ui.label(RichText::new(text).strong().color(color));
                ui.add_space(2.0);
            }
            Block::Para { spans } => {
                paragraph(ui, spans, out);
                ui.add_space(6.0);
            }
            Block::Bullets { entries } => {
                for entry in entries {
                    list_entry(ui, "–", entry, out);
                }
                ui.add_space(6.0);
            }
            Block::Numbered { entries } => {
                for (index, entry) in entries.iter().enumerate() {
                    list_entry(ui, &format!("{}.", index + 1), entry, out);
                }
                ui.add_space(6.0);
            }
            Block::Code { text } => {
                egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .inner_margin(6.0)
                    .corner_radius(3.0)
                    .show(ui, |ui| {
                        wrapped(ui, RichText::new(text).monospace());
                    });
                ui.add_space(6.0);
            }
        }
    }
}

fn list_entry(ui: &mut Ui, marker: &str, entry: &[Span], out: &mut Out) {
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.add_sized([18.0, 14.0], egui::Label::new(marker));
        ui.vertical(|ui| paragraph(ui, entry, out));
    });
}

/// A paragraph: its pieces follow each other and wrap like one text.
fn paragraph(ui: &mut Ui, spans: &[Span], out: &mut Out) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for span in spans {
            if let Some(action) = &span.link {
                if ui.link(&span.text).clicked() {
                    send(out, action);
                }
                continue;
            }
            let rich = RichText::new(&span.text);
            ui.label(match span.style {
                SpanStyle::Plain => rich,
                SpanStyle::Bold => rich.strong(),
                SpanStyle::Italic => rich.italics(),
                SpanStyle::Mono => rich.monospace(),
            });
        }
    });
}

fn rows(ui: &mut Ui, rows: &Rows) {
    egui::Grid::new("rows")
        .num_columns(2)
        .spacing([24.0, 4.0])
        .striped(true)
        .show(ui, |ui| {
            for row in &rows.rows {
                ui.label(&row.label);
                let mut value = RichText::new(&row.value);
                if row.monospace {
                    value = value.monospace();
                }
                let value = toned(ui, value, row.tone);
                ui.add(egui::Label::new(value).wrap().selectable(true));
                ui.end_row();
            }
        });
}

/// A text field. The text lives in the program: the field shows a copy, and
/// what was typed into it is sent at once, so the next frame holds it.
fn field(ui: &mut Ui, field: &Field, out: &mut Out) {
    ui.horizontal(|ui| {
        let label = ui.label(&field.label);
        let mut typed = field.text.clone();
        let mut edit = egui::TextEdit::singleline(&mut typed).desired_width(150.0);
        if let Some(example) = &field.placeholder {
            edit = edit.hint_text(example.as_str());
        }
        let changed = ui
            .add_enabled(field.enabled, edit)
            .labelled_by(label.id)
            .changed();
        if changed {
            send_with(out, &field.action, Value::Text(typed));
        }
    });
}

fn check(ui: &mut Ui, check: &Check, out: &mut Out) {
    let mut checked = check.checked;
    if ui
        .add_enabled(
            check.enabled,
            egui::Checkbox::new(&mut checked, check.label.as_str()),
        )
        .changed()
    {
        send_with(out, &check.action, Value::Flag(checked));
    }
}

/// The options of a choice next to each other. In a row that runs from
/// right to left they are drawn in turned order, so that they read the same.
fn choice(ui: &mut Ui, choice: &Choice, out: &mut Out) {
    if let Some(label) = &choice.label {
        ui.label(label);
    }
    let mut order: Vec<usize> = (0..choice.options.len()).collect();
    if ui.layout().main_dir() == egui::Direction::RightToLeft {
        order.reverse();
    }
    for index in order {
        let option = &choice.options[index];
        let selected = choice.selected == Some(index);
        let mut response = ui.add_enabled(
            choice.enabled,
            egui::Button::selectable(selected, option.label.as_str()),
        );
        if let Some(hint) = &option.hint {
            response = response.on_hover_text(hint);
        }
        if response.clicked() && !selected {
            send_with(out, &choice.action, Value::Index(index));
        }
    }
}

fn file(ui: &mut Ui, file: &FileRow, out: &mut Out) {
    ui.horizontal_wrapped(|ui| {
        if let Some(label) = &file.label {
            ui.label(RichText::new(label).strong());
        }
        for each in &file.buttons {
            button(ui, each, out);
        }
        if let Some(path) = &file.path {
            wrapped(ui, RichText::new(path).monospace());
        }
        if let Some(clear) = &file.clear {
            small_button(ui, clear, out);
        }
    });
}

fn button_text(ui: &Ui, button: &Button) -> RichText {
    let text = RichText::new(&button.label);
    match button.role {
        ButtonRole::Normal | ButtonRole::Link => text,
        ButtonRole::Main => text.strong(),
        ButtonRole::Danger => toned(ui, text.strong(), Tone::Bad),
    }
}

fn hints(response: egui::Response, button: &Button) -> egui::Response {
    let response = match &button.hint {
        Some(hint) => response.on_hover_text(hint),
        None => response,
    };
    match &button.why_disabled {
        Some(reason) => response.on_disabled_hover_text(reason),
        None => response,
    }
}

fn button(ui: &mut Ui, button: &Button, out: &mut Out) -> egui::Response {
    let text = button_text(ui, button);
    let response = match button.role {
        ButtonRole::Link => ui.add_enabled(button.enabled, egui::Link::new(text)),
        _ => ui.add_enabled(button.enabled, egui::Button::new(text)),
    };
    let response = hints(response, button);
    if response.clicked() {
        send(out, &button.action);
    }
    response
}

fn small_button(ui: &mut Ui, button: &Button, out: &mut Out) {
    let text = button_text(ui, button);
    let response = ui.add_enabled(button.enabled, egui::Button::new(text).small());
    if hints(response, button).clicked() {
        send(out, &button.action);
    }
}

fn progress(ui: &mut Ui, progress: &Progress) {
    match progress.fraction {
        Some(fraction) => {
            if let Some(label) = &progress.label {
                ui.label(RichText::new(label).strong());
            }
            ui.add(egui::ProgressBar::new(fraction).show_percentage());
        }
        None => {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                if let Some(label) = &progress.label {
                    ui.label(label);
                }
            });
        }
    }
    if let Some(detail) = &progress.detail {
        wrapped(ui, RichText::new(detail).weak());
    }
}

fn check_entry(ui: &mut Ui, entry: &CheckEntry, out: &mut Out) {
    egui::Frame::group(ui.style())
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if entry.state == CheckState::Checking {
                    ui.spinner();
                }
                let word = RichText::new(&entry.state_label).strong();
                let word = match entry.state {
                    CheckState::Done | CheckState::NotNeeded => toned(ui, word, Tone::Good),
                    CheckState::Missing if entry.required => toned(ui, word, Tone::Bad),
                    CheckState::Missing | CheckState::Unknown => toned(ui, word, Tone::Muted),
                    CheckState::Checking => word,
                };
                ui.label(word);
                ui.label(RichText::new(&entry.label).strong());
                if let Some(term) = &entry.help {
                    help(ui, term);
                }
            });
            wrapped(ui, entry.explanation.as_str());
            if let Some(fraction) = entry.fraction {
                ui.add(egui::ProgressBar::new(fraction).show_percentage());
            }
            if let Some(said) = &entry.progress_text {
                wrapped(ui, RichText::new(said).weak());
            }
            if !entry.buttons.is_empty() {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for each in &entry.buttons {
                        button(ui, each, out);
                    }
                });
            }
        });
    ui.add_space(6.0);
}

fn steps(ui: &mut Ui, steps: &Steps) {
    ui.horizontal_wrapped(|ui| {
        for (index, step) in steps.steps.iter().enumerate() {
            if index > 0 {
                ui.label(RichText::new(">").weak());
            }
            let text = RichText::new(&step.label);
            let text = if step.current {
                text.strong().underline()
            } else if step.done {
                toned(ui, text, Tone::Good)
            } else {
                text.weak()
            };
            ui.label(text);
        }
    });
}

/// A list. A row that is only a box to tick, with a word after it, stays on
/// one line; a row with more in it gets a frame of its own.
fn list(ui: &mut Ui, list: &List, out: &mut Out) {
    for row in &list.rows {
        ui.push_id(row.id.as_str(), |ui| {
            let one_line =
                row.items.len() <= 2 && matches!(row.items.first(), Some(Item::Check(_)));
            if one_line {
                ui.horizontal_wrapped(|ui| {
                    for each in &row.items {
                        ui.push_id(each.id(), |ui| item(ui, each, out));
                    }
                });
            } else {
                egui::Frame::group(ui.style())
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        items(ui, &row.items, out);
                    });
                ui.add_space(6.0);
            }
        });
    }
}
