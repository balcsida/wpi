//! Texts, style names and icon names for the controls, as plain functions.

use wpi_app::ui::{
    Action, Block, Button, ButtonRole, CheckState, Doc, Frame, Item, Span, SpanStyle, Term,
    TextRole, Tone,
};

/// The name of a row without the colon that the original program puts after
/// it: a row of a boxed list shows its name as a title.
pub fn row_title(label: &str) -> &str {
    label.trim_end().trim_end_matches(':').trim_end()
}

/// Escapes a text for Pango markup.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// The address that a link of a paragraph has in the markup: its place among
/// the links of the label.
pub fn link_address(index: usize) -> String {
    format!("wpi:{index}")
}

/// The place of a link that `link_address` made.
pub fn link_index(address: &str) -> Option<usize> {
    address.strip_prefix("wpi:")?.parse().ok()
}

/// A paragraph as Pango markup, and the actions of its links. The links are
/// numbered in the order they come, to be found again by [`link_index`].
pub fn markup(spans: &[Span]) -> (String, Vec<Action>) {
    let mut out = String::new();
    let mut links = Vec::new();
    for span in spans {
        let text = escape(&span.text);
        let styled = match span.style {
            SpanStyle::Plain => text,
            SpanStyle::Bold => format!("<b>{text}</b>"),
            SpanStyle::Italic => format!("<i>{text}</i>"),
            SpanStyle::Mono => format!("<tt>{text}</tt>"),
        };
        match &span.link {
            Some(action) => {
                out.push_str(&format!(
                    "<a href=\"{}\">{styled}</a>",
                    link_address(links.len())
                ));
                links.push(action.clone());
            }
            None => out.push_str(&styled),
        }
    }
    (out, links)
}

/// The plain text of a paragraph.
pub fn plain(spans: &[Span]) -> String {
    spans.iter().map(|span| span.text.as_str()).collect()
}

/// The style classes of libadwaita for the tone of a text.
pub fn tone_class(tone: Tone) -> Option<&'static str> {
    match tone {
        Tone::Plain => None,
        Tone::Good => Some("success"),
        Tone::Bad => Some("error"),
        Tone::Warning => Some("warning"),
        Tone::Muted => Some("dim-label"),
    }
}

/// Every class that [`tone_class`] can give, to take off before a new one is
/// put on.
pub const TONE_CLASSES: [&str; 4] = ["success", "error", "warning", "dim-label"];

/// The style classes for the role of a text.
pub fn role_classes(role: TextRole) -> &'static [&'static str] {
    match role {
        TextRole::Body => &[],
        TextRole::Strong => &["wpi-strong"],
        TextRole::Heading => &["title-2"],
        TextRole::Title => &["title-3"],
        TextRole::Hint => &["dim-label"],
        TextRole::Monospace => &["monospace"],
    }
}

/// Every class that [`role_classes`] can give.
pub const ROLE_CLASSES: [&str; 5] = ["wpi-strong", "title-2", "title-3", "dim-label", "monospace"];

/// The classes that a button of this role gets.
pub fn button_classes(role: ButtonRole) -> &'static [&'static str] {
    match role {
        ButtonRole::Normal => &[],
        ButtonRole::Main => &["suggested-action"],
        ButtonRole::Danger => &["destructive-action"],
        ButtonRole::Link => &["flat", "wpi-link"],
    }
}

/// Every class that [`button_classes`] can give.
pub const BUTTON_CLASSES: [&str; 4] =
    ["suggested-action", "destructive-action", "flat", "wpi-link"];

/// The tooltip of a button: why it cannot be used while it cannot, and what
/// it does otherwise.
pub fn button_tooltip(button: &Button) -> Option<&str> {
    if !button.enabled
        && let Some(why) = &button.why_disabled
    {
        return Some(why);
    }
    button.hint.as_deref()
}

