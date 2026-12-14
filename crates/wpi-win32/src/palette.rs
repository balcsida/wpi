//! The colours of the window, light, dark and in high contrast.

use wpi_app::ui::Tone;

use crate::geom::Rgb;
use crate::plan::Fill;

/// Every colour the program draws with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// Whether it is a dark palette.
    pub dark: bool,
    /// Whether it is made of the colours of the high contrast mode, in which
    /// the program draws nothing of its own.
    pub contrast: bool,
    /// Behind the page.
    pub page: Rgb,
    /// Behind the header and the navigation.
    pub chrome: Rgb,
    /// A card.
    pub card: Rgb,
    /// The border of cards and rows.
    pub border: Rgb,
    /// A row inside a card.
    pub row: Rgb,
    /// Text.
    pub text: Rgb,
    /// Text that matters less.
    pub muted: Rgb,
    /// Good news.
    pub good: Rgb,
    /// Bad news.
    pub bad: Rgb,
    /// A warning.
    pub warning: Rgb,
    /// Links.
    pub link: Rgb,
    /// The mark of the current step.
    pub accent: Rgb,
    /// Text on the mark of the current step.
    pub on_accent: Rgb,
    /// Behind a note that is good news.
    pub good_back: Rgb,
    /// Behind a note that is bad news.
    pub bad_back: Rgb,
    /// Behind a warning.
    pub warning_back: Rgb,
    /// Behind an edit control.
    pub field: Rgb,
}

impl Palette {
    /// The light colours, close to those of Windows 11.
    pub fn light() -> Self {
        Palette {
            dark: false,
            contrast: false,
            page: Rgb(0xf9, 0xf9, 0xf9),
            chrome: Rgb(0xf0, 0xf0, 0xf0),
            card: Rgb(0xff, 0xff, 0xff),
            border: Rgb(0xe0, 0xe0, 0xe0),
            row: Rgb(0xf7, 0xf7, 0xf7),
            text: Rgb(0x1a, 0x1a, 0x1a),
            muted: Rgb(0x5d, 0x5d, 0x5d),
            good: Rgb(0x0f, 0x7b, 0x0f),
            bad: Rgb(0xc4, 0x2b, 0x1c),
            warning: Rgb(0x8a, 0x50, 0x00),
            link: Rgb(0x00, 0x5f, 0xb8),
            accent: Rgb(0x00, 0x5f, 0xb8),
            on_accent: Rgb(0xff, 0xff, 0xff),
            good_back: Rgb(0xdf, 0xf6, 0xdd),
            bad_back: Rgb(0xfd, 0xe7, 0xe9),
            warning_back: Rgb(0xff, 0xf4, 0xce),
            field: Rgb(0xff, 0xff, 0xff),
        }
    }

    /// The dark colours, close to those of Windows 11.
    pub fn dark() -> Self {
        Palette {
            dark: true,
            contrast: false,
            page: Rgb(0x27, 0x27, 0x27),
            chrome: Rgb(0x20, 0x20, 0x20),
            card: Rgb(0x2f, 0x2f, 0x2f),
            border: Rgb(0x40, 0x40, 0x40),
            row: Rgb(0x37, 0x37, 0x37),
            text: Rgb(0xff, 0xff, 0xff),
            muted: Rgb(0xc8, 0xc8, 0xc8),
            good: Rgb(0x6c, 0xcb, 0x5f),
            bad: Rgb(0xff, 0x99, 0xa4),
            warning: Rgb(0xfc, 0xe1, 0x00),
            link: Rgb(0x99, 0xeb, 0xff),
            accent: Rgb(0x60, 0xcd, 0xff),
            on_accent: Rgb(0x00, 0x00, 0x00),
            good_back: Rgb(0x39, 0x3d, 0x1b),
            bad_back: Rgb(0x44, 0x27, 0x26),
            warning_back: Rgb(0x43, 0x35, 0x19),
            field: Rgb(0x1f, 0x1f, 0x1f),
        }
    }

