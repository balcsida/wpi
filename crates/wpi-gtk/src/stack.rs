//! A column of controls that follows a list of items, and the column of the
//! cards of a page.
//!
//! This is where "update in place" happens. A new list of items is matched
//! with the controls that are there (see [`shape::plan`]): a control whose id
//! and shape are the same stays and gets its new values, a new one is made,
//! and one that is gone is removed. The order is fixed by moving widgets,
//! not by making them again, so the keyboard focus stays where it is.

use gtk::prelude::*;
use wpi_app::ui::{Card, Item};

use crate::common::Ctx;
use crate::items::{Live, new_item};
use crate::rows::RunView;
use crate::shape::{self, Segment, Shape, plan};

/// Makes `container` hold exactly `wanted`, in this order, moving as little
/// as possible. Widgets that are in the container and stay there are not
/// removed, so they keep the focus.
pub fn arrange(container: &gtk::Box, wanted: &[gtk::Widget]) {
    let mut child = container.first_child();
    while let Some(current) = child {
        let next = current.next_sibling();
        if !wanted.contains(&current) {
            container.remove(&current);
        }
        child = next;
    }
    let mut previous: Option<gtk::Widget> = None;
    for widget in wanted {
        let parent = widget.parent();
        let in_place = parent
            .as_ref()
            .is_some_and(|parent| parent == container.upcast_ref::<gtk::Widget>())
            && widget.prev_sibling() == previous;
        if !in_place {
            if parent.is_some() {
                container.reorder_child_after(widget, previous.as_ref());
            } else {
                container.insert_child_after(widget, previous.as_ref());
            }
        }
        previous = Some(widget.clone());
    }
}

enum NodeLive {
    Free(Box<dyn Live>),
    Run(RunView),
}

struct Node {
    key: String,
    /// `None` for a run: every run can take any rows.
    shape: Option<Shape>,
    live: NodeLive,
}

impl Node {
    fn widget(&self) -> gtk::Widget {
        match &self.live {
            NodeLive::Free(live) => live.widget(),
            NodeLive::Run(run) => run.widget(),
        }
    }
}

/// The controls of a list of items, from top to bottom.
pub struct Stack {
    root: gtk::Box,
    nodes: Vec<Node>,
    ctx: Ctx,
}

impl Stack {
    /// An empty column. `spacing` is the space between its controls.
    pub fn new(ctx: &Ctx, spacing: i32) -> Self {
        Stack {
            root: gtk::Box::new(gtk::Orientation::Vertical, spacing),
            nodes: Vec::new(),
            ctx: ctx.clone(),
        }
    }

    /// The widget.
    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// Whether there is no control.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Makes the column show these items.
    pub fn sync(&mut self, items: &[Item]) {
        let segments = shape::segments(items);
        let keys = shape::segment_keys(&segments);
        let wanted: Vec<(String, Option<Shape>)> = segments
            .iter()
            .zip(keys)
            .map(|(segment, key)| {
                let shape = match segment {
                    Segment::Free(item) => Some(shape::shape_of(item)),
                    Segment::Run(_) => None,
                };
                (key, shape)
            })
            .collect();
        let old: Vec<(String, Option<Shape>)> = self
            .nodes
            .iter()
            .map(|node| (node.key.clone(), node.shape.clone()))
            .collect();
        let plan = plan(&old, &wanted);

        let mut before: Vec<Option<Node>> = std::mem::take(&mut self.nodes)
            .into_iter()
            .map(Some)
            .collect();
        let mut nodes = Vec::with_capacity(segments.len());
        for ((segment, (key, shape)), keep) in segments.iter().zip(wanted).zip(&plan.keep) {
            let mut node = match keep.and_then(|index| before[index].take()) {
                Some(node) => node,
                None => Node {
                    key,
                    shape,
                    live: match segment {
                        Segment::Free(item) => NodeLive::Free(new_item(item, &self.ctx)),
                        Segment::Run(_) => NodeLive::Run(RunView::new(&self.ctx)),
                    },
                },
            };
            match (&mut node.live, segment) {
                (NodeLive::Free(live), Segment::Free(item)) => live.update(item),
                (NodeLive::Run(run), Segment::Run(entries)) => run.update(entries),
                _ => {}
            }
            nodes.push(node);
        }
        let widgets: Vec<gtk::Widget> = nodes.iter().map(Node::widget).collect();
        arrange(&self.root, &widgets);
        self.nodes = nodes;
    }
}

/// A card of a page on the screen.
struct CardView {
    root: gtk::Box,
    title: gtk::Label,
    stack: Stack,
}

impl CardView {
    fn new(card: &Card, ctx: &Ctx) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let title = gtk::Label::builder()
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .build();
        title.add_css_class("title-3");
        title.set_visible(card.title.is_some());
        let stack = Stack::new(ctx, 12);
        root.append(&title);
        root.append(stack.widget());
        CardView { root, title, stack }
    }

    fn update(&mut self, card: &Card) {
        self.title.set_visible(card.title.is_some());
        if let Some(text) = &card.title
            && self.title.label() != text.as_str()
        {
            self.title.set_label(text);
        }
        self.stack.sync(&card.items);
    }
}

/// The cards of a page, from top to bottom.
pub struct CardList {
    root: gtk::Box,
    cards: Vec<(String, bool, CardView)>,
    ctx: Ctx,
}

impl CardList {
    /// An empty column.
    pub fn new(ctx: &Ctx) -> Self {
        CardList {
            root: gtk::Box::new(gtk::Orientation::Vertical, 24),
            cards: Vec::new(),
            ctx: ctx.clone(),
        }
    }

    /// The widget.
    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// Removes every card, as when another page comes.
    pub fn clear(&mut self) {
        self.cards.clear();
        arrange(&self.root, &[]);
    }

    /// Makes the column show these cards. A card is made again only when its
    /// id is new; what is in it follows by [`Stack::sync`].
    pub fn sync(&mut self, cards: &[Card]) {
        let old: Vec<(String, ())> = self
            .cards
            .iter()
            .map(|(id, _, _)| (id.clone(), ()))
            .collect();
        let wanted: Vec<(String, ())> = cards.iter().map(|card| (card.id.clone(), ())).collect();
        let plan = plan(&old, &wanted);
        let mut before: Vec<Option<(String, bool, CardView)>> = std::mem::take(&mut self.cards)
            .into_iter()
            .map(Some)
            .collect();
        let mut views = Vec::with_capacity(cards.len());
        for (card, keep) in cards.iter().zip(&plan.keep) {
            let mut entry = match keep.and_then(|index| before[index].take()) {
                Some(entry) => entry,
                None => (
                    card.id.clone(),
                    card.title.is_some(),
                    CardView::new(card, &self.ctx),
                ),
            };
            entry.2.update(card);
            views.push(entry);
        }
        let widgets: Vec<gtk::Widget> = views
            .iter()
            .map(|(_, _, view)| view.root.clone().upcast())
            .collect();
        arrange(&self.root, &widgets);
        self.cards = views;
    }
}
