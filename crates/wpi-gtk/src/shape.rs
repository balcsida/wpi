//! How a frame maps onto controls, as plain data.
//!
//! The widgets are made and updated in `view`, which needs a display. What
//! decides whether a control can stay alive when a new frame arrives does not:
//! it is here, so that it is tested without a toolkit.
//!
//! A control is kept when the id and the [`Shape`] of its item are the same in
//! the new frame. The shape holds what a widget cannot change about itself
//! later, such as the number of buttons in a row. Everything else, the texts,
//! the tones and the states, is set on the living widget.

use wpi_app::ui::{
    Block, Check, CheckEntry, Choice, Doc, Field, FileRow, Item, Row, TermItem, Text,
};

/// What a live control is made of, as far as it cannot be changed in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    /// A text, with or without the "?" for a term.
    Text {
        /// Whether a term is explained next to it.
        help: bool,
    },
    /// A label that stands out and a text.
    Note,
    /// A longer text, as the kinds and sizes of its parts.
    Doc(Vec<BlockShape>),
    /// A text field.
    Field,
    /// A box to tick.
    Check,
    /// A choice, as the ids of its options.
    Choice(Vec<String>),
    /// A name and a value.
    Row,
    /// A file or folder, as the ids of its buttons.
    File {
        /// The ids of the buttons that ask for a file.
        buttons: Vec<String>,
        /// Whether a button takes the choice back.
        clear: bool,
        /// Whether the row has a name.
        label: bool,
    },
    /// A row of buttons, as their ids.
    Buttons(Vec<String>),
    /// A bar, or a spinner when how far it is cannot be told.
    Progress {
        /// Whether the fraction is known.
        known: bool,
    },
    /// A checklist, as the shape of each line.
    Checklist(Vec<(String, EntryShape)>),
    /// The steps of an assistant, as their ids.
    Steps(Vec<String>),
    /// A list, as the ids of its rows.
    List(Vec<String>),
    /// An entry of the glossary.
    Term,
    /// Items that open on request.
    Details,
}

/// A part of a [`Doc`], as far as its widget cannot change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockShape {
    /// A title.
    Heading,
    /// A title of a part.
    Subheading,
    /// A paragraph.
    Para,
    /// A list with bullets, and the number of its entries.
    Bullets(usize),
    /// A numbered list, and the number of its entries.
    Numbered(usize),
    /// A command line.
    Code,
}

/// A line of a checklist, as far as its widget cannot change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryShape {
    /// Whether a term is explained next to the label.
    pub help: bool,
    /// Whether a download bar is shown.
    pub bar: bool,
    /// Whether a text about the download is shown.
    pub progress_text: bool,
    /// The ids of the buttons.
    pub buttons: Vec<String>,
}

/// The shape of a line of a checklist.
pub fn entry_shape(entry: &CheckEntry) -> EntryShape {
    EntryShape {
        help: entry.help.is_some(),
        bar: entry.fraction.is_some(),
        progress_text: entry.progress_text.is_some(),
        buttons: entry.buttons.iter().map(|b| b.id.clone()).collect(),
    }
}

fn block_shape(block: &Block) -> BlockShape {
    match block {
        Block::Heading { .. } => BlockShape::Heading,
        Block::Subheading { .. } => BlockShape::Subheading,
        Block::Para { .. } => BlockShape::Para,
        Block::Bullets { entries } => BlockShape::Bullets(entries.len()),
        Block::Numbered { entries } => BlockShape::Numbered(entries.len()),
        Block::Code { .. } => BlockShape::Code,
    }
}

/// The shape of the blocks of a document.
pub fn doc_shape(doc: &Doc) -> Vec<BlockShape> {
    doc.blocks.iter().map(block_shape).collect()
}

fn ids<T>(things: &[T], id: impl Fn(&T) -> &str) -> Vec<String> {
    things.iter().map(|thing| id(thing).to_owned()).collect()
}

