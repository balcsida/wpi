import Foundation
import XCTest

@testable import WPICore

/// The frames of the demo that `wpi-app` keeps for every front end.
enum Fixtures {
    static let folder: URL = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent()  // WPICoreTests
        .deletingLastPathComponent()  // Tests
        .deletingLastPathComponent()  // macos
        .deletingLastPathComponent()  // the workspace
        .appendingPathComponent("crates/wpi-app/tests/fixtures")

    static let names = [
        "disclaimer", "home-no-phone", "home-phone", "unlock-assistant-check", "download-running",
        "confirmation", "operation", "operation-restart", "result",
    ]

    static func text(_ name: String) throws -> String {
        try String(contentsOf: folder.appendingPathComponent(name + ".json"), encoding: .utf8)
    }

    static func frame(_ name: String) throws -> Frame {
        try JSONDecoder().decode(Frame.self, from: Data(text(name).utf8))
    }

    static func window(_ name: String, administrator: Bool = false) throws -> WindowModel {
        Presenter().window(try frame(name), administrator: administrator)
    }
}

/// A folder of its own for a test, removed afterwards.
final class Scratch {
    let path: String

    init() throws {
        let base = FileManager.default.temporaryDirectory
            .appendingPathComponent("wpi-swift-tests-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
        path = base.path
    }

    deinit {
        try? FileManager.default.removeItem(atPath: path)
    }

    func file(_ name: String) -> String {
        path + "/" + name
    }

    func write(_ name: String, _ text: String, executable: Bool = false) throws {
        try text.write(toFile: file(name), atomically: true, encoding: .utf8)
        if executable {
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file(name))
        }
    }

    func read(_ name: String) -> String {
        (try? String(contentsOfFile: file(name), encoding: .utf8)) ?? ""
    }
}

