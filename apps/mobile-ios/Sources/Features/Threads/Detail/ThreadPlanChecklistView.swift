import SwiftUI

/// Structured `todo_list` / plan checklist rendered inside an expanded work-log row in the thread detail stream.
/// Mirrors Android `ThreadPlanSteps` and iOS `ThreadTasksProgressBannerView` with tactile monochrome styling (`PHIL-03`, `INV-07`).
struct ThreadPlanChecklistView: View {
    @Environment(\.goatPalette) private var palette
    let taskList: ThreadFeedTaskList

    var body: some View {
        ThreadFeedScrollBox(maxHeight: ThreadWorkLogMetrics.detailMaxHeight) {
            VStack(alignment: .leading, spacing: 6) {
                if let explanation = taskList.explanation {
                    Text(explanation)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                ForEach(taskList.steps) { step in
                    let isRunning = step.status == .running
                    let isCompleted = step.status == .completed
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Image(systemName: Self.symbol(step.status))
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(isRunning ? palette.foreground.color : palette.foregroundMuted.color)
                        Text(step.text)
                            .font(isRunning ? ThreadWorkLogMetrics.labelFont.weight(.semibold) : ThreadWorkLogMetrics.labelFont)
                            .foregroundStyle(isRunning ? palette.foreground.color : palette.foregroundMuted.color)
                            .strikethrough(isCompleted, color: palette.foregroundMuted.color)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(step.text)
                    .accessibilityValue(ThreadLiveFeedL10n.taskStatus(step.status))
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.leading, ThreadWorkLogMetrics.detailIndent)
            .padding(.trailing, 8)
            .padding(.vertical, 4)
        }
    }

    private static func symbol(_ status: ThreadFeedTaskStatus) -> String {
        switch status {
        case .pending: "circle"
        case .running: "circle.dotted"
        case .completed: "checkmark.circle"
        }
    }
}
