import Foundation

/// The key of the `kind` tag that every item and block carries.
private enum KindKey: String, CodingKey {
    case kind
}

/// Writes the `kind` tag into the object that the payload fills.
private func encodeKind(_ kind: String, to encoder: any Encoder) throws {
    var container = encoder.container(keyedBy: KindKey.self)
    try container.encode(kind, forKey: .kind)
}

/// One thing on a card, in a row of a list or in an overlay.
public enum Item: Sendable, Equatable, Codable {
    /// A text.
    case text(TextItem)
    /// A label that stands out and a text: `Warning: ...`.
    case note(NoteItem)
    /// A longer text with titles, links and lists.
    case doc(DocItem)
    /// A table of names and values.
    case rows(RowsItem)
    /// A line of text to type.
    case field(FieldItem)
    /// A box to tick.
    case check(CheckItem)
    /// A choice of one of several.
    case choice(ChoiceItem)
    /// A file or folder to choose.
    case file(FileItem)
    /// One button or a row of buttons.
    case buttons(ButtonsItem)
    /// How far something is.
    case progress(ProgressItem)
    /// What a task needs and what is there.
    case checklist(ChecklistItem)
    /// The steps of an assistant.
    case steps(StepsItem)
    /// A list with rows that hold items.
    case list(ListItem)
    /// An entry of the glossary.
    case term(TermItem)
    /// Items shown when the user asks for them.
    case details(DetailsItem)
    /// An item of a kind this version does not know.
    case unknown(UnknownItem)

    /// The id of the item, unique within its parent.
    public var id: String {
        switch self {
        case .text(let item): return item.id
        case .note(let item): return item.id
        case .doc(let item): return item.id
        case .rows(let item): return item.id
        case .field(let item): return item.id
        case .check(let item): return item.id
        case .choice(let item): return item.id
        case .file(let item): return item.id
        case .buttons(let item): return item.id
        case .progress(let item): return item.id
        case .checklist(let item): return item.id
        case .steps(let item): return item.id
        case .list(let item): return item.id
        case .term(let item): return item.id
        case .details(let item): return item.id
        case .unknown(let item): return item.id
        }
    }

    /// The `kind` of the item, as the JSON names it.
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
        case .unknown(let item): return item.kind
        }
    }

    public init(from decoder: any Decoder) throws {
        let kind = try decoder.container(keyedBy: KindKey.self).decode(String.self, forKey: .kind)
        switch kind {
        case "text": self = .text(try TextItem(from: decoder))
        case "note": self = .note(try NoteItem(from: decoder))
        case "doc": self = .doc(try DocItem(from: decoder))
        case "rows": self = .rows(try RowsItem(from: decoder))
        case "field": self = .field(try FieldItem(from: decoder))
        case "check": self = .check(try CheckItem(from: decoder))
        case "choice": self = .choice(try ChoiceItem(from: decoder))
        case "file": self = .file(try FileItem(from: decoder))
        case "buttons": self = .buttons(try ButtonsItem(from: decoder))
        case "progress": self = .progress(try ProgressItem(from: decoder))
        case "checklist": self = .checklist(try ChecklistItem(from: decoder))
        case "steps": self = .steps(try StepsItem(from: decoder))
        case "list": self = .list(try ListItem(from: decoder))
        case "term": self = .term(try TermItem(from: decoder))
        case "details": self = .details(try DetailsItem(from: decoder))
        default: self = .unknown(try UnknownItem(kind: kind, decoder: decoder))
        }
    }

    public func encode(to encoder: any Encoder) throws {
        switch self {
        case .text(let item): try item.encode(to: encoder)
        case .note(let item): try item.encode(to: encoder)
        case .doc(let item): try item.encode(to: encoder)
        case .rows(let item): try item.encode(to: encoder)
        case .field(let item): try item.encode(to: encoder)
        case .check(let item): try item.encode(to: encoder)
        case .choice(let item): try item.encode(to: encoder)
        case .file(let item): try item.encode(to: encoder)
        case .buttons(let item): try item.encode(to: encoder)
        case .progress(let item): try item.encode(to: encoder)
        case .checklist(let item): try item.encode(to: encoder)
        case .steps(let item): try item.encode(to: encoder)
        case .list(let item): try item.encode(to: encoder)
        case .term(let item): try item.encode(to: encoder)
        case .details(let item): try item.encode(to: encoder)
        case .unknown(let item): try item.json.encode(to: encoder)
        }
        if case .unknown = self {
            return
        }
        try encodeKind(kind, to: encoder)
    }
}

/// An item of a kind this version does not know, kept as JSON.
public struct UnknownItem: Sendable, Equatable {
    /// The kind the backend named.
    public var kind: String
    /// The id, or an empty text when it has none.
    public var id: String
    /// The whole item.
    public var json: JSONValue

    init(kind: String, decoder: any Decoder) throws {
        self.kind = kind
        json = try JSONValue(from: decoder)
        id = json["id"]?.string ?? ""
    }
}

