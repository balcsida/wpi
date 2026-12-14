//! The items that have a widget of their own: texts, documents, buttons,
//! bars, checklists, steps, lists and folded items.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use wpi_app::ui::{
    Action, Block, CheckEntry, CheckState, Checklist, Details, Doc, Item, List, Note, Progress,
    Span, Steps, Text, Tone,
};

use crate::common::{ButtonRow, Ctx, HelpView, set_classes, set_label, wrapping_label};
use crate::shape::{self, BlockShape};
use crate::stack::Stack;
use crate::text::{self, ROLE_CLASSES, TONE_CLASSES};

/// A free item that follows the data.
pub trait Live {
    /// The widget.
    fn widget(&self) -> gtk::Widget;
    /// Shows the item. It has the shape that the control was made for.
    fn update(&mut self, item: &Item);
}

/// Makes the control for an item. It is empty until [`Live::update`] fills it.
pub fn new_item(item: &Item, ctx: &Ctx) -> Box<dyn Live> {
    match item {
        Item::Text(text) => Box::new(TextView::new(text.help.is_some())),
        Item::Note(_) => Box::new(NoteView::new()),
        Item::Doc(doc) => Box::new(DocView::new(doc, ctx)),
        Item::Buttons(buttons) => Box::new(ButtonsView::new(buttons, ctx)),
        Item::Progress(_) => Box::new(ProgressView::new()),
        Item::Checklist(list) => Box::new(ChecklistView::new(list, ctx)),
        Item::Steps(steps) => Box::new(StepsView::new(steps)),
        Item::List(list) => Box::new(ListView::new(list, ctx)),
        Item::Details(details) => Box::new(DetailsView::new(details, ctx)),
        // The rows of a boxed list are made by `rows`; a stray one gets an
        // empty box and is never filled.
        Item::Rows(_)
        | Item::Field(_)
        | Item::Check(_)
        | Item::Choice(_)
        | Item::File(_)
        | Item::Term(_) => Box::new(Nothing(gtk::Box::new(gtk::Orientation::Vertical, 0))),
    }
}

struct Nothing(gtk::Box);

impl Live for Nothing {
    fn widget(&self) -> gtk::Widget {
        self.0.clone().upcast()
    }
    fn update(&mut self, _: &Item) {}
}

// ----------------------------------------------------------------------
// Text and notes
// ----------------------------------------------------------------------

struct TextView {
    root: gtk::Box,
    label: gtk::Label,
    help: Option<HelpView>,
}

impl TextView {
    fn new(help: bool) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let label = wrapping_label();
        root.append(&label);
        let help = help.then(|| {
            let help = HelpView::new();
            root.append(help.widget());
            help
        });
        TextView { root, label, help }
    }
}

impl Live for TextView {
    fn widget(&self) -> gtk::Widget {
        self.root.clone().upcast()
    }

    fn update(&mut self, item: &Item) {
        let Item::Text(Text {
            text,
            role,
            tone,
            help,
            ..
        }) = item
        else {
            return;
        };
        set_label(&self.label, text);
        let classes: Vec<&str> = text::role_classes(*role)
            .iter()
            .copied()
            .chain(text::tone_class(*tone))
            .collect();
        set_classes(
            &self.label,
            &[ROLE_CLASSES.as_slice(), TONE_CLASSES.as_slice()].concat(),
            &classes,
        );
        if let (Some(view), Some(term)) = (&self.help, help) {
            view.set(term);
        }
    }
}

struct NoteView {
    root: gtk::Box,
    label: gtk::Label,
    text: gtk::Label,
}

impl NoteView {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let label = gtk::Label::builder()
            .xalign(0.0)
            .valign(gtk::Align::Start)
            .build();
        label.add_css_class("wpi-strong");
        let text = wrapping_label();
        root.append(&label);
        root.append(&text);
        NoteView { root, label, text }
    }
}

impl Live for NoteView {
    fn widget(&self) -> gtk::Widget {
        self.root.clone().upcast()
    }

