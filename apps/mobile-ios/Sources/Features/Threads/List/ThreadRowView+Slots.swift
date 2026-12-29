import SwiftUI

extension ThreadRowView {
    /// The lines of a card row in the computer's arrangement. A line with nothing to show takes no space.
    @ViewBuilder
    func slottedLines(_ slots: ThreadRowSlots) -> some View {
        let meta = ThreadRowOrigin.meta(
            for: thread, remoteMachineName: row.lifecycle.remoteMachineName, showsMachine: showsMachineLabel
        )
        let lines = slots.lines.filter { line in line.keepsHeight || line.parts.contains { isShown($0.item, meta: meta) } }
        ForEach(Array(lines.enumerated()), id: \.offset) { index, line in
            HStack(alignment: line.parts.contains { $0.item == .title } ? .firstTextBaseline : .center, spacing: 6) {
                ForEach(Array(line.parts.enumerated()), id: \.offset) { _, part in
                    slot(part, meta: meta)
                }
                if !line.parts.contains(where: { $0.item == .spacer }) { Spacer(minLength: 0) }
                if index == 0, row.lifecycle.autoReviewActive { ThreadAutoReviewBadgeView(active: true) }
                if index == 0, showsTrailing { trailing.fixedSize(horizontal: true, vertical: false) }
            }
            .frame(minHeight: line.keepsHeight ? 16 : 0)
        }
    }

    private func isShown(_ item: ThreadRowSlots.Item, meta: ThreadRowMeta) -> Bool {
        switch item {
        case .title: true
        case .time: ThreadRowTrailing.showsRelativeTime(row)
        case .projectIcon, .projectName: !meta.origin.isEmpty
        case .environment: !meta.environment.isEmpty
        case .pullRequest: pullRequest != nil
        case .agents: ThreadRowLeadingMark.providerID(for: thread) != nil
        case .spacer: false
        }
    }

    @ViewBuilder
    private func slot(_ part: ThreadRowSlots.Part, meta: ThreadRowMeta) -> some View {
        switch part.item {
        case .title: title.lineLimit(part.wraps ? 2 : 1).layoutPriority(1)
        case .time: slottedTime.fixedSize(horizontal: true, vertical: false)
        case .agents: leadingMark
        case .spacer: Spacer(minLength: 4)
        case .projectIcon:
            if !meta.origin.isEmpty {
                Image(systemName: "folder.fill")
                    .font(.system(size: 13))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 15, height: 15)
                    .accessibilityHidden(true)
            }
        case .projectName: detail(meta.origin)
        case .environment: detail(meta.environment)
        case .pullRequest: if let pullRequest { pullRequestBadge(pullRequest) }
        }
    }

    @ViewBuilder
    private func detail(_ text: String) -> some View {
        if !text.isEmpty {
            Text(text)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
        }
    }
}
