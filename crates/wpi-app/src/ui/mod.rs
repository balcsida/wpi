//! The screen as data.
//!
//! A [`Frame`] is everything a front end shows at one moment: the header,
//! the navigation, the page with its cards, the overlay and the log.
//! [`frame`] builds it from the [`AppState`](crate::model::AppState). A front
//! end draws it and knows nothing about the pages: every text in it is
//! final, and there are no sizes or colours in it, only roles and tones.
//!
//! # What a front end has to know
//!
//! - **Ids.** Every card, item, row, navigation entry and overlay has an
//!   `id`: a short text that stays the same while the thing is the same
//!   thing, and that is unique within its parent. Update a control in place
//!   when its id is still there, make one when the id is new, and remove
//!   one when the id is gone.
//! - **Actions.** Everything the user can do carries an [`Action`]. A front
//!   end does not look into it: it gives it back unchanged to
//!   [`Session::act`](crate::Session::act), together with the [`Value`] the
//!   user entered when the control has one: a [`Field`] sends
//!   [`Value::Text`], a [`Check`] sends [`Value::Flag`] with the new state,
//!   a [`Choice`] sends [`Value::Index`] with the option that was chosen. A
//!   button sends no value.
//! - **Effects.** What the answer to an action asks of the front end is an
//!   [`Effect`]: open a web page, show a file dialog and send the chosen
//!   path with the action that comes with it ([`Value::Path`]), copy a text
//!   to the clipboard, or close the program. There are no others.
//! - **Texts in fields.** The text of a [`Field`] lives in the program. A
//!   front end sends every change, and takes the text of a frame only when
//!   the frame is not older than what it sent last (the backend numbers
//!   frames for that), so that the cursor does not jump while the user
//!   types.
//!
//! The kinds of [`Item`], [`OverlayKind`], [`Action`] and [`Effect`] are the
//! whole vocabulary. The lines that `wpi-backend` speaks are described with
//! that program.

mod build;
mod pages;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use crate::model::Severity;
use crate::model::{AssistantCommand, Command, FileChoice, LumiadbCommand, PageCommand, UiMode};

pub use build::frame;

/// Everything a front end shows at one moment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    /// The name of the program, for the header and the window.
    pub title: String,
    /// The phone that is worked with, in one line.
    pub phone_line: PhoneLine,
    /// Short marks next to the title, such as the one of the demo.
    pub badges: Vec<Badge>,
    /// The switch between Simple and Advanced.
    pub mode: Choice,
    /// The pages, in groups.
    pub navigation: Vec<NavGroup>,
    /// What is shown above every page while it holds: that the USB devices
    /// cannot be listed, and the choice between several phones.
    pub status: Vec<Item>,
    /// The page that is chosen.
    pub page: Page,
    /// What lies over the page, if anything.
    pub overlay: Option<Overlay>,
    /// The log.
    pub log: Log,
    /// What the user has to do now, away from the program, while an
    /// operation waits for it: to restart the phone by hand.
    #[serde(default)]
    pub attention: Option<Attention>,
}

/// Something the user has to do now, away from the program. The page says
/// it as well. A front end also tells the user outside its window, once for
/// each number: with a notification of the system, and by asking for
/// attention for its window (the button in the taskbar flashes, the icon in
/// the Dock jumps).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attention {
    /// A new number for each time the user is asked.
    pub serial: u64,
    /// What to do, in a few words: the heading of the notification.
    pub title: String,
    /// How, and why.
    pub text: String,
}

impl Attention {
    /// The longest first sentence that is taken as the heading.
    const TITLE_LIMIT: usize = 48;

    /// A request with the words the page shows: a short first sentence is
    /// the heading (`Restart the phone now.`), anything else gets a
    /// general one.
    pub fn of(serial: u64, said: &str) -> Self {
        let (title, text) = match said.split_once(". ") {
            Some((first, rest)) if first.chars().count() <= Self::TITLE_LIMIT => (first, rest),
            _ => ("Windows Phone Internals waits for you", said),
        };
        Attention {
            serial,
            title: title.to_owned(),
            text: text.to_owned(),
        }
    }
}

