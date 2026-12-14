import SwiftUI
import WPICore

/// Fields, files and choices with a name: the names in one column, at its
/// trailing edge as in a Mac form, and the controls under each other.
struct FormRows: View {
    let items: [ItemModel]
    let actions: ItemActions

    var body: some View {
        Grid(
            alignment: .leadingFirstTextBaseline, horizontalSpacing: Design.labelGap,
            verticalSpacing: Design.itemSpacing
        ) {
            ForEach(items) { item in
                GridRow {
                    Text(item.formLabel ?? "")
                        .gridColumnAlignment(.trailing)
                    FormControl(item: item, actions: actions)
                }
            }
        }
    }
}

/// The control of a row of a form, without its name.
struct FormControl: View {
    let item: ItemModel
    let actions: ItemActions

    var body: some View {
        switch item {
        case .field(let model):
            FieldView(model: model, edit: actions.edit)
        case .file(let model):
            FileView(model: model, press: actions.press)
        case .choice(let model):
            ChoiceView(model: model, choose: actions.choose)
                .labelsHidden()
        default:
            ItemView(item: item, actions: actions)
        }
    }
}