/// A text.
public struct TextItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The text.
    public var text: String
    /// What it is.
    public var role: TextRole
    /// How it stands out.
    public var tone: Tone
    /// A term to explain next to it.
    public var help: Term?

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encode(text, forKey: .text)
        try container.encode(role, forKey: .role)
        try container.encode(tone, forKey: .tone)
        try container.encode(help, forKey: .help)
    }
}

/// A short label that stands out, and a text after it.
public struct NoteItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The label, such as `Warning:`.
    public var label: String
    /// The text.
    public var text: String
    /// How the label stands out.
    public var tone: Tone
}

/// A piece of a paragraph. The pieces follow each other and wrap as one.
public struct Span: Sendable, Equatable, Codable {
    /// The text.
    public var text: String
    /// How it is written.
    public var style: SpanStyle
    /// What a click on it does, when it is a link.
    public var link: FrameAction?

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(text, forKey: .text)
        try container.encode(style, forKey: .style)
        try container.encode(link, forKey: .link)
    }
}

/// A part of a longer text.
public enum DocBlock: Sendable, Equatable, Codable {
    /// A title.
    case heading(String)
    /// A title of a part.
    case subheading(String)
    /// A paragraph.
    case para([Span])
    /// A list with bullets; each entry is a paragraph.
    case bullets([[Span]])
    /// A numbered list, counted from 1.
    case numbered([[Span]])
    /// A command line, in a fixed-width font.
    case code(String)
    /// A block of a kind this version does not know.
    case unknown(kind: String, json: JSONValue)

    private enum CodingKeys: String, CodingKey {
        case kind, text, spans, entries
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try container.decode(String.self, forKey: .kind)
        switch kind {
        case "heading": self = .heading(try container.decode(String.self, forKey: .text))
        case "subheading": self = .subheading(try container.decode(String.self, forKey: .text))
        case "para": self = .para(try container.decode([Span].self, forKey: .spans))
        case "bullets": self = .bullets(try container.decode([[Span]].self, forKey: .entries))
        case "numbered": self = .numbered(try container.decode([[Span]].self, forKey: .entries))
        case "code": self = .code(try container.decode(String.self, forKey: .text))
        default: self = .unknown(kind: kind, json: try JSONValue(from: decoder))
        }
    }

    public func encode(to encoder: any Encoder) throws {
        if case .unknown(_, let json) = self {
            try json.encode(to: encoder)
            return
        }
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .heading(let text):
            try container.encode("heading", forKey: .kind)
            try container.encode(text, forKey: .text)
        case .subheading(let text):
            try container.encode("subheading", forKey: .kind)
            try container.encode(text, forKey: .text)
        case .para(let spans):
            try container.encode("para", forKey: .kind)
            try container.encode(spans, forKey: .spans)
        case .bullets(let entries):
            try container.encode("bullets", forKey: .kind)
            try container.encode(entries, forKey: .entries)
        case .numbered(let entries):
            try container.encode("numbered", forKey: .kind)
            try container.encode(entries, forKey: .entries)
        case .code(let text):
            try container.encode("code", forKey: .kind)
            try container.encode(text, forKey: .text)
        case .unknown:
            break
        }
    }
}

/// A longer text: titles, paragraphs with links, and lists.
public struct DocItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The parts, from top to bottom.
    public var blocks: [DocBlock]
}

/// A name and its value.
public struct ValueRow: Sendable, Equatable, Codable {
    /// Unique within the rows.
    public var id: String
    /// The name.
    public var label: String
    /// The value. The user can select and copy it.
    public var value: String
    /// How the value stands out.
    public var tone: Tone
    /// Whether the value is written in a fixed-width font.
    public var monospace: Bool
}

/// A table of names and values.
public struct RowsItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The rows.
    public var rows: [ValueRow]
}

/// A line of text that the user types. Sends the whole text on each change.
public struct FieldItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The name of the field.
    public var label: String
    /// What the backend holds as its text.
    public var text: String
    /// An example, shown while the field is empty.
    public var placeholder: String?
    /// Whether it can be changed now.
    public var enabled: Bool
    /// What a change sends, with the whole new text.
    public var action: FrameAction

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encode(label, forKey: .label)
        try container.encode(text, forKey: .text)
        try container.encode(placeholder, forKey: .placeholder)
        try container.encode(enabled, forKey: .enabled)
        try container.encode(action, forKey: .action)
    }
}

/// A box to tick. Sends the new state.
public struct CheckItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The text next to the box.
    public var label: String
    /// Whether it is ticked.
    public var checked: Bool
    /// Whether it can be changed now.
    public var enabled: Bool
    /// What a change sends.
    public var action: FrameAction
}

/// One of the options of a choice.
public struct ChoiceOption: Sendable, Equatable, Codable {
    /// Unique among the options.
    public var id: String
    /// The text of the option.
    public var label: String
    /// What the option means, for a tooltip.
    public var hint: String?

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encode(label, forKey: .label)
        try container.encode(hint, forKey: .hint)
    }
}

