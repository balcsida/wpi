//! The parts of the main window and the popup, and how a frame is spread
//! over them.

use std::cell::Cell;
use std::rc::Rc;

use wpi_app::ui::{Action, Frame, LogLine, OverlayKind};

use crate::geom::Rect;
use crate::plan::{self, Fill, Gap, Local, Node};
use crate::style::{Appearance, Shared, Style};
use crate::surface::{ControlInfo, Ids, Intent, Outbox, Surface};
use crate::sys::{self, Event, Hwnd, Reply};
use crate::text;
use crate::viewport::Viewport;

/// The number of the log control.
const LOG_ID: u16 = 90;
/// The number of the tree view of the pages.
const NAV_ID: u16 = 91;

/// Where a control is shown, for tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The strip at the top.
    Header,
    /// Below the pages, the restart as administrator.
    Footer,
    /// The band of the operation that runs, above the page.
    Band,
    /// The page.
    Page,
    /// The head of the log.
    LogHead,
    /// The disclaimer over the whole window.
    Disclaimer,
    /// The popup of a question or a result.
    Popup,
}

/// The popup of a confirmation or a result.
struct Popup {
    window: Hwnd,
    view: Viewport,
    id: String,
    default: Rc<Cell<Option<u16>>>,
}

impl Drop for Popup {
    fn drop(&mut self) {
        if sys::exists(self.window) {
            sys::destroy(self.window);
        }
    }
}

/// The windows of the program and what they show.
pub struct Ui {
    /// The main window.
    pub main: Hwnd,
    /// The style every window draws with.
    pub style: Shared,
    old_style: Option<Rc<Style>>,
    appearance: Appearance,
    outbox: Rc<Outbox>,
    ids: Ids,
    header: Surface,
    nav: Hwnd,
    footer: Surface,
    band: Surface,
    page: Viewport,
    log_head: Surface,
    log: Hwnd,
    disclaimer: Viewport,
    popup: Option<Popup>,
    background: bool,
    /// What the front end keeps itself: open folded items.
    pub local: Local,
    /// The frame shown.
    pub frame: Frame,
    page_id: Option<String>,
    overlay_id: Option<String>,
    nav_shape: Vec<(Option<String>, Vec<String>)>,
    nav_items: Vec<isize>,
    nav_entries: Vec<(Action, bool)>,
    log_count: usize,
    log_last: Option<LogLine>,
    /// Whether the program runs as administrator.
    pub elevated: bool,
    /// Whether the window closes as soon as the operation has ended.
    pub closing: bool,
    /// Whether an operation runs.
    pub busy: bool,
    /// The control that should have the keyboard focus once the window is
    /// active.
    pub focus_wanted: Option<Hwnd>,
    title: String,
}

impl Ui {
    /// Makes the parts inside `main`.
    pub fn new(
        main: Hwnd,
        appearance: Appearance,
        outbox: Rc<Outbox>,
        elevated: bool,
        background: bool,
        frame: Frame,
    ) -> Self {
        let style = Shared::new(Style::new(sys::dpi_of(main), appearance.palette()));
        let ids = Ids::new();
        let surface = || Surface::new(main, style.clone(), outbox.clone(), ids.clone());
        let header = surface();
        let footer = surface();
        let band = surface();
        let log_head = surface();
        let page = Viewport::new(main, style.clone(), outbox.clone(), ids.clone());
        let disclaimer = Viewport::new(main, style.clone(), outbox.clone(), ids.clone());
        let nav = sys::create_control(main, sys::ControlKind::Tree, NAV_ID, "");
        let log = sys::create_control(main, sys::ControlKind::Log, LOG_ID, "");
        for window in [
            footer.window(),
            band.window(),
            log_head.window(),
            disclaimer.window(),
            log,
        ] {
            sys::show(window, false);
        }
        let mut ui = Ui {
            main,
            style,
            old_style: None,
            appearance,
            outbox,
            ids,
            header,
            nav,
            footer,
            band,
            page,
            log_head,
            log,
            disclaimer,
            popup: None,
            background,
            local: Local::default(),
            frame,
            page_id: None,
            overlay_id: None,
            nav_shape: Vec::new(),
            nav_items: Vec::new(),
            nav_entries: Vec::new(),
            log_count: 0,
            log_last: None,
            elevated,
            closing: false,
            busy: false,
            focus_wanted: None,
            title: String::new(),
        };
        ui.dress();
        ui
    }

