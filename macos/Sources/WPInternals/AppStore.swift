import AppKit
import Foundation
import Observation
import WPICore

/// What a view hands back when the user did something with it.
struct ItemActions {
    /// A button was clicked.
    let press: (ButtonModel) -> Void
    /// A link of a paragraph was clicked.
    let follow: (FrameAction) -> Void
    /// The text of a field changed.
    let edit: (String, FieldModel) -> Void
    /// A box was ticked or unticked.
    let tick: (Bool, CheckModel) -> Void
    /// An option of a choice was chosen.
    let choose: (Int, ChoiceModel) -> Void
    /// A details item was opened or closed, by its key.
    let expand: (Bool, String) -> Void
}

/// What the window shows when there is no backend to draw.
struct Notice: Equatable {
    /// The headline.
    var title: String
    /// What happened and what to do.
    var message: String
    /// What the backend said last, for a developer.
    var details: String?
    /// Whether "Start Again" can help.
    var canRestart: Bool
}

/// Where the app is with its backend.
enum Phase: Equatable {
    /// The backend starts; no frame yet.
    case starting
    /// Frames come.
    case running
    /// There is no backend, for the reason given.
    case stopped(Notice)
}

/// The one store of the app: the backend, the newest frame and what the
/// window shows. Everything about the frame is decided by `ClientState` in
/// WPICore; this class connects it with the process and with AppKit.
@MainActor
@Observable
final class AppStore {
    /// What the window shows, once the first frame came.
    private(set) var window: WindowModel?
    /// Where the app is with its backend.
    private(set) var phase: Phase = .starting
    /// Whether the backend runs with administrator rights.
    private(set) var administrator = false
    /// Whether the backend is being started again as root.
    private(set) var switching = false
    /// Whether the window shows what the disk of a phone needs.
    private(set) var askingPermissions = false

    @ObservationIgnored private var state = ClientState()
    @ObservationIgnored private var backend: Backend?
    @ObservationIgnored private var listener: Task<Void, Never>?
    private let arguments: AppArguments
    @ObservationIgnored private var quitting = false
    @ObservationIgnored private var quitCompletion: (() -> Void)?
    @ObservationIgnored private var afterEnd: [() -> Void] = []

    init(arguments: [String] = Array(CommandLine.arguments.dropFirst())) {
        self.arguments = AppArguments.parse(arguments)
    }

    // MARK: - State for the menus

    /// Whether an operation runs on the phone.
    var isBusy: Bool {
        window?.busy ?? false
    }

    /// Whether a backend is there to talk to.
    var hasBackend: Bool {
        backend != nil
    }

    /// Whether "Use Administrator Rights..." can be used now.
    var canUseAdministratorRights: Bool {
        phase == .running && !administrator && !switching && !askingPermissions
    }

    /// Whether "Start Again" can be used now.
    var canRestart: Bool {
        if case .stopped(let notice) = phase {
            return notice.canRestart
        }
        return false
    }

    /// The closures the views call.
    var actions: ItemActions {
        ItemActions(
            press: { [weak self] button in self?.press(button) },
            follow: { [weak self] link in self?.follow(link) },
            edit: { [weak self] text, field in self?.edit(text, field: field) },
            tick: { [weak self] checked, box in self?.tick(checked, box: box) },
            choose: { [weak self] index, choice in self?.choose(index, in: choice) },
            expand: { [weak self] open, key in self?.setExpanded(open, key: key) })
    }

    // MARK: - The backend

    /// Starts the backend when the app opens. Without the right to open the
    /// disk of a phone it asks for the permissions first, before a phone is
    /// switched to mass storage mode for nothing.
    func launch() {
        // The demo has arguments, and its disk is in memory.
        guard arguments.problem == nil, arguments.backendArguments.isEmpty, locateBackend().exists,
            !Platform.mayOpenDisks
        else {
            start()
            return
        }
        askingPermissions = true
    }