/// What a front end does about [`Frame::attention`] when it has a new frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tell<'a> {
    /// A request the user was not told about yet: notify, and ask for
    /// attention for the window.
    Start(&'a Attention),
    /// The request is over: take the notification away again.
    Stop,
    /// Nothing changed.
    Keep,
}

/// Which request a front end told the user about, so that each one is told
/// once and taken away once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Told {
    serial: u64,
    asking: bool,
}

impl Told {
    /// What to do for the frame that is shown now.
    pub fn next<'a>(&mut self, attention: Option<&'a Attention>) -> Tell<'a> {
        match attention {
            Some(attention) if attention.serial != self.serial => {
                self.serial = attention.serial;
                self.asking = true;
                Tell::Start(attention)
            }
            None if std::mem::take(&mut self.asking) => Tell::Stop,
            _ => Tell::Keep,
        }
    }

    /// Whether a request is told at the moment.
    pub fn asking(&self) -> bool {
        self.asking
    }
}

/// The phone that is worked with, in one line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneLine {
    /// Such as `Lumia in Flash mode`, or that no phone is connected.
    pub text: String,
    /// More about the phone, for a tooltip.
    pub detail: Option<String>,
    /// Whether an operation runs: a front end shows that it is busy.
    pub busy: bool,
}

/// A short mark next to the title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Badge {
    /// Unique among the badges.
    pub id: String,
    /// The text.
    pub text: String,
    /// How it is drawn.
    pub tone: Tone,
}

/// A group of pages in the navigation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NavGroup {
    /// Unique among the groups.
    pub id: String,
    /// The heading, when the group has one.
    pub title: Option<String>,
    /// The pages.
    pub items: Vec<NavItem>,
}

/// A page in the navigation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NavItem {
    /// Unique within the group.
    pub id: String,
    /// The name of the page.
    pub title: String,
    /// Whether this page is shown now.
    pub selected: bool,
    /// Goes to the page.
    pub action: Action,
}

/// A page: its cards, from top to bottom.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page {
    /// Which page it is. The same for the same page in both modes.
    pub id: String,
    /// The name of the page.
    pub title: String,
    /// The cards.
    pub cards: Vec<Card>,
}

/// A card: a framed part of a page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Card {
    /// Unique within the page.
    pub id: String,
    /// The heading, when the card has one.
    pub title: Option<String>,
    /// What the card holds, from top to bottom.
    pub items: Vec<Item>,
}

/// How much a text or a value stands out, and in which way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    /// Like the text around it.
    #[default]
    Plain,
    /// Good news: something is there, open or done. Green in most themes.
    Good,
    /// Bad news: something failed or is locked. Red in most themes.
    Bad,
    /// Something to read before going on. Yellow or orange in most themes.
    Warning,
    /// Less important than the text around it.
    Muted,
}

/// What a text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextRole {
    /// A paragraph.
    #[default]
    Body,
    /// A paragraph that stands out, or the heading of a few lines.
    Strong,
    /// The headline of a result.
    Heading,
    /// A second title within a card, drawn like the title of a card.
    Title,
    /// An explanation that matters less.
    Hint,
    /// A path, a hash or another text in a fixed-width font.
    Monospace,
}

/// A term of the glossary with what it means, for a "?" next to a text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Term {
    /// The term.
    pub name: String,
    /// What it means, in a sentence or two.
    pub explanation: String,
}

/// A text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Text {
    /// Unique within the parent.
    pub id: String,
    /// The text.
    pub text: String,
    /// What it is.
    pub role: TextRole,
    /// How it stands out.
    pub tone: Tone,
    /// A term to explain next to it.
    pub help: Option<Term>,
}

