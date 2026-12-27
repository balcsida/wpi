import SwiftUI
import WPICore

/// A word in a tinted capsule: a mark in the toolbar.
struct StateTag: View {
    let text: String
    let tint: Tint

    var body: some View {
        Text(text)
            .font(.callout)
            .padding(.horizontal, 8)
            .padding(.vertical, 2)
            .background(tint.color.opacity(Design.tintWash), in: Capsule())
            .fixedSize()
    }
}
