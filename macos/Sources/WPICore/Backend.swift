#if canImport(Darwin)
import Darwin
#elseif canImport(Glibc)
import Glibc
#endif
import Foundation

/// How the backend ended.
public struct BackendEnd: Sendable, Equatable {
    /// The exit code of the process, when there was a process that exited
    /// normally. A backend behind named pipes has none.
    public var exitCode: Int32?
    /// Whether this side asked for the end.
    public var requested: Bool
    /// The last lines the backend wrote on its standard error, for a
    /// developer.
    public var diagnostics: String

    public init(exitCode: Int32?, requested: Bool, diagnostics: String) {
        self.exitCode = exitCode
        self.requested = requested
        self.diagnostics = diagnostics
    }
}

/// What the backend reported, in the order of its lines.
public enum BackendEvent: Sendable, Equatable {
    /// The first line.
    case hello(protocolVersion: Int, version: String)
    /// A frame, with the `seq` it answers.
    case frame(seq: UInt64, frame: Frame)
    /// Something only the front end can do.
    case effect(Effect)
    /// A line that could not be used, on either side. For a developer.
    case error(String)
    /// The output ended and the process is gone. Always the last event.
    case ended(BackendEnd)
}

/// Why the backend could not be started or reached.
public enum BackendError: Error, Sendable, Equatable, CustomStringConvertible {
    /// The program could not be started.
    case cannotStart(String)
    /// The user did not give the administrator password.
    case cancelled
    /// The program that starts the backend with administrator rights
    /// failed, with what it said.
    case launchFailed(String)
    /// The backend did not open its pipes in time.
    case noAnswer
    /// The named pipes could not be made or opened.
    case pipes(String)

    public var description: String {
        switch self {
        case .cannotStart(let reason): return reason
        case .cancelled: return Texts.adminCancelled
        case .launchFailed(let said): return Texts.adminFailed(said)
        case .noAnswer: return Texts.adminNoAnswer
        case .pipes(let reason): return Texts.adminPipes(reason)
        }
    }
}

/// The running `wpi-backend`.
///
/// It reads the lines of the backend on a thread of its own, writes the
/// actions of the user with a `seq` that counts up from 1, and collects what
/// it read as events. `news` rings whenever there are events, which `take()`
/// hands out; when frames come faster than they are taken, only the newest is
/// kept, as a frame replaces the one before it.
///
/// Two transports: the standard input and output of a child process, or a
/// pair of named pipes that a backend started by someone else (as root)
/// opened.
public final class Backend: @unchecked Sendable {
    // Everything mutable is guarded by `state`, which also wakes the writer.

    /// How the backend is reached.
    public enum Transport: Sendable, Equatable {
        /// A child process of this program.
        case process
        /// Named pipes, to a backend started with administrator rights.
        case namedPipes
    }

    /// The most lines of standard error that are kept.
    private static let diagnosticLines = 40

    /// How the backend is reached.
    public let transport: Transport

    /// Rings when `take()` has something. Ends after the `ended` event.
    public let news: AsyncStream<Void>

    private let doorbell: AsyncStream<Void>.Continuation
    private let state = NSCondition()
    private var inbox: [BackendEvent] = []
    private var outbox: [String] = []
    private var seq: UInt64 = 0
    private var closed = false
    private var finishing = false
    private var requested = false
    private var diagnostics: [String] = []
    private let input: FileHandle
    private let output: FileHandle
    private let errors: FileHandle?
    private let process: Process?
    private let diagnosticsRead = DispatchSemaphore(value: 0)

    private init(transport: Transport, input: FileHandle, output: FileHandle, errors: FileHandle?, process: Process?) {
        self.transport = transport
        self.input = input
        self.output = output
        self.errors = errors
        self.process = process
        let (news, doorbell) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        self.news = news
        self.doorbell = doorbell

        Thread { [self] in writeLoop() }.start()
        if let errors {
            Thread { [self] in readDiagnostics(errors) }.start()
        }
        Thread { [self] in readLoop() }.start()
    }

    /// Starts the program as a child process.
    public static func start(
        executable: String, arguments: [String], environment: [String: String]? = nil
    ) throws -> Backend {
        ignoreBrokenPipes()
        let process = Process()
        process.executableURL = URL(fileURLWithPath: executable)
        process.arguments = arguments
        if let environment {
            process.environment = environment
        }
        let standardInput = Pipe()
        let standardOutput = Pipe()
        let standardError = Pipe()
        process.standardInput = standardInput
        process.standardOutput = standardOutput
        process.standardError = standardError
        do {
            try process.run()
        } catch {
            throw BackendError.cannotStart(Texts.cannotStart(executable, error.localizedDescription))
        }
        // Process closes the ends of the pipes that the child uses.
        return Backend(
            transport: .process,
            input: standardInput.fileHandleForWriting,
            output: standardOutput.fileHandleForReading,
            errors: standardError.fileHandleForReading,
            process: process)
    }