/// A short label that stands out, and a text after it: `Warning: ...`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// Unique within the parent.
    pub id: String,
    /// The label, such as `Warning:`.
    pub label: String,
    /// The text.
    pub text: String,
    /// How the label stands out.
    pub tone: Tone,
}

/// How a piece of a paragraph is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanStyle {
    /// Like the text around it.
    #[default]
    Plain,
    /// Bold.
    Bold,
    /// Italic.
    Italic,
    /// In a fixed-width font.
    Mono,
}

/// A piece of a paragraph. The pieces of a paragraph follow each other and
/// wrap like one text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Span {
    /// The text.
    pub text: String,
    /// How it is written.
    pub style: SpanStyle,
    /// What a click on it does, when it is a link.
    pub link: Option<Action>,
}

/// A part of a longer text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Block {
    /// A title.
    Heading {
        /// The text.
        text: String,
    },
    /// A title of a part.
    Subheading {
        /// The text.
        text: String,
    },
    /// A paragraph.
    Para {
        /// Its pieces.
        spans: Vec<Span>,
    },
    /// A list with bullets.
    Bullets {
        /// The entries, each a paragraph.
        entries: Vec<Vec<Span>>,
    },
    /// A numbered list, counted from 1.
    Numbered {
        /// The entries, each a paragraph.
        entries: Vec<Vec<Span>>,
    },
    /// A command line, in a fixed-width font.
    Code {
        /// The text.
        text: String,
    },
}

/// A longer text: titles, paragraphs with links, and lists.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Doc {
    /// Unique within the parent.
    pub id: String,
    /// The parts, from top to bottom.
    pub blocks: Vec<Block>,
}

/// A name and its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    /// Unique within the rows.
    pub id: String,
    /// The name.
    pub label: String,
    /// The value. The user can select and copy it.
    pub value: String,
    /// How the value stands out.
    pub tone: Tone,
    /// Whether the value is written in a fixed-width font.
    pub monospace: bool,
}

/// A table of names and values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rows {
    /// Unique within the parent.
    pub id: String,
    /// The rows.
    pub rows: Vec<Row>,
}

/// A line of text that the user types. Sends [`Value::Text`] on every
/// change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// Unique within the parent.
    pub id: String,
    /// The name of the field.
    pub label: String,
    /// What the program holds as its text.
    pub text: String,
    /// An example, shown while the field is empty.
    pub placeholder: Option<String>,
    /// Whether it can be changed now.
    pub enabled: bool,
    /// What a change sends, with the whole new text.
    pub action: Action,
}

/// A box to tick. Sends [`Value::Flag`] with the new state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// Unique within the parent.
    pub id: String,
    /// The text next to the box.
    pub label: String,
    /// Whether it is ticked.
    pub checked: bool,
    /// Whether it can be changed now.
    pub enabled: bool,
    /// What a change sends.
    pub action: Action,
}

/// One of the options of a [`Choice`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoiceOption {
    /// Unique among the options.
    pub id: String,
    /// The text of the option.
    pub label: String,
    /// What the option means, for a tooltip.
    pub hint: Option<String>,
}

/// A choice of one of several. Sends [`Value::Index`] with the place of the
/// option in `options`, counted from 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    /// Unique within the parent.
    pub id: String,
    /// The name of the choice, when it has one.
    pub label: Option<String>,
    /// The options.
    pub options: Vec<ChoiceOption>,
    /// The option that is chosen now, if any.
    pub selected: Option<usize>,
    /// Whether it can be changed now.
    pub enabled: bool,
    /// What choosing an option sends.
    pub action: Action,
}

/// What a button is among the buttons around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonRole {
    /// A button like any other.
    #[default]
    Normal,
    /// The action the card or the overlay is there for.
    Main,
    /// An action that changes the phone and cannot simply be taken back.
    Danger,
    /// Drawn as a link in the text.
    Link,
}

