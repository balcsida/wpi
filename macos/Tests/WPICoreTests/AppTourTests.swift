#if os(macOS)
import AppKit
import ApplicationServices
import XCTest

@testable import WPICore

/// A tour through the window of the app, driven from outside through the
/// Accessibility API as a screen reader would. It reads the phone and
/// restarts it into other modes; it never writes to it.
///
/// It runs only when `WPI_APP_TOUR` is `demo` (the simulated phone) or
/// `phone` (the one on USB): it opens a window and brings it to the front at
/// the start and for the save panel. In between, other apps can be used. The
/// terminal needs the Accessibility permission. `WPI_TEST_BACKEND`
/// names the backend, `WPI_APP_TOUR_SOCKET` the USB socket of the phone when
/// there are several, `WPI_TEST_APP` another executable of the app than the
/// one next to this test bundle, and `WPI_PHONE_TESTS_DIR` the folder for
/// `mac.log` and the partition table.
final class AppTourTests: XCTestCase {
    func testTheAppToursThePhone() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let kind = environment["WPI_APP_TOUR"], !kind.isEmpty else {
            throw XCTSkip("WPI_APP_TOUR is not set; demo or phone opens the app and tours it")
        }
        guard kind == "demo" || kind == "phone" else {
            return XCTFail("WPI_APP_TOUR is \(kind); it takes demo or phone")
        }
        guard AXIsProcessTrusted() else {
            return XCTFail(
                "The tour presses the buttons of the app for you: give this terminal the Accessibility permission "
                    + "in System Settings > Privacy & Security > Accessibility, then run it again.")
        }
        let session = CGSessionCopyCurrentDictionary() as? [String: Any]
        guard session?["CGSSessionScreenIsLocked"] as? Bool != true else {
            return XCTFail("The screen is locked, and no window is drawn then: unlock it and run the tour again.")
        }
        let backend = try XCTUnwrap(RealBackend.path, "wpi-backend was not built; set WPI_TEST_BACKEND to its path")
        let folder = environment["WPI_PHONE_TESTS_DIR"].map { URL(fileURLWithPath: $0) }
            ?? FileManager.default.temporaryDirectory.appendingPathComponent("wpi-app-tour-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)

        let tour = try Tour(
            onPhone: kind == "phone", backend: backend,
            executable: environment["WPI_TEST_APP"].map { URL(fileURLWithPath: $0) }
                ?? Bundle(for: Self.self).bundleURL.deletingLastPathComponent().appendingPathComponent("WPInternals"),
            folder: folder)
        defer { tour.end() }
        try tour.run()
    }
}

/// Why the tour stopped.
private struct Stop: Error, CustomStringConvertible {
    let description: String
}

/// The app as a child process, what its window shows, and the steps.
private final class Tour {
    /// The bundle identifier of the copy that is driven, so that the
    /// preferences of the installed app stay as they are.
    private static let identifier = "io.github.balcsida.wpi.tests"
    /// The only buttons of the window that are ever pressed. The others write
    /// to the phone or switch it off.
    private static let harmless: Set = [
        Texts.notNow, "Continue", "Read again", "Switch to Flash-mode", "Switch to Normal-mode",
        "Select the target-file for the partition table...", "Save partition table", "OK", "Cancel",
    ]
    private static let normal = "The phone is in Normal (Windows Phone OS) mode."
    private static let disclaimer = "Disclaimer and warning!"
    private static let fileName = "mac-gpt.xml"

    private let process = Process()
    private let app: AXUIElement
    private let scratch: Scratch
    private let folder: URL
    /// How long a wait takes at most, and one for a phone that starts Windows.
    private let patience: TimeInterval
    private let patienceForWindows: TimeInterval
    /// Keeps a Mac that nobody touches meanwhile from locking its screen.
    private let awake = ProcessInfo.processInfo.beginActivity(
        options: .idleDisplaySleepDisabled, reason: "The tour needs the window of the app")
    /// The backend, to see that it goes with the app.
    private var backend: pid_t?
    /// The window with the pages, once it was seen.
    private var pages: AXUIElement?
    private var log = ""

