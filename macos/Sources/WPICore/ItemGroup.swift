import Foundation

/// Items of a card that are laid out together.
public enum ItemGroup: Sendable, Equatable, Identifiable {
    /// One item on its own.
    case single(ItemModel)
    /// Fields, files and choices with a name, one after the other: their
    /// names go in one column and their controls in the next, as in a Mac
    /// form.
    case form([ItemModel])

    /// The id for SwiftUI: that of the first item.
    public var id: String {
        switch self {
        case .single(let item): return item.id
        case .form(let items): return "form/" + (items.first?.id ?? "")
        }
    }

    /// The items in their groups, in order. A run of rows with a name is
    /// one form; everything else stands alone.
    public static func groups(of items: [ItemModel]) -> [ItemGroup] {
        var groups: [ItemGroup] = []
        var run: [ItemModel] = []
        for item in items {
            if item.formLabel != nil {
                run.append(item)
                continue
            }
            if !run.isEmpty {
                groups.append(.form(run))
                run = []
            }
            groups.append(.single(item))
        }
        if !run.isEmpty {
            groups.append(.form(run))
        }
        return groups
    }
}

extension ItemModel {
    /// The name next to the control, for an item that is a row of a form:
    /// a field, and a file or a choice that has a name.
    public var formLabel: String? {
        switch self {
        case .field(let model): return model.label
        case .file(let model): return model.label
        case .choice(let model): return model.label
        default: return nil
        }
    }

    /// Whether the item is a row of buttons.
    public var isButtons: Bool {
        if case .buttons = self {
            return true
        }
        return false
    }
}
