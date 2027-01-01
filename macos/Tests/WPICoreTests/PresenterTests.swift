import Foundation
import XCTest

@testable import WPICore

final class PresenterTests: XCTestCase {
    func testTheDisclaimerTakesTheWindowAndReturnContinues() throws {
        let window = try Fixtures.window("disclaimer")
        let disclaimer = try XCTUnwrap(window.disclaimer)
        XCTAssertNil(window.sheet)
        XCTAssertNil(window.band)
        XCTAssertEqual(disclaimer.placement, .fullWindow)
        XCTAssertNil(disclaimer.close)
        // Mac order: the answer of the keyboard at the trailing end.
        XCTAssertEqual(disclaimer.buttons.map(\.id), ["exit", "continue"])
        XCTAssertEqual(disclaimer.buttons.map(\.isDefault), [false, true])
        XCTAssertEqual(disclaimer.buttons.map(\.isCancel), [false, false])
        XCTAssertEqual(disclaimer.firstAnswer?.id, "continue")
        guard case .doc(let doc)? = disclaimer.items.first else {
            return XCTFail("the disclaimer is a doc")
        }
        guard case .heading(let heading)? = doc.blocks.first?.kind else {
            return XCTFail("it starts with its heading")
        }
        XCTAssertEqual(heading, "Disclaimer and warning!")
        XCTAssertEqual(doc.blocks.map(\.id), Array(0..<doc.blocks.count))
    }

    func testAConfirmationIsASheetWhereNeitherKeyLandsOnTheDangerousAnswer() throws {
        let window = try Fixtures.window("confirmation")
        let sheet = try XCTUnwrap(window.sheet)
        XCTAssertEqual(sheet.placement, .sheet)
        XCTAssertEqual(sheet.id, "confirmation/confirm-flash")
        XCTAssertEqual(sheet.title, "Flash original FFU")
        XCTAssertNil(sheet.titleSymbol)
        XCTAssertEqual(sheet.buttons.map(\.id), ["cancel", "confirm"])
        XCTAssertEqual(sheet.buttons.map(\.look), [.bordered, .destructive])
        XCTAssertEqual(sheet.buttons.map(\.isDefault), [false, false])
        // Escape answers Cancel, which sends what closing sends.
        XCTAssertEqual(sheet.buttons.map(\.isCancel), [true, false])
        guard case .text(let path)? = sheet.items.last else {
            return XCTFail("the image is named")
        }
        XCTAssertEqual(path.font, .monospace)
    }

    func testAResultLandsOnOKAndShowsHowItEnded() throws {
        let sheet = try XCTUnwrap(try Fixtures.window("result").sheet)
        XCTAssertEqual(sheet.kind, .result)
        XCTAssertEqual(sheet.titleSymbol, "checkmark.circle.fill")
        XCTAssertEqual(sheet.titleTint, .green)
        XCTAssertEqual(sheet.buttons.map(\.id), ["ok"])
        XCTAssertTrue(sheet.buttons[0].isDefault)
        XCTAssertFalse(sheet.buttons[0].isCancel)
        XCTAssertEqual(sheet.buttons[0].look, .prominent)
    }

    func testTheRunningOperationIsABandWithItsProgress() throws {
        let window = try Fixtures.window("operation")
        XCTAssertNil(window.sheet)
        let band = try XCTUnwrap(window.band)
        XCTAssertEqual(band.placement, .band)
        XCTAssertEqual(band.buttons.map(\.id), ["cancel"])
        XCTAssertFalse(band.buttons[0].isDefault)
        let progress = band.items.compactMap { item -> ProgressModel? in
            if case .progress(let model) = item { return model }
            return nil
        }.first
        XCTAssertEqual(progress?.fraction ?? 0, 0.402, accuracy: 0.0001)
        XCTAssertEqual(progress?.percent, "40%")
        guard case .text(let rule)? = band.items.last else {
            return XCTFail("the rule is a text")
        }
        XCTAssertEqual(rule.font, .hint)
        XCTAssertEqual(rule.tint, .secondary, "a hint steps back")
    }

