import Foundation
import XCTest

@testable import WPICore

/// How the items of a page are arranged, before any view draws them.
final class LayoutTests: XCTestCase {
    func testNamedRowsThatFollowEachOtherAreOneForm() throws {
        let window = try Fixtures.window("download-running")
        let items = try XCTUnwrap(window.card("search")).items
        let groups = ItemGroup.groups(of: items)

        let forms = groups.compactMap { group -> [ItemModel]? in
            if case .form(let rows) = group { return rows }
            return nil
        }
        // The two fields stand together; the folder comes later, after a
        // box and its hint, and is a form of its own.
        XCTAssertEqual(forms.map { $0.compactMap(\.formLabel) }, [["Product type", "Product code"], ["Download folder"]])

        // Nothing is lost and nothing changes its place.
        let flat = groups.flatMap { group -> [ItemModel] in
            switch group {
            case .single(let item): return [item]
            case .form(let rows): return rows
            }
        }
        XCTAssertEqual(flat, items)
        XCTAssertEqual(Set(groups.map(\.id)).count, groups.count, "every group has an id of its own")
        XCTAssertEqual(ItemGroup.groups(of: []), [])
    }

    func testOnlyRowsWithANameBelongToAForm() throws {
        let window = try Fixtures.window("download-running")
        let items = try XCTUnwrap(window.card("search")).items
        for item in items {
            switch item {
            case .field, .file:
                XCTAssertNotNil(item.formLabel)
            default:
                XCTAssertNil(item.formLabel, "\(item.kind) is no row of a form")
            }
        }
        XCTAssertEqual(items.filter(\.isButtons).count, 1)
    }

    func testAPageWithSeveralMainButtonsSaysSo() throws {
        // The assistant has one way on.
        XCTAssertEqual(try Fixtures.window("unlock-assistant-check").page.mainButtonCount, 1)
        // Home has a main button for every task: none of them is the next
        // thing to do, so the app draws them like the others.
        XCTAssertGreaterThan(try Fixtures.window("home-phone").page.mainButtonCount, 1)
        XCTAssertGreaterThan(try Fixtures.window("download-running").page.mainButtonCount, 1)
    }

    func testOnlyAConfirmationWithADangerousAnswerGetsTheCautionSign() throws {
        XCTAssertTrue(try XCTUnwrap(try Fixtures.window("confirmation").sheet).asksForDanger)
        XCTAssertFalse(try XCTUnwrap(try Fixtures.window("result").sheet).asksForDanger)
        XCTAssertFalse(try XCTUnwrap(try Fixtures.window("disclaimer").disclaimer).asksForDanger)
        XCTAssertEqual(Symbol.caution, "exclamationmark.triangle.fill")
    }
}
