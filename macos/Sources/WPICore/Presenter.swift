import Foundation

/// Makes the models of the views from a frame.
///
/// What the user changed and a frame does not show yet comes from
/// `pending`; whether a details item is open comes from `expanded`. Keys of
/// fields, boxes, choices and details are their place in the frame: the
/// page or overlay, then the ids down to the item.
public struct Presenter: Sendable {
    /// The key of the choice between Simple and Advanced.
    public static let modeKey = "mode"
    /// The key of the page chosen in the sidebar.
    public static let navigationKey = "navigation"

    /// The user's changes that wait for a frame.
    public var pending: PendingInputs
    /// The keys of the details items that are open.
    public var expanded: Set<String>

    public init(pending: PendingInputs = PendingInputs(), expanded: Set<String> = []) {
        self.pending = pending
        self.expanded = expanded
    }

    /// Everything the window shows.
    public func window(_ frame: Frame, administrator: Bool = false) -> WindowModel {
        var disclaimer: OverlayModel?
        var sheet: OverlayModel?
        var band: OverlayModel?
        if let overlay = frame.overlay {
            let model = self.overlay(overlay)
            switch model.placement {
            case .fullWindow: disclaimer = model
            case .sheet: sheet = model
            case .band: band = model
            }
        }
        return WindowModel(
            title: frame.page.title,
            appTitle: frame.title,
            subtitle: frame.phoneLine.text,
            phoneDetail: frame.phoneLine.detail,
            busy: frame.phoneLine.busy,
            badges: badges(frame.badges, administrator: administrator),
            mode: mode(frame.mode),
            sidebar: sidebar(frame.navigation),
            selection: selection(frame.navigation),
            status: items(frame.status, prefix: "status"),
            page: page(frame.page),
            disclaimer: disclaimer,
            sheet: sheet,
            band: band,
            log: log(frame.log))
    }

    // MARK: - The window

    func badges(_ badges: [Badge], administrator: Bool) -> [BadgeModel] {
        var models = badges.map { badge in
            BadgeModel(id: badge.id, text: badge.text, tint: Look.tint(badge.tone), symbol: nil, help: nil)
        }
        if administrator {
            models.append(
                BadgeModel(
                    id: "administrator", text: Texts.administratorBadge, tint: .orange,
                    symbol: Symbol.administrator, help: Texts.administratorBadgeHelp))
        }
        return models
    }

    func mode(_ choice: ChoiceItem) -> ModeModel {
        let options = self.options(choice.options)
        let help = choice.options
            .map { option in option.hint.map { "\(option.label): \($0)" } ?? option.label }
            .joined(separator: "\n")
        return ModeModel(
            options: options,
            selected: pending.index(Self.modeKey) ?? choice.selected,
            enabled: choice.enabled,
            help: help,
            action: choice.action)
    }

    func sidebar(_ groups: [NavGroup]) -> [SidebarSection] {
        var number = 0
        return groups.map { group in
            let items = group.items.map { item -> SidebarItem in
                number += 1
                return SidebarItem(
                    id: Self.sidebarID(group: group.id, item: item.id),
                    pageID: item.id,
                    title: item.title,
                    symbol: Look.page(item.id),
                    shortcut: number <= 9 ? number : nil,
                    action: item.action)
            }
            return SidebarSection(id: group.id, title: group.title, items: items)
        }
    }

    func selection(_ groups: [NavGroup]) -> String? {
        if let chosen = pending.selection(Self.navigationKey) {
            return chosen
        }
        for group in groups {
            if let item = group.items.first(where: \.selected) {
                return Self.sidebarID(group: group.id, item: item.id)
            }
        }
        return nil
    }

    static func sidebarID(group: String, item: String) -> String {
        group + "/" + item
    }

    func page(_ page: Page) -> PageModel {
        let cards = page.cards.map { card in
            CardModel(
                id: card.id, title: card.title,
                items: items(card.items, prefix: "page/\(page.id)/\(card.id)"))
        }
        return PageModel(id: page.id, title: page.title, cards: cards)
    }

