import SwiftUI

/// Tabs of the same width while every label fits. In a narrow iPad column a longer label ("라이브러리") takes some of the width that
/// shorter ones leave over.
struct WorkspaceTabRowLayout: Layout {
    /// Free space beside a label, so it does not touch its neighbour or the round end of the selected pill.
    static let labelMargin: CGFloat = 4

    /// `labels` are the widths of the tabs' contents. The widths add up to `available`. When even the labels do not fit, the
    /// long ones give way, down to the size of a touch target.
    static func widths(labels: [CGFloat], available: CGFloat) -> [CGFloat] {
        guard !labels.isEmpty else { return [] }
        let equal = max(0, available) / CGFloat(labels.count)
        let smallest = min(GoatTokens.Layout.minTouchTarget, equal)
        let wanted = labels.map { max(smallest, $0 + 2 * labelMargin) }
        guard wanted.contains(where: { $0 > equal }) else { return labels.map { _ in equal } }
        let spare = available - wanted.reduce(0, +)
        guard spare < 0 else { return wanted.map { $0 + spare / CGFloat(labels.count) } }
        let flexible = wanted.reduce(0) { $0 + $1 - smallest }
        return wanted.map { $0 + spare * ($0 - smallest) / flexible }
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
