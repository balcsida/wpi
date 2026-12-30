//! The terminal interface of the Rust port of WPinternals, with ratatui.
//!
//! What the program knows, does and shows is in `wpi-app`, which describes the
//! screen as plain data. This crate draws that data as text and knows nothing
//! about the pages:
//!
//! - `page` turns the items of a [`Frame`](wpi_app::ui::Frame) into lines, and
//!   into the places on them that can be pressed, ticked or edited.
//! - `View` lays the lines out on the terminal and moves the focus with the
//!   keys.
//! - [`run`] runs a [`Session`] behind a `View` and carries out what only the
//!   front end can do: asking for a path, links, the clipboard and the end of
//!   the program.

mod page;

use std::collections::HashSet;
use std::io::{self, Write};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use base64::Engine;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Padding, Paragraph};
use wpi_app::ui::{self, Action, ButtonRole, Effect, FileDialog, OverlayKind, Tell, Told, Value};
use wpi_app::{Options, Session};

use page::{BOLD, Builder, DIM, PLAIN, Target, What, tone, wrap};

/// How often the session is looked at.
// shortcut: the session cannot wake a program that waits for a key, so it is
// asked ten times a second; give it a channel if that ever shows as load.
const TICK: Duration = Duration::from_millis(100);

/// What turns where something is being waited for.
const SPIN: [&str; 4] = ["|", "/", "-", "\\"];

/// The panes, in the order the focus goes through them: the pages, what
/// runs, the page, the log, and the text and the buttons of a dialog.
const NAV: usize = 0;
const BAND: usize = 1;
const PAGE: usize = 2;
const LOG: usize = 3;
const BODY: usize = 4;
const BUTTONS: usize = 5;
const PANES: usize = 6;

/// What a key asks of the session.
#[derive(Debug, PartialEq)]
enum Sent {
    Act(Action, Option<Value>),
    Quit,
}

/// A text that is being typed at the bottom of the screen.
struct Prompt {
    title: String,
    text: String,
    /// What gets the text.
    then: Action,
    /// Whether the text is a path, which Tab completes.
    path: bool,
}

/// The overlay that waits for an answer, if there is one. The operation that
/// runs is not one: it is a band above the page.
fn dialog(frame: &ui::Frame) -> Option<&ui::Overlay> {
    frame
        .overlay
        .as_ref()
        .filter(|overlay| overlay.kind != OverlayKind::Operation)
}

/// A path as it was typed, with `~/` as the home folder.
fn expand(text: &str) -> String {
    match (text.strip_prefix("~/"), std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest).to_string_lossy().into_owned(),
        _ => text.to_owned(),
    }
}

/// The path with as much added as all the files that start with it share.
fn complete(text: &str) -> String {
    let text = expand(text);
    let cut = text.rfind(std::path::is_separator).map_or(0, |at| at + 1);
    let (folder, start) = text.split_at(cut);
    let Ok(entries) = std::fs::read_dir(if folder.is_empty() { "." } else { folder }) else {
        return text;
    };
    let mut names = entries.flatten().filter_map(|entry| {
        let mut name = entry.file_name().into_string().ok()?;
        if entry.path().is_dir() {
            name.push(std::path::MAIN_SEPARATOR);
        }
        name.starts_with(start).then_some(name)
    });
    let Some(mut common) = names.next() else {
        return text;
    };
    for name in names {
        let same = common.chars().zip(name.chars()).take_while(|(a, b)| a == b);
        common.truncate(same.map(|(a, _)| a.len_utf8()).sum());
    }
    format!("{folder}{common}")
}

