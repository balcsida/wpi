import Foundation

// What each view of the app shows, as plain values. `Presenter` makes them
// from a frame; the views only draw them and hand them back with what the
// user did. Every list has ids that come from the frame, so that SwiftUI
// keeps a control, its focus and its scroll position while the id stays.

/// A button, ready to draw.
public struct ButtonModel: Sendable, Equatable, Identifiable {
    /// Unique among the buttons next to it.
    public var id: String
    /// The text on it.
    public var label: String
    /// Whether it can be clicked now.
    public var enabled: Bool
    /// The tooltip: why it cannot be used while it cannot, what it does
    /// otherwise.
    public var tooltip: String?
    /// How it is drawn.
    public var look: ButtonLook
    /// Whether Return presses it.
    public var isDefault: Bool
    /// Whether Escape presses it.
    public var isCancel: Bool
    /// What a click sends.
    public var action: FrameAction
}

/// A term with what it means, for the "?" next to a text.
public struct TermModel: Sendable, Equatable {
    /// The term.
    public var name: String
    /// What it means.
    public var explanation: String

    public init(name: String, explanation: String) {
        self.name = name
        self.explanation = explanation
    }

    /// The text of the tooltip.
    public var tooltip: String { "\(name): \(explanation)" }
}

/// A text.
public struct TextModel: Sendable, Equatable {
    public var id: String
    /// The text.
    public var text: String
    /// Its font.
    public var font: TextFont
    /// The SF Symbol in front that shows its tone, if any.
    public var symbol: String?
    /// The colour of the symbol, or of the text when there is none.
    public var tint: Tint
    /// A term to explain next to it.
    public var help: TermModel?
}

/// A label that stands out and a text, with a symbol and maybe a tinted
/// background.
public struct NoteModel: Sendable, Equatable {
    public var id: String
    /// The label, such as `Warning:`.
    public var label: String
    /// The text.
    public var text: String
    /// The SF Symbol in front.
    public var symbol: String
    /// The colour of the symbol and the label.
    public var tint: Tint
    /// Whether the background is tinted with that colour.
    public var tinted: Bool
}

/// An entry of a list in a doc.
public struct DocEntry: Sendable, Equatable, Identifiable {
    /// The place in the list, from 0.
    public var id: Int
    /// The paragraph.
    public var text: AttributedString
}

/// A part of a doc.
public struct DocBlockModel: Sendable, Equatable, Identifiable {
    /// What the part is.
    public enum Kind: Sendable, Equatable {
        /// A title.
        case heading(String)
        /// A title of a part.
        case subheading(String)
        /// A paragraph.
        case paragraph(AttributedString)
        /// A list with bullets.
        case bullets([DocEntry])
        /// A numbered list; the number of an entry is its id plus 1.
        case numbered([DocEntry])
        /// A command line.
        case code(String)
        /// A part this version cannot show, with a sentence about it.
        case unknown(String)
    }

    /// The place among the parts. Parts have no ids of their own.
    public var id: Int
    /// What the part is.
    public var kind: Kind
}

/// A longer text.
public struct DocModel: Sendable, Equatable {
    public var id: String
    /// The parts.
    public var blocks: [DocBlockModel]
    /// The actions of the links, by the number in their address.
    public var links: [FrameAction]

    /// The action of a clicked link, or `nil` for a real web address.
    public func action(for url: URL) -> FrameAction? {
        guard let index = DocLinks.index(of: url), links.indices.contains(index) else {
            return nil
        }
        return links[index]
    }
}

/// A name and its value.
public struct RowModel: Sendable, Equatable, Identifiable {
    public var id: String
    /// The name, without a colon.
    public var label: String
    /// The value.
    public var value: String
    /// The SF Symbol in front of the value that shows its tone, if any.
    public var symbol: String?
    /// The colour of the symbol, or of the value when there is none.
    public var tint: Tint
    /// Whether the value is in a fixed-width font.
    public var monospace: Bool
}

/// A table of names and values.
public struct RowsModel: Sendable, Equatable {
    public var id: String
    /// The rows.
    public var rows: [RowModel]
}

/// A text field.
public struct FieldModel: Sendable, Equatable {
    public var id: String
    /// Where the field is in the frame, for the changes that wait for a
    /// frame.
    public var key: String
    /// The name, without a colon.
    public var label: String
    /// The text to show: what the user typed last, or the backend's text
    /// once a frame answered that.
    public var text: String
    /// An example, shown while the field is empty.
    public var placeholder: String?
    /// Whether it can be changed now.
    public var enabled: Bool
    /// What a change sends.
    public var action: FrameAction
}

