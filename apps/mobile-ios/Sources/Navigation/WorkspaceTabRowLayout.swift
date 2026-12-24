import SwiftUI

/// Tabs of the same width while every label fits. In a narrow iPad column a longer label ("라이브러리") takes some of the width that
/// shorter ones leave over.
struct WorkspaceTabRowLayout: Layout {
    /// Free space beside a label, so it does not touch its neighbour or the round end of the selected pill.
    static let labelMargin: CGFloat = 4

    /// `labels` are the widths of the tabs' contents. The widths add up to `available`. When even the labels do not fit, they
    /// shrink together, and no tab gets narrower than a touch target.
    static func widths(labels: [CGFloat], available: CGFloat) -> [CGFloat] {
        guard !labels.isEmpty else { return [] }
        let equal = max(0, available) / CGFloat(labels.count)
        let smallest = min(GoatTokens.Layout.minTouchTarget, equal)
        let wanted = labels.map { max(smallest, $0 + 2 * labelMargin) }
        guard wanted.contains(where: { $0 > equal }) else { return labels.map { _ in equal } }
        let spare = available - wanted.reduce(0, +)
        guard spare < 0 else { return wanted.map { $0 + spare / CGFloat(labels.count) } }
        return shrunk(labels: labels, available: available, smallest: smallest)
    }

    /// Every label at the same share of its size, except where a tab would become too narrow to touch.
    private static func shrunk(labels: [CGFloat], available: CGFloat, smallest: CGFloat) -> [CGFloat] {
        var long = Array(labels.indices)
        while !long.isEmpty {
            let share = (available - smallest * CGFloat(labels.count - long.count)) / long.reduce(0) { $0 + labels[$1] }
            let stillLong = long.filter { labels[$0] * share > smallest }
            if stillLong.count == long.count {
                return labels.indices.map { long.contains($0) ? labels[$0] * share : smallest }
            }
            long = stillLong
        }
        return labels.map { _ in available / CGFloat(labels.count) }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let labels = subviews.map { $0.sizeThatFits(.unspecified).width }
        let ideal = (labels.max() ?? 0) * CGFloat(labels.count)
        let width = proposal.width.map { $0.isFinite ? $0 : ideal } ?? ideal
        let widths = Self.widths(labels: labels, available: width)
        let height = zip(subviews, widths).map { $0.sizeThatFits(ProposedViewSize(width: $1, height: proposal.height)).height }.max() ?? 0
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let widths = Self.widths(labels: subviews.map { $0.sizeThatFits(.unspecified).width }, available: bounds.width)
        var x = bounds.minX
        for (subview, width) in zip(subviews, widths) {
            subview.place(at: CGPoint(x: x, y: bounds.minY), proposal: ProposedViewSize(width: width, height: bounds.height))
            x += width
        }
    }
}