/// The shape of an item that is a free widget (everything but the items that
/// are drawn as rows of a boxed list, see [`RunKind`]).
pub fn shape_of(item: &Item) -> Shape {
    match item {
        Item::Text(Text { help, .. }) => Shape::Text {
            help: help.is_some(),
        },
        Item::Note(_) => Shape::Note,
        Item::Doc(doc) => Shape::Doc(doc_shape(doc)),
        Item::Rows(_) | Item::Field(_) | Item::Check(_) | Item::Choice(_) | Item::File(_) => {
            // These are rows; the caller asked for the wrong thing, but a
            // shape that never matches anything else is the safe answer.
            run_kind(item).map_or(Shape::Row, |kind| kind.shape())
        }
        Item::Buttons(buttons) => Shape::Buttons(ids(&buttons.buttons, |b| &b.id)),
        Item::Progress(progress) => Shape::Progress {
            known: progress.fraction.is_some(),
        },
        Item::Checklist(list) => Shape::Checklist(
            list.entries
                .iter()
                .map(|entry| (entry.id.clone(), entry_shape(entry)))
                .collect(),
        ),
        Item::Steps(steps) => Shape::Steps(ids(&steps.steps, |s| &s.id)),
        Item::List(list) => Shape::List(ids(&list.rows, |r| &r.id)),
        Item::Term(_) => Shape::Term,
        Item::Details(_) => Shape::Details,
    }
}

