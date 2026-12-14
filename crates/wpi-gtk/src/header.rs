//! The parts of the header bar: the marks, the Simple/Advanced switch and the
//! button of the log.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use wpi_app::ui::{Action, Badge, Button, Choice, Tone, Value};

use crate::common::{Ctx, set_classes};

/// The short marks next to the title, such as the one of the demo.
pub struct BadgeSet {
    root: gtk::Box,
    labels: Vec<(String, gtk::Label)>,
}

const BADGE_CLASSES: [&str; 5] = [
    "wpi-badge-plain",
    "wpi-badge-good",
    "wpi-badge-bad",
    "wpi-badge-warning",
    "wpi-badge-muted",
];

fn badge_class(tone: Tone) -> &'static str {
    match tone {
        Tone::Plain => "wpi-badge-plain",
        Tone::Good => "wpi-badge-good",
        Tone::Bad => "wpi-badge-bad",
        Tone::Warning => "wpi-badge-warning",
        Tone::Muted => "wpi-badge-muted",
    }
}

impl BadgeSet {
    /// No marks yet.
    pub fn new() -> Self {
        BadgeSet {
            root: gtk::Box::new(gtk::Orientation::Horizontal, 6),
            labels: Vec::new(),
        }
    }

    /// The widget.
    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// Shows the marks of the frame.
    pub fn update(&mut self, badges: &[Badge]) {
        let same = self.labels.len() == badges.len()
            && self
                .labels
                .iter()
                .zip(badges)
                .all(|((id, _), b)| *id == b.id);
        if !same {
            for (_, label) in self.labels.drain(..) {
                self.root.remove(&label);
            }
            for badge in badges {
                let label = gtk::Label::new(None);
                label.add_css_class("wpi-badge");
                label.set_valign(gtk::Align::Center);
                self.root.append(&label);
                self.labels.push((badge.id.clone(), label));
            }
        }
        for ((_, label), badge) in self.labels.iter().zip(badges) {
            if label.label() != badge.text.as_str() {
                label.set_label(&badge.text);
            }
            set_classes(label, &BADGE_CLASSES, &[badge_class(badge.tone)]);
        }
    }
}

impl Default for BadgeSet {
    fn default() -> Self {
        Self::new()
    }
}

/// Simple or Advanced, as buttons next to each other of which one is down.
pub struct ModeSwitch {
    root: gtk::Box,
    buttons: Rc<RefCell<Vec<gtk::ToggleButton>>>,
    ids: Vec<String>,
    action: Rc<RefCell<Action>>,
    ctx: Ctx,
}

impl ModeSwitch {
    /// A switch without options; they come with the first frame.
    pub fn new(ctx: &Ctx) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.add_css_class("linked");
        root.set_valign(gtk::Align::Center);
        ModeSwitch {
            root,
            buttons: Rc::default(),
            ids: Vec::new(),
            action: Rc::new(RefCell::new(Action::Quit)),
            ctx: ctx.clone(),
        }
    }

    /// The widget.
    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// Shows the choice of the frame.
    pub fn update(&mut self, choice: &Choice) {
        *self.action.borrow_mut() = choice.action.clone();
        let ids: Vec<String> = choice.options.iter().map(|o| o.id.clone()).collect();
        if ids != self.ids {
            for button in self.buttons.borrow_mut().drain(..) {
                self.root.remove(&button);
            }
            let mut first: Option<gtk::ToggleButton> = None;
            for (index, option) in choice.options.iter().enumerate() {
                let button = gtk::ToggleButton::with_label(&option.label);
                match &first {
                    Some(first) => button.set_group(Some(first)),
                    None => first = Some(button.clone()),
                }
                let ctx = self.ctx.clone();
                let action = self.action.clone();
                button.connect_toggled(move |button| {
                    if button.is_active() {
                        ctx.emit_slot(&action, Some(Value::Index(index)));
                    }
                });
                self.root.append(&button);
                self.buttons.borrow_mut().push(button);
            }
            self.ids = ids;
        }
        for ((button, option), index) in self
            .buttons
            .borrow()
            .iter()
            .zip(&choice.options)
            .zip(0usize..)
        {
            if button.label().as_deref() != Some(option.label.as_str()) {
                button.set_label(&option.label);
            }
            button.set_tooltip_text(option.hint.as_deref());
            let active = choice.selected == Some(index);
            if button.is_active() != active {
                button.set_active(active);
            }
        }
        self.root.set_sensitive(choice.enabled);
    }
}

/// The button of the header that shows or hides the log.
pub struct LogToggle {
    button: gtk::ToggleButton,
    action: Rc<RefCell<Action>>,
}

impl LogToggle {
    /// The button.
    pub fn new(ctx: &Ctx) -> Self {
        let button = gtk::ToggleButton::new();
        button.set_icon_name("utilities-terminal-symbolic");
        let action = Rc::new(RefCell::new(Action::Quit));
        {
            let ctx = ctx.clone();
            let action = action.clone();
            button.connect_toggled(move |_| ctx.emit_slot(&action, None));
        }
        LogToggle { button, action }
    }

    /// The widget.
    pub fn widget(&self) -> &gtk::ToggleButton {
        &self.button
    }

    /// Shows the toggle of the frame; `shown` is whether the log is open.
    pub fn update(&self, toggle: &Button, shown: bool) {
        *self.action.borrow_mut() = toggle.action.clone();
        if self.button.tooltip_text().as_deref() != Some(toggle.label.as_str()) {
            self.button.set_tooltip_text(Some(&toggle.label));
            self.button
                .update_property(&[gtk::accessible::Property::Label(&toggle.label)]);
        }
        if self.button.is_active() != shown {
            self.button.set_active(shown);
        }
    }
}
