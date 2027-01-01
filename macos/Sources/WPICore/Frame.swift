import Foundation

// The types of a frame: everything the window shows at one moment.
//
// The JSON names are those of `wpi_app::ui`. Every field is present in the
// JSON, `null` for none, so the types encode `nil` as `null` instead of
// leaving the key out: a frame encodes back to the JSON it came from.

/// Everything the window shows at one moment.
public struct Frame: Sendable, Equatable, Codable {
    /// The name of the program.
    public var title: String
    /// The phone that is worked with, in one line.
    public var phoneLine: PhoneLine
    /// Short marks next to the title, such as the one of the demo.
    public var badges: [Badge]
    /// The switch between Simple and Advanced.
    public var mode: ChoiceItem
    /// The pages, in groups.
    public var navigation: [NavGroup]
    /// What is shown above every page while it holds.
    public var status: [Item]
    /// The page that is chosen.
    public var page: Page
    /// What lies over the page, if anything.
    public var overlay: Overlay?
    /// The log.
    public var log: Log
    /// What the user has to do now, away from the app, while an operation
    /// waits for it: to restart the phone by hand.
    public var attention: Attention?

    private enum CodingKeys: String, CodingKey {
        case title, badges, mode, navigation, status, page, overlay, log, attention
        case phoneLine = "phone_line"
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(title, forKey: .title)
        try container.encode(phoneLine, forKey: .phoneLine)
        try container.encode(badges, forKey: .badges)
        try container.encode(mode, forKey: .mode)
        try container.encode(navigation, forKey: .navigation)
        try container.encode(status, forKey: .status)
        try container.encode(page, forKey: .page)
        try container.encode(overlay, forKey: .overlay)
        try container.encode(log, forKey: .log)
        try container.encode(attention, forKey: .attention)
    }
}

/// Something the user has to do now, away from the app. The page says it as
/// well; the app also tells the user outside its window, once for each
/// number.
public struct Attention: Sendable, Equatable, Codable {
    /// A new number for each time the user is asked.
    public var serial: UInt64
    /// What to do, in a few words: the heading of the notification.
    public var title: String
    /// How, and why.
    public var text: String
}

/// The phone that is worked with, in one line.
public struct PhoneLine: Sendable, Equatable, Codable {
    /// Such as `Lumia in Flash mode`, or that no phone is connected.
    public var text: String
    /// More about the phone, for a tooltip.
    public var detail: String?
    /// Whether an operation runs.
    public var busy: Bool

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(text, forKey: .text)
        try container.encode(detail, forKey: .detail)
        try container.encode(busy, forKey: .busy)
    }
}

/// A short mark next to the title.
public struct Badge: Sendable, Equatable, Codable {
    /// Unique among the badges.
    public var id: String
    /// The text.
    public var text: String
    /// How it is drawn.
    public var tone: Tone
}

/// A group of pages in the navigation.
public struct NavGroup: Sendable, Equatable, Codable {
    /// Unique among the groups.
    public var id: String
    /// The heading, when the group has one.
    public var title: String?
    /// The pages.
    public var items: [NavItem]

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encode(title, forKey: .title)
        try container.encode(items, forKey: .items)
    }
}

/// A page in the navigation.
public struct NavItem: Sendable, Equatable, Codable {
    /// Unique within the group.
    public var id: String
    /// The name of the page.
    public var title: String
    /// Whether this page is shown now.
    public var selected: Bool
    /// Goes to the page.
    public var action: FrameAction
}

/// A page: its cards, from top to bottom.
public struct Page: Sendable, Equatable, Codable {
    /// Which page it is. The same for the same page in both modes.
    public var id: String
    /// The name of the page.
    public var title: String
    /// The cards.
    public var cards: [Card]
}

/// A card: a framed part of a page.
public struct Card: Sendable, Equatable, Codable {
    /// Unique within the page.
    public var id: String
    /// The heading, when the card has one.
    public var title: String?
    /// What the card holds, from top to bottom.
    public var items: [Item]

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encode(title, forKey: .title)
        try container.encode(items, forKey: .items)
    }
}

/// What an overlay is, which says how it lies over the page.
public enum OverlayKind: Sendable, Hashable, Codable {
    /// The disclaimer. It takes the whole window.
    case disclaimer
    /// A question before an operation. Modal.
    case confirmation
    /// The operation that runs: a band above a page that stays usable.
    case operation
    /// How an operation ended. Modal.
    case result
    /// A kind this version does not know. Shown like a result.
    case unknown(String)

    /// The name in the JSON.
    public var name: String {
        switch self {
        case .disclaimer: return "disclaimer"
        case .confirmation: return "confirmation"
        case .operation: return "operation"
        case .result: return "result"
        case .unknown(let name): return name
        }
    }

    /// The kind with this name.
    public init(name: String) {
        switch name {
        case "disclaimer": self = .disclaimer
        case "confirmation": self = .confirmation
        case "operation": self = .operation
        case "result": self = .result
        default: self = .unknown(name)
        }
    }

    public init(from decoder: any Decoder) throws {
        self.init(name: try decoder.singleValueContainer().decode(String.self))
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(name)
    }
}

/// What lies over the page.
public struct Overlay: Sendable, Equatable, Codable {
    /// Which overlay it is.
    public var id: String
    /// What it is.
    public var kind: OverlayKind
    /// The heading.
    public var title: String?
    /// How the heading stands out: good or bad news of a result.
    public var tone: Tone
    /// What it says and asks, from top to bottom.
    public var items: [Item]
    /// The answers, in reading order. The first is the one the keyboard
    /// lands on.
    public var buttons: [ActionButton]
    /// What closing it without an answer sends, if it can be closed so.
    public var close: FrameAction?

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encode(kind, forKey: .kind)
        try container.encode(title, forKey: .title)
        try container.encode(tone, forKey: .tone)
        try container.encode(items, forKey: .items)
        try container.encode(buttons, forKey: .buttons)
        try container.encode(close, forKey: .close)
    }
}

/// One line of the log.
public struct LogLine: Sendable, Equatable, Codable {
    /// When it happened, as minutes and seconds since the start.
    public var time: String
    /// How much it matters.
    public var severity: Severity
    /// What happened.
    public var text: String
}

/// The log.
public struct Log: Sendable, Equatable, Codable {
    /// Whether the log is shown.
    public var shown: Bool
    /// The heading of the log.
    public var title: String
    /// Shows or hides the log.
    public var toggle: ActionButton
    /// The buttons of the log: empty it, copy it, export it.
    public var buttons: [ActionButton]
    /// The lines, the oldest first. Empty while the log is hidden.
    public var lines: [LogLine]
}

/// A term of the glossary with what it means.
public struct Term: Sendable, Equatable, Codable {
    /// The term.
    public var name: String
    /// What it means, in a sentence or two.
    public var explanation: String
}
