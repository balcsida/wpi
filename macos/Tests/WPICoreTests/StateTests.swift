import Foundation
import XCTest

@testable import WPICore

/// A backend that only counts: every send gets the next `seq`.
final class Counter {
    var sent: [(FrameAction, ActionValue?)] = []
    var closed = false

    var send: Sender {
        { action, value in
            if self.closed {
                return 0
            }
            self.sent.append((action, value))
            return UInt64(self.sent.count)
        }
    }
}

/// The frame with the text of a field changed, as the backend would hold it.
func changing(_ frame: Frame, field id: String, to text: String) -> Frame {
    var changed = frame
    changed.page.cards = frame.page.cards.map { card in
        var card = card
        card.items = card.items.map { item in
            if case .field(var field) = item, field.id == id {
                field.text = text
                return .field(field)
            }
            return item
        }
        return card
    }
    return changed
}

final class SeqRuleTests: XCTestCase {
    func testAFrameOlderThanTheLastChangeLeavesTheTextAlone() throws {
        let start = try Fixtures.frame("download-running")
        var state = ClientState()
        let backend = Counter()
        _ = state.take(.frame(seq: 0, frame: start))
        let field = try XCTUnwrap(state.window()?.field("product-type"))
        XCTAssertEqual(field.text, "RM-976")

        state.type("RM-9", into: field, send: backend.send)
        XCTAssertEqual(backend.sent.count, 1)
        XCTAssertEqual(backend.sent[0].1, .text("RM-9"))
        XCTAssertEqual(state.window()?.field("product-type")?.text, "RM-9", "shown at once")

        // A frame built before the change arrived: the text stays, the rest
        // is taken.
        var older = changing(start, field: "product-code", to: "059V1R9")
        older.phoneLine.text = "Something else"
        _ = state.take(.frame(seq: 0, frame: older))
        XCTAssertEqual(state.window()?.field("product-type")?.text, "RM-9")
        XCTAssertEqual(state.window()?.field("product-code")?.text, "059V1R9")
        XCTAssertEqual(state.window()?.subtitle, "Something else")

        // Typing on; the answer to the first change comes meanwhile.
        state.type("RM-97", into: try XCTUnwrap(state.window()?.field("product-type")), send: backend.send)
        _ = state.take(.frame(seq: 1, frame: changing(start, field: "product-type", to: "RM-9")))
        XCTAssertEqual(state.window()?.field("product-type")?.text, "RM-97")

        // The answer to the last change: from now on the frame says it, also
        // when the backend changed the text itself.
        _ = state.take(.frame(seq: 2, frame: changing(start, field: "product-type", to: "RM-970")))
        XCTAssertEqual(state.window()?.field("product-type")?.text, "RM-970")
        XCTAssertTrue(state.pending.isEmpty)
    }

    func testTheSameTextIsNotSentTwiceAndNothingIsKeptWhenNothingWasSent() throws {
        var state = ClientState()
        let backend = Counter()
        _ = state.take(.frame(seq: 0, frame: try Fixtures.frame("download-running")))
        let field = try XCTUnwrap(state.window()?.field("product-type"))
        state.type(field.text, into: field, send: backend.send)
        XCTAssertTrue(backend.sent.isEmpty)

        backend.closed = true
        state.type("RM-1", into: field, send: backend.send)
        XCTAssertTrue(state.pending.isEmpty)
        XCTAssertEqual(state.window()?.field("product-type")?.text, "RM-976")
    }

