import Foundation

/// What a control does, exactly as the frame gave it.
///
/// A front end does not look into an action and never builds one: it sends
/// it back unchanged, with the value of the control when it has one.
public struct FrameAction: Sendable, Hashable, Codable {
    /// The action as JSON.
    public let json: JSONValue

    /// The kinds this version knows: `command`, `input`, `open_url`,
    /// `pick_file`, `copy`, `copy_log` and `quit`.
    public static let knownKinds: Set<String> = [
        "command", "input", "open_url", "pick_file", "copy", "copy_log", "quit",
    ]

    /// Wraps an action as JSON. Only tests and the fake backends make one.
    public init(json: JSONValue) {
        self.json = json
    }

    /// The `kind` of the action, empty when it has none.
    public var kind: String {
        json["kind"]?.string ?? ""
    }

    public init(from decoder: any Decoder) throws {
        json = try JSONValue(from: decoder)
    }

    public func encode(to encoder: any Encoder) throws {
        try json.encode(to: encoder)
    }
}

/// What the user entered, sent next to an action.
public enum ActionValue: Sendable, Hashable, Codable {
    /// The whole text of a field.
    case text(String)
    /// The new state of a box to tick.
    case flag(Bool)
    /// The place of the chosen option, counted from 0.
    case index(Int)
    /// The file or folder that a dialog gave.
    case path(String)

    private enum CodingKeys: String, CodingKey {
        case text, flag, index, path
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        if let text = try container.decodeIfPresent(String.self, forKey: .text) {
            self = .text(text)
        } else if let flag = try container.decodeIfPresent(Bool.self, forKey: .flag) {
            self = .flag(flag)
        } else if let index = try container.decodeIfPresent(Int.self, forKey: .index) {
            self = .index(index)
        } else if let path = try container.decodeIfPresent(String.self, forKey: .path) {
            self = .path(path)
        } else {
            throw DecodingError.dataCorrupted(
                .init(codingPath: decoder.codingPath, debugDescription: "No value of a known kind."))
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .text(let text):
            try container.encode(text, forKey: .text)
        case .flag(let flag):
            try container.encode(flag, forKey: .flag)
        case .index(let index):
            try container.encode(index, forKey: .index)
        case .path(let path):
            try container.encode(path, forKey: .path)
        }
    }
}

/// A kind of file that a dialog lists.
public struct FileFilter: Sendable, Hashable, Codable {
    /// The name of the kind, such as `FFU image`.
    public var name: String
    /// The extensions without a dot. `*` stands for every file.
    public var extensions: [String]

    public init(name: String, extensions: [String]) {
        self.name = name
        self.extensions = extensions
    }
}

/// The file dialog of the system that the backend asks for.
public struct FileDialog: Sendable, Hashable, Codable {
    /// Open, save or folder.
    public enum Mode: String, LenientName {
        /// An existing file.
        case open
        /// A file to write.
        case save
        /// A folder.
        case folder

        public static let fallback = Mode.open
    }

    /// Open, save or folder.
    public var mode: Mode
    /// The title of the dialog.
    public var title: String
    /// The kinds of files it lists. Empty for folders and any file.
    public var filters: [FileFilter]
    /// The name a file to save is offered under.
    public var fileName: String?

    private enum CodingKeys: String, CodingKey {
        case mode, title, filters
        case fileName = "file_name"
    }

    public init(mode: Mode, title: String, filters: [FileFilter], fileName: String?) {
        self.mode = mode
        self.title = title
        self.filters = filters
        self.fileName = fileName
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(mode, forKey: .mode)
        try container.encode(title, forKey: .title)
        try container.encode(filters, forKey: .filters)
        try container.encode(fileName, forKey: .fileName)
    }
}

/// What only the front end can do: the answer to an action.
public enum Effect: Sendable, Hashable, Codable {
    /// Open a web page in the browser.
    case openURL(String)
    /// Show a file dialog; send `then` with the path, or nothing on cancel.
    case pickFile(FileDialog, then: FrameAction)
    /// Put a text on the clipboard.
    case copy(String)
    /// Close the window, then end the backend.
    case quit
    /// Start the backend again with administrator rights, after asking. The
    /// backend only sends it to a front end that started it with
    /// `--can-elevate`.
    case useAdministratorRights
    /// An effect of a kind that this version does not know.
    case unknown(kind: String, json: JSONValue)

    private enum CodingKeys: String, CodingKey {
        case kind, url, dialog, then, text
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try container.decode(String.self, forKey: .kind)
        switch kind {
        case "open_url":
            self = .openURL(try container.decode(String.self, forKey: .url))
        case "pick_file":
            self = .pickFile(
                try container.decode(FileDialog.self, forKey: .dialog),
                then: try container.decode(FrameAction.self, forKey: .then))
        case "copy":
            self = .copy(try container.decode(String.self, forKey: .text))
        case "quit":
            self = .quit
        case "use_administrator_rights":
            self = .useAdministratorRights
        default:
            self = .unknown(kind: kind, json: try JSONValue(from: decoder))
        }
    }

    public func encode(to encoder: any Encoder) throws {
        if case .unknown(_, let json) = self {
            try json.encode(to: encoder)
            return
        }
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .openURL(let url):
            try container.encode("open_url", forKey: .kind)
            try container.encode(url, forKey: .url)
        case .pickFile(let dialog, let then):
            try container.encode("pick_file", forKey: .kind)
            try container.encode(dialog, forKey: .dialog)
            try container.encode(then, forKey: .then)
        case .copy(let text):
            try container.encode("copy", forKey: .kind)
            try container.encode(text, forKey: .text)
        case .quit:
            try container.encode("quit", forKey: .kind)
        case .useAdministratorRights:
            try container.encode("use_administrator_rights", forKey: .kind)
        case .unknown:
            break
        }
    }
}