    init(onPhone: Bool, backend: String, executable: URL, folder: URL) throws {
        patience = onPhone ? 90 : 20
        patienceForWindows = onPhone ? 660 : 20
        self.folder = folder
        scratch = try Scratch()

        // A program without a bundle gets no window on the screen, and the
        // save panel keeps its folder by bundle identifier.
        let bundle = scratch.path + "/WPInternals.app/Contents"
        try FileManager.default.createDirectory(atPath: bundle + "/MacOS", withIntermediateDirectories: true)
        try FileManager.default.copyItem(atPath: executable.path, toPath: bundle + "/MacOS/WPInternals")
        try PropertyListSerialization.data(
            fromPropertyList: [
                "CFBundleExecutable": "WPInternals", "CFBundleIdentifier": Self.identifier,
                "CFBundlePackageType": "APPL",
            ], format: .xml, options: 0
        ).write(to: URL(fileURLWithPath: bundle + "/Info.plist"))

        // The settings of a user who accepted the disclaimer and uses
        // Advanced. The demo does not read them.
        let settings = "home/Library/Application Support/WPinternals"
        try FileManager.default.createDirectory(atPath: scratch.file(settings), withIntermediateDirectories: true)
        try scratch.write(settings + "/wpi-gui.txt", "mode=advanced\nshow_log=true\n")
        try scratch.write(settings + "/wpi-disclaimer.txt", "accepted\n")

        // Where the save panel opens. It takes no typed path from here: keys
        // sent to the app do not reach the panel, which is another process.
        UserDefaults(suiteName: Self.identifier)?.set(try folder.bookmarkData(), forKey: "NSOSPLastRootDirectory")

        process.executableURL = URL(fileURLWithPath: bundle + "/MacOS/WPInternals")
        let socket = ProcessInfo.processInfo.environment["WPI_APP_TOUR_SOCKET"]
        process.arguments = onPhone ? socket.map { ["--socket", $0] } ?? [] : ["--demo"]
        process.environment = ProcessInfo.processInfo.environment.merging(
            ["HOME": scratch.file("home"), BackendLocator.environmentVariable: backend]
        ) { $1 }
        try process.run()
        // Ends the app when the test is killed, by Ctrl-C for one: the app
        // is not in the process group of the terminal.
        try Process.run(
            URL(fileURLWithPath: "/bin/sh"),
            arguments: [
                "-c", "while kill -0 $1; do kill -0 $0 || exec kill $1; sleep 1; done 2>/dev/null",
                String(getpid()), String(process.processIdentifier),
            ])
        app = AXUIElementCreateApplication(process.processIdentifier)
        AXUIElementSetMessagingTimeout(app, 5)
    }

    // MARK: - The steps

    func run() throws {
        print("The log of the tour is \(folder.path)/mac.log")
        try step("The app starts") {
            try until("a window") {
                if texts.isEmpty {
                    // It draws nothing before it was in front once.
                    toFront()
                }
                return shows(Texts.permissionsTitle) || shows(Self.disclaimer) || shows("Home")
            }
            if shows(Texts.permissionsTitle) {
                try press(Texts.notNow)
                try until("the pages") { shows(Self.disclaimer) || shows("Home") }
            }
            if shows(Self.disclaimer) {
                try press("Continue")
                try until("the pages") { shows("Home") }
            }
            if menuItem("Go", "Manual mode") == nil {
                try choose("View", "Advanced")
                try until("the pages of Advanced") { menuItem("Go", "Manual mode") != nil }
            }
        }
        try step("A phone is connected") {
            try open("Manual mode")
            try until("a phone") { texts.contains { $0.hasPrefix("The phone is in ") } }
        }
        try step("Normal mode", toNormal)
        do {
            try step("Info", readInfo)
            try step("Flash mode") {
                try open("Manual mode")
                try press("Switch to Flash-mode")
                try until("flash mode") { shows("The phone is in Flash mode.") }
            }
            try step("The partition table", savePartitionTable)
            try step("Back to normal mode", toNormal)
        } catch {
            do {
                try step("Back to normal mode after the failure", toNormal)
            } catch let second {
                throw Stop(description: "\(error)\n\nThe phone was NOT brought back to normal mode: \(second)")
            }
            throw Stop(description: "\(error)\n\nThe phone was brought back to normal mode.")
        }
        try step("The app quits") {
            guard end() else {
                throw Stop(description: "the app or its backend did not quit by itself and was ended")
            }
        }
    }

