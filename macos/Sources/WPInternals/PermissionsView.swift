import AppKit
import SwiftUI
import WPICore

/// What the program needs before it can open the disk of a phone, and the
/// way to get it: Full Disk Access first, then the administrator password.
struct PermissionsView: View {
    let store: AppStore
    @State private var fullDiskAccess = Platform.hasFullDiskAccess

    var body: some View {
        VStack(alignment: .leading, spacing: Design.cardSpacing) {
            Text(Texts.permissionsTitle)
                .font(.title.bold())
            Text(Texts.permissionsExplanation)
                .foregroundStyle(.secondary)
            PermissionRow(
                title: Texts.fullDiskAccess, explanation: Texts.fullDiskAccessExplanation, granted: fullDiskAccess
            ) {
                Button(Texts.openSystemSettings) {
                    DragGuide.open()
                }
            }
            PermissionRow(title: Texts.adminRights, explanation: Texts.adminExplanation, granted: false) {
                EmptyView()
            }
            HStack(spacing: Design.buttonGap) {
                Spacer()
                Button(Texts.notNow) {
                    store.answerPermissions(false)
                }
                .keyboardShortcut(.cancelAction)
                Button(Texts.adminContinue) {
                    store.answerPermissions(true)
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!fullDiskAccess)
            }
        }
        .padding(Design.pagePadding)
        .frame(maxWidth: Design.pageWidth)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task {
            // macOS does not tell when the user grants the access.
            while !Task.isCancelled {
                let granted = Platform.hasFullDiskAccess
                if granted && !fullDiskAccess {
                    DragGuide.close()
                    NSApp.activate()
                }
                fullDiskAccess = granted
                DragGuide.follow()
                try? await Task.sleep(for: .milliseconds(500))
            }
        }
        .onDisappear {
            DragGuide.close()
        }
    }
}

/// One permission: whether it is there, what it is for and how to get it.
private struct PermissionRow<Action: View>: View {
    let title: String
    let explanation: String
    let granted: Bool
    @ViewBuilder let action: Action

    var body: some View {
        HStack(alignment: .top, spacing: Design.labelGap) {
            Image(systemName: granted ? "checkmark.circle.fill" : "circle")
                .font(.title2)
                .foregroundStyle(granted ? Color.green : Color.secondary)
                .accessibilityLabel(granted ? Texts.granted : Texts.needed)
            VStack(alignment: .leading, spacing: 4) {
                Text(title)
                    .font(.headline)
                Text(explanation)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer()
            if !granted {
                action
            }
        }
    }
}

/// The small window under System Settings with the icon of the app, to be
/// dragged into the list there.
@MainActor
private enum DragGuide {
    private static var panel: NSPanel?

    /// Opens the page of System Settings and the window with the icon.
    static func open() {
        Platform.open("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        guard panel == nil else {
            return
        }
        let made = NSPanel(
            contentRect: .zero, styleMask: [.titled, .closable, .utilityWindow, .nonactivatingPanel],
            backing: .buffered, defer: false)
        made.title = Texts.appName
        made.level = .floating
        // The user is in System Settings while it is needed.
        made.hidesOnDeactivate = false
        made.isReleasedWhenClosed = false
        made.contentView = NSHostingView(rootView: DragGuideView())
        made.setContentSize(made.contentView?.fittingSize ?? .zero)
        made.center()
        made.orderFrontRegardless()
        panel = made
    }

    static func close() {
        panel?.close()
        panel = nil
    }

    /// Keeps the window under the one of System Settings, on the screen.
    static func follow() {
        guard let panel, let settings = settingsFrame() else {
            return
        }
        var origin = NSPoint(x: settings.midX - panel.frame.width / 2, y: settings.minY - panel.frame.height - 8)
        if let screen = NSScreen.screens.first(where: { $0.frame.intersects(settings) }) {
            origin.y = max(origin.y, screen.visibleFrame.minY)
        }
        panel.setFrameOrigin(origin)
    }

    private static func settingsFrame() -> NSRect? {
        let owners = NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.systempreferences")
            .map(\.processIdentifier)
        let windows = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID) as? [[CFString: Any]] ?? []
        for window in windows {
            guard let owner = window[kCGWindowOwnerPID] as? pid_t, owners.contains(owner),
                window[kCGWindowLayer] as? Int == 0,
                let bounds = window[kCGWindowBounds] as? NSDictionary,
                let frame = CGRect(dictionaryRepresentation: bounds), let main = NSScreen.screens.first
            else {
                continue
            }
            // The window list counts from the top of the main screen.
            return NSRect(
                x: frame.minX, y: main.frame.maxY - frame.maxY, width: frame.width, height: frame.height)
        }
        return nil
    }
}

private struct DragGuideView: View {
    var body: some View {
        HStack(spacing: Design.labelGap) {
            Image(nsImage: NSApp.applicationIconImage)
                .resizable()
                .frame(width: 64, height: 64)
                .onDrag {
                    NSItemProvider(object: Bundle.main.bundleURL as NSURL)
                }
                .accessibilityLabel(Texts.appName)
            Text(Texts.dragGuide)
                .fixedSize(horizontal: false, vertical: true)
                .frame(width: 320, alignment: .leading)
        }
        .padding(Design.pagePadding / 2)
    }
}
