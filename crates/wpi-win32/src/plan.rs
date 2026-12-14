//! What a frame turns into, as plain data: a tree of boxes whose leaves are
//! controls.
//!
//! The tree says which native control each part of a frame gets (a
//! [`Leaf`]), how the leaves are grouped (columns, rows, rows that wrap,
//! tables, framed boxes), and what each control does when the user uses it
//! (a [`Do`]). [`crate::layout`] gives every leaf its place; the window code
//! makes the controls and keeps them alive by their keys.
//!
//! Every leaf has a key that is unique in its tree and stays the same while
//! the item is the same item: it is made of the ids of the frame.

use std::collections::BTreeSet;

use wpi_app::ui::{
    Action, Block, Button, ButtonRole, Card, CheckEntry, CheckState, Choice, Doc, FileRow, Frame,
    Item, Log, NavGroup, Overlay, OverlayKind, TextRole, Tone,
};

use crate::text;

/// A font of the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Font {
    /// The message font of the user.
    Body,
    /// The same, semibold.
    Bold,
    /// The title of a card.
    Title,
    /// The heading of an overlay.
    Heading,
    /// The title of a page.
    Page,
    /// A fixed-width font.
    Mono,
    /// The font of icons.
    Icon,
}

/// What lies behind a box or a control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fill {
    /// The page.
    Page,
    /// A card.
    Card,
    /// A note that stands out, in its tone.
    Callout(Tone),
    /// A row of a list, or a line of a checklist.
    Row,
    /// The band of the operation that runs.
    Band,
    /// A small mark in a tone, such as the demo mark.
    Pill(Tone),
    /// The current step of an assistant.
    Current,
    /// The header and the navigation.
    Chrome,
    /// A dialog.
    Dialog,
    /// Nothing of its own: what lies behind shows through.
    Clear,
}

/// An icon, drawn with the icon font of Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Glyph {
    /// A tick.
    Done,
    /// A cross in a circle.
    Missing,
    /// A minus.
    Optional,
    /// Two arrows in a circle: it is being checked.
    Checking,
    /// A question mark.
    Unknown,
    /// A warning triangle.
    Warning,
    /// A cross: an error.
    Error,
    /// A tick in a circle: good news.
    Good,
}

impl Glyph {
    /// The character in Segoe Fluent Icons and Segoe MDL2 Assets.
    pub fn character(self) -> char {
        match self {
            Glyph::Done => '\u{E73E}',
            Glyph::Missing => '\u{EB90}',
            Glyph::Optional => '\u{E738}',
            Glyph::Checking => '\u{E895}',
            Glyph::Unknown => '\u{E9CE}',
            Glyph::Warning => '\u{E7BA}',
            Glyph::Error => '\u{EA39}',
            Glyph::Good => '\u{E930}',
        }
    }
}

/// How a button looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Look {
    /// A push button.
    Push,
    /// The main push button of its place: the default button.
    Main,
    /// A push button that changes the phone: red text.
    Danger,
    /// A link in the text.
    Link,
    /// The small "?" next to a term.
    Help,
    /// The line that opens and closes folded items.
    Expander {
        /// Whether it is open now.
        open: bool,
    },
    /// A button that needs the rights of an administrator: the shield.
    Shield,
}

/// What a control does when the user uses it.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    /// Nothing.
    Nothing,
    /// Sends the action without a value.
    Send(Action),
    /// Sends the action with the whole text of the edit control.
    Text(Action),
    /// Sends the action with the new state of the check box.
    Flag(Action),
    /// Sends the action with this index, unless it is chosen already.
    Index {
        /// The action.
        action: Action,
        /// The index.
        index: usize,
        /// Whether it is the chosen one now.
        chosen: bool,
    },
    /// Sends the action with the index that the drop-down list shows,
    /// unless it is the chosen one already.
    Choose {
        /// The action.
        action: Action,
        /// The index chosen now.
        chosen: Option<usize>,
    },
    /// Sends one of these actions, by the index of the drop-down list.
    OneOf {
        /// The actions.
        actions: Vec<Action>,
        /// The index chosen now.
        chosen: Option<usize>,
    },
    /// Opens or closes a part of the window that the frame leaves to the
    /// front end, such as folded items or the explanation of a term.
    Toggle(String),
    /// Starts the program again as administrator.
    Restart,
    /// The links of a document, in order.
    Links(Vec<Action>),
}

/// A control.
#[derive(Debug, Clone, PartialEq)]
pub enum Leaf {
    /// A static text, wrapped.
    Label {
        /// The text.
        text: String,
        /// The font.
        font: Font,
        /// The colour.
        tone: Tone,
        /// A tooltip.
        tip: Option<String>,
    },
    /// An icon.
    Glyph {
        /// Which.
        glyph: Glyph,
        /// The colour.
        tone: Tone,
    },
    /// A push button, a link or a "?".
    Button {
        /// The text.
        label: String,
        /// How it looks.
        look: Look,
        /// Whether it can be used.
        enabled: bool,
        /// The tooltip.
        tip: Option<String>,
        /// What it does.
        does: Do,
    },
    /// A check box.
    Check {
        /// The text.
        label: String,
        /// Whether it is ticked.
        checked: bool,
        /// Whether it can be used.
        enabled: bool,
        /// What it does.
        does: Do,
    },
    /// A radio button, or a push-like one (`push`).
    Radio {
        /// The text.
        label: String,
        /// Whether it is chosen.
        checked: bool,
        /// Whether it can be used.
        enabled: bool,
        /// Whether it starts its group.
        group: bool,
        /// Drawn as a button that stays down.
        push: bool,
        /// The tooltip.
        tip: Option<String>,
        /// What it does.
        does: Do,
    },
    /// A button that stays down while something is on.
    Toggle {
        /// The text.
        label: String,
        /// Whether it is down.
        checked: bool,
        /// What it does.
        does: Do,
    },
    /// A line of text to type.
    Edit {
        /// The text.
        text: String,
        /// The example shown while it is empty.
        cue: Option<String>,
        /// Whether it can be used.
        enabled: bool,
        /// What a change does.
        does: Do,
    },
    /// A text that can be selected and copied.
    Value {
        /// The text.
        text: String,
        /// In a fixed-width font.
        mono: bool,
        /// The colour.
        tone: Tone,
    },
    /// A drop-down list.
    Combo {
        /// The entries.
        options: Vec<String>,
        /// The chosen one.
        selected: Option<usize>,
        /// Whether it can be used.
        enabled: bool,
        /// What choosing does.
        does: Do,
    },
    /// A progress bar; without a fraction it runs without an end.
    Bar {
        /// How far, from 0 to 1.
        fraction: Option<f32>,
        /// Short, as a sign next to a text, instead of as wide as the line.
        short: bool,
    },
    /// A longer text with titles, lists and links, in a rich edit control.
    Doc {
        /// The text.
        doc: Doc,
        /// What its links do.
        does: Do,
    },
}