/// A shell script that speaks the protocol the way `wpi-backend` does, with
/// a fixed frame. It writes what it receives to `received.txt`, its `HOME`
/// and arguments to `started.txt`, a line on standard error, sends its first
/// line in two pieces, answers every action with a frame of its `seq`, a
/// `copy_log` action with a copy effect, ends with 0 after `quit` and with 3
/// at the end of its input. With `--leave` it ends by itself after the first
/// frame.
enum FakeBackend {
    static let script = #"""
        #!/bin/sh
        dir=$(dirname "$0")
        frame=$(cat "$dir/frame.json")
        printf '%s|%s\n' "$HOME" "$*" > "$dir/started.txt"
        echo "a line for a developer" >&2
        printf '{"type":"hel'
        sleep 0.1
        printf 'lo","protocol":1,"version":"9.9.9"}\n'
        printf '{"type":"frame","seq":0,"frame":%s}\n' "$frame"
        if [ "$1" = "--leave" ]; then
          exit 5
        fi
        last=0
        while IFS= read -r line; do
          printf '%s\n' "$line" >> "$dir/received.txt"
          case "$line" in
            *'"type":"quit"'*)
              printf '{"type":"frame","seq":%s,"frame":%s}\n' "$last" "$frame"
              exit 0
              ;;
          esac
          last=$(printf '%s' "$line" | sed -n 's/.*"seq":\([0-9]*\).*/\1/p')
          case "$line" in
            *copy_log*) printf '{"type":"effect","effect":{"kind":"copy","text":"log text"}}\n' ;;
          esac
          printf '{"type":"frame","seq":%s,"frame":%s}\n' "$last" "$frame"
        done
        exit 3
        """#

    /// Puts the script and its frame into the folder; gives the path of the
    /// script.
    static func install(in scratch: Scratch) throws -> String {
        let frame = try JSONValue.parse(Fixtures.text("home-phone"))
        try scratch.write("frame.json", frame.encoded())
        try scratch.write("fake-backend", script, executable: true)
        return scratch.file("fake-backend")
    }
}

/// Collects the events of a backend into a client state, the way the app
/// does on its main thread.
final class Recorder {
    let backend: Backend
    private(set) var state = ClientState()
    private(set) var events: [BackendEvent] = []
    private(set) var chores: [Chore] = []

    init(_ backend: Backend) {
        self.backend = backend
    }

    var window: WindowModel? { state.window() }

    var ended: BackendEnd? { state.end }

    var errors: [String] {
        events.compactMap { event in
            if case .error(let message) = event {
                return message
            }
            return nil
        }
    }

    /// Takes in what the backend reported until now.
    func pump() {
        for event in backend.take() {
            events.append(event)
            chores.append(contentsOf: state.take(event))
        }
    }

    /// Takes events in until `done` holds; fails after `patience` seconds.
    func until(
        _ what: String, patience: TimeInterval = 60, file: StaticString = #filePath, line: UInt = #line,
        _ done: () -> Bool
    ) throws {
        let deadline = Date().addingTimeInterval(patience)
        pump()
        while !done() {
            if Date() > deadline {
                XCTFail("Waited in vain for \(what). Problems: \(state.problems)", file: file, line: line)
                throw Timeout()
            }
            Thread.sleep(forTimeInterval: 0.01)
            pump()
        }
    }

    /// Takes events in for a while.
    func wait(_ seconds: TimeInterval) {
        let deadline = Date().addingTimeInterval(seconds)
        while Date() < deadline {
            Thread.sleep(forTimeInterval: 0.01)
            pump()
        }
    }

    /// Takes events in until the frame answers the action sent last.
    func answered(file: StaticString = #filePath, line: UInt = #line) throws {
        let sent = backend.lastSeq
        try until("the answer to action \(sent)", file: file, line: line) { state.frameSeq >= sent }
    }

    /// Sends what the app sends.
    var send: Sender {
        let backend = self.backend
        return { action, value in backend.send(action, value: value) }
    }

    // What the user does, as the views do it.

    func press(_ button: ButtonModel) {
        state.press(button, send: send)
    }

    func type(_ text: String, into field: FieldModel) {
        state.type(text, into: field, send: send)
    }

    func tick(_ checked: Bool, box: CheckModel) {
        state.tick(checked, box: box, send: send)
    }

    func chooseMode(_ index: Int) {
        guard let mode = window?.mode else {
            return
        }
        state.chooseMode(index, mode: mode, send: send)
    }

    func navigate(_ page: String) {
        guard let window, let item = window.sidebarItem(page: page) else {
            XCTFail("No page \(page) in the sidebar")
            return
        }
        state.navigate(to: item, from: window.selection, send: send)
    }
}

struct Timeout: Error {}

extension WindowModel {
    /// The item with this id and kind, anywhere in the window.
    func field(_ id: String) -> FieldModel? {
        for case .field(let model) in allItems where model.id == id {
            return model
        }
        return nil
    }

    func check(_ id: String, in card: String) -> CheckModel? {
        for case .check(let model) in self.card(card)?.items ?? [] where model.id == id {
            return model
        }
        return nil
    }

    func buttons(_ id: String, in card: String) -> ButtonsModel? {
        for case .buttons(let model) in self.card(card)?.items ?? [] where model.id == id {
            return model
        }
        return nil
    }

    var unknowns: [UnknownModel] {
        allItems.compactMap { item in
            if case .unknown(let model) = item {
                return model
            }
            return nil
        }
    }
}

extension OverlayModel {
    /// The first answer in the reading order of the frame.
    var firstAnswer: ButtonModel? {
        placement == .band ? buttons.first : buttons.last
    }
}

/// The program `wpi-backend` to talk to, when it was built.
enum RealBackend {
    static var path: String? {
        let environment = ProcessInfo.processInfo.environment
        var candidates: [String] = []
        if let named = environment["WPI_TEST_BACKEND"], !named.isEmpty {
            candidates.append(named)
        }
        if let home = environment["HOME"] {
            candidates.append(home + "/wpi-target/debug/wpi-backend")
        }
        return candidates.first { FileManager.default.isExecutableFile(atPath: $0) }
    }
}
