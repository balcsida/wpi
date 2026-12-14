//! A window that holds the controls of one tree of the plan and draws the
//! boxes around them.
//!
//! [`Surface::update`] takes a new tree: controls whose key and class stay
//! are kept and only get what changed, the others are made or destroyed,
//! and then everything is measured and placed. What the user does with a
//! control becomes an [`Intent`] in the shared [`Outbox`], which the main
//! window takes after the message that runs now, so that no control is
//! changed while it reports.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use wpi_app::ui::{Action, SpanStyle, Tone, Value};

use crate::diff;
use crate::geom::{Rect, Size};
use crate::layout::{self, Deco, Measure};
use crate::plan::{self, Class, Do, DocText, Fill, Leaf, Look, Node, ParaKind};
use crate::style::{Shared, Style};
use crate::sys::{self, ButtonPart, Event, Hwnd, Reply, TextStyle};

/// What the user asked for with a control.
#[derive(Debug, Clone, PartialEq)]
pub enum Intent {
    /// Send this action to the session.
    Act(Action, Option<Value>),
    /// Open or close a part of the window that the front end keeps.
    Toggle(String),
    /// Start the program again as administrator.
    Restart,
    /// Close the overlay without an answer (Escape, the close box).
    Close,
    /// Press the button with this number, as Enter does.
    Press(u16),
}

/// The code of the message that says the outbox has something.
pub const INTENTS: usize = 1;

/// Where the controls put what the user asked for, for the main window.
pub struct Outbox {
    items: RefCell<Vec<Intent>>,
    main: Cell<Hwnd>,
}

impl Outbox {
    /// An outbox for the main window, which is named later.
    pub fn new() -> Rc<Self> {
        Rc::new(Outbox {
            items: RefCell::new(Vec::new()),
            main: Cell::new(Hwnd::NONE),
        })
    }

    /// Names the main window.
    pub fn set_main(&self, main: Hwnd) {
        self.main.set(main);
    }

    /// Adds an intent and tells the main window, once for all that come
    /// before it looks.
    pub fn send(&self, intent: Intent) {
        let mut items = self.items.borrow_mut();
        let first = items.is_empty();
        items.push(intent);
        drop(items);
        if first && !self.main.get().is_none() {
            sys::post(self.main.get(), INTENTS);
        }
    }

    /// Takes what is there.
    pub fn take(&self) -> Vec<Intent> {
        std::mem::take(&mut *self.items.borrow_mut())
    }
}

/// The numbers of the controls of one main window and its popups: unique,
/// because Enter and Escape reach the main window by number.
#[derive(Clone)]
pub struct Ids(Rc<Cell<u16>>);

impl Ids {
    /// Numbers from 100 on; the ones below are the answers of dialogs.
    pub fn new() -> Self {
        Ids(Rc::new(Cell::new(100)))
    }

    fn next(&self) -> u16 {
        let id = self.0.get();
        self.0.set(if id >= 0xfff0 { 100 } else { id + 1 });
        id
    }
}

impl Default for Ids {
    fn default() -> Self {
        Self::new()
    }
}

/// What a control looks like, for its colours and its drawing.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Paint {
    fill: Fill,
    tone: Tone,
    class: Class,
    look: Option<Look>,
}

/// A control with what it shows.
struct Control {
    key: String,
    class: Class,
    window: Hwnd,
    id: u16,
    leaf: Leaf,
    tip: Option<String>,
    doc: Option<DocText>,
    rect: Rect,
    fill: Fill,
}

/// What the surface knows about its controls.
struct State {
    controls: Vec<Control>,
    tree: Option<Node>,
    origin: (i32, i32),
    width: i32,
    height: i32,
    drawn_with: Option<Rc<Style>>,
}

/// What painting needs; kept apart from the controls, because controls ask
/// for their colours while the surface changes them.
struct Looks {
    base: Fill,
    decos: Vec<Deco>,
    controls: HashMap<isize, Paint>,
}

struct Inner {
    state: RefCell<State>,
    looks: RefCell<Looks>,
    style: Shared,
    outbox: Rc<Outbox>,
    ids: Ids,
    /// The height a rich edit control asked for last.
    requested: Cell<i32>,
    tip: Cell<Hwnd>,
    window: Cell<Hwnd>,
}

/// A window of controls.
pub struct Surface {
    window: Hwnd,
    inner: Rc<Inner>,
}

/// What a test or the main window learns about a control.
#[derive(Debug, Clone)]
pub struct ControlInfo {
    /// The key of its leaf.
    pub key: String,
    /// The control.
    pub window: Hwnd,
    /// What it is.
    pub class: Class,
    /// What the plan wanted it to be.
    pub leaf: Leaf,
    /// Where it is, in the surface.
    pub rect: Rect,
}

