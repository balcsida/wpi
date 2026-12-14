//! The items that are rows of a boxed list: names and values, text fields,
//! switches, choices, files and entries of the glossary.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use wpi_app::ui::{Action, Check, Choice, Field, FileRow, Row, TermItem, Value};

use crate::common::{ButtonRow, Ctx, set_classes, set_label, wrapping_label};
use crate::shape::{RunEntry, RunKind, Shape, plan};
use crate::text::{self, ROW_TONE_CLASSES, TONE_CLASSES};

/// A value longer than this many characters goes under the name of its row,
/// where it has the whole width to wrap in.
const LONG_VALUE: usize = 36;

/// A row of a boxed list that follows an item.
pub trait LiveRow {
    /// The row.
    fn widget(&self) -> gtk::Widget;
    /// Shows the item. It has the shape that the row was made for.
    fn update(&mut self, kind: &RunKind<'_>);
}

fn new_row(kind: &RunKind<'_>, ctx: &Ctx) -> Box<dyn LiveRow> {
    match kind {
        RunKind::Row(_) => Box::new(ValueRow::new()),
        RunKind::Field(field) => Box::new(FieldRow::new(field, ctx)),
        RunKind::Check(check) => Box::new(SwitchRow::new(check, ctx)),
        RunKind::Choice(choice) => Box::new(ChoiceRow::new(choice, ctx)),
        RunKind::File(file) => Box::new(FileRowView::new(file, ctx)),
        RunKind::Term(_) => Box::new(TermRow::new()),
    }
}

fn plain_row() -> adw::ActionRow {
    let row = adw::ActionRow::new();
    // The texts come from the program, and may hold a "&" or a "<".
    row.set_use_markup(false);
    row.set_activatable(false);
    row
}

// ----------------------------------------------------------------------
// A name and a value
// ----------------------------------------------------------------------

struct ValueRow {
    row: adw::ActionRow,
    value: gtk::Label,
}

impl ValueRow {
    fn new() -> Self {
        let row = plain_row();
        // A short value stays on one line; when it does not fit it is cut and
        // the whole text is in the tooltip. Long values are under the name.
        let value = gtk::Label::builder()
            .xalign(1.0)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Center)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .selectable(true)
            .build();
        row.add_suffix(&value);
        ValueRow { row, value }
    }
}

impl LiveRow for ValueRow {
    fn widget(&self) -> gtk::Widget {
        self.row.clone().upcast()
    }

    fn update(&mut self, kind: &RunKind<'_>) {
        let RunKind::Row(Row {
            label,
            value,
            tone,
            monospace,
            ..
        }) = kind
        else {
            return;
        };
        let title = text::row_title(label);
        if self.row.title() != title {
            self.row.set_title(title);
        }
        let long = value.chars().count() > LONG_VALUE || value.contains('\n');
        if long {
            if self.row.subtitle().as_deref() != Some(value.as_str()) {
                self.row.set_subtitle(value);
            }
            self.row.set_subtitle_selectable(true);
        } else if self.row.subtitle().is_some_and(|text| !text.is_empty()) {
            self.row.set_subtitle("");
        }
        self.value.set_visible(!long);
        if !long && self.value.label() != value.as_str() {
            self.value.set_label(value);
            self.value.set_tooltip_text(Some(value));
        }
        let on_row = text::row_tone_class(*tone);
        set_classes(&self.row, &ROW_TONE_CLASSES, on_row.as_slice());
        let mono: &[&str] = if *monospace { &["wpi-mono"] } else { &[] };
        set_classes(&self.row, &["wpi-mono"], mono);
        let on_value: Vec<&str> = text::tone_class(*tone)
            .into_iter()
            .chain(mono.iter().map(|_| "monospace"))
            .collect();
        set_classes(
            &self.value,
            &[TONE_CLASSES.as_slice(), &["monospace"]].concat(),
            &on_value,
        );
    }
}

// ----------------------------------------------------------------------
// A text field
// ----------------------------------------------------------------------

struct FieldRow {
    row: adw::EntryRow,
    action: Rc<RefCell<Action>>,
}

impl FieldRow {
    fn new(field: &Field, ctx: &Ctx) -> Self {
        let row = adw::EntryRow::new();
        row.set_use_markup(false);
        let action = Rc::new(RefCell::new(field.action.clone()));
        {
            let ctx = ctx.clone();
            let action = action.clone();
            row.connect_changed(move |row| {
                ctx.emit_slot(&action, Some(Value::Text(row.text().to_string())));
            });
        }
        FieldRow { row, action }
    }
}

impl LiveRow for FieldRow {
    fn widget(&self) -> gtk::Widget {
        self.row.clone().upcast()
    }

