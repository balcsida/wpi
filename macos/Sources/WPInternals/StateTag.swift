import SwiftUI
import WPICore

/// A word in a tinted capsule: the state of a line, or a mark in the toolbar.
struct StateTag: View {
    let text: String
    let tint: Tint
    var symbol: String?

    var body: some View {
        HStack(spacing: 4) {
            if let symbol {
                Image(systemName: symbol)
                    .accessibilityHidden(true)
            }
            Text(text)
        }
        .font(.callout)
        .foregroundStyle(tint.color)
        .padding(.horizontal, 8)
        .padding(.vertical, 2)
        .background(tint.color.opacity(Design.tintWash), in: Capsule())
        .fixedSize()
    }
}
