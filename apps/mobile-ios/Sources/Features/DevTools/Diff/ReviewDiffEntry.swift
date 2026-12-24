import SwiftUI

/// One row of a file's diff, so that a stack can build rows one by one instead of a whole file.
enum ReviewDiffEntry: Identifiable, Equatable {
    /// Unchanged lines before the hunk at this index.
    case gap(Int)
    case hunk(ReviewDiffHunkGroup, isCollapsed: Bool)
    case line(ReviewDiffIndexedLine)

    var id: String {
        switch self {
        case .gap(let index): "gap:\(index)"
        case .hunk(let group, _): "hunk:\(group.id)"
        case .line(let line): line.id
        }
    }

    static func entries(of groups: [ReviewDiffHunkGroup], collapsed: Set<String>, gaps: Set<Int>) -> [ReviewDiffEntry] {
        var entries: [ReviewDiffEntry] = []
        entries.reserveCapacity(groups.reduce(groups.count * 2 + 1) { $0 + $1.lines.count })
        for (index, group) in groups.enumerated() {
            if gaps.contains(index) { entries.append(.gap(index)) }
            let isCollapsed = group.hunk.map { collapsed.contains($0.id) } ?? false
            if group.hunk != nil { entries.append(.hunk(group, isCollapsed: isCollapsed)) }
            if !isCollapsed { entries.append(contentsOf: group.lines.map(ReviewDiffEntry.line)) }
        }
        if gaps.contains(groups.count) { entries.append(.gap(groups.count)) }
        return entries
    }
}

/// How much of a file is drawn. Wrapped lines sit in the screen's own vertical scroll, where a lazy stack builds what is
/// near the screen. Unwrapped lines sit in a sideways scroll, and a lazy stack in there builds every row at once (20,000
/// lines took 450 MB), so that one grows in steps.
enum ReviewDiffWindow {
    static let firstRows = 400
    static let step = 800

    static func shown(_ total: Int, limit: Int, wrapped: Bool) -> Int { wrapped ? total : min(total, limit) }
}

struct ReviewDiffMoreRow: View {
    @Environment(\.goatPalette) private var palette
    let remaining: Int
    let locale: Locale
    let onShowMore: () -> Void

    var body: some View {
        Button(action: onShowMore) {
            HStack(spacing: 8) {
                Text(ThreadConversationL10n.showMoreLines(min(remaining, ReviewDiffWindow.step), locale))
                    .foregroundStyle(palette.foreground.color)
                Text(ThreadConversationL10n.linesLeft(remaining, locale)).foregroundStyle(palette.foregroundMuted.color)
            }
            .font(.system(size: 13, weight: .medium))
            .padding(.horizontal, 12)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
    }
}
