//! The window: draws a [`Frame`] with GTK and libadwaita and gives back what
//! the user did.
//!
//! [`Ui`] knows nothing about the program. It has the widgets, puts a frame
//! on them (in place: see [`crate::stack`]), and sends the [`Action`] of each
//! control, with its value, to the function it was made with.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use wpi_app::ui::{Frame, Overlay, OverlayKind};

use crate::common::{Ctx, Sender};
use crate::header::{BadgeSet, LogToggle, ModeSwitch};
use crate::log::LogPane;
use crate::nav::Nav;
use crate::overlay::{self, Body};
use crate::stack::{CardList, Stack};
use crate::style;

/// The width in sp below which the sidebar folds away and the header moves
/// its switch to the bottom.
const NARROW: &str = "max-width: 640sp";

/// An overlay that is a dialog, on the screen.
struct DialogView {
    dialog: adw::Dialog,
    body: Body,
    /// Whether the program closes it, as opposed to the user.
    by_program: Rc<Cell<bool>>,
}

impl DialogView {
    fn close(self) {
        self.by_program.set(true);
        self.dialog.force_close();
    }
}

struct State {
    nav: Nav,
    cards: CardList,
    status: Stack,
    page_id: String,
    badges_header: BadgeSet,
    badges_bar: BadgeSet,
    mode_header: ModeSwitch,
    mode_bar: ModeSwitch,
    log_toggle: LogToggle,
    log: LogPane,
    band: Option<Body>,
    dialog: Option<DialogView>,
    disclaimer: Option<Body>,
    shown_once: bool,
}

/// The window with everything in it.
pub struct Ui {
    window: adw::ApplicationWindow,
    ctx: Ctx,
    root: gtk::Stack,
    split: adw::NavigationSplitView,
    sidebar_title: adw::WindowTitle,
    content_page: adw::NavigationPage,
    title: adw::WindowTitle,
    title_box: gtk::Box,
    spinner: gtk::Spinner,
    scroller: gtk::ScrolledWindow,
    band_box: gtk::Box,
    disclaimer_box: gtk::Box,
    menu: gtk::MenuButton,
    state: RefCell<State>,
}

impl Ui {
    /// Makes the window. What the user does is sent to `sender`.
    pub fn new(application: &impl IsA<gtk::Application>, sender: Sender) -> Rc<Self> {
        style::install();
        let ctx = Ctx::new(sender);
        let window = adw::ApplicationWindow::builder()
            .application(application)
            .default_width(1000)
            .default_height(720)
            .width_request(360)
            .height_request(360)
            .build();

        // The sidebar.
        let nav = Nav::new(&ctx);
        let nav_scroller = gtk::ScrolledWindow::builder()
            .child(nav.widget())
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        let sidebar_title = adw::WindowTitle::new("", "");
        let menu = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .primary(true)
            .tooltip_text("Main menu")
            .build();
        let sidebar_bar = adw::HeaderBar::new();
        sidebar_bar.set_title_widget(Some(&sidebar_title));
        sidebar_bar.pack_end(&menu);
        let sidebar_view = adw::ToolbarView::new();
        sidebar_view.add_top_bar(&sidebar_bar);
        sidebar_view.set_content(Some(&nav_scroller));
        let sidebar_page = adw::NavigationPage::builder()
            .title("Pages")
            .child(&sidebar_view)
            .build();

        // The content: header, the page, the log.
        let title = adw::WindowTitle::new("", "");
        let spinner = gtk::Spinner::new();
        spinner.set_visible(false);
        let title_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        title_box.set_valign(gtk::Align::Center);
        title_box.append(&spinner);
        title_box.append(&title);
        let badges_header = BadgeSet::new();
        let badges_bar = BadgeSet::new();
        let mode_header = ModeSwitch::new(&ctx);
        let mode_bar = ModeSwitch::new(&ctx);
        let log_toggle = LogToggle::new(&ctx);
        let content_bar = adw::HeaderBar::new();
        content_bar.set_title_widget(Some(&title_box));
        content_bar.pack_start(badges_header.widget());
        content_bar.pack_end(mode_header.widget());
        content_bar.pack_end(log_toggle.widget());

        let status = Stack::new(&ctx, 12);
        let cards = CardList::new(&ctx);
        let page_box = gtk::Box::new(gtk::Orientation::Vertical, 24);
        page_box.append(status.widget());
        page_box.append(cards.widget());
        let clamp = adw::Clamp::builder()
            .maximum_size(820)
            .tightening_threshold(640)
            .child(&page_box)
            .margin_top(18)
            .margin_bottom(24)
            .margin_start(12)
            .margin_end(12)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .child(&clamp)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        let band_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        band_box.add_css_class("card");
        band_box.add_css_class("wpi-band");
        band_box.set_visible(false);
        let log = LogPane::new(&ctx);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&band_box);
        body.append(&scroller);
        body.append(log.widget());

