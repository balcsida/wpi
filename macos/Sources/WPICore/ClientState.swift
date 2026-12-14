import Foundation

/// Sends an action with the value of a control and gives the `seq` it was
/// sent with, or 0 when nothing was sent. `Backend.send` is one.
public typealias Sender = (FrameAction, ActionValue?) -> UInt64

/// A file dialog of the system, as the app sets up `NSOpenPanel` or
/// `NSSavePanel`.
public struct FilePanelPlan: Sendable, Equatable {
    /// Open, save or folder.
    public var mode: FileDialog.Mode
    /// The title of the panel.
    public var title: String
    /// The extensions it offers, without a dot. Empty when any file goes.
    public var extensions: [String]
    /// The name a file to save is offered under.
    public var suggestedName: String?

    /// The panel for a dialog of the backend. An extension `*` in any filter
    /// lets every file through.
    public init(_ dialog: FileDialog) {
        mode = dialog.mode
        title = dialog.title
        suggestedName = dialog.fileName
        let all = dialog.filters.flatMap(\.extensions)
        if all.contains("*") || dialog.mode == .folder {
            extensions = []
        } else {
            var seen: Set<String> = []
            extensions = all.map { $0.lowercased() }.filter { seen.insert($0).inserted }
        }
    }
}

/// What the app has to do after an event: the effects of the backend and
/// the About panel.
public enum Chore: Sendable, Equatable {
    /// Open a web page with the browser.
    case openURL(String)
    /// Put a text on the clipboard.
    case copy(String)
    /// Show a file panel; send `then` with the path when the user chose one.
    case pickFile(FilePanelPlan, then: FrameAction)
    /// Close the window and quit, after the backend ended.
    case quit
    /// Ask the user, then start the backend again with administrator rights.
    case useAdministratorRights
    /// Show the About panel.
    case showAbout(Credits)
    /// Tell a developer something, in the system log.
    case report(String)
    /// Tell the user outside the window what the app waits for: to restart
    /// the phone by hand.
    case askAttention(title: String, text: String)
    /// What the app waited for was done, or is no longer needed.
    case endAttention
}

/// Everything the front end knows: the newest frame and what the user did
/// that the frames do not show yet.
///
/// It is a value without any toolkit: the app keeps one, feeds it the events
/// of the backend, calls its methods for what the user did, and draws
/// `window(administrator:)`.
public struct ClientState: Sendable {
    /// What the hello said.
    public struct Hello: Sendable, Equatable {
        /// The version of the protocol.
        public var protocolVersion: Int
        /// The version of the backend.
        public var version: String
    }

    /// The most problems that are kept.
    static let problemLimit = 50

    /// What the hello said, once it came.
    public private(set) var hello: Hello?
    /// The newest frame.
    public private(set) var frame: Frame?
    /// The `seq` of the newest frame.
    public private(set) var frameSeq: UInt64 = 0
    /// What the user changed that the frames do not show yet.
    public private(set) var pending = PendingInputs()
    /// The keys of the details items that are open.
    public private(set) var expanded: Set<String> = []
    /// The credits of the About page, once it was seen.
    public private(set) var credits: Credits?
    /// How the backend ended, once it did.
    public private(set) var end: BackendEnd?
    /// What went wrong between the two sides, for a developer.
    public private(set) var problems: [String] = []

    private var aboutSeq: UInt64?
    private var closeSeq: UInt64?
    /// The number of the request the user was told about, and whether it
    /// still holds.
    private var toldSerial: UInt64 = 0
    private var asking = false

    public init() {}

    /// Whether an operation runs on the phone.
    public var isBusy: Bool {
        frame?.phoneLine.busy ?? false
    }

    /// Everything the window shows, or `nil` before the first frame.
    public func window(administrator: Bool = false) -> WindowModel? {
        guard let frame else {
            return nil
        }
        return Presenter(pending: pending, expanded: expanded).window(frame, administrator: administrator)
    }

    /// Takes an event of the backend in, and says what the app has to do.
    public mutating func take(_ event: BackendEvent) -> [Chore] {
        switch event {
        case .hello(let protocolVersion, let version):
            hello = Hello(protocolVersion: protocolVersion, version: version)
            if protocolVersion != WireProtocol.version {
                return [report(Texts.otherProtocol(protocolVersion))]
            }
            return []
        case .frame(let seq, let frame):
            return take(frame: frame, seq: seq)
        case .effect(let effect):
            switch effect {
            case .openURL(let url):
                return [.openURL(url)]
            case .pickFile(let dialog, let then):
                return [.pickFile(FilePanelPlan(dialog), then: then)]
            case .copy(let text):
                return [.copy(text)]
            case .quit:
                return [.quit]
            case .useAdministratorRights:
                return [.useAdministratorRights]
            case .unknown(let kind, _):
                return [report(Texts.unknownEffect(kind))]
            }
        case .error(let message):
            return [report(message)]
        case .ended(let end):
            self.end = end
            return tell(nil)
        }
    }