    /// The colours of the high contrast mode: the background and the text
    /// of windows, the links, and the selection, all from the
    /// system. Tones are not coloured.
    pub fn contrast(window: Rgb, text: Rgb, link: Rgb, highlight: Rgb, on_highlight: Rgb) -> Self {
        Palette {
            dark: false,
            contrast: true,
            page: window,
            chrome: window,
            card: window,
            border: text,
            row: window,
            text,
            muted: text,
            good: text,
            bad: text,
            warning: text,
            link,
            accent: highlight,
            on_accent: on_highlight,
            good_back: window,
            bad_back: window,
            warning_back: window,
            field: window,
        }
    }

    /// The colour behind a box.
    pub fn back(&self, fill: Fill) -> Rgb {
        match fill {
            Fill::Page => self.page,
            Fill::Card | Fill::Dialog => self.card,
            Fill::Row | Fill::Band => self.row,
            Fill::Chrome => self.chrome,
            Fill::Callout(tone) | Fill::Pill(tone) => match tone {
                Tone::Good => self.good_back,
                Tone::Bad => self.bad_back,
                Tone::Warning => self.warning_back,
                Tone::Plain | Tone::Muted => self.row,
            },
            Fill::Current => self.accent,
            Fill::Clear => self.card,
        }
    }

    /// The border of a box, if it has one.
    pub fn border(&self, fill: Fill) -> Option<Rgb> {
        match fill {
            Fill::Card | Fill::Row | Fill::Band => Some(self.border),
            Fill::Callout(_) | Fill::Pill(_) if self.contrast => Some(self.border),
            _ => None,
        }
    }

    /// The colour of a text of a tone on a box.
    pub fn tone(&self, tone: Tone, fill: Fill) -> Rgb {
        if fill == Fill::Current {
            return self.on_accent;
        }
        match tone {
            Tone::Plain => self.text,
            Tone::Muted => self.muted,
            Tone::Good => self.good,
            Tone::Bad => self.bad,
            Tone::Warning => self.warning,
        }
    }
}

/// The contrast of two colours, as WCAG counts it: 1 to 21.
pub fn contrast_ratio(one: Rgb, other: Rgb) -> f64 {
    fn luminance(colour: Rgb) -> f64 {
        let channel = |value: u8| {
            let value = f64::from(value) / 255.0;
            if value <= 0.039_28 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(colour.0) + 0.7152 * channel(colour.1) + 0.0722 * channel(colour.2)
    }
    let (a, b) = (luminance(one), luminance(other));
    let (light, dark) = if a > b { (a, b) } else { (b, a) };
    (light + 0.05) / (dark + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tone_is_readable_on_every_box() {
        for palette in [Palette::light(), Palette::dark()] {
            for fill in [
                Fill::Page,
                Fill::Card,
                Fill::Row,
                Fill::Chrome,
                Fill::Dialog,
                Fill::Callout(Tone::Warning),
                Fill::Callout(Tone::Bad),
                Fill::Callout(Tone::Good),
                Fill::Pill(Tone::Warning),
            ] {
                for tone in [
                    Tone::Plain,
                    Tone::Muted,
                    Tone::Good,
                    Tone::Bad,
                    Tone::Warning,
                ] {
                    let ratio = contrast_ratio(palette.tone(tone, fill), palette.back(fill));
                    assert!(
                        ratio >= 4.5,
                        "dark {}: {tone:?} on {fill:?} has {ratio:.2}",
                        palette.dark
                    );
                }
            }
            let current = contrast_ratio(
                palette.tone(Tone::Plain, Fill::Current),
                palette.back(Fill::Current),
            );
            assert!(current >= 4.5, "the current step: {current:.2}");
            assert!(contrast_ratio(palette.link, palette.card) >= 4.5);
        }
    }

    #[test]
    fn high_contrast_draws_only_with_the_given_colours() {
        let black = Rgb(0, 0, 0);
        let white = Rgb(255, 255, 255);
        let yellow = Rgb(255, 255, 0);
        let palette = Palette::contrast(black, white, yellow, yellow, black);
        assert_eq!(palette.tone(Tone::Bad, Fill::Card), white);
        assert_eq!(palette.back(Fill::Callout(Tone::Warning)), black);
        assert_eq!(palette.link, yellow);
    }
}
