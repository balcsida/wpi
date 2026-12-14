import SwiftUI
import WPICore

/// The items of a card, an overlay or a list row, one under the other.
struct ItemList: View {
    let items: [ItemModel]
    let actions: ItemActions

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(items) { item in
                ItemView(item: item, actions: actions)
            }
        }
    }
}

/// One item, by its kind.
struct ItemView: View {
    let item: ItemModel
    let actions: ItemActions

    var body: some View {
        switch item {
        case .text(let model):
            TextItemView(model: model)
        case .note(let model):
            NoteView(model: model)
        case .doc(let model):
            DocView(model: model, follow: actions.follow)
        case .rows(let model):
            RowsView(model: model)
        case .field(let model):
            FieldView(model: model, edit: actions.edit)
        case .check(let model):
            CheckView(model: model, tick: actions.tick)
        case .choice(let model):
            ChoiceView(model: model, choose: actions.choose)
        case .file(let model):
            FileView(model: model, press: actions.press)
        case .buttons(let model):
            ButtonsView(model: model, press: actions.press)
        case .progress(let model):
            ProgressItemView(model: model)
        case .checklist(let model):
            ChecklistView(model: model, press: actions.press)
        case .steps(let model):
            StepsView(model: model)
        case .list(let model):
            ListItemView(model: model, actions: actions)
        case .term(let model):
            TermEntryView(model: model)
        case .details(let model):
            DetailsView(model: model, actions: actions)
        case .unknown(let model):
            Label(model.text, systemImage: Symbol.help)
                .foregroundStyle(.secondary)
        }
    }
}

/// A button of the frame.
struct ActionButtonView: View {
    let model: ButtonModel
    let press: (ButtonModel) -> Void

    var body: some View {
        styled
            .disabled(!model.enabled)
            .help(model.tooltip ?? "")
            .modifier(AnswerKeys(isDefault: model.isDefault, isCancel: model.isCancel))
    }

    @ViewBuilder
    private var styled: some View {
        switch model.look {
        case .prominent:
            Button(model.label) { press(model) }
                .buttonStyle(.borderedProminent)
        case .bordered:
            Button(model.label) { press(model) }
                .buttonStyle(.bordered)
        case .destructive:
            Button(model.label, role: .destructive) { press(model) }
                .buttonStyle(.bordered)
        case .link:
            Button(model.label) { press(model) }
                .buttonStyle(.link)
        }
    }
}

/// Return for the default answer, Escape for the cancel answer.
struct AnswerKeys: ViewModifier {
    let isDefault: Bool
    let isCancel: Bool

    @ViewBuilder
    func body(content: Content) -> some View {
        if isDefault {
            content.keyboardShortcut(.defaultAction)
        } else if isCancel {
            content.keyboardShortcut(.cancelAction)
        } else {
            content
        }
    }
}

/// The "?" next to a text: a tooltip, and the explanation on a click.
struct TermButton: View {
    let term: TermModel
    @State private var shown = false

    var body: some View {
        Button {
            shown.toggle()
        } label: {
            Image(systemName: Symbol.help)
        }
        .buttonStyle(.borderless)
        .help(term.tooltip)
        .popover(isPresented: $shown, arrowEdge: .bottom) {
            VStack(alignment: .leading, spacing: 6) {
                Text(term.name)
                    .font(.headline)
                Text(term.explanation)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(14)
            .frame(width: 300, alignment: .leading)
        }
    }
}

struct TextItemView: View {
    let model: TextModel

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            Text(model.text)
                .font(model.font.font)
                .foregroundStyle(model.tint.color)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
            if let help = model.help {
                TermButton(term: help)
            }
        }
    }
}

/// A warning or another note, with its symbol.
struct NoteView: View {
    let model: NoteModel

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: model.symbol)
                .foregroundStyle(model.tint.color)
            VStack(alignment: .leading, spacing: 2) {
                if !model.label.isEmpty {
                    Text(model.label)
                        .fontWeight(.semibold)
                        .foregroundStyle(model.tint.color)
                }
                Text(model.text)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(model.tinted ? 10 : 0)
        .background(model.tinted ? model.tint.color.opacity(0.12) : Color.clear, in: RoundedRectangle(cornerRadius: 8))
    }
}

