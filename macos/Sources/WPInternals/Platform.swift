import AppKit
import SwiftUI
import UniformTypeIdentifiers
import UserNotifications
import WPICore

/// The name of the one notification of the app: a new request takes the
/// place of the one before.
private let attentionNotification = "restart-the-phone"

/// What the app asks of macOS: links, the clipboard, file panels, alerts and
/// the About panel.
@MainActor
enum Platform {
    /// Opens a web address in the browser.
    static func open(_ address: String) {
        guard let url = URL(string: address) else {
            return
        }
        NSWorkspace.shared.open(url)
    }

    /// The request for attention in the Dock that runs, if any.
    private static var attentionRequest: Int?

    /// Tells the user outside the window what the app waits for: to restart
    /// the phone by hand. The icon in the Dock jumps until the app comes to
    /// the front, and a notification is shown if the user lets the app show
    /// them. macOS shows it only while the app is not in front, where the
    /// page says the same.
    static func askForAttention(title: String, text: String) {
        if let running = attentionRequest {
            NSApp.cancelUserAttentionRequest(running)
        }
        attentionRequest = NSApp.requestUserAttention(.criticalRequest)
        // Notifications belong to an app bundle: a bare program has none.
        guard Bundle.main.bundleIdentifier != nil else {
            return
        }
        Task {
            await notify(title: title, text: text)
        }
    }

    /// Takes back what `askForAttention` did.
    static func endAttention() {
        if let running = attentionRequest {
            NSApp.cancelUserAttentionRequest(running)
            attentionRequest = nil
        }
        guard Bundle.main.bundleIdentifier != nil else {
            return
        }
        let center = UNUserNotificationCenter.current()
        center.removePendingNotificationRequests(withIdentifiers: [attentionNotification])
        center.removeDeliveredNotifications(withIdentifiers: [attentionNotification])
    }

    /// Shows the notification. The first time, macOS asks the user whether
    /// the app may show notifications; without that nothing is shown.
    nonisolated private static func notify(title: String, text: String) async {
        let center = UNUserNotificationCenter.current()
        guard (try? await center.requestAuthorization(options: [.alert, .sound])) == true else {
            return
        }
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = text
        content.sound = .default
        let request = UNNotificationRequest(
            identifier: attentionNotification, content: content, trigger: nil)
        try? await center.add(request)
    }

    /// Puts a text on the clipboard.
    static func copy(_ text: String) {
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
    }

    /// Asks for a file or a folder, and calls `chosen` with its path if one
    /// was chosen.
    static func pickFile(_ plan: FilePanelPlan, chosen: @escaping (String) -> Void) {
        let panel: NSSavePanel
        switch plan.mode {
        case .open, .folder:
            let open = NSOpenPanel()
            open.canChooseFiles = plan.mode == .open
            open.canChooseDirectories = plan.mode == .folder
            open.allowsMultipleSelection = false
            open.canCreateDirectories = plan.mode == .folder
            panel = open
        case .save:
            let save = NSSavePanel()
            save.canCreateDirectories = true
            if let name = plan.suggestedName {
                save.nameFieldStringValue = name
            }
            panel = save
        }
        panel.title = plan.title
        panel.message = plan.title
        let types = plan.extensions.compactMap { UTType(filenameExtension: $0) }
        if !types.isEmpty {
            panel.allowedContentTypes = types
        }
        let finish: (NSApplication.ModalResponse) -> Void = { response in
            guard response == .OK, let url = panel.url else {
                return
            }
            chosen(url.path(percentEncoded: false))
        }
        if let window = NSApp.keyWindow, window.attachedSheet == nil {
            panel.beginSheetModal(for: window, completionHandler: finish)
        } else {
            panel.begin(completionHandler: finish)
        }
    }

    /// Whether this process may open raw disks. The first disk is the one
    /// inside the Mac: it never belongs to the user, as a mounted disk image
    /// does.
    static var mayOpenDisks: Bool {
        access("/dev/rdisk0", R_OK) == 0
    }

    /// Asks whether the backend may be started again with administrator
    /// rights, and says why they are needed.
    static func confirmAdministratorRights() -> Bool {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = Texts.adminQuestion
        alert.informativeText = Texts.adminExplanation
        alert.addButton(withTitle: Texts.adminContinue)
        alert.addButton(withTitle: Texts.cancel)
        return alert.runModal() == .alertFirstButtonReturn
    }

    /// Asks whether to quit once the running operation has ended.
    static func confirmQuitWhileBusy() -> Bool {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = Texts.quitWhileBusyQuestion
        alert.informativeText = Texts.quitWhileBusyExplanation
        alert.addButton(withTitle: Texts.quitWhenDone)
        alert.addButton(withTitle: Texts.cancel)
        return alert.runModal() == .alertFirstButtonReturn
    }

    /// Says that something did not work.
    static func showProblem(title: String, message: String) {
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = title
        alert.informativeText = message
        alert.runModal()
    }

    /// Shows the standard About panel with the credits of the About page.
    static func showAbout(_ credits: Credits) {
        var options: [NSApplication.AboutPanelOptionKey: Any] = [
            .applicationName: credits.name,
            .applicationVersion: credits.version,
            // Without this the panel adds the bundle version in brackets.
            .version: "",
            .credits: creditsText(credits),
        ]
        if !credits.copyright.isEmpty {
            options[NSApplication.AboutPanelOptionKey(rawValue: "Copyright")] = credits.copyright
        }
        NSApp.orderFrontStandardAboutPanel(options: options)
        NSApp.activate()
    }

    private static func creditsText(_ credits: Credits) -> NSAttributedString {
        let centered = NSMutableParagraphStyle()
        centered.alignment = .center
        let plain: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: NSFont.smallSystemFontSize),
            .foregroundColor: NSColor.labelColor,
            .paragraphStyle: centered,
        ]
        let text = NSMutableAttributedString()
        for note in credits.notes {
            text.append(NSAttributedString(string: note + "\n", attributes: plain))
        }
        for link in credits.links {
            var linked = plain
            if let url = URL(string: link.url) {
                linked[.link] = url
            }
            text.append(NSAttributedString(string: link.name, attributes: linked))
            text.append(NSAttributedString(string: "\n", attributes: plain))
        }
        return text
    }
}

extension Tint {
    /// The SwiftUI colour.
    var color: Color {
        switch self {
        case .primary: return .primary
        case .secondary: return .secondary
        case .accent: return .accentColor
        case .green: return .green
        case .red: return .red
        case .orange: return .orange
        }
    }
}

extension TextFont {
    /// The SwiftUI font.
    var font: Font {
        switch self {
        case .body: return .body
        case .strong: return .body.weight(.semibold)
        case .heading: return .headline
        case .title: return .title2.weight(.semibold)
        case .hint: return .callout
        case .monospace: return .body.monospaced()
        }
    }
}
