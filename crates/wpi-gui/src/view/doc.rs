//! Lays out the texts of [`crate::content`].

use egui::{RichText, Ui};

use super::Action;
use crate::content::{Block, Doc, Inline, Link};
use crate::model::Command;

/// The colour of the titles of the original.
fn title_color(ui: &Ui) -> egui::Color32 {
    if ui.visuals().dark_mode {
        egui::Color32::from_rgb(0x8F, 0xA8, 0xF0)
    } else {
        egui::Color32::from_rgb(0x37, 0x53, 0xA6)
    }
}

/// Draws a text of several cards.
pub fn cards(ui: &mut Ui, doc: Doc, actions: &mut Vec<Action>) {
    for blocks in doc {
        card(ui, blocks, actions);
        ui.add_space(10.0);
    }
}

/// Draws one card.
pub fn card(ui: &mut Ui, blocks: &[Block], actions: &mut Vec<Action>) {
    egui::Frame::group(ui.style())
        .inner_margin(14.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            blocks_of(ui, blocks, actions);
        });
}

/// Draws blocks without a frame.
pub fn blocks_of(ui: &mut Ui, blocks: &[Block], actions: &mut Vec<Action>) {
    for block in blocks {
        match block {
            Block::Heading(text) => {
                ui.label(
                    RichText::new(*text)
                        .size(20.0)
                        .strong()
                        .color(title_color(ui)),
                );
                ui.add_space(6.0);
            }
            Block::Subheading(text) => {
                ui.add_space(4.0);
                ui.label(RichText::new(*text).strong().color(title_color(ui)));
                ui.add_space(2.0);
            }
            Block::Para(inlines) => {
                paragraph(ui, inlines, actions);
                ui.add_space(6.0);
            }
            Block::Bullets(items) => {
                for item in *items {
                    list_item(ui, "–", item, actions);
                }
                ui.add_space(6.0);
            }
            Block::Numbered(items) => {
                for (index, item) in items.iter().enumerate() {
                    list_item(ui, &format!("{}.", index + 1), item, actions);
                }
                ui.add_space(6.0);
            }
            Block::Code(text) => {
                egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .inner_margin(6.0)
                    .corner_radius(3.0)
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(*text).monospace()).wrap());
                    });
                ui.add_space(6.0);
            }
        }
    }
}

fn list_item(ui: &mut Ui, marker: &str, item: &[Inline], actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.add_sized([16.0, 14.0], egui::Label::new(marker));
        ui.vertical(|ui| paragraph(ui, item, actions));
    });
}

/// A paragraph: its pieces follow each other and wrap like one text.
pub fn paragraph(ui: &mut Ui, inlines: &[Inline], actions: &mut Vec<Action>) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for inline in inlines {
            match inline {
                Inline::Text(text) => {
                    ui.label(*text);
                }
                Inline::Bold(text) => {
                    ui.label(RichText::new(*text).strong());
                }
                Inline::Italic(text) => {
                    ui.label(RichText::new(*text).italics());
                }
                Inline::Mono(text) => {
                    ui.label(RichText::new(*text).monospace());
                }
                Inline::Link(text, link) => {
                    if ui.link(*text).clicked() {
                        actions.push(match link {
                            Link::Url(url) => Action::OpenUrl(url),
                            Link::Screen(screen) => Action::Command(Command::Navigate(*screen)),
                            Link::Disclaimer => Action::ShowDisclaimer,
                        });
                    }
                }
            }
        }
    });
}