        let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        bottom.set_halign(gtk::Align::Center);
        bottom.set_margin_top(6);
        bottom.set_margin_bottom(6);
        bottom.append(badges_bar.widget());
        bottom.append(mode_bar.widget());
        let content_view = adw::ToolbarView::new();
        content_view.add_top_bar(&content_bar);
        content_view.set_content(Some(&body));
        content_view.add_bottom_bar(&bottom);
        content_view.set_reveal_bottom_bars(false);
        let content_page = adw::NavigationPage::builder()
            .title("Page")
            .child(&content_view)
            .build();

        let split = adw::NavigationSplitView::builder()
            .sidebar(&sidebar_page)
            .content(&content_page)
            .min_sidebar_width(280.0)
            .max_sidebar_width(320.0)
            .build();

        // The disclaimer takes the whole window.
        let disclaimer_title = adw::WindowTitle::new("", "");
        let disclaimer_bar = adw::HeaderBar::new();
        disclaimer_bar.set_title_widget(Some(&disclaimer_title));
        disclaimer_bar.set_show_end_title_buttons(true);
        let disclaimer_box = gtk::Box::new(gtk::Orientation::Vertical, 18);
        let disclaimer_clamp = adw::Clamp::builder()
            .maximum_size(760)
            .tightening_threshold(600)
            .child(&disclaimer_box)
            .margin_top(18)
            .margin_bottom(24)
            .margin_start(12)
            .margin_end(12)
            .build();
        let disclaimer_scroller = gtk::ScrolledWindow::builder()
            .child(&disclaimer_clamp)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        let disclaimer_view = adw::ToolbarView::new();
        disclaimer_view.add_top_bar(&disclaimer_bar);
        disclaimer_view.set_content(Some(&disclaimer_scroller));

        let root = gtk::Stack::new();
        root.add_named(&split, Some("main"));
        root.add_named(&disclaimer_view, Some("disclaimer"));
        window.set_content(Some(&root));

        // A narrow window: the sidebar becomes a page of its own, and what
        // does not fit in the header goes to the bottom.
        if let Ok(condition) = adw::BreakpointCondition::parse(NARROW) {
            let breakpoint = adw::Breakpoint::new(condition);
            breakpoint.add_setter(&split, "collapsed", Some(&true.to_value()));
            breakpoint.add_setter(mode_header.widget(), "visible", Some(&false.to_value()));
            breakpoint.add_setter(badges_header.widget(), "visible", Some(&false.to_value()));
            breakpoint.add_setter(&content_view, "reveal-bottom-bars", Some(&true.to_value()));
            window.add_breakpoint(breakpoint);
        }

