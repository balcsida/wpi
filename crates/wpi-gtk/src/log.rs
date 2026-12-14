//! The log pane at the bottom of the page.

use gtk::{glib, prelude::*};
use wpi_app::ui::{Log, LogLine, Severity};

use crate::common::{ButtonView, Ctx};

/// The log, in a pane that slides in and out.
pub struct LogPane {
    root: gtk::Revealer,
    title: gtk::Label,
    buttons: gtk::Box,
    views: Vec<(String, ButtonView)>,
    buffer: gtk::TextBuffer,
    scroller: gtk::ScrolledWindow,
    lines: Vec<LogLine>,
    ctx: Ctx,
}

impl LogPane {
    /// An empty, hidden pane.
    pub fn new(ctx: &Ctx) -> Self {
        let title = gtk::Label::builder().xalign(0.0).hexpand(true).build();
        title.add_css_class("heading");
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        head.set_margin_start(12);
        head.set_margin_end(12);
        head.set_margin_top(6);
        head.set_margin_bottom(6);
        head.append(&title);
        head.append(&buttons);

        let buffer = gtk::TextBuffer::new(None);
        let view = gtk::TextView::builder()
            .buffer(&buffer)
            .editable(false)
            .cursor_visible(false)
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(12)
            .right_margin(12)
            .top_margin(4)
            .bottom_margin(8)
            .build();
        view.add_css_class("wpi-log");
        let scroller = gtk::ScrolledWindow::builder()
            .child(&view)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(140)
            .max_content_height(140)
            .build();
        for (name, color) in [("warning", "#e5a50a"), ("error", "#f66151")] {
            let _ = buffer.create_tag(Some(name), &[("foreground", &color)]);
        }
        let _ = buffer.create_tag(Some("time"), &[("foreground", &"#9a9996")]);

        let inside = gtk::Box::new(gtk::Orientation::Vertical, 0);
        inside.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        inside.append(&head);
        inside.append(&scroller);
        let root = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .child(&inside)
            .build();
        LogPane {
            root,
            title,
            buttons,
            views: Vec::new(),
            buffer,
            scroller,
            lines: Vec::new(),
            ctx: ctx.clone(),
        }
    }

    /// The widget.
    pub fn widget(&self) -> &gtk::Revealer {
        &self.root
    }

    /// The text of the log, for tests.
    pub fn text(&self) -> String {
        self.buffer
            .text(&self.buffer.start_iter(), &self.buffer.end_iter(), false)
            .to_string()
    }

    /// Shows the log of the frame. New lines are added at the end; the pane
    /// scrolls with them only when it was at the end before.
    pub fn update(&mut self, log: &Log) {
        self.root.set_reveal_child(log.shown);
        if self.title.label() != log.title.as_str() {
            self.title.set_label(&log.title);
        }
        let ids: Vec<&str> = self.views.iter().map(|(id, _)| id.as_str()).collect();
        let wanted: Vec<&str> = log.buttons.iter().map(|b| b.id.as_str()).collect();
        if ids != wanted {
            for (_, view) in self.views.drain(..) {
                self.buttons.remove(view.widget());
            }
            for button in &log.buttons {
                let view = ButtonView::new(button, &self.ctx);
                view.widget().add_css_class("flat");
                self.buttons.append(view.widget());
                self.views.push((button.id.clone(), view));
            }
        }
        for ((_, view), button) in self.views.iter().zip(&log.buttons) {
            view.update(button);
            view.widget().add_css_class("flat");
        }
        // While the log is hidden its lines are not sent.
        if !log.shown {
            return;
        }
        if log.lines.starts_with(&self.lines) {
            let adjustment = self.scroller.vadjustment();
            let at_end = adjustment.value() + adjustment.page_size() >= adjustment.upper() - 2.0;
            let first = self.lines.len();
            for line in &log.lines[first..] {
                self.append(line);
            }
            if log.lines.len() > first && at_end {
                glib::idle_add_local_once(move || {
                    adjustment.set_value(adjustment.upper() - adjustment.page_size());
                });
            }
        } else {
            self.buffer.set_text("");
            for line in &log.lines {
                self.append(line);
            }
        }
        self.lines.clone_from(&log.lines);
    }

    fn append(&self, line: &LogLine) {
        let mut end = self.buffer.end_iter();
        self.buffer
            .insert_with_tags_by_name(&mut end, &format!("{}  ", line.time), &["time"]);
        let tags: &[&str] = match line.severity {
            Severity::Info => &[],
            Severity::Warning => &["warning"],
            Severity::Error => &["error"],
        };
        let mut end = self.buffer.end_iter();
        self.buffer
            .insert_with_tags_by_name(&mut end, &format!("{}\n", line.text), tags);
    }
}