    fn update(&mut self, item: &Item) {
        let Item::Note(Note {
            label, text, tone, ..
        }) = item
        else {
            return;
        };
        set_label(&self.label, label);
        set_label(&self.text, text);
        set_classes(
            &self.label,
            &TONE_CLASSES,
            text::tone_class(*tone).as_slice(),
        );
        let callout = match tone {
            Tone::Good => Some("wpi-callout-good"),
            Tone::Bad => Some("wpi-callout-bad"),
            Tone::Warning => Some("wpi-callout-warning"),
            Tone::Plain | Tone::Muted => None,
        };
        set_classes(
            &self.root,
            &[
                "wpi-callout",
                "wpi-callout-good",
                "wpi-callout-bad",
                "wpi-callout-warning",
            ],
            &callout.map_or(Vec::new(), |class| vec!["wpi-callout", class]),
        );
    }
}

// ----------------------------------------------------------------------
// Documents
// ----------------------------------------------------------------------

/// A paragraph, with links that send their actions.
struct ParaView {
    label: gtk::Label,
    links: Rc<RefCell<Vec<Action>>>,
    shown: RefCell<String>,
}

impl ParaView {
    fn new(ctx: &Ctx) -> Self {
        let label = wrapping_label();
        let links: Rc<RefCell<Vec<Action>>> = Rc::default();
        {
            let ctx = ctx.clone();
            let links = links.clone();
            label.connect_activate_link(move |_, address| {
                if let Some(action) =
                    text::link_index(address).and_then(|index| links.borrow().get(index).cloned())
                {
                    ctx.emit(&action, None);
                }
                gtk::glib::Propagation::Stop
            });
        }
        ParaView {
            label,
            links,
            shown: RefCell::default(),
        }
    }

    fn set(&self, spans: &[Span]) {
        let (markup, links) = text::markup(spans);
        *self.links.borrow_mut() = links;
        if *self.shown.borrow() != markup {
            self.label.set_use_markup(true);
            self.label.set_markup(&markup);
            *self.shown.borrow_mut() = markup;
        }
    }
}

enum BlockView {
    Heading(gtk::Label),
    Subheading(gtk::Label),
    Para(ParaView),
    Bullets(Vec<ParaView>),
    Numbered(Vec<ParaView>),
    Code(gtk::Label),
}

struct DocView {
    root: gtk::Box,
    blocks: Vec<BlockView>,
}

fn list_entries(root: &gtk::Box, count: usize, numbered: bool, ctx: &Ctx) -> Vec<ParaView> {
    let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    list.set_margin_start(6);
    let mut paragraphs = Vec::new();
    for index in 0..count {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let marker = gtk::Label::builder()
            .label(if numbered {
                format!("{}.", index + 1)
            } else {
                "\u{2022}".to_owned()
            })
            .xalign(1.0)
            .valign(gtk::Align::Start)
            .width_chars(if numbered { 2 } else { 1 })
            .build();
        marker.add_css_class("dim-label");
        let para = ParaView::new(ctx);
        line.append(&marker);
        line.append(&para.label);
        list.append(&line);
        paragraphs.push(para);
    }
    root.append(&list);
    paragraphs
}

impl DocView {
    fn new(doc: &Doc, ctx: &Ctx) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let mut blocks = Vec::new();
        for (index, block) in shape::doc_shape(doc).into_iter().enumerate() {
            let view = match block {
                BlockShape::Heading => {
                    let label = wrapping_label();
                    label.add_css_class("title-3");
                    if index > 0 {
                        label.set_margin_top(6);
                    }
                    root.append(&label);
                    BlockView::Heading(label)
                }
                BlockShape::Subheading => {
                    let label = wrapping_label();
                    label.add_css_class("heading");
                    if index > 0 {
                        label.set_margin_top(6);
                    }
                    root.append(&label);
                    BlockView::Subheading(label)
                }
                BlockShape::Para => {
                    let para = ParaView::new(ctx);
                    root.append(&para.label);
                    BlockView::Para(para)
                }
                BlockShape::Bullets(count) => {
                    BlockView::Bullets(list_entries(&root, count, false, ctx))
                }
                BlockShape::Numbered(count) => {
                    BlockView::Numbered(list_entries(&root, count, true, ctx))
                }
                BlockShape::Code => {
                    let label = wrapping_label();
                    label.add_css_class("monospace");
                    label.add_css_class("wpi-code");
                    label.set_selectable(true);
                    root.append(&label);
                    BlockView::Code(label)
                }
            };
            blocks.push(view);
        }
        DocView { root, blocks }
    }
}