        let ui = Rc::new(Ui {
            window,
            ctx,
            root,
            split,
            sidebar_title,
            content_page,
            title,
            title_box,
            spinner,
            scroller,
            band_box,
            disclaimer_box,
            menu,
            state: RefCell::new(State {
                nav,
                cards,
                status,
                page_id: String::new(),
                badges_header,
                badges_bar,
                mode_header,
                mode_bar,
                log_toggle,
                log,
                band: None,
                dialog: None,
                disclaimer: None,
                shown_once: false,
            }),
        });
        // Choosing a page in the folded sidebar goes to the page.
        {
            let split = ui.split.clone();
            ui.state
                .borrow()
                .nav
                .widget()
                .connect_row_activated(move |_, _| split.set_show_content(true));
        }
        disclaimer_title.set_title("Windows Phone Internals");
        ui
    }

    /// The window.
    pub fn window(&self) -> &adw::ApplicationWindow {
        &self.window
    }

    /// The menu of the header, for the owner to give it entries.
    pub fn menu_button(&self) -> &gtk::MenuButton {
        &self.menu
    }

    /// The scrolled page, for tests that look at the scroll position.
    pub fn page_scroller(&self) -> &gtk::ScrolledWindow {
        &self.scroller
    }

    /// The text of the log pane, for tests.
    pub fn log_text(&self) -> String {
        self.state.borrow().log.text()
    }

    /// Shows a frame. What the controls say about it is not sent on.
    pub fn show(&self, frame: &Frame) {
        let ctx = self.ctx.clone();
        ctx.while_updating(|| self.apply(frame));
    }

    fn apply(&self, frame: &Frame) {
        let mut state = self.state.borrow_mut();
        if self.window.title().as_deref() != Some(frame.title.as_str()) {
            self.window.set_title(Some(&frame.title));
        }
        let disclaimer = frame
            .overlay
            .as_ref()
            .filter(|overlay| overlay.kind == OverlayKind::Disclaimer);
        if let Some(overlay) = disclaimer {
            self.show_disclaimer(&mut state, overlay);
            return;
        }
        state.disclaimer = None;
        self.root.set_visible_child_name("main");

        self.sidebar_title.set_title(&frame.title);
        state.nav.update(&frame.navigation);
        self.title.set_title(&frame.page.title);
        self.title.set_subtitle(&frame.phone_line.text);
        self.title_box
            .set_tooltip_text(frame.phone_line.detail.as_deref());
        self.spinner.set_visible(frame.phone_line.busy);
        self.spinner.set_spinning(frame.phone_line.busy);
        if self.content_page.title() != frame.page.title.as_str() {
            self.content_page.set_title(&frame.page.title);
        }
        state.badges_header.update(&frame.badges);
        state.badges_bar.update(&frame.badges);
        state.mode_header.update(&frame.mode);
        state.mode_bar.update(&frame.mode);
        state.log_toggle.update(&frame.log.toggle, frame.log.shown);
        state.log.update(&frame.log);

        // Another page: its own cards, from the top.
        if state.page_id != frame.page.id {
            state.cards.clear();
            self.scroller.vadjustment().set_value(0.0);
            state.page_id.clone_from(&frame.page.id);
            if !state.shown_once {
                // A folded window starts on the page, not on the list.
                self.split.set_show_content(true);
                state.shown_once = true;
            }
        }
        state.status.sync(&frame.status);
        state.status.widget().set_visible(!state.status.is_empty());
        state.cards.sync(&frame.page.cards);

        self.show_band(&mut state, frame.overlay.as_ref());
        self.show_dialog(&mut state, frame.overlay.as_ref());
    }

    fn show_disclaimer(&self, state: &mut State, overlay: &Overlay) {
        if let Some(dialog) = state.dialog.take() {
            dialog.close();
        }
        if !state
            .disclaimer
            .as_ref()
            .is_some_and(|body| body.fits(overlay))
        {
            while let Some(child) = self.disclaimer_box.first_child() {
                self.disclaimer_box.remove(&child);
            }
            let body = Body::new(overlay, &self.ctx, false);
            self.disclaimer_box.append(body.title());
            self.disclaimer_box.append(body.items());
            if let Some(answers) = body.answers() {
                self.disclaimer_box.append(answers.widget());
            }
            state.disclaimer = Some(body);
        }
        if let Some(body) = &mut state.disclaimer {
            body.update(overlay);
            if let Some(first) = body.answers().and_then(|answers| answers.first()) {
                // The keyboard starts on "Continue".
                first.add_css_class("suggested-action");
                if gtk::prelude::GtkWindowExt::focus(&self.window)
                    .is_none_or(|focus| focus.is::<gtk::Window>())
                {
                    first.grab_focus();
                }
            }
        }
        self.root.set_visible_child_name("disclaimer");
    }

    /// The operation that runs: a band above the page that leaves the page
    /// usable.
    fn show_band(&self, state: &mut State, overlay: Option<&Overlay>) {
        let Some(overlay) = overlay.filter(|o| o.kind == OverlayKind::Operation) else {
            state.band = None;
            self.band_box.set_visible(false);
            while let Some(child) = self.band_box.first_child() {
                self.band_box.remove(&child);
            }
            return;
        };
        let mut shown = overlay.clone();
        shown.items = overlay::band_items(overlay);
        if !state.band.as_ref().is_some_and(|body| body.fits(&shown)) {
            while let Some(child) = self.band_box.first_child() {
                self.band_box.remove(&child);
            }
            let body = Body::new(&shown, &self.ctx, false);
            body.title().remove_css_class("title-2");
            body.title().add_css_class("heading");
            let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let spinner = gtk::Spinner::new();
            spinner.set_spinning(true);
            head.append(&spinner);
            head.append(body.title());
            self.band_box.append(&head);
            self.band_box.append(body.items());
            if let Some(answers) = body.answers() {
                self.band_box.append(answers.widget());
            }
            state.band = Some(body);
        }
        if let Some(body) = &mut state.band {
            body.update(&shown);
        }
        self.band_box.set_visible(true);
    }

    /// A question or a result: a dialog over the window.
    fn show_dialog(&self, state: &mut State, overlay: Option<&Overlay>) {
        let Some(overlay) =
            overlay.filter(|o| matches!(o.kind, OverlayKind::Confirmation | OverlayKind::Result))
        else {
            if let Some(dialog) = state.dialog.take() {
                dialog.close();
            }
            return;
        };
        if !state.dialog.as_ref().is_some_and(|d| d.body.fits(overlay)) {
            if let Some(old) = state.dialog.take() {
                old.close();
            }
            state.dialog = Some(self.make_dialog(overlay));
        }
        if let Some(view) = &mut state.dialog {
            view.body.update(overlay);
        }
    }

    fn make_dialog(&self, overlay: &Overlay) -> DialogView {
        let mut body = Body::new(overlay, &self.ctx, true);
        // Filled now, so that its height can be measured below.
        body.update(overlay);
        // The heading and the items scroll when there is not enough room, and
        // the answers stay where they can be reached.
        let text = gtk::Box::new(gtk::Orientation::Vertical, 14);
        text.append(body.title());
        text.append(body.items());
        text.set_margin_start(24);
        text.set_margin_end(24);
        text.set_margin_top(24);
        let scroller = gtk::ScrolledWindow::builder()
            .child(&text)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .min_content_height(60)
            .max_content_height(480)
            .vexpand(true)
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 14);
        content.set_margin_bottom(20);
        content.append(&scroller);
        if let Some(answers) = body.answers() {
            answers.widget().set_margin_start(24);
            answers.widget().set_margin_end(24);
            content.append(answers.widget());
        }
        let width = if overlay.kind == OverlayKind::Confirmation {
            540
        } else {
            480
        };
        // A dialog is as high as its text needs at its width, or as the window
        // allows. GTK does not work this out for wrapping text by itself, and
        // the dialog came out too low to read.
        let room_wide = (self.window.width() - 24).max(240);
        let used_width = width.min(room_wide);
        let (_, needed, _, _) = content.measure(gtk::Orientation::Vertical, used_width);
        let room_high = (self.window.height() - 48).max(200);
        let dialog = adw::Dialog::builder()
            .content_width(width)
            .can_close(overlay.close.is_some())
            .content_height(needed.min(room_high))
            .child(&content)
            .build();
        if let Some(title) = &overlay.title {
            dialog.set_title(title);
        }
        let by_program = Rc::new(Cell::new(false));
        {
            let by_program = by_program.clone();
            let ctx = self.ctx.clone();
            let close = body.close_handle();
            dialog.connect_closed(move |_| {
                let action = close.borrow().clone();
                if !by_program.get()
                    && let Some(action) = action
                {
                    ctx.emit(&action, None);
                }
            });
        }
        // The keyboard starts on the answer of a result, not on the answer of
        // a question: Enter must not confirm a change of the phone.
        if overlay.kind == OverlayKind::Result
            && let Some(first) = body.answers().and_then(|answers| answers.first())
        {
            dialog.set_default_widget(Some(first));
            dialog.set_focus(Some(first));
        }
        dialog.present(Some(&self.window));
        DialogView {
            dialog,
            body,
            by_program,
        }
    }

    /// Whether a dialog of an overlay is open, and its title, for tests.
    pub fn open_dialog(&self) -> Option<adw::Dialog> {
        self.state
            .borrow()
            .dialog
            .as_ref()
            .map(|view| view.dialog.clone())
    }
}