/// A longer text with headings, lists and links.
struct DocView: View {
    let model: DocModel
    let follow: (FrameAction) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(model.blocks) { block in
                DocBlockView(block: block)
            }
        }
        .textSelection(.enabled)
        .environment(\.openURL, OpenURLAction { url in
            if let action = model.action(for: url) {
                follow(action)
                return .handled
            }
            return .systemAction
        })
    }
}

struct DocBlockView: View {
    let block: DocBlockModel

    var body: some View {
        switch block.kind {
        case .heading(let text):
            Text(text)
                .font(.title2.weight(.semibold))
        case .subheading(let text):
            Text(text)
                .font(.headline)
                .padding(.top, 4)
        case .paragraph(let text):
            Text(text)
                .fixedSize(horizontal: false, vertical: true)
        case .bullets(let entries):
            DocListView(entries: entries, numbered: false)
        case .numbered(let entries):
            DocListView(entries: entries, numbered: true)
        case .code(let text):
            Text(text)
                .font(.body.monospaced())
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.secondary.opacity(0.12), in: RoundedRectangle(cornerRadius: 6))
        case .unknown(let text):
            Text(text)
                .foregroundStyle(.secondary)
        }
    }
}

struct DocListView: View {
    let entries: [DocEntry]
    let numbered: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(entries) { entry in
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(verbatim: numbered ? "\(entry.id + 1)." : "\u{2022}")
                        .monospacedDigit()
                    Text(entry.text)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .padding(.leading, 8)
    }
}

/// Names and their values.
struct RowsView: View {
    let model: RowsModel

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(model.rows) { row in
                LabeledContent(row.label) {
                    Text(row.value)
                        .font(row.monospace ? Font.body.monospaced() : Font.body)
                        .foregroundStyle(row.tint.color)
                        .textSelection(.enabled)
                        .multilineTextAlignment(.trailing)
                }
            }
        }
    }
}

/// A text field. It keeps its own copy of the text while the user types,
/// sends each change, and takes the frame's text only when that is newer
/// than the last change (`FieldModel.text` already follows that rule).
struct FieldView: View {
    let model: FieldModel
    let edit: (String, FieldModel) -> Void
    @State private var text: String

    init(model: FieldModel, edit: @escaping (String, FieldModel) -> Void) {
        self.model = model
        self.edit = edit
        _text = State(initialValue: model.text)
    }

    var body: some View {
        LabeledContent(model.label) {
            TextField(model.label, text: $text, prompt: model.placeholder.map { Text($0) })
                .labelsHidden()
                .textFieldStyle(.roundedBorder)
                .frame(maxWidth: 320)
        }
        .disabled(!model.enabled)
        .onChange(of: model.text) { _, newText in
            if newText != text {
                text = newText
            }
        }
        .onChange(of: text) { _, newText in
            if newText != model.text {
                edit(newText, model)
            }
        }
    }
}

struct CheckView: View {
    let model: CheckModel
    let tick: (Bool, CheckModel) -> Void

    var body: some View {
        Toggle(model.label, isOn: isOn)
            .toggleStyle(.checkbox)
            .disabled(!model.enabled)
    }

    private var isOn: Binding<Bool> {
        Binding(get: { model.checked }, set: { tick($0, model) })
    }
}

/// A choice of one of several, as segments, radio buttons or a menu.
struct ChoiceView: View {
    let model: ChoiceModel
    let choose: (Int, ChoiceModel) -> Void

    var body: some View {
        styled
            .disabled(!model.enabled)
    }

    @ViewBuilder
    private var styled: some View {
        switch model.look {
        case .segmented:
            picker.pickerStyle(.segmented)
        case .radio:
            picker.pickerStyle(.radioGroup)
        case .menu:
            picker.pickerStyle(.menu)
        }
    }

    @ViewBuilder
    private var picker: some View {
        if let label = model.label {
            Picker(label, selection: selection) {
                options
            }
        } else {
            Picker(model.id, selection: selection) {
                options
            }
            .labelsHidden()
        }
    }

    private var options: some View {
        ForEach(model.options) { option in
            Text(option.label)
                .tag(option.index)
                .help(option.hint ?? "")
        }
    }

    private var selection: Binding<Int> {
        Binding(get: { model.selected ?? -1 }, set: { choose($0, model) })
    }
}

/// A file or folder to choose: the path and the buttons that ask for one.
struct FileView: View {
    let model: FileModel
    let press: (ButtonModel) -> Void