    fn update(&mut self, kind: &RunKind<'_>) {
        let RunKind::Field(field) = kind else {
            return;
        };
        *self.action.borrow_mut() = field.action.clone();
        let title = text::row_title(&field.label);
        if self.row.title() != title {
            self.row.set_title(title);
        }
        if self.row.is_sensitive() != field.enabled {
            self.row.set_sensitive(field.enabled);
        }
        // The text that the entry shows is left alone, so that the cursor and
        // the selection stay where the user put them.
        if self.row.text() != field.text.as_str() {
            let position = self.row.position();
            self.row.set_text(&field.text);
            let length = i32::try_from(field.text.chars().count()).unwrap_or(i32::MAX);
            self.row.set_position(position.min(length));
        }
        if let Some(inner) = self.row.delegate().and_downcast::<gtk::Text>() {
            let example = field.placeholder.as_deref();
            if inner.placeholder_text().as_deref() != example {
                inner.set_placeholder_text(example);
            }
        }
    }
}

// ----------------------------------------------------------------------
// A box to tick
// ----------------------------------------------------------------------

struct SwitchRow {
    row: adw::SwitchRow,
    action: Rc<RefCell<Action>>,
}

impl SwitchRow {
    fn new(check: &Check, ctx: &Ctx) -> Self {
        let row = adw::SwitchRow::new();
        row.set_use_markup(false);
        let action = Rc::new(RefCell::new(check.action.clone()));
        {
            let ctx = ctx.clone();
            let action = action.clone();
            row.connect_active_notify(move |row| {
                ctx.emit_slot(&action, Some(Value::Flag(row.is_active())));
            });
        }
        SwitchRow { row, action }
    }
}

impl LiveRow for SwitchRow {
    fn widget(&self) -> gtk::Widget {
        self.row.clone().upcast()
    }

    fn update(&mut self, kind: &RunKind<'_>) {
        let RunKind::Check(check) = kind else {
            return;
        };
        *self.action.borrow_mut() = check.action.clone();
        let title = text::row_title(&check.label);
        if self.row.title() != title {
            self.row.set_title(title);
        }
        if self.row.is_active() != check.checked {
            self.row.set_active(check.checked);
        }
        if self.row.is_sensitive() != check.enabled {
            self.row.set_sensitive(check.enabled);
        }
    }
}

// ----------------------------------------------------------------------
// A choice
// ----------------------------------------------------------------------

struct ChoiceRow {
    row: adw::ComboRow,
    model: gtk::StringList,
    labels: Vec<String>,
    action: Rc<RefCell<Action>>,
}

impl ChoiceRow {
    fn new(choice: &Choice, ctx: &Ctx) -> Self {
        let labels: Vec<String> = choice.options.iter().map(|o| o.label.clone()).collect();
        let model = gtk::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>());
        let row = adw::ComboRow::new();
        row.set_use_markup(false);
        // The chosen option is the line under the name, where it has the whole
        // width, instead of a label that can not be cut.
        row.set_use_subtitle(true);
        row.set_model(Some(&model));
        let action = Rc::new(RefCell::new(choice.action.clone()));
        {
            let ctx = ctx.clone();
            let action = action.clone();
            row.connect_selected_notify(move |row| {
                let selected = row.selected();
                if selected != gtk::INVALID_LIST_POSITION {
                    ctx.emit_slot(&action, Some(Value::Index(selected as usize)));
                }
            });
        }
        ChoiceRow {
            row,
            model,
            labels,
            action,
        }
    }
}

impl LiveRow for ChoiceRow {
    fn widget(&self) -> gtk::Widget {
        self.row.clone().upcast()
    }

    fn update(&mut self, kind: &RunKind<'_>) {
        let RunKind::Choice(choice) = kind else {
            return;
        };
        *self.action.borrow_mut() = choice.action.clone();
        let title = choice.label.as_deref().map_or("", text::row_title);
        if self.row.title() != title {
            self.row.set_title(title);
        }
        let labels: Vec<String> = choice.options.iter().map(|o| o.label.clone()).collect();
        if labels != self.labels {
            let new: Vec<&str> = labels.iter().map(String::as_str).collect();
            self.model.splice(0, self.model.n_items(), &new);
            self.labels = labels;
        }
        let selected = choice
            .selected
            .and_then(|index| u32::try_from(index).ok())
            .unwrap_or(gtk::INVALID_LIST_POSITION);
        if self.row.selected() != selected {
            self.row.set_selected(selected);
        }
        // What the chosen option means is the tooltip of the row.
        let hint = choice
            .selected
            .and_then(|index| choice.options.get(index))
            .and_then(|option| option.hint.as_deref());
        if self.row.tooltip_text().as_deref() != hint {
            self.row.set_tooltip_text(hint);
        }
        if self.row.is_sensitive() != choice.enabled {
            self.row.set_sensitive(choice.enabled);
        }
    }
}

// ----------------------------------------------------------------------
// A file or a folder
// ----------------------------------------------------------------------

/// A file or folder: its name, the path, and the buttons below them. The
/// buttons are not beside the text, because a button with a long label would
/// not leave room for it in a narrow window.
struct FileRowView {
    row: gtk::ListBoxRow,
    title: gtk::Label,
    path: gtk::Label,
    buttons: ButtonRow,
}

/// What the buttons of a file row are: the ones that ask for a file, and the
/// one that takes the choice back.
fn file_buttons(file: &FileRow) -> Vec<wpi_app::ui::Button> {
    file.buttons
        .iter()
        .chain(file.clear.iter())
        .cloned()
        .collect()
}