/// A box to tick.
public struct CheckModel: Sendable, Equatable {
    public var id: String
    /// Where the box is in the frame.
    public var key: String
    /// The text next to it.
    public var label: String
    /// Whether it is ticked, with the user's change before the frame's.
    public var checked: Bool
    /// Whether it can be changed now.
    public var enabled: Bool
    /// What a change sends.
    public var action: FrameAction
}

/// An option of a choice.
public struct OptionModel: Sendable, Equatable, Identifiable {
    public var id: String
    /// The place among the options, which is what choosing it sends.
    public var index: Int
    /// The text.
    public var label: String
    /// What it means, for a tooltip.
    public var hint: String?
}

/// A choice of one of several.
public struct ChoiceModel: Sendable, Equatable {
    public var id: String
    /// Where the choice is in the frame.
    public var key: String
    /// The name, when it has one.
    public var label: String?
    /// The options.
    public var options: [OptionModel]
    /// The option to show as chosen, with the user's change first.
    public var selected: Int?
    /// Whether it can be changed now.
    public var enabled: Bool
    /// How it is drawn.
    public var look: ChoiceLook
    /// What choosing sends.
    public var action: FrameAction
}

/// A file or folder to choose.
public struct FileModel: Sendable, Equatable {
    public var id: String
    /// The name of what is chosen, when the buttons do not say it.
    public var label: String?
    /// The path that is chosen now.
    public var path: String?
    /// The path, or a word that says that nothing is chosen.
    public var pathText: String
    /// The buttons that ask for a file or folder.
    public var buttons: [ButtonModel]
    /// Takes the choice back.
    public var clear: ButtonModel?
}

/// A row of buttons.
public struct ButtonsModel: Sendable, Equatable {
    public var id: String
    /// The buttons, in reading order.
    public var buttons: [ButtonModel]
    /// The sentence under the row: why the main button cannot be pressed,
    /// unless a text next to it says that already.
    public var reason: String?
}

/// How far something is.
public struct ProgressModel: Sendable, Equatable {
    public var id: String
    /// From 0 to 1, or `nil` for a bar that only says that it runs.
    public var fraction: Double?
    /// The fraction in percent.
    public var percent: String?
    /// What runs.
    public var label: String?
    /// A second line.
    public var detail: String?
}

/// A line of a checklist.
public struct CheckEntryModel: Sendable, Equatable, Identifiable {
    public var id: String
    /// The SF Symbol of its state, or `nil` for a spinner.
    public var symbol: String?
    /// The colour of the symbol.
    public var tint: Tint
    /// The state in a word or two.
    public var stateLabel: String
    /// The colour of that word.
    public var stateTint: Tint
    /// What is checked.
    public var label: String
    /// One or two sentences about it.
    public var explanation: String
    /// A term to explain next to the label.
    public var help: TermModel?
    /// Whether the task waits for it.
    public var required: Bool
    /// How far its download is.
    public var progress: ProgressModel?
    /// What solves the line.
    public var buttons: [ButtonModel]
}

/// What a task needs and what is there.
public struct ChecklistModel: Sendable, Equatable {
    public var id: String
    /// The lines.
    public var entries: [CheckEntryModel]
}

/// A step of an assistant.
public struct StepModel: Sendable, Equatable, Identifiable {
    public var id: String
    /// Its number and name.
    public var label: String
    /// Whether the assistant is at it.
    public var current: Bool
    /// Whether the assistant is past it.
    public var done: Bool

    /// The number in front of the name, when the label starts with one
    /// ("1. Check" has 1).
    public var number: String? {
        guard let dot = label.firstIndex(of: "."), dot != label.startIndex else {
            return nil
        }
        let digits = label[label.startIndex..<dot]
        return digits.allSatisfy(\.isNumber) ? String(digits) : nil
    }

    /// The label without the number in front of it.
    public var name: String {
        guard number != nil, let dot = label.firstIndex(of: ".") else {
            return label
        }
        return label[label.index(after: dot)...].trimmingCharacters(in: .whitespaces)
    }
}

/// The steps of an assistant.
public struct StepsModel: Sendable, Equatable {
    public var id: String
    /// The steps, in order.
    public var steps: [StepModel]
}

/// A row of a list.
public struct ListRowModel: Sendable, Equatable, Identifiable {
    public var id: String
    /// What the row holds.
    public var items: [ItemModel]
}

/// A list of things of one kind.
public struct ListModel: Sendable, Equatable {
    public var id: String
    /// The rows.
    public var rows: [ListRowModel]
}

/// An entry of the glossary.
public struct TermEntryModel: Sendable, Equatable {
    public var id: String
    /// The term.
    public var name: String
    /// What it means.
    public var explanation: String
}

