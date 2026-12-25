// The rows of the Live Activity and the buttons of the one row a person can act on.

#if canImport(WidgetKit) && os(iOS)
import AppIntents
import SwiftUI
import WidgetKit

struct GoatAgentActivityRows: View {
    let state: WidgetAgentActivityContent
    let maxRows: Int
    /// The system cuts off a card on the Lock Screen that is taller than 160 points.
    let maxHeight: CGFloat

    var body: some View {
        if let row = state.activities.first(where: \.hasAction) {
            // The buttons are drawn only where the whole text of the request fits.
            ViewThatFits(in: .vertical) {
                GoatAgentActivityActionRow(row: row)
                plainRows
            }
            .frame(maxHeight: maxHeight, alignment: .top)
        } else {
            plainRows
        }
    }

    private var plainRows: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(state.activities.prefix(maxRows)) { GoatAgentActivityTitle(row: $0) }
        }
    }
}

struct GoatAgentActivityTitle: View {
    let row: WidgetAgentActivityRow

    var body: some View {
        HStack(spacing: 6) {
            Text(row.threadTitle)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(.primary)
                .lineLimit(1)
            Text(row.projectTitle)
                .font(.system(size: 12))
                .foregroundStyle(.secondary)
                .lineLimit(1)
            Spacer(minLength: 6)
            Text(row.status)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(row.phase.color)
                .layoutPriority(1)
        }
    }
}

private struct GoatAgentActivityActionRow: View {
    let row: WidgetAgentActivityRow
    @Environment(\.locale) private var locale

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            GoatAgentActivityTitle(row: row)
            if let approval = row.approval {
                Text(verbatim: approval.text)
                    .font(.footnote.monospaced())
                    .foregroundStyle(.primary)
                    .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    Button(intent: answer(approval, approve: false)) { label(.deny, isPrimary: false) }
                    Button(intent: answer(approval, approve: true)) { label(.approve, isPrimary: true) }
                    openLink
                }
            } else if let runID = row.runID {
                HStack(spacing: 8) {
                    Button(intent: GoatStopRunIntent(environmentID: row.environmentID, threadID: row.threadID, runID: runID)) {
                        label(.stop, isPrimary: false)
                    }
                    openLink
                }
            }
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder private var openLink: some View {
        if let url = row.deepLinkURL { Link(destination: url) { label(.open, isPrimary: false) } }
    }

    private func answer(_ approval: WidgetAgentActivityApproval, approve: Bool) -> GoatAnswerApprovalIntent {
        GoatAnswerApprovalIntent(
            environmentID: row.environmentID, threadID: row.threadID, itemID: approval.itemID, shownText: approval.text, approve: approve
        )
    }

    private func label(_ word: WidgetActionWord, isPrimary: Bool) -> some View {
        Text(verbatim: word.text(for: locale))
            .font(.system(size: 13, weight: .semibold))
            .lineLimit(1)
            .minimumScaleFactor(0.8)
            .foregroundStyle(isPrimary ? AnyShapeStyle(.background) : AnyShapeStyle(.primary))
            .padding(.horizontal, 10)
            .frame(maxWidth: .infinity, minHeight: 44)
            .background(isPrimary ? AnyShapeStyle(.primary) : AnyShapeStyle(.quaternary), in: Capsule())
            .contentShape(Capsule())
    }
}

extension WidgetAgentActivityPhase {
    var color: Color {
        switch self {
        case .waitingForApproval: return .orange
        case .waitingForInput: return .indigo
        case .failed: return .red
        case .completed: return .green
        case .stale: return .secondary
        case .starting, .running: return .cyan
        }
    }
}
#endif