/// The sentence under a row of buttons that tells why the main one cannot be
/// pressed, so that it does not hide in a tooltip.
pub fn why_main_is_disabled(buttons: &[Button]) -> Option<&str> {
    buttons
        .iter()
        .find(|button| button.role == ButtonRole::Main && !button.enabled)
        .and_then(|button| button.why_disabled.as_deref())
}

/// The text of a term for a tooltip.
pub fn term_tooltip(term: &Term) -> String {
    format!("{}: {}", term.name, term.explanation)
}

/// The icon and the style class of a line of a checklist.
pub fn check_icon(state: CheckState, required: bool) -> (&'static str, &'static str) {
    match state {
        CheckState::Done => ("object-select-symbolic", "success"),
        CheckState::NotNeeded => ("object-select-symbolic", "dim-label"),
        CheckState::Missing if required => ("dialog-error-symbolic", "error"),
        CheckState::Missing => ("list-remove-symbolic", "dim-label"),
        CheckState::Unknown => ("dialog-question-symbolic", "dim-label"),
        // The spinner stands in for an icon.
        CheckState::Checking => ("", ""),
    }
}

/// The tone of the state word of a line of a checklist.
pub fn check_tone(state: CheckState, required: bool) -> Tone {
    match state {
        CheckState::Done | CheckState::NotNeeded => Tone::Good,
        CheckState::Missing if required => Tone::Bad,
        CheckState::Missing | CheckState::Unknown => Tone::Muted,
        CheckState::Checking => Tone::Plain,
    }
}

/// The class of a row of a boxed list for the tone of its value.
pub fn row_tone_class(tone: Tone) -> Option<&'static str> {
    match tone {
        Tone::Plain => None,
        Tone::Good => Some("wpi-tone-good"),
        Tone::Bad => Some("wpi-tone-bad"),
        Tone::Warning => Some("wpi-tone-warning"),
        Tone::Muted => Some("wpi-tone-muted"),
    }
}

/// Every class that [`row_tone_class`] can give.
pub const ROW_TONE_CLASSES: [&str; 4] = [
    "wpi-tone-good",
    "wpi-tone-bad",
    "wpi-tone-warning",
    "wpi-tone-muted",
];

/// The text in a bar: how far it is, in percent.
pub fn percent(fraction: f32) -> String {
    format!("{} %", (fraction.clamp(0.0, 1.0) * 100.0).round() as u32)
}

/// What the About dialog says, taken from the About page of the program.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Credits {
    /// The name of the program.
    pub name: String,
    /// The line with the version.
    pub version: String,
    /// The copyright line.
    pub copyright: String,
    /// The paragraphs of thanks and notes, without markup.
    pub notes: Vec<String>,
    /// Links of the page: the name and the address.
    pub links: Vec<(String, String)>,
}

/// Reads the credits from the frame of the About page.
pub fn credits(frame: &Frame) -> Credits {
    let mut out = Credits::default();
    let mut paragraphs = Vec::new();
    for card in &frame.page.cards {
        for item in &card.items {
            match item {
                Item::Text(text) if text.id == "version" => out.version = text.text.clone(),
                Item::Doc(doc) => collect_doc(doc, &mut out, &mut paragraphs),
                _ => {}
            }
        }
    }
    let mut paragraphs = paragraphs.into_iter();
    if let Some(first) = paragraphs.next() {
        out.copyright = first;
    }
    out.notes = paragraphs.collect();
    out
}

