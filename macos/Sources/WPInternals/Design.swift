import SwiftUI

/// The sizes the views share, so that the pages look like one program.
enum Design {
    /// Around the content of a page.
    static let pagePadding: CGFloat = 24
    /// The widest a page gets; wider windows show it in the middle.
    static let pageWidth: CGFloat = 720
    /// Between the cards of a page.
    static let cardSpacing: CGFloat = 20
    /// Inside a card, around its items.
    static let cardPadding: CGFloat = 10
    /// What the title of a card needs to stand over its text: a group box
    /// has a margin of its own.
    static let titleInset: CGFloat = 5
    /// Between the items of a card.
    static let itemSpacing: CGFloat = 10
    /// Between a name and its control or value.
    static let labelGap: CGFloat = 10
    /// Between buttons that stand side by side.
    static let buttonGap: CGFloat = 8
    /// Above and below a row of a list or a line of a checklist.
    static let rowPadding: CGFloat = 10
    /// The corners of tinted boxes.
    static let boxCorner: CGFloat = 8
    /// The widest a text field gets.
    static let fieldWidth: CGFloat = 320
    /// The size of the circle of a step and of the symbol of a state.
    static let markSize: CGFloat = 22
    /// The least width of the page column. Without one the split view
    /// measures the texts above the page one letter wide when it asks for
    /// the least size, the column gets higher than the screen and the
    /// window shows its middle.
    static let detailMinWidth: CGFloat = 480
    /// The height of the log under the page.
    static let logHeight: CGFloat = 180
    /// How strong the colour behind a tinted text is.
    static let tintWash: Double = 0.14
}