/// What a control is, as far as it cannot change while it lives: a control
/// is made again when this changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    /// A static text.
    Label,
    /// An icon.
    Glyph,
    /// A push button of any look.
    Button,
    /// A check box.
    Check,
    /// A radio button.
    Radio {
        /// Drawn as a button.
        push: bool,
    },
    /// A button that stays down.
    Toggle,
    /// An edit control.
    Edit,
    /// A text to select.
    Value,
    /// A drop-down list.
    Combo,
    /// A progress bar.
    Bar {
        /// Without an end.
        marquee: bool,
    },
    /// A document.
    Doc,
}

impl Leaf {
    /// What the control is.
    pub fn class(&self) -> Class {
        match self {
            Leaf::Label { .. } => Class::Label,
            Leaf::Glyph { .. } => Class::Glyph,
            Leaf::Button { .. } => Class::Button,
            Leaf::Check { .. } => Class::Check,
            Leaf::Radio { push, .. } => Class::Radio { push: *push },
            Leaf::Toggle { .. } => Class::Toggle,
            Leaf::Edit { .. } => Class::Edit,
            Leaf::Value { .. } => Class::Value,
            Leaf::Combo { .. } => Class::Combo,
            Leaf::Bar { fraction, .. } => Class::Bar {
                marquee: fraction.is_none(),
            },
            Leaf::Doc { .. } => Class::Doc,
        }
    }

    /// The text the control shows, as its window text.
    pub fn text(&self) -> String {
        match self {
            Leaf::Label { text, .. } | Leaf::Value { text, .. } | Leaf::Edit { text, .. } => {
                text.clone()
            }
            Leaf::Glyph { glyph, .. } => glyph.character().to_string(),
            Leaf::Button { label, look, .. } => match look {
                Look::Expander { open } => {
                    format!("{} {label}", if *open { '\u{25BE}' } else { '\u{25B8}' })
                }
                _ => label.clone(),
            },
            Leaf::Check { label, .. } | Leaf::Radio { label, .. } | Leaf::Toggle { label, .. } => {
                label.clone()
            }
            Leaf::Combo {
                options, selected, ..
            } => selected
                .and_then(|index| options.get(index))
                .cloned()
                .unwrap_or_default(),
            Leaf::Bar { .. } => String::new(),
            Leaf::Doc { doc, .. } => doc_text(doc).text,
        }
    }

    /// The tooltip, if any.
    pub fn tip(&self) -> Option<&str> {
        match self {
            Leaf::Label { tip, .. } | Leaf::Button { tip, .. } | Leaf::Radio { tip, .. } => {
                tip.as_deref()
            }
            _ => None,
        }
    }

    /// Whether the control can be used.
    pub fn enabled(&self) -> bool {
        match self {
            Leaf::Button { enabled, .. }
            | Leaf::Check { enabled, .. }
            | Leaf::Radio { enabled, .. }
            | Leaf::Edit { enabled, .. }
            | Leaf::Combo { enabled, .. } => *enabled,
            _ => true,
        }
    }

    /// What it does.
    pub fn does(&self) -> &Do {
        match self {
            Leaf::Button { does, .. }
            | Leaf::Check { does, .. }
            | Leaf::Radio { does, .. }
            | Leaf::Toggle { does, .. }
            | Leaf::Edit { does, .. }
            | Leaf::Combo { does, .. }
            | Leaf::Doc { does, .. } => does,
            _ => &Do::Nothing,
        }
    }
}

/// Space between things, in pixels at 96 DPI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Gap {
    /// None.
    None,
    /// 4.
    Tight,
    /// 8.
    Small,
    /// 12.
    Medium,
    /// 16.
    Large,
    /// 24.
    Section,
}

impl Gap {
    /// In pixels at 96 DPI.
    pub fn px(self) -> i32 {
        match self {
            Gap::None => 0,
            Gap::Tight => 4,
            Gap::Small => 8,
            Gap::Medium => 12,
            Gap::Large => 16,
            Gap::Section => 24,
        }
    }
}

/// A box of the tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// Unique among the leaves of the tree.
    pub key: String,
    /// What it is.
    pub kind: Kind,
}

/// What a box is.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// A control.
    Leaf(Leaf),
    /// Boxes from top to bottom.
    Column {
        /// The space between them.
        gap: Gap,
        /// The boxes.
        items: Vec<Node>,
    },
    /// Boxes from left to right, as wide as they need, that go on in the
    /// next line when the line is full.
    Flow {
        /// The space between them.
        gap: Gap,
        /// The boxes.
        items: Vec<Node>,
        /// Whether a line ends at the right edge, as the answers of a
        /// dialog do.
        end: bool,
    },
    /// A box between an optional one at the left and one at the right. When
    /// the middle would be too narrow they go below each other.
    Row {
        /// At the left, as wide as it needs.
        lead: Option<Box<Node>>,
        /// In the middle, with the rest of the width.
        body: Box<Node>,
        /// At the right, as wide as it needs.
        trail: Option<Box<Node>>,
        /// Whether the parts are centred one above the other, as in the
        /// header; otherwise they start at the top.
        middle: bool,
    },
    /// Names and values in two columns, or below each other when narrow.
    Table {
        /// The rows.
        rows: Vec<(Node, Node)>,
    },
    /// A framed or filled box with space inside.
    Boxed {
        /// What lies behind it.
        fill: Fill,
        /// The space inside.
        pad: Gap,
        /// What it holds.
        body: Box<Node>,
    },
    /// A box moved to the right, under the line that opens it.
    Indent {
        /// What it holds.
        body: Box<Node>,
    },
}

impl Node {
    fn new(key: impl Into<String>, kind: Kind) -> Self {
        Node {
            key: key.into(),
            kind,
        }
    }

    /// A control.
    pub fn leaf(key: impl Into<String>, leaf: Leaf) -> Self {
        Node::new(key, Kind::Leaf(leaf))
    }

