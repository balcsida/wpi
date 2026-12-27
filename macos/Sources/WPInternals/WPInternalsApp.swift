import AppKit
import SwiftUI
import WPICore

@main
struct WPInternalsApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    var body: some Scene {
        Window(Texts.appName, id: "main") {
            ContentView(store: delegate.store)
        }
        .defaultSize(width: 1000, height: 720)
        .commands {
            AppCommands(store: delegate.store)
        }
    }
}

/// Starts the backend and lets it end before the app quits.
@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    let store = AppStore()
    private var quitting = false

    func applicationDidFinishLaunching(_ notification: Notification) {
        store.launch()
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        if quitting {
            // Already waiting for the backend.
            return .terminateCancel
        }
        guard store.hasBackend else {
            return .terminateNow
        }
        if store.isBusy && !Platform.confirmQuitWhileBusy() {
            return .terminateCancel
        }
        quitting = true
        store.quitBackend {
            NSApp.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }
}

/// The menu commands.
struct AppCommands: Commands {
    let store: AppStore

    var body: some Commands {
        CommandGroup(replacing: .appInfo) {
            Button(Texts.about) {
                store.showAbout()
            }
        }
        CommandGroup(replacing: .newItem) {
            Button(Texts.useAdministratorRights) {
                store.useAdministratorRights()
            }
            .disabled(!store.canUseAdministratorRights)
            Button(Texts.startAgain) {
                store.restart()
            }
            .disabled(!store.canRestart)
        }
        CommandGroup(after: .sidebar) {
            Divider()
            Button(store.window?.log.toggle.label ?? Texts.toggleLog) {
                store.toggleLog()
            }
            .keyboardShortcut("l", modifiers: [.command, .shift])
            .disabled(store.window == nil)
            ModeCommands(store: store)
        }
        CommandMenu(Texts.goMenu) {
            ForEach(store.window?.sidebarItems ?? []) { item in
                GoCommand(item: item, store: store)
            }
        }
        CommandGroup(replacing: .help) {
            Button(Texts.help) {
                store.goToPage("help")
            }
            .disabled(store.window?.sidebarItem(page: "help") == nil)
        }
    }
}

/// The shortcut with a number key, for 1 to 9. Other numbers have none: a
/// number of two digits is not one key.
private func digitShortcut(_ number: Int, modifiers: EventModifiers) -> KeyboardShortcut? {
    guard (1...9).contains(number), let key = String(number).first else {
        return nil
    }
    return KeyboardShortcut(KeyEquivalent(key), modifiers: modifiers)
}

/// The two modes as menu commands.
struct ModeCommands: View {
    let store: AppStore

    var body: some View {
        let options: [OptionModel] = store.window?.mode.options ?? []
        Divider()
        ForEach(options) { option in
            Button(option.label) {
                store.chooseMode(option.index)
            }
            .keyboardShortcut(digitShortcut(option.index + 1, modifiers: [.command, .option]))
            .disabled(store.window?.mode.selected == option.index)
        }
    }
}

/// A page in the Go menu.
struct GoCommand: View {
    let item: SidebarItem
    let store: AppStore

    var body: some View {
        if let number = item.shortcut {
            Button(item.title) {
                store.navigate(to: item.id)
            }
            .keyboardShortcut(digitShortcut(number, modifiers: .command))
        } else {
            Button(item.title) {
                store.navigate(to: item.id)
            }
        }
    }
}
