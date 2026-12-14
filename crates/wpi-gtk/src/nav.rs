//! The navigation in the sidebar.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use wpi_app::ui::{Action, NavGroup};

use crate::common::Ctx;

struct Entry {
    row: gtk::ListBoxRow,
    label: gtk::Label,
    /// What choosing the entry sends. `None` for the heading of a group.
    action: Rc<RefCell<Option<Action>>>,
    selected: Rc<Cell<bool>>,
}

/// The list of pages.
pub struct Nav {
    list: gtk::ListBox,
    entries: Rc<RefCell<Vec<Entry>>>,
    keys: Vec<String>,
}

fn keys_of(groups: &[NavGroup]) -> Vec<String> {
    let mut keys = Vec::new();
    for group in groups {
        if group.title.is_some() {
            keys.push(format!("group:{}", group.id));
        }
        for item in &group.items {
            keys.push(format!("page:{}/{}", group.id, item.id));
        }
    }
    keys
}

impl Nav {
    /// An empty list. Choosing a page sends its action.
    pub fn new(ctx: &Ctx) -> Self {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .build();
        list.add_css_class("navigation-sidebar");
        let entries: Rc<RefCell<Vec<Entry>>> = Rc::default();
        {
            let entries = entries.clone();
            let ctx = ctx.clone();
            // A page is also chosen with the arrow keys, so this is the
            // selection and not the click. The selection that the frame
            // makes is not an answer to it.
            list.connect_row_selected(move |_, row| {
                let Some(row) = row else {
                    return;
                };
                let picked = entries
                    .borrow()
                    .iter()
                    .find(|entry| &entry.row == row)
                    .and_then(|entry| {
                        let action = entry.action.borrow().clone();
                        (!entry.selected.get()).then_some(action).flatten()
                    });
                if let Some(action) = picked {
                    ctx.emit(&action, None);
                }
            });
        }
        Nav {
            list,
            entries,
            keys: Vec::new(),
        }
    }

    /// The widget.
    pub fn widget(&self) -> &gtk::ListBox {
        &self.list
    }

    /// Shows the pages. The list is made again only when a page or a group
    /// came or went; otherwise only the titles and the choice follow.
    pub fn update(&mut self, groups: &[NavGroup]) {
        let keys = keys_of(groups);
        if keys != self.keys {
            self.list.remove_all();
            let mut entries = Vec::new();
            for group in groups {
                if group.title.is_some() {
                    entries.push(heading_entry());
                    self.list
                        .append(&entries.last().map(|e: &Entry| e.row.clone()).unwrap());
                }
                for _ in &group.items {
                    let entry = page_entry();
                    self.list.append(&entry.row);
                    entries.push(entry);
                }
            }
            *self.entries.borrow_mut() = entries;
            self.keys = keys;
        }
        let entries = self.entries.borrow();
        let mut next = entries.iter();
        let mut chosen: Option<gtk::ListBoxRow> = None;
        for group in groups {
            if let Some(title) = &group.title
                && let Some(entry) = next.next()
            {
                set_text(&entry.label, title);
            }
            for item in &group.items {
                let Some(entry) = next.next() else {
                    break;
                };
                set_text(&entry.label, &item.title);
                *entry.action.borrow_mut() = Some(item.action.clone());
                entry.selected.set(item.selected);
                if item.selected {
                    chosen = Some(entry.row.clone());
                }
            }
        }
        match chosen {
            Some(row) => {
                if self.list.selected_row().as_ref() != Some(&row) {
                    self.list.select_row(Some(&row));
                }
            }
            None => self.list.unselect_all(),
        }
    }
}

fn set_text(label: &gtk::Label, text: &str) {
    if label.label() != text {
        label.set_label(text);
    }
}

fn heading_entry() -> Entry {
    let label = gtk::Label::builder().xalign(0.0).build();
    label.add_css_class("caption-heading");
    label.add_css_class("dim-label");
    label.set_margin_top(12);
    label.set_margin_bottom(4);
    label.set_margin_start(6);
    let row = gtk::ListBoxRow::builder()
        .selectable(false)
        .activatable(false)
        .focusable(false)
        .child(&label)
        .build();
    Entry {
        row,
        label,
        action: Rc::default(),
        selected: Rc::default(),
    }
}

fn page_entry() -> Entry {
    let label = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    label.set_margin_top(8);
    label.set_margin_bottom(8);
    let row = gtk::ListBoxRow::builder().child(&label).build();
    Entry {
        row,
        label,
        action: Rc::default(),
        selected: Rc::default(),
    }
}