/// A button.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Button {
    /// Unique among the buttons next to it.
    pub id: String,
    /// The text on it.
    pub label: String,
    /// What it does, for a tooltip.
    pub hint: Option<String>,
    /// Whether it can be clicked now.
    pub enabled: bool,
    /// Why it cannot, when the program can tell in a sentence.
    pub why_disabled: Option<String>,
    /// What it is among the buttons around it.
    pub role: ButtonRole,
    /// What a click sends.
    pub action: Action,
}

/// One button or a row of buttons.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Buttons {
    /// Unique within the parent.
    pub id: String,
    /// The buttons, in reading order.
    pub buttons: Vec<Button>,
}

/// A file or a folder that the user chooses: what is chosen now, and the
/// buttons that ask for another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileRow {
    /// Unique within the parent.
    pub id: String,
    /// The name of what is chosen, when the buttons do not say it.
    pub label: Option<String>,
    /// The path that is chosen now.
    pub path: Option<String>,
    /// The buttons that ask for a file or folder. Each carries an
    /// [`Action::PickFile`] with the dialog to show.
    pub buttons: Vec<Button>,
    /// Takes the choice back, where that is possible.
    pub clear: Option<Button>,
}

/// How far something is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// Unique within the parent.
    pub id: String,
    /// The part that is done, from 0 to 1. `None` while only "it runs" is
    /// known: a front end shows a spinner or a bar without an end.
    pub fraction: Option<f32>,
    /// What runs.
    pub label: Option<String>,
    /// A second line, such as the speed.
    pub detail: Option<String>,
}

/// The state of a line of a [`Checklist`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    /// It is there.
    Done,
    /// It is missing.
    Missing,
    /// It is not needed here.
    NotNeeded,
    /// It is being checked or fetched.
    Checking,
    /// It cannot be told yet.
    Unknown,
}

/// A line of a [`Checklist`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckEntry {
    /// Unique within the checklist.
    pub id: String,
    /// Its state.
    pub state: CheckState,
    /// The state in a word or two.
    pub state_label: String,
    /// Whether the task waits for it. A line that is not required only
    /// makes the work easier.
    pub required: bool,
    /// What is checked.
    pub label: String,
    /// One or two plain sentences about it.
    pub explanation: String,
    /// A term to explain next to the label.
    pub help: Option<Term>,
    /// How far a download for the line is, from 0 to 1.
    pub fraction: Option<f32>,
    /// What that download says.
    pub progress_text: Option<String>,
    /// What solves the line.
    pub buttons: Vec<Button>,
}

/// What a task needs, line by line, and what is there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Checklist {
    /// Unique within the parent.
    pub id: String,
    /// The lines.
    pub entries: Vec<CheckEntry>,
}

/// A step of an assistant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    /// Unique within the steps.
    pub id: String,
    /// Its number and name, such as `2. Confirm`.
    pub label: String,
    /// Whether the assistant is at it.
    pub current: bool,
    /// Whether it lies behind.
    pub done: bool,
}

/// The steps of an assistant, and where it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Steps {
    /// Unique within the parent.
    pub id: String,
    /// The steps, in order.
    pub steps: Vec<Step>,
}

/// A row of a [`List`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ListRow {
    /// Unique within the list.
    pub id: String,
    /// What the row holds.
    pub items: Vec<Item>,
}

/// A list of things of one kind: search results, downloads, the files of
/// the repository.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct List {
    /// Unique within the parent.
    pub id: String,
    /// The rows.
    pub rows: Vec<ListRow>,
}

/// An entry of the glossary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermItem {
    /// Unique within the parent.
    pub id: String,
    /// The term.
    pub name: String,
    /// What it means.
    pub explanation: String,
}

/// Items that are shown when the user asks for them. Whether they are open
/// is kept by the front end; they start closed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Details {
    /// Unique within the parent.
    pub id: String,
    /// The text to click.
    pub title: String,
    /// What opens.
    pub items: Vec<Item>,
}