impl Surface {
    /// Makes an empty surface as a child of `parent`.
    pub fn new(parent: Hwnd, style: Shared, outbox: Rc<Outbox>, ids: Ids) -> Self {
        let inner = Rc::new(Inner {
            state: RefCell::new(State {
                controls: Vec::new(),
                tree: None,
                origin: (0, 0),
                width: 0,
                height: 0,
                drawn_with: None,
            }),
            looks: RefCell::new(Looks {
                base: Fill::Page,
                decos: Vec::new(),
                controls: HashMap::new(),
            }),
            style,
            outbox,
            ids,
            requested: Cell::new(0),
            tip: Cell::new(Hwnd::NONE),
            window: Cell::new(Hwnd::NONE),
        });
        let weak = Rc::downgrade(&inner);
        let window = sys::create_window(
            sys::Class::Surface,
            Some(parent),
            "",
            Rect::default(),
            Rc::new(move |window, event| handle(&weak, window, event)),
        );
        inner.window.set(window);
        let style = inner.style.get();
        inner.tip.set(sys::tooltip_new(window, style.px(360)));
        Surface { window, inner }
    }

    /// The window.
    pub fn window(&self) -> Hwnd {
        self.window
    }

    /// Shows the controls of `tree`, placed from `origin` within `width`
    /// pixels, on `base`. Returns the height of the tree. Nothing happens
    /// when the tree, the place and the style are the ones of last time.
    pub fn update(&self, tree: &Node, origin: (i32, i32), width: i32, base: Fill) -> i32 {
        let style = self.inner.style.get();
        {
            let state = self.inner.state.borrow();
            let same_style = state
                .drawn_with
                .as_ref()
                .is_some_and(|drawn| Rc::ptr_eq(drawn, &style));
            if same_style
                && state.width == width
                && state.origin == origin
                && state.tree.as_ref() == Some(tree)
                && self.inner.looks.borrow().base == base
            {
                return state.height;
            }
        }
        let visible = sys::is_visible(self.window);
        if visible {
            sys::set_redraw(self.window, false);
        }
        let height = self.rebuild(tree, origin, width, base, &style);
        if visible {
            sys::set_redraw(self.window, true);
            sys::redraw_all(self.window);
        }
        height
    }