    /// Boxes from top to bottom.
    pub fn column(key: impl Into<String>, gap: Gap, items: Vec<Node>) -> Self {
        Node::new(key, Kind::Column { gap, items })
    }

    /// Boxes from left to right that wrap.
    pub fn flow(key: impl Into<String>, items: Vec<Node>, end: bool) -> Self {
        Node::new(
            key,
            Kind::Flow {
                gap: Gap::Small,
                items,
                end,
            },
        )
    }

    /// A box with optional neighbours.
    pub fn row(
        key: impl Into<String>,
        lead: Option<Node>,
        body: Node,
        trail: Option<Node>,
    ) -> Self {
        Node::new(
            key,
            Kind::Row {
                lead: lead.map(Box::new),
                body: Box::new(body),
                trail: trail.map(Box::new),
                middle: false,
            },
        )
    }

    /// The same row with its parts centred one above the other.
    pub fn centred(mut self) -> Self {
        if let Kind::Row { middle, .. } = &mut self.kind {
            *middle = true;
        }
        self
    }

    /// A filled box.
    pub fn boxed(key: impl Into<String>, fill: Fill, pad: Gap, body: Node) -> Self {
        Node::new(
            key,
            Kind::Boxed {
                fill,
                pad,
                body: Box::new(body),
            },
        )
    }

    /// The leaves in reading order, with their keys.
    pub fn leaves(&self) -> Vec<(&str, &Leaf)> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect<'a>(&'a self, out: &mut Vec<(&'a str, &'a Leaf)>) {
        match &self.kind {
            Kind::Leaf(leaf) => out.push((&self.key, leaf)),
            Kind::Column { items, .. } | Kind::Flow { items, .. } => {
                for item in items {
                    item.collect(out);
                }
            }
            Kind::Row {
                lead, body, trail, ..
            } => {
                if let Some(lead) = lead {
                    lead.collect(out);
                }
                body.collect(out);
                if let Some(trail) = trail {
                    trail.collect(out);
                }
            }
            Kind::Table { rows } => {
                for (name, value) in rows {
                    name.collect(out);
                    value.collect(out);
                }
            }
            Kind::Boxed { body, .. } | Kind::Indent { body } => body.collect(out),
        }
    }
}

/// What the front end keeps itself: which folded items and which
/// explanations of terms are open, by the key of their button.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Local {
    /// The keys of the buttons whose parts are open.
    pub open: BTreeSet<String>,
}

impl Local {
    /// Opens a closed part and closes an open one.
    pub fn toggle(&mut self, key: &str) {
        if !self.open.remove(key) {
            self.open.insert(key.to_owned());
        }
    }

    fn is_open(&self, key: &str) -> bool {
        self.open.contains(key)
    }

    /// Forgets the parts of a page that is gone.
    pub fn clear(&mut self) {
        self.open.clear();
    }
}

// ----------------------------------------------------------------------
// Items
// ----------------------------------------------------------------------

fn label(key: String, text: &str, font: Font, tone: Tone) -> Node {
    Node::leaf(
        key,
        Leaf::Label {
            text: text.to_owned(),
            font,
            tone,
            tip: None,
        },
    )
}

/// The font and the colour of a text of a role.
pub fn text_style(role: TextRole, tone: Tone) -> (Font, Tone) {
    match role {
        TextRole::Body => (Font::Body, tone),
        TextRole::Strong => (Font::Bold, tone),
        TextRole::Heading => (Font::Heading, tone),
        TextRole::Title => (Font::Title, tone),
        TextRole::Hint => (
            Font::Body,
            if tone == Tone::Plain {
                Tone::Muted
            } else {
                tone
            },
        ),
        TextRole::Monospace => (Font::Mono, tone),
    }
}

fn button_look(role: ButtonRole) -> Look {
    match role {
        ButtonRole::Normal => Look::Push,
        ButtonRole::Main => Look::Main,
        ButtonRole::Danger => Look::Danger,
        ButtonRole::Link => Look::Link,
    }
}

fn button(key: String, button: &Button) -> Node {
    Node::leaf(
        key,
        Leaf::Button {
            label: button.label.clone(),
            look: button_look(button.role),
            enabled: button.enabled,
            tip: text::button_tip(button).map(str::to_owned),
            does: Do::Send(button.action.clone()),
        },
    )
}

/// A row of buttons, with the reasons why disabled ones cannot be used
/// under it, unless the same sentence is near already.
fn buttons(key: &str, list: &[Button], near: &[String], end: bool) -> Node {
    let row = Node::flow(
        format!("{key}/row"),
        list.iter()
            .map(|each| button(format!("{key}/b:{}", each.id), each))
            .collect(),
        end,
    );
    let reasons = text::why_lines(list, near);
    if reasons.is_empty() {
        return row;
    }
    let mut items = vec![row];
    for (index, reason) in reasons.iter().enumerate() {
        items.push(label(
            format!("{key}/why:{index}"),
            reason,
            Font::Body,
            Tone::Muted,
        ));
    }
    Node::column(format!("{key}/with-why"), Gap::Tight, items)
}

/// The "?" of a term and, when it is open, the explanation.
fn with_help(key: &str, body: Node, term: Option<&wpi_app::ui::Term>, local: &Local) -> Node {
    let Some(term) = term else {
        return body;
    };
    let help_key = format!("{key}/help");
    let open = local.is_open(&help_key);
    let help = Node::leaf(
        help_key.clone(),
        Leaf::Button {
            label: "?".to_owned(),
            look: Look::Help,
            enabled: true,
            tip: Some(text::term_tip(term)),
            does: Do::Toggle(help_key.clone()),
        },
    );
    let row = Node::row(format!("{key}/with-help"), None, body, Some(help));
    if !open {
        return row;
    }
    Node::column(
        format!("{key}/help-open"),
        Gap::Tight,
        vec![
            row,
            label(
                format!("{key}/help-text"),
                &text::term_tip(term),
                Font::Body,
                Tone::Muted,
            ),
        ],
    )
}

/// The texts of the items next to each other, to leave out a reason that
/// one of them says already.
fn nearby_texts(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match item {
            Item::Text(text) => Some(text.text.clone()),
            Item::Note(note) => Some(note.text.clone()),
            _ => None,
        })
        .collect()
}

/// The nodes of items, from top to bottom.
pub fn items(prefix: &str, list: &[Item], local: &Local) -> Vec<Node> {
    let near = nearby_texts(list);
    list.iter()
        .map(|each| item(&format!("{prefix}/i:{}", each.id()), each, &near, local))
        .collect()
}