    func overlay(_ overlay: Overlay) -> OverlayModel {
        let placement: OverlayPlacement
        let landsOnFirst: Bool
        switch overlay.kind {
        case .disclaimer:
            placement = .fullWindow
            landsOnFirst = true
        case .operation:
            placement = .band
            landsOnFirst = false
        case .confirmation:
            // The keyboard does not land on an answer that changes the phone.
            placement = .sheet
            landsOnFirst = false
        case .result, .unknown:
            placement = .sheet
            landsOnFirst = true
        }
        var buttons = overlay.buttons.enumerated().map { place, data -> ButtonModel in
            var model = button(data)
            model.isDefault = landsOnFirst && place == 0 && data.enabled
            model.isCancel = !model.isDefault && overlay.close != nil && data.action == overlay.close
            return model
        }
        if placement != .band {
            buttons.reverse()
        }
        return OverlayModel(
            id: overlay.kind.name + "/" + overlay.id,
            overlayID: overlay.id,
            kind: overlay.kind,
            placement: placement,
            title: overlay.title,
            titleSymbol: Look.overlayTitle(overlay.tone),
            titleTint: Look.tint(overlay.tone),
            items: items(overlay.items, prefix: "overlay/\(overlay.id)"),
            buttons: buttons,
            close: overlay.close)
    }

    func log(_ log: Log) -> LogModel {
        let lines = log.lines.enumerated().map { place, line -> LogLineModel in
            let look = Look.severity(line.severity)
            return LogLineModel(id: place, time: line.time, text: line.text, symbol: look.symbol, tint: look.tint)
        }
        return LogModel(
            shown: log.shown, title: log.title, toggle: button(log.toggle),
            buttons: log.buttons.map(button), lines: lines)
    }

    // MARK: - Items

    /// The models of a list of items. `prefix` is the place of the list in
    /// the frame.
    public func items(_ items: [Item], prefix: String) -> [ItemModel] {
        // The texts next to a row of buttons: a reason that one of them says
        // already is not said twice.
        var texts: Set<String> = []
        for item in items {
            if case .text(let text) = item {
                texts.insert(text.text)
            }
        }
        return items.map { self.item($0, prefix: prefix, texts: texts) }
    }

    func item(_ item: Item, prefix: String, texts: Set<String>) -> ItemModel {
        let key = prefix + "/" + item.id
        switch item {
        case .text(let text):
            return .text(
                TextModel(
                    id: text.id, text: text.text, font: Look.font(text.role),
                    tint: Look.textTint(role: text.role, tone: text.tone), help: term(text.help)))
        case .note(let note):
            let look = Look.note(note.tone)
            return .note(
                NoteModel(
                    id: note.id, label: note.label, text: note.text, symbol: look.symbol, tint: look.tint,
                    tinted: look.tinted))
        case .doc(let doc):
            return .doc(self.doc(doc))
        case .rows(let rows):
            return .rows(
                RowsModel(
                    id: rows.id,
                    rows: rows.rows.map { row in
                        RowModel(
                            id: row.id, label: Look.label(row.label), value: row.value, tint: Look.tint(row.tone),
                            monospace: row.monospace)
                    }))
        case .field(let field):
            return .field(
                FieldModel(
                    id: field.id, key: key, label: Look.label(field.label),
                    text: pending.text(key) ?? field.text, placeholder: field.placeholder, enabled: field.enabled,
                    action: field.action))
        case .check(let check):
            return .check(
                CheckModel(
                    id: check.id, key: key, label: check.label, checked: pending.flag(key) ?? check.checked,
                    enabled: check.enabled, action: check.action))
        case .choice(let choice):
            return .choice(
                ChoiceModel(
                    id: choice.id, key: key, label: choice.label.map(Look.label),
                    options: options(choice.options), selected: pending.index(key) ?? choice.selected,
                    enabled: choice.enabled, look: Look.choice(choice.options), action: choice.action))
        case .file(let file):
            return .file(
                FileModel(
                    id: file.id, label: file.label.map(Look.label), path: file.path,
                    pathText: file.path ?? Texts.nothingChosen, buttons: file.buttons.map(button),
                    clear: file.clear.map(button)))
        case .buttons(let row):
            return .buttons(
                ButtonsModel(id: row.id, buttons: row.buttons.map(button), reason: reason(row.buttons, texts: texts)))
        case .progress(let progress):
            return .progress(self.progress(progress))
        case .checklist(let list):
            return .checklist(ChecklistModel(id: list.id, entries: list.entries.map(entry)))
        case .steps(let steps):
            return .steps(
                StepsModel(
                    id: steps.id,
                    steps: steps.steps.map { step in
                        let look = Look.step(current: step.current, done: step.done)
                        return StepModel(
                            id: step.id, label: step.label, symbol: look.symbol, tint: look.tint, current: step.current)
                    }))
        case .list(let list):
            return .list(
                ListModel(
                    id: list.id,
                    rows: list.rows.map { row in
                        ListRowModel(id: row.id, items: items(row.items, prefix: key + "/" + row.id))
                    }))
        case .term(let term):
            return .term(TermEntryModel(id: term.id, name: term.name, explanation: term.explanation))
        case .details(let details):
            return .details(
                DetailsModel(
                    id: details.id, key: key, title: details.title, expanded: expanded.contains(key),
                    items: items(details.items, prefix: key)))
        case .unknown(let unknown):
            return .unknown(UnknownModel(id: unknown.id, kind: unknown.kind, text: Texts.unknownItem(unknown.kind)))
        }
    }