    fn rebuild(
        &self,
        tree: &Node,
        origin: (i32, i32),
        width: i32,
        base: Fill,
        style: &Rc<Style>,
    ) -> i32 {
        let inner = &*self.inner;
        let mut state = inner.state.borrow_mut();
        let restyled = !state
            .drawn_with
            .as_ref()
            .is_some_and(|drawn| Rc::ptr_eq(drawn, style));
        let wanted: Vec<(String, Leaf)> = tree
            .leaves()
            .into_iter()
            .map(|(key, leaf)| (key.to_owned(), leaf.clone()))
            .collect();
        let old_keys: Vec<(&str, Class)> = state
            .controls
            .iter()
            .map(|control| (control.key.as_str(), control.class))
            .collect();
        let new_keys: Vec<(&str, Class)> = wanted
            .iter()
            .map(|(key, leaf)| (key.as_str(), leaf.class()))
            .collect();
        let plan = diff::plan(&old_keys, &new_keys);
        let reorder = !diff::in_order(&plan.keep);
        let mut old: Vec<Option<Control>> = std::mem::take(&mut state.controls)
            .into_iter()
            .map(Some)
            .collect();
        for index in &plan.drop {
            if let Some(control) = old[*index].take() {
                if control.tip.is_some() {
                    sys::tooltip_remove_control(inner.tip.get(), self.window, control.window);
                    sys::tooltip_remove(inner.tip.get(), self.window, usize::from(control.id));
                }
                inner
                    .looks
                    .borrow_mut()
                    .controls
                    .remove(&control.window.number());
                sys::destroy(control.window);
            }
        }
        let mut controls = Vec::with_capacity(wanted.len());
        for ((key, leaf), keep) in wanted.into_iter().zip(&plan.keep) {
            let control = match keep.and_then(|index| old[index].take()) {
                Some(mut control) => {
                    apply(&mut control, &leaf, false, style);
                    if restyled {
                        dress(&control, style);
                    }
                    control
                }
                None => {
                    let class = leaf.class();
                    let id = inner.ids.next();
                    let window = sys::create_control(self.window, kind_of(&leaf), id, "");
                    let mut control = Control {
                        key,
                        class,
                        window,
                        id,
                        leaf: leaf.clone(),
                        tip: None,
                        doc: None,
                        rect: Rect::default(),
                        fill: base,
                    };
                    dress(&control, style);
                    apply(&mut control, &leaf, true, style);
                    control
                }
            };
            controls.push(control);
        }
        // A document must hold its text before it can be measured.
        for control in &mut controls {
            if control.class == Class::Doc && (restyled || control.doc.is_none()) {
                fill_doc(control, style);
            }
        }
        // Measure and place.
        let measure = Measurer {
            style,
            text: sys::Measurer::new(),
            surface: self.window,
            controls: &controls,
            requested: &inner.requested,
        };
        let placed = layout::layout(tree, origin.0, origin.1, width, style.dpi, &measure, base);
        drop(measure);
        let mut rects = Vec::with_capacity(controls.len());
        for (control, place) in controls.iter_mut().zip(&placed.leaves) {
            debug_assert_eq!(control.key, place.key);
            control.rect = place.rect;
            let fill_changed = control.fill != place.fill;
            control.fill = place.fill;
            let mut rect = place.rect;
            if control.class == Class::Combo {
                // The height of a drop-down list is the height of its list.
                rect.h += style.px(240);
            }
            rects.push((control.window, rect));
            if control.class == Class::Doc && fill_changed {
                sys::rich_background(control.window, style.palette.back(control.fill));
            }
        }
        sys::place(&rects, reorder);
        // Tooltips.
        let tip = inner.tip.get();
        // A tip is kept twice: on the control, which gets the mouse while it
        // is enabled, and on its rectangle of the surface, which gets the
        // mouse while the control is disabled, so that a disabled button
        // still says why.
        for control in &mut controls {
            let wanted = control.leaf.tip().map(str::to_owned);
            let id = usize::from(control.id);
            match (&control.tip, &wanted) {
                (None, None) => {}
                (Some(_), None) => {
                    sys::tooltip_remove_control(tip, self.window, control.window);
                    sys::tooltip_remove(tip, self.window, id);
                }
                (old, Some(text)) => {
                    sys::tooltip_control(tip, self.window, control.window, text, old.is_some());
                    if old.is_some() {
                        sys::tooltip_update(tip, self.window, id, control.rect, text);
                    } else {
                        sys::tooltip_add(tip, self.window, id, control.rect, text);
                    }
                }
            }
            control.tip = wanted;
        }
        // What painting needs.
        {
            let mut looks = inner.looks.borrow_mut();
            looks.base = base;
            looks.decos = placed.decos;
            looks.controls = controls
                .iter()
                .map(|control| {
                    let (tone, look) = match &control.leaf {
                        Leaf::Label { tone, .. }
                        | Leaf::Glyph { tone, .. }
                        | Leaf::Value { tone, .. } => (*tone, None),
                        Leaf::Button { look, .. } => (Tone::Plain, Some(*look)),
                        _ => (Tone::Plain, None),
                    };
                    (
                        control.window.number(),
                        Paint {
                            fill: control.fill,
                            tone,
                            class: control.class,
                            look,
                        },
                    )
                })
                .collect();
        }
        state.controls = controls;
        state.tree = Some(tree.clone());
        state.origin = origin;
        state.width = width;
        state.height = placed.height;
        state.drawn_with = Some(style.clone());
        sys::invalidate(self.window);
        placed.height
    }

    /// The controls, in reading order.
    pub fn controls(&self) -> Vec<ControlInfo> {
        self.inner
            .state
            .borrow()
            .controls
            .iter()
            .map(|control| ControlInfo {
                key: control.key.clone(),
                window: control.window,
                class: control.class,
                leaf: control.leaf.clone(),
                rect: control.rect,
            })
            .collect()
    }

    /// The control of a window, if it is one of this surface.
    pub fn control_of(&self, window: Hwnd) -> Option<ControlInfo> {
        self.controls()
            .into_iter()
            .find(|control| control.window == window)
    }

    /// The number of the main button that Enter presses while the focus is
    /// on `focus`: the first enabled main button of the same card or
    /// overlay.
    pub fn default_for(&self, focus: Hwnd) -> Option<u16> {
        let state = self.inner.state.borrow();
        let focused = state
            .controls
            .iter()
            .find(|control| control.window == focus)?;
        let part = focused.key.split('/').next()?;
        state
            .controls
            .iter()
            .find(|control| {
                control.key.split('/').next() == Some(part)
                    && matches!(
                        control.leaf,
                        Leaf::Button {
                            look: Look::Main,
                            enabled: true,
                            ..
                        }
                    )
            })
            .map(|control| control.id)
    }