impl Live for DocView {
    fn widget(&self) -> gtk::Widget {
        self.root.clone().upcast()
    }

    fn update(&mut self, item: &Item) {
        let Item::Doc(doc) = item else {
            return;
        };
        for (view, block) in self.blocks.iter().zip(&doc.blocks) {
            match (view, block) {
                (
                    BlockView::Heading(label) | BlockView::Subheading(label),
                    Block::Heading { text } | Block::Subheading { text },
                )
                | (BlockView::Code(label), Block::Code { text }) => set_label(label, text),
                (BlockView::Para(para), Block::Para { spans }) => para.set(spans),
                (BlockView::Bullets(paras), Block::Bullets { entries })
                | (BlockView::Numbered(paras), Block::Numbered { entries }) => {
                    for (para, spans) in paras.iter().zip(entries) {
                        para.set(spans);
                    }
                }
                _ => {}
            }
        }
    }
}

// ----------------------------------------------------------------------
// Buttons
// ----------------------------------------------------------------------

struct ButtonsView {
    row: ButtonRow,
}

impl ButtonsView {
    fn new(buttons: &wpi_app::ui::Buttons, ctx: &Ctx) -> Self {
        ButtonsView {
            row: ButtonRow::new(&buttons.buttons, false, ctx),
        }
    }
}

impl Live for ButtonsView {
    fn widget(&self) -> gtk::Widget {
        self.row.widget().clone().upcast()
    }

    fn update(&mut self, item: &Item) {
        if let Item::Buttons(buttons) = item {
            self.row.update(&buttons.buttons);
        }
    }
}

// ----------------------------------------------------------------------
// Bars
// ----------------------------------------------------------------------

struct ProgressView {
    root: gtk::Box,
    spinner: gtk::Spinner,
    label: gtk::Label,
    bar: gtk::ProgressBar,
    detail: gtk::Label,
}

impl ProgressView {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let spinner = gtk::Spinner::new();
        let label = wrapping_label();
        head.append(&spinner);
        head.append(&label);
        let bar = gtk::ProgressBar::builder().show_text(true).build();
        let detail = wrapping_label();
        detail.add_css_class("dim-label");
        root.append(&head);
        root.append(&bar);
        root.append(&detail);
        ProgressView {
            root,
            spinner,
            label,
            bar,
            detail,
        }
    }
}

impl Live for ProgressView {
    fn widget(&self) -> gtk::Widget {
        self.root.clone().upcast()
    }

    fn update(&mut self, item: &Item) {
        let Item::Progress(Progress {
            fraction,
            label,
            detail,
            ..
        }) = item
        else {
            return;
        };
        let known = fraction.is_some();
        // A bar that has an end shows how far it is; one without an end is a
        // spinner next to what runs.
        self.spinner.set_visible(!known);
        self.spinner.set_spinning(!known);
        self.bar.set_visible(known);
        if let Some(fraction) = fraction {
            self.bar.set_fraction(f64::from(fraction.clamp(0.0, 1.0)));
            self.bar.set_text(Some(&text::percent(*fraction)));
        }
        self.label.set_visible(label.is_some());
        if let Some(label) = label {
            set_label(&self.label, label);
        }
        self.label
            .set_css_classes(if known { &["wpi-strong"] } else { &[] });
        self.detail.set_visible(detail.is_some());
        if let Some(detail) = detail {
            set_label(&self.detail, detail);
        }
    }
}

