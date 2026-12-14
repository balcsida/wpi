#if canImport(Darwin)
import Darwin
#elseif canImport(Glibc)
import Glibc
#endif
import Foundation

/// Two named pipes in a folder that only this user can open: the way to a
/// backend that runs as root while the app stays a normal process.
public struct NamedPipes: Sendable, Equatable {
    /// The private folder of the pipes.
    public let folder: String

    /// The pipe the backend reads: this side writes the actions into it.
    public var input: String { folder + "/in" }

    /// The pipe the backend writes its lines into.
    public var output: String { folder + "/out" }

    /// Makes a new folder with mode 700 under `parent` and the two pipes in
    /// it.
    public static func make(under parent: String = NSTemporaryDirectory()) throws -> NamedPipes {
        var base = parent
        while base.count > 1 && base.hasSuffix("/") {
            base.removeLast()
        }
        var template = Array("\(base)/wpi-backend-XXXXXX".utf8CString)
        let made: String? = template.withUnsafeMutableBufferPointer { buffer in
            guard let start = buffer.baseAddress, mkdtemp(start) != nil else {
                return nil
            }
            return String(cString: start)
        }
        guard let folder = made else {
            throw BackendError.pipes(String(cString: strerror(errno)))
        }
        let pipes = NamedPipes(folder: folder)
        // mkdtemp makes the folder with mode 700 already; this says it.
        guard chmod(folder, 0o700) == 0,
            mkfifo(pipes.input, 0o600) == 0,
            mkfifo(pipes.output, 0o600) == 0
        else {
            let reason = String(cString: strerror(errno))
            pipes.remove()
            throw BackendError.pipes(reason)
        }
        return pipes
    }

    /// Removes the pipes and their folder. Pipes that are open stay usable.
    public func remove() {
        unlink(input)
        unlink(output)
        rmdir(folder)
    }
}

/// How the backend is started again with administrator rights: `osascript`
/// runs a shell command as root that starts the backend in the background on
/// the named pipes, with the `HOME` of the user so that it uses the same
/// settings and repository.
public enum AdminLaunch {
    /// The program that asks for the password and runs the command.
    public static let osascript = "/usr/bin/osascript"

    /// A word for `/bin/sh`, quoted so that nothing in it is special.
    public static func shellQuote(_ word: String) -> String {
        "'" + word.replacingOccurrences(of: "'", with: #"'\''"#) + "'"
    }

    /// The shell command that starts the backend on the pipes and returns at
    /// once. Its diagnostics go nowhere: nobody could read them.
    public static func shellCommand(
        backend: String, arguments: [String], home: String, pipes: NamedPipes
    ) -> String {
        var words = ["HOME=" + shellQuote(home), shellQuote(backend)]
        words.append(contentsOf: arguments.map(shellQuote))
        return words.joined(separator: " ")
            + " < " + shellQuote(pipes.input)
            + " > " + shellQuote(pipes.output)
            + " 2>/dev/null &"
    }

    /// A text for an AppleScript string literal.
    public static func appleScriptString(_ text: String) -> String {
        let escaped = text
            .replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "\"", with: "\\\"")
        return "\"" + escaped + "\""
    }

    /// The AppleScript that runs `command` as root, after macOS asked for
    /// the password with `prompt`.
    public static func appleScript(running command: String, prompt: String = Texts.adminPrompt) -> String {
        "do shell script " + appleScriptString(command)
            + " with prompt " + appleScriptString(prompt)
            + " with administrator privileges"
    }

    /// The arguments of `osascript` for the script.
    public static func osascriptArguments(script: String) -> [String] {
        ["-e", script]
    }

    /// Whether what `osascript` said means that the user cancelled the
    /// password dialog (AppleScript error -128).
    public static func isCancellation(_ message: String) -> Bool {
        message.contains("(-128)")
    }
}
