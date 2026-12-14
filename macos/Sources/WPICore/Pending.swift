import Foundation

/// What the user entered and sent, but the frames do not show yet.
///
/// The text of a field, the tick of a box, the option of a choice and the
/// page in the navigation live in the backend. A frame that was built
/// before a change of the user arrived would take the change back, and move
/// the cursor while the user types. So a change is kept here with the `seq`
/// it was sent with, and shown instead of what a frame says, until a frame
/// with at least that `seq` comes: from then on the frame says it.
public struct PendingInputs: Sendable, Equatable {
    /// A change of the user.
    public enum Draft: Sendable, Equatable {
        /// The whole text of a field.
        case text(String)
        /// The state of a box.
        case flag(Bool)
        /// The index of an option.
        case index(Int)
        /// The key of a page in the navigation.
        case selection(String)
    }

    private struct Entry: Sendable, Equatable {
        var draft: Draft
        var seq: UInt64
    }

    private var entries: [String: Entry] = [:]

    public init() {}

    /// Whether nothing waits for a frame.
    public var isEmpty: Bool { entries.isEmpty }

    /// Keeps a change that was sent with `seq`. A change that was not sent
    /// (`seq` 0) is not kept.
    public mutating func record(_ draft: Draft, key: String, seq: UInt64) {
        guard seq > 0 else {
            return
        }
        entries[key] = Entry(draft: draft, seq: seq)
    }

    /// A frame with this `seq` came: what it answers is shown from the frame.
    public mutating func settle(frameSeq: UInt64) {
        entries = entries.filter { $0.value.seq > frameSeq }
    }

    /// Forgets everything, for a new backend.
    public mutating func clear() {
        entries = [:]
    }

    /// The text to show in a field instead of the frame's.
    public func text(_ key: String) -> String? {
        if case .text(let text)? = entries[key]?.draft {
            return text
        }
        return nil
    }

    /// The state to show for a box instead of the frame's.
    public func flag(_ key: String) -> Bool? {
        if case .flag(let flag)? = entries[key]?.draft {
            return flag
        }
        return nil
    }

    /// The option to show for a choice instead of the frame's.
    public func index(_ key: String) -> Int? {
        if case .index(let index)? = entries[key]?.draft {
            return index
        }
        return nil
    }

    /// The page to show as chosen instead of the frame's.
    public func selection(_ key: String) -> String? {
        if case .selection(let selection)? = entries[key]?.draft {
            return selection
        }
        return nil
    }
}
