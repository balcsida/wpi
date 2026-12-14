//! What every control needs: the way back to the session, buttons, and the
//! small "?" for a term.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use wpi_app::ui::{Action, Button, Term, Value};

use crate::text;

/// Gives an action, with the value of its control, to the session.
pub type Sender = Rc<dyn Fn(Action, Option<Value>)>;

/// What the controls share. Cloning it is cheap.
#[derive(Clone)]
pub struct Ctx {
    sender: Sender,
    updating: Rc<Cell<bool>>,
}

impl Ctx {
    /// A context that sends to `sender`.
    pub fn new(sender: Sender) -> Self {
        Ctx {
            sender,
            updating: Rc::new(Cell::new(false)),
        }
    }

    /// Sends what the user did, unless a frame is being put on the screen:
    /// then the controls only follow the data and must not answer it.
    pub fn emit(&self, action: &Action, value: Option<Value>) {
        if !self.updating.get() {
            (self.sender)(action.clone(), value);
        }
    }

    /// Sends the action that a control keeps in `slot`. It is copied first:
    /// the answer to it is a new frame, which changes the slot.
    pub fn emit_slot(&self, slot: &RefCell<Action>, value: Option<Value>) {
        let action = slot.borrow().clone();
        self.emit(&action, value);
    }

    /// Runs `work` as an update from the data: what the controls say while it
    /// runs is not sent.
    pub fn while_updating<R>(&self, work: impl FnOnce() -> R) -> R {
        let before = self.updating.replace(true);
        let result = work();
        self.updating.set(before);
        result
    }
}

/// Puts the classes of `on` on a widget and takes the others of `all` off.
pub fn set_classes(widget: &impl IsA<gtk::Widget>, all: &[&str], on: &[&str]) {
    for class in all {
        if on.contains(class) {
            widget.add_css_class(class);
        } else {
            widget.remove_css_class(class);
        }
    }
}

/// Sets the text of a label unless it shows that already.
pub fn set_label(label: &gtk::Label, text: &str) {
    if label.label() != text {
        label.set_label(text);
    }
}

/// A label that wraps and starts at the left.
pub fn wrapping_label() -> gtk::Label {
    gtk::Label::builder()
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .hexpand(true)
        .build()
}

/// A button of the frame, on the screen.
pub struct ButtonView {
    widget: gtk::Button,
    action: Rc<RefCell<Action>>,
}

impl ButtonView {
    /// Makes the button and sends its action when it is clicked.
    pub fn new(button: &Button, ctx: &Ctx) -> Self {
        let widget = gtk::Button::new();
        let action = Rc::new(RefCell::new(button.action.clone()));
        {
            let ctx = ctx.clone();
            let action = action.clone();
            widget.connect_clicked(move |_| ctx.emit_slot(&action, None));
        }
        let view = ButtonView { widget, action };
        view.update(button);
        // A long label wraps instead of making the window wider.
        if let Some(label) = view.widget.child().and_downcast::<gtk::Label>() {
            label.set_wrap(true);
            label.set_wrap_mode(gtk::pango::WrapMode::Word);
            label.set_justify(gtk::Justification::Center);
        }
        view
    }

    /// The widget.
    pub fn widget(&self) -> &gtk::Button {
        &self.widget
    }

    /// Shows what the frame says about the button now.
    pub fn update(&self, button: &Button) {
        if self.widget.label().as_deref() != Some(button.label.as_str()) {
            self.widget.set_label(&button.label);
        }
        set_classes(
            &self.widget,
            &text::BUTTON_CLASSES,
            text::button_classes(button.role),
        );
        if self.widget.is_sensitive() != button.enabled {
            self.widget.set_sensitive(button.enabled);
        }
        let tooltip = text::button_tooltip(button);
        if self.widget.tooltip_text().as_deref() != tooltip {
            self.widget.set_tooltip_text(tooltip);
        }
        *self.action.borrow_mut() = button.action.clone();
    }
}

/// A row of buttons that wraps in a narrow window, with the reason under it
/// when the main button cannot be used.
pub struct ButtonRow {
    root: gtk::Box,
    caption: gtk::Label,
    views: Vec<ButtonView>,
}

impl ButtonRow {
    /// Makes the buttons. With `fill` they share the width equally, as the
    /// answers of a dialog do; otherwise they are as wide as their texts and
    /// start at the left.
    pub fn new(buttons: &[Button], fill: bool, ctx: &Ctx) -> Self {
        let flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(fill)
            .min_children_per_line(1)
            .max_children_per_line(u32::try_from(buttons.len().max(1)).unwrap_or(1))
            .column_spacing(6)
            .row_spacing(6)
            .hexpand(true)
            .valign(gtk::Align::Start)
            .build();
        let mut views = Vec::new();
        for button in buttons {
            let view = ButtonView::new(button, ctx);
            // The flow box itself must not be a stop of the keyboard.
            let child = gtk::FlowBoxChild::builder()
                .focusable(false)
                .child(view.widget())
                .build();
            if !fill {
                // As wide as its text, not as wide as the line.
                child.set_halign(gtk::Align::Start);
            }
            flow.append(&child);
            views.push(view);
        }
        let caption = wrapping_label();
        caption.add_css_class("dim-label");
        caption.add_css_class("caption");
        caption.set_visible(false);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.append(&flow);
        root.append(&caption);
        let row = ButtonRow {
            root,
            caption,
            views,
        };
        row.update(buttons);
        row
    }

    /// The widget.
    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// The first button, for the keyboard to start on.
    pub fn first(&self) -> Option<&gtk::Button> {
        self.views.first().map(ButtonView::widget)
    }

    /// Shows the buttons of the frame, which are the same buttons as before.
    pub fn update(&self, buttons: &[Button]) {
        for (view, button) in self.views.iter().zip(buttons) {
            view.update(button);
        }
        let why = text::why_main_is_disabled(buttons);
        self.caption.set_visible(why.is_some());
        if let Some(why) = why {
            set_label(&self.caption, why);
        }
    }
}

/// The "?" next to a text that explains a term.
pub struct HelpView {
    button: gtk::MenuButton,
    name: gtk::Label,
    explanation: gtk::Label,
}

impl HelpView {
    /// Makes the button, without a term yet.
    pub fn new() -> Self {
        let name = gtk::Label::builder().xalign(0.0).build();
        name.add_css_class("heading");
        let explanation = gtk::Label::builder()
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .max_width_chars(42)
            .build();
        let inside = gtk::Box::new(gtk::Orientation::Vertical, 6);
        inside.set_margin_top(6);
        inside.set_margin_bottom(6);
        inside.set_margin_start(6);
        inside.set_margin_end(6);
        inside.append(&name);
        inside.append(&explanation);
        let popover = gtk::Popover::new();
        popover.set_child(Some(&inside));
        let button = gtk::MenuButton::builder()
            .icon_name("dialog-question-symbolic")
            .popover(&popover)
            .valign(gtk::Align::Center)
            .build();
        button.add_css_class("flat");
        button.add_css_class("circular");
        HelpView {
            button,
            name,
            explanation,
        }
    }

    /// The widget.
    pub fn widget(&self) -> &gtk::MenuButton {
        &self.button
    }

    /// Shows a term.
    pub fn set(&self, term: &Term) {
        set_label(&self.name, &term.name);
        set_label(&self.explanation, &term.explanation);
        let tooltip = text::term_tooltip(term);
        if self.button.tooltip_text().as_deref() != Some(tooltip.as_str()) {
            self.button.set_tooltip_text(Some(&tooltip));
        }
    }
}

impl Default for HelpView {
    fn default() -> Self {
        Self::new()
    }
}
