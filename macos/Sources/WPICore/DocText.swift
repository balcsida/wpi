import Foundation

/// The paragraphs of a doc as attributed text, and the way back from a
/// clicked link to its action.
///
/// SwiftUI draws an `AttributedString` with bold, italic and code pieces and
/// opens its links through the `openURL` action of the environment. A link
/// of a paragraph carries an action instead of an address, so each gets a
/// made-up address with its place among the links of the doc, which the app
/// turns back into the action.
public enum DocLinks {
    /// The scheme of the made-up addresses.
    public static let scheme = "wpi-link"

    /// The address of the link at `index`.
    public static func url(for index: Int) -> URL {
        // A scheme and a number always make an address.
        URL(string: "\(scheme):\(index)")!
    }

    /// The place of a link that `url(for:)` made, or `nil` for a real
    /// address.
    public static func index(of url: URL) -> Int? {
        guard url.scheme == scheme else {
            return nil
        }
        return Int(url.absoluteString.dropFirst(scheme.count + 1))
    }

    /// A paragraph as attributed text. The actions of its links are added to
    /// `links`, and their addresses count on from what `links` held.
    public static func attributed(_ spans: [Span], links: inout [FrameAction]) -> AttributedString {
        var paragraph = AttributedString()
        for span in spans {
            var piece = AttributedString(span.text)
            if span.style != .plain {
                piece[SpanStyleAttribute.self] = span.style
            }
            #if canImport(Darwin)
            // What SwiftUI draws as bold, italic and fixed width. Foundation
            // on Linux does not have it; the attribute above says the same.
            switch span.style {
            case .plain:
                break
            case .bold:
                piece.inlinePresentationIntent = .stronglyEmphasized
            case .italic:
                piece.inlinePresentationIntent = .emphasized
            case .mono:
                piece.inlinePresentationIntent = .code
            }
            #endif
            if let link = span.link {
                piece.link = url(for: links.count)
                links.append(link)
            }
            paragraph.append(piece)
        }
        return paragraph
    }

    /// The plain text of a paragraph.
    public static func plain(_ spans: [Span]) -> String {
        spans.map(\.text).joined()
    }
}

/// The style of a piece of a paragraph, kept on the attributed text.
public enum SpanStyleAttribute: AttributedStringKey {
    public typealias Value = SpanStyle
    public static let name = "wpiSpanStyle"
}

/// A link of the About page: its name and its address.
public struct CreditLink: Sendable, Equatable {
    /// The text of the link.
    public var name: String
    /// The address.
    public var url: String
}

/// What the About panel says, taken from the About page of the backend.
public struct Credits: Sendable, Equatable {
    /// The name of the program.
    public var name: String
    /// The version, without the word "Version".
    public var version: String
    /// The copyright line.
    public var copyright: String
    /// The paragraphs of thanks and notes, without markup.
    public var notes: [String]
    /// The links of the page.
    public var links: [CreditLink]

    public init(name: String, version: String, copyright: String, notes: [String], links: [CreditLink]) {
        self.name = name
        self.version = version
        self.copyright = copyright
        self.notes = notes
        self.links = links
    }

    /// The credits on the About page, or `nil` for another page.
    public static func read(from page: Page) -> Credits? {
        guard page.id == "about" else {
            return nil
        }
        var credits = Credits(name: "", version: "", copyright: "", notes: [], links: [])
        var paragraphs: [String] = []
        for card in page.cards {
            for item in card.items {
                switch item {
                case .text(let text) where text.id == "version":
                    credits.version = versionNumber(text.text)
                case .doc(let doc):
                    credits.collect(doc, into: &paragraphs)
                default:
                    break
                }
            }
        }
        if !paragraphs.isEmpty {
            credits.copyright = paragraphs.removeFirst()
        }
        credits.notes = paragraphs
        return credits
    }

    /// Credits with only the name and the version, while the About page was
    /// not seen.
    public static func minimal(name: String, version: String) -> Credits {
        Credits(name: name, version: version, copyright: "", notes: [], links: [])
    }

    /// The version line without the word "Version" in front, as the About
    /// panel puts it there itself.
    public static func versionNumber(_ line: String) -> String {
        let prefix = "Version "
        return line.hasPrefix(prefix) ? String(line.dropFirst(prefix.count)) : line
    }

    private mutating func collect(_ doc: DocItem, into paragraphs: inout [String]) {
        for (place, block) in doc.blocks.enumerated() {
            switch block {
            case .heading(let text) where name.isEmpty:
                name = text
            case .para(let spans):
                // The libraries listed are those of the egui app, not of
                // this one: the list and the paragraph that leads into it
                // are left out.
                let next = place + 1 < doc.blocks.count ? doc.blocks[place + 1] : nil
                if case .bullets? = next {
                    continue
                }
                for span in spans {
                    if let link = span.link, link.kind == "open_url", let url = link.json["url"]?.string {
                        links.append(CreditLink(name: span.text, url: url))
                    }
                }
                paragraphs.append(DocLinks.plain(spans))
            default:
                break
            }
        }
    }
}
