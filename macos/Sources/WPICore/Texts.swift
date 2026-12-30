import Foundation

/// The texts of the app itself. Everything about the phone comes from the
/// backend; these are only about the app and its backend.
public enum Texts {
    // MARK: Menus and buttons

    /// The menu command that starts the backend again as root.
    public static let useAdministratorRights = "Use Administrator Rights..."
    /// The name of the program, for the window before the first frame.
    public static let appName = "Windows Phone Internals"
    /// The menu command for the log, when the frame does not name it.
    public static let toggleLog = "Show or Hide Log"
    /// The About menu command.
    public static let about = "About Windows Phone Internals"
    /// The Help menu command.
    public static let help = "Windows Phone Internals Help"
    /// The button that starts the backend again after it ended.
    public static let startAgain = "Start Again"
    /// The menu for the pages.
    public static let goMenu = "Go"
    /// The badge that says that the backend runs as root.
    public static let administratorBadge = "Administrator rights"
    /// The tooltip of that badge.
    public static let administratorBadgeHelp =
        "The part of the program that talks to the phone runs with administrator rights."
    /// What a file row shows before a file was chosen.
    public static let nothingChosen = "Not chosen"
    /// What is shown while the backend starts.
    public static let starting = "Starting"
    /// The tooltip of the spinner while an operation runs.
    public static let busy = "An operation is running on the phone."
    /// What a screen reader calls the "?" next to a term.
    public static func explains(_ term: String) -> String {
        "Explain \(term)"
    }
    /// What a screen reader says after the step the assistant is at.
    public static let stepCurrent = "current step"
    /// What a screen reader says after a step the assistant is past.
    public static let stepDone = "done"
    /// What a screen reader says after a step that is still to come.
    public static let stepToCome = "not yet"

    // MARK: Administrator rights

    /// The headline of the page that asks for the permissions.
    public static let permissionsTitle = "Permissions for the disk of the phone"
    /// Why they are needed.
    public static let permissionsExplanation =
        "Unlocking reads and writes the disk of the phone directly, in mass storage mode. "
        + "macOS allows that only with both of these. Without them an unlock would stop half way."
    /// The first permission, as System Settings calls it.
    public static let fullDiskAccess = "Full Disk Access"
    /// How to give it.
    public static let fullDiskAccessExplanation =
        "Open System Settings, click Full Disk Access and drag the icon that appears under the window into the list. "
        + "If macOS wants to quit and reopen the program, let it."
    /// The button that opens the list.
    public static let openSystemSettings = "Open System Settings"
    /// Next to the icon that is dragged.
    public static let dragGuide =
        "Click Full Disk Access in System Settings and drag this icon into the list. If the list takes no "
        + "icons, click + below it and drag the icon into the window that opens. Then confirm what macOS asks. "
        + "If the app is in the list already, that is an older copy: remove it with - first."
    /// The second permission.
    public static let adminRights = "Administrator rights"
    /// How it is given.
    public static let adminExplanation =
        "After \"Continue\" macOS asks for your password. "
        + "Only the part of this program that talks to the phone runs with these rights."
    /// The state of a permission, for VoiceOver.
    public static let granted = "Granted"
    /// The state of a permission, for VoiceOver.
    public static let needed = "Needed"
    /// The button that goes on without the permissions.
    public static let notNow = "Not Now"
    /// The button that agrees.
    public static let adminContinue = "Continue"
    /// The button that does not.
    public static let cancel = "Cancel"
    /// The text macOS shows in its password dialog.
    public static let adminPrompt =
        "Windows Phone Internals needs administrator rights to open the disk of the phone."
    /// Why the menu command cannot be used now.
    public static let adminWhileBusy = "Wait until the operation on the phone has ended."
    /// The password was not given.
    public static let adminCancelled =
        "No administrator password was given. The program goes on without administrator rights."
    /// The headline when the switch failed.
    public static let adminFailedTitle = "The program could not get administrator rights"

    /// `osascript` failed.
    public static func adminFailed(_ said: String) -> String {
        said.isEmpty
            ? "macOS did not start the program with administrator rights."
            : "macOS did not start the program with administrator rights: \(said)"
    }

    /// The backend never opened its pipes.
    public static let adminNoAnswer =
        "The program was started with administrator rights but did not answer."

    /// The pipes could not be made.
    public static func adminPipes(_ reason: String) -> String {
        "The connection to the program with administrator rights could not be made: \(reason)"
    }

    // MARK: Quitting

    /// The question when the app quits during an operation.
    public static let quitWhileBusyQuestion = "An operation is running on the phone"
    /// What it means.
    public static let quitWhileBusyExplanation =
        "It is not cut off, because that could leave the phone unable to start. "
        + "The program quits when the operation has ended."
    /// The button that quits after the operation.
    public static let quitWhenDone = "Quit When Done"

    // MARK: The backend

    /// The headline when the backend could not be started.
    public static let cannotStartTitle = "The program could not start"
    /// The headline when the backend ended by itself.
    public static let endedTitle = "The program stopped"

    /// What the window says when the backend ended by itself.
    public static func ended(exitCode: Int32?) -> String {
        let how = exitCode.map { " with exit code \($0)" } ?? ""
        return "The part of the program that talks to the phone stopped\(how). "
            + "Start it again to go on."
    }

    /// The backend could not be started.
    public static func cannotStart(_ path: String, _ reason: String) -> String {
        "The backend \(path) could not be started: \(reason)"
    }

    /// `WPI_BACKEND` names a file that is not there.
    public static func backendNotAtVariable(_ path: String) -> String {
        "\(BackendLocator.environmentVariable) names \(path), and there is no such file."
    }

    /// The backend is not in the app.
    public static func backendMissing(_ path: String) -> String {
        "\(BackendLocator.fileName) is not in the app. It was expected at \(path). "
            + "Put it there, or set \(BackendLocator.environmentVariable) to its path."
    }

    /// The backend speaks another version of the protocol.
    public static func otherProtocol(_ version: Int) -> String {
        "The backend speaks version \(version) of the protocol; this app speaks version "
            + "\(WireProtocol.version)."
    }

    /// Two demo arguments.
    public static let twoDemos = "Only one of --demo and --demo-unlocked can be given."

    /// `--socket` without a socket.
    public static let noSocket = "--socket needs a socket, as `wpi devices` shows it."

    /// An argument that is not known.
    public static func unknownArgument(_ argument: String) -> String {
        "The argument \(argument) is not known. The app takes --demo, --demo-unlocked and --socket."
    }

    // MARK: For a developer

    /// A line longer than the splitter keeps.
    public static let lineTooLong = "The backend sent a line that is too long to be a message. It was left out."

    /// A line of a type this version does not know.
    public static func unknownLineType(_ type: String) -> String {
        "The backend sent a line of the type \"\(type)\", which this version does not know."
    }

    /// A line that is not a message.
    public static func unreadableLine(_ reason: String) -> String {
        "A line of the backend could not be read: \(reason)"
    }

    /// An effect of a kind this version does not know.
    public static func unknownEffect(_ kind: String) -> String {
        "The backend asked for \"\(kind)\", which this version cannot do."
    }

    /// What stands in for an item of a kind this version does not know.
    public static func unknownItem(_ kind: String) -> String {
        "This version of the app cannot show a part of this page (\(kind))."
    }
}