fn collect_doc(doc: &Doc, out: &mut Credits, paragraphs: &mut Vec<String>) {
    let links = |spans: &[Span], out: &mut Credits| {
        for span in spans {
            if let Some(Action::OpenUrl { url }) = &span.link {
                out.links.push((span.text.clone(), url.clone()));
            }
        }
    };
    for block in &doc.blocks {
        match block {
            Block::Heading { text } if out.name.is_empty() => out.name = text.clone(),
            Block::Para { spans } => {
                links(spans, out);
                paragraphs.push(plain(spans));
            }
            // The libraries of the egui app are not the libraries of this
            // one, so the list is left out.
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(text: &str, style: SpanStyle, link: Option<Action>) -> Span {
        Span {
            text: text.to_owned(),
            style,
            link,
        }
    }

    #[test]
    fn the_colon_of_a_label_goes() {
        assert_eq!(row_title("Product type:"), "Product type");
        assert_eq!(row_title("Folder :"), "Folder");
        assert_eq!(row_title("Plain"), "Plain");
    }

    #[test]
    fn markup_escapes_and_numbers_the_links() {
        let url = Action::OpenUrl {
            url: "https://example.org".to_owned(),
        };
        let spans = [
            span("a < b & ", SpanStyle::Plain, None),
            span("bold", SpanStyle::Bold, None),
            span(" see ", SpanStyle::Italic, None),
            span("here", SpanStyle::Plain, Some(url.clone())),
            span("cmd", SpanStyle::Mono, Some(Action::Quit)),
        ];
        let (text, links) = markup(&spans);
        assert_eq!(
            text,
            "a &lt; b &amp; <b>bold</b><i> see </i><a href=\"wpi:0\">here</a>\
             <a href=\"wpi:1\"><tt>cmd</tt></a>"
        );
        assert_eq!(links, [url, Action::Quit]);
        assert_eq!(link_index("wpi:1"), Some(1));
        assert_eq!(link_index("https://x"), None);
        assert_eq!(link_index("wpi:x"), None);
    }

    #[test]
    fn a_quote_cannot_break_out_of_an_attribute() {
        assert_eq!(escape("\"'"), "&quot;&#39;");
    }

    #[test]
    fn a_disabled_button_says_why_before_what_it_does() {
        let mut button = Button {
            id: "b".to_owned(),
            label: "Go".to_owned(),
            hint: Some("Does it".to_owned()),
            enabled: true,
            why_disabled: Some("No phone".to_owned()),
            role: ButtonRole::Main,
            action: Action::Quit,
        };
        assert_eq!(button_tooltip(&button), Some("Does it"));
        assert_eq!(why_main_is_disabled(std::slice::from_ref(&button)), None);
        button.enabled = false;
        assert_eq!(button_tooltip(&button), Some("No phone"));
        assert_eq!(
            why_main_is_disabled(std::slice::from_ref(&button)),
            Some("No phone")
        );
        button.role = ButtonRole::Normal;
        assert_eq!(why_main_is_disabled(&[button]), None);
    }

    #[test]
    fn every_state_of_a_checklist_has_an_icon_or_a_spinner() {
        assert_eq!(check_icon(CheckState::Checking, true).0, "");
        for state in [
            CheckState::Done,
            CheckState::Missing,
            CheckState::NotNeeded,
            CheckState::Unknown,
        ] {
            assert!(check_icon(state, true).0.ends_with("-symbolic"));
            assert!(check_icon(state, false).0.ends_with("-symbolic"));
        }
        assert_eq!(check_tone(CheckState::Missing, true), Tone::Bad);
        assert_eq!(check_tone(CheckState::Missing, false), Tone::Muted);
    }

    #[test]
    fn a_bar_says_percent() {
        assert_eq!(percent(0.426), "43 %");
        assert_eq!(percent(2.0), "100 %");
        assert_eq!(percent(-1.0), "0 %");
    }

    #[test]
    fn the_credits_come_from_the_about_page() {
        use wpi_app::demo::scenes;
        use wpi_app::ui;
        let state = scenes::named("about").expect("the scene of the About page");
        let credits = credits(&ui::frame(&state));
        assert_eq!(credits.name, "Windows Phone Internals");
        assert!(credits.version.starts_with("Version "), "{credits:?}");
        assert!(credits.copyright.contains("Heathcliff74"), "{credits:?}");
        assert!(
            credits.notes.iter().any(|note| note.contains("LumiaDB")),
            "{credits:?}"
        );
        assert!(
            credits
                .links
                .iter()
                .any(|(name, url)| name == "LumiaDB" && url == "https://lumiadb.com"),
            "{credits:?}"
        );
    }
}