fn item(key: &str, item: &Item, near: &[String], local: &Local) -> Node {
    match item {
        Item::Text(text) => {
            let (font, tone) = text_style(text.role, text.tone);
            let body = label(format!("{key}/text"), &text.text, font, tone);
            let body = match text.tone {
                Tone::Warning | Tone::Bad if text.role != TextRole::Heading => Node::row(
                    format!("{key}/sign"),
                    Some(Node::leaf(
                        format!("{key}/glyph"),
                        Leaf::Glyph {
                            glyph: if text.tone == Tone::Bad {
                                Glyph::Error
                            } else {
                                Glyph::Warning
                            },
                            tone: text.tone,
                        },
                    )),
                    body,
                    None,
                ),
                _ => body,
            };
            with_help(key, body, text.help.as_ref(), local)
        }
        Item::Note(note) => {
            let glyph = match note.tone {
                Tone::Warning => Some(Glyph::Warning),
                Tone::Bad => Some(Glyph::Error),
                Tone::Good => Some(Glyph::Good),
                Tone::Plain | Tone::Muted => None,
            };
            let words = Node::row(
                format!("{key}/words"),
                Some(label(
                    format!("{key}/label"),
                    &note.label,
                    Font::Bold,
                    note.tone,
                )),
                label(format!("{key}/text"), &note.text, Font::Body, Tone::Plain),
                None,
            );
            let inside = match glyph {
                Some(glyph) => Node::row(
                    format!("{key}/sign"),
                    Some(Node::leaf(
                        format!("{key}/glyph"),
                        Leaf::Glyph {
                            glyph,
                            tone: note.tone,
                        },
                    )),
                    words,
                    None,
                ),
                None => words,
            };
            match note.tone {
                Tone::Warning | Tone::Bad | Tone::Good => Node::boxed(
                    format!("{key}/callout"),
                    Fill::Callout(note.tone),
                    Gap::Medium,
                    inside,
                ),
                Tone::Plain | Tone::Muted => inside,
            }
        }
        Item::Doc(doc) => Node::leaf(
            format!("{key}/doc"),
            Leaf::Doc {
                doc: doc.clone(),
                does: Do::Links(doc_text(doc).links),
            },
        ),
        Item::Rows(rows) => Node::new(
            format!("{key}/table"),
            Kind::Table {
                rows: rows
                    .rows
                    .iter()
                    .map(|row| {
                        (
                            label(
                                format!("{key}/r:{}/name", row.id),
                                text::row_name(&row.label),
                                Font::Body,
                                Tone::Muted,
                            ),
                            Node::leaf(
                                format!("{key}/r:{}/value", row.id),
                                Leaf::Value {
                                    text: row.value.clone(),
                                    mono: row.monospace,
                                    tone: row.tone,
                                },
                            ),
                        )
                    })
                    .collect(),
            },
        ),
        Item::Field(field) => Node::column(
            format!("{key}/field"),
            Gap::Tight,
            vec![
                label(
                    format!("{key}/label"),
                    &field.label,
                    Font::Body,
                    Tone::Plain,
                ),
                Node::leaf(
                    format!("{key}/edit"),
                    Leaf::Edit {
                        text: field.text.clone(),
                        cue: field.placeholder.clone(),
                        enabled: field.enabled,
                        does: Do::Text(field.action.clone()),
                    },
                ),
            ],
        ),
        Item::Check(check) => Node::leaf(
            format!("{key}/check"),
            Leaf::Check {
                label: check.label.clone(),
                checked: check.checked,
                enabled: check.enabled,
                does: Do::Flag(check.action.clone()),
            },
        ),
        Item::Choice(choice) => choice_node(key, choice),
        Item::File(file) => file_node(key, file, near),
        Item::Buttons(row) => buttons(key, &row.buttons, near, false),
        Item::Progress(progress) => {
            let mut parts = Vec::new();
            if let Some(text) = &progress.label {
                let font = if progress.fraction.is_some() {
                    Font::Bold
                } else {
                    Font::Body
                };
                parts.push(label(format!("{key}/label"), text, font, Tone::Plain));
            }
            let bar = Node::leaf(
                format!("{key}/bar"),
                Leaf::Bar {
                    fraction: progress.fraction,
                    short: false,
                },
            );
            parts.push(match progress.fraction {
                Some(fraction) => Node::row(
                    format!("{key}/line"),
                    None,
                    bar,
                    Some(label(
                        format!("{key}/percent"),
                        &text::percent(fraction),
                        Font::Body,
                        Tone::Plain,
                    )),
                ),
                None => bar,
            });
            if let Some(detail) = &progress.detail {
                parts.push(label(
                    format!("{key}/detail"),
                    detail,
                    Font::Body,
                    Tone::Muted,
                ));
            }
            Node::column(format!("{key}/progress"), Gap::Tight, parts)
        }
        Item::Checklist(list) => {
            let lines = list
                .entries
                .iter()
                .map(|entry| entry_node(&format!("{key}/e:{}", entry.id), entry, local))
                .collect();
            Node::column(format!("{key}/checklist"), Gap::Small, lines)
        }
        Item::Steps(steps) => Node::flow(
            format!("{key}/steps"),
            steps
                .steps
                .iter()
                .map(|step| {
                    let step_key = format!("{key}/s:{}", step.id);
                    if step.current {
                        Node::boxed(
                            format!("{step_key}/pill"),
                            Fill::Current,
                            Gap::Tight,
                            label(step_key, &step.label, Font::Bold, Tone::Plain),
                        )
                    } else {
                        Node::boxed(
                            format!("{step_key}/plain"),
                            Fill::Clear,
                            Gap::Tight,
                            label(
                                step_key,
                                &step.label,
                                Font::Body,
                                if step.done { Tone::Plain } else { Tone::Muted },
                            ),
                        )
                    }
                })
                .collect(),
            false,
        ),
        Item::List(list) => Node::column(
            format!("{key}/list"),
            Gap::Small,
            list.rows
                .iter()
                .map(|row| {
                    let row_key = format!("{key}/l:{}", row.id);
                    Node::boxed(
                        format!("{row_key}/box"),
                        Fill::Row,
                        Gap::Medium,
                        Node::column(
                            format!("{row_key}/items"),
                            Gap::Small,
                            items(&row_key, &row.items, local),
                        ),
                    )
                })
                .collect(),
        ),
        Item::Term(term) => Node::column(
            format!("{key}/term"),
            Gap::Tight,
            vec![
                label(format!("{key}/name"), &term.name, Font::Bold, Tone::Plain),
                label(
                    format!("{key}/explanation"),
                    &term.explanation,
                    Font::Body,
                    Tone::Plain,
                ),
            ],
        ),
        Item::Details(details) => {
            let toggle_key = format!("{key}/open");
            let open = local.is_open(&toggle_key);
            let head = Node::leaf(
                toggle_key.clone(),
                Leaf::Button {
                    label: details.title.clone(),
                    look: Look::Expander { open },
                    enabled: true,
                    tip: None,
                    does: Do::Toggle(toggle_key.clone()),
                },
            );
            if !open {
                return head;
            }
            Node::column(
                format!("{key}/details"),
                Gap::Small,
                vec![
                    head,
                    Node::new(
                        format!("{key}/indent"),
                        Kind::Indent {
                            body: Box::new(Node::column(
                                format!("{key}/inside"),
                                Gap::Small,
                                items(key, &details.items, local),
                            )),
                        },
                    ),
                ],
            )
        }
    }
}