    func testTheChecklistAndTheStepsHaveSymbolsForTheirStates() throws {
        let window = try Fixtures.window("unlock-assistant-check")
        let checklist = try XCTUnwrap(
            window.allItems.compactMap { item -> ChecklistModel? in
                if case .checklist(let model) = item { return model }
                return nil
            }.first)
        let byID = Dictionary(uniqueKeysWithValues: checklist.entries.map { ($0.id, $0) })
        XCTAssertEqual(byID["phone"]?.symbol, "checkmark.circle.fill")
        XCTAssertEqual(byID["phone"]?.tint, .green)
        XCTAssertEqual(byID["phone"]?.stateTint, .secondary, "the symbol has the colour")
        XCTAssertEqual(Look.checkStateTint(.missing, required: true), .red)
        XCTAssertEqual(Look.checkStateTint(.missing, required: false), .secondary)
        XCTAssertEqual(byID["donor-ffu"]?.symbol, "minus.circle")
        XCTAssertEqual(byID["donor-ffu"]?.stateLabel, "Not needed")
        XCTAssertEqual(byID["phone-read"]?.help?.name, "Flash mode")
        XCTAssertEqual(byID["phone-read"]?.buttons.map(\.label), ["Read again"])
        XCTAssertNil(byID["phone"]?.progress)

        XCTAssertEqual(Look.check(.missing, required: true).symbol, "xmark.circle.fill")
        XCTAssertEqual(Look.check(.missing, required: false).symbol, "circle.dashed")
        XCTAssertNil(Look.check(.checking, required: true).symbol, "a spinner stands in")
        XCTAssertEqual(Look.check(.unknown, required: false).symbol, "questionmark.circle")

        let steps = try XCTUnwrap(
            window.allItems.compactMap { item -> StepsModel? in
                if case .steps(let model) = item { return model }
                return nil
            }.first)
        XCTAssertEqual(steps.steps.map(\.label), ["1. Check", "2. Confirm", "3. Working", "4. Done"])
        // The number goes into the circle of the step and the name next to it.
        XCTAssertEqual(steps.steps.map(\.number), ["1", "2", "3", "4"])
        XCTAssertEqual(steps.steps.map(\.name), ["Check", "Confirm", "Working", "Done"])
        XCTAssertEqual(steps.steps.map(\.current), [true, false, false, false])
        XCTAssertEqual(steps.steps.map(\.done), [false, false, false, false])
        let plain = StepModel(id: "x", label: "v1.2 of it", current: false, done: true)
        XCTAssertNil(plain.number, "only a number in front counts")
        XCTAssertEqual(plain.name, "v1.2 of it")

        guard case .text(let intro)? = window.card("assistant")?.items.first else {
            return XCTFail("the assistant starts with a text")
        }
        XCTAssertEqual(intro.help?.name, "Boot loader")
        XCTAssertTrue(intro.help?.tooltip.hasPrefix("Boot loader: The first program") ?? false)
    }

    func testTheSidebarHasSectionsSymbolsAndShortcuts() throws {
        let simple = try Fixtures.window("home-phone")
        XCTAssertEqual(simple.sidebar.count, 1)
        XCTAssertNil(simple.sidebar[0].title)
        XCTAssertEqual(simple.sidebarItems.map(\.symbol).first, "house")
        XCTAssertEqual(simple.sidebarItems.map(\.shortcut), [1, 2, 3, 4, 5, 6])
        XCTAssertEqual(simple.selection, "pages/home")
        XCTAssertEqual(simple.title, "Home")
        XCTAssertEqual(simple.appTitle, "Windows Phone Internals")
        XCTAssertEqual(simple.subtitle, "Lumia 630 in Normal (Windows Phone OS) mode")
        XCTAssertEqual(simple.mode.options.map(\.label), ["Simple", "Advanced"])
        XCTAssertTrue(simple.mode.help.contains("Advanced: Every page"))
        XCTAssertEqual(simple.badges.map(\.text), ["DEMO: simulated phone"])
        XCTAssertEqual(simple.badges.map(\.tint), [.orange])

        let advanced = try Fixtures.window("download-running", administrator: true)
        XCTAssertEqual(advanced.sidebar.map(\.title), ["General", "Phone", "Unlock", "Platform", "Help"])
        XCTAssertEqual(advanced.sidebarItems.count, 14)
        XCTAssertEqual(advanced.sidebarItems.compactMap(\.shortcut), Array(1...9))
        XCTAssertNil(advanced.sidebarItems.last?.shortcut)
        XCTAssertEqual(advanced.selection, "platform/download")
        XCTAssertEqual(advanced.sidebarItem(page: "flash")?.symbol, "bolt")
        XCTAssertEqual(advanced.badges.last?.symbol, Symbol.administrator)
        XCTAssertEqual(advanced.badges.last?.text, Texts.administratorBadge)
        XCTAssertEqual(Set(advanced.sidebarItems.map(\.id)).count, 14, "the ids are unique in the whole sidebar")
    }