/// A choice of one of several. Sends the index of the chosen option.
public struct ChoiceItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The name of the choice, when it has one.
    public var label: String?
    /// The options.
    public var options: [ChoiceOption]
    /// The option that is chosen now, if any.
    public var selected: Int?
    /// Whether it can be changed now.
    public var enabled: Bool
    /// What choosing an option sends.
    public var action: FrameAction

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encode(label, forKey: .label)
        try container.encode(options, forKey: .options)
        try container.encode(selected, forKey: .selected)
        try container.encode(enabled, forKey: .enabled)
        try container.encode(action, forKey: .action)
    }
}

/// A button. Named apart from `SwiftUI.Button`, which the app also sees.
public struct ActionButton: Sendable, Equatable, Codable {
    /// Unique among the buttons next to it.
    public var id: String
    /// The text on it.
    public var label: String
    /// What it does, for a tooltip.
    public var hint: String?
    /// Whether it can be clicked now.
    public var enabled: Bool
    /// Why it cannot, when the program can tell in a sentence.
    public var whyDisabled: String?
    /// What it is among the buttons around it.
    public var role: FrameButtonRole
    /// What a click sends.
    public var action: FrameAction

    private enum CodingKeys: String, CodingKey {
        case id, label, hint, enabled, role, action
        case whyDisabled = "why_disabled"
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encode(label, forKey: .label)
        try container.encode(hint, forKey: .hint)
        try container.encode(enabled, forKey: .enabled)
        try container.encode(whyDisabled, forKey: .whyDisabled)
        try container.encode(role, forKey: .role)
        try container.encode(action, forKey: .action)
    }
}

/// One button or a row of buttons.
public struct ButtonsItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The buttons, in reading order.
    public var buttons: [ActionButton]
}

/// A file or a folder that the user chooses.
public struct FileItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The name of what is chosen, when the buttons do not say it.
    public var label: String?
    /// The path that is chosen now.
    public var path: String?
    /// The buttons that ask for a file or folder.
    public var buttons: [ActionButton]
    /// Takes the choice back, where that is possible.
    public var clear: ActionButton?

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encode(label, forKey: .label)
        try container.encode(path, forKey: .path)
        try container.encode(buttons, forKey: .buttons)
        try container.encode(clear, forKey: .clear)
    }
}

/// How far something is.
public struct ProgressItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The part that is done, from 0 to 1; `nil` while only "it runs" is
    /// known.
    public var fraction: Double?
    /// What runs.
    public var label: String?
    /// A second line, such as the speed.
    public var detail: String?

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encode(fraction, forKey: .fraction)
        try container.encode(label, forKey: .label)
        try container.encode(detail, forKey: .detail)
    }
}

/// A line of a checklist.
public struct CheckEntry: Sendable, Equatable, Codable {
    /// Unique within the checklist.
    public var id: String
    /// Its state.
    public var state: CheckState
    /// The state in a word or two.
    public var stateLabel: String
    /// Whether the task waits for it.
    public var required: Bool
    /// What is checked.
    public var label: String
    /// One or two plain sentences about it.
    public var explanation: String
    /// A term to explain next to the label.
    public var help: Term?
    /// How far a download for the line is, from 0 to 1.
    public var fraction: Double?
    /// What that download says.
    public var progressText: String?
    /// What solves the line.
    public var buttons: [ActionButton]

    private enum CodingKeys: String, CodingKey {
        case id, state, required, label, explanation, help, fraction, buttons
        case stateLabel = "state_label"
        case progressText = "progress_text"
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encode(state, forKey: .state)
        try container.encode(stateLabel, forKey: .stateLabel)
        try container.encode(required, forKey: .required)
        try container.encode(label, forKey: .label)
        try container.encode(explanation, forKey: .explanation)
        try container.encode(help, forKey: .help)
        try container.encode(fraction, forKey: .fraction)
        try container.encode(progressText, forKey: .progressText)
        try container.encode(buttons, forKey: .buttons)
    }
}

/// What a task needs, line by line, and what is there.
public struct ChecklistItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The lines.
    public var entries: [CheckEntry]
}

/// A step of an assistant.
public struct AssistantStep: Sendable, Equatable, Codable {
    /// Unique within the steps.
    public var id: String
    /// Its number and name, such as `2. Confirm`.
    public var label: String
    /// Whether the assistant is at it.
    public var current: Bool
    /// Whether it lies behind.
    public var done: Bool
}

/// The steps of an assistant, and where it is.
public struct StepsItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The steps, in order.
    public var steps: [AssistantStep]
}

/// A row of a list.
public struct ListRow: Sendable, Equatable, Codable {
    /// Unique within the list.
    public var id: String
    /// What the row holds.
    public var items: [Item]
}

/// A list of things of one kind: search results, downloads, files.
public struct ListItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The rows.
    public var rows: [ListRow]
}

/// An entry of the glossary.
public struct TermItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The term.
    public var name: String
    /// What it means.
    public var explanation: String
}

/// Items that are shown when the user asks for them. They start closed.
public struct DetailsItem: Sendable, Equatable, Codable {
    /// Unique within the parent.
    public var id: String
    /// The text to click.
    public var title: String
    /// What opens.
    public var items: [Item]
}