/// Items that open on request.
public struct DetailsModel: Sendable, Equatable {
    public var id: String
    /// Where it is in the frame, to remember whether it is open.
    public var key: String
    /// The text to click.
    public var title: String
    /// Whether it is open.
    public var expanded: Bool
    /// What opens.
    public var items: [ItemModel]
}

/// An item this version cannot show.
public struct UnknownModel: Sendable, Equatable {
    public var id: String
    /// The kind the backend named.
    public var kind: String
    /// A sentence about it.
    public var text: String
}

/// One thing on a card, ready to draw.
public enum ItemModel: Sendable, Equatable, Identifiable {
    case text(TextModel)
    case note(NoteModel)
    case doc(DocModel)
    case rows(RowsModel)
    case field(FieldModel)
    case check(CheckModel)
    case choice(ChoiceModel)
    case file(FileModel)
    case buttons(ButtonsModel)
    case progress(ProgressModel)
    case checklist(ChecklistModel)
    case steps(StepsModel)
    case list(ListModel)
    case term(TermEntryModel)
    case details(DetailsModel)
    case unknown(UnknownModel)

    /// The id of the item in the frame.
    public var itemID: String {
        switch self {
        case .text(let model): return model.id
        case .note(let model): return model.id
        case .doc(let model): return model.id
        case .rows(let model): return model.id
        case .field(let model): return model.id
        case .check(let model): return model.id
        case .choice(let model): return model.id
        case .file(let model): return model.id
        case .buttons(let model): return model.id
        case .progress(let model): return model.id
        case .checklist(let model): return model.id
        case .steps(let model): return model.id
        case .list(let model): return model.id
        case .term(let model): return model.id
        case .details(let model): return model.id
        case .unknown(let model): return model.id
        }
    }

    /// The kind of the item.
    public var kind: String {
        switch self {
        case .text: return "text"
        case .note: return "note"
        case .doc: return "doc"
        case .rows: return "rows"
        case .field: return "field"
        case .check: return "check"
        case .choice: return "choice"
        case .file: return "file"
        case .buttons: return "buttons"
        case .progress: return "progress"
        case .checklist: return "checklist"
        case .steps: return "steps"
        case .list: return "list"
        case .term: return "term"
        case .details: return "details"
        case .unknown(let model): return "unknown:" + model.kind
        }
    }

    /// The id for SwiftUI: the kind and the id, so that an item whose kind
    /// changes is made anew.
    public var id: String { kind + "/" + itemID }

    /// The buttons of this item itself, not of the items inside it.
    public var ownButtons: [ButtonModel] {
        switch self {
        case .buttons(let row):
            return row.buttons
        case .file(let file):
            return file.buttons + (file.clear.map { [$0] } ?? [])
        case .checklist(let list):
            return list.entries.flatMap(\.buttons)
        default:
            return []
        }
    }

    /// This item and every item inside it, depth first.
    public var flattened: [ItemModel] {
        var all: [ItemModel] = [self]
        switch self {
        case .list(let list):
            for row in list.rows {
                all.append(contentsOf: row.items.flatMap(\.flattened))
            }
        case .details(let details):
            all.append(contentsOf: details.items.flatMap(\.flattened))
        default:
            break
        }
        return all
    }
}

/// A card: a framed part of a page.
public struct CardModel: Sendable, Equatable, Identifiable {
    public var id: String
    /// The heading, when the card has one.
    public var title: String?
    /// What the card holds.
    public var items: [ItemModel]
}

/// A page.
public struct PageModel: Sendable, Equatable {
    /// Which page it is.
    public var id: String
    /// Its name, for the window title.
    public var title: String
    /// The cards.
    public var cards: [CardModel]

    /// How many main buttons the page has. More than one says nothing
    /// about what to do next, so the app then draws them like the others.
    public var mainButtonCount: Int {
        cards.flatMap(\.items).flatMap(\.flattened).flatMap(\.ownButtons).filter { $0.look == .prominent }.count
    }
}

/// A page in the sidebar.
public struct SidebarItem: Sendable, Equatable, Identifiable {
    /// The group and the page, unique in the whole sidebar.
    public var id: String
    /// The id of the page entry in the frame.
    public var pageID: String
    /// Its name.
    public var title: String
    /// Its SF Symbol.
    public var symbol: String
    /// The number of its Command-key shortcut, 1 to 9, if it has one.
    public var shortcut: Int?
    /// What choosing it sends.
    public var action: FrameAction
}

/// A group of pages in the sidebar.
public struct SidebarSection: Sendable, Equatable, Identifiable {
    public var id: String
    /// The heading, when the group has one.
    public var title: String?
    /// The pages.
    public var items: [SidebarItem]
}

