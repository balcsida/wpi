import Foundation
import XCTest

@testable import WPICore

/// Whole conversations with the real `wpi-backend`, always with its
/// simulated phone. Skipped when the program was not built; set
/// `WPI_TEST_BACKEND` to its path, or build it into `~/wpi-target`.
///
/// The demos share a temporary folder, so these tests must not run at the
/// same time as other tests that start a demo.
final class ConversationTests: XCTestCase {
    private func demo(_ argument: String) throws -> Recorder {
        guard let path = RealBackend.path else {
            throw XCTSkip("wpi-backend was not built; set WPI_TEST_BACKEND to its path")
        }
        // Only ever the simulated phone.
        precondition(argument == "--demo" || argument == "--demo-unlocked")
        return Recorder(try Backend.start(executable: path, arguments: [argument]))
    }

    private func acceptDisclaimer(_ demo: Recorder) throws {
        try demo.until("the first frame") { demo.window != nil }
        let disclaimer = try XCTUnwrap(demo.window?.disclaimer)
        let accept = try XCTUnwrap(disclaimer.buttons.first(where: \.isDefault))
        XCTAssertEqual(accept.id, "continue")
        demo.press(accept)
        try demo.until("the disclaimer to go") { demo.window?.disclaimer == nil }
        try demo.until("the simulated phone") {
            demo.window?.phoneDetail != nil && demo.window?.busy == false
        }
    }

    private func mode(_ demo: Recorder, _ id: String) throws {
        let options = try XCTUnwrap(demo.window?.mode.options)
        let index = try XCTUnwrap(options.first { $0.id == id }?.index)
        if demo.window?.mode.selected != index {
            demo.chooseMode(index)
            try demo.answered()
        }
        XCTAssertEqual(demo.window?.mode.selected, index)
    }

    private func go(_ demo: Recorder, _ page: String) throws {
        demo.navigate(page)
        XCTAssertEqual(demo.window?.selection, demo.window?.sidebarItem(page: page)?.id, "marked at once")
        try demo.until("the page \(page)") { demo.window?.page.id == page }
    }

    func testTheDemoGoesFromHelloThroughAPageAFieldAndAnOperationToQuit() throws {
        let demo = try demo("--demo")
        defer { demo.backend.kill() }
        try demo.until("the hello") { demo.state.hello != nil }
        XCTAssertEqual(demo.state.hello?.protocolVersion, WireProtocol.version)
        try acceptDisclaimer(demo)

        // Advanced has the Download page.
        try mode(demo, "advanced")
        try go(demo, "download")

        // Type into a field a character at a time while frames come in: no
        // frame takes back what was typed.
        var field = try XCTUnwrap(demo.window?.field("product-type"))
        demo.type("", into: field)
        var typed = ""
        for character in "RM-976" {
            typed.append(character)
            field = try XCTUnwrap(demo.window?.field("product-type"))
            demo.type(typed, into: field)
            demo.wait(0.015)
            XCTAssertEqual(demo.window?.field("product-type")?.text, typed)
        }
        try demo.answered()
        XCTAssertEqual(demo.window?.field("product-type")?.text, "RM-976")
        XCTAssertTrue(demo.state.pending.isEmpty)
        let held = demo.state.frame?.page.cards.flatMap(\.items).compactMap { item -> String? in
            if case .field(let data) = item, data.id == "product-type" { return data.text }
            return nil
        }
        XCTAssertEqual(held, ["RM-976"])

        // Start and confirm an operation on the simulated phone: the unlock of
        // its boot loader, through the assistant of Simple mode.
        try mode(demo, "simple")
        if demo.window?.log.shown == false, let toggle = demo.window?.log.toggle {
            // With the log shown, a failure tells what the backend said.
            demo.press(toggle)
            try demo.answered()
        }
        try go(demo, "unlock_assistant")
        let steps = try runAssistant(demo)
        XCTAssertTrue(steps.contains("2. Confirm"), "\(steps)")
        XCTAssertTrue(steps.contains("3. Working"), "\(steps)")
        XCTAssertEqual(steps.last, "4. Done")
        try demo.until("the end of the work on the phone") { demo.window?.busy == false }

        // Quit, and wait for the backend.
        XCTAssertEqual(demo.errors, [])
        demo.backend.quit()
        try demo.until("the end") { demo.ended != nil }
        XCTAssertEqual(demo.ended?.exitCode, 0)
        XCTAssertEqual(demo.ended?.requested, true)
    }