    /// Takes the colours and fonts again, after a change of the DPI, the
    /// appearance of Windows or the high contrast mode.
    pub fn restyle(&mut self) {
        let style = Style::new(sys::dpi_of(self.main), self.appearance.palette());
        self.old_style = Some(self.style.replace(style));
        self.dress();
        self.arrange();
        // Every control has the new fonts now.
        self.old_style = None;
    }

    fn dress(&mut self) {
        let style = self.style.get();
        let palette = &style.palette;
        sys::set_dark_title(self.main, palette.dark);
        let explorer = style.explorer_theme();
        for window in [
            self.nav,
            self.log,
            self.page.window(),
            self.disclaimer.window(),
        ] {
            sys::set_theme(window, explorer);
        }
        sys::set_font(self.nav, style.fonts.get(plan::Font::Body));
        sys::set_font(self.log, style.fonts.get(plan::Font::Mono));
        sys::set_margins(self.log, style.px(8));
        sys::tree_style(
            self.nav,
            palette.chrome,
            palette.text,
            style.fonts.line() + style.px(14),
        );
        if let Some(popup) = &self.popup {
            sys::set_dark_title(popup.window, palette.dark);
            sys::set_theme(popup.view.window(), explorer);
        }
        sys::invalidate(self.main);
    }

    /// Shows a new frame.
    pub fn show(&mut self, frame: Frame) {
        if frame == self.frame && self.page_id.is_some() {
            return;
        }
        self.frame = frame;
        self.arrange();
    }

