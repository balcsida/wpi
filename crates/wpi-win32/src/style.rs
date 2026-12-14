//! The fonts, colours and brushes of the window at one DPI and in one
//! appearance.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::geom::{Rgb, scale};
use crate::palette::Palette;
use crate::plan;
use crate::sys::{self, Brush, Font, FontSpec, SysColor, Theme};

/// Light or dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Appearance {
    /// As the user set Windows, following changes while the program runs.
    #[default]
    System,
    /// Light.
    Light,
    /// Dark.
    Dark,
}

impl Appearance {
    /// The colours for this appearance now.
    pub fn palette(self) -> Palette {
        if sys::high_contrast() {
            return Palette::contrast(
                sys::sys_color(SysColor::Window),
                sys::sys_color(SysColor::WindowText),
                sys::sys_color(SysColor::HotLight),
                sys::sys_color(SysColor::Highlight),
                sys::sys_color(SysColor::HighlightText),
            );
        }
        let dark = match self {
            Appearance::System => sys::apps_use_light_theme() == Some(false),
            Appearance::Light => false,
            Appearance::Dark => true,
        };
        if dark {
            Palette::dark()
        } else {
            Palette::light()
        }
    }
}

/// The fonts of the program at one DPI.
pub struct Fonts {
    body: Font,
    bold: Font,
    title: Font,
    heading: Font,
    page: Font,
    mono: Font,
    icon: Font,
    link: Font,
    line: i32,
}

/// Makes a font of the first face in `faces` that the system has.
fn first_of(faces: &[&str], height: i32) -> Font {
    for face in faces {
        let font = Font::new(&FontSpec {
            face: (*face).to_owned(),
            height,
            weight: 400,
            italic: false,
            underline: false,
        });
        if font.face().eq_ignore_ascii_case(face) {
            return font;
        }
    }
    Font::new(&FontSpec {
        face: faces[faces.len() - 1].to_owned(),
        height,
        weight: 400,
        italic: false,
        underline: false,
    })
}

impl Fonts {
    /// The fonts at `dpi`, made from the message font of the user.
    pub fn new(dpi: u32) -> Self {
        let base = sys::message_font(dpi);
        let with = |factor: f32, weight: i32| {
            Font::new(&FontSpec {
                height: (base.height as f32 * factor).round() as i32,
                weight,
                ..base.clone()
            })
        };
        let body = with(1.0, base.weight);
        let line = sys::Measurer::new().line_height(&body);
        Fonts {
            bold: with(1.0, 600),
            title: with(1.2, 600),
            heading: with(1.45, 600),
            page: with(2.0, 600),
            mono: first_of(&["Cascadia Mono", "Consolas"], base.height),
            icon: first_of(
                &["Segoe Fluent Icons", "Segoe MDL2 Assets"],
                -scale(16, dpi),
            ),
            link: Font::new(&FontSpec {
                underline: true,
                ..base.clone()
            }),
            body,
            line,
        }
    }

    /// A font of the plan.
    pub fn get(&self, font: plan::Font) -> &Font {
        match font {
            plan::Font::Body => &self.body,
            plan::Font::Bold => &self.bold,
            plan::Font::Title => &self.title,
            plan::Font::Heading => &self.heading,
            plan::Font::Page => &self.page,
            plan::Font::Mono => &self.mono,
            plan::Font::Icon => &self.icon,
        }
    }

    /// The underlined font of a link the mouse is on.
    pub fn link(&self) -> &Font {
        &self.link
    }

    /// The height of a line of the body font.
    pub fn line(&self) -> i32 {
        self.line
    }
}

/// Everything a window draws with, at one DPI and in one appearance.
pub struct Style {
    /// The DPI.
    pub dpi: u32,
    /// The colours.
    pub palette: Palette,
    /// The fonts.
    pub fonts: Fonts,
    brushes: RefCell<HashMap<Rgb, Brush>>,
}

impl Style {
    /// The style at `dpi` with these colours.
    pub fn new(dpi: u32, palette: Palette) -> Self {
        Style {
            dpi,
            palette,
            fonts: Fonts::new(dpi),
            brushes: RefCell::new(HashMap::new()),
        }
    }

    /// A length at 96 DPI, at the DPI of this style.
    pub fn px(&self, length: i32) -> i32 {
        scale(length, self.dpi)
    }

    /// The answer to a control that asks for its colours: a brush of this
    /// colour, kept for as long as the style lives.
    pub fn brush(&self, colour: Rgb) -> sys::Reply {
        let mut brushes = self.brushes.borrow_mut();
        brushes
            .entry(colour)
            .or_insert_with(|| Brush::new(colour))
            .reply()
    }

    /// The theme for controls that have a dark one, such as buttons, check
    /// boxes, tree views and scroll bars.
    pub fn explorer_theme(&self) -> Theme {
        if self.palette.dark {
            Theme::DarkExplorer
        } else {
            Theme::Light
        }
    }

    /// The theme for edit controls and drop-down lists.
    pub fn field_theme(&self) -> Theme {
        if self.palette.dark {
            Theme::DarkCfd
        } else {
            Theme::Light
        }
    }
}

/// The style that every window of the program shares. It is replaced as a
/// whole when the DPI or the colours change; a window takes the current one
/// whenever it draws.
#[derive(Clone)]
pub struct Shared(Rc<RefCell<Rc<Style>>>);

impl Shared {
    /// Shares a style.
    pub fn new(style: Style) -> Self {
        Shared(Rc::new(RefCell::new(Rc::new(style))))
    }

    /// The current style.
    pub fn get(&self) -> Rc<Style> {
        self.0.borrow().clone()
    }

    /// Puts a new style in place and returns the old one, which the caller
    /// keeps until no control uses its fonts any more.
    pub fn replace(&self, style: Style) -> Rc<Style> {
        std::mem::replace(&mut *self.0.borrow_mut(), Rc::new(style))
    }
}