    /// What to do about the request of a frame: each request is told once,
    /// and taken away once.
    private mutating func tell(_ attention: Attention?) -> [Chore] {
        if let attention {
            guard attention.serial != toldSerial else {
                return []
            }
            toldSerial = attention.serial
            asking = true
            return [.askAttention(title: attention.title, text: attention.text)]
        }
        guard asking else {
            return []
        }
        asking = false
        return [.endAttention]
    }

    private mutating func take(frame: Frame, seq: UInt64) -> [Chore] {
        self.frame = frame
        frameSeq = seq
        pending.settle(frameSeq: seq)
        if let sent = closeSeq, seq >= sent {
            closeSeq = nil
        }
        if let read = Credits.read(from: frame.page) {
            credits = read
        }
        var chores = tell(frame.attention)
        if let waiting = aboutSeq, seq >= waiting {
            aboutSeq = nil
            chores.append(.showAbout(credits ?? minimalCredits))
        }
        return chores
    }

    private mutating func report(_ problem: String) -> Chore {
        problems.append(problem)
        if problems.count > Self.problemLimit {
            problems.removeFirst(problems.count - Self.problemLimit)
        }
        return .report(problem)
    }

    private var minimalCredits: Credits {
        Credits.minimal(name: frame?.title ?? "", version: hello?.version ?? "")
    }

    /// Forgets the backend that ended, for a new one. The credits stay.
    public mutating func reset() {
        let kept = credits
        self = ClientState()
        credits = kept
    }

    // MARK: - What the user did

    /// A button was clicked. A button that is not enabled sends nothing.
    public func press(_ button: ButtonModel, send: Sender) {
        if button.enabled {
            _ = send(button.action, nil)
        }
    }

    /// A link of a paragraph was clicked.
    public func follow(_ link: FrameAction, send: Sender) {
        _ = send(link, nil)
    }

    /// The text of a field changed. The whole text is sent, and shown until
    /// a frame answers it.
    public mutating func type(_ text: String, into field: FieldModel, send: Sender) {
        guard field.enabled, text != field.text else {
            return
        }
        let seq = send(field.action, .text(text))
        pending.record(.text(text), key: field.key, seq: seq)
    }

    /// A box was ticked or unticked.
    public mutating func tick(_ checked: Bool, box: CheckModel, send: Sender) {
        guard box.enabled, checked != box.checked else {
            return
        }
        let seq = send(box.action, .flag(checked))
        pending.record(.flag(checked), key: box.key, seq: seq)
    }

    /// An option of a choice was chosen. The option that is chosen already
    /// sends nothing.
    public mutating func choose(_ index: Int, in choice: ChoiceModel, send: Sender) {
        guard choice.enabled, choice.options.indices.contains(index), index != choice.selected else {
            return
        }
        let seq = send(choice.action, .index(index))
        pending.record(.index(index), key: choice.key, seq: seq)
    }

    /// Simple or Advanced was chosen.
    public mutating func chooseMode(_ index: Int, mode: ModeModel, send: Sender) {
        guard mode.enabled, mode.options.indices.contains(index), index != mode.selected else {
            return
        }
        let seq = send(mode.action, .index(index))
        pending.record(.index(index), key: Presenter.modeKey, seq: seq)
    }

    /// A page was chosen in the sidebar. It is shown as chosen at once.
    public mutating func navigate(to item: SidebarItem, from selection: String?, send: Sender) {
        guard item.id != selection else {
            return
        }
        let seq = send(item.action, nil)
        pending.record(.selection(item.id), key: Presenter.navigationKey, seq: seq)
    }

    /// Escape or the close box on an overlay. Sends its `close` once, and
    /// nothing when it cannot be closed so.
    public mutating func close(_ overlay: OverlayModel, send: Sender) {
        guard let close = overlay.close, closeSeq == nil else {
            return
        }
        let seq = send(close, nil)
        if seq > 0 {
            closeSeq = seq
        }
    }

    /// A file panel gave a path: it goes with the action of the effect.
    public func choose(path: String, then: FrameAction, send: Sender) {
        _ = send(then, .path(path))
    }

    /// A details item was opened or closed.
    public mutating func setExpanded(_ open: Bool, key: String) {
        if open {
            expanded.insert(key)
        } else {
            expanded.remove(key)
        }
    }

    /// The About panel was asked for. Gives the credits to show now, or
    /// `nil` when the About page was asked for first: its frame brings a
    /// `showAbout` chore.
    public mutating func askForAbout(send: Sender) -> Credits? {
        if let credits {
            return credits
        }
        guard let about = window()?.sidebarItem(page: "about") else {
            return minimalCredits
        }
        let seq = send(about.action, nil)
        guard seq > 0 else {
            return minimalCredits
        }
        pending.record(.selection(about.id), key: Presenter.navigationKey, seq: seq)
        aboutSeq = seq
        return nil
    }
}