    /// Spreads the frame over the windows, for the size the main window has.
    pub fn arrange(&mut self) {
        let style = self.style.get();
        let px = |length| style.px(length);
        let client = sys::client_rect(self.main);
        let frame = self.frame.clone();
        let title = text::window_title(&frame.title, self.elevated);
        if title != self.title {
            sys::set_title(self.main, &title);
            self.title = title;
        }
        let new_page = self.page_id.as_deref() != Some(frame.page.id.as_str());
        if new_page {
            self.local.clear();
        }
        let overlay = frame.overlay.as_ref();
        let new_overlay = overlay.map(|o| o.id.clone()) != self.overlay_id;
        self.overlay_id = overlay.map(|o| o.id.clone());

        if let Some(overlay) = overlay.filter(|o| o.kind == OverlayKind::Disclaimer) {
            for window in [
                self.header.window(),
                self.nav,
                self.footer.window(),
                self.band.window(),
                self.page.window(),
                self.log_head.window(),
                self.log,
            ] {
                sys::show(window, false);
            }
            self.close_popup();
            sys::set_rect(self.disclaimer.window(), client);
            sys::show(self.disclaimer.window(), true);
            let tree = Node::boxed(
                "disclaimer",
                Fill::Dialog,
                Gap::Section,
                plan::overlay(overlay, &self.local),
            );
            self.disclaimer
                .update(&tree, px(24), px(720), Fill::Page, true);
            if new_overlay {
                self.disclaimer.scroll_to(0);
                self.focus_wanted = self
                    .disclaimer
                    .canvas()
                    .first_button("/answers/")
                    .map(|(_, window)| window);
                self.apply_focus();
            }
            self.page_id = Some(frame.page.id.clone());
            return;
        }
        sys::show(self.disclaimer.window(), false);

        let narrow = client.w < px(640);
        let admin = (!self.elevated).then_some(!self.busy);
        let header = Node::boxed(
            "head/box",
            Fill::Chrome,
            Gap::Medium,
            plan::header(&frame, narrow, if narrow { admin } else { None }),
        );
        let header_height = self.header.update(&header, (0, 0), client.w, Fill::Chrome);
        sys::set_rect(
            self.header.window(),
            Rect::new(0, 0, client.w, header_height),
        );
        sys::show(self.header.window(), true);

        let mut top = header_height;
        let log_height = if frame.log.shown {
            ((client.h - top) / 3).clamp(px(80), px(240))
        } else {
            0
        };
        let bottom = client.h - log_height;

        let nav_width = if narrow { 0 } else { px(210) };
        if narrow {
            sys::show(self.nav, false);
            sys::show(self.footer.window(), false);
        } else {
            let mut footer_height = 0;
            if let Some(enabled) = admin {
                let tree = Node::boxed(
                    "admin/box",
                    Fill::Chrome,
                    Gap::Medium,
                    plan::restart(enabled),
                );
                footer_height = self.footer.update(&tree, (0, 0), nav_width, Fill::Chrome);
                sys::set_rect(
                    self.footer.window(),
                    Rect::new(0, bottom - footer_height, nav_width, footer_height),
                );
            }
            sys::show(self.footer.window(), admin.is_some());
            // A margin around the tree, as the cards of the page have.
            let margin = px(8);
            sys::set_rect(
                self.nav,
                Rect::new(
                    margin,
                    top + margin,
                    nav_width - 2 * margin,
                    (bottom - top - footer_height - 2 * margin).max(0),
                ),
            );
            sys::show(self.nav, true);
            self.update_nav();
        }

        let width = client.w - nav_width;
        let band = if self.closing {
            Some(plan::closing())
        } else {
            overlay
                .filter(|o| o.kind == OverlayKind::Operation)
                .map(|o| plan::overlay(o, &self.local))
        };
        match band {
            Some(tree) => {
                let tree = Node::boxed("band/box", Fill::Band, Gap::Medium, tree);
                let height = self.band.update(&tree, (0, 0), width, Fill::Band);
                sys::set_rect(self.band.window(), Rect::new(nav_width, top, width, height));
                sys::show(self.band.window(), true);
                top += height;
            }
            None => sys::show(self.band.window(), false),
        }

        sys::set_rect(
            self.page.window(),
            Rect::new(nav_width, top, width, (bottom - top).max(0)),
        );
        sys::show(self.page.window(), true);
        let page = plan::page(&frame, &self.local);
        self.page.update(&page, px(24), px(880), Fill::Page, false);
        if new_page {
            self.page.scroll_to(0);
        }
        self.page_id = Some(frame.page.id.clone());

        if frame.log.shown {
            let head = Node::boxed(
                "log/box",
                Fill::Chrome,
                Gap::Small,
                plan::log_head(&frame.log),
            );
            let head_height = self.log_head.update(&head, (0, 0), client.w, Fill::Chrome);
            sys::set_rect(
                self.log_head.window(),
                Rect::new(0, bottom, client.w, head_height),
            );
            sys::set_rect(
                self.log,
                Rect::new(
                    0,
                    bottom + head_height,
                    client.w,
                    (log_height - head_height).max(0),
                ),
            );
            sys::show(self.log_head.window(), true);
            sys::show(self.log, true);
        } else {
            sys::show(self.log_head.window(), false);
            sys::show(self.log, false);
        }
        self.update_log(&frame);

        // While the window waits to close, nothing new may start.
        for window in [self.page.window(), self.nav, self.header.window()] {
            if sys::is_enabled(window) == self.closing {
                sys::enable(window, !self.closing);
            }
        }

        match overlay.filter(|o| matches!(o.kind, OverlayKind::Confirmation | OverlayKind::Result))
        {
            Some(overlay) => {
                self.show_popup(overlay, new_overlay);
            }
            None => self.close_popup(),
        }
    }