    private func toNormal() throws {
        try open("Manual mode")
        // A phone that is restarting comes back by itself.
        try until("a phone that can go to normal mode", patienceForWindows) {
            shows(Self.normal) || button("Switch to Normal-mode")?.enabled == true
        }
        if !shows(Self.normal) {
            try press("Switch to Normal-mode")
        }
        // The button can be used again when the switch is over.
        try until("normal mode", patienceForWindows) {
            shows(Self.normal) && button("Switch to Flash-mode")?.enabled == true
        }
    }

    private func readInfo() throws {
        try open("Info")
        // It is there once the phone was read the first time.
        try until("the first reading") { button("Read again")?.enabled == true }
        let before = texts
        try press("Read again")
        // The page stays; what is read goes into the log. It is over when
        // nothing new came for two seconds.
        try until("the log of the reading") { texts != before }
        var last = texts
        var since = Date()
        try until("the end of the reading") {
            let now = texts
            if now != last {
                last = now
                since = Date()
            }
            return Date().timeIntervalSince(since) > 2
        }
        if let reason = last.first(where: { $0.hasPrefix("The phone stopped answering") }) {
            throw Stop(description: reason)
        }
        // The value comes after its name, such as 3058.50000.1425.0005.
        let version = last.firstIndex(of: "Firmware version").map { last[($0 + 1)...].first ?? "" } ?? ""
        guard version.first?.isNumber == true, version.contains(".") else {
            throw Stop(description: "the page shows no firmware version of the phone but \"\(version)\"")
        }
    }

    private func savePartitionTable() throws {
        let file = folder.appendingPathComponent(Self.fileName)
        // The panel would ask whether to replace it.
        try? FileManager.default.removeItem(at: file)
        try open("Backup")
        // The panel stands still on a space that is not shown.
        func inFront(_ what: String, _ done: () throws -> Bool) throws {
            try until(what) {
                toFront()
                return try done()
            }
        }
        do {
            toFront()
            try press("Select the target-file for the partition table...")
            // Before anything is chosen: the panel is at the folder of the log.
            try inFront("the save panel at \(folder.path)") {
                inPanel("where popup")?.string(kAXValueAttribute) == folder.lastPathComponent
            }
            try inFront("the name in the save panel") {
                guard let name = inPanel("saveAsNameTextField") else { return false }
                AXUIElementSetAttributeValue(name, kAXValueAttribute as CFString, Self.fileName as CFString)
                return name.string(kAXValueAttribute) == Self.fileName
            }
            try inFront("Save in the panel") {
                guard let save = inPanel("OKButton"), save.enabled else { return false }
                try perform(save, "Save in the panel")
                return true
            }
            try inFront("the save panel to go") { inPanel("OKButton") == nil }
        } catch {
            toFront()
            try? perform(inPanel("CancelButton"), "Cancel in the panel")
            throw error
        }
        // Nothing is written yet. The page shows the path in full.
        try until("the path \(file.path)") {
            texts.contains { text in
                let shown = URL(fileURLWithPath: text)
                return text.hasPrefix("/") && shown.lastPathComponent == Self.fileName
                    && shown.deletingLastPathComponent().resolvingSymlinksInPath().path
                        == folder.resolvingSymlinksInPath().path
            }
        }
        try press("Save partition table")
        let saved = "Partition table saved"
        try until("the result", result: saved) { sheet.map { shows(saved, in: $0) } == true }
        try press("OK", inSheet: true)
        try until("the result to go", result: saved) { sheet == nil }
        guard try String(contentsOf: file, encoding: .utf8).contains("MainOS") else {
            throw Stop(description: "\(file.path) has no partition MainOS")
        }
    }

    // MARK: - What the user does

    private func toFront() {
        AXUIElementSetAttributeValue(app, kAXFrontmostAttribute as CFString, kCFBooleanTrue)
    }

    /// Goes to a page through the Go menu.
    private func open(_ page: String) throws {
        try choose("Go", page)
        try until("the page \(page)") {
            windows.contains { $0.string(kAXTitleAttribute).hasPrefix(page + " \u{2013} ") }
        }
    }

    private func choose(_ menu: String, _ item: String) throws {
        try until("the menu command \(menu) > \(item)") { menuItem(menu, item) != nil }
        try perform(menuItem(menu, item), "\(menu) > \(item)")
    }

