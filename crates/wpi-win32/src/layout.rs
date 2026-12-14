//! Where every control of a tree goes, given the sizes of its texts.
//!
//! The sizes come from a [`Measure`], which the window code answers with the
//! fonts of Windows and the tests with simple rules, so that the layout is
//! tested without a window. All lengths of the tree are in pixels at 96 DPI
//! and are scaled to the DPI given.

use crate::geom::{Rect, Size, scale};
use crate::plan::{Fill, Kind, Leaf, Node};

/// Tells how big a control needs to be.
pub trait Measure {
    /// The size of a control that may be at most `width` wide. A control
    /// that fills its line (an edit control, a bar, a wrapped text) says
    /// `width`, or less for a text that is shorter.
    fn leaf(&self, key: &str, leaf: &Leaf, width: i32) -> Size;
}

/// A control with its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    /// The key of its leaf.
    pub key: String,
    /// Where it goes.
    pub rect: Rect,
    /// What lies behind it.
    pub fill: Fill,
}

/// A box that is drawn: a card, a row, a mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deco {
    /// Where.
    pub rect: Rect,
    /// How it is filled.
    pub fill: Fill,
}

/// The places of a tree.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Layout {
    /// The controls, in reading order.
    pub leaves: Vec<Placed>,
    /// The boxes to draw, the outer ones first.
    pub decos: Vec<Deco>,
    /// The height of everything.
    pub height: i32,
}

/// The narrowest a middle part of a row may be before the row goes below
/// each other, at 96 DPI.
const NARROWEST_BODY: i32 = 200;

/// Below this width a table puts its values under the names, at 96 DPI.
const NARROWEST_TABLE: i32 = 360;

/// How far folded items are moved to the right, at 96 DPI.
const INDENT: i32 = 20;

struct Engine<'a> {
    measure: &'a dyn Measure,
    dpi: u32,
    out: Layout,
}