    /// The first enabled button whose key holds `part`.
    pub fn first_button(&self, part: &str) -> Option<(u16, Hwnd)> {
        self.inner
            .state
            .borrow()
            .controls
            .iter()
            .find(|control| {
                control.key.contains(part)
                    && matches!(control.leaf, Leaf::Button { enabled: true, .. })
            })
            .map(|control| (control.id, control.window))
    }

    /// Acts as if the button with this number was clicked, for Enter.
    /// `false` when it is not a button of this surface that can be
    /// clicked: Enter must never do what the mouse cannot.
    pub fn press(&self, id: u16) -> bool {
        let Some(window) = self
            .inner
            .state
            .borrow()
            .controls
            .iter()
            .find(|control| {
                control.id == id && matches!(control.leaf, Leaf::Button { enabled: true, .. })
            })
            .map(|control| control.window)
        else {
            return false;
        };
        command(&self.inner, window, 0);
        true
    }

    /// Forgets the tree, so that the next update measures everything again,
    /// as after a change of the fonts.
    pub fn invalidate_layout(&self) {
        self.inner.state.borrow_mut().tree = None;
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        if sys::exists(self.window) {
            sys::destroy(self.window);
        }
        let tip = self.inner.tip.get();
        if sys::exists(tip) {
            sys::destroy(tip);
        }
    }
}

fn kind_of(leaf: &Leaf) -> sys::ControlKind {
    use sys::ControlKind as Kind;
    match leaf {
        Leaf::Label { .. } | Leaf::Glyph { .. } => Kind::Label,
        Leaf::Button { .. } => Kind::Push,
        Leaf::Check { .. } => Kind::Check,
        Leaf::Radio {
            group, push: false, ..
        } => Kind::Radio { group: *group },
        Leaf::Radio {
            group, push: true, ..
        } => Kind::ToggleRadio { group: *group },
        Leaf::Toggle { .. } => Kind::Toggle,
        Leaf::Edit { .. } => Kind::Edit,
        Leaf::Value { .. } => Kind::Value,
        Leaf::Combo { .. } => Kind::Combo,
        Leaf::Bar { fraction, .. } => Kind::Bar {
            marquee: fraction.is_none(),
        },
        Leaf::Doc { .. } => Kind::Rich,
    }
}

fn font_of(leaf: &Leaf) -> plan::Font {
    match leaf {
        Leaf::Label { font, .. } => *font,
        Leaf::Glyph { .. } => plan::Font::Icon,
        Leaf::Value { mono: true, .. } => plan::Font::Mono,
        _ => plan::Font::Body,
    }
}

/// Gives a control the font and the theme of the style.
fn dress(control: &Control, style: &Style) {
    sys::set_font(control.window, style.fonts.get(font_of(&control.leaf)));
    let theme = match control.class {
        Class::Button | Class::Check | Class::Radio { .. } | Class::Toggle => {
            Some(style.explorer_theme())
        }
        Class::Edit | Class::Combo | Class::Value => Some(style.field_theme()),
        _ => None,
    };
    if let Some(theme) = theme {
        sys::set_theme(control.window, theme);
    }
}

/// Brings a control to what `leaf` wants, touching only what changed.
fn apply(control: &mut Control, leaf: &Leaf, first: bool, style: &Style) {
    let window = control.window;
    let old = std::mem::replace(&mut control.leaf, leaf.clone());
    if !first && font_of(&old) != font_of(leaf) {
        // A label that becomes bold, such as the current step.
        sys::set_font(window, style.fonts.get(font_of(leaf)));
    }
    match leaf {
        Leaf::Edit { text, cue, .. } => {
            let old_text = match &old {
                Leaf::Edit { text, .. } => Some(text),
                _ => None,
            };
            // A text the user is typing is left alone: only a text that
            // the frame itself changed is put in.
            if (first || old_text != Some(text)) && sys::text(window) != *text {
                sys::set_text(window, text);
            }
            let old_cue = match &old {
                Leaf::Edit { cue, .. } => cue.clone(),
                _ => None,
            };
            if first || old_cue != *cue {
                sys::set_cue(window, cue.as_deref().unwrap_or(""));
            }
        }
        Leaf::Doc { doc, .. } => {
            let changed = !matches!(&old, Leaf::Doc { doc: before, .. } if before == doc);
            if first || changed {
                control.doc = None;
            }
        }
        Leaf::Combo {
            options, selected, ..
        } => {
            let old_options = match &old {
                Leaf::Combo { options, .. } => Some(options),
                _ => None,
            };
            if first || old_options != Some(options) {
                sys::combo_clear(window);
                for option in options {
                    sys::combo_add(window, option);
                }
            }
            if first || sys::combo_selected(window) != *selected {
                sys::combo_select(window, *selected);
            }
        }
        Leaf::Bar { fraction, .. } => match fraction {
            Some(fraction) => {
                let permille = (fraction.clamp(0.0, 1.0) * 1000.0).round() as i32;
                sys::set_progress(window, permille);
            }
            None => {
                if first {
                    sys::set_marquee(window, true);
                }
            }
        },
        _ => {
            let text = leaf.text();
            if first || sys::text(window) != text {
                sys::set_text(window, &text);
            }
        }
    }
    if sys::is_enabled(window) != leaf.enabled() {
        sys::enable(window, leaf.enabled());
    }
    let checked = match leaf {
        Leaf::Check { checked, .. }
        | Leaf::Radio { checked, .. }
        | Leaf::Toggle { checked, .. } => Some(*checked),
        _ => None,
    };
    if let Some(checked) = checked
        && sys::is_checked(window) != checked
    {
        sys::set_checked(window, checked);
    }
    if let Leaf::Radio { group, .. } = leaf {
        sys::set_style_bit(window, sys::StyleBit::Group, *group);
    }
    if let Leaf::Button { look, .. } = leaf {
        let old_look = match &old {
            Leaf::Button { look, .. } => Some(*look),
            _ => None,
        };
        if first || old_look != Some(*look) {
            sys::set_default_button(window, *look == Look::Main);
            if *look == Look::Shield {
                sys::set_shield(window);
            }
        }
    }
}