/// The most options that are shown as radio buttons; more go into a
/// drop-down list.
pub const MOST_RADIOS: usize = 4;

fn choice_node(key: &str, choice: &Choice) -> Node {
    let mut parts = Vec::new();
    if let Some(name) = &choice.label {
        parts.push(label(format!("{key}/label"), name, Font::Body, Tone::Plain));
    }
    if choice.options.len() <= MOST_RADIOS {
        let radios = choice
            .options
            .iter()
            .enumerate()
            .map(|(index, option)| {
                Node::leaf(
                    format!("{key}/o:{}", option.id),
                    Leaf::Radio {
                        label: option.label.clone(),
                        checked: choice.selected == Some(index),
                        enabled: choice.enabled,
                        group: index == 0,
                        push: false,
                        tip: option.hint.clone(),
                        does: Do::Index {
                            action: choice.action.clone(),
                            index,
                            chosen: choice.selected == Some(index),
                        },
                    },
                )
            })
            .collect();
        parts.push(Node::column(format!("{key}/radios"), Gap::Tight, radios));
    } else {
        parts.push(Node::leaf(
            format!("{key}/combo"),
            Leaf::Combo {
                options: choice.options.iter().map(|o| o.label.clone()).collect(),
                selected: choice.selected,
                enabled: choice.enabled,
                does: Do::Choose {
                    action: choice.action.clone(),
                    chosen: choice.selected,
                },
            },
        ));
    }
    Node::column(format!("{key}/choice"), Gap::Tight, parts)
}

fn file_node(key: &str, file: &FileRow, near: &[String]) -> Node {
    let mut parts = Vec::new();
    if let Some(name) = &file.label {
        parts.push(label(format!("{key}/label"), name, Font::Bold, Tone::Plain));
    }
    if let Some(path) = &file.path {
        parts.push(Node::leaf(
            format!("{key}/path"),
            Leaf::Value {
                text: path.clone(),
                mono: false,
                tone: Tone::Plain,
            },
        ));
    }
    let mut all: Vec<Button> = file.buttons.clone();
    all.extend(file.clear.clone());
    parts.push(buttons(&format!("{key}/buttons"), &all, near, false));
    Node::column(format!("{key}/file"), Gap::Tight, parts)
}

fn entry_node(key: &str, entry: &CheckEntry, local: &Local) -> Node {
    let (glyph, tone) = text::check_glyph(entry.state, entry.required);
    let title = label(
        format!("{key}/title"),
        &entry.label,
        Font::Bold,
        Tone::Plain,
    );
    let title = with_help(key, title, entry.help.as_ref(), local);
    let head = Node::row(
        format!("{key}/head"),
        None,
        title,
        Some(label(
            format!("{key}/state"),
            &entry.state_label,
            Font::Bold,
            text::check_tone(entry.state, entry.required),
        )),
    );
    let mut body = vec![
        head,
        label(
            format!("{key}/explanation"),
            &entry.explanation,
            Font::Body,
            Tone::Plain,
        ),
    ];
    if entry.fraction.is_some()
        || entry.state == CheckState::Checking && entry.progress_text.is_some()
    {
        body.push(Node::leaf(
            format!("{key}/bar"),
            Leaf::Bar {
                fraction: entry.fraction,
                short: false,
            },
        ));
    }
    if let Some(said) = &entry.progress_text {
        body.push(label(
            format!("{key}/progress"),
            said,
            Font::Body,
            Tone::Muted,
        ));
    }
    if !entry.buttons.is_empty() {
        body.push(buttons(
            &format!("{key}/buttons"),
            &entry.buttons,
            std::slice::from_ref(&entry.explanation),
            false,
        ));
    }
    Node::boxed(
        format!("{key}/box"),
        Fill::Row,
        Gap::Medium,
        Node::row(
            format!("{key}/line"),
            Some(Node::leaf(
                format!("{key}/glyph"),
                Leaf::Glyph { glyph, tone },
            )),
            Node::column(format!("{key}/body"), Gap::Small, body),
            None,
        ),
    )
}

// ----------------------------------------------------------------------
// Documents
// ----------------------------------------------------------------------

/// A paragraph of a document as the rich edit control holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocPara {
    /// Where it starts, in UTF-16 units.
    pub start: i32,
    /// Where it ends, without the `\r`.
    pub end: i32,
    /// What it is.
    pub kind: ParaKind,
}

/// What a paragraph of a document is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParaKind {
    /// A title.
    Heading,
    /// A title of a part.
    Subheading,
    /// Running text.
    Para,
    /// An entry with a bullet.
    Bullet,
    /// An entry with this number.
    Numbered(u16),
    /// A command line.
    Code,
}

/// A run of characters of a document in a style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocSpan {
    /// Where it starts, in UTF-16 units.
    pub start: i32,
    /// Where it ends.
    pub end: i32,
    /// How it is written.
    pub style: wpi_app::ui::SpanStyle,
    /// The place of its link among the links, if it is one.
    pub link: Option<usize>,
}

/// A document as the text of a rich edit control, with the places of its
/// paragraphs, styles and links.
#[derive(Debug, Clone, PartialEq)]
pub struct DocText {
    /// The text; paragraphs end in `\r`.
    pub text: String,
    /// The paragraphs.
    pub paras: Vec<DocPara>,
    /// The styled runs.
    pub spans: Vec<DocSpan>,
    /// The actions of the links, in order.
    pub links: Vec<Action>,
}