    fn update_nav(&mut self) {
        let groups = &self.frame.navigation;
        let shape: Vec<(Option<String>, Vec<String>)> = groups
            .iter()
            .map(|group| {
                (
                    group.title.clone(),
                    group.items.iter().map(|item| item.title.clone()).collect(),
                )
            })
            .collect();
        if shape != self.nav_shape {
            sys::tree_clear(self.nav);
            self.nav_items.clear();
            let mut index = 0isize;
            for group in groups {
                let parent = group
                    .title
                    .as_ref()
                    .map(|title| sys::tree_add(self.nav, None, title, -1, true));
                for item in &group.items {
                    self.nav_items
                        .push(sys::tree_add(self.nav, parent, &item.title, index, false));
                    index += 1;
                }
                if let Some(parent) = parent {
                    sys::tree_expand(self.nav, parent);
                }
            }
            self.nav_shape = shape;
        }
        self.nav_entries = groups
            .iter()
            .flat_map(|group| &group.items)
            .map(|item| (item.action.clone(), item.selected))
            .collect();
        if let Some(index) = self.nav_entries.iter().position(|(_, selected)| *selected)
            && let Some(item) = self.nav_items.get(index)
        {
            sys::tree_select(self.nav, *item);
        }
    }

    /// The item of the tree view for the page at `index` of all pages.
    pub fn nav_item(&self, index: usize) -> Option<isize> {
        self.nav_items.get(index).copied()
    }

    /// The action of a page chosen in the tree view, unless it is the page
    /// shown.
    pub fn nav_chosen(&self, index: isize) -> Option<Action> {
        let (action, selected) = self.nav_entries.get(usize::try_from(index).ok()?)?;
        (!selected).then(|| action.clone())
    }

    fn update_log(&mut self, frame: &Frame) {
        let lines = &frame.log.lines;
        if !frame.log.shown {
            if self.log_count > 0 {
                sys::set_text(self.log, "");
                self.log_count = 0;
                self.log_last = None;
            }
            return;
        }
        let continues = self.log_count > 0
            && lines.len() >= self.log_count
            && lines.get(self.log_count - 1) == self.log_last.as_ref();
        if !continues {
            let all: String = lines.iter().map(text::log_line).collect();
            sys::set_text(self.log, &all);
            let end = sys::text_length(self.log);
            sys::select(self.log, end, end);
            sys::scroll_lines(self.log, i32::MAX / 4);
        } else if lines.len() > self.log_count {
            let more: String = lines[self.log_count..].iter().map(text::log_line).collect();
            let at_end = sys::scrolled_to_end(self.log);
            let (start, end) = sys::selection(self.log);
            let first = sys::first_visible_line(self.log);
            sys::set_redraw(self.log, false);
            let length = sys::text_length(self.log);
            sys::select(self.log, length, length);
            sys::replace_selection(self.log, &more);
            sys::select(self.log, start, end);
            if at_end {
                sys::scroll_lines(self.log, i32::MAX / 4);
            } else {
                // Who reads further up stays where they are.
                let now = sys::first_visible_line(self.log);
                sys::scroll_lines(self.log, first - now);
            }
            sys::set_redraw(self.log, true);
            sys::invalidate(self.log);
        }
        self.log_count = lines.len();
        self.log_last = lines.last().cloned();
    }

