import Foundation

/// Where the backend was looked for, and whether it is there.
public struct BackendLocation: Sendable, Equatable {
    /// The path of the program that is used, or where it should have been.
    public var path: String
    /// Whether a file is at that path.
    public var exists: Bool
    /// Whether the path comes from `WPI_BACKEND`.
    public var fromEnvironment: Bool

    /// A sentence for the user about a backend that is not there.
    public var problem: String {
        fromEnvironment
            ? Texts.backendNotAtVariable(path)
            : Texts.backendMissing(path)
    }
}

/// Finds the program `wpi-backend`.
public enum BackendLocator {
    /// The environment variable that names the backend to use.
    public static let environmentVariable = "WPI_BACKEND"

    /// The file name of the backend.
    public static let fileName = "wpi-backend"

    /// Finds the backend: the path in `WPI_BACKEND` when it is set, else the
    /// file next to the executable, else the one in `Contents/Helpers` of
    /// the app bundle. A variable that is set is the only place looked at, so
    /// that a wrong path is told instead of another program being run.
    ///
    /// - Parameters:
    ///   - environment: the environment of the process.
    ///   - executable: the path of the running executable.
    ///   - bundle: the path of the app bundle, when the app runs from one.
    ///   - exists: whether a file is at a path.
    public static func find(
        environment: [String: String],
        executable: String?,
        bundle: String?,
        exists: (String) -> Bool
    ) -> BackendLocation {
        if let named = environment[environmentVariable]?.trimmingCharacters(in: .whitespaces), !named.isEmpty {
            return BackendLocation(path: named, exists: exists(named), fromEnvironment: true)
        }
        var places: [String] = []
        if let executable {
            let folder = (executable as NSString).deletingLastPathComponent
            places.append((folder as NSString).appendingPathComponent(fileName))
        }
        if let bundle, bundle.hasSuffix(".app") {
            places.append(bundle + "/Contents/Helpers/" + fileName)
        }
        if let found = places.first(where: exists) {
            return BackendLocation(path: found, exists: true, fromEnvironment: false)
        }
        // The place where a release puts it.
        let expected = places.last ?? fileName
        return BackendLocation(path: expected, exists: false, fromEnvironment: false)
    }
}

/// The arguments of the app.
public struct AppArguments: Sendable, Equatable {
    /// What is passed on to the backend: `--demo` or `--demo-unlocked`, and
    /// `--socket` with the socket of the phone to use.
    public var backendArguments: [String]
    /// What is wrong with the arguments, if anything.
    public var problem: String?

    /// Whether the backend works with a simulated phone.
    public var isDemo: Bool {
        backendArguments.first?.hasPrefix("--demo") ?? false
    }

    /// The word that tells `wpi-backend` that this front end can start it
    /// again with administrator rights. A disk that may not be opened then
    /// gets a button for that.
    public static let canElevate = "--can-elevate"

    /// What the backend is started with: what was passed on, and
    /// `canElevate`.
    public var launchArguments: [String] {
        backendArguments + [Self.canElevate]
    }

    /// Reads the arguments, without the name of the program. macOS passes
    /// arguments of its own to an app (`-NSDocumentRevisionsDebugMode YES`,
    /// `-psn_0_1234`); words with a single dash are left to it.
    public static func parse<Arguments: Sequence>(_ arguments: Arguments) -> AppArguments
    where Arguments.Element == String {
        var demo: String?
        var socket: String?
        var given = arguments.makeIterator()
        while let argument = given.next() {
            switch argument {
            case "--demo", "--demo-unlocked":
                if let earlier = demo, earlier != argument {
                    return AppArguments(backendArguments: [], problem: Texts.twoDemos)
                }
                demo = argument
            case "--socket":
                socket = given.next() ?? ""
            default:
                if argument.hasPrefix("--socket=") {
                    socket = String(argument.dropFirst("--socket=".count))
                } else if argument.hasPrefix("--") {
                    return AppArguments(backendArguments: [], problem: Texts.unknownArgument(argument))
                }
            }
        }
        if let socket, socket.isEmpty || socket.hasPrefix("--") {
            return AppArguments(backendArguments: [], problem: Texts.noSocket)
        }
        return AppArguments(
            backendArguments: (demo.map { [$0] } ?? []) + (socket.map { ["--socket", $0] } ?? []), problem: nil)
    }
}
