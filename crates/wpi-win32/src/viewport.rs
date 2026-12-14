//! A window with a vertical scroll bar that shows a part of one surface.
//!
//! The surface is as high as its content and is moved up and down inside
//! the viewport; its controls move with it.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use crate::geom::Rect;
use crate::plan::{Fill, Node};
use crate::style::Shared;
use crate::surface::{Ids, Outbox, Surface};
use crate::sys::{self, Event, Hwnd, Reply, Scroll};

struct Inner {
    position: Cell<i32>,
    content: Cell<i32>,
    canvas: Cell<Hwnd>,
    fill: Cell<Fill>,
    style: Shared,
}

/// A scrolling window around a surface.
pub struct Viewport {
    window: Hwnd,
    canvas: Surface,
    inner: Rc<Inner>,
}

impl Viewport {
    /// Makes a viewport as a child of `parent` (or as the inside of a
    /// popup).
    pub fn new(parent: Hwnd, style: Shared, outbox: Rc<Outbox>, ids: Ids) -> Self {
        let inner = Rc::new(Inner {
            position: Cell::new(0),
            content: Cell::new(0),
            canvas: Cell::new(Hwnd::NONE),
            fill: Cell::new(Fill::Page),
            style: style.clone(),
        });
        let weak = Rc::downgrade(&inner);
        let window = sys::create_window(
            sys::Class::Viewport,
            Some(parent),
            "",
            Rect::default(),
            Rc::new(move |window, event| handle(&weak, window, event)),
        );
        let canvas = Surface::new(window, style, outbox, ids);
        inner.canvas.set(canvas.window());
        Viewport {
            window,
            canvas,
            inner,
        }
    }

    /// The window.
    pub fn window(&self) -> Hwnd {
        self.window
    }

    /// The surface inside.
    pub fn canvas(&self) -> &Surface {
        &self.canvas
    }

    /// The width that the content has, without the scroll bar.
    pub fn width(&self) -> i32 {
        sys::client_rect(self.window).w
    }

    /// Shows `tree` with space `pad` around it, at most `max` wide, on
    /// `fill`; in the middle when `center`.
    pub fn update(&self, tree: &Node, pad: i32, max: i32, fill: Fill, center: bool) {
        let width = self.width();
        let inside = (width - 2 * pad).min(max).max(1);
        let left = if center { (width - inside) / 2 } else { pad };
        self.inner.fill.set(fill);
        let height = self.canvas.update(tree, (left, pad), inside, fill) + 2 * pad;
        self.inner.content.set(height);
        scroll_to(&self.inner, self.window, self.inner.position.get());
    }

    /// Where the content is scrolled to.
    pub fn position(&self) -> i32 {
        self.inner.position.get()
    }

    /// Scrolls to a place, as far as the content goes.
    pub fn scroll_to(&self, position: i32) {
        scroll_to(&self.inner, self.window, position);
    }

    /// Scrolls one page up or down.
    pub fn page(&self, down: bool) {
        let page = sys::client_rect(self.window).h * 9 / 10;
        let position = self.position() + if down { page } else { -page };
        self.scroll_to(position);
    }

    /// Scrolls so that `rect` of the content is in view.
    pub fn show(&self, rect: Rect) {
        let height = sys::client_rect(self.window).h;
        let margin = self.inner.style.get().px(12);
        let position = self.position();
        if rect.y - margin < position {
            self.scroll_to(rect.y - margin);
        } else if rect.bottom() + margin > position + height {
            self.scroll_to((rect.bottom() + margin - height).min(rect.y - margin));
        }
    }
}

fn scroll_to(inner: &Inner, window: Hwnd, position: i32) {
    let area = sys::client_rect(window);
    let content = inner.content.get();
    let most = (content - area.h).max(0);
    let wanted = position.clamp(0, most);
    let taken = sys::set_vscroll(window, content, area.h, wanted);
    inner.position.set(taken);
    let canvas = inner.canvas.get();
    let target = Rect::new(0, -taken, area.w, content.max(area.h));
    if sys::rect_in_parent(canvas) != target {
        sys::set_rect(canvas, target);
    }
}

fn handle(inner: &Weak<Inner>, window: Hwnd, event: &mut Event<'_>) -> Reply {
    let Some(inner) = inner.upgrade() else {
        return Reply::Default;
    };
    let line = inner.style.get().px(48);
    let position = inner.position.get();
    match event {
        Event::VScroll(scroll) => {
            let page = sys::client_rect(window).h * 9 / 10;
            let target = match scroll {
                Scroll::LineUp => position - line,
                Scroll::LineDown => position + line,
                Scroll::PageUp => position - page,
                Scroll::PageDown => position + page,
                Scroll::Track(at) => *at,
                Scroll::Top => 0,
                Scroll::Bottom => i32::MAX / 2,
                Scroll::Other => return Reply::Value(0),
            };
            scroll_to(&inner, window, target);
            Reply::Value(0)
        }
        Event::Wheel(delta) => {
            scroll_to(&inner, window, position - *delta * line / 120);
            Reply::Value(0)
        }
        Event::Size(_) => {
            scroll_to(&inner, window, position);
            Reply::Value(0)
        }
        Event::Paint(canvas) => {
            let style = inner.style.get();
            let size = canvas.size();
            canvas.fill(
                Rect::new(0, 0, size.w, size.h),
                style.palette.back(inner.fill.get()),
            );
            Reply::Value(0)
        }
        _ => Reply::Default,
    }
}