impl DocText {
    /// The link at a character, if any.
    pub fn link_at(&self, position: i32) -> Option<usize> {
        self.spans
            .iter()
            .find(|span| span.link.is_some() && span.start <= position && position < span.end)
            .and_then(|span| span.link)
    }
}

/// Lays out a document as the text of a rich edit control.
pub fn doc_text(doc: &Doc) -> DocText {
    let mut out = DocText {
        text: String::new(),
        paras: Vec::new(),
        spans: Vec::new(),
        links: Vec::new(),
    };
    let mut at = 0i32;
    let push_para =
        |out: &mut DocText, at: &mut i32, kind: ParaKind, spans: &[wpi_app::ui::Span]| {
            if !out.text.is_empty() {
                out.text.push('\r');
                *at += 1;
            }
            let start = *at;
            for span in spans {
                // A line break inside a paragraph would start a new one.
                let text = span.text.replace(['\r', '\n'], " ");
                let length = text.encode_utf16().count() as i32;
                let link = span.link.as_ref().map(|action| {
                    out.links.push(action.clone());
                    out.links.len() - 1
                });
                out.spans.push(DocSpan {
                    start: *at,
                    end: *at + length,
                    style: span.style,
                    link,
                });
                out.text.push_str(&text);
                *at += length;
            }
            out.paras.push(DocPara {
                start,
                end: *at,
                kind,
            });
        };
    let plain = |text: &str| {
        vec![wpi_app::ui::Span {
            text: text.to_owned(),
            style: wpi_app::ui::SpanStyle::Plain,
            link: None,
        }]
    };
    for block in &doc.blocks {
        match block {
            Block::Heading { text } => {
                push_para(&mut out, &mut at, ParaKind::Heading, &plain(text))
            }
            Block::Subheading { text } => {
                push_para(&mut out, &mut at, ParaKind::Subheading, &plain(text))
            }
            Block::Para { spans } => push_para(&mut out, &mut at, ParaKind::Para, spans),
            Block::Bullets { entries } => {
                for entry in entries {
                    push_para(&mut out, &mut at, ParaKind::Bullet, entry);
                }
            }
            Block::Numbered { entries } => {
                for (index, entry) in entries.iter().enumerate() {
                    let number = u16::try_from(index + 1).unwrap_or(u16::MAX);
                    push_para(&mut out, &mut at, ParaKind::Numbered(number), entry);
                }
            }
            Block::Code { text } => {
                // Each line of a command is a paragraph of its own.
                for line in text.lines() {
                    let mono = vec![wpi_app::ui::Span {
                        text: line.to_owned(),
                        style: wpi_app::ui::SpanStyle::Mono,
                        link: None,
                    }];
                    push_para(&mut out, &mut at, ParaKind::Code, &mono);
                }
            }
        }
    }
    out
}

// ----------------------------------------------------------------------
// Whole parts of the window
// ----------------------------------------------------------------------

/// The page: its title, what holds above every page, and the cards.
pub fn page(frame: &Frame, local: &Local) -> Node {
    let mut parts = vec![label(
        "page/title".to_owned(),
        &frame.page.title,
        Font::Page,
        Tone::Plain,
    )];
    if !frame.status.is_empty() {
        parts.push(Node::column(
            "status",
            Gap::Medium,
            items("status", &frame.status, local),
        ));
    }
    for card in &frame.page.cards {
        parts.push(card_node(card, local));
    }
    Node::column("page", Gap::Large, parts)
}

fn card_node(card: &Card, local: &Local) -> Node {
    let key = format!("c:{}", card.id);
    let mut parts = Vec::new();
    if let Some(title) = &card.title {
        parts.push(label(
            format!("{key}/title"),
            title,
            Font::Title,
            Tone::Plain,
        ));
    }
    parts.extend(items(&key, &card.items, local));
    Node::boxed(
        format!("{key}/box"),
        Fill::Card,
        Gap::Large,
        Node::column(format!("{key}/items"), Gap::Medium, parts),
    )
}

/// An overlay as the inside of its window or band. The answers come last,
/// at the right for a dialog.
pub fn overlay(overlay: &Overlay, local: &Local) -> Node {
    let key = format!("o:{}", overlay.id);
    let mut parts = Vec::new();
    if let Some(title) = &overlay.title {
        let font = if overlay.kind == OverlayKind::Operation {
            Font::Title
        } else {
            Font::Heading
        };
        parts.push(label(format!("{key}/title"), title, font, overlay.tone));
    }
    let shown: Vec<Item> = if overlay.kind == OverlayKind::Operation {
        text::band_items(overlay)
    } else {
        overlay.items.clone()
    };
    parts.extend(items(&key, &shown, local));
    if !overlay.buttons.is_empty() {
        let dialog = matches!(
            overlay.kind,
            OverlayKind::Confirmation | OverlayKind::Result
        );
        let near = nearby_texts(&shown);
        parts.push(buttons(
            &format!("{key}/answers"),
            &overlay.buttons,
            &near,
            dialog,
        ));
    }
    Node::column(format!("{key}/items"), Gap::Medium, parts)
}

/// What the button that starts the program again as administrator says.
pub const RESTART_LABEL: &str = "Restart as administrator";

/// The line next to it that says why.
pub const RESTART_WHY: &str =
    "Some tasks open the phone as a disk. Windows allows that only to an administrator.";

/// The button that starts the program again as administrator, and why.
/// `enabled` is false while an operation runs.
pub fn restart(enabled: bool) -> Node {
    Node::column(
        "admin",
        Gap::Tight,
        vec![
            Node::leaf(
                "admin/button",
                Leaf::Button {
                    label: RESTART_LABEL.to_owned(),
                    look: Look::Shield,
                    enabled,
                    tip: (!enabled).then(|| {
                        "Wait until the operation has ended. It must not be cut off.".to_owned()
                    }),
                    does: Do::Restart,
                },
            ),
            label("admin/why".to_owned(), RESTART_WHY, Font::Body, Tone::Muted),
        ],
    )
}

