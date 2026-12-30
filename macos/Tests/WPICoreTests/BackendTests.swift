import Foundation
import XCTest

@testable import WPICore

/// The backend with a fake program: a shell script that speaks the protocol.
final class BackendTests: XCTestCase {
    /// A conversation, the same over both transports: hello, the frame, an
    /// action with a value, an effect, and quit.
    private func converse(_ recorder: Recorder, scratch: Scratch) throws {
        try recorder.until("the hello and the first frame") { recorder.window != nil }
        XCTAssertEqual(recorder.state.hello, ClientState.Hello(protocolVersion: 1, version: "9.9.9"))
        XCTAssertEqual(recorder.state.frameSeq, 0)
        XCTAssertEqual(recorder.window?.page.id, "home")

        let toggle = try XCTUnwrap(recorder.window?.log.toggle)
        recorder.press(toggle)
        try recorder.answered()
        XCTAssertEqual(recorder.state.frameSeq, 1)

        let copy = try XCTUnwrap(recorder.window?.log.buttons.first { $0.id == "copy" })
        recorder.press(copy)
        try recorder.until("the effect") { !recorder.chores.isEmpty }
        XCTAssertEqual(recorder.chores, [.copy("log text")])
        try recorder.answered()

        XCTAssertEqual(recorder.window?.mode.selected, 0)
        recorder.chooseMode(1)
        try recorder.answered()
        XCTAssertEqual(recorder.backend.lastSeq, 3)

        recorder.backend.quit()
        // Nothing is sent after quit.
        XCTAssertEqual(recorder.backend.send(toggle.action), 0)
        try recorder.until("the end") { recorder.ended != nil }
        XCTAssertTrue(recorder.ended?.requested ?? false)
        XCTAssertTrue(recorder.errors.isEmpty, "\(recorder.errors)")

        let received = scratch.read("received.txt").split(separator: "\n").map(String.init)
        XCTAssertEqual(received.count, 4, "\(received)")
        let lines = try received.map(JSONValue.parse)
        XCTAssertEqual(lines[0], .object(["type": .string("action"), "seq": .int(1), "action": toggle.action.json]))
        XCTAssertEqual(lines[1]["action"], copy.action.json)
        XCTAssertEqual(lines[2]["value"], .object(["index": .int(1)]))
        XCTAssertEqual(lines[3], .object(["type": .string("quit")]))
    }

    func testAChildProcessIsSpokenToAndQuits() throws {
        let scratch = try Scratch()
        let script = try FakeBackend.install(in: scratch)
        let backend = try Backend.start(executable: script, arguments: ["--demo"])
        defer { backend.kill() }
        XCTAssertEqual(backend.transport, .process)
        let recorder = Recorder(backend)
        try converse(recorder, scratch: scratch)
        XCTAssertEqual(recorder.ended?.exitCode, 0)
        XCTAssertEqual(recorder.ended?.diagnostics, "a line for a developer")
        XCTAssertTrue(scratch.read("started.txt").hasSuffix("|--demo\n"))
        // The last event is the end, and the doorbell stops.
        XCTAssertEqual(recorder.events.last, .ended(try XCTUnwrap(recorder.ended)))
    }

    func testABackendStartedOnNamedPipesIsSpokenToTheSameWay() throws {
        let scratch = try Scratch()
        let script = try FakeBackend.install(in: scratch)
        let pipes = try NamedPipes.make(under: scratch.path)
        let mode = try FileManager.default.attributesOfItem(atPath: pipes.folder)[.posixPermissions] as? Int
        XCTAssertEqual(mode, 0o700)

        // What osascript does as root, done by the shell as this user.
        let home = scratch.file("a home with a ' in it")
        let command = AdminLaunch.shellCommand(backend: script, arguments: ["--demo"], home: home, pipes: pipes)
        let launcher = Process()
        launcher.executableURL = URL(fileURLWithPath: "/bin/sh")
        launcher.arguments = ["-c", command]

        let backend = try Backend.connect(through: pipes, launcher: launcher, patience: 10)
        defer { backend.closeInput() }
        XCTAssertEqual(backend.transport, .namedPipes)
        XCTAssertFalse(FileManager.default.fileExists(atPath: pipes.folder), "the pipes are removed once open")
        let recorder = Recorder(backend)
        try converse(recorder, scratch: scratch)
        XCTAssertNil(recorder.ended?.exitCode, "no process to ask")
        XCTAssertEqual(scratch.read("started.txt"), home + "|--demo\n")
    }