    func testExitOnTheDisclaimerAsksThisSideToQuit() throws {
        let demo = try demo("--demo-unlocked")
        defer { demo.backend.kill() }
        try demo.until("the first frame") { demo.window != nil }
        let exit = try XCTUnwrap(demo.window?.disclaimer?.buttons.first { $0.id == "exit" })
        demo.press(exit)
        try demo.until("the request to quit") { !demo.chores.isEmpty }
        XCTAssertEqual(demo.chores, [.quit])
        demo.backend.quit()
        try demo.until("the end") { demo.ended != nil }
        XCTAssertEqual(demo.ended?.exitCode, 0)
    }

    func testEveryPageOfTheDemoIsShownWithoutAnythingUnknown() throws {
        let demo = try demo("--demo")
        defer { demo.backend.kill() }
        try acceptDisclaimer(demo)
        for modeID in ["simple", "advanced"] {
            try mode(demo, modeID)
            let pages = try XCTUnwrap(demo.window?.sidebarItems.map(\.pageID))
            XCTAssertGreaterThanOrEqual(pages.count, 3)
            for page in pages {
                try go(demo, page)
                try demo.until("the page \(page) to settle") { demo.window?.busy == false }
                demo.wait(0.3)
                let window = try XCTUnwrap(demo.window)
                XCTAssertEqual(window.unknowns, [], page)
                XCTAssertEqual(Unknowns.in(try XCTUnwrap(demo.state.frame)), [], page)
                XCTAssertFalse(window.page.cards.isEmpty, page)
            }
        }
        // The About page gives the credits for the About panel.
        XCTAssertEqual(demo.state.credits?.name, "Windows Phone Internals")
        XCTAssertFalse(demo.state.credits?.links.isEmpty ?? true)
        XCTAssertEqual(demo.errors, [])
        demo.backend.quit()
        try demo.until("the end") { demo.ended != nil }
    }

    /// Goes through the assistant like a user who agrees to everything, and
    /// gives the steps it was at.
    private func runAssistant(_ demo: Recorder) throws -> [String] {
        var steps: [String] = []
        var pressed: Set<String> = []
        let started = Date()
        while true {
            XCTAssertLessThan(Date().timeIntervalSince(started), 180, "the assistant did not finish")
            if Date().timeIntervalSince(started) > 180 {
                throw Timeout()
            }
            try demo.answered()
            let window = try XCTUnwrap(demo.window)
            let current = window.allItems.lazy.compactMap { item -> String? in
                if case .steps(let model) = item { return model.steps.first(where: \.current)?.label }
                return nil
            }.first
            if let current, steps.last != current {
                steps.append(current)
            }
            if window.card("finished") != nil {
                return steps
            }
            if let sheet = window.sheet, let answer = sheet.firstAnswer {
                demo.press(answer)
                continue
            }
            if window.band == nil, window.card("confirm") != nil {
                let read = try XCTUnwrap(window.check("read", in: "confirm"))
                let answer = try XCTUnwrap(window.buttons("answer", in: "confirm"))
                let start = try XCTUnwrap(answer.buttons.first { $0.id == "start" })
                if !read.checked {
                    // Not before the box is ticked; the reason is a text next
                    // to the button already, so the row does not say it again.
                    XCTAssertFalse(start.enabled)
                    XCTAssertNotNil(start.tooltip)
                    XCTAssertNil(answer.reason)
                    demo.tick(true, box: read)
                    continue
                }
                if start.enabled {
                    demo.press(start)
                    continue
                }
            } else if window.band == nil, let summary = window.card("summary") {
                let next = summary.items.compactMap { item -> ButtonModel? in
                    if case .buttons(let row) = item { return row.buttons.first }
                    return nil
                }.first
                if let next, next.enabled {
                    demo.press(next)
                    continue
                }
                // What a missing line offers that needs no file panel, each
                // once.
                let entries = window.allItems.compactMap { item -> ChecklistModel? in
                    if case .checklist(let model) = item { return model }
                    return nil
                }.first?.entries ?? []
                var solved = false
                for entry in entries where entry.symbol == "xmark.circle.fill" || entry.symbol == "circle.dashed" {
                    for button in entry.buttons
                    where button.enabled && button.action.kind == "command"
                        && !button.label.lowercased().contains("again")
                        && pressed.insert(entry.id + "/" + button.label).inserted
                    {
                        demo.press(button)
                        solved = true
                        break
                    }
                    if solved {
                        break
                    }
                }
                if solved {
                    continue
                }
            }
            demo.wait(0.1)
        }
    }
}
