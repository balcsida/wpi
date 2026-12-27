import SwiftUI
import WPICore

/// The window: a notice, the disclaimer, or the pages.
struct ContentView: View {
    let store: AppStore

    var body: some View {
        Group {
            if store.askingPermissions {
                PermissionsView(store: store)
            } else if case .stopped(let notice) = store.phase {
                NoticeView(notice: notice, restart: { store.restart() })
            } else if store.switching {
                StartingView()
            } else if let window = store.window {
                if let disclaimer = window.disclaimer {
                    DisclaimerView(overlay: disclaimer, actions: store.actions)
                } else {
                    MainView(store: store, window: window)
                }
            } else {
                StartingView()
            }
        }
        .frame(minWidth: 820, minHeight: 560)
    }
}

/// What is shown until the first frame comes.
struct StartingView: View {
    var body: some View {
        ProgressView(Texts.starting)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// What is shown when there is no backend.
struct NoticeView: View {
    let notice: Notice
    let restart: () -> Void

    var body: some View {
        ContentUnavailableView {
            Label(notice.title, systemImage: Symbol.stopped)
        } description: {
            Text(notice.message)
        } actions: {
            if notice.canRestart {
                Button(Texts.startAgain, action: restart)
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
            }
            if let details = notice.details {
                Text(details)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
                    .frame(maxWidth: 560, alignment: .leading)
            }
        }
    }
}

/// The disclaimer, instead of the pages until it is accepted.
struct DisclaimerView: View {
    let overlay: OverlayModel
    let actions: ItemActions

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let title = overlay.title {
                        Text(title)
                            .font(.title.bold())
                    }
                    ItemList(items: overlay.items, actions: actions)
                }
                .padding(32)
                .frame(maxWidth: 680, alignment: .leading)
                .frame(maxWidth: .infinity)
            }
            Divider()
            AnswerRow(buttons: overlay.buttons, actions: actions)
                .padding(16)
        }
    }
}

/// The buttons of an overlay at the trailing end, as in every Mac dialog.
struct AnswerRow: View {
    let buttons: [ButtonModel]
    let actions: ItemActions

    var body: some View {
        HStack(spacing: 8) {
            Spacer()
            ForEach(buttons) { button in
                ActionButtonView(model: button, press: actions.press)
            }
        }
    }
}

/// The sidebar, the page, the log and the overlays.
struct MainView: View {
    let store: AppStore
    let window: WindowModel

    var body: some View {
        NavigationSplitView {
            SidebarView(window: window, select: { store.navigate(to: $0) })
                .navigationSplitViewColumnWidth(min: 180, ideal: 220, max: 300)
        } detail: {
            DetailView(window: window, actions: store.actions)
        }
        .navigationTitle(window.title)
        .navigationSubtitle(window.subtitle)
        .toolbar {
            WindowToolbar(window: window, store: store)
        }
        .sheet(isPresented: sheetShown) {
            SheetView(store: store)
        }
    }

    private var sheetShown: Binding<Bool> {
        Binding(
            get: { store.window?.sheet != nil },
            set: { shown in
                if !shown {
                    store.closeSheet()
                }
            })
    }
}

/// The pages, in their groups.
struct SidebarView: View {
    let window: WindowModel
    let select: (String?) -> Void

    var body: some View {
        List(selection: selection) {
            ForEach(window.sidebar) { section in
                SidebarSectionView(section: section)
            }
        }
        .listStyle(.sidebar)
    }

    private var selection: Binding<String?> {
        Binding(get: { window.selection }, set: { select($0) })
    }
}

/// A group of pages.
struct SidebarSectionView: View {
    let section: SidebarSection

    var body: some View {
        if let title = section.title {
            Section(title) {
                SidebarRows(items: section.items)
            }
        } else {
            Section {
                SidebarRows(items: section.items)
            }
        }
    }
}

/// The pages of a group.
struct SidebarRows: View {
    let items: [SidebarItem]

    var body: some View {
        ForEach(items) { item in
            Label(item.title, systemImage: item.symbol)
                .tag(item.id)
        }
    }
}

/// The toolbar: the mode in the middle; at the end what goes on, which is
/// only to be read, and then the buttons.
struct WindowToolbar: ToolbarContent {
    let window: WindowModel
    let store: AppStore

    var body: some ToolbarContent {
        ToolbarItem(placement: .principal) {
            ModePicker(mode: window.mode, choose: { store.chooseMode($0) })
        }
        if window.busy || window.badges.contains(where: { $0.symbol == nil }) {
            // Outside of the glass, which says that something can be clicked.
            if #available(macOS 26, *) {
                ToolbarItem(placement: .primaryAction) { status }
                    .sharedBackgroundVisibility(.hidden)
            } else {
                ToolbarItem(placement: .primaryAction) { status }
            }
        }
        ToolbarItemGroup(placement: .primaryAction) {
            ForEach(window.badges) { badge in
                if let symbol = badge.symbol {
                    ExplainButton(
                        term: TermModel(name: badge.text, explanation: badge.help ?? badge.text), symbol: symbol)
                        .foregroundStyle(badge.tint.color)
                }
            }
            if let detail = window.phoneDetail {
                ExplainButton(term: TermModel(name: window.subtitle, explanation: detail), symbol: Symbol.phone)
            }
            Button {
                store.toggleLog()
            } label: {
                Label(window.log.toggle.label, systemImage: Symbol.log)
            }
            .help(window.log.toggle.tooltip ?? window.log.toggle.label)
        }
    }

    private var status: some View {
        HStack(spacing: Design.labelGap) {
            if window.busy {
                ProgressView()
                    .controlSize(.small)
                    .help(Texts.busy)
                    .accessibilityLabel(Texts.busy)
            }
            ForEach(window.badges.filter { $0.symbol == nil }) { badge in
                StateTag(text: badge.text, tint: badge.tint)
                    .help(badge.help ?? badge.text)
            }
        }
        .padding(.trailing, 4)
    }
}