    func testTheKeysOfControlsAreTheirPlaceInTheFrame() throws {
        let window = try Fixtures.window("download-running")
        let field = try XCTUnwrap(window.field("product-type"))
        XCTAssertTrue(field.key.hasPrefix("page/download/"), field.key)
        XCTAssertTrue(field.key.hasSuffix("/product-type"), field.key)
        XCTAssertEqual(field.label, "Product type", "without the colon")

        // Every item has an id that SwiftUI can use, unique among its
        // neighbours.
        for card in window.page.cards {
            XCTAssertEqual(Set(card.items.map(\.id)).count, card.items.count, card.id)
        }
        let lists = window.allItems.compactMap { item -> ListModel? in
            if case .list(let model) = item { return model }
            return nil
        }
        XCTAssertFalse(lists.isEmpty)
        for list in lists {
            XCTAssertEqual(Set(list.rows.map(\.id)).count, list.rows.count)
        }
        let rowChecks = window.allItems.compactMap { item -> CheckModel? in
            if case .check(let model) = item, model.id == "select" { return model }
            return nil
        }
        XCTAssertGreaterThan(rowChecks.count, 1)
        XCTAssertEqual(Set(rowChecks.map(\.key)).count, rowChecks.count, "boxes in rows of a list differ by key")
    }

    func testAReasonIsSaidOnceWhenATextNextToTheButtonsSaysItAlready() {
        let why = "Tick \"I have read this\" first."
        let start = ActionButton(
            id: "start", label: "Unlock", hint: nil, enabled: false, whyDisabled: why, role: .main,
            action: FrameAction(json: .object(["kind": .string("command")])))
        let back = ActionButton(
            id: "back", label: "Back", hint: "Goes back", enabled: true, whyDisabled: nil, role: .normal,
            action: FrameAction(json: .object(["kind": .string("command")])))
        let row = Item.buttons(ButtonsItem(id: "answer", buttons: [start, back]))
        let hint = Item.text(TextItem(id: "blocked", text: why, role: .hint, tone: .plain, help: nil))

        let presenter = Presenter()
        guard case .buttons(let alone)? = presenter.items([row], prefix: "p").first else {
            return XCTFail("a row of buttons")
        }
        XCTAssertEqual(alone.reason, why)
        guard case .buttons(let twice)? = presenter.items([hint, row], prefix: "p").last else {
            return XCTFail("a row of buttons")
        }
        XCTAssertNil(twice.reason)

        // The tooltip says why while the button cannot be used, and what it
        // does otherwise.
        XCTAssertEqual(alone.buttons.map(\.tooltip), [why, "Goes back"])
        XCTAssertEqual(alone.buttons.map(\.look), [.prominent, .bordered])
    }

    func testDetailsRememberWhetherTheyAreOpen() throws {
        let item = Item.details(
            DetailsItem(
                id: "more", title: "In detail",
                items: [.text(TextItem(id: "t", text: "x", role: .body, tone: .plain, help: nil))]))
        guard case .details(let closed)? = Presenter().items([item], prefix: "page/a/b").first else {
            return XCTFail("details")
        }
        XCTAssertFalse(closed.expanded)
        XCTAssertEqual(closed.key, "page/a/b/more")
        guard case .details(let open)? = Presenter(expanded: [closed.key]).items([item], prefix: "page/a/b").first
        else {
            return XCTFail("details")
        }
        XCTAssertTrue(open.expanded)
        XCTAssertEqual(open.items.map(\.itemID), ["t"])

        var state = ClientState()
        state.setExpanded(true, key: closed.key)
        XCTAssertEqual(state.expanded, [closed.key])
        state.setExpanded(false, key: closed.key)
        XCTAssertTrue(state.expanded.isEmpty)
    }

    func testTheLinksOfAParagraphLeadBackToTheirActions() throws {
        let first = FrameAction(json: .object(["kind": .string("open_url"), "url": .string("https://lumiadb.com")]))
        let second = FrameAction(
            json: .object(["kind": .string("command"), "command": .object(["navigate": .string("help")])]))
        let doc = DocItem(
            id: "d",
            blocks: [
                .para([
                    Span(text: "Read ", style: .plain, link: nil),
                    Span(text: "this", style: .bold, link: first),
                ]),
                .numbered([[Span(text: "then ", style: .italic, link: nil), Span(text: "that", style: .mono, link: second)]]),
                .code("wpi --help"),
            ])
        let model = Presenter().doc(doc)
        XCTAssertEqual(model.links, [first, second])
        XCTAssertEqual(model.action(for: DocLinks.url(for: 1)), second)
        XCTAssertNil(model.action(for: try XCTUnwrap(URL(string: "https://lumiadb.com"))))
        XCTAssertNil(model.action(for: DocLinks.url(for: 7)))

        guard case .paragraph(let paragraph) = model.blocks[0].kind else {
            return XCTFail("a paragraph")
        }
        XCTAssertEqual(String(paragraph.characters), "Read this")
        let runs = paragraph.runs.map { run in
            (String(paragraph[run.range].characters), run.link, run[SpanStyleAttribute.self])
        }
        XCTAssertEqual(runs.count, 2)
        XCTAssertEqual(runs[1].0, "this")
        XCTAssertEqual(runs[1].1, DocLinks.url(for: 0))
        XCTAssertEqual(runs[1].2, .bold)
        XCTAssertNil(runs[0].1)
        XCTAssertNil(runs[0].2)

        guard case .numbered(let entries) = model.blocks[1].kind else {
            return XCTFail("a numbered list")
        }
        XCTAssertEqual(entries.map(\.id), [0])
        let codeRun = entries[0].text.runs.first { $0.link != nil }
        XCTAssertEqual(codeRun?[SpanStyleAttribute.self], .mono)
        #if canImport(Darwin)
        XCTAssertEqual(codeRun?.inlinePresentationIntent, .code)
        #endif
        XCTAssertEqual(DocLinks.index(of: DocLinks.url(for: 12)), 12)
    }