    /// Starts the backend, unless one runs.
    func start() {
        guard backend == nil else {
            return
        }
        if let problem = arguments.problem {
            phase = .stopped(Notice(title: Texts.cannotStartTitle, message: problem, details: nil, canRestart: false))
            return
        }
        let location = locateBackend()
        guard location.exists else {
            phase = .stopped(
                Notice(title: Texts.cannotStartTitle, message: location.problem, details: nil, canRestart: true))
            return
        }
        do {
            let started = try Backend.start(executable: location.path, arguments: arguments.launchArguments)
            adopt(started, administrator: false)
        } catch {
            phase = .stopped(
                Notice(
                    title: Texts.cannotStartTitle, message: String(describing: error), details: nil, canRestart: true))
        }
    }

    /// Starts the backend again after it ended.
    func restart() {
        guard backend == nil, !switching else {
            return
        }
        phase = .starting
        start()
    }

    private func locateBackend() -> BackendLocation {
        BackendLocator.find(
            environment: ProcessInfo.processInfo.environment,
            executable: Bundle.main.executablePath,
            bundle: Bundle.main.bundlePath,
            exists: { FileManager.default.isExecutableFile(atPath: $0) })
    }

    private func adopt(_ started: Backend, administrator: Bool) {
        state.reset()
        backend = started
        self.administrator = administrator
        window = nil
        phase = .starting
        listener = Task { [weak self] in
            for await _ in started.news {
                self?.drain(started)
            }
            self?.drain(started)
        }
    }

    /// Takes in what the backend reported, and does what it asks.
    private func drain(_ source: Backend) {
        guard source === backend else {
            return
        }
        var chores: [Chore] = []
        for event in source.take() {
            chores.append(contentsOf: state.take(event))
        }
        if let end = state.end {
            ended(end)
        } else if state.frame != nil && phase != .running {
            phase = .running
        }
        refresh()
        for chore in chores {
            perform(chore)
        }
    }

    private func ended(_ end: BackendEnd) {
        backend = nil
        listener = nil
        if switching {
            phase = .starting
        } else if !quitting {
            phase = .stopped(
                Notice(
                    title: Texts.endedTitle, message: Texts.ended(exitCode: end.exitCode),
                    details: end.diagnostics.isEmpty ? nil : end.diagnostics, canRestart: true))
        }
        let waiting = afterEnd
        afterEnd = []
        for next in waiting {
            next()
        }
        if quitting {
            completeQuit()
        }
    }

    private func refresh() {
        let next = state.window(administrator: administrator)
        if next != window {
            window = next
        }
    }

    private func perform(_ chore: Chore) {
        switch chore {
        case .openURL(let address):
            Platform.open(address)
        case .copy(let text):
            Platform.copy(text)
        case .pickFile(let plan, let then):
            Platform.pickFile(plan) { [weak self] path in
                self?.choose(path: path, then: then)
            }
        case .quit:
            NSApp.terminate(nil)
        case .useAdministratorRights:
            useAdministratorRights()
        case .showAbout(let credits):
            Platform.showAbout(credits)
        case .report(let message):
            NSLog("wpi-backend: %@", message)
        case .askAttention(let title, let text):
            Platform.askForAttention(title: title, text: text)
        case .endAttention:
            Platform.endAttention()
        }
    }

    /// Sends through the backend of the moment; 0 when there is none.
    private func sender() -> Sender {
        let current = backend
        return { action, value in
            current?.send(action, value: value) ?? 0
        }
    }

    // MARK: - What the user did

    func press(_ button: ButtonModel) {
        state.press(button, send: sender())
    }

    func follow(_ link: FrameAction) {
        state.follow(link, send: sender())
    }

    func edit(_ text: String, field: FieldModel) {
        state.type(text, into: field, send: sender())
        refresh()
    }

    func tick(_ checked: Bool, box: CheckModel) {
        state.tick(checked, box: box, send: sender())
        refresh()
    }

    func choose(_ index: Int, in choice: ChoiceModel) {
        state.choose(index, in: choice, send: sender())
        refresh()
    }

    func chooseMode(_ index: Int) {
        guard let mode = window?.mode else {
            return
        }
        state.chooseMode(index, mode: mode, send: sender())
        refresh()
    }

    /// A page was chosen in the sidebar or the Go menu, by its sidebar id.
    func navigate(to id: String?) {
        guard let id, let window, let item = window.sidebarItems.first(where: { $0.id == id }) else {
            return
        }
        state.navigate(to: item, from: window.selection, send: sender())
        refresh()
    }

