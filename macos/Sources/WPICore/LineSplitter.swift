import Foundation

/// Cuts a stream of bytes into lines.
///
/// The bytes come in pieces of any size: a piece may end in the middle of a
/// line or of a character, and may hold several lines.
public struct LineSplitter: Sendable {
    /// The longest line that is kept. A frame with a long log is a few
    /// megabytes; what is longer than this is not a line of the backend.
    public static let maxLineBytes = 64 * 1024 * 1024

    private let maxLineBytes: Int
    private var pending: [UInt8] = []
    private var skipping = false

    /// The number of lines that were left out for being too long.
    public private(set) var dropped = 0

    /// A splitter that keeps lines up to `maxLineBytes` long.
    public init(maxLineBytes: Int = LineSplitter.maxLineBytes) {
        self.maxLineBytes = max(1, maxLineBytes)
    }

    /// Takes the next piece and gives the lines it completes, without their
    /// line feed and without a carriage return before it.
    public mutating func push<Bytes: Collection>(_ piece: Bytes) -> [String] where Bytes.Element == UInt8 {
        var lines: [String] = []
        var rest = piece[...]
        while let end = rest.firstIndex(of: UInt8(ascii: "\n")) {
            keep(rest[rest.startIndex..<end])
            if skipping {
                skipping = false
                dropped += 1
            } else {
                if pending.last == UInt8(ascii: "\r") {
                    pending.removeLast()
                }
                // Decoded as a whole, so that a character the pieces cut in
                // two is whole again. Bytes that are not UTF-8 become U+FFFD.
                lines.append(String(decoding: pending, as: UTF8.self))
            }
            pending.removeAll(keepingCapacity: true)
            rest = rest[rest.index(after: end)...]
        }
        keep(rest)
        return lines
    }

    private mutating func keep<Bytes: Collection>(_ bytes: Bytes) where Bytes.Element == UInt8 {
        if skipping || bytes.isEmpty {
            return
        }
        if pending.count + bytes.count > maxLineBytes {
            skipping = true
            pending.removeAll()
            return
        }
        pending.append(contentsOf: bytes)
    }
}
