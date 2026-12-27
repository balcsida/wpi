//! A frame as lines of text, and the places in them that the user can act
//! on.
//!
//! A terminal has no controls, so every item of a frame becomes lines, and
//! what can be pressed, ticked or edited becomes a [`Target`] on one of
//! them. The focus goes from target to target.

use std::collections::HashSet;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use wpi_app::ui::{self, Action, ButtonRole, CheckState, Item, SpanStyle, TextRole, Tone};

pub(crate) const PLAIN: Style = Style::new();
pub(crate) const BOLD: Style = PLAIN.add_modifier(Modifier::BOLD);
pub(crate) const DIM: Style = PLAIN.add_modifier(Modifier::DIM);
const LINK: Style = PLAIN.add_modifier(Modifier::UNDERLINED);

/// A text and how it looks.
pub(crate) type Piece = (String, Style);

/// What Enter does on a target.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum What {
    /// Sends the action as it is.
    Press(Action),
    /// Sends the action with the other state of the box, which is this one now.
    Toggle(Action, bool),
    /// Sends the action with the option after or before the selected one.
    Choose {
        action: Action,
        selected: Option<usize>,
        count: usize,
    },
    /// Asks for a text and sends the action with it.
    Edit {
        action: Action,
        label: String,
        text: String,
    },
    /// Opens or closes a part of the page. The session does not know of it.
    Fold,
    /// Nothing: a button that cannot be used now or a term, there for its hint.
    Nothing,
}

/// A place that the focus can be on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Target {
    /// The pane it is in.
    pub pane: usize,
    /// Its line in the pane.
    pub line: usize,
    /// The ids on the way to it, by which it is found again in the next frame.
    pub key: String,
    pub what: What,
    /// What the bottom of the screen says while the focus is on it.
    pub hint: Option<String>,
}

pub(crate) fn tone(tone: Tone) -> Style {
    match tone {
        Tone::Plain => PLAIN,
        Tone::Good => PLAIN.fg(Color::Green),
        Tone::Bad => PLAIN.fg(Color::Red),
        Tone::Warning => PLAIN.fg(Color::Yellow),
        Tone::Muted => DIM,
    }
}

fn role(role: TextRole) -> Style {
    match role {
        TextRole::Body | TextRole::Monospace => PLAIN,
        TextRole::Strong | TextRole::Title => BOLD,
        TextRole::Heading => BOLD.add_modifier(Modifier::UNDERLINED),
        TextRole::Hint => DIM,
    }
}

/// The name of a row or a field before its value, without the colon that
/// the original program puts after some of them.
fn label(text: &str) -> Span<'static> {
    let name = text.trim_end().trim_end_matches(':').trim_end();
    Span::styled(format!("{name}: "), DIM)
}

/// Breaks pieces into lines of at most `width` cells, at spaces where there
/// are any. Also tells on which line each piece starts.
pub(crate) fn wrap(pieces: &[Piece], width: usize) -> (Vec<Vec<Span<'static>>>, Vec<usize>) {
    let width = width.max(1);
    let mut lines = vec![Vec::new()];
    let mut used = 0;
    let mut starts = Vec::new();
    for (text, style) in pieces {
        let mut start = None;
        for (n, part) in text.split('\n').enumerate() {
            if n > 0 {
                lines.push(Vec::new());
                used = 0;
            }
            for mut word in part.split_inclusive(' ') {
                while used + word.trim_end().width() > width {
                    if used > 0 {
                        lines.push(Vec::new());
                        used = 0;
                        continue;
                    }
                    // Longer than a whole line, as a path can be: cut it.
                    let mut cells = 0;
                    let fits = |(_, character): &(usize, char)| {
                        cells += character.width().unwrap_or(0);
                        cells <= width
                    };
                    let cut = word
                        .char_indices()
                        .take_while(fits)
                        .last()
                        .or(word.char_indices().next())
                        .map_or(word.len(), |(at, character)| at + character.len_utf8());
                    start.get_or_insert(lines.len() - 1);
                    lines
                        .last_mut()
                        .expect("there is a line")
                        .push(Span::styled(word[..cut].to_owned(), *style));
                    lines.push(Vec::new());
                    word = &word[cut..];
                }
                if !word.is_empty() {
                    start.get_or_insert(lines.len() - 1);
                    used += word.width();
                    lines
                        .last_mut()
                        .expect("there is a line")
                        .push(Span::styled(word.to_owned(), *style));
                }
            }
        }
        starts.push(start.unwrap_or(lines.len() - 1));
    }
    (lines, starts)
}