/// What the header shows: the phone, the marks, Simple or Advanced, the
/// button of the log. In a narrow window the pages come below as a
/// drop-down list, and the restart as administrator when it is offered.
pub fn header(frame: &Frame, narrow: bool, admin: Option<bool>) -> Node {
    let mut phone = vec![Node::leaf(
        "head/phone",
        Leaf::Label {
            text: frame.phone_line.text.clone(),
            font: Font::Bold,
            tone: Tone::Plain,
            tip: frame.phone_line.detail.clone(),
        },
    )];
    if frame.phone_line.busy {
        phone.push(Node::leaf(
            "head/busy",
            Leaf::Bar {
                fraction: None,
                short: true,
            },
        ));
    }
    let mut tools = Vec::new();
    for badge in &frame.badges {
        tools.push(Node::boxed(
            format!("head/badge:{}/pill", badge.id),
            Fill::Pill(badge.tone),
            Gap::Tight,
            label(
                format!("head/badge:{}", badge.id),
                &badge.text,
                Font::Bold,
                badge.tone,
            ),
        ));
    }
    let mode = &frame.mode;
    let segments: Vec<Node> = mode
        .options
        .iter()
        .enumerate()
        .map(|(index, option)| {
            Node::leaf(
                format!("head/mode:{}", option.id),
                Leaf::Radio {
                    label: option.label.clone(),
                    checked: mode.selected == Some(index),
                    enabled: mode.enabled,
                    group: index == 0,
                    push: true,
                    tip: option.hint.clone(),
                    does: Do::Index {
                        action: mode.action.clone(),
                        index,
                        chosen: mode.selected == Some(index),
                    },
                },
            )
        })
        .collect();
    tools.push(Node::new(
        "head/mode",
        Kind::Flow {
            gap: Gap::None,
            items: segments,
            end: false,
        },
    ));
    tools.push(Node::leaf(
        "head/log",
        Leaf::Toggle {
            label: frame.log.toggle.label.clone(),
            checked: frame.log.shown,
            does: Do::Send(frame.log.toggle.action.clone()),
        },
    ));
    let top = Node::row(
        "head/top",
        None,
        Node::flow("head/phone-line", phone, false),
        Some(Node::flow("head/tools", tools, true)),
    )
    .centred();
    if !narrow {
        return top;
    }
    let mut parts = vec![top, nav_combo(&frame.navigation)];
    if let Some(enabled) = admin {
        parts.push(restart(enabled));
    }
    Node::column("head/narrow", Gap::Small, parts)
}

/// The pages as a drop-down list, for a narrow window.
pub fn nav_combo(groups: &[NavGroup]) -> Node {
    let entries: Vec<_> = groups.iter().flat_map(|group| &group.items).collect();
    let chosen = entries.iter().position(|entry| entry.selected);
    Node::leaf(
        "head/pages",
        Leaf::Combo {
            options: entries.iter().map(|entry| entry.title.clone()).collect(),
            selected: chosen,
            enabled: true,
            does: Do::OneOf {
                actions: entries.iter().map(|entry| entry.action.clone()).collect(),
                chosen,
            },
        },
    )
}

/// The head of the log pane: its title and its buttons.
pub fn log_head(log: &Log) -> Node {
    Node::row(
        "log/head",
        None,
        label("log/title".to_owned(), &log.title, Font::Bold, Tone::Plain),
        Some(Node::flow(
            "log/buttons",
            log.buttons
                .iter()
                .map(|each| button(format!("log/b:{}", each.id), each))
                .collect(),
            true,
        )),
    )
    .centred()
}

