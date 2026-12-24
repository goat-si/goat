import SwiftUI

/// A failed workspace preparation. The thread's messages wait on the machine until someone retries, so the row offers it
/// (`thread-work-log.tsx:1098-1110`). An older failure that a later attempt replaced keeps its text only.
struct ThreadWorkspacePreparationRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let activity: ThreadFeedActivity
    let failure: ThreadPreparationFailure
    let viewModel: ThreadDetailViewModel

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        let state = viewModel.workspaceActions
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline, spacing: ThreadWorkLogMetrics.iconGap) {
                Image(systemName: "exclamationmark.circle")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.danger.color)
                    .frame(width: ThreadWorkLogMetrics.iconSlot)
                    .accessibilityHidden(true)
                Text(activity.label)
                    .font(ThreadWorkLogMetrics.labelFont.weight(.medium))
                    .foregroundStyle(palette.danger.color)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            if let log = activity.detail, log != activity.label {
                ThreadFeedScrollBox(maxHeight: ThreadWorkLogMetrics.detailMaxHeight) {
                    Text(log)
                        .font(.caption.monospaced())
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(.leading, ThreadWorkLogMetrics.detailIndent)
            }
            if failure.isCurrent, viewModel.canUseThreadOpsControl { actions(state) }
            if failure.isCurrent, let problem = state.failure, problem.action != .workLocally {
                Text(problem.message)
                    .font(.footnote)
                    .foregroundStyle(palette.danger.color)
                    .padding(.leading, ThreadWorkLogMetrics.detailIndent)
            }
        }
        .padding(.vertical, 6)
    }

    private func actions(_ state: ThreadWorkspaceActionState) -> some View {
        HStack(spacing: 20) {
            if failure.canRetry {
                button(ThreadConversationL10n.retry(effectiveLocale), isRunning: state.running == .retry) {
                    await viewModel.retryWorkspacePreparation(runID: activity.runID, skipsSetup: false)
                }
            }
            if failure.canSkipSetup {
                button(ThreadConversationL10n.continueWithoutSetup(effectiveLocale), isRunning: state.running == .skipSetup) {
                    await viewModel.retryWorkspacePreparation(runID: activity.runID, skipsSetup: true)
                }
            }
        }
        .disabled(state.running != nil || viewModel.isMachineOffline)
        .padding(.leading, ThreadWorkLogMetrics.detailIndent)
    }

    private func button(_ title: String, isRunning: Bool, _ action: @escaping @MainActor () async -> Void) -> some View {
        Button { Task { await action() } } label: {
            HStack(spacing: 6) {
                if isRunning { ProgressView().controlSize(.mini) }
                Text(title).font(.system(size: 13, weight: .semibold))
            }
            .foregroundStyle(viewModel.isMachineOffline ? palette.foregroundMuted.color : palette.foreground.color)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