impl Engine<'_> {
    fn px(&self, length: i32) -> i32 {
        scale(length, self.dpi)
    }

    /// How many leaves and boxes are placed so far.
    fn mark(&self) -> (usize, usize) {
        (self.out.leaves.len(), self.out.decos.len())
    }

    /// Moves the parts placed after each mark down to the middle of
    /// `height`. The parts follow each other: a part ends where the next
    /// begins.
    fn center(&mut self, parts: &[((usize, usize), i32)], height: i32) {
        for (index, ((leaves, decos), part)) in parts.iter().enumerate() {
            let shift = (height - part) / 2;
            if shift <= 0 {
                continue;
            }
            let (leaf_end, deco_end) = parts.get(index + 1).map_or(
                (self.out.leaves.len(), self.out.decos.len()),
                |(mark, _)| *mark,
            );
            for placed in &mut self.out.leaves[*leaves..leaf_end] {
                placed.rect.y += shift;
            }
            for deco in &mut self.out.decos[*decos..deco_end] {
                deco.rect.y += shift;
            }
        }
    }

    /// How wide a box wants to be when it has room, at most `max`.
    fn natural(&self, node: &Node, max: i32) -> i32 {
        let max = max.max(0);
        let wanted = match &node.kind {
            Kind::Leaf(leaf) => self.measure.leaf(&node.key, leaf, max).w,
            Kind::Column { items, .. } => items
                .iter()
                .map(|item| self.natural(item, max))
                .max()
                .unwrap_or(0),
            Kind::Flow { gap, items, .. } => {
                let gaps = self.px(gap.px()) * (items.len() as i32 - 1).max(0);
                items
                    .iter()
                    .map(|item| self.natural(item, max))
                    .sum::<i32>()
                    + gaps
            }
            Kind::Row {
                lead, body, trail, ..
            } => {
                let gap = self.px(8);
                let mut sum = self.natural(body, max);
                for side in [lead, trail].into_iter().flatten() {
                    sum += self.natural(side, max) + gap;
                }
                sum
            }
            Kind::Table { rows } => {
                let names = rows
                    .iter()
                    .map(|(name, _)| self.natural(name, max))
                    .max()
                    .unwrap_or(0);
                let values = rows
                    .iter()
                    .map(|(_, value)| self.natural(value, max))
                    .max()
                    .unwrap_or(0);
                names + self.px(12) + values
            }
            Kind::Boxed { pad, body, .. } => {
                let pad = self.px(pad.px());
                self.natural(body, max - 2 * pad) + 2 * pad
            }
            Kind::Indent { body } => self.natural(body, max - self.px(INDENT)) + self.px(INDENT),
        };
        wanted.min(max)
    }

    /// Places a box at `x`, `y` within `width`, and returns its height.
    fn place(&mut self, node: &Node, x: i32, y: i32, width: i32, fill: Fill) -> i32 {
        let width = width.max(0);
        match &node.kind {
            Kind::Leaf(leaf) => {
                let size = self.measure.leaf(&node.key, leaf, width);
                self.out.leaves.push(Placed {
                    key: node.key.clone(),
                    rect: Rect::new(x, y, size.w.min(width), size.h),
                    fill,
                });
                size.h
            }
            Kind::Column { gap, items } => {
                let gap = self.px(gap.px());
                let mut at = y;
                let mut first = true;
                for item in items {
                    let top = if first { at } else { at + gap };
                    let height = self.place(item, x, top, width, fill);
                    if height > 0 {
                        at = top + height;
                        first = false;
                    }
                }
                at - y
            }
            Kind::Flow { gap, items, end } => {
                self.flow(items, x, y, width, self.px(gap.px()), *end, fill)
            }
            Kind::Row {
                lead,
                body,
                trail,
                middle,
            } => {
                let gap = self.px(8);
                let lead_w = lead.as_ref().map(|lead| self.natural(lead, width));
                let trail_w = trail.as_ref().map(|trail| self.natural(trail, width));
                let used = lead_w.map_or(0, |w| w + gap) + trail_w.map_or(0, |w| w + gap);
                let body_w = width - used;
                let sides = lead.is_some() || trail.is_some();
                if sides && body_w < self.px(NARROWEST_BODY).min(width / 2) {
                    // Too narrow: below each other.
                    let mut at = y;
                    if let (Some(lead), Some(w)) = (lead, lead_w) {
                        at += self.place(lead, x, at, w, fill) + self.px(4);
                    }
                    at += self.place(body, x, at, width, fill);
                    if let (Some(trail), Some(w)) = (trail, trail_w) {
                        at += self.px(4) + self.place(trail, x, at + self.px(4), w, fill);
                    }
                    return at - y;
                }
                let mut parts = Vec::new();
                let mut left = x;
                if let (Some(lead), Some(w)) = (lead, lead_w) {
                    let mark = self.mark();
                    parts.push((mark, self.place(lead, left, y, w, fill)));
                    left += w + gap;
                }
                let mark = self.mark();
                parts.push((mark, self.place(body, left, y, body_w, fill)));
                if let (Some(trail), Some(w)) = (trail, trail_w) {
                    let mark = self.mark();
                    parts.push((mark, self.place(trail, x + width - w, y, w, fill)));
                }
                let height = parts.iter().map(|(_, h)| *h).max().unwrap_or(0);
                if *middle {
                    self.center(&parts, height);
                }
                height
            }
            Kind::Table { rows } => {
                let row_gap = self.px(8);
                let stacked = width < self.px(NARROWEST_TABLE);
                let names_w = rows
                    .iter()
                    .map(|(name, _)| self.natural(name, width))
                    .max()
                    .unwrap_or(0)
                    .min(width * 2 / 5);
                let gap = self.px(12);
                let mut at = y;
                for (index, (name, value)) in rows.iter().enumerate() {
                    if index > 0 {
                        at += row_gap;
                    }
                    if stacked {
                        at += self.place(name, x, at, width, fill);
                        at += self.place(value, x, at, width, fill);
                    } else {
                        let left = self.place(name, x, at, names_w, fill);
                        let right =
                            self.place(value, x + names_w + gap, at, width - names_w - gap, fill);
                        at += left.max(right);
                    }
                }
                at - y
            }
            Kind::Boxed {
                fill: inner,
                pad,
                body,
            } => {
                let pad = self.px(pad.px());
                if *inner == Fill::Clear {
                    return self.place(body, x + pad, y + pad, width - 2 * pad, fill) + 2 * pad;
                }
                let index = self.out.decos.len();
                self.out.decos.push(Deco {
                    rect: Rect::new(x, y, width, 0),
                    fill: *inner,
                });
                let height = self.place(body, x + pad, y + pad, width - 2 * pad, *inner) + 2 * pad;
                self.out.decos[index].rect.h = height;
                height
            }
            Kind::Indent { body } => {
                let indent = self.px(INDENT);
                self.place(body, x + indent, y, width - indent, fill)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn flow(
        &mut self,
        items: &[Node],
        x: i32,
        y: i32,
        width: i32,
        gap: i32,
        end: bool,
        fill: Fill,
    ) -> i32 {
        let widths: Vec<i32> = items.iter().map(|item| self.natural(item, width)).collect();
        // Cut into lines.
        let mut lines: Vec<Vec<usize>> = Vec::new();
        let mut used = 0;
        for (index, w) in widths.iter().enumerate() {
            match lines.last_mut() {
                Some(line) if used + gap + w <= width => {
                    line.push(index);
                    used += gap + w;
                }
                _ => {
                    lines.push(vec![index]);
                    used = *w;
                }
            }
        }
        let mut at = y;
        for (number, line) in lines.iter().enumerate() {
            if number > 0 {
                at += self.px(8);
            }
            let total: i32 = line.iter().map(|&index| widths[index]).sum::<i32>()
                + gap * (line.len() as i32 - 1);
            let mut left = if end { x + width - total } else { x };
            let mut parts = Vec::new();
            for &index in line {
                let mark = self.mark();
                parts.push((
                    mark,
                    self.place(&items[index], left, at, widths[index], fill),
                ));
                left += widths[index] + gap;
            }
            let height = parts.iter().map(|(_, h)| *h).max().unwrap_or(0);
            // The things of a line stand on its middle, as text and buttons do.
            self.center(&parts, height);
            at += height;
        }
        at - y
    }
}

/// Places a tree at `x`, `y` within `width` pixels, at `dpi`. `fill` is
/// what lies behind it.
pub fn layout(
    root: &Node,
    x: i32,
    y: i32,
    width: i32,
    dpi: u32,
    measure: &dyn Measure,
    fill: Fill,
) -> Layout {
    let mut engine = Engine {
        measure,
        dpi,
        out: Layout::default(),
    };
    let height = engine.place(root, x, y, width, fill);
    engine.out.height = height;
    engine.out
}

/// How wide a tree wants to be, at most `max`.
pub fn natural_width(root: &Node, max: i32, dpi: u32, measure: &dyn Measure) -> i32 {
    let engine = Engine {
        measure,
        dpi,
        out: Layout::default(),
    };
    engine.natural(root, max)
}

/// The rules for the sizes of controls in the tests: a character is 7
/// pixels wide and a line 16 high, at 96 DPI. Close enough to Segoe UI 9
/// to find what does not fit.
#[derive(Debug, Clone, Copy)]
pub struct Rough {
    /// The DPI.
    pub dpi: u32,
}

impl Rough {
    fn wrapped(&self, text: &str, width: i32, per_char: i32, line: i32) -> Size {
        let per_char = scale(per_char, self.dpi);
        let line = scale(line, self.dpi);
        let mut lines = 1;
        let mut used = 0;
        let mut widest = 0;
        for word in text.split(' ') {
            let w = word.chars().count() as i32 * per_char;
            if used > 0 && used + per_char + w > width {
                lines += 1;
                widest = widest.max(used);
                used = w.min(width);
            } else {
                used += if used > 0 { per_char } else { 0 } + w;
            }
            // A word longer than the line breaks within itself.
            while used > width && width > 0 {
                lines += 1;
                used -= width;
                widest = width;
            }
        }
        widest = widest.max(used);
        Size::new(widest.min(width), lines * line)
    }
}

impl Measure for Rough {
    fn leaf(&self, _: &str, leaf: &Leaf, width: i32) -> Size {
        let px = |length| scale(length, self.dpi);
        match leaf {
            Leaf::Label { text, font, .. } => {
                let (per_char, line) = match font {
                    crate::plan::Font::Page => (12, 32),
                    crate::plan::Font::Heading => (10, 24),
                    crate::plan::Font::Title => (8, 20),
                    _ => (7, 16),
                };
                self.wrapped(text, width, per_char, line)
            }
            Leaf::Glyph { .. } => Size::new(px(16).min(width), px(16)),
            Leaf::Button { label, .. }
            | Leaf::Check { label, .. }
            | Leaf::Radio { label, .. }
            | Leaf::Toggle { label, .. } => {
                let pad = px(24);
                let text = self.wrapped(label, (width - pad).max(1), 7, 16);
                Size::new(
                    (text.w + pad).min(width).max(px(32).min(width)),
                    text.h.max(px(16)) + px(10),
                )
            }
            Leaf::Edit { .. } | Leaf::Combo { .. } => Size::new(width, px(26)),
            Leaf::Value { text, .. } => {
                let text = self.wrapped(text, width, 7, 16);
                Size::new(width.min(text.w + px(8)), text.h)
            }
            Leaf::Bar { short: true, .. } => Size::new(width.min(px(80)), px(8)),
            Leaf::Bar { .. } => Size::new(width, px(8)),
            Leaf::Doc { doc, .. } => {
                let text = crate::plan::doc_text(doc);
                let height: i32 = text
                    .text
                    .split('\r')
                    .map(|para| self.wrapped(para, width - px(20), 7, 18).h)
                    .sum();
                Size::new(width, height)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{self, Local};
    use wpi_app::demo::scenes;
    use wpi_app::ui;

    fn no_overlaps(layout: &Layout, what: &str) {
        for (index, one) in layout.leaves.iter().enumerate() {
            for other in &layout.leaves[index + 1..] {
                assert!(
                    !one.rect.overlaps(&other.rect),
                    "{what}: {} {:?} overlaps {} {:?}",
                    one.key,
                    one.rect,
                    other.key,
                    other.rect
                );
            }
        }
    }

    fn within(layout: &Layout, width: i32, what: &str) {
        for placed in &layout.leaves {
            assert!(
                placed.rect.x >= 0 && placed.rect.right() <= width,
                "{what}: {} at {:?} is outside 0..{width}",
                placed.key,
                placed.rect
            );
        }
        for deco in &layout.decos {
            assert!(
                deco.rect.right() <= width,
                "{what}: a box at {:?}",
                deco.rect
            );
        }
    }

    #[test]
    fn every_scene_fits_narrow_and_wide_without_overlaps() {
        for scene in scenes::all() {
            let frame = ui::frame(&scene.state);
            for (width, dpi) in [(380, 96), (820, 96), (570, 144)] {
                let measure = Rough { dpi };
                let page = plan::page(&frame, &Local::default());
                let placed = layout(&page, 0, 0, width, dpi, &measure, Fill::Page);
                let what = format!("{} at {width}", scene.name);
                no_overlaps(&placed, &what);
                within(&placed, width, &what);
                assert!(placed.height > 0);
                let header = plan::header(&frame, width < 600, Some(true));
                let placed = layout(&header, 0, 0, width, dpi, &measure, Fill::Chrome);
                no_overlaps(&placed, &format!("header of {what}"));
                within(&placed, width, &format!("header of {what}"));
                if let Some(overlay) = &frame.overlay {
                    let tree = plan::overlay(overlay, &Local::default());
                    let placed = layout(&tree, 0, 0, width, dpi, &measure, Fill::Dialog);
                    no_overlaps(&placed, &format!("overlay of {what}"));
                    within(&placed, width, &format!("overlay of {what}"));
                }
            }
        }
    }

    #[test]
    fn a_row_goes_below_each_other_when_narrow() {
        let text = |key: &str, words: &str| {
            Node::leaf(
                key,
                Leaf::Label {
                    text: words.to_owned(),
                    font: plan::Font::Body,
                    tone: ui::Tone::Plain,
                    tip: None,
                },
            )
        };
        let row = Node::row(
            "r",
            None,
            text("body", "The body of the row"),
            Some(text("side", "A long text at the side of the row")),
        );
        let measure = Rough { dpi: 96 };
        let wide = layout(&row, 0, 0, 800, 96, &measure, Fill::Page);
        assert_eq!(wide.leaves[0].rect.y, wide.leaves[1].rect.y, "side by side");
        let narrow = layout(&row, 0, 0, 300, 96, &measure, Fill::Page);
        assert!(narrow.leaves[1].rect.y > narrow.leaves[0].rect.y, "below");
        assert!(narrow.height > wide.height);
    }

    #[test]
    fn a_flow_wraps_and_a_dialog_flow_ends_at_the_right() {
        let button = |key: &str| {
            Node::leaf(
                key,
                Leaf::Button {
                    label: "Button".to_owned(),
                    look: plan::Look::Push,
                    enabled: true,
                    tip: None,
                    does: plan::Do::Nothing,
                },
            )
        };
        let measure = Rough { dpi: 96 };
        let flow = Node::flow("f", vec![button("a"), button("b"), button("c")], true);
        let wide = layout(&flow, 0, 0, 500, 96, &measure, Fill::Page);
        assert_eq!(wide.leaves[2].rect.right(), 500);
        assert!(wide.leaves.iter().all(|placed| placed.rect.y == 0));
        let narrow = layout(&flow, 0, 0, 150, 96, &measure, Fill::Page);
        assert!(narrow.leaves[2].rect.y > 0, "the last goes to a new line");
        no_overlaps(&narrow, "narrow flow");
    }

    #[test]
    fn a_card_is_a_box_around_its_items() {
        let frame = ui::frame(&scenes::named("home").expect("home"));
        let page = plan::page(&frame, &Local::default());
        let placed = layout(&page, 10, 20, 600, 96, &Rough { dpi: 96 }, Fill::Page);
        let cards: Vec<&Deco> = placed
            .decos
            .iter()
            .filter(|d| d.fill == Fill::Card)
            .collect();
        assert!(!cards.is_empty());
        for leaf in placed.leaves.iter().filter(|p| p.key.starts_with("c:")) {
            assert!(
                cards.iter().any(|card| card.rect.contains(&leaf.rect)),
                "{} is in no card",
                leaf.key
            );
        }
        assert_eq!(placed.leaves[0].rect.x, 10);
        assert_eq!(placed.leaves[0].rect.y, 20);
    }

    #[test]
    fn lengths_grow_with_the_dpi() {
        let frame = ui::frame(&scenes::named("home").expect("home"));
        let page = plan::page(&frame, &Local::default());
        let small = layout(&page, 0, 0, 600, 96, &Rough { dpi: 96 }, Fill::Page);
        let large = layout(&page, 0, 0, 1200, 192, &Rough { dpi: 192 }, Fill::Page);
        let ratio = f64::from(large.height) / f64::from(small.height);
        assert!((1.8..2.2).contains(&ratio), "{ratio}");
    }
}