/// Makes the lines and the targets of the panes, one pane after the other.
pub(crate) struct Builder<'a> {
    /// The key of the target in focus, which is drawn so that it stands out.
    focus: &'a str,
    /// The keys of the parts that the user opened.
    open: &'a HashSet<String>,
    /// What turns where something is being waited for.
    spin: &'static str,
    pane: usize,
    width: usize,
    indent: usize,
    key: String,
    lines: Vec<Line<'static>>,
    /// The targets of every pane so far.
    pub targets: Vec<Target>,
}

impl<'a> Builder<'a> {
    pub fn new(focus: &'a str, open: &'a HashSet<String>, spin: &'static str) -> Self {
        Builder {
            focus,
            open,
            spin,
            pane: 0,
            width: 0,
            indent: 0,
            key: String::new(),
            lines: Vec::new(),
            targets: Vec::new(),
        }
    }

    /// Starts a pane that is `width` cells wide.
    pub fn pane(&mut self, pane: usize, width: usize) {
        self.pane = pane;
        self.width = width;
        self.key = pane.to_string();
    }

    /// The lines of the pane.
    pub fn take(&mut self) -> Vec<Line<'static>> {
        std::mem::take(&mut self.lines)
    }

    /// What is made inside gets `id` in its keys.
    pub fn scoped(&mut self, id: &str, inside: impl FnOnce(&mut Self)) {
        let outer = self.key.len();
        self.key.push('/');
        self.key.push_str(id);
        inside(self);
        self.key.truncate(outer);
    }

    /// A line. Its first span is the indent, which [`hang`](Self::hang) replaces.
    fn put(&mut self, mut spans: Vec<Span<'static>>) {
        spans.insert(0, Span::raw(" ".repeat(self.indent)));
        self.lines.push(Line::from(spans));
    }

    pub fn blank(&mut self) {
        self.put(Vec::new());
    }

    /// Wrapped text. Tells on which line each piece starts.
    pub fn text(&mut self, pieces: &[Piece]) -> Vec<usize> {
        let first = self.lines.len();
        let (lines, starts) = wrap(pieces, self.width.saturating_sub(self.indent).max(8));
        for line in lines {
            self.put(line);
        }
        starts.into_iter().map(|start| start + first).collect()
    }

    /// Wrapped text with targets in it: `at` holds each target and the piece
    /// that it is.
    fn text_with(&mut self, pieces: &[Piece], at: &[(usize, usize)]) {
        let starts = self.text(pieces);
        for &(target, piece) in at {
            self.targets[target].line = starts[piece];
        }
    }

    /// Wrapped text, and a "(?)" after it that explains a term.
    fn with_help(&mut self, mut pieces: Vec<Piece>, help: Option<&ui::Term>) {
        let mut at = Vec::new();
        if let Some(term) = help {
            let hint = format!("{}: {}", term.name, term.explanation);
            let style = self.target("?", What::Nothing, Some(hint), DIM);
            pieces.push((" ".to_owned(), PLAIN));
            at.push((self.targets.len() - 1, pieces.len()));
            pieces.push(("(?)".to_owned(), style));
        }
        self.text_with(&pieces, &at);
    }

    /// What `inside` makes, with `marker` before its first line and the
    /// other lines indented by as much.
    fn hang(&mut self, marker: Span<'static>, inside: impl FnOnce(&mut Self)) {
        let at = self.lines.len();
        let by = marker.width();
        self.indent += by;
        inside(self);
        self.indent -= by;
        if let Some(line) = self.lines.get_mut(at) {
            line.spans[0] = Span::raw(" ".repeat(self.indent));
            line.spans.insert(1, marker);
        }
    }

    /// A target on the next line, called `id` among those around it. Gives
    /// the style to draw it with: the one in focus stands out.
    fn target(&mut self, id: &str, what: What, hint: Option<String>, style: Style) -> Style {
        let key = format!("{}/{id}", self.key);
        let style = if key == self.focus {
            style.add_modifier(Modifier::REVERSED)
        } else {
            style
        };
        self.targets.push(Target {
            pane: self.pane,
            line: self.lines.len(),
            key,
            what,
            hint,
        });
        style
    }

    /// The pages of a group of the navigation.
    pub fn nav(&mut self, group: &ui::NavGroup) {
        self.scoped(&group.id, |b| {
            if let Some(title) = &group.title {
                b.text(&[(title.clone(), DIM)]);
            }
            for item in &group.items {
                let (mark, style) = if item.selected {
                    (">", BOLD)
                } else {
                    (" ", PLAIN)
                };
                let style = b.target(&item.id, What::Press(item.action.clone()), None, style);
                b.text(&[(format!("{mark} {}", item.title), style)]);
            }
        });
    }

    /// A card: its title, its items and an empty line.
    pub fn card(&mut self, card: &ui::Card) {
        self.scoped(&card.id, |b| {
            if let Some(title) = &card.title {
                b.text(&[(title.clone(), BOLD.fg(Color::Cyan))]);
            }
            b.items(&card.items);
            b.blank();
        });
    }

    /// Buttons next to each other, on as many lines as they need.
    pub fn buttons<'b>(&mut self, buttons: impl IntoIterator<Item = &'b ui::Button>) {
        let room = self.width.saturating_sub(self.indent);
        let mut line = Vec::new();
        let mut used = 0;
        for button in buttons {
            let style = match button.role {
                ButtonRole::Normal => PLAIN,
                ButtonRole::Main => BOLD,
                ButtonRole::Danger => BOLD.fg(Color::Red),
                ButtonRole::Link => LINK,
            };
            // One that cannot be used has no brackets: not every terminal
            // draws dim text so that it is told from the other.
            let text = match (button.role, button.enabled) {
                (ButtonRole::Link, _) => button.label.clone(),
                (_, true) => format!("[ {} ]", button.label),
                (_, false) => format!("  {}  ", button.label),
            };
            if used > 0 && used + text.width() > room {
                self.put(std::mem::take(&mut line));
                used = 0;
            }
            // One that cannot be used is a target too, to tell why not.
            let style = if button.enabled {
                let what = What::Press(button.action.clone());
                self.target(&button.id, what, button.hint.clone(), style)
            } else {
                let why = button.why_disabled.clone();
                let why = why.unwrap_or_else(|| "This cannot be used now.".to_owned());
                self.target(&button.id, What::Nothing, Some(why), DIM)
            };
            if text.width() > room {
                // Longer than a line: it gets as many lines as it needs.
                self.text(&[(text, style)]);
                continue;
            }
            used += text.width() + 1;
            line.push(Span::styled(text, style));
            line.push(Span::raw(" "));
        }
        if !line.is_empty() {
            self.put(line);
        }
    }

    /// A choice: the selected option, which Left and Right change.
    pub fn choice(&mut self, choice: &ui::Choice) {
        let option = choice.selected.and_then(|at| choice.options.get(at));
        let shown = format!("< {} >", option.map_or("-", |option| option.label.as_str()));
        let style = if choice.enabled {
            let what = What::Choose {
                action: choice.action.clone(),
                selected: choice.selected,
                count: choice.options.len(),
            };
            self.target(
                "",
                what,
                option.and_then(|option| option.hint.clone()),
                PLAIN,
            )
        } else {
            DIM
        };
        self.labelled(choice.label.as_deref(), (shown, style));
    }

    /// A text after the name of what it is, if that has a name.
    fn labelled(&mut self, name: Option<&str>, piece: Piece) {
        match name {
            Some(name) => self.hang(label(name), |b| {
                b.text(&[piece]);
            }),
            None => {
                self.text(&[piece]);
            }
        }
    }

    /// A bar, or what turns when it is not known how far it is.
    fn bar(&mut self, fraction: Option<f32>) {
        let text = match fraction {
            Some(fraction) => {
                let cells = self.width.saturating_sub(self.indent + 5).min(40);
                let done = (fraction.clamp(0.0, 1.0) * cells as f32) as usize;
                let percent = fraction * 100.0;
                format!(
                    "{}{} {percent:3.0}%",
                    "█".repeat(done),
                    "░".repeat(cells - done)
                )
            }
            None => self.spin.to_owned(),
        };
        self.put(vec![Span::raw(text)]);
    }

    /// The text of a paragraph, whose links are targets.
    fn spans(&mut self, id: &str, spans: &[ui::Span]) {
        let mut at = Vec::new();
        let mut pieces = Vec::new();
        for (n, span) in spans.iter().enumerate() {
            let mut style = match span.style {
                SpanStyle::Plain => PLAIN,
                SpanStyle::Bold => BOLD,
                SpanStyle::Italic => PLAIN.add_modifier(Modifier::ITALIC),
                SpanStyle::Mono => PLAIN.fg(Color::Cyan),
            };
            if let Some(action) = &span.link {
                // Where a link goes can be read, and copied by hand where no browser opens.
                let hint = match action {
                    Action::OpenUrl { url } => Some(url.clone()),
                    _ => None,
                };
                let what = What::Press(action.clone());
                style = self.target(&format!("{id}.{n}"), what, hint, style.patch(LINK));
                at.push((self.targets.len() - 1, n));
            }
            pieces.push((span.text.clone(), style));
        }
        self.text_with(&pieces, &at);
    }

    fn block(&mut self, n: usize, block: &ui::Block) {
        match block {
            ui::Block::Heading { text } => {
                self.text(&[(text.clone(), role(TextRole::Heading))]);
            }
            ui::Block::Subheading { text } => {
                self.text(&[(text.clone(), BOLD)]);
            }
            ui::Block::Para { spans } => self.spans(&n.to_string(), spans),
            ui::Block::Bullets { entries } => {
                for (e, entry) in entries.iter().enumerate() {
                    self.hang(Span::raw("• "), |b| b.spans(&format!("{n}.{e}"), entry));
                }
            }
            ui::Block::Numbered { entries } => {
                for (e, entry) in entries.iter().enumerate() {
                    let marker = Span::raw(format!("{:>2}. ", e + 1));
                    self.hang(marker, |b| b.spans(&format!("{n}.{e}"), entry));
                }
            }
            ui::Block::Code { text } => self.hang(Span::raw("    "), |b| {
                b.text(&[(text.clone(), PLAIN.fg(Color::Cyan))]);
            }),
        }
    }

    /// A line of a checklist.
    fn entry(&mut self, entry: &ui::CheckEntry) {
        let (mark, style) = match entry.state {
            CheckState::Done => ("✓", tone(Tone::Good)),
            CheckState::NotNeeded => ("✓", DIM),
            CheckState::Missing if entry.required => ("✗", tone(Tone::Bad)),
            CheckState::Missing => ("-", DIM),
            CheckState::Unknown => ("?", DIM),
            CheckState::Checking => (self.spin, PLAIN),
        };
        self.hang(Span::styled(format!("{mark} "), style), |b| {
            let pieces = vec![
                (format!("{}  ", entry.label), BOLD),
                (entry.state_label.clone(), style),
            ];
            b.with_help(pieces, entry.help.as_ref());
            if !entry.explanation.is_empty() {
                b.text(&[(entry.explanation.clone(), PLAIN)]);
            }
            if entry.fraction.is_some() {
                b.bar(entry.fraction);
            }
            if let Some(text) = &entry.progress_text {
                b.text(&[(text.clone(), DIM)]);
            }
            b.buttons(&entry.buttons);
        });
    }

    pub fn items(&mut self, items: &[Item]) {
        for item in items {
            self.scoped(item.id(), |b| b.item(item));
        }
    }

    fn item(&mut self, item: &Item) {
        match item {
            Item::Text(text) => {
                let style = role(text.role).patch(tone(text.tone));
                self.with_help(vec![(text.text.clone(), style)], text.help.as_ref());
            }
            Item::Note(note) => {
                let name = (format!("{} ", note.label), BOLD.patch(tone(note.tone)));
                self.text(&[name, (note.text.clone(), PLAIN)]);
            }
            Item::Doc(doc) => {
                for (n, block) in doc.blocks.iter().enumerate() {
                    if n > 0 {
                        self.blank();
                    }
                    self.block(n, block);
                }
            }
            Item::Rows(rows) => {
                for row in &rows.rows {
                    self.labelled(
                        Some(row.label.as_str()),
                        (row.value.clone(), tone(row.tone)),
                    );
                }
            }
            Item::Field(field) => {
                let (shown, mut style) = match &field.placeholder {
                    Some(placeholder) if field.text.is_empty() => (placeholder, DIM),
                    _ => (&field.text, PLAIN),
                };
                style = if field.enabled {
                    let what = What::Edit {
                        action: field.action.clone(),
                        label: field.label.clone(),
                        text: field.text.clone(),
                    };
                    self.target("", what, None, style)
                } else {
                    DIM
                };
                self.labelled(
                    Some(field.label.as_str()),
                    (format!("[{shown:<12}]"), style),
                );
            }
            Item::Check(check) => {
                let style = if check.enabled {
                    let what = What::Toggle(check.action.clone(), check.checked);
                    self.target("", what, None, PLAIN)
                } else {
                    DIM
                };
                let mark = if check.checked { 'x' } else { ' ' };
                self.text(&[(format!("[{mark}] {}", check.label), style)]);
            }
            Item::Choice(choice) => self.choice(choice),
            Item::File(file) => {
                let path = match &file.path {
                    Some(path) => (path.clone(), PLAIN),
                    None => ("Nothing chosen".to_owned(), DIM),
                };
                self.labelled(file.label.as_deref(), path);
                self.buttons(file.buttons.iter().chain(&file.clear));
            }
            Item::Buttons(buttons) => self.buttons(&buttons.buttons),
            Item::Progress(progress) => {
                if let Some(text) = &progress.label {
                    self.text(&[(text.clone(), PLAIN)]);
                }
                self.bar(progress.fraction);
                if let Some(text) = &progress.detail {
                    self.text(&[(text.clone(), DIM)]);
                }
            }
            Item::Checklist(list) => {
                for entry in &list.entries {
                    self.scoped(&entry.id, |b| b.entry(entry));
                }
            }
            Item::Steps(steps) => {
                let mut pieces = Vec::new();
                for step in &steps.steps {
                    if !pieces.is_empty() {
                        pieces.push(("> ".to_owned(), DIM));
                    }
                    let (mark, style) = match (step.current, step.done) {
                        (true, _) => ("●", BOLD),
                        (false, true) => ("✓", tone(Tone::Good)),
                        (false, false) => ("○", DIM),
                    };
                    pieces.push((format!("{mark} {} ", step.label), style));
                }
                self.text(&pieces);
            }
            Item::List(list) => {
                for row in &list.rows {
                    self.scoped(&row.id, |b| {
                        b.hang(Span::raw("• "), |b| b.items(&row.items))
                    });
                }
            }
            Item::Term(term) => {
                self.text(&[(term.name.clone(), BOLD)]);
                self.hang(Span::raw("  "), |b| {
                    b.text(&[(term.explanation.clone(), PLAIN)]);
                });
            }
            Item::Details(details) => {
                let open = self.open.contains(&format!("{}/", self.key));
                let style = self.target("", What::Fold, None, BOLD);
                let mark = if open { "▾" } else { "▸" };
                self.text(&[(format!("{mark} {}", details.title), style)]);
                if open {
                    self.hang(Span::raw("  "), |b| b.items(&details.items));
                }
            }
        }
    }
}