    func testABoxAChoiceThePageAndTheModeShowTheUsersChangeUntilTheAnswer() throws {
        let start = try Fixtures.frame("download-running")
        var state = ClientState()
        let backend = Counter()
        _ = state.take(.frame(seq: 0, frame: start))
        let window = try XCTUnwrap(state.window())

        let box = try XCTUnwrap(
            window.allItems.lazy.compactMap { item -> CheckModel? in
                if case .check(let model) = item { return model }
                return nil
            }.first)
        state.tick(!box.checked, box: box, send: backend.send)
        let ticked = state.window()?.allItems.compactMap { item -> CheckModel? in
            if case .check(let model) = item, model.key == box.key { return model }
            return nil
        }.first
        XCTAssertEqual(ticked?.checked, !box.checked)

        // Simple or Advanced, and the option that is chosen already.
        let mode = window.mode
        let current = try XCTUnwrap(mode.selected)
        state.chooseMode(current, mode: mode, send: backend.send)
        XCTAssertEqual(backend.sent.count, 1, "the chosen option sends nothing")
        state.chooseMode(1 - current, mode: mode, send: backend.send)
        XCTAssertEqual(backend.sent.last?.1, .index(1 - current))
        XCTAssertEqual(state.window()?.mode.selected, 1 - current)

        // A page: marked at once, and a frame from before does not move the
        // mark back.
        let home = try XCTUnwrap(window.sidebarItem(page: "home"))
        state.navigate(to: home, from: window.selection, send: backend.send)
        let navigated = backend.sent.count
        XCTAssertEqual(state.window()?.selection, home.id)
        _ = state.take(.frame(seq: 2, frame: start))
        XCTAssertEqual(state.window()?.selection, home.id)
        state.navigate(to: home, from: state.window()?.selection, send: backend.send)
        XCTAssertEqual(backend.sent.count, navigated, "the page that is shown is not sent again")

        _ = state.take(.frame(seq: UInt64(navigated), frame: start))
        XCTAssertTrue(state.pending.isEmpty)
        XCTAssertEqual(state.window()?.selection, window.selection, "the frame says it now")
        XCTAssertEqual(state.window()?.mode.selected, current)
    }

    func testAnOverlayIsClosedOnceAndOnlyWhenItCanBe() throws {
        var state = ClientState()
        let backend = Counter()
        _ = state.take(.frame(seq: 0, frame: try Fixtures.frame("confirmation")))
        let sheet = try XCTUnwrap(state.window()?.sheet)
        state.close(sheet, send: backend.send)
        state.close(sheet, send: backend.send)
        XCTAssertEqual(backend.sent.count, 1)
        XCTAssertEqual(backend.sent[0].0, sheet.close)
        _ = state.take(.frame(seq: 1, frame: try Fixtures.frame("confirmation")))
        state.close(sheet, send: backend.send)
        XCTAssertEqual(backend.sent.count, 2, "once the frame answered, it can be sent again")

        _ = state.take(.frame(seq: 2, frame: try Fixtures.frame("operation")))
        let band = try XCTUnwrap(state.window()?.band)
        XCTAssertNil(band.close)
        state.close(band, send: backend.send)
        XCTAssertEqual(backend.sent.count, 2)
    }

    func testARequestToRestartThePhoneIsToldOnce() throws {
        var state = ClientState()
        XCTAssertEqual(state.take(.frame(seq: 0, frame: try Fixtures.frame("operation"))), [])

        let asking = try Fixtures.frame("operation-restart")
        let attention = try XCTUnwrap(asking.attention)
        XCTAssertEqual(attention.title, "Restart the phone now")
        XCTAssertTrue(attention.text.hasPrefix("Hold the power button"))
        let told: [Chore] = [.askAttention(title: attention.title, text: attention.text)]
        XCTAssertEqual(state.take(.frame(seq: 1, frame: asking)), told)
        XCTAssertEqual(state.take(.frame(seq: 2, frame: asking)), [], "the same request is not told again")

        var next = asking
        next.attention?.serial += 1
        XCTAssertEqual(state.take(.frame(seq: 3, frame: next)), told, "the next request is")

        XCTAssertEqual(state.take(.frame(seq: 4, frame: try Fixtures.frame("operation"))), [.endAttention])
        XCTAssertEqual(state.take(.frame(seq: 5, frame: try Fixtures.frame("result"))), [])

        // A backend that ends while it asks takes the request with it.
        _ = state.take(.frame(seq: 6, frame: next))
        XCTAssertEqual(state.take(.frame(seq: 7, frame: asking)), told)
        XCTAssertEqual(state.take(.ended(BackendEnd(exitCode: 1, requested: false, diagnostics: ""))), [.endAttention])
    }