/// One thing on a card, in a row of a list or in an overlay. No item
/// depends on the page it is on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    /// A text.
    Text(Text),
    /// A label that stands out and a text.
    Note(Note),
    /// A longer text with titles, links and lists.
    Doc(Doc),
    /// A table of names and values.
    Rows(Rows),
    /// A line of text to type.
    Field(Field),
    /// A box to tick.
    Check(Check),
    /// A choice of one of several.
    Choice(Choice),
    /// A file or folder to choose.
    File(FileRow),
    /// One button or a row of buttons.
    Buttons(Buttons),
    /// How far something is.
    Progress(Progress),
    /// What a task needs and what is there.
    Checklist(Checklist),
    /// The steps of an assistant.
    Steps(Steps),
    /// A list with rows that hold items.
    List(List),
    /// An entry of the glossary.
    Term(TermItem),
    /// Items shown when the user asks for them.
    Details(Details),
}

impl Item {
    /// The id of the item.
    pub fn id(&self) -> &str {
        match self {
            Item::Text(item) => &item.id,
            Item::Note(item) => &item.id,
            Item::Doc(item) => &item.id,
            Item::Rows(item) => &item.id,
            Item::Field(item) => &item.id,
            Item::Check(item) => &item.id,
            Item::Choice(item) => &item.id,
            Item::File(item) => &item.id,
            Item::Buttons(item) => &item.id,
            Item::Progress(item) => &item.id,
            Item::Checklist(item) => &item.id,
            Item::Steps(item) => &item.id,
            Item::List(item) => &item.id,
            Item::Term(item) => &item.id,
            Item::Details(item) => &item.id,
        }
    }
}

/// What an [`Overlay`] is, which says how it lies over the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayKind {
    /// The disclaimer. It takes the whole window; nothing else is shown.
    Disclaimer,
    /// A question before an operation. A dialog that waits for an answer.
    Confirmation,
    /// The operation that runs. It does not take the page away: the user
    /// may look at the other pages meanwhile. A front end shows it as a
    /// band above the page.
    Operation,
    /// How an operation ended. A dialog that waits until it was seen.
    Result,
}

/// What lies over the page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Overlay {
    /// Which overlay it is.
    pub id: String,
    /// What it is.
    pub kind: OverlayKind,
    /// The heading.
    pub title: Option<String>,
    /// How the heading stands out: good or bad news of a result.
    pub tone: Tone,
    /// What it says and asks, from top to bottom.
    pub items: Vec<Item>,
    /// The answers. The first is the one the keyboard lands on.
    pub buttons: Vec<Button>,
    /// What closing it without an answer sends (Escape, a click next to
    /// it). `None` when it cannot be closed that way.
    pub close: Option<Action>,
}

/// One line of the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLine {
    /// When it happened, as minutes and seconds since the start.
    pub time: String,
    /// How much it matters.
    pub severity: Severity,
    /// What happened.
    pub text: String,
}

/// The log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Log {
    /// Whether the log is shown.
    pub shown: bool,
    /// The heading of the log.
    pub title: String,
    /// Shows or hides the log. It belongs in the header, where it can be
    /// reached while the log is hidden.
    pub toggle: Button,
    /// The buttons of the log: empty it, copy it, export it.
    pub buttons: Vec<Button>,
    /// The lines, the oldest first. Empty while the log is hidden. New
    /// lines are added at the end, so a front end that shows as many lines
    /// as before only has to add the rest.
    pub lines: Vec<LogLine>,
}

/// Open, save or folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DialogMode {
    /// An existing file.
    Open,
    /// A file to write.
    Save,
    /// A folder.
    Folder,
}

/// A kind of file that a dialog lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileFilter {
    /// The name of the kind, such as `FFU image`.
    pub name: String,
    /// The extensions without a dot. `*` stands for every file.
    pub extensions: Vec<String>,
}

/// The file dialog of the system that a front end shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDialog {
    /// Open, save or folder.
    pub mode: DialogMode,
    /// The title of the dialog.
    pub title: String,
    /// The kinds of files it lists. Empty for folders and where any file
    /// may be chosen.
    pub filters: Vec<FileFilter>,
    /// The name a file to save is offered under.
    pub file_name: Option<String>,
}