/// The size of a body text in twentieths of a point, for rich edit.
fn body_twips() -> i32 {
    let height = sys::message_font(96).height.abs();
    // At 96 DPI a point is 4/3 pixels.
    height * 15
}

/// Puts the text of a document into its rich edit control.
fn fill_doc(control: &mut Control, style: &Style) {
    let Leaf::Doc { doc, .. } = &control.leaf else {
        return;
    };
    let text = plan::doc_text(doc);
    let window = control.window;
    let palette = &style.palette;
    sys::rich_background(window, palette.back(control.fill));
    sys::rich_set_text(window, &text.text);
    let length = text.text.encode_utf16().count() as i32;
    let twips = body_twips();
    sys::rich_style(
        window,
        0,
        length,
        &sys::CharStyle {
            colour: Some(palette.text),
            twips: Some(twips),
            ..Default::default()
        },
    );
    let mono = style.fonts.get(plan::Font::Mono).face();
    for para in &text.paras {
        let (char_style, para_style) = match para.kind {
            ParaKind::Heading => (
                Some(sys::CharStyle {
                    bold: true,
                    twips: Some(twips * 3 / 2),
                    colour: Some(palette.text),
                    ..Default::default()
                }),
                sys::ParaStyle {
                    before: 60,
                    after: 120,
                    ..Default::default()
                },
            ),
            ParaKind::Subheading => (
                Some(sys::CharStyle {
                    bold: true,
                    twips: Some(twips * 6 / 5),
                    colour: Some(palette.text),
                    ..Default::default()
                }),
                sys::ParaStyle {
                    before: 120,
                    after: 60,
                    ..Default::default()
                },
            ),
            ParaKind::Para => (
                None,
                sys::ParaStyle {
                    after: 120,
                    ..Default::default()
                },
            ),
            ParaKind::Bullet => (
                None,
                sys::ParaStyle {
                    bullet: true,
                    indent: 120,
                    after: 40,
                    ..Default::default()
                },
            ),
            ParaKind::Numbered(number) => (
                None,
                sys::ParaStyle {
                    number: Some(number),
                    indent: 120,
                    after: 40,
                    ..Default::default()
                },
            ),
            ParaKind::Code => (
                Some(sys::CharStyle {
                    face: Some(mono.clone()),
                    colour: Some(palette.text),
                    twips: Some(twips),
                    ..Default::default()
                }),
                sys::ParaStyle {
                    indent: 240,
                    after: 0,
                    ..Default::default()
                },
            ),
        };
        sys::rich_para(window, para.start, para.end, para_style);
        if let Some(char_style) = char_style {
            sys::rich_style(window, para.start, para.end, &char_style);
        }
    }
    for span in &text.spans {
        if span.style == SpanStyle::Plain && span.link.is_none() {
            continue;
        }
        sys::rich_style(
            window,
            span.start,
            span.end,
            &sys::CharStyle {
                bold: span.style == SpanStyle::Bold,
                italic: span.style == SpanStyle::Italic,
                link: span.link.is_some(),
                face: (span.style == SpanStyle::Mono).then(|| mono.clone()),
                twips: Some(twips),
                colour: Some(if span.link.is_some() {
                    palette.link
                } else {
                    palette.text
                }),
            },
        );
    }
    sys::rich_unselect(window);
    control.doc = Some(text);
}