    func testTheEndOfTheInputEndsTheBackend() throws {
        let scratch = try Scratch()
        let backend = try Backend.start(executable: try FakeBackend.install(in: scratch), arguments: [])
        defer { backend.kill() }
        let recorder = Recorder(backend)
        try recorder.until("the first frame") { recorder.window != nil }
        backend.closeInput()
        try recorder.until("the end") { recorder.ended != nil }
        XCTAssertEqual(recorder.ended?.exitCode, 3)
        XCTAssertEqual(recorder.ended?.requested, true)
    }

    func testABackendThatEndsByItselfIsReported() throws {
        let scratch = try Scratch()
        let backend = try Backend.start(executable: try FakeBackend.install(in: scratch), arguments: ["--leave"])
        defer { backend.kill() }
        let recorder = Recorder(backend)
        try recorder.until("the end") { recorder.ended != nil }
        XCTAssertNotNil(recorder.window, "the frame before the end was taken")
        XCTAssertEqual(recorder.ended?.exitCode, 5)
        XCTAssertEqual(recorder.ended?.requested, false)
        XCTAssertEqual(recorder.ended?.diagnostics, "a line for a developer")
        XCTAssertEqual(backend.send(FrameAction(json: .object(["kind": .string("quit")]))), 0)
    }

    func testFramesThatWereNotTakenYetAreReplacedByTheNewest() throws {
        let scratch = try Scratch()
        let backend = try Backend.start(executable: try FakeBackend.install(in: scratch), arguments: [])
        defer { backend.kill() }
        let recorder = Recorder(backend)
        try recorder.until("the first frame") { recorder.window != nil }
        let action = try XCTUnwrap(recorder.window?.log.toggle.action)
        for _ in 1...20 {
            backend.send(action)
        }
        // Not taken until the answers are in: only the newest frame is kept.
        let deadline = Date().addingTimeInterval(30)
        while scratch.read("received.txt").split(separator: "\n").count < 20 && Date() < deadline {
            Thread.sleep(forTimeInterval: 0.05)
        }
        Thread.sleep(forTimeInterval: 0.3)
        let events = backend.take()
        let frames = events.compactMap { event -> UInt64? in
            if case .frame(let seq, _) = event { return seq }
            return nil
        }
        XCTAssertEqual(frames, [20])
        backend.quit()
        try recorder.until("the end") { recorder.ended != nil }
    }

    func testAMissingProgramCannotBeStarted() {
        XCTAssertThrowsError(try Backend.start(executable: "/no/such/wpi-backend", arguments: [])) { error in
            guard case BackendError.cannotStart(let reason)? = error as? BackendError else {
                return XCTFail("\(error)")
            }
            XCTAssertTrue(reason.contains("/no/such/wpi-backend"), reason)
        }
    }

    func testALauncherThatFailsOrIsCancelledIsTold() throws {
        let scratch = try Scratch()
        func launcher(_ script: String) -> Process {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: "/bin/sh")
            process.arguments = ["-c", script]
            return process
        }

        let cancelled = try NamedPipes.make(under: scratch.path)
        XCTAssertThrowsError(
            try Backend.connect(
                through: cancelled,
                launcher: launcher("echo '0:1: execution error: User canceled. (-128)' >&2; exit 1"))
        ) { error in
            XCTAssertEqual(error as? BackendError, .cancelled)
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: cancelled.folder))

        let failed = try NamedPipes.make(under: scratch.path)
        XCTAssertThrowsError(
            try Backend.connect(through: failed, launcher: launcher("echo 'it broke' >&2; exit 1"))
        ) { error in
            XCTAssertEqual(error as? BackendError, .launchFailed("it broke"))
        }

        let silent = try NamedPipes.make(under: scratch.path)
        XCTAssertThrowsError(try Backend.connect(through: silent, launcher: launcher("exit 0"), patience: 0.3)) {
            error in
            XCTAssertEqual(error as? BackendError, .noAnswer)
        }
    }
}