impl FileRowView {
    fn new(file: &FileRow, ctx: &Ctx) -> Self {
        let row = gtk::ListBoxRow::builder()
            .activatable(false)
            .selectable(false)
            .build();
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        body.set_margin_top(10);
        body.set_margin_bottom(10);
        body.set_margin_start(12);
        body.set_margin_end(12);
        let title = wrapping_label();
        let path = wrapping_label();
        path.set_selectable(true);
        path.add_css_class("caption");
        let buttons = ButtonRow::new(&file_buttons(file), false, ctx);
        body.append(&title);
        body.append(&path);
        body.append(buttons.widget());
        row.set_child(Some(&body));
        FileRowView {
            row,
            title,
            path,
            buttons,
        }
    }
}

impl LiveRow for FileRowView {
    fn widget(&self) -> gtk::Widget {
        self.row.clone().upcast()
    }

    fn update(&mut self, kind: &RunKind<'_>) {
        let RunKind::File(file) = kind else {
            return;
        };
        let name = file.label.as_deref().map(text::row_title);
        self.title.set_visible(name.is_some());
        if let Some(name) = name {
            set_label(&self.title, name);
        }
        let (shown, mono) = match &file.path {
            Some(path) => (path.as_str(), true),
            None => ("Nothing chosen", false),
        };
        set_label(&self.path, shown);
        set_classes(
            &self.path,
            &["monospace", "dim-label"],
            &[if mono { "monospace" } else { "dim-label" }],
        );
        self.buttons.update(&file_buttons(file));
    }
}

// ----------------------------------------------------------------------
// An entry of the glossary
// ----------------------------------------------------------------------

struct TermRow {
    row: adw::ActionRow,
}

impl TermRow {
    fn new() -> Self {
        TermRow { row: plain_row() }
    }
}

impl LiveRow for TermRow {
    fn widget(&self) -> gtk::Widget {
        self.row.clone().upcast()
    }

    fn update(&mut self, kind: &RunKind<'_>) {
        let RunKind::Term(TermItem {
            name, explanation, ..
        }) = kind
        else {
            return;
        };
        if self.row.title() != name.as_str() {
            self.row.set_title(name);
        }
        if self.row.subtitle().as_deref() != Some(explanation.as_str()) {
            self.row.set_subtitle(explanation);
        }
    }
}

// ----------------------------------------------------------------------
// A run of rows
// ----------------------------------------------------------------------

struct Entry {
    key: String,
    shape: Shape,
    live: Box<dyn LiveRow>,
}

/// Rows next to each other in one boxed list. A row that is still there in
/// the next frame is not touched but updated; the others are made or removed
/// one by one, so that the row that has the keyboard keeps it.
pub struct RunView {
    list: gtk::ListBox,
    entries: Vec<Entry>,
    ctx: Ctx,
}

impl RunView {
    /// An empty list.
    pub fn new(ctx: &Ctx) -> Self {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .build();
        list.add_css_class("boxed-list");
        RunView {
            list,
            entries: Vec::new(),
            ctx: ctx.clone(),
        }
    }

    /// The widget.
    pub fn widget(&self) -> gtk::Widget {
        self.list.clone().upcast()
    }

    /// Makes the list hold these rows.
    pub fn update(&mut self, wanted: &[RunEntry<'_>]) {
        let old: Vec<(String, Shape)> = self
            .entries
            .iter()
            .map(|entry| (entry.key.clone(), entry.shape.clone()))
            .collect();
        let new: Vec<(String, Shape)> = wanted
            .iter()
            .map(|entry| (entry.key.clone(), entry.kind.shape()))
            .collect();
        let plan = plan(&old, &new);

        let mut before: Vec<Option<Entry>> = std::mem::take(&mut self.entries)
            .into_iter()
            .map(Some)
            .collect();
        let mut entries = Vec::with_capacity(wanted.len());
        for ((entry, shape), keep) in wanted.iter().zip(new).zip(&plan.keep) {
            let mut made = match keep.and_then(|index| before[index].take()) {
                Some(kept) => kept,
                None => Entry {
                    key: entry.key.clone(),
                    shape: shape.1,
                    live: new_row(&entry.kind, &self.ctx),
                },
            };
            made.live.update(&entry.kind);
            entries.push(made);
        }
        for gone in before.into_iter().flatten() {
            self.list.remove(&gone.live.widget());
        }
        for (index, entry) in entries.iter().enumerate() {
            let widget = entry.live.widget();
            let at_place = self
                .list
                .row_at_index(i32::try_from(index).unwrap_or(i32::MAX))
                .is_some_and(|row| row.upcast_ref::<gtk::Widget>() == &widget);
            if at_place {
                continue;
            }
            if widget.parent().is_some() {
                self.list.remove(&widget);
            }
            if let Some(row) = widget.downcast_ref::<gtk::ListBoxRow>() {
                self.list.insert(row, i32::try_from(index).unwrap_or(-1));
            }
        }
        self.list.set_visible(!entries.is_empty());
        self.entries = entries;
    }
}