/// The band that says that the program waits for the operation before it
/// closes.
pub fn closing() -> Node {
    Node::row(
        "closing",
        Some(Node::leaf(
            "closing/bar",
            Leaf::Bar {
                fraction: None,
                short: true,
            },
        )),
        label(
            "closing/text".to_owned(),
            text::WAITING_TO_CLOSE,
            Font::Bold,
            Tone::Warning,
        ),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use wpi_app::demo::scenes;
    use wpi_app::ui;

    fn all_leaves(frame: &Frame, local: &Local) -> Vec<(String, Leaf)> {
        let mut trees = vec![
            page(frame, local),
            header(frame, true, Some(true)),
            log_head(&frame.log),
        ];
        if let Some(overlay) = &frame.overlay {
            trees.push(super::overlay(overlay, local));
        }
        trees
            .iter()
            .flat_map(|tree| {
                tree.leaves()
                    .into_iter()
                    .map(|(key, leaf)| (key.to_owned(), leaf.clone()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn the_keys_of_every_scene_are_unique() {
        for scene in scenes::all() {
            let frame = ui::frame(&scene.state);
            for tree in [
                page(&frame, &Local::default()),
                header(&frame, true, Some(true)),
            ] {
                let mut seen = HashSet::new();
                for (key, _) in tree.leaves() {
                    assert!(seen.insert(key.to_owned()), "{}: {key} twice", scene.name);
                }
            }
            if let Some(overlay) = &frame.overlay {
                let tree = overlay_tree(overlay);
                let mut seen = HashSet::new();
                for (key, _) in tree.leaves() {
                    assert!(seen.insert(key.to_owned()), "{}: {key} twice", scene.name);
                }
            }
        }
    }

    fn overlay_tree(overlay: &Overlay) -> Node {
        super::overlay(overlay, &Local::default())
    }

    /// Every text of a frame that has to be in some control.
    fn words(frame: &Frame) -> Vec<String> {
        fn of(items: &[Item], out: &mut Vec<String>) {
            for item in items {
                match item {
                    Item::Text(text) => out.push(text.text.clone()),
                    Item::Note(note) => out.extend([note.label.clone(), note.text.clone()]),
                    Item::Doc(doc) => out.extend(doc_text(doc).text.split('\r').map(str::to_owned)),
                    Item::Rows(rows) => {
                        for row in &rows.rows {
                            out.extend([text::row_name(&row.label).to_owned(), row.value.clone()]);
                        }
                    }
                    Item::Field(field) => out.push(field.label.clone()),
                    Item::Check(check) => out.push(check.label.clone()),
                    Item::Choice(choice) => {
                        out.extend(choice.label.clone());
                        if choice.options.len() <= MOST_RADIOS {
                            out.extend(choice.options.iter().map(|o| o.label.clone()));
                        }
                    }
                    Item::File(file) => {
                        out.extend(file.label.clone());
                        out.extend(file.path.clone());
                        out.extend(file.buttons.iter().map(|b| b.label.clone()));
                    }
                    Item::Buttons(row) => out.extend(row.buttons.iter().map(|b| b.label.clone())),
                    Item::Progress(progress) => {
                        out.extend(progress.label.clone());
                        out.extend(progress.detail.clone());
                    }
                    Item::Checklist(list) => {
                        for entry in &list.entries {
                            out.extend([
                                entry.state_label.clone(),
                                entry.label.clone(),
                                entry.explanation.clone(),
                            ]);
                            out.extend(entry.progress_text.clone());
                            out.extend(entry.buttons.iter().map(|b| b.label.clone()));
                        }
                    }
                    Item::Steps(steps) => out.extend(steps.steps.iter().map(|s| s.label.clone())),
                    Item::List(list) => {
                        for row in &list.rows {
                            of(&row.items, out);
                        }
                    }
                    Item::Term(term) => out.extend([term.name.clone(), term.explanation.clone()]),
                    Item::Details(details) => out.push(details.title.clone()),
                }
            }
        }
        let mut out = vec![frame.phone_line.text.clone(), frame.page.title.clone()];
        out.extend(frame.badges.iter().map(|b| b.text.clone()));
        out.extend(frame.mode.options.iter().map(|o| o.label.clone()));
        of(&frame.status, &mut out);
        for card in &frame.page.cards {
            out.extend(card.title.clone());
            of(&card.items, &mut out);
        }
        if let Some(overlay) = &frame.overlay {
            out.extend(overlay.title.clone());
            if overlay.kind == OverlayKind::Operation {
                of(&text::band_items(overlay), &mut out);
            } else {
                of(&overlay.items, &mut out);
            }
            out.extend(overlay.buttons.iter().map(|b| b.label.clone()));
        }
        out.retain(|word| !word.trim().is_empty());
        out
    }

    #[test]
    fn every_text_of_every_scene_is_in_a_control() {
        for scene in scenes::all() {
            let frame = ui::frame(&scene.state);
            let shown: Vec<String> = all_leaves(&frame, &Local::default())
                .iter()
                .map(|(_, leaf)| leaf.text().replace(['\r', '\n'], " "))
                .collect();
            for word in words(&frame) {
                let word = word.replace(['\r', '\n'], " ");
                assert!(
                    shown.iter().any(|text| text.contains(word.trim())),
                    "{}: {word:?} is in no control",
                    scene.name
                );
            }
        }
    }

    #[test]
    fn a_choice_of_few_options_is_radio_buttons_and_of_many_a_list() {
        let option = |id: &str| ui::ChoiceOption {
            id: id.to_owned(),
            label: id.to_owned(),
            hint: None,
        };
        let mut choice = Choice {
            id: "c".to_owned(),
            label: Some("Pick".to_owned()),
            options: vec![option("a"), option("b")],
            selected: Some(1),
            enabled: true,
            action: Action::Quit,
        };
        let classes = |choice: &Choice| -> Vec<Class> {
            choice_node("k", choice)
                .leaves()
                .iter()
                .map(|(_, leaf)| leaf.class())
                .collect()
        };
        assert_eq!(
            classes(&choice),
            [
                Class::Label,
                Class::Radio { push: false },
                Class::Radio { push: false }
            ]
        );
        choice.options = ["a", "b", "c", "d", "e"].map(option).to_vec();
        assert_eq!(classes(&choice), [Class::Label, Class::Combo]);
    }

    #[test]
    fn a_folded_item_opens_by_its_toggle() {
        let details = Item::Details(ui::Details {
            id: "more".to_owned(),
            title: "More".to_owned(),
            items: vec![Item::Text(ui::Text {
                id: "t".to_owned(),
                text: "Inside".to_owned(),
                role: TextRole::Body,
                tone: Tone::Plain,
                help: None,
            })],
        });
        let mut local = Local::default();
        let closed = items("c", std::slice::from_ref(&details), &local);
        let leaves = closed[0].leaves();
        assert_eq!(leaves.len(), 1);
        let Do::Toggle(key) = leaves[0].1.does().clone() else {
            panic!("a toggle")
        };
        local.toggle(&key);
        let open = items("c", std::slice::from_ref(&details), &local);
        let texts: Vec<String> = open[0]
            .leaves()
            .iter()
            .map(|(_, leaf)| leaf.text())
            .collect();
        assert!(texts.iter().any(|text| text == "Inside"), "{texts:?}");
        assert!(texts[0].starts_with('\u{25BE}'), "open: {texts:?}");
    }

    #[test]
    fn a_document_keeps_the_places_of_its_links() {
        let link = Action::OpenUrl {
            url: "https://example.org".to_owned(),
        };
        let doc = Doc {
            id: "d".to_owned(),
            blocks: vec![
                Block::Heading {
                    text: "Title".to_owned(),
                },
                Block::Para {
                    spans: vec![
                        ui::Span {
                            text: "See ".to_owned(),
                            style: ui::SpanStyle::Plain,
                            link: None,
                        },
                        ui::Span {
                            text: "här".to_owned(),
                            style: ui::SpanStyle::Bold,
                            link: Some(link.clone()),
                        },
                    ],
                },
                Block::Numbered {
                    entries: vec![vec![], vec![]],
                },
                Block::Code {
                    text: "a\nb".to_owned(),
                },
            ],
        };
        let text = doc_text(&doc);
        assert_eq!(text.text, "Title\rSee här\r\r\ra\rb");
        assert_eq!(text.links, [link]);
        // "Title\r" is 6, "See " is 4: the link starts at 10.
        assert_eq!(text.link_at(10), Some(0));
        assert_eq!(text.link_at(12), Some(0));
        assert_eq!(text.link_at(13), None);
        assert_eq!(text.link_at(9), None);
        let kinds: Vec<ParaKind> = text.paras.iter().map(|p| p.kind).collect();
        assert_eq!(
            kinds,
            [
                ParaKind::Heading,
                ParaKind::Para,
                ParaKind::Numbered(1),
                ParaKind::Numbered(2),
                ParaKind::Code,
                ParaKind::Code
            ]
        );
    }

    #[test]
    fn the_narrow_header_holds_the_pages_and_the_restart() {
        let frame = ui::frame(&scenes::named("home").expect("home"));
        let wide = header(&frame, false, Some(true));
        assert!(wide.leaves().iter().all(|(key, _)| *key != "head/pages"));
        let narrow = header(&frame, true, Some(true));
        let keys: Vec<&str> = narrow.leaves().iter().map(|(key, _)| *key).collect();
        assert!(keys.contains(&"head/pages"), "{keys:?}");
        assert!(keys.contains(&"admin/button"), "{keys:?}");
        let elevated = header(&frame, true, None);
        assert!(
            elevated
                .leaves()
                .iter()
                .all(|(key, _)| *key != "admin/button")
        );
    }
}
