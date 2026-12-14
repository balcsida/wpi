import Foundation
import XCTest

@testable import WPICore

final class ProtocolTests: XCTestCase {
    func testEveryFixtureDecodesWithoutUnknownsAndEncodesBackToEqualJSON() throws {
        for name in Fixtures.names {
            let text = try Fixtures.text(name)
            let frame = try JSONDecoder().decode(Frame.self, from: Data(text.utf8))
            XCTAssertEqual(Unknowns.in(frame), [], name)

            let encoder = JSONEncoder()
            let back = try JSONDecoder().decode(JSONValue.self, from: encoder.encode(frame))
            let original = try JSONValue.parse(text)
            XCTAssertEqual(back, original, "\(name) does not encode back to the same JSON")
        }
    }

    func testEveryActionOfAFixtureIsSentAsTheJSONItCameWith() throws {
        for name in Fixtures.names {
            let raw = try JSONValue.parse(Fixtures.text(name))
            let frame = try Fixtures.frame(name)
            let given = Set(Actions.in(raw).map { $0.encoded() })
            let typed = Actions.in(frame)
            XCTAssertFalse(typed.isEmpty, name)
            XCTAssertEqual(Set(typed.map { $0.json.encoded() }), given, name)
            for (place, action) in typed.enumerated() {
                let line = WireProtocol.actionLine(seq: UInt64(place + 1), action: action, value: nil)
                let parsed = try JSONValue.parse(line)
                XCTAssertEqual(
                    parsed,
                    .object(["type": .string("action"), "seq": .int(Int64(place + 1)), "action": action.json]),
                    "\(name): \(line)")
                XCTAssertFalse(line.contains("\n"))
            }
        }
    }