/// The switch between Simple and Advanced.
public struct ModeModel: Sendable, Equatable {
    /// The options.
    public var options: [OptionModel]
    /// The option to show as chosen, with the user's change first.
    public var selected: Int?
    /// Whether it can be changed now.
    public var enabled: Bool
    /// The tooltip: what the options mean.
    public var help: String
    /// What choosing sends.
    public var action: FrameAction
}

/// A short mark in the toolbar.
public struct BadgeModel: Sendable, Equatable, Identifiable {
    public var id: String
    /// The text.
    public var text: String
    /// Its colour.
    public var tint: Tint
    /// An SF Symbol in front, if any.
    public var symbol: String?
    /// A tooltip, if any.
    public var help: String?
}

/// How an overlay lies over the window.
public enum OverlayPlacement: String, Sendable, Equatable {
    /// Instead of everything else: the disclaimer.
    case fullWindow
    /// A modal sheet: a confirmation or a result.
    case sheet
    /// A band above the page, which stays usable: the running operation.
    case band
}

/// An overlay, ready to draw.
public struct OverlayModel: Sendable, Equatable, Identifiable {
    /// The kind and the id: another overlay is another sheet.
    public var id: String
    /// The id in the frame.
    public var overlayID: String
    /// What it is.
    public var kind: OverlayKind
    /// How it lies over the window.
    public var placement: OverlayPlacement
    /// The heading.
    public var title: String?
    /// An SF Symbol next to the heading, for good or bad news.
    public var titleSymbol: String?
    /// The colour of that symbol.
    public var titleTint: Tint
    /// What it says and asks.
    public var items: [ItemModel]
    /// The answers, in the order to draw them. In a sheet the first answer
    /// of the frame is at the trailing end, as on every Mac dialog.
    public var buttons: [ButtonModel]
    /// What Escape or closing sends, if it can be closed so.
    public var close: FrameAction?

    /// Whether it asks before something that changes the phone: a
    /// confirmation with a dangerous answer.
    public var asksForDanger: Bool {
        kind == .confirmation && buttons.contains { $0.look == .destructive }
    }
}

/// A line of the log.
public struct LogLineModel: Sendable, Equatable, Identifiable {
    /// The place in the log.
    public var id: Int
    /// When it happened.
    public var time: String
    /// What happened.
    public var text: String
    /// An SF Symbol for a warning or an error.
    public var symbol: String?
    /// The colour of the line.
    public var tint: Tint
}

/// The log pane.
public struct LogModel: Sendable, Equatable {
    /// Whether it is shown.
    public var shown: Bool
    /// Its heading.
    public var title: String
    /// Shows or hides it.
    public var toggle: ButtonModel
    /// Its buttons: empty it, copy it.
    public var buttons: [ButtonModel]
    /// The lines, the oldest first.
    public var lines: [LogLineModel]
}

/// Everything the window shows.
public struct WindowModel: Sendable, Equatable {
    /// The window title: the name of the page.
    public var title: String
    /// The name of the program.
    public var appTitle: String
    /// The window subtitle: the phone line.
    public var subtitle: String
    /// More about the phone, for a tooltip.
    public var phoneDetail: String?
    /// Whether an operation runs.
    public var busy: Bool
    /// The marks in the toolbar.
    public var badges: [BadgeModel]
    /// The switch between Simple and Advanced.
    public var mode: ModeModel
    /// The pages.
    public var sidebar: [SidebarSection]
    /// The id of the page entry to show as chosen.
    public var selection: String?
    /// What is shown above every page.
    public var status: [ItemModel]
    /// The page.
    public var page: PageModel
    /// The disclaimer, which takes the whole window.
    public var disclaimer: OverlayModel?
    /// A modal sheet.
    public var sheet: OverlayModel?
    /// The band of the running operation.
    public var band: OverlayModel?
    /// The log.
    public var log: LogModel

    /// Every page in the sidebar, in order.
    public var sidebarItems: [SidebarItem] {
        sidebar.flatMap(\.items)
    }

    /// The sidebar entry of a page, by the id the frame gives it.
    public func sidebarItem(page id: String) -> SidebarItem? {
        sidebarItems.first { $0.pageID == id }
    }

    /// Every item of the page, the status and the overlays, depth first.
    public var allItems: [ItemModel] {
        var roots = status
        roots.append(contentsOf: page.cards.flatMap(\.items))
        for overlay in [disclaimer, sheet, band] {
            roots.append(contentsOf: overlay?.items ?? [])
        }
        return roots.flatMap(\.flattened)
    }

    /// The card of the page with this id.
    public func card(_ id: String) -> CardModel? {
        page.cards.first { $0.id == id }
    }
}