// ----------------------------------------------------------------------
// A checklist
// ----------------------------------------------------------------------

struct EntryView {
    row: gtk::ListBoxRow,
    icon: gtk::Image,
    spinner: gtk::Spinner,
    state: gtk::Label,
    title: gtk::Label,
    help: Option<HelpView>,
    explanation: gtk::Label,
    bar: gtk::ProgressBar,
    progress_text: gtk::Label,
    buttons: Option<ButtonRow>,
}

impl EntryView {
    fn new(entry: &CheckEntry, ctx: &Ctx) -> Self {
        let row = gtk::ListBoxRow::builder()
            .activatable(false)
            .selectable(false)
            .build();
        let outer = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        outer.set_margin_top(12);
        outer.set_margin_bottom(12);
        outer.set_margin_start(12);
        outer.set_margin_end(12);

        let marker = gtk::Box::new(gtk::Orientation::Vertical, 0);
        marker.set_valign(gtk::Align::Start);
        marker.set_size_request(20, -1);
        let icon = gtk::Image::new();
        let spinner = gtk::Spinner::new();
        marker.append(&icon);
        marker.append(&spinner);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        body.set_hexpand(true);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let title = wrapping_label();
        title.add_css_class("wpi-strong");
        head.append(&title);
        let help = entry.help.is_some().then(|| {
            let help = HelpView::new();
            head.append(help.widget());
            help
        });
        let state = gtk::Label::builder()
            .valign(gtk::Align::Start)
            .halign(gtk::Align::End)
            .build();
        state.add_css_class("wpi-strong");
        head.append(&state);

        let explanation = wrapping_label();
        let bar = gtk::ProgressBar::builder().show_text(true).build();
        bar.set_visible(entry.fraction.is_some());
        let progress_text = wrapping_label();
        progress_text.add_css_class("dim-label");
        progress_text.add_css_class("caption");
        progress_text.set_visible(entry.progress_text.is_some());

        body.append(&head);
        body.append(&explanation);
        body.append(&bar);
        body.append(&progress_text);
        let buttons = (!entry.buttons.is_empty()).then(|| {
            let buttons = ButtonRow::new(&entry.buttons, false, ctx);
            body.append(buttons.widget());
            buttons
        });

        outer.append(&marker);
        outer.append(&body);
        row.set_child(Some(&outer));
        EntryView {
            row,
            icon,
            spinner,
            state,
            title,
            help,
            explanation,
            bar,
            progress_text,
            buttons,
        }
    }

    fn update(&self, entry: &CheckEntry) {
        let (icon, class) = text::check_icon(entry.state, entry.required);
        let checking = entry.state == CheckState::Checking;
        self.spinner.set_visible(checking);
        self.spinner.set_spinning(checking);
        self.icon.set_visible(!checking);
        if !checking && self.icon.icon_name().as_deref() != Some(icon) {
            self.icon.set_icon_name(Some(icon));
        }
        set_classes(&self.icon, &["success", "error", "dim-label"], &[class]);
        set_label(&self.title, &entry.label);
        set_label(&self.state, &entry.state_label);
        let tone = text::check_tone(entry.state, entry.required);
        set_classes(
            &self.state,
            &TONE_CLASSES,
            text::tone_class(tone).as_slice(),
        );
        set_label(&self.explanation, &entry.explanation);
        if let (Some(view), Some(term)) = (&self.help, &entry.help) {
            view.set(term);
        }
        if let Some(fraction) = entry.fraction {
            self.bar.set_fraction(f64::from(fraction.clamp(0.0, 1.0)));
            self.bar.set_text(Some(&text::percent(fraction)));
        }
        if let Some(said) = &entry.progress_text {
            set_label(&self.progress_text, said);
        }
        if let Some(buttons) = &self.buttons {
            buttons.update(&entry.buttons);
        }
    }
}

struct ChecklistView {
    list: gtk::ListBox,
    entries: Vec<EntryView>,
}