final class LaunchTests: XCTestCase {
    func testTheShellCommandQuotesEveryWord() throws {
        let pipes = NamedPipes(folder: "/tmp/wpi-backend-AbC123")
        let command = AdminLaunch.shellCommand(
            backend: "/Applications/WPInternals.app/Contents/Helpers/wpi-backend", arguments: ["--demo"],
            home: "/Users/someone's home", pipes: pipes)
        XCTAssertEqual(
            command,
            #"HOME='/Users/someone'\''s home' '/Applications/WPInternals.app/Contents/Helpers/wpi-backend' '--demo'"#
                + #" < '/tmp/wpi-backend-AbC123/in' > '/tmp/wpi-backend-AbC123/out' 2>/dev/null &"#)
    }

    func testTheAppleScriptEscapesQuotesAndBackslashes() {
        let script = AdminLaunch.appleScript(running: #"echo "a\b" &"#, prompt: "Needs \"rights\"")
        XCTAssertEqual(
            script,
            #"do shell script "echo \"a\\b\" &" with prompt "Needs \"rights\"" with administrator privileges"#)
        XCTAssertEqual(AdminLaunch.osascriptArguments(script: script), ["-e", script])
        XCTAssertTrue(AdminLaunch.isCancellation("execution error: User canceled. (-128)"))
        XCTAssertFalse(AdminLaunch.isCancellation("execution error: something else (-1)"))
    }

    func testTheBackendIsFoundInTheOrderOfTheBrief() {
        let executable = "/Applications/WPInternals.app/Contents/MacOS/WPInternals"
        let bundle = "/Applications/WPInternals.app"
        let beside = "/Applications/WPInternals.app/Contents/MacOS/wpi-backend"
        let helper = "/Applications/WPInternals.app/Contents/Helpers/wpi-backend"

        let named = BackendLocator.find(
            environment: ["WPI_BACKEND": "/opt/wpi-backend"], executable: executable, bundle: bundle,
            exists: { _ in false })
        XCTAssertEqual(named, BackendLocation(path: "/opt/wpi-backend", exists: false, fromEnvironment: true))
        XCTAssertTrue(named.problem.hasPrefix("WPI_BACKEND names /opt/wpi-backend"))

        XCTAssertEqual(
            BackendLocator.find(environment: [:], executable: executable, bundle: bundle, exists: { _ in true }).path,
            beside)
        XCTAssertEqual(
            BackendLocator.find(
                environment: [:], executable: executable, bundle: bundle, exists: { $0 == helper }
            ).path, helper)
        let missing = BackendLocator.find(environment: [:], executable: executable, bundle: bundle, exists: { _ in false })
        XCTAssertEqual(missing, BackendLocation(path: helper, exists: false, fromEnvironment: false))
        XCTAssertTrue(missing.problem.contains("WPI_BACKEND"))

        // Run from the build folder, without a bundle.
        let built = BackendLocator.find(
            environment: [:], executable: "/src/macos/.build/debug/WPInternals", bundle: "/src/macos/.build/debug",
            exists: { _ in false })
        XCTAssertEqual(built.path, "/src/macos/.build/debug/wpi-backend")
    }

    func testTheArgumentsPassTheDemoOnAndLeaveTheSystemsToIt() {
        XCTAssertEqual(AppArguments.parse([]), AppArguments(backendArguments: [], problem: nil))
        XCTAssertEqual(AppArguments.parse(["--demo"]).backendArguments, ["--demo"])
        // The backend also hears that this front end can get administrator
        // rights for it.
        XCTAssertEqual(AppArguments.parse(["--demo"]).launchArguments, ["--demo", "--can-elevate"])
        XCTAssertEqual(AppArguments.parse([]).launchArguments, ["--can-elevate"])
        XCTAssertEqual(
            AppArguments.parse(["-NSDocumentRevisionsDebugMode", "YES", "--demo-unlocked", "-psn_0_1234"]),
            AppArguments(backendArguments: ["--demo-unlocked"], problem: nil))
        XCTAssertEqual(AppArguments.parse(["--demo", "--demo-unlocked"]).problem, Texts.twoDemos)
        XCTAssertNotNil(AppArguments.parse(["--render"]).problem)
    }

    func testTheArgumentsPassTheSocketOn() {
        for given in [["--socket", "01:2.3"], ["--socket=01:2.3"]] {
            let arguments = AppArguments.parse(given)
            XCTAssertEqual(arguments, AppArguments(backendArguments: ["--socket", "01:2.3"], problem: nil))
            XCTAssertEqual(arguments.launchArguments, ["--socket", "01:2.3", "--can-elevate"])
            // A real phone, whose disk needs the permissions.
            XCTAssertFalse(arguments.isDemo)
        }
        let both = AppArguments.parse(["--socket", "USB 1", "--demo"])
        XCTAssertEqual(both.backendArguments, ["--demo", "--socket", "USB 1"])
        XCTAssertTrue(both.isDemo)
        XCTAssertTrue(AppArguments.parse(["--demo-unlocked"]).isDemo)
        XCTAssertFalse(AppArguments.parse([]).isDemo)
        for without in [["--socket"], ["--socket="], ["--socket", "--demo"]] {
            XCTAssertEqual(AppArguments.parse(without).problem, Texts.noSocket)
        }
    }
}