    /// Presses the one button with this label, once it can be used.
    private func press(_ label: String, inSheet: Bool = false) throws {
        precondition(Self.harmless.contains(label))
        try until("the button \(label)") {
            if !inSheet {
                try watch()
            }
            guard let found = button(label, in: inSheet ? sheet : nil), found.enabled else { return false }
            try perform(found.element, label)
            return true
        }
    }

    private func perform(_ element: AXUIElement?, _ what: String) throws {
        guard let element else {
            throw Stop(description: "\(what) is not there")
        }
        let result = AXUIElementPerformAction(element, kAXPressAction as CFString)
        guard result == .success else {
            throw Stop(description: "\(what) could not be pressed (AXError \(result.rawValue))")
        }
    }

    /// Looks at the window until `done`, and stops for what `watch` sees.
    private func until(
        _ what: String, _ limit: TimeInterval? = nil, result: String? = nil, _ done: () throws -> Bool
    ) throws {
        let limit = limit ?? patience
        let deadline = Date().addingTimeInterval(limit)
        while try !done() {
            try watch(result: result)
            if Date() > deadline {
                throw Stop(description: "waited \(Int(limit)) s in vain for \(what)")
            }
            Thread.sleep(forTimeInterval: 0.1)
        }
    }

    /// Stops the tour when the app ended, asks something or wants the user to
    /// do something. A question is always answered with Cancel. `result` is
    /// the one that may come.
    private func watch(result: String? = nil) throws {
        guard process.isRunning else {
            throw Stop(description: "the app ended by itself")
        }
        if let trouble = texts.first(where: {
            // The start of `restart_request` in wpi-app.
            $0.hasPrefix("Restart the phone now.") || $0 == Texts.endedTitle || $0 == Texts.cannotStartTitle
        }) {
            throw Stop(description: trouble)
        }
        if let sheet, result.map({ shows($0, in: sheet) }) != true {
            let said = describe(items(in: sheet))
            if let cancel = button("Cancel", in: sheet) {
                try perform(cancel.element, "Cancel")
                throw Stop(description: "the app asked for a confirmation, which was cancelled:\n\(said)")
            }
            if let ok = button("OK", in: sheet) {
                try perform(ok.element, "OK")
                throw Stop(description: "the app showed a result that was not expected:\n\(said)")
            }
        }
    }

    // MARK: - What the window shows

    /// A text or a button.
    private struct Shown {
        let element: AXUIElement
        let role: String
        let label: String
        var isButton: Bool { role == kAXButtonRole }
        var enabled: Bool { element.enabled }
    }

    /// The windows. One on another space is missing in the list, but the app
    /// mostly still names it as its main one, and it can still be used.
    private var windows: [AXUIElement] {
        var found = app.value(kAXWindowsAttribute) as? [AXUIElement] ?? []
        for other in [element(app, kAXMainWindowAttribute), pages].compactMap({ $0 })
        where !found.contains(where: { CFEqual($0, other) }) {
            found.append(other)
        }
        // The id of the window in WPInternalsApp.
        pages = found.first { $0.string(kAXIdentifierAttribute) == "main" } ?? pages
        return found
    }

    private func items(in root: AXUIElement? = nil) -> [Shown] {
        var found: [Shown] = []
        func visit(_ element: AXUIElement) {
            let role = element.string(kAXRoleAttribute)
            if [kAXStaticTextRole, "AXHeading", kAXButtonRole].contains(role) {
                let label = [kAXValueAttribute, kAXTitleAttribute, kAXDescriptionAttribute].lazy
                    .map { element.string($0) }.first { !$0.isEmpty }
                if let label {
                    found.append(Shown(element: element, role: role, label: label))
                }
            }
            element.children.forEach(visit)
        }
        (root.map { [$0] } ?? windows).forEach(visit)
        return found
    }

    private var texts: [String] {
        items().filter { !$0.isButton }.map(\.label)
    }

    private func shows(_ text: String, in root: AXUIElement? = nil) -> Bool {
        items(in: root).contains { !$0.isButton && $0.label == text }
    }

    /// The button with this label, when there is only one.
    private func button(_ label: String, in root: AXUIElement? = nil) -> Shown? {
        let found = items(in: root).filter { $0.isButton && $0.label == label }
        return found.count == 1 ? found[0] : nil
    }

