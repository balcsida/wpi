import Foundation

/// A line from the backend.
public enum BackendMessage: Sendable, Equatable {
    /// The first line: the version of the protocol and of the program.
    case hello(protocolVersion: Int, version: String)
    /// Everything to show now, and the highest `seq` applied before it.
    case frame(seq: UInt64, frame: Frame)
    /// Something only the front end can do.
    case effect(Effect)
    /// A line of the front end could not be used. For a developer.
    case error(String)
    /// A line of a type this version does not know.
    case unknown(type: String)
}

extension BackendMessage: Decodable {
    private enum CodingKeys: String, CodingKey {
        case type, seq, frame, effect, message, version
        case protocolVersion = "protocol"
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let type = try container.decode(String.self, forKey: .type)
        switch type {
        case "hello":
            self = .hello(
                protocolVersion: try container.decode(Int.self, forKey: .protocolVersion),
                version: try container.decode(String.self, forKey: .version))
        case "frame":
            self = .frame(
                seq: try container.decode(UInt64.self, forKey: .seq),
                frame: try container.decode(Frame.self, forKey: .frame))
        case "effect":
            self = .effect(try container.decode(Effect.self, forKey: .effect))
        case "error":
            self = .error(try container.decode(String.self, forKey: .message))
        default:
            self = .unknown(type: type)
        }
    }
}

/// The lines of the protocol, as `wpi_app::protocol` describes them.
public enum WireProtocol {
    /// The version of the protocol that this front end speaks.
    public static let version = 1

    /// The line that ends the backend after the operation that runs.
    public static let quitLine = #"{"type":"quit"}"#

    /// Reads a line of the backend.
    public static func read(_ line: String) throws -> BackendMessage {
        try JSONDecoder().decode(BackendMessage.self, from: Data(line.utf8))
    }

    /// The line that sends an action, without its line feed.
    public static func actionLine(seq: UInt64, action: FrameAction, value: ActionValue?) -> String {
        let line = ActionLine(seq: seq, action: action, value: value)
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.withoutEscapingSlashes]
        // The parts are JSON values and plain numbers: this cannot fail.
        let data = (try? encoder.encode(line)) ?? Data()
        return String(decoding: data, as: UTF8.self)
    }

    private struct ActionLine: Encodable {
        let seq: UInt64
        let action: FrameAction
        let value: ActionValue?

        private enum CodingKeys: String, CodingKey {
            case type, seq, action, value
        }

        func encode(to encoder: any Encoder) throws {
            var container = encoder.container(keyedBy: CodingKeys.self)
            try container.encode("action", forKey: .type)
            try container.encode(seq, forKey: .seq)
            try container.encode(action, forKey: .action)
            // A button has no value: the key is left out.
            try container.encodeIfPresent(value, forKey: .value)
        }
    }
}