impl ChecklistView {
    fn new(checklist: &Checklist, ctx: &Ctx) -> Self {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .build();
        list.add_css_class("boxed-list");
        let entries: Vec<EntryView> = checklist
            .entries
            .iter()
            .map(|entry| EntryView::new(entry, ctx))
            .collect();
        for entry in &entries {
            list.append(&entry.row);
        }
        ChecklistView { list, entries }
    }
}

impl Live for ChecklistView {
    fn widget(&self) -> gtk::Widget {
        self.list.clone().upcast()
    }

    fn update(&mut self, item: &Item) {
        if let Item::Checklist(checklist) = item {
            for (view, entry) in self.entries.iter().zip(&checklist.entries) {
                view.update(entry);
            }
        }
    }
}

// ----------------------------------------------------------------------
// Steps
// ----------------------------------------------------------------------

struct StepsView {
    flow: gtk::FlowBox,
    labels: Vec<gtk::Label>,
}

impl StepsView {
    fn new(steps: &Steps) -> Self {
        let flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(false)
            .min_children_per_line(1)
            .max_children_per_line(u32::try_from(steps.steps.len().max(1)).unwrap_or(1))
            .column_spacing(4)
            .row_spacing(4)
            .hexpand(true)
            .build();
        let mut labels = Vec::new();
        for _ in &steps.steps {
            let label = gtk::Label::new(None);
            label.add_css_class("wpi-step");
            flow.append(
                &gtk::FlowBoxChild::builder()
                    .focusable(false)
                    .halign(gtk::Align::Start)
                    .child(&label)
                    .build(),
            );
            labels.push(label);
        }
        StepsView { flow, labels }
    }
}

impl Live for StepsView {
    fn widget(&self) -> gtk::Widget {
        self.flow.clone().upcast()
    }

    fn update(&mut self, item: &Item) {
        let Item::Steps(steps) = item else {
            return;
        };
        for (label, step) in self.labels.iter().zip(&steps.steps) {
            set_label(label, &step.label);
            let state = if step.current {
                "wpi-step-current"
            } else if step.done {
                "wpi-step-done"
            } else {
                "wpi-step-todo"
            };
            set_classes(
                label,
                &["wpi-step-current", "wpi-step-done", "wpi-step-todo"],
                &[state],
            );
        }
    }
}

// ----------------------------------------------------------------------
// Lists and folded items
// ----------------------------------------------------------------------

struct ListView {
    root: gtk::Box,
    rows: Vec<Stack>,
}

impl ListView {
    fn new(list: &List, ctx: &Ctx) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let rows = list
            .rows
            .iter()
            .map(|_| {
                let stack = Stack::new(ctx, 8);
                let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
                card.add_css_class("card");
                card.add_css_class("wpi-listrow");
                card.append(stack.widget());
                root.append(&card);
                stack
            })
            .collect();
        ListView { root, rows }
    }
}

impl Live for ListView {
    fn widget(&self) -> gtk::Widget {
        self.root.clone().upcast()
    }

    fn update(&mut self, item: &Item) {
        let Item::List(list) = item else {
            return;
        };
        for (stack, row) in self.rows.iter_mut().zip(&list.rows) {
            stack.sync(&row.items);
        }
    }
}

struct DetailsView {
    expander: gtk::Expander,
    stack: Stack,
}

impl DetailsView {
    fn new(_: &Details, ctx: &Ctx) -> Self {
        let stack = Stack::new(ctx, 8);
        stack.widget().set_margin_top(8);
        let expander = gtk::Expander::new(None);
        expander.set_child(Some(stack.widget()));
        DetailsView { expander, stack }
    }
}

impl Live for DetailsView {
    fn widget(&self) -> gtk::Widget {
        self.expander.clone().upcast()
    }

    fn update(&mut self, item: &Item) {
        let Item::Details(details) = item else {
            return;
        };
        if self.expander.label().as_deref() != Some(details.title.as_str()) {
            self.expander.set_label(Some(&details.title));
        }
        self.stack.sync(&details.items);
    }
}