/// Measures the controls with the fonts of the style.
struct Measurer<'a> {
    style: &'a Style,
    text: sys::Measurer,
    surface: Hwnd,
    controls: &'a [Control],
    requested: &'a Cell<i32>,
}

impl Measure for Measurer<'_> {
    fn leaf(&self, key: &str, leaf: &Leaf, width: i32) -> Size {
        let style = self.style;
        let px = |length| style.px(length);
        let fonts = &style.fonts;
        let width = width.max(1);
        match leaf {
            Leaf::Label { text, font, .. } => {
                if text.is_empty() {
                    return Size::default();
                }
                let size = self.text.wrapped(fonts.get(*font), text, width);
                Size::new(size.w.min(width), size.h)
            }
            Leaf::Glyph { glyph, .. } => {
                let size = self
                    .text
                    .line(fonts.get(plan::Font::Icon), &glyph.character().to_string());
                Size::new(size.w.max(px(16)).min(width), size.h.max(fonts.line()))
            }
            Leaf::Button { label, look, .. } => {
                let body = fonts.get(plan::Font::Body);
                match look {
                    Look::Link => {
                        let size = self.text.wrapped(body, label, (width - px(4)).max(1));
                        Size::new((size.w + px(4)).min(width), size.h + px(4))
                    }
                    Look::Expander { .. } => {
                        let size = self
                            .text
                            .wrapped(body, &leaf.text(), (width - px(8)).max(1));
                        Size::new((size.w + px(8)).min(width), size.h + px(8))
                    }
                    Look::Help => {
                        let side = fonts.line() + px(8);
                        Size::new(side.min(width), side)
                    }
                    Look::Push | Look::Main | Look::Danger | Look::Shield => {
                        let extra = if *look == Look::Shield { px(24) } else { 0 };
                        let pad = px(12);
                        let size = self
                            .text
                            .wrapped(body, label, (width - 2 * pad - extra).max(1));
                        Size::new(
                            (size.w + 2 * pad + extra).max(px(88)).min(width),
                            size.h + px(14),
                        )
                    }
                }
            }
            Leaf::Check { label, .. }
            | Leaf::Radio {
                label, push: false, ..
            } => {
                let mark = sys::check_box_size(self.surface);
                let gap = px(8);
                let size = self.text.wrapped(
                    fonts.get(plan::Font::Body),
                    label,
                    (width - mark.w - gap).max(1),
                );
                Size::new(
                    (mark.w + gap + size.w + px(4)).min(width),
                    size.h.max(mark.h) + px(4),
                )
            }
            Leaf::Radio { label, .. } | Leaf::Toggle { label, .. } => {
                let size = self.text.line(fonts.get(plan::Font::Body), label);
                Size::new((size.w + px(28)).max(px(72)).min(width), size.h + px(14))
            }
            Leaf::Edit { .. } => Size::new(width.min(px(560)), fonts.line() + px(14)),
            Leaf::Value { text, mono, .. } => {
                let font = fonts.get(if *mono {
                    plan::Font::Mono
                } else {
                    plan::Font::Body
                });
                let slack = px(10);
                let size = self.text.wrapped(font, text, (width - slack).max(1));
                Size::new((size.w + slack).min(width), size.h + px(2))
            }
            Leaf::Combo { options, .. } => {
                let body = fonts.get(plan::Font::Body);
                let widest = options
                    .iter()
                    .map(|option| self.text.line(body, option).w)
                    .max()
                    .unwrap_or(0);
                Size::new(
                    (widest + px(44)).max(px(140)).min(width),
                    fonts.line() + px(14),
                )
            }
            Leaf::Bar { short: true, .. } => Size::new(px(80).min(width), px(6)),
            Leaf::Bar { .. } => Size::new(width, px(6)),
            Leaf::Doc { .. } => {
                let Some(control) = self.controls.iter().find(|control| control.key == key) else {
                    return Size::new(width, fonts.line());
                };
                if control.doc.is_none() {
                    // The text must be in the control before it can say how
                    // high it is.
                    return Size::new(width, fonts.line());
                }
                self.requested.set(0);
                sys::set_rect(control.window, Rect::new(0, 0, width, px(10)));
                sys::rich_request_height(control.window);
                Size::new(width, self.requested.get().max(fonts.line()) + px(2))
            }
        }
    }
}

