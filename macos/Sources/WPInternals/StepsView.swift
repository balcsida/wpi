import SwiftUI
import WPICore

/// The steps of an assistant, in a row, with a line between them.
struct StepsView: View {
    let model: StepsModel

    var body: some View {
        HStack(spacing: 8) {
            ForEach(model.steps) { step in
                if step.id != model.steps.first?.id {
                    Rectangle()
                        .fill(.separator)
                        .frame(width: 20, height: 1)
                        .accessibilityHidden(true)
                }
                StepMark(step: step)
            }
        }
        .padding(.top, 4)
    }
}

/// One step: its number in a circle and its name.
struct StepMark: View {
    let step: StepModel

    var body: some View {
        HStack(spacing: 6) {
            ZStack {
                if step.done {
                    Circle().fill(.green)
                    Image(systemName: "checkmark")
                        .font(.caption.bold())
                        .foregroundStyle(.white)
                } else if step.current {
                    Circle().fill(Color.accentColor)
                    Text(step.number ?? "")
                        .font(.caption.bold())
                        .monospacedDigit()
                        .foregroundStyle(.white)
                } else {
                    Circle().strokeBorder(.tertiary)
                    Text(step.number ?? "")
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(.secondary)
                }
            }
            .frame(width: Design.markSize, height: Design.markSize)
            Text(step.name)
                .font(step.current ? .headline : .body)
                .foregroundStyle(step.current || step.done ? .primary : .secondary)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(step.label)
        .accessibilityValue(state)
    }

    private var state: String {
        if step.current {
            return Texts.stepCurrent
        }
        return step.done ? Texts.stepDone : Texts.stepToCome
    }
}