    fn show_popup(&mut self, overlay: &wpi_app::ui::Overlay, new: bool) {
        let style = self.style.get();
        let px = |length| style.px(length);
        if self
            .popup
            .as_ref()
            .is_some_and(|popup| popup.id != overlay.id)
        {
            self.close_popup();
        }
        let created = self.popup.is_none();
        if created {
            let default = Rc::new(Cell::new(None));
            let handler_default = default.clone();
            let outbox = self.outbox.clone();
            let window = sys::create_window(
                sys::Class::Popup,
                Some(self.main),
                &self.frame.title,
                Rect::new(0, 0, px(400), px(200)),
                Rc::new(move |_, event| popup_event(&outbox, &handler_default, event)),
            );
            if self.background {
                sys::keep_in_background(window);
            }
            sys::set_dark_title(window, style.palette.dark);
            let view = Viewport::new(
                window,
                self.style.clone(),
                self.outbox.clone(),
                self.ids.clone(),
            );
            sys::set_theme(view.window(), style.explorer_theme());
            self.popup = Some(Popup {
                window,
                view,
                id: overlay.id.clone(),
                default,
            });
        }
        let Some(popup) = &self.popup else {
            return;
        };
        let main_area = sys::client_rect(self.main);
        let width = px(560).min(main_area.w - px(32)).max(px(320));
        let tree = plan::overlay(overlay, &self.local);
        // First at its width, to learn the height of the content.
        let outer = sys::outer_size(
            sys::Class::Popup,
            crate::geom::Size::new(width, px(200)),
            style.dpi,
        );
        let main_rect = sys::window_rect(self.main);
        sys::set_rect(
            popup.window,
            Rect::new(main_rect.x, main_rect.y, outer.w, outer.h),
        );
        sys::set_rect(popup.view.window(), Rect::new(0, 0, width, px(200)));
        popup.view.update(&tree, px(24), width, Fill::Dialog, false);
        let content = popup
            .view
            .canvas()
            .controls()
            .iter()
            .map(|c| c.rect.bottom())
            .max()
            .unwrap_or(0)
            + px(24);
        let height = content.min(main_area.h - px(32)).max(px(120));
        let outer = sys::outer_size(
            sys::Class::Popup,
            crate::geom::Size::new(width, height),
            style.dpi,
        );
        let x = main_rect.x + (main_rect.w - outer.w) / 2;
        let y = main_rect.y + (main_rect.h - outer.h) / 2;
        sys::set_rect(popup.window, Rect::new(x, y, outer.w, outer.h));
        sys::set_rect(popup.view.window(), Rect::new(0, 0, width, height));
        popup.view.update(&tree, px(24), width, Fill::Dialog, false);
        let first = popup.view.canvas().first_button("/answers/");
        let result = overlay.kind == OverlayKind::Result;
        popup.default.set(if result {
            first.map(|(id, _)| id)
        } else {
            None
        });
        if created {
            // The main window waits while the popup asks.
            sys::enable(self.main, false);
            if !self.background && sys::foreground() == self.main {
                sys::show_popup(popup.window);
            } else {
                sys::show(popup.window, true);
            }
        }
        if new || created {
            // A result puts the keyboard on its first answer; a question
            // puts it on no answer, so that Enter does not answer it.
            self.focus_wanted = Some(if result {
                first.map(|(_, window)| window).unwrap_or(popup.window)
            } else {
                popup.window
            });
            self.apply_focus();
        }
    }

    fn close_popup(&mut self) {
        if self.popup.is_some() {
            // The main window first, so that it gets the focus back.
            sys::enable(self.main, true);
            self.popup = None;
            if self.focus_wanted.is_some_and(|window| !sys::exists(window)) {
                self.focus_wanted = None;
            }
        }
    }

    /// Puts the keyboard focus where it is wanted, when this program is the
    /// one the user works with. Otherwise it waits for the window to be
    /// activated: a program in the background takes nothing.
    pub fn apply_focus(&self) {
        let Some(window) = self.focus_wanted else {
            return;
        };
        if !sys::exists(window) {
            return;
        }
        let root = sys::root(window);
        if sys::foreground() == root {
            sys::set_focus(window);
        }
    }

    /// The button Enter presses in the popup.
    pub fn popup_default(&self) -> Option<u16> {
        self.popup.as_ref().and_then(|popup| popup.default.get())
    }