/// What the user entered, sent next to an [`Action`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Value {
    /// The whole text of a [`Field`].
    Text(String),
    /// The new state of a [`Check`].
    Flag(bool),
    /// The place of the chosen option of a [`Choice`], counted from 0.
    Index(usize),
    /// The file or folder that a dialog gave.
    Path(String),
}

/// A command that waits for what the user enters: the [`Value`] that comes
/// with it completes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Input {
    /// Simple or Advanced. An index into [`UiMode::ALL`].
    Mode,
    /// The phone to work with. An index into the sockets given here.
    Phone(Vec<String>),
    /// Flash although the image or the phone look wrong. A flag.
    FlashAnyway,
    /// Whether the dump is compressed. A flag.
    DumpCompress,
    /// Whether this partition is part of the dump. A flag.
    DumpPartition(String),
    /// Whether only the needed part of an FFU file is downloaded. A flag.
    DownloadPartial,
    /// Whether how custom flashes go is shared with other users. A flag.
    ShareFlashResults,
    /// Whether the search result at this place is ticked. A flag.
    FoundFile(usize),
    /// "I have read this" of an assistant. A flag.
    AssistantRead,
    /// The product type to search for. A text.
    ProductType,
    /// The product code to search for. A text.
    ProductCode,
    /// The FFU image to flash. A path.
    FlashImage,
    /// The FFU image to dump. A path.
    DumpImage,
    /// The folder to dump to. A path.
    DumpFolder,
    /// The file for the partition table. A path.
    BackupFile,
    /// The folder for the log files of the phone. A path.
    LogsFolder,
    /// The folder to export all logs to. A path.
    ExportFolder,
    /// A file or folder that a page asks for. A path.
    File(FileChoice),
}

/// Why an [`Action`] and the [`Value`] next to it do not make a command.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValueError {
    /// The action needs a value of another kind, or there was none.
    #[error("this action needs {wanted} as its value")]
    Wrong {
        /// The kind of value that is needed, in words.
        wanted: &'static str,
    },
    /// The index names no option.
    #[error("there is no option {index}")]
    NoSuchOption {
        /// The index that was sent.
        index: usize,
    },
}

impl Input {
    /// The command that the input gives with the value the user entered.
    pub fn command(&self, value: Option<&Value>) -> Result<Command, ValueError> {
        let flag = || match value {
            Some(Value::Flag(flag)) => Ok(*flag),
            _ => Err(ValueError::Wrong {
                wanted: "a flag (true or false)",
            }),
        };
        let text = || match value {
            Some(Value::Text(text)) => Ok(text.clone()),
            _ => Err(ValueError::Wrong { wanted: "a text" }),
        };
        let index = || match value {
            Some(Value::Index(index)) => Ok(*index),
            _ => Err(ValueError::Wrong { wanted: "an index" }),
        };
        let path = || match value {
            Some(Value::Path(path)) => Ok(PathBuf::from(path)),
            _ => Err(ValueError::Wrong { wanted: "a path" }),
        };
        let lumiadb = |command| Command::Page(PageCommand::Lumiadb(command));
        Ok(match self {
            Input::Mode => {
                let index = index()?;
                let mode = UiMode::ALL
                    .get(index)
                    .ok_or(ValueError::NoSuchOption { index })?;
                Command::SetMode(*mode)
            }
            Input::Phone(sockets) => {
                let index = index()?;
                let socket = sockets
                    .get(index)
                    .ok_or(ValueError::NoSuchOption { index })?;
                Command::UsePhone(socket.clone())
            }
            Input::FlashAnyway => Command::SetFlashAnyway(flag()?),
            Input::DumpCompress => Command::SetDumpCompress(flag()?),
            Input::DumpPartition(name) => Command::SetDumpPartition(name.clone(), flag()?),
            Input::DownloadPartial => lumiadb(LumiadbCommand::SetPartial(flag()?)),
            Input::ShareFlashResults => lumiadb(LumiadbCommand::SetShare(flag()?)),
            Input::FoundFile(place) => lumiadb(LumiadbCommand::Select(*place, flag()?)),
            Input::AssistantRead => Command::Assistant(AssistantCommand::SetRead(flag()?)),
            Input::ProductType => lumiadb(LumiadbCommand::SetProductType(text()?)),
            Input::ProductCode => lumiadb(LumiadbCommand::SetProductCode(text()?)),
            Input::FlashImage => Command::ChooseFlashImage(path()?),
            Input::DumpImage => Command::ChooseDumpImage(path()?),
            Input::DumpFolder => Command::ChooseDumpFolder(path()?),
            Input::BackupFile => Command::ChooseBackupFile(path()?),
            Input::LogsFolder => Command::SaveDeviceLogs(path()?),
            Input::ExportFolder => Command::ExportLogs(path()?),
            Input::File(choice) => Command::Page(choice.command(path()?)),
        })
    }
}