/// Opens a link with the program that the system has for it.
fn open(url: &str) -> io::Result<()> {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

/// What is on the terminal: the frame, and where the user is in it.
struct View {
    frame: ui::Frame,
    /// The key of the target in focus: on the page, and in a dialog.
    focus: [String; 2],
    /// The place of the target in focus among `targets`.
    at: usize,
    /// The place of the focus outside a dialog, which a dialog does not change.
    kept: usize,
    /// The id of the page that was drawn last.
    page: String,
    /// Whether the focus moved, so that the pane scrolls to it.
    follow: bool,
    /// The keys of the parts that the user opened.
    open: HashSet<String>,
    /// The first line that each pane shows.
    scroll: [usize; PANES],
    /// The lines that each pane had room for when it was drawn.
    rows: [usize; PANES],
    /// The targets that were drawn, which the keys work on.
    targets: Vec<Target>,
    prompt: Option<Prompt>,
    /// What the bottom of the screen says until the next key.
    notice: Option<String>,
    /// Whether the program ends when the operation that runs has ended.
    closing: bool,
    ticks: usize,
}

impl View {
    fn new(frame: ui::Frame) -> Self {
        View {
            frame,
            focus: Default::default(),
            at: 0,
            kept: 0,
            page: String::new(),
            follow: false,
            open: HashSet::new(),
            scroll: [0; PANES],
            rows: [0; PANES],
            targets: Vec::new(),
            prompt: None,
            notice: None,
            closing: false,
            ticks: 0,
        }
    }

    /// The lines of every pane that are `widths` wide, and the targets on
    /// them. With a dialog only the targets of the dialog are given.
    fn build(&self, widths: [usize; PANES]) -> ([Vec<Line<'static>>; PANES], Vec<Target>) {
        let frame = &self.frame;
        let dialog = dialog(frame);
        let focus = &self.focus[usize::from(dialog.is_some())];
        let mut b = Builder::new(focus, &self.open, SPIN[self.ticks / 2 % SPIN.len()]);
        let mut lines: [Vec<Line<'static>>; PANES] = Default::default();
        let title = |b: &mut Builder, overlay: &ui::Overlay| {
            if let Some(title) = &overlay.title {
                b.text(&[(title.clone(), BOLD.patch(tone(overlay.tone)))]);
            }
        };

        // The mode and the log come first: on a short terminal the end of
        // the pane is not seen.
        b.pane(NAV, widths[NAV]);
        b.scoped("mode", |b| b.choice(&frame.mode));
        let log = &frame.log;
        b.buttons(std::iter::once(&log.toggle).chain(log.buttons.iter().filter(|_| log.shown)));
        b.blank();
        for group in &frame.navigation {
            b.nav(group);
        }
        lines[NAV] = b.take();

        b.pane(BAND, widths[BAND]);
        b.scoped("status", |b| b.items(&frame.status));
        if let Some(overlay) = frame.overlay.as_ref().filter(|_| dialog.is_none()) {
            title(&mut b, overlay);
            b.items(&overlay.items);
            b.buttons(&overlay.buttons);
        }
        lines[BAND] = b.take();

        b.pane(PAGE, widths[PAGE]);
        for card in &frame.page.cards {
            b.card(card);
        }
        lines[PAGE] = b.take();

        b.pane(LOG, widths[LOG]);
        // No more of the log than the tallest terminal shows.
        for line in &log.lines[log.lines.len().saturating_sub(200)..] {
            let style = match line.severity {
                ui::Severity::Info => PLAIN,
                ui::Severity::Warning => tone(ui::Tone::Warning),
                ui::Severity::Error => tone(ui::Tone::Bad),
            };
            b.text(&[(format!("{} ", line.time), DIM), (line.text.clone(), style)]);
        }
        lines[LOG] = b.take();

        if let Some(overlay) = dialog {
            // The kind and the id are in the keys, so that the focus of one
            // dialog is not taken for the focus of the next.
            let id = format!("{:?}/{}", overlay.kind, overlay.id);
            b.targets.clear();
            b.pane(BODY, widths[BODY]);
            title(&mut b, overlay);
            b.scoped(&id, |b| b.items(&overlay.items));
            lines[BODY] = b.take();
            b.pane(BUTTONS, widths[BUTTONS]);
            b.scoped(&id, |b| b.buttons(&overlay.buttons));
            lines[BUTTONS] = b.take();
        }
        (lines, b.targets)
    }

    /// Puts the focus on a target that is there. `true` when it had to move.
    fn settle(&mut self, targets: &[Target], turned: bool) -> bool {
        let dialog = dialog(&self.frame);
        let focus = &mut self.focus[usize::from(dialog.is_some())];
        let found = targets.iter().position(|target| target.key == *focus);
        let first = |pane| {
            targets
                .iter()
                .position(|target: &Target| target.pane == pane)
        };
        let fallback = || match dialog {
            // An answer that changes the phone is never the one that Enter gives first.
            Some(overlay) => {
                let safe =
                    |button: &ui::Button| button.enabled && button.role != ButtonRole::Danger;
                first(BUTTONS).unwrap_or(0) + overlay.buttons.iter().position(safe).unwrap_or(0)
            }
            // A page that is new starts at the first target that does something.
            None if turned || focus.is_empty() => targets
                .iter()
                .position(|target| target.pane == PAGE && target.what != What::Nothing)
                .or(first(PAGE))
                .unwrap_or(0),
            // What had the focus is gone: what took its place gets it.
            None => self.kept,
        };
        self.at = found
            .unwrap_or_else(fallback)
            .min(targets.len().saturating_sub(1));
        if dialog.is_none() {
            self.kept = self.at;
        }
        match targets.get(self.at) {
            Some(target) if found.is_none() => {
                focus.clone_from(&target.key);
                true
            }
            _ => false,
        }
    }

    /// Draws the frame.
    fn draw(&mut self, f: &mut ratatui::Frame) {
        let area = f.area();
        let kind = dialog(&self.frame).map(|overlay| overlay.kind);
        let nav = 26.min(area.width / 3);
        let popup = match kind {
            // "It takes the whole window; nothing else is shown."
            Some(OverlayKind::Disclaimer) => area.width,
            _ => area.width.saturating_sub(4).min(76),
        };
        // Every pane has a border and a column of space on both sides.
        let boxed = Block::bordered().padding(Padding::horizontal(1));
        let mut widths = [usize::from(area.width - nav).saturating_sub(4); PANES];
        widths[NAV] = usize::from(nav).saturating_sub(4);
        widths[LOG] = usize::from(area.width).saturating_sub(4);
        widths[BODY] = usize::from(popup).saturating_sub(4);
        widths[BUTTONS] = widths[BODY];

        let turned = self.page != self.frame.page.id;
        if turned {
            self.page.clone_from(&self.frame.page.id);
            self.scroll[PAGE] = 0;
        }
        if kind.is_none() {
            self.focus[1].clear();
            self.scroll[BODY] = 0;
        }
        let (mut lines, mut targets) = self.build(widths);
        if self.settle(&targets, turned) {
            (lines, targets) = self.build(widths);
        }
        self.targets = targets;

        // The bottom: what is being typed, or what the target in focus is
        // about, and the keys.
        let spans = |pieces| {
            wrap(pieces, area.width.into())
                .0
                .into_iter()
                .map(Line::from)
        };
        let mut bottom: Vec<Line> = Vec::new();
        let keys = if let Some(prompt) = &self.prompt {
            bottom.extend(spans(&[(prompt.title.clone(), BOLD)]));
            // The end of a text that is longer than the line.
            let skip = (prompt.text.chars().count() + 3).saturating_sub(area.width.into());
            let end: String = prompt.text.chars().skip(skip).collect();
            bottom.push(Line::from(format!("> {end}_")));
            if prompt.path {
                "Enter accept  Tab complete  Ctrl+U empty  Esc cancel"
            } else {
                "Enter accept  Ctrl+U empty  Esc cancel"
            }
        } else {
            let hint = if self.closing {
                Some(
                    "The program closes when the operation has ended. Do not unplug the phone. \
                     Press q again to keep it open.",
                )
            } else {
                let hint = self
                    .targets
                    .get(self.at)
                    .and_then(|target| target.hint.as_deref());
                self.notice.as_deref().or(hint)
            };
            if let Some(hint) = hint {
                bottom.extend(spans(&[(hint.to_owned(), PLAIN)]).take(3));
            }
            "↑↓ move  Tab next part  Enter choose  ←→ change  PgUp/PgDn scroll  q quit"
        };
        bottom.push(Line::styled(keys, DIM));

        let log = if self.frame.log.shown {
            (area.height / 3).max(4)
        } else {
            0
        };
        let [top, middle, log, bottom_area] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(log),
            Constraint::Length(bottom.len() as u16),
        ])
        .areas(area);
        let [nav, right] =
            Layout::horizontal([Constraint::Length(nav), Constraint::Min(0)]).areas(middle);
        let band = match lines[BAND].len() as u16 {
            0 => 0,
            lines => (lines + 2).min(right.height / 2),
        };
        let [band, page] =
            Layout::vertical([Constraint::Length(band), Constraint::Min(0)]).areas(right);
        let popup = kind.map(|kind| {
            let above = Rect {
                height: bottom_area.y,
                ..area
            };
            if kind == OverlayKind::Disclaimer {
                return above;
            }
            let wanted = lines[BODY].len() + lines[BUTTONS].len() + 3;
            let height = wanted.min(above.height.saturating_sub(2).into()) as u16;
            Rect {
                x: (above.width - popup) / 2,
                y: (above.height - height) / 2,
                width: popup,
                height,
            }
        });

        let boxes = [(NAV, nav), (BAND, band), (PAGE, page), (LOG, log)];
        let mut areas = [Rect::default(); PANES];
        for (pane, area) in boxes {
            areas[pane] = boxed.inner(area);
        }
        if let Some(popup) = popup {
            [areas[BODY], _, areas[BUTTONS]] = Layout::vertical([
                Constraint::Min(0),
                Constraint::Length(1),
                Constraint::Length(lines[BUTTONS].len() as u16),
            ])
            .areas(boxed.inner(popup));
        }

        // Where each pane starts: the log shows its end, the pane with the
        // focus shows the focus after it moved.
        let focus = self.targets.get(self.at).filter(|_| self.follow);
        let mut more = [""; PANES];
        for pane in 0..PANES {
            let rows = usize::from(areas[pane].height);
            let most = lines[pane].len().saturating_sub(rows);
            if pane == LOG {
                self.scroll[pane] = most;
            }
            if let Some(target) = focus.filter(|target| target.pane == pane && rows > 0) {
                let least = (target.line + 1).saturating_sub(rows);
                self.scroll[pane] = self.scroll[pane].clamp(least, target.line);
            }
            self.scroll[pane] = self.scroll[pane].min(most);
            self.rows[pane] = rows;
            if self.scroll[pane] < most {
                more[pane] = " more below ";
            }
        }
        self.follow = false;

        let spin = SPIN[self.ticks / 2 % SPIN.len()];
        let phone = &self.frame.phone_line;
        let mut header = vec![
            Span::styled(
                format!(" {} ", self.frame.title),
                BOLD.add_modifier(Modifier::REVERSED),
            ),
            Span::raw(format!(" {}", phone.text)),
        ];
        if phone.busy {
            header.push(Span::raw(format!(" {spin}")));
        }
        for badge in &self.frame.badges {
            let style = tone(badge.tone).add_modifier(Modifier::REVERSED);
            header.push(Span::raw("  "));
            header.push(Span::styled(format!(" {} ", badge.text), style));
        }
        if let Some(detail) = &phone.detail {
            header.push(Span::styled(format!("  {detail}"), DIM));
        }
        f.render_widget(Line::from(header), top);

        let titles = [
            "",
            "",
            self.frame.page.title.as_str(),
            self.frame.log.title.as_str(),
        ];
        for (pane, area) in boxes {
            let title = Span::styled(titles[pane], BOLD);
            f.render_widget(boxed.clone().title(title).title_bottom(more[pane]), area);
        }
        for pane in 0..PANES {
            if let (BODY, Some(popup), Some(overlay)) = (pane, popup, dialog(&self.frame)) {
                let frame = boxed.clone().title_bottom(more[BODY]);
                f.render_widget(Clear, popup);
                f.render_widget(frame.border_style(tone(overlay.tone)), popup);
            }
            let text = Paragraph::new(std::mem::take(&mut lines[pane]));
            f.render_widget(text.scroll((self.scroll[pane] as u16, 0)), areas[pane]);
        }
        f.render_widget(Paragraph::new(bottom), bottom_area);
    }

    /// Asks for the path that a file dialog would give.
    fn ask(&mut self, dialog: FileDialog, then: Action) {
        let kinds: Vec<String> = dialog
            .filters
            .iter()
            .flat_map(|filter| &filter.extensions)
            .filter(|extension| *extension != "*")
            .map(|extension| format!("*.{extension}"))
            .collect();
        let mut title = dialog.title;
        if !kinds.is_empty() {
            title = format!("{title} ({})", kinds.join(", "));
        }
        self.prompt = Some(Prompt {
            title,
            text: dialog.file_name.unwrap_or_default(),
            then,
            path: true,
        });
    }

    /// Moves the focus to the target that is `by` after this one.
    fn step(&mut self, by: isize) {
        let count = self.targets.len() as isize;
        if count > 0 {
            self.focus_on((self.at as isize + by).rem_euclid(count) as usize);
        }
    }

    fn focus_on(&mut self, at: usize) {
        self.focus[usize::from(dialog(&self.frame).is_some())].clone_from(&self.targets[at].key);
        self.at = at;
        self.follow = true;
    }

    /// Takes a key. Gives what the session has to do for it.
    fn key(&mut self, key: KeyEvent) -> Option<Sent> {
        self.notice = None;
        // Windows reports AltGr, which types characters such as \ and @ on
        // many keyboards, as Ctrl and Alt together.
        let control = key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        if let Some(mut prompt) = self.prompt.take() {
            match key.code {
                KeyCode::Esc => return None,
                KeyCode::Char('c') if control => return None,
                KeyCode::Enter if prompt.text.is_empty() && prompt.path => return None,
                KeyCode::Enter if prompt.path => {
                    return Some(Sent::Act(
                        prompt.then,
                        Some(Value::Path(expand(&prompt.text))),
                    ));
                }
                KeyCode::Enter => {
                    return Some(Sent::Act(prompt.then, Some(Value::Text(prompt.text))));
                }
                KeyCode::Tab if prompt.path => prompt.text = complete(&prompt.text),
                KeyCode::Backspace => drop(prompt.text.pop()),
                KeyCode::Char('u') if control => prompt.text.clear(),
                KeyCode::Char(character) if !control => prompt.text.push(character),
                _ => {}
            }
            self.prompt = Some(prompt);
            return None;
        }

        let dialog = dialog(&self.frame);
        let target = self.targets.get(self.at).cloned();
        let what = target.as_ref().map(|target| &target.what);
        // The first target of each pane, for Tab.
        let parts: Vec<usize> = (0..self.targets.len())
            .filter(|&at| at == 0 || self.targets[at].pane != self.targets[at - 1].pane)
            .collect();
        let part = parts
            .iter()
            .rposition(|&first| first <= self.at)
            .unwrap_or(0);
        let scrolled = if dialog.is_some() { BODY } else { PAGE };
        let page = self.rows[scrolled].max(2) - 1;
        match (key.code, what) {
            (KeyCode::Char('c'), _) if control => return Some(Sent::Quit),
            (KeyCode::Char('q'), _) => return Some(Sent::Quit),
            (KeyCode::Esc, _) => {
                let close = dialog.and_then(|overlay| overlay.close.clone())?;
                return Some(Sent::Act(close, None));
            }
            (
                KeyCode::Left | KeyCode::Right,
                Some(What::Choose {
                    action,
                    selected,
                    count,
                }),
            ) if *count > 0 => {
                let by = if key.code == KeyCode::Left {
                    count - 1
                } else {
                    1
                };
                let option = selected.map_or(0, |selected| (selected + by) % count);
                return Some(Sent::Act(action.clone(), Some(Value::Index(option))));
            }
            (KeyCode::Down | KeyCode::Right | KeyCode::Char('j'), _) => self.step(1),
            (KeyCode::Up | KeyCode::Left | KeyCode::Char('k'), _) => self.step(-1),
            (KeyCode::Tab, _) if !parts.is_empty() => {
                self.focus_on(parts[(part + 1) % parts.len()]);
            }
            (KeyCode::BackTab, _) if !parts.is_empty() => {
                self.focus_on(parts[(part + parts.len() - 1) % parts.len()]);
            }
            (KeyCode::PageDown, _) => self.scroll[scrolled] += page,
            (KeyCode::PageUp, _) => {
                self.scroll[scrolled] = self.scroll[scrolled].saturating_sub(page)
            }
            (KeyCode::Enter | KeyCode::Char(' '), Some(what)) => match what {
                What::Press(action) => return Some(Sent::Act(action.clone(), None)),
                What::Toggle(action, on) => {
                    return Some(Sent::Act(action.clone(), Some(Value::Flag(!on))));
                }
                What::Choose {
                    action,
                    selected,
                    count,
                } if *count > 0 => {
                    let option = selected.map_or(0, |selected| (selected + 1) % count);
                    return Some(Sent::Act(action.clone(), Some(Value::Index(option))));
                }
                What::Edit {
                    action,
                    label,
                    text,
                } => {
                    self.prompt = Some(Prompt {
                        title: label.clone(),
                        text: text.clone(),
                        then: action.clone(),
                        path: false,
                    });
                }
                What::Fold => {
                    let key = &self.targets[self.at].key;
                    if !self.open.remove(key) {
                        self.open.insert(key.clone());
                    }
                }
                What::Choose { .. } | What::Nothing => {}
            },
            _ => {}
        }
        None
    }
}

/// The program on the terminal: a [`Session`] behind a [`View`].
struct Shell {
    session: Session,
    view: View,
    /// The revision of the frame that the view has.
    shown: u64,
    /// The request the user was told about.
    told: Told,
}

impl Shell {
    fn new(session: Session) -> Self {
        Shell {
            view: View::new(session.frame()),
            shown: session.revision(),
            session,
            told: Told::default(),
        }
    }

    /// Gives the view the frame of the session when it has a new one.
    fn refresh(&mut self) {
        if self.shown == self.session.revision() {
            return;
        }
        self.shown = self.session.revision();
        self.view.frame = self.session.frame();
        // Someone who started an unlock and went on with other work does not
        // look at the page: the bell of the terminal says that the phone has
        // to be restarted by hand.
        if let Tell::Start(_) = self.told.next(self.view.frame.attention.as_ref()) {
            let _ = io::stdout()
                .write_all(b"\x07")
                .and_then(|()| io::stdout().flush());
        }
    }

    /// Takes a key, and carries out what it asks for.
    fn key(&mut self, key: KeyEvent) {
        match self.view.key(key) {
            // While an operation writes to the phone the program stays until
            // that has ended; the same key takes the wish back.
            Some(Sent::Quit) => self.view.closing = !(self.view.closing && self.session.is_busy()),
            Some(Sent::Act(action, value)) => {
                for effect in self.session.act(action, value) {
                    self.carry_out(effect);
                }
                self.refresh();
            }
            None => {}
        }
    }

    fn carry_out(&mut self, effect: Effect) {
        match effect {
            Effect::OpenUrl { url } => {
                // Often there is no browser where a terminal is, so the link is shown too.
                let _ = open(&url);
                self.view.notice = Some(url);
            }
            Effect::Copy { text } => {
                // The terminal is asked to take the text (OSC 52), which also
                // works when the program runs on another computer.
                let text = base64::engine::general_purpose::STANDARD.encode(text);
                let mut out = io::stdout();
                let sent = write!(out, "\x1b]52;c;{text}\x07").and_then(|()| out.flush());
                self.view.notice = Some(
                    match sent {
                        Ok(()) => "Given to the clipboard, if this terminal lets programs set it.",
                        Err(_) => "The text could not be given to the terminal.",
                    }
                    .to_owned(),
                );
            }
            Effect::PickFile { dialog, then } => self.view.ask(dialog, then),
            // This program runs the session itself and does not offer to
            // restart it with other rights.
            Effect::UseAdministratorRights => {}
            Effect::Quit => self.view.closing = true,
        }
    }

    /// Draws and takes keys until the user ends the program.
    fn run(&mut self, terminal: &mut ratatui::DefaultTerminal) -> io::Result<()> {
        while !self.view.closing || self.session.is_busy() {
            terminal.draw(|f| self.view.draw(f))?;
            if event::poll(TICK)? {
                match event::read()? {
                    // Windows also tells when a key goes up.
                    Event::Key(key) if key.kind != KeyEventKind::Release => self.key(key),
                    Event::Paste(text) => {
                        if let Some(prompt) = &mut self.view.prompt {
                            let typed = text.chars().filter(|character| !character.is_control());
                            prompt.text.extend(typed);
                        }
                    }
                    _ => {}
                }
            }
            self.session.poll();
            self.refresh();
            self.view.ticks += 1;
        }
        Ok(())
    }
}

/// Runs the session that `options` ask for on the terminal, until the user
/// ends the program.
pub fn run(options: Options) -> ExitCode {
    let session = Session::start(options, || {});
    let mut terminal = match ratatui::try_init() {
        Ok(terminal) => terminal,
        Err(error) => {
            eprintln!("wpi-tui needs a terminal: {error}");
            return ExitCode::FAILURE;
        }
    };
    // A paste comes as one event and only goes into a text that is being
    // typed: a pasted line break must not be Enter on a button.
    let _ = execute!(io::stdout(), EnableBracketedPaste);
    let mut shell = Shell::new(session);
    let result = shell.run(&mut terminal);
    let _ = execute!(io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    // An operation that still runs is waited for: the phone is not left half
    // written.
    if shell.session.is_busy() {
        eprintln!("Waiting for the operation on the phone to end.");
    }
    shell.session.finish();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use unicode_width::UnicodeWidthStr;
    use wpi_app::demo::scenes;

    use super::*;

    /// What a view shows on a terminal of this size.
    fn screen(view: &mut View, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a terminal");
        terminal.draw(|f| view.draw(f)).expect("it draws");
        terminal.backend().to_string()
    }

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn every_scene_draws_and_every_target_can_be_reached() {
        for scene in scenes::all() {
            let frame = ui::frame(&scene.state);
            let mut view = View::new(frame.clone());
            for (width, height) in [(1, 1), (30, 8), (120, 40)] {
                screen(&mut view, width, height);
            }
            let shown = screen(&mut view, 80, 24);
            if dialog(&frame).is_none() {
                assert!(
                    shown.contains(&frame.page.title),
                    "{}: no title",
                    scene.name
                );
            }
            for _ in 0..view.targets.len() {
                view.key(press(KeyCode::Down));
                if view.targets[view.at].what == What::Fold {
                    view.key(press(KeyCode::Enter));
                }
                screen(&mut view, 80, 24);
                let target = &view.targets[view.at];
                // What Enter does nothing on says why at the bottom.
                assert!(target.what != What::Nothing || target.hint.is_some());
                let first = view.scroll[target.pane];
                assert!(
                    (first..first + view.rows[target.pane]).contains(&target.line),
                    "{}: {} is not on the screen",
                    scene.name,
                    target.key
                );
            }
        }
    }

    #[test]
    fn the_keys_work_a_session() {
        let mut shell = Shell::new(Session::start(Options::demo(false), || {}));
        assert!(screen(&mut shell.view, 80, 24).contains("Disclaimer and warning!"));
        // Enter is on Continue.
        shell.key(press(KeyCode::Enter));
        assert!(!screen(&mut shell.view, 80, 24).contains("Disclaimer"));

        // To the page that looks for firmware, and a text into its first field.
        let find = |shell: &Shell, wanted: &dyn Fn(&Target) -> bool| {
            shell
                .view
                .targets
                .iter()
                .position(wanted)
                .expect("the target is there")
        };
        let page = find(&shell, &|target| target.key.ends_with("/download"));
        shell.view.focus_on(page);
        shell.key(press(KeyCode::Enter));
        assert!(screen(&mut shell.view, 80, 24).contains("┌Get firmware"));
        let field = find(&shell, &|target| matches!(target.what, What::Edit { .. }));
        shell.view.focus_on(field);
        shell.key(press(KeyCode::Enter));
        for character in "RM-976".chars() {
            shell.key(press(KeyCode::Char(character)));
        }
        assert!(screen(&mut shell.view, 80, 24).contains("> RM-976_"));
        // On Windows AltGr comes as Ctrl and Alt. Many layouts need it for this.
        let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        shell.key(KeyEvent::new(KeyCode::Char('\\'), alt_gr));
        assert!(screen(&mut shell.view, 80, 24).contains("> RM-976\\_"));
        shell.key(press(KeyCode::Backspace));
        shell.key(press(KeyCode::Enter));
        assert!(screen(&mut shell.view, 80, 24).contains("[RM-976"));

        shell.key(press(KeyCode::Char('q')));
        assert!(shell.view.closing);
        shell.session.finish();
    }

    #[test]
    fn a_dialog_starts_on_an_answer_that_changes_nothing() {
        let mut view = View::new(ui::frame(&scenes::named("flash-confirm").expect("a scene")));
        screen(&mut view, 80, 24);
        assert!(view.targets[view.at].key.ends_with("/cancel"));
        assert_eq!(
            view.key(press(KeyCode::Esc)),
            Some(Sent::Act(
                view.frame
                    .overlay
                    .as_ref()
                    .and_then(|o| o.close.clone())
                    .expect("it closes"),
                None
            ))
        );
    }

    #[test]
    fn wrapped_lines_fit_and_lose_nothing() {
        let text =
            "A path such as C:\\Firmware\\RM976_3058.50000.1425.0005.ffu is longer than a line.";
        for width in 1..40 {
            let mut all = String::new();
            for line in wrap(&[(text.to_owned(), PLAIN)], width).0 {
                let line: String = line.iter().map(|span| span.content.as_ref()).collect();
                assert!(
                    line.trim_end().width() <= width,
                    "{line:?} is wider than {width}"
                );
                all += &line;
            }
            assert_eq!(all, text);
        }
    }

    #[test]
    fn a_path_is_completed_as_far_as_the_files_agree() {
        let here = env!("CARGO_MANIFEST_DIR");
        let end = std::path::MAIN_SEPARATOR;
        assert_eq!(
            complete(&format!("{here}/Cargo.t")),
            format!("{here}/Cargo.toml")
        );
        assert_eq!(complete(&format!("{here}/sr")), format!("{here}/src{end}"));
        assert_eq!(complete(&format!("{here}/src/")), format!("{here}/src/"));
        assert_eq!(complete(&format!("{here}/none")), format!("{here}/none"));
    }
}