    /// The popup, if one is shown.
    pub fn popup(&self) -> Option<Hwnd> {
        self.popup.as_ref().map(|popup| popup.window)
    }

    fn surfaces(&self) -> Vec<(Place, &Surface)> {
        let mut out = vec![
            (Place::Header, &self.header),
            (Place::Footer, &self.footer),
            (Place::Band, &self.band),
            (Place::Page, self.page.canvas()),
            (Place::LogHead, &self.log_head),
            (Place::Disclaimer, self.disclaimer.canvas()),
        ];
        if let Some(popup) = &self.popup {
            out.push((Place::Popup, popup.view.canvas()));
        }
        out
    }

    /// The controls that are shown, with where.
    pub fn controls(&self) -> Vec<(Place, ControlInfo)> {
        self.surfaces()
            .into_iter()
            .filter(|(_, surface)| sys::is_visible(surface.window()))
            .flat_map(|(place, surface)| {
                surface
                    .controls()
                    .into_iter()
                    .map(move |control| (place, control))
            })
            .collect()
    }

    /// The tree view of the pages and the log.
    pub fn nav_and_log(&self) -> (Hwnd, Hwnd) {
        (self.nav, self.log)
    }

    /// The page viewport.
    pub fn page(&self) -> &Viewport {
        &self.page
    }

    /// The button Enter presses in the main window.
    pub fn default_id(&self) -> Option<u16> {
        if sys::is_visible(self.disclaimer.window()) {
            return self
                .disclaimer
                .canvas()
                .first_button("/answers/")
                .map(|(id, _)| id);
        }
        let focus = sys::focus();
        self.surfaces()
            .into_iter()
            .find_map(|(_, surface)| surface.default_for(focus))
    }

    /// Presses the button with this number, for Enter.
    pub fn press(&self, id: u16) {
        for (_, surface) in self.surfaces() {
            if surface.press(id) {
                return;
            }
        }
    }

    /// The control with the focus moved: the page scrolls it into view.
    pub fn focus_moved(&self) {
        let focus = sys::focus();
        if let Some(control) = self.page.canvas().control_of(focus) {
            self.page.show(control.rect);
        }
    }

    /// The colours of the log, which is a child of the main window.
    pub fn log_colours(&self, control: Hwnd, dc: &sys::ColorDc<'_>) -> Reply {
        if control != self.log {
            return Reply::Default;
        }
        let style = self.style.get();
        dc.text(style.palette.text);
        dc.back(style.palette.card);
        style.brush(style.palette.card)
    }

    /// Paints what the parts leave of the main window.
    pub fn paint(&self, canvas: &mut sys::Canvas<'_>) {
        let style = self.style.get();
        let size = canvas.size();
        canvas.fill(Rect::new(0, 0, size.w, size.h), style.palette.chrome);
    }

    /// Opens or closes a part the front end keeps.
    pub fn toggle(&mut self, key: &str) {
        self.local.toggle(key);
        self.arrange();
    }
}

fn popup_event(outbox: &Outbox, default: &Cell<Option<u16>>, event: &mut Event<'_>) -> Reply {
    match event {
        Event::Close => {
            outbox.send(Intent::Close);
            Reply::Value(0)
        }
        Event::Command { id, code: 0, .. } => {
            // IDCANCEL from Escape, which comes without a control, or the
            // default button from Enter, which comes with its window.
            if *id == 2 {
                outbox.send(Intent::Close);
            } else if *id >= 100 {
                outbox.send(Intent::Press(*id));
            }
            Reply::Value(0)
        }
        Event::DefaultId => match default.get() {
            Some(id) => sys::default_id_reply(id),
            None => Reply::Value(0),
        },
        Event::Paint(canvas) => {
            let size = canvas.size();
            canvas.fill(Rect::new(0, 0, size.w, size.h), crate::geom::Rgb(0, 0, 0));
            Reply::Value(0)
        }
        _ => Reply::Default,
    }
}