fn handle(inner: &Weak<Inner>, _window: Hwnd, event: &mut Event<'_>) -> Reply {
    let Some(inner) = inner.upgrade() else {
        return Reply::Default;
    };
    match event {
        Event::Paint(canvas) => {
            paint(&inner, canvas);
            Reply::Value(0)
        }
        Event::CtlColor { control, dc } => {
            let looks = inner.looks.borrow();
            let Some(paint) = looks.controls.get(&control.number()).copied() else {
                return Reply::Default;
            };
            drop(looks);
            let style = inner.style.get();
            let palette = &style.palette;
            let back = if paint.class == Class::Edit && sys::is_enabled(*control) {
                palette.field
            } else {
                palette.back(paint.fill)
            };
            let text = if sys::is_enabled(*control) {
                palette.tone(paint.tone, paint.fill)
            } else {
                palette.muted
            };
            dc.text(text);
            dc.back(back);
            style.brush(back)
        }
        Event::CustomDraw { from, draw } => {
            if !draw.prepaint {
                return Reply::Default;
            }
            let Some(paint) = inner.looks.borrow().controls.get(&from.number()).copied() else {
                return Reply::Default;
            };
            custom_draw(&inner, *from, paint, draw)
        }
        Event::Command { code, control, .. } => {
            if !control.is_none() {
                command(&inner, *control, *code);
            }
            Reply::Value(0)
        }
        Event::Link { from, position } => {
            let Ok(state) = inner.state.try_borrow() else {
                return Reply::Default;
            };
            let Some(control) = state
                .controls
                .iter()
                .find(|control| control.window == *from)
            else {
                return Reply::Default;
            };
            let link = control.doc.as_ref().and_then(|doc| doc.link_at(*position));
            if let (Some(index), Do::Links(actions)) = (link, control.leaf.does())
                && let Some(action) = actions.get(index)
            {
                inner.outbox.send(Intent::Act(action.clone(), None));
            }
            Reply::Value(0)
        }
        Event::RequestResize { height, .. } => {
            inner.requested.set(*height);
            Reply::Value(0)
        }
        // A text of several lines asks its parent to close when it gets
        // Escape, and any program may ask any window. The default answer
        // would destroy this window with all its controls and leave the
        // page empty, so only its owner takes a surface away.
        Event::Close => Reply::Value(0),
        _ => Reply::Default,
    }
}

/// What a control reported: becomes an intent.
fn command(inner: &Inner, window: Hwnd, code: u16) {
    // While the surface changes its controls, they report the changes as if
    // the user made them; those are not the user's.
    let Ok(state) = inner.state.try_borrow_mut() else {
        return;
    };
    let Some(control) = state
        .controls
        .iter()
        .find(|control| control.window == window)
    else {
        return;
    };
    const CLICKED: u16 = 0;
    const EDIT_CHANGED: u16 = 0x300;
    const SELECTION_CHANGED: u16 = 1;
    let intent = match (control.class, code, control.leaf.does()) {
        (Class::Edit, EDIT_CHANGED, Do::Text(action)) => Some(Intent::Act(
            action.clone(),
            Some(Value::Text(sys::text(window))),
        )),
        (Class::Combo, SELECTION_CHANGED, Do::Choose { action, chosen }) => {
            match sys::combo_selected(window) {
                Some(index) if Some(index) != *chosen => {
                    Some(Intent::Act(action.clone(), Some(Value::Index(index))))
                }
                _ => None,
            }
        }
        (Class::Combo, SELECTION_CHANGED, Do::OneOf { actions, chosen }) => {
            match sys::combo_selected(window) {
                Some(index) if Some(index) != *chosen => actions
                    .get(index)
                    .map(|action| Intent::Act(action.clone(), None)),
                _ => None,
            }
        }
        (Class::Edit | Class::Combo, _, _) => None,
        (_, CLICKED, does) => match does {
            Do::Send(action) => Some(Intent::Act(action.clone(), None)),
            Do::Flag(action) => Some(Intent::Act(
                action.clone(),
                Some(Value::Flag(sys::is_checked(window))),
            )),
            Do::Index {
                action,
                index,
                chosen,
            } => {
                if *chosen {
                    None
                } else {
                    Some(Intent::Act(action.clone(), Some(Value::Index(*index))))
                }
            }
            Do::Toggle(key) => Some(Intent::Toggle(key.clone())),
            Do::Restart => Some(Intent::Restart),
            _ => None,
        },
        _ => None,
    };
    drop(state);
    if let Some(intent) = intent {
        inner.outbox.send(intent);
    }
}