    func testAnActionLineCarriesTheValueOfTheControl() throws {
        let frame = try Fixtures.frame("download-running")
        let field = try XCTUnwrap(Presenter().window(frame).field("product-type"))
        let line = WireProtocol.actionLine(seq: 7, action: field.action, value: .text("RM-976"))
        XCTAssertEqual(
            try JSONValue.parse(line),
            try JSONValue.parse(
                #"{"type":"action","seq":7,"action":{"kind":"input","input":"product_type"},"value":{"text":"RM-976"}}"#
            ))
        let values: [(ActionValue, String)] = [
            (.flag(true), #"{"flag":true}"#),
            (.index(1), #"{"index":1}"#),
            (.path("/tmp/a b/c.ffu"), #"{"path":"/tmp/a b/c.ffu"}"#),
        ]
        for (value, json) in values {
            let line = WireProtocol.actionLine(seq: 1, action: field.action, value: value)
            XCTAssertEqual(try JSONValue.parse(line)["value"], try JSONValue.parse(json))
            // A path keeps its slashes as they are.
            XCTAssertFalse(line.contains("\\/"))
        }
        XCTAssertEqual(try JSONValue.parse(WireProtocol.quitLine), .object(["type": .string("quit")]))
    }

    func testTheLinesOfTheBackendAreRead() throws {
        XCTAssertEqual(
            try WireProtocol.read(#"{"type":"hello","protocol":1,"version":"0.1.0"}"#),
            .hello(protocolVersion: 1, version: "0.1.0"))
        XCTAssertEqual(try WireProtocol.read(#"{"type":"error","message":"no"}"#), .error("no"))
        XCTAssertEqual(try WireProtocol.read(#"{"type":"dance"}"#), .unknown(type: "dance"))
        XCTAssertThrowsError(try WireProtocol.read("this is not JSON"))

        let effects: [(String, Effect)] = [
            (#"{"kind":"quit"}"#, .quit),
            (#"{"kind":"use_administrator_rights"}"#, .useAdministratorRights),
            (#"{"kind":"copy","text":"x"}"#, .copy("x")),
            (#"{"kind":"open_url","url":"https://lumiadb.com"}"#, .openURL("https://lumiadb.com")),
        ]
        for (json, effect) in effects {
            XCTAssertEqual(try WireProtocol.read(#"{"type":"effect","effect":"# + json + "}"), .effect(effect))
        }
        let pick = try WireProtocol.read(
            #"{"type":"effect","effect":{"kind":"pick_file","dialog":{"mode":"save","title":"Save","filters":[{"name":"XML","extensions":["xml"]}],"file_name":"Partitions.xml"},"then":{"kind":"input","input":"backup_file"}}}"#
        )
        guard case .effect(.pickFile(let dialog, let then)) = pick else {
            return XCTFail("\(pick)")
        }
        XCTAssertEqual(dialog.mode, .save)
        XCTAssertEqual(dialog.fileName, "Partitions.xml")
        XCTAssertEqual(then.kind, "input")
        let unknown = try WireProtocol.read(#"{"type":"effect","effect":{"kind":"dance","speed":2}}"#)
        XCTAssertEqual(
            unknown, .effect(.unknown(kind: "dance", json: .object(["kind": .string("dance"), "speed": .int(2)]))))

        let frame = try JSONValue.parse(Fixtures.text("result"))
        let line = #"{"type":"frame","seq":12,"frame":"# + frame.encoded() + "}"
        guard case .frame(let seq, let decoded) = try WireProtocol.read(line) else {
            return XCTFail("not a frame")
        }
        XCTAssertEqual(seq, 12)
        XCTAssertEqual(decoded, try Fixtures.frame("result"))
    }

    func testUnknownKindsAndNamesDoNotFailAFrame() throws {
        var raw = try JSONValue.parse(Fixtures.text("home-phone"))
        guard case .object(var frame) = raw, case .object(var page)? = frame["page"],
            case .array(var cards)? = page["cards"], case .object(var card)? = cards.first,
            case .array(var items)? = card["items"]
        else {
            return XCTFail("the fixture has a card with items")
        }
        items.append(.object(["kind": .string("hologram"), "id": .string("new"), "depth": .int(3)]))
        items.append(
            .object([
                "kind": .string("text"), "id": .string("odd"), "text": .string("x"), "role": .string("whisper"),
                "tone": .string("ultraviolet"), "help": .null,
            ]))
        card["items"] = .array(items)
        cards[0] = .object(card)
        page["cards"] = .array(cards)
        frame["page"] = .object(page)
        raw = .object(frame)

        let decoded = try JSONDecoder().decode(Frame.self, from: Data(raw.encoded().utf8))
        let window = Presenter().window(decoded)
        XCTAssertEqual(window.unknowns.map(\.kind), ["hologram"])
        XCTAssertEqual(window.unknowns.first?.id, "new")
        guard case .text(let odd)? = window.page.cards[0].items.last else {
            return XCTFail("the text is there")
        }
        XCTAssertEqual(odd.font, .body)
        XCTAssertEqual(odd.tint, .primary)
        // The unknown item goes back as it came; the unknown names of the text
        // were read as their fallbacks.
        let back = try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(decoded))
        guard case .array(let backItems)? = back["page"]?["cards"].flatMap({ cards -> JSONValue? in
            if case .array(let list) = cards { return list.first?["items"] }
            return nil
        }) else {
            return XCTFail("the items are there")
        }
        XCTAssertEqual(backItems[backItems.count - 2], items[items.count - 2])
        XCTAssertEqual(backItems.last?["role"], .string("body"))
    }

    func testWholeNumbersStayWhole() throws {
        let value = try JSONValue.parse(#"{"a":1,"b":0.402,"c":[true,null,"x"],"d":12345678901234}"#)
        XCTAssertEqual(value["a"], .int(1))
        XCTAssertEqual(value["b"], .double(0.402))
        XCTAssertEqual(value["d"], .int(12_345_678_901_234))
        XCTAssertEqual(value.encoded(), #"{"a":1,"b":0.402,"c":[true,null,"x"],"d":12345678901234}"#)
    }
}

/// Everything in a frame that this version does not know.
enum Unknowns {
    static func `in`(_ frame: Frame) -> [String] {
        var found: [String] = []
        var items = frame.status
        items.append(contentsOf: frame.page.cards.flatMap(\.items))
        if let overlay = frame.overlay {
            if case .unknown(let name) = overlay.kind {
                found.append("overlay " + name)
            }
            items.append(contentsOf: overlay.items)
        }
        for item in all(items) {
            switch item {
            case .unknown(let unknown):
                found.append("item " + unknown.kind)
            case .doc(let doc):
                for case .unknown(let kind, _) in doc.blocks {
                    found.append("block " + kind)
                }
            default:
                break
            }
        }
        for action in Actions.in(frame) where !FrameAction.knownKinds.contains(action.kind) {
            found.append("action " + action.kind)
        }
        return found
    }

    static func all(_ items: [Item]) -> [Item] {
        items.flatMap { item -> [Item] in
            switch item {
            case .list(let list): return [item] + all(list.rows.flatMap(\.items))
            case .details(let details): return [item] + all(details.items)
            default: return [item]
            }
        }
    }
}

/// Every action in a frame.
enum Actions {
    /// From the types.
    static func `in`(_ frame: Frame) -> [FrameAction] {
        var actions: [FrameAction] = [frame.mode.action]
        actions.append(contentsOf: frame.navigation.flatMap(\.items).map(\.action))
        var items = frame.status + frame.page.cards.flatMap(\.items)
        if let overlay = frame.overlay {
            items.append(contentsOf: overlay.items)
            actions.append(contentsOf: overlay.buttons.map(\.action))
            if let close = overlay.close {
                actions.append(close)
            }
        }
        actions.append(frame.log.toggle.action)
        actions.append(contentsOf: frame.log.buttons.map(\.action))
        for item in Unknowns.all(items) {
            switch item {
            case .field(let field): actions.append(field.action)
            case .check(let check): actions.append(check.action)
            case .choice(let choice): actions.append(choice.action)
            case .buttons(let row): actions.append(contentsOf: row.buttons.map(\.action))
            case .file(let file):
                actions.append(contentsOf: file.buttons.map(\.action))
                if let clear = file.clear {
                    actions.append(clear.action)
                }
            case .checklist(let list):
                actions.append(contentsOf: list.entries.flatMap(\.buttons).map(\.action))
            case .doc(let doc):
                for block in doc.blocks {
                    switch block {
                    case .para(let spans): actions.append(contentsOf: spans.compactMap(\.link))
                    case .bullets(let entries), .numbered(let entries):
                        actions.append(contentsOf: entries.flatMap { $0 }.compactMap(\.link))
                    default: break
                    }
                }
            default:
                break
            }
        }
        return actions
    }

    /// From the JSON: whatever sits under `action`, `link` or `close`.
    static func `in`(_ value: JSONValue) -> [JSONValue] {
        switch value {
        case .object(let members):
            var found: [JSONValue] = []
            for (key, member) in members {
                if ["action", "link", "close"].contains(key), case .object = member {
                    found.append(member)
                } else {
                    found.append(contentsOf: self.in(member))
                }
            }
            return found
        case .array(let list):
            return list.flatMap { self.in($0) }
        default:
            return []
        }
    }
}