/// What a control does. A front end gives it back unchanged to
/// [`Session::act`](crate::Session::act), with the [`Value`] of the control
/// when it has one, and carries out the [`Effect`]s that come back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    /// A command for the program, complete as it is.
    Command {
        /// The command.
        command: Command,
    },
    /// A command that takes what the user entered as its [`Value`].
    Input {
        /// Which one.
        input: Input,
    },
    /// Open a web page in the browser.
    OpenUrl {
        /// The address.
        url: String,
    },
    /// Show a file dialog of the system. When the user chose, send `then`
    /// with the path as its value; when the user gave up, send nothing.
    PickFile {
        /// The dialog.
        dialog: FileDialog,
        /// What the path is sent with.
        then: Box<Action>,
    },
    /// Copy a text to the clipboard.
    Copy {
        /// The text.
        text: String,
    },
    /// Copy the whole log to the clipboard.
    CopyLog,
    /// Start the part of the program that talks to the phone again with
    /// administrator rights. Only a front end that said it can do that
    /// ([`Options::can_elevate`](crate::Options::can_elevate)) gets it.
    UseAdministratorRights,
    /// Close the program.
    Quit,
}

impl Action {
    /// An action that gives a command.
    pub fn command(command: Command) -> Self {
        Action::Command { command }
    }

    /// An action that takes a value.
    pub fn input(input: Input) -> Self {
        Action::Input { input }
    }

    /// The command for the program that the action and the value give.
    /// `Ok(None)` for an action that asks something of the front end
    /// instead.
    pub fn to_command(&self, value: Option<&Value>) -> Result<Option<Command>, ValueError> {
        match self {
            Action::Command { command } => Ok(Some(command.clone())),
            Action::Input { input } => input.command(value).map(Some),
            Action::OpenUrl { .. }
            | Action::PickFile { .. }
            | Action::Copy { .. }
            | Action::CopyLog
            | Action::UseAdministratorRights
            | Action::Quit => Ok(None),
        }
    }
}

/// What only a front end can do. It is the answer to an [`Action`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Effect {
    /// Open a web page in the browser.
    OpenUrl {
        /// The address.
        url: String,
    },
    /// Show a file dialog of the system. When the user chose, send `then`
    /// with the path as a [`Value::Path`]; when the user gave up, send
    /// nothing.
    PickFile {
        /// The dialog.
        dialog: FileDialog,
        /// What the path is sent with.
        then: Action,
    },
    /// Put a text on the clipboard.
    Copy {
        /// The text.
        text: String,
    },
    /// Get administrator rights: the front end asks the user for them and
    /// starts the part of the program that talks to the phone again with
    /// them. Only a front end that said it can do that gets it.
    UseAdministratorRights,
    /// Close the program. The front end ends the session with
    /// [`Session::finish`](crate::Session::finish), which waits for an
    /// operation that still runs.
    Quit,
}