fn paint(inner: &Inner, canvas: &mut sys::Canvas<'_>) {
    let style = inner.style.get();
    let palette = &style.palette;
    let looks = inner.looks.borrow();
    let size = canvas.size();
    canvas.fill(Rect::new(0, 0, size.w, size.h), palette.back(looks.base));
    for deco in &looks.decos {
        let back = palette.back(deco.fill);
        let border = palette.border(deco.fill).unwrap_or(back);
        let radius = match deco.fill {
            Fill::Card | Fill::Dialog => style.px(6),
            Fill::Band | Fill::Chrome | Fill::Page => 0,
            _ => style.px(4),
        };
        match deco.fill {
            Fill::Band => {
                canvas.fill(deco.rect, back);
                let line = Rect::new(deco.rect.x, deco.rect.bottom() - 1, deco.rect.w, 1);
                canvas.fill(line, palette.border);
            }
            Fill::Chrome | Fill::Page => canvas.fill(deco.rect, back),
            _ => canvas.round(deco.rect, radius, back, border),
        }
    }
}

/// Draws the controls that Windows cannot colour by itself: buttons that
/// change the phone, links, the lines that open folded items, and check
/// boxes and radio buttons, whose text a dark theme does not colour.
fn custom_draw(inner: &Inner, window: Hwnd, paint: Paint, draw: &mut sys::CustomDraw<'_>) -> Reply {
    let style = inner.style.get();
    let palette = &style.palette;
    let fonts = &style.fonts;
    let rect = Rect::new(0, 0, draw.rect.w, draw.rect.h);
    let state = draw.state;
    let back = palette.back(paint.fill);
    let text = sys::text(window);
    let text_colour = |normal| {
        if state.disabled {
            palette.muted
        } else {
            normal
        }
    };
    match (paint.class, paint.look) {
        (Class::Button, Some(Look::Danger)) => {
            let part = if state.disabled {
                4
            } else if state.pressed {
                3
            } else if state.hot {
                2
            } else {
                1
            };
            let canvas = &mut draw.canvas;
            canvas.fill(rect, back);
            if !canvas.button_part(window, ButtonPart::Push, part, rect) {
                canvas.round(rect, style.px(4), palette.card, palette.bad);
            }
            if !palette.contrast {
                // A red frame inside the button marks it as well as the
                // colour of its text, for those who do not see red.
                canvas.frame(rect.inset(style.px(2)), text_colour(palette.bad));
            }
            canvas.text(
                rect.inset(style.px(6)),
                &text,
                fonts.get(plan::Font::Bold),
                text_colour(palette.bad),
                TextStyle {
                    center: true,
                    middle: true,
                    ..Default::default()
                },
            );
            if state.focused {
                canvas.focus_rect(rect.inset(style.px(4)));
            }
            sys::SKIP_DEFAULT
        }
        (Class::Button, Some(Look::Link | Look::Expander { .. })) => {
            let link = matches!(paint.look, Some(Look::Link));
            let canvas = &mut draw.canvas;
            canvas.fill(rect, back);
            let font = if link && state.hot {
                fonts.link()
            } else {
                fonts.get(plan::Font::Body)
            };
            let colour = if link { palette.link } else { palette.text };
            let pad = if link { style.px(2) } else { style.px(4) };
            canvas.text(
                rect.inset(pad),
                &text,
                font,
                text_colour(colour),
                TextStyle {
                    wrap: true,
                    ..Default::default()
                },
            );
            if state.focused {
                canvas.focus_rect(rect);
            }
            sys::SKIP_DEFAULT
        }
        (Class::Check | Class::Radio { push: false }, _) => {
            let checked = sys::is_checked(window);
            let mark = sys::check_box_size(window);
            let mut part = if checked { 5 } else { 1 };
            if state.disabled {
                part += 3;
            } else if state.pressed {
                part += 2;
            } else if state.hot {
                part += 1;
            }
            let top = style.px(2) + (fonts.line() - mark.h).max(0) / 2;
            let canvas = &mut draw.canvas;
            canvas.fill(rect, back);
            let which = if paint.class == Class::Check {
                ButtonPart::Check
            } else {
                ButtonPart::Radio
            };
            let mark_rect = Rect::new(0, top, mark.w, mark.h);
            if !canvas.button_part(window, which, part, mark_rect) {
                canvas.frame(mark_rect, palette.text);
                if checked {
                    canvas.fill(mark_rect.inset(style.px(3)), palette.text);
                }
            }
            let text_rect = Rect::new(
                mark.w + style.px(8),
                style.px(2),
                rect.w - mark.w - style.px(8),
                rect.h - style.px(2),
            );
            canvas.text(
                text_rect,
                &text,
                fonts.get(plan::Font::Body),
                text_colour(palette.text),
                TextStyle {
                    wrap: true,
                    ..Default::default()
                },
            );
            if state.focused {
                canvas.focus_rect(Rect::new(
                    text_rect.x - style.px(2),
                    text_rect.y - 1,
                    text_rect.w + style.px(2),
                    text_rect.h,
                ));
            }
            sys::SKIP_DEFAULT
        }
        _ => Reply::Default,
    }
}