    func testEffectsBecomeChores() throws {
        var state = ClientState()
        XCTAssertEqual(state.take(.effect(.copy("log"))), [.copy("log")])
        XCTAssertEqual(state.take(.effect(.openURL("https://lumiadb.com"))), [.openURL("https://lumiadb.com")])
        XCTAssertEqual(state.take(.effect(.quit)), [.quit])
        XCTAssertEqual(state.take(.effect(.useAdministratorRights)), [.useAdministratorRights])
        let dialog = FileDialog(
            mode: .open, title: "Select an FFU",
            filters: [FileFilter(name: "FFU", extensions: ["ffu", "FFU"]), FileFilter(name: "Bin", extensions: ["bin"])],
            fileName: nil)
        let then = FrameAction(json: .object(["kind": .string("input"), "input": .string("flash_image")]))
        guard case .pickFile(let plan, let action) = state.take(.effect(.pickFile(dialog, then: then))).first else {
            return XCTFail("a file panel")
        }
        XCTAssertEqual(plan.extensions, ["ffu", "bin"])
        XCTAssertEqual(plan.title, "Select an FFU")
        XCTAssertEqual(action, then)

        let unknown = state.take(.effect(.unknown(kind: "dance", json: .null)))
        XCTAssertEqual(unknown, [.report(Texts.unknownEffect("dance"))])
        XCTAssertEqual(state.take(.error("The line is not a message")), [.report("The line is not a message")])
        XCTAssertEqual(state.problems.count, 2)
        XCTAssertEqual(state.take(.hello(protocolVersion: 2, version: "9")), [.report(Texts.otherProtocol(2))])

        let end = BackendEnd(exitCode: 0, requested: true, diagnostics: "")
        XCTAssertEqual(state.take(.ended(end)), [])
        XCTAssertEqual(state.end, end)
        state.reset()
        XCTAssertNil(state.end)
        XCTAssertNil(state.frame)
    }

    func testAFilePanelForAnyFileOrAFolderHasNoExtensions() {
        let any = FileDialog(
            mode: .open, title: "Any", filters: [FileFilter(name: "All", extensions: ["*"])], fileName: nil)
        XCTAssertEqual(FilePanelPlan(any).extensions, [])
        let none = FileDialog(mode: .save, title: "Save", filters: [], fileName: "Partitions.xml")
        XCTAssertEqual(FilePanelPlan(none).extensions, [])
        XCTAssertEqual(FilePanelPlan(none).suggestedName, "Partitions.xml")
        let folder = FileDialog(
            mode: .folder, title: "Folder", filters: [FileFilter(name: "x", extensions: ["x"])], fileName: nil)
        XCTAssertEqual(FilePanelPlan(folder).extensions, [])
    }

    func testTheAboutPanelWaitsForTheAboutPage() throws {
        var state = ClientState()
        let backend = Counter()
        _ = state.take(.hello(protocolVersion: 1, version: "0.1.0-test"))
        // Simple mode has no About page in the sidebar.
        _ = state.take(.frame(seq: 0, frame: try Fixtures.frame("home-phone")))
        XCTAssertEqual(
            state.askForAbout(send: backend.send),
            Credits.minimal(name: "Windows Phone Internals", version: "0.1.0-test"))
        XCTAssertTrue(backend.sent.isEmpty)

        // Advanced has it: the page is asked for, and its frame brings the
        // panel.
        let advanced = try Fixtures.frame("download-running")
        _ = state.take(.frame(seq: 0, frame: advanced))
        XCTAssertNil(state.askForAbout(send: backend.send))
        XCTAssertEqual(backend.sent.count, 1)
        XCTAssertEqual(state.window()?.selection, "help/about")

        var about = advanced
        about.page = AboutPage.page
        let chores = state.take(.frame(seq: 1, frame: about))
        XCTAssertEqual(chores, [.showAbout(try XCTUnwrap(Credits.read(from: AboutPage.page)))])
        // Seen once, the credits are at hand.
        XCTAssertNotNil(state.askForAbout(send: backend.send))
        XCTAssertEqual(backend.sent.count, 1)
    }
}

/// An About page in the shape the backend sends.
enum AboutPage {
    static let page = Page(
        id: "about", title: "About",
        cards: [
            Card(
                id: "about", title: nil,
                items: [
                    .doc(DocItem(id: "title", blocks: [.heading("Windows Phone Internals")])),
                    .text(
                        TextItem(
                            id: "version", text: "Version 0.1.0 (Rust port, macos on aarch64)", role: .body,
                            tone: .plain, help: nil)),
                    .doc(
                        DocItem(
                            id: "text",
                            blocks: [
                                .para([Span(text: "Copyright 2014 by someone", style: .plain, link: nil)]),
                                .para([
                                    Span(text: "Firmware comes from ", style: .plain, link: nil),
                                    Span(
                                        text: "LumiaDB", style: .plain,
                                        link: FrameAction(
                                            json: .object([
                                                "kind": .string("open_url"), "url": .string("https://lumiadb.com"),
                                            ]))),
                                    Span(text: ".", style: .plain, link: nil),
                                ]),
                                .para([Span(text: "This software uses the following libraries:", style: .plain, link: nil)]),
                                .bullets([[Span(text: "egui", style: .plain, link: nil)]]),
                                .para([Span(text: "Thanks to the testers.", style: .plain, link: nil)]),
                            ])),
                ])
        ])
}