    /// Goes to a page by the id the frame gives it, such as `help`.
    func goToPage(_ pageID: String) {
        navigate(to: window?.sidebarItem(page: pageID)?.id)
    }

    func setExpanded(_ open: Bool, key: String) {
        state.setExpanded(open, key: key)
        refresh()
    }

    /// Escape or the close box on the sheet.
    func closeSheet() {
        if let sheet = window?.sheet {
            state.close(sheet, send: sender())
        }
    }

    func toggleLog() {
        if let toggle = window?.log.toggle {
            press(toggle)
        }
    }

    func choose(path: String, then: FrameAction) {
        state.choose(path: path, then: then, send: sender())
    }

    func showAbout() {
        if let credits = state.askForAbout(send: sender()) {
            Platform.showAbout(credits)
        }
        refresh()
    }

    // MARK: - Quitting

    /// Ends the backend and calls `completion` when it is gone. A backend
    /// that runs an operation is waited for as long as it takes, because
    /// the operation may be writing to the phone; otherwise for ten seconds
    /// at most.
    func quitBackend(completion: @escaping () -> Void) {
        guard let backend else {
            completion()
            return
        }
        quitting = true
        quitCompletion = completion
        backend.quit()
        if !isBusy {
            Task { [weak self] in
                try? await Task.sleep(nanoseconds: 10_000_000_000)
                guard let self, self.quitCompletion != nil else {
                    return
                }
                self.backend?.kill()
                self.completeQuit()
            }
        }
    }

    private func completeQuit() {
        let completion = quitCompletion
        quitCompletion = nil
        completion?()
    }

    // MARK: - Administrator rights

    /// Asks for what the disk of a phone needs. The answer comes to
    /// `answerPermissions`.
    func useAdministratorRights() {
        guard canUseAdministratorRights else {
            return
        }
        guard !isBusy else {
            Platform.showProblem(title: Texts.permissionsTitle, message: Texts.adminWhileBusy)
            return
        }
        askingPermissions = true
    }

    /// Starts the backend as root, in place of the one that runs, if any.
    /// The app stays a normal process; only the backend gets the rights, and
    /// it is reached over two named pipes. Declined, all goes on without.
    func answerPermissions(_ agreed: Bool) {
        guard askingPermissions else {
            return
        }
        if agreed && isBusy {
            Platform.showProblem(title: Texts.permissionsTitle, message: Texts.adminWhileBusy)
            return
        }
        askingPermissions = false
        guard agreed else {
            start()
            return
        }
        let location = locateBackend()
        guard location.exists else {
            start()
            Platform.showProblem(title: Texts.adminFailedTitle, message: location.problem)
            return
        }
        switching = true
        guard let backend else {
            launchAsAdministrator(location.path)
            return
        }
        afterEnd.append { [weak self] in
            self?.launchAsAdministrator(location.path)
        }
        backend.quit()
    }

    private func launchAsAdministrator(_ path: String) {
        // Without the word about administrator rights: this backend has them.
        let backendArguments = arguments.backendArguments
        let home = NSHomeDirectory()
        Task { [weak self] in
            let connecting = Task.detached { () -> Result<Backend, Error> in
                do {
                    let pipes = try NamedPipes.make()
                    let command = AdminLaunch.shellCommand(
                        backend: path, arguments: backendArguments, home: home, pipes: pipes)
                    let launcher = Process()
                    launcher.executableURL = URL(fileURLWithPath: AdminLaunch.osascript)
                    launcher.arguments = AdminLaunch.osascriptArguments(
                        script: AdminLaunch.appleScript(running: command))
                    return .success(try Backend.connect(through: pipes, launcher: launcher))
                } catch {
                    return .failure(error)
                }
            }
            let result = await connecting.value
            self?.finishSwitch(result)
        }
    }

    private func finishSwitch(_ result: Result<Backend, Error>) {
        switching = false
        switch result {
        case .success(let elevated):
            adopt(elevated, administrator: true)
        case .failure(let error):
            // Go on as before, without the rights.
            start()
            if let reason = error as? BackendError, reason == .cancelled {
                return
            }
            Platform.showProblem(title: Texts.adminFailedTitle, message: String(describing: error))
        }
    }
}