    var body: some View {
        LabeledContent(model.label ?? "") {
            HStack(spacing: 8) {
                Text(model.pathText)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .foregroundStyle(model.path == nil ? Color.secondary : Color.primary)
                    .textSelection(.enabled)
                    .help(model.path ?? "")
                ForEach(model.buttons) { button in
                    ActionButtonView(model: button, press: press)
                }
                if let clear = model.clear {
                    ActionButtonView(model: clear, press: press)
                }
            }
        }
    }
}

/// A row of buttons, with the reason the main one cannot be used.
struct ButtonsView: View {
    let model: ButtonsModel
    let press: (ButtonModel) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                ForEach(model.buttons) { button in
                    ActionButtonView(model: button, press: press)
                }
            }
            if let reason = model.reason {
                Text(reason)
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
        }
    }
}

struct ProgressItemView: View {
    let model: ProgressModel

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if model.label != nil || model.percent != nil {
                HStack {
                    Text(model.label ?? "")
                    Spacer()
                    Text(model.percent ?? "")
                        .monospacedDigit()
                        .foregroundStyle(.secondary)
                }
            }
            if let fraction = model.fraction {
                ProgressView(value: fraction)
            } else {
                ProgressView()
                    .progressViewStyle(.linear)
            }
            if let detail = model.detail {
                Text(detail)
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
        }
    }
}

/// What a task needs, a line each, with the symbol of its state.
struct ChecklistView: View {
    let model: ChecklistModel
    let press: (ButtonModel) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ForEach(model.entries) { entry in
                CheckEntryView(entry: entry, press: press)
            }
        }
    }
}

struct CheckEntryView: View {
    let entry: CheckEntryModel
    let press: (ButtonModel) -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            StateSymbol(symbol: entry.symbol, tint: entry.tint)
                .frame(width: 20)
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 4) {
                    Text(entry.label)
                        .fontWeight(.semibold)
                    if let help = entry.help {
                        TermButton(term: help)
                    }
                    Spacer()
                    Text(entry.stateLabel)
                        .foregroundStyle(entry.stateTint.color)
                }
                if !entry.explanation.isEmpty {
                    Text(entry.explanation)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let progress = entry.progress {
                    ProgressItemView(model: progress)
                }
                if !entry.buttons.isEmpty {
                    HStack(spacing: 8) {
                        ForEach(entry.buttons) { button in
                            ActionButtonView(model: button, press: press)
                        }
                    }
                }
            }
        }
    }
}

/// The symbol of a state, or a small spinner while it is checked.
struct StateSymbol: View {
    let symbol: String?
    let tint: Tint

    var body: some View {
        if let symbol {
            Image(systemName: symbol)
                .foregroundStyle(tint.color)
        } else {
            ProgressView()
                .controlSize(.small)
        }
    }
}

/// The steps of an assistant, in a row.
struct StepsView: View {
    let model: StepsModel

    var body: some View {
        HStack(spacing: 18) {
            ForEach(model.steps) { step in
                Label {
                    Text(step.label)
                        .fontWeight(step.current ? .semibold : .regular)
                } icon: {
                    Image(systemName: step.symbol)
                        .foregroundStyle(step.tint.color)
                }
            }
        }
    }
}

/// A list of things of one kind, a row each.
struct ListItemView: View {
    let model: ListModel
    let actions: ItemActions

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(model.rows) { row in
                HStack(alignment: .firstTextBaseline, spacing: 12) {
                    ForEach(row.items) { item in
                        ItemView(item: item, actions: actions)
                    }
                    Spacer(minLength: 0)
                }
                .padding(.vertical, 6)
                if row.id != model.rows.last?.id {
                    Divider()
                }
            }
        }
    }
}

/// A term of the glossary.
struct TermEntryView: View {
    let model: TermEntryModel

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(model.name)
                .fontWeight(.semibold)
            Text(model.explanation)
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// Items that open on request.
struct DetailsView: View {
    let model: DetailsModel
    let actions: ItemActions

    var body: some View {
        DisclosureGroup(model.title, isExpanded: expanded) {
            ItemList(items: model.items, actions: actions)
                .padding(.top, 6)
        }
    }

    private var expanded: Binding<Bool> {
        Binding(get: { model.expanded }, set: { actions.expand($0, model.key) })
    }
}
