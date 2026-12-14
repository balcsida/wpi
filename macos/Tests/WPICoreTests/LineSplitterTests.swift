import XCTest

@testable import WPICore

final class LineSplitterTests: XCTestCase {
    func testLinesSplitAcrossPiecesComeOutWhole() {
        var splitter = LineSplitter()
        XCTAssertEqual(splitter.push(Array("{\"a\":".utf8)), [])
        XCTAssertEqual(splitter.push(Array("1}\n{\"b\"".utf8)), ["{\"a\":1}"])
        XCTAssertEqual(splitter.push(Array(":2}\n".utf8)), ["{\"b\":2}"])
        XCTAssertEqual(splitter.push(Array<UInt8>()), [])
    }

    func testSeveralLinesInOnePieceComeOutInOrder() {
        var splitter = LineSplitter()
        XCTAssertEqual(splitter.push(Array("one\ntwo\r\n\nthree\nfour".utf8)), ["one", "two", "", "three"])
        XCTAssertEqual(splitter.push(Array("\n".utf8)), ["four"])
    }

    func testAByteAtATimeGivesTheSameLines() {
        let text = "{\"type\":\"hello\"}\nÄrvíztűrő tükörfúrógép 🔧\nlast\n"
        var splitter = LineSplitter()
        var lines: [String] = []
        for byte in Array(text.utf8) {
            lines.append(contentsOf: splitter.push([byte]))
        }
        XCTAssertEqual(lines, ["{\"type\":\"hello\"}", "Ärvíztűrő tükörfúrógép 🔧", "last"])
    }

    func testACharacterCutInTwoByThePiecesIsWholeAgain() {
        let bytes = Array("é🔧\n".utf8)
        var splitter = LineSplitter()
        XCTAssertEqual(splitter.push(bytes[0..<1]), [])
        XCTAssertEqual(splitter.push(bytes[1..<3]), [])
        XCTAssertEqual(splitter.push(bytes[3...]), ["é🔧"])
    }

    func testBytesThatAreNotUTF8DoNotStopTheStream() {
        var splitter = LineSplitter()
        let lines = splitter.push([0xFF, 0xFE, UInt8(ascii: "\n"), UInt8(ascii: "o"), UInt8(ascii: "k"), UInt8(ascii: "\n")])
        XCTAssertEqual(lines.count, 2)
        XCTAssertEqual(lines[1], "ok")
    }

    func testALineThatIsTooLongIsLeftOutAndCounted() {
        var splitter = LineSplitter(maxLineBytes: 8)
        XCTAssertEqual(splitter.push(Array("short\n0123".utf8)), ["short"])
        XCTAssertEqual(splitter.push(Array("456789".utf8)), [])
        XCTAssertEqual(splitter.dropped, 0)
        XCTAssertEqual(splitter.push(Array("abc\nnext\n".utf8)), ["next"])
        XCTAssertEqual(splitter.dropped, 1)
    }
}