    /// A confirmation or a result of the app, not the save panel.
    private var sheet: AXUIElement? {
        windows.flatMap(\.children).first {
            $0.string(kAXRoleAttribute) == kAXSheetRole && $0.string(kAXIdentifierAttribute) != "save-panel"
        }
    }

    /// A control of the save panel by its identifier. The panel is a sheet
    /// when the app is in front, else a window.
    private func inPanel(_ identifier: String) -> AXUIElement? {
        func find(_ element: AXUIElement) -> AXUIElement? {
            element.string(kAXIdentifierAttribute) == identifier
                ? element : element.children.lazy.compactMap(find).first
        }
        return (windows + windows.flatMap(\.children))
            .first { $0.string(kAXIdentifierAttribute) == "save-panel" }.flatMap(find)
    }

    /// A command of a menu of the app. The name of the menu keeps the tour
    /// away from the Apple menu, which has a "Restart" too.
    private func menuItem(_ menu: String, _ item: String) -> AXUIElement? {
        element(app, kAXMenuBarAttribute)?.children
            .first { $0.string(kAXTitleAttribute) == menu }?
            .children.first?.children.first { $0.string(kAXTitleAttribute) == item }
    }

    private func describe(_ items: [Shown]) -> String {
        items.map { $0.isButton ? "  [\($0.label)]\($0.enabled ? "" : " (off)")" : "  \($0.label)" }
            .joined(separator: "\n")
    }

    // MARK: - The log and the end

    private func step(_ name: String, _ body: () throws -> Void) throws {
        let started = Date()
        var failure: Error?
        do {
            try body()
        } catch {
            failure = error
        }
        let window = describe(items())
        let seconds = String(format: "%.1f s", Date().timeIntervalSince(started))
        log += "== \(name): \(failure.map { "FAILED, \($0)" } ?? "done") (\(seconds))\n\(window)\n\n"
        try log.write(to: folder.appendingPathComponent("mac.log"), atomically: true, encoding: .utf8)
        print("\(name): \(failure == nil ? "done" : "FAILED") (\(seconds))")
        backend = backendOfApp ?? backend
        if let failure {
            throw Stop(description: "\(name): \(failure)\nThe window shows:\n\(window)")
        }
    }

    private var backendOfApp: pid_t? {
        var children = [pid_t](repeating: 0, count: 8)
        let size = Int32(children.count * MemoryLayout<pid_t>.size)
        return proc_listchildpids(process.processIdentifier, &children, size) > 0 ? children[0] : nil
    }

    /// Quits the app, which ends its backend, and ends by force what is left
    /// after a while. `false` when that was needed.
    @discardableResult
    func end() -> Bool {
        backend = backendOfApp ?? backend
        let backend = self.backend
        func gone(_ limit: TimeInterval) -> Bool {
            let deadline = Date().addingTimeInterval(limit)
            while process.isRunning || backend.map({ kill($0, 0) == 0 }) == true {
                if Date() > deadline { return false }
                Thread.sleep(forTimeInterval: 0.05)
            }
            return true
        }
        defer {
            self.backend = nil
            ProcessInfo.processInfo.endActivity(awake)
            UserDefaults.standard.removePersistentDomain(forName: Self.identifier)
        }
        if process.isRunning {
            NSRunningApplication(processIdentifier: process.processIdentifier)?.terminate()
        }
        if gone(15) { return true }
        for signal in [SIGTERM, SIGKILL] {
            if process.isRunning { kill(process.processIdentifier, signal) }
            if let backend { kill(backend, signal) }
            if gone(5) { break }
        }
        return false
    }
}

private func element(_ owner: AXUIElement, _ attribute: String) -> AXUIElement? {
    guard let value = owner.value(attribute), CFGetTypeID(value) == AXUIElementGetTypeID() else { return nil }
    return (value as! AXUIElement)
}

extension AXUIElement {
    fileprivate func value(_ attribute: String) -> AnyObject? {
        var value: AnyObject?
        return AXUIElementCopyAttributeValue(self, attribute as CFString, &value) == .success ? value : nil
    }

    fileprivate func string(_ attribute: String) -> String {
        value(attribute) as? String ?? ""
    }

    fileprivate var enabled: Bool {
        value(kAXEnabledAttribute) as? Bool == true
    }

    fileprivate var children: [AXUIElement] {
        value(kAXChildrenAttribute) as? [AXUIElement] ?? []
    }
}
#endif