    /// Runs `launcher`, which starts a backend on the named pipes, and
    /// connects to that backend. Blocks until the backend opened its end of
    /// the pipes, the launcher failed, or `patience` seconds passed after the
    /// launcher ended; call it away from the main thread. The pipes are
    /// removed from the file system once they are open.
    public static func connect(
        through pipes: NamedPipes, launcher: Process, patience: TimeInterval = 30
    ) throws -> Backend {
        ignoreBrokenPipes()
        defer { pipes.remove() }
        let said = Pipe()
        launcher.standardInput = FileHandle.nullDevice
        launcher.standardOutput = FileHandle.nullDevice
        launcher.standardError = said
        do {
            try launcher.run()
        } catch {
            throw BackendError.launchFailed(error.localizedDescription)
        }

        // The backend opens its input first. Opening the writing end without
        // waiting fails until it has, so this side never hangs on a backend
        // that was not started.
        var endedAt: Date?
        var writing: Int32 = -1
        while writing < 0 {
            writing = open(pipes.input, O_WRONLY | O_NONBLOCK)
            if writing >= 0 {
                break
            }
            let reason = errno
            if reason != ENXIO && reason != EINTR {
                throw BackendError.pipes(String(cString: strerror(reason)))
            }
            if !launcher.isRunning {
                if launcher.terminationStatus != 0 {
                    let message = String(decoding: said.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
                        .trimmingCharacters(in: .whitespacesAndNewlines)
                    if AdminLaunch.isCancellation(message) {
                        throw BackendError.cancelled
                    }
                    throw BackendError.launchFailed(message)
                }
                let since = endedAt ?? Date()
                endedAt = since
                if Date().timeIntervalSince(since) > patience {
                    throw BackendError.noAnswer
                }
            }
            usleep(20_000)
        }
        let flags = fcntl(writing, F_GETFL)
        _ = fcntl(writing, F_SETFL, flags & ~O_NONBLOCK)

        // The backend opens its output right after its input, so this waits
        // only a moment.
        var reading: Int32 = -1
        repeat {
            reading = open(pipes.output, O_RDONLY)
        } while reading < 0 && errno == EINTR
        if reading < 0 {
            let reason = String(cString: strerror(errno))
            close(writing)
            throw BackendError.pipes(reason)
        }
        return Backend(
            transport: .namedPipes,
            input: FileHandle(fileDescriptor: writing, closeOnDealloc: true),
            output: FileHandle(fileDescriptor: reading, closeOnDealloc: true),
            errors: nil,
            process: nil)
    }

    /// The `seq` of the action that was sent last; 0 before the first.
    public var lastSeq: UInt64 {
        state.lock()
        defer { state.unlock() }
        return seq
    }

    /// Whether nothing can be sent any more.
    public var isClosed: Bool {
        state.lock()
        defer { state.unlock() }
        return closed
    }

    /// Sends the action of a control, with what the user entered.
    /// - Returns: the `seq` it was sent with, or 0 when the backend does not
    ///   take actions any more.
    @discardableResult
    public func send(_ action: FrameAction, value: ActionValue? = nil) -> UInt64 {
        state.lock()
        defer { state.unlock() }
        if closed {
            return 0
        }
        // Numbered and queued under one lock, so that the lines leave in the
        // order of their numbers.
        seq += 1
        outbox.append(WireProtocol.actionLine(seq: seq, action: action, value: value))
        state.signal()
        return seq
    }

    /// Tells the backend to end. It lets an operation that runs on the phone
    /// end first; the `ended` event tells when it is gone.
    public func quit() {
        finish(sayingQuit: true)
    }

    /// Closes the input of the backend, which ends it like `quit()`.
    public func closeInput() {
        finish(sayingQuit: false)
    }

    /// Ends the child process at once. Only for a test that failed: an
    /// operation on a phone must never be cut off like this.
    public func kill() {
        if let process, process.isRunning {
            process.terminate()
        }
    }

    /// The events since the last call, in order.
    public func take() -> [BackendEvent] {
        state.lock()
        defer { state.unlock() }
        let events = inbox
        inbox = []
        return events
    }

    // MARK: - Threads

    private func finish(sayingQuit: Bool) {
        state.lock()
        defer { state.unlock() }
        if closed {
            return
        }
        closed = true
        requested = true
        if sayingQuit {
            outbox.append(WireProtocol.quitLine)
        }
        finishing = true
        state.signal()
    }

    private func writeLoop() {
        while true {
            state.lock()
            while outbox.isEmpty && !finishing {
                state.wait()
            }
            if outbox.isEmpty {
                state.unlock()
                break
            }
            let line = outbox.removeFirst()
            state.unlock()
            if !Self.writeAll(Array((line + "\n").utf8), to: input.fileDescriptor) {
                // The backend does not read any more. Its end is reported by
                // the reader; what was queued has nowhere to go.
                state.lock()
                closed = true
                finishing = true
                outbox.removeAll()
                state.unlock()
                break
            }
        }
        // The end of its input is what ends the backend.
        try? input.close()
    }

    private func readLoop() {
        var splitter = LineSplitter()
        var buffer = [UInt8](repeating: 0, count: 64 * 1024)
        var droppedBefore = 0
        let descriptor = output.fileDescriptor
        while true {
            let count = buffer.withUnsafeMutableBytes { bytes in
                read(descriptor, bytes.baseAddress, bytes.count)
            }
            if count < 0 && errno == EINTR {
                continue
            }
            if count <= 0 {
                break
            }
            for line in splitter.push(buffer[0..<count]) {
                take(line: line)
            }
            if splitter.dropped != droppedBefore {
                droppedBefore = splitter.dropped
                deliver(.error(Texts.lineTooLong))
            }
        }

        if errors != nil {
            diagnosticsRead.wait()
        }
        var exitCode: Int32?
        if let process {
            process.waitUntilExit()
            if process.terminationReason == .exit {
                exitCode = process.terminationStatus
            }
        }
        try? output.close()

        state.lock()
        closed = true
        finishing = true
        let end = BackendEnd(
            exitCode: exitCode, requested: requested, diagnostics: diagnostics.joined(separator: "\n"))
        state.signal()
        state.unlock()
        deliver(.ended(end))
        doorbell.finish()
    }

    private func readDiagnostics(_ handle: FileHandle) {
        var splitter = LineSplitter(maxLineBytes: 64 * 1024)
        var buffer = [UInt8](repeating: 0, count: 4096)
        let descriptor = handle.fileDescriptor
        while true {
            let count = buffer.withUnsafeMutableBytes { bytes in
                read(descriptor, bytes.baseAddress, bytes.count)
            }
            if count < 0 && errno == EINTR {
                continue
            }
            if count <= 0 {
                break
            }
            let lines = splitter.push(buffer[0..<count])
            state.lock()
            diagnostics.append(contentsOf: lines)
            if diagnostics.count > Self.diagnosticLines {
                diagnostics.removeFirst(diagnostics.count - Self.diagnosticLines)
            }
            state.unlock()
        }
        try? handle.close()
        diagnosticsRead.signal()
    }

    private func take(line: String) {
        // An empty line is no message.
        if line.allSatisfy(\.isWhitespace) {
            return
        }
        do {
            switch try WireProtocol.read(line) {
            case .hello(let protocolVersion, let version):
                deliver(.hello(protocolVersion: protocolVersion, version: version))
            case .frame(let seq, let frame):
                deliver(.frame(seq: seq, frame: frame))
            case .effect(let effect):
                deliver(.effect(effect))
            case .error(let message):
                deliver(.error(message))
            case .unknown(let type):
                deliver(.error(Texts.unknownLineType(type)))
            }
        } catch {
            deliver(.error(Texts.unreadableLine(String(describing: error))))
        }
    }

    private func deliver(_ event: BackendEvent) {
        state.lock()
        if case .frame = event, case .frame? = inbox.last {
            // The older frame was not taken yet and never needs to be.
            inbox[inbox.count - 1] = event
        } else {
            inbox.append(event)
        }
        state.unlock()
        doorbell.yield(())
    }

    private static func writeAll(_ bytes: [UInt8], to descriptor: Int32) -> Bool {
        var offset = 0
        while offset < bytes.count {
            let written = bytes.withUnsafeBytes { all in
                write(descriptor, all.baseAddress! + offset, all.count - offset)
            }
            if written < 0 {
                if errno == EINTR {
                    continue
                }
                return false
            }
            offset += written
        }
        return true
    }

    /// A write to a backend that is gone fails with an error instead of
    /// ending this program. A handler, unlike ignoring the signal, is not
    /// inherited by the processes this program starts.
    private static func ignoreBrokenPipes() {
        _ = signal(SIGPIPE) { _ in }
    }
}
