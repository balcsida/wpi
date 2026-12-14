import Foundation

/// A role or a tone named by a text. A name that this version does not know
/// is read as `fallback` instead of failing the whole frame.
public protocol LenientName: RawRepresentable, Codable, Sendable, Hashable where RawValue == String {
    /// What an unknown name is read as.
    static var fallback: Self { get }
}

extension LenientName {
    public init(from decoder: any Decoder) throws {
        let name = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: name) ?? Self.fallback
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawValue)
    }
}

/// How much a text or a value stands out, and in which way.
public enum Tone: String, LenientName {
    /// Like the text around it.
    case plain
    /// Good news. Green.
    case good
    /// Bad news. Red.
    case bad
    /// Something to read before going on. Orange.
    case warning
    /// Less important than the text around it.
    case muted

    public static let fallback = Tone.plain
}

/// What a text is.
public enum TextRole: String, LenientName {
    /// A paragraph.
    case body
    /// A paragraph that stands out, or the heading of a few lines.
    case strong
    /// The headline of a result.
    case heading
    /// A second title within a card, drawn like the title of a card.
    case title
    /// An explanation that matters less.
    case hint
    /// A path, a hash or another text in a fixed-width font.
    case monospace

    public static let fallback = TextRole.body
}

/// How a piece of a paragraph is written.
public enum SpanStyle: String, LenientName {
    /// Like the text around it.
    case plain
    /// Bold.
    case bold
    /// Italic.
    case italic
    /// In a fixed-width font.
    case mono

    public static let fallback = SpanStyle.plain
}

/// What a button is among the buttons around it. Named apart from
/// `SwiftUI.ButtonRole`, which the app also sees.
public enum FrameButtonRole: String, LenientName {
    /// A button like any other.
    case normal
    /// The action the card or the overlay is there for.
    case main
    /// An action that changes the phone and cannot simply be taken back.
    case danger
    /// Drawn as a link in the text.
    case link

    public static let fallback = FrameButtonRole.normal
}

/// The state of a line of a checklist.
public enum CheckState: String, LenientName {
    /// It is there.
    case done
    /// It is missing.
    case missing
    /// It is not needed here.
    case notNeeded = "not_needed"
    /// It is being checked or fetched.
    case checking
    /// It cannot be told yet.
    case unknown

    public static let fallback = CheckState.unknown
}

/// How much a line of the log matters.
public enum Severity: String, LenientName {
    /// Something that happened.
    case info
    /// Something to look at.
    case warning
    /// Something failed.
    case error

    public static let fallback = Severity.info
}
