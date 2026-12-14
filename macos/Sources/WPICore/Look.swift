import Foundation

// How the roles and tones of a frame look on a Mac, as plain names. The app
// turns a `Tint` into a SwiftUI colour and a `TextFont` into a font; the SF
// Symbol names are used as they are. All of them exist in SF Symbols 5,
// which comes with macOS 14.

/// A colour, by its meaning in the system palette.
public enum Tint: String, Sendable, Hashable {
    /// The colour of normal text.
    case primary
    /// The colour of less important text.
    case secondary
    /// The accent colour of the system.
    case accent
    /// Good news.
    case green
    /// Bad news.
    case red
    /// Something to read first.
    case orange
}

/// The font of a text, by its role.
public enum TextFont: String, Sendable, Hashable {
    /// A paragraph.
    case body
    /// A paragraph that stands out.
    case strong
    /// The headline of a result.
    case heading
    /// A second title within a card.
    case title
    /// An explanation that matters less: smaller.
    case hint
    /// A path or a hash: fixed width.
    case monospace
}

/// How a button is drawn.
public enum ButtonLook: String, Sendable, Hashable {
    /// The main action: `.borderedProminent`.
    case prominent
    /// Any other button: `.bordered`.
    case bordered
    /// An action that changes the phone: the destructive role, prominent
    /// and red.
    case destructive
    /// A link in the text: `.link`.
    case link
}

/// How a choice is drawn.
public enum ChoiceLook: String, Sendable, Hashable {
    /// A segmented control, for two or three short options.
    case segmented
    /// Radio buttons.
    case radio
    /// A pop-up menu, for many options.
    case menu
}

/// The SF Symbols the app uses outside of the mappings below.
public enum Symbol {
    /// Next to a text whose term is explained.
    public static let help = "questionmark.circle"
    /// The badge of a backend with administrator rights.
    public static let administrator = "lock.shield"
    /// The phone in the toolbar.
    public static let phone = "iphone"
    /// The button that shows or hides the log.
    public static let log = "rectangle.bottomthird.inset.filled"
    /// The page when the backend stopped or could not start.
    public static let stopped = "exclamationmark.triangle"
    /// A page this version has no symbol for.
    public static let page = "doc.text"
}

/// The mappings from the roles and states of a frame to how they look.
public enum Look {
    /// The colour of a tone.
    public static func tint(_ tone: Tone) -> Tint {
        switch tone {
        case .plain: return .primary
        case .good: return .green
        case .bad: return .red
        case .warning: return .orange
        case .muted: return .secondary
        }
    }

    /// The colour of a text: a hint steps back unless it has a tone of its
    /// own.
    public static func textTint(role: TextRole, tone: Tone) -> Tint {
        if role == .hint && tone == .plain {
            return .secondary
        }
        return tint(tone)
    }

    /// The font of a text role.
    public static func font(_ role: TextRole) -> TextFont {
        switch role {
        case .body: return .body
        case .strong: return .strong
        case .heading: return .heading
        case .title: return .title
        case .hint: return .hint
        case .monospace: return .monospace
        }
    }

    /// How a button of a role is drawn.
    public static func button(_ role: FrameButtonRole) -> ButtonLook {
        switch role {
        case .normal: return .bordered
        case .main: return .prominent
        case .danger: return .destructive
        case .link: return .link
        }
    }

    /// The symbol and colour of a line of a checklist. No symbol while it is
    /// being checked: a spinner stands in for it.
    public static func check(_ state: CheckState, required: Bool) -> (symbol: String?, tint: Tint) {
        switch state {
        case .done: return ("checkmark.circle.fill", .green)
        case .notNeeded: return ("minus.circle", .secondary)
        case .missing: return required ? ("xmark.circle.fill", .red) : ("circle.dashed", .secondary)
        case .checking: return (nil, .secondary)
        case .unknown: return ("questionmark.circle", .secondary)
        }
    }

    /// The colour of the state word of a line of a checklist.
    public static func checkStateTint(_ state: CheckState, required: Bool) -> Tint {
        switch state {
        case .done, .notNeeded: return .green
        case .missing: return required ? .red : .secondary
        case .unknown: return .secondary
        case .checking: return .primary
        }
    }

    /// The symbol and colour of a step of an assistant.
    public static func step(current: Bool, done: Bool) -> (symbol: String, tint: Tint) {
        if current {
            return ("arrow.right.circle.fill", .accent)
        }
        if done {
            return ("checkmark.circle.fill", .green)
        }
        return ("circle", .secondary)
    }

    /// The symbol and colour of a note, and whether its background is
    /// tinted.
    public static func note(_ tone: Tone) -> (symbol: String, tint: Tint, tinted: Bool) {
        switch tone {
        case .warning: return ("exclamationmark.triangle.fill", .orange, true)
        case .bad: return ("xmark.octagon.fill", .red, true)
        case .good: return ("checkmark.circle.fill", .green, true)
        case .plain: return ("info.circle", .accent, false)
        case .muted: return ("info.circle", .secondary, false)
        }
    }

    /// The symbol next to the title of an overlay, by its tone.
    public static func overlayTitle(_ tone: Tone) -> String? {
        switch tone {
        case .good: return "checkmark.circle.fill"
        case .bad: return "xmark.octagon.fill"
        case .warning: return "exclamationmark.triangle.fill"
        case .plain, .muted: return nil
        }
    }

    /// The symbol and colour of a line of the log.
    public static func severity(_ severity: Severity) -> (symbol: String?, tint: Tint) {
        switch severity {
        case .info: return (nil, .primary)
        case .warning: return ("exclamationmark.triangle.fill", .orange)
        case .error: return ("xmark.octagon.fill", .red)
        }
    }

    /// The symbol of a page in the sidebar, by the id of its entry.
    public static func page(_ id: String) -> String {
        switch id {
        case "home": return "house"
        case "unlock_assistant", "unlock_bootloader": return "lock.open"
        case "restore_assistant", "restore_bootloader": return "lock"
        case "backup": return "externaldrive"
        case "download": return "arrow.down.circle"
        case "help": return "questionmark.circle"
        case "getting_started": return "book"
        case "about": return "info.circle"
        case "info": return "iphone"
        case "manual_mode": return "switch.2"
        case "flash": return "bolt"
        case "dump": return "square.and.arrow.down"
        case "enable_root_access": return "key"
        case "disable_root_access": return "lock.shield"
        default: return Symbol.page
        }
    }

    /// How a choice is drawn: segments for two or three short options, radio
    /// buttons for a few, a menu for more.
    public static func choice(_ options: [ChoiceOption]) -> ChoiceLook {
        let short = options.allSatisfy { $0.label.count <= 24 }
        if options.count <= 3 && short {
            return .segmented
        }
        return options.count <= 6 ? .radio : .menu
    }

    /// How far a bar is, in percent.
    public static func percent(_ fraction: Double) -> String {
        let clamped = min(max(fraction, 0), 1)
        return "\(Int((clamped * 100).rounded()))%"
    }

    /// The name of a row without the colon after it: the label of a Mac
    /// form has none.
    public static func label(_ text: String) -> String {
        var trimmed = text.trimmingCharacters(in: .whitespaces)
        while trimmed.hasSuffix(":") {
            trimmed.removeLast()
            trimmed = trimmed.trimmingCharacters(in: .whitespaces)
        }
        return trimmed
    }
}