    /// The model of a button, for a row of a page.
    public func button(_ button: ActionButton) -> ButtonModel {
        let tooltip = !button.enabled && button.whyDisabled != nil ? button.whyDisabled : button.hint
        return ButtonModel(
            id: button.id, label: button.label, enabled: button.enabled, tooltip: tooltip,
            look: Look.button(button.role), isDefault: false, isCancel: false, action: button.action)
    }

    /// Why the main button of a row cannot be pressed, when a text next to
    /// it does not say so already.
    func reason(_ buttons: [ActionButton], texts: Set<String>) -> String? {
        let blocked = buttons.first { button in
            (button.role == .main || button.role == .danger) && !button.enabled && button.whyDisabled != nil
        }
        guard let why = blocked?.whyDisabled, !texts.contains(why) else {
            return nil
        }
        return why
    }

    func options(_ options: [ChoiceOption]) -> [OptionModel] {
        options.enumerated().map { place, option in
            OptionModel(id: option.id, index: place, label: option.label, hint: option.hint)
        }
    }

    func term(_ term: Term?) -> TermModel? {
        term.map { TermModel(name: $0.name, explanation: $0.explanation) }
    }

    func progress(_ progress: ProgressItem) -> ProgressModel {
        let fraction = progress.fraction.map { min(max($0, 0), 1) }
        return ProgressModel(
            id: progress.id, fraction: fraction, percent: fraction.map(Look.percent), label: progress.label,
            detail: progress.detail)
    }

    func entry(_ entry: CheckEntry) -> CheckEntryModel {
        let look = Look.check(entry.state, required: entry.required)
        var download: ProgressModel?
        if entry.fraction != nil || entry.progressText != nil {
            download = progress(
                ProgressItem(id: "download", fraction: entry.fraction, label: nil, detail: entry.progressText))
        }
        return CheckEntryModel(
            id: entry.id, symbol: look.symbol, tint: look.tint, stateLabel: entry.stateLabel,
            stateTint: Look.checkStateTint(entry.state, required: entry.required), label: entry.label,
            explanation: entry.explanation, help: term(entry.help), required: entry.required, progress: download,
            buttons: entry.buttons.map(button))
    }

    func doc(_ doc: DocItem) -> DocModel {
        var links: [FrameAction] = []
        var blocks: [DocBlockModel] = []
        for (place, block) in doc.blocks.enumerated() {
            let kind: DocBlockModel.Kind
            switch block {
            case .heading(let text):
                kind = .heading(text)
            case .subheading(let text):
                kind = .subheading(text)
            case .para(let spans):
                kind = .paragraph(DocLinks.attributed(spans, links: &links))
            case .bullets(let entries):
                kind = .bullets(docEntries(entries, links: &links))
            case .numbered(let entries):
                kind = .numbered(docEntries(entries, links: &links))
            case .code(let text):
                kind = .code(text)
            case .unknown(let name, _):
                kind = .unknown(Texts.unknownItem(name))
            }
            blocks.append(DocBlockModel(id: place, kind: kind))
        }
        return DocModel(id: doc.id, blocks: blocks, links: links)
    }

    func docEntries(_ entries: [[Span]], links: inout [FrameAction]) -> [DocEntry] {
        var models: [DocEntry] = []
        for (place, spans) in entries.enumerated() {
            models.append(DocEntry(id: place, text: DocLinks.attributed(spans, links: &links)))
        }
        return models
    }
}