/// An item that is drawn as a row of a boxed list.
#[derive(Debug, Clone, Copy)]
pub enum RunKind<'a> {
    /// A name and a value, one row of a `Rows` item.
    Row(&'a Row),
    /// A text field.
    Field(&'a Field),
    /// A box to tick.
    Check(&'a Check),
    /// A choice.
    Choice(&'a Choice),
    /// A file or folder.
    File(&'a FileRow),
    /// An entry of the glossary.
    Term(&'a TermItem),
}

impl RunKind<'_> {
    /// The shape of the row.
    pub fn shape(&self) -> Shape {
        match self {
            RunKind::Row(_) => Shape::Row,
            RunKind::Field(_) => Shape::Field,
            RunKind::Check(_) => Shape::Check,
            RunKind::Choice(choice) => Shape::Choice(ids(&choice.options, |o| &o.id)),
            RunKind::File(file) => Shape::File {
                buttons: ids(&file.buttons, |b| &b.id),
                clear: file.clear.is_some(),
                label: file.label.is_some(),
            },
            RunKind::Term(_) => Shape::Term,
        }
    }
}

/// A row of a boxed list, with the key that keeps it alive from one frame to
/// the next.
#[derive(Debug, Clone)]
pub struct RunEntry<'a> {
    /// Unique within the run: the id of the item, and for a name and value
    /// the id of the row after it.
    pub key: String,
    /// What the row is.
    pub kind: RunKind<'a>,
}

/// Part of a card: a free item, or a run of consecutive rows that share one
/// boxed list.
#[derive(Debug, Clone)]
pub enum Segment<'a> {
    /// An item with a widget of its own.
    Free(&'a Item),
    /// Rows next to each other.
    Run(Vec<RunEntry<'a>>),
}

/// The run entries that an item gives, or `None` for a free item.
fn run_of(item: &Item) -> Option<Vec<RunEntry<'_>>> {
    let one = |kind| {
        Some(vec![RunEntry {
            key: item.id().to_owned(),
            kind,
        }])
    };
    match item {
        Item::Rows(rows) => Some(
            rows.rows
                .iter()
                .map(|row| RunEntry {
                    key: format!("{}/{}", rows.id, row.id),
                    kind: RunKind::Row(row),
                })
                .collect(),
        ),
        Item::Field(field) => one(RunKind::Field(field)),
        Item::Check(check) => one(RunKind::Check(check)),
        Item::Choice(choice) => one(RunKind::Choice(choice)),
        Item::File(file) => one(RunKind::File(file)),
        Item::Term(term) => one(RunKind::Term(term)),
        _ => None,
    }
}

fn run_kind(item: &Item) -> Option<RunKind<'_>> {
    run_of(item).and_then(|mut entries| {
        if entries.len() == 1 {
            entries.pop().map(|entry| entry.kind)
        } else {
            None
        }
    })
}

/// Cuts the items of a card into free items and runs of rows.
pub fn segments(items: &[Item]) -> Vec<Segment<'_>> {
    let mut out: Vec<Segment<'_>> = Vec::new();
    for item in items {
        match run_of(item) {
            Some(entries) => match out.last_mut() {
                Some(Segment::Run(run)) => run.extend(entries),
                _ => out.push(Segment::Run(entries)),
            },
            None => out.push(Segment::Free(item)),
        }
    }
    out
}

/// The key of a segment among its neighbours. A free item keeps its id; a run
/// is told apart by its place among the runs.
pub fn segment_keys(segments: &[Segment<'_>]) -> Vec<String> {
    let mut runs = 0;
    segments
        .iter()
        .map(|segment| match segment {
            Segment::Free(item) => format!("item:{}", item.id()),
            Segment::Run(_) => {
                runs += 1;
                format!("run:{}", runs - 1)
            }
        })
        .collect()
}

/// What happens to the old controls when a list of wanted ones arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// For each wanted control, in order: the index of the old control that
    /// is kept, or `None` for a new one.
    pub keep: Vec<Option<usize>>,
    /// The old controls that go away.
    pub drop: Vec<usize>,
}

/// Matches wanted controls (key and shape) with the old ones. A control is
/// kept when its key and its shape are the same; each old control is kept at
/// most once.
pub fn plan<K: PartialEq, S: PartialEq>(old: &[(K, S)], wanted: &[(K, S)]) -> Plan {
    let mut taken = vec![false; old.len()];
    let keep: Vec<Option<usize>> = wanted
        .iter()
        .map(|(key, shape)| {
            let found = old
                .iter()
                .enumerate()
                .position(|(index, (old_key, old_shape))| {
                    !taken[index] && old_key == key && old_shape == shape
                });
            if let Some(index) = found {
                taken[index] = true;
            }
            found
        })
        .collect();
    let drop = taken
        .iter()
        .enumerate()
        .filter_map(|(index, taken)| (!taken).then_some(index))
        .collect();
    Plan { keep, drop }
}

/// Whether the widgets that are kept already stand in the wanted order, so
/// that none has to be moved. `kept` are the old indexes of the kept
/// controls, in the wanted order.
pub fn in_order(kept: &[usize]) -> bool {
    kept.windows(2).all(|pair| pair[0] < pair[1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use wpi_app::ui::{Action, Button, ButtonRole, Buttons, Rows, Tone};

    fn button(id: &str) -> Button {
        Button {
            id: id.to_owned(),
            label: id.to_owned(),
            hint: None,
            enabled: true,
            why_disabled: None,
            role: ButtonRole::Normal,
            action: Action::Quit,
        }
    }

    fn text(id: &str) -> Item {
        Item::Text(Text {
            id: id.to_owned(),
            text: id.to_owned(),
            role: wpi_app::ui::TextRole::Body,
            tone: Tone::Plain,
            help: None,
        })
    }

    fn field(id: &str) -> Item {
        Item::Field(Field {
            id: id.to_owned(),
            label: id.to_owned(),
            text: String::new(),
            placeholder: None,
            enabled: true,
            action: Action::Quit,
        })
    }

    fn rows(id: &str, rows: &[&str]) -> Item {
        Item::Rows(Rows {
            id: id.to_owned(),
            rows: rows
                .iter()
                .map(|row| Row {
                    id: (*row).to_owned(),
                    label: (*row).to_owned(),
                    value: String::new(),
                    tone: Tone::Plain,
                    monospace: false,
                })
                .collect(),
        })
    }

    #[test]
    fn rows_next_to_each_other_share_one_run() {
        let items = [
            text("intro"),
            rows("facts", &["a", "b"]),
            field("name"),
            text("outro"),
            field("other"),
        ];
        let cut = segments(&items);
        assert_eq!(cut.len(), 4);
        assert!(matches!(cut[0], Segment::Free(_)));
        let Segment::Run(run) = &cut[1] else {
            panic!("a run: {cut:?}")
        };
        let keys: Vec<&str> = run.iter().map(|entry| entry.key.as_str()).collect();
        assert_eq!(keys, ["facts/a", "facts/b", "name"]);
        assert!(matches!(cut[2], Segment::Free(_)));
        assert!(matches!(&cut[3], Segment::Run(run) if run.len() == 1));
        assert_eq!(
            segment_keys(&cut),
            ["item:intro", "run:0", "item:outro", "run:1"]
        );
    }

    #[test]
    fn a_text_between_two_rows_cuts_the_run_in_two() {
        let items = [field("a"), text("t"), field("b")];
        assert_eq!(segments(&items).len(), 3);
    }

    #[test]
    fn an_empty_rows_item_makes_an_empty_run_that_joins_its_neighbours() {
        let items = [field("a"), rows("none", &[]), field("b")];
        let cut = segments(&items);
        assert_eq!(cut.len(), 1);
        assert!(matches!(&cut[0], Segment::Run(run) if run.len() == 2));
    }

    #[test]
    fn the_shape_of_buttons_is_their_ids() {
        let one = Item::Buttons(Buttons {
            id: "b".to_owned(),
            buttons: vec![button("a"), button("b")],
        });
        let other = Item::Buttons(Buttons {
            id: "b".to_owned(),
            buttons: vec![button("a")],
        });
        assert_ne!(shape_of(&one), shape_of(&other));
        assert_eq!(shape_of(&one), shape_of(&one.clone()));
    }

    #[test]
    fn a_text_that_gains_a_term_changes_shape() {
        let mut item = text("t");
        let before = shape_of(&item);
        if let Item::Text(text) = &mut item {
            text.help = Some(wpi_app::ui::Term {
                name: "x".to_owned(),
                explanation: "y".to_owned(),
            });
        }
        assert_ne!(before, shape_of(&item));
    }

    #[test]
    fn the_options_of_a_choice_are_part_of_its_shape() {
        let choice = |options: &[&str]| Choice {
            id: "c".to_owned(),
            label: None,
            options: options
                .iter()
                .map(|id| wpi_app::ui::ChoiceOption {
                    id: (*id).to_owned(),
                    label: (*id).to_owned(),
                    hint: None,
                })
                .collect(),
            selected: Some(0),
            enabled: true,
            action: Action::Quit,
        };
        assert_eq!(
            RunKind::Choice(&choice(&["a", "b"])).shape(),
            RunKind::Choice(&choice(&["a", "b"])).shape()
        );
        assert_ne!(
            RunKind::Choice(&choice(&["a", "b"])).shape(),
            RunKind::Choice(&choice(&["a", "c"])).shape()
        );
    }

    #[test]
    fn plan_keeps_what_has_the_same_key_and_shape() {
        let old = [("a", 1), ("b", 1), ("c", 2)];
        let wanted = [("c", 2), ("x", 1), ("a", 1), ("b", 9)];
        let plan = plan(&old, &wanted);
        assert_eq!(plan.keep, [Some(2), None, Some(0), None]);
        // "b" changed its shape, so the old one goes and a new one is made.
        assert_eq!(plan.drop, [1]);
    }

    #[test]
    fn plan_uses_an_old_control_once() {
        let old = [("a", 1)];
        let wanted = [("a", 1), ("a", 1)];
        let plan = plan(&old, &wanted);
        assert_eq!(plan.keep, [Some(0), None]);
        assert!(plan.drop.is_empty());
    }

    #[test]
    fn the_order_check_sees_a_move() {
        assert!(in_order(&[0, 2, 5]));
        assert!(in_order(&[]));
        assert!(!in_order(&[2, 0]));
    }

    #[test]
    fn a_block_changes_shape_when_a_list_grows() {
        let one = Doc {
            id: "d".to_owned(),
            blocks: vec![Block::Bullets {
                entries: vec![vec![]],
            }],
        };
        let two = Doc {
            id: "d".to_owned(),
            blocks: vec![Block::Bullets {
                entries: vec![vec![], vec![]],
            }],
        };
        assert_ne!(doc_shape(&one), doc_shape(&two));
    }
}
