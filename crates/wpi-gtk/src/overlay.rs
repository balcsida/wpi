//! What lies over the page: the disclaimer, the questions, the operation that
//! runs and the results.

use adw::prelude::*;
use wpi_app::ui::{Action, Item, Overlay, OverlayKind};

use crate::common::{ButtonRow, Ctx, set_classes};
use crate::stack::Stack;
use crate::text;

/// What an overlay is made of. When it changes, the widgets are made again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    id: String,
    kind: OverlayKind,
    answers: Vec<String>,
    closable: bool,
    has_items: bool,
}

/// The signature of an overlay.
pub fn signature(overlay: &Overlay) -> Signature {
    Signature {
        id: overlay.id.clone(),
        kind: overlay.kind,
        answers: overlay.buttons.iter().map(|b| b.id.clone()).collect(),
        closable: overlay.close.is_some(),
        has_items: !overlay.items.is_empty(),
    }
}

/// The items of an overlay, its heading and its answers.
pub struct Body {
    title: gtk::Label,
    stack: Stack,
    answers: Option<ButtonRow>,
    /// What closing without an answer sends.
    close: std::rc::Rc<std::cell::RefCell<Option<Action>>>,
    signature: Signature,
}

impl Body {
    /// Makes the widgets of an overlay. They are filled by [`Body::update`].
    pub fn new(overlay: &Overlay, ctx: &Ctx, fill: bool) -> Self {
        let title = gtk::Label::builder()
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .build();
        title.add_css_class("title-2");
        let answers =
            (!overlay.buttons.is_empty()).then(|| ButtonRow::new(&overlay.buttons, fill, ctx));
        Body {
            title,
            stack: Stack::new(ctx, 12),
            answers,
            close: Default::default(),
            signature: signature(overlay),
        }
    }

    /// Whether the overlay still has the shape that the widgets were made
    /// for.
    pub fn fits(&self, overlay: &Overlay) -> bool {
        self.signature == signature(overlay)
    }

    /// The heading.
    pub fn title(&self) -> &gtk::Label {
        &self.title
    }

    /// The items.
    pub fn items(&self) -> &gtk::Box {
        self.stack.widget()
    }

    /// The row of answers, if there are any.
    pub fn answers(&self) -> Option<&ButtonRow> {
        self.answers.as_ref()
    }

    /// The place where the action of closing is kept up to date, to be read
    /// when the user closes the overlay.
    pub fn close_handle(&self) -> std::rc::Rc<std::cell::RefCell<Option<Action>>> {
        self.close.clone()
    }

    /// Shows the overlay.
    pub fn update(&mut self, overlay: &Overlay) {
        self.title.set_visible(overlay.title.is_some());
        if let Some(title) = &overlay.title
            && self.title.label() != title.as_str()
        {
            self.title.set_label(title);
        }
        set_classes(
            &self.title,
            &text::TONE_CLASSES,
            text::tone_class(overlay.tone).as_slice(),
        );
        self.stack.sync(&overlay.items);
        if let Some(answers) = &self.answers {
            answers.update(&overlay.buttons);
        }
        *self.close.borrow_mut() = overlay.close.clone();
    }
}

/// Items that an operation shows next to its heading: a bar without an end
/// and without a name says nothing that the spinner next to the heading does
/// not say already.
pub fn band_items(overlay: &Overlay) -> Vec<Item> {
    overlay
        .items
        .iter()
        .filter(|item| {
            !matches!(item, Item::Progress(progress)
                if progress.fraction.is_none() && progress.label.is_none() && progress.detail.is_none())
        })
        .cloned()
        .collect()
}
