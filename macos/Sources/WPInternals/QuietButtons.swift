import SwiftUI

/// Whether main buttons are drawn like the others. A list has a main button
/// in every row, and a column of coloured buttons says nothing; one coloured
/// button per view does.
private struct QuietButtonsKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    /// Whether main buttons are drawn like the others (see ``QuietButtonsKey``).
    var quietButtons: Bool {
        get { self[QuietButtonsKey.self] }
        set { self[QuietButtonsKey.self] = newValue }
    }
}