    func testTheLogHasSymbolsForWarningsAndErrors() throws {
        var frame = try Fixtures.frame("home-phone")
        frame.log.shown = true
        frame.log.lines = [
            LogLine(time: "00:01", severity: .info, text: "Started"),
            LogLine(time: "00:02", severity: .warning, text: "Slow"),
            LogLine(time: "00:03", severity: .error, text: "Failed"),
        ]
        let log = Presenter().window(frame).log
        XCTAssertEqual(log.lines.map(\.id), [0, 1, 2])
        XCTAssertEqual(log.lines.map(\.symbol), [nil, "exclamationmark.triangle.fill", "xmark.octagon.fill"])
        XCTAssertEqual(log.lines.map(\.tint), [.primary, .orange, .red])
        XCTAssertEqual(log.toggle.label, "Show log")
        XCTAssertEqual(log.buttons.map(\.id), ["clear", "copy", "export"])
        XCTAssertEqual(log.buttons[1].tooltip, "Copy the whole log to the clipboard")
    }

    func testChoicesAreDrawnByTheirOptions() {
        func options(_ labels: [String]) -> [ChoiceOption] {
            labels.map { ChoiceOption(id: $0, label: $0, hint: nil) }
        }
        XCTAssertEqual(Look.choice(options(["Simple", "Advanced"])), .segmented)
        XCTAssertEqual(Look.choice(options(["a", "b", "c", "d"])), .radio)
        XCTAssertEqual(Look.choice(options(["A label that is far too long for a segment", "b"])), .radio)
        XCTAssertEqual(Look.choice(options((1...9).map(String.init))), .menu)
    }

    func testATextWithAToneShowsItWithASymbol() throws {
        let card = try XCTUnwrap(try Fixtures.window("operation").card("flash"))
        let texts = card.items.compactMap { item -> TextModel? in
            if case .text(let model) = item { return model }
            return nil
        }
        let byID = Dictionary(uniqueKeysWithValues: texts.map { ($0.id, $0) })
        XCTAssertEqual(byID["fit"]?.symbol, "checkmark.circle.fill")
        XCTAssertEqual(byID["fit"]?.tint, .green)
        XCTAssertNil(try XCTUnwrap(byID["phone-line"]).symbol, "a plain text has none")
    }

    func testSmallMappings() {
        XCTAssertEqual(Look.label("Product type:"), "Product type")
        XCTAssertEqual(Look.label("Folder : "), "Folder")
        XCTAssertEqual(Look.label("Plain"), "Plain")
        XCTAssertEqual(Look.percent(0.426), "43%")
        XCTAssertEqual(Look.percent(2), "100%")
        XCTAssertEqual(Look.percent(-1), "0%")
        XCTAssertEqual(Look.tint(.muted), .secondary)
        XCTAssertEqual(Look.button(.danger), .destructive)
        XCTAssertEqual(Look.button(.link), .link)
        XCTAssertEqual(Look.note(.warning).tinted, true)
        XCTAssertEqual(Look.note(.plain).tinted, false)
        XCTAssertEqual(Look.page("no_such_page"), Symbol.page)
        XCTAssertEqual(Look.toneSymbol(.bad), "xmark.octagon.fill")
    }

    func testTheCreditsComeFromTheAboutPage() throws {
        let credits = try XCTUnwrap(Credits.read(from: AboutPage.page))
        XCTAssertEqual(credits.name, "Windows Phone Internals")
        XCTAssertEqual(credits.version, "0.1.0 (Rust port, macos on aarch64)")
        XCTAssertEqual(credits.copyright, "Copyright 2014 by someone")
        XCTAssertEqual(credits.notes, ["Firmware comes from LumiaDB.", "Thanks to the testers."])
        XCTAssertEqual(credits.links, [CreditLink(name: "LumiaDB", url: "https://lumiadb.com")])
        XCTAssertNil(Credits.read(from: try Fixtures.frame("home-phone").page))
    }
}