/// The switch between Simple and Advanced.
struct ModePicker: View {
    let mode: ModeModel
    let choose: (Int) -> Void

    var body: some View {
        Picker("Mode", selection: selection) {
            ForEach(mode.options) { option in
                Text(option.label).tag(option.index)
            }
        }
        .pickerStyle(.segmented)
        .labelsHidden()
        .disabled(!mode.enabled)
        .help(mode.help)
    }

    private var selection: Binding<Int> {
        Binding(get: { mode.selected ?? 0 }, set: { choose($0) })
    }
}

/// The running operation, the page and the log.
struct DetailView: View {
    let window: WindowModel
    let actions: ItemActions

    var body: some View {
        VStack(spacing: 0) {
            if let band = window.band {
                OperationBand(overlay: band, actions: actions)
                Divider()
            }
            ScrollView {
                VStack(alignment: .leading, spacing: Design.cardSpacing) {
                    if !window.status.isEmpty {
                        ItemList(items: window.status, actions: actions)
                    }
                    ForEach(window.page.cards) { card in
                        CardView(card: card, actions: actions)
                    }
                }
                .padding(Design.pagePadding)
                .frame(maxWidth: Design.pageWidth, alignment: .leading)
                .frame(maxWidth: .infinity)
            }
            .id(window.page.id)
            .environment(\.quietButtons, window.page.mainButtonCount > 1)
            if window.log.shown {
                Divider()
                LogPane(log: window.log, actions: actions)
                    .frame(height: Design.logHeight)
            }
        }
        .frame(minWidth: Design.detailMinWidth)
    }
}

/// A framed part of a page.
struct CardView: View {
    let card: CardModel
    let actions: ItemActions

    var body: some View {
        GroupBox {
            ItemList(items: card.items, actions: actions)
                .padding(Design.cardPadding)
                .frame(maxWidth: .infinity, alignment: .leading)
        } label: {
            if let title = card.title {
                Text(title)
                    .font(.title3.bold())
                    .padding(.leading, Design.titleInset)
                    .padding(.bottom, 2)
            }
        }
    }
}

/// The running operation, above the page, which stays usable.
struct OperationBand: View {
    let overlay: OverlayModel
    let actions: ItemActions

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                if let title = overlay.title {
                    Text(title)
                        .font(.headline)
                }
                Spacer()
                ForEach(overlay.buttons) { button in
                    ActionButtonView(model: button, press: actions.press)
                }
            }
            ItemList(items: overlay.items, actions: actions)
        }
        .padding(.horizontal, Design.pagePadding)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// A confirmation or a result, as a modal sheet.
struct SheetView: View {
    let store: AppStore

    var body: some View {
        if let sheet = store.window?.sheet {
            VStack(alignment: .leading, spacing: 16) {
                HStack(spacing: 10) {
                    if let symbol = sheet.titleSymbol {
                        Image(systemName: symbol)
                            .font(.title)
                            .foregroundStyle(sheet.titleTint.color)
                            .accessibilityHidden(true)
                    } else if sheet.asksForDanger {
                        // The caution sign of a Mac alert that asks before
                        // something that cannot be undone.
                        Image(systemName: Symbol.caution)
                            .font(.title)
                            .symbolRenderingMode(.multicolor)
                            .accessibilityHidden(true)
                    }
                    if let title = sheet.title {
                        Text(title)
                            .font(.title2.bold())
                    }
                }
                if !sheet.items.isEmpty {
                    ScrollView {
                        ItemList(items: sheet.items, actions: store.actions)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 420)
                    .fixedSize(horizontal: false, vertical: true)
                }
                AnswerRow(buttons: sheet.buttons, actions: store.actions)
            }
            .padding(20)
            .frame(minWidth: 420, idealWidth: 480, maxWidth: 560)
            .interactiveDismissDisabled()
            .onExitCommand {
                store.closeSheet()
            }
        }
    }
}

/// The log, at the bottom of the window.
struct LogPane: View {
    let log: LogModel
    let actions: ItemActions

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Text(log.title)
                    .font(.headline)
                Spacer()
                ForEach(log.buttons) { button in
                    ActionButtonView(model: button, press: actions.press)
                        .controlSize(.small)
                }
                Button(log.toggle.label, systemImage: Symbol.close) {
                    actions.press(log.toggle)
                }
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
                .help(log.toggle.label)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            Divider()
            LogLines(lines: log.lines)
        }
    }
}

/// The lines of the log, scrolled to the newest.
struct LogLines: View {
    let lines: [LogLineModel]

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    ForEach(lines) { line in
                        LogLineView(line: line)
                            .id(line.id)
                    }
                }
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .textSelection(.enabled)
            }
            .onChange(of: lines.count) {
                if let last = lines.last {
                    proxy.scrollTo(last.id, anchor: .bottom)
                }
            }
            .onAppear {
                if let last = lines.last {
                    proxy.scrollTo(last.id, anchor: .bottom)
                }
            }
        }
        .font(.system(.caption, design: .monospaced))
    }
}

/// A line of the log.
struct LogLineView: View {
    let line: LogLineModel

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(line.time)
                .foregroundStyle(.secondary)
            if let symbol = line.symbol {
                Image(systemName: symbol)
                    .foregroundStyle(line.tint.color)
            }
            Text(line.text)
        }
    }
}
