import SwiftUI

/// Two equal-width buttons side by side when twice the widest label fits (RN QrApprovalSheet.tsx:747-779), else the
/// same buttons stacked full width in the same order, so no label wraps or truncates.
struct QrEqualWidthActionLayout: Layout {
    var spacing: CGFloat

    private func widest(_ subviews: Subviews) -> CGFloat {
        subviews.map { $0.sizeThatFits(.unspecified).width }.max() ?? 0
    }

    private func sideBySide(_ subviews: Subviews, width: CGFloat) -> Bool {
        let count = CGFloat(subviews.count)
        return widest(subviews) * count + spacing * max(0, count - 1) <= width
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? (widest(subviews) * CGFloat(subviews.count) + spacing * CGFloat(max(0, subviews.count - 1)))
        let heights = subviews.map { $0.sizeThatFits(ProposedViewSize(width: width, height: nil)).height }
        if sideBySide(subviews, width: width) {
            return CGSize(width: width, height: heights.max() ?? 0)
        }
        return CGSize(width: width, height: heights.reduce(0, +) + spacing * CGFloat(max(0, subviews.count - 1)))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard !subviews.isEmpty else { return }
        if sideBySide(subviews, width: bounds.width) {
            let count = CGFloat(subviews.count)
            let itemWidth = (bounds.width - spacing * (count - 1)) / count
            for (index, subview) in subviews.enumerated() {
                let x = bounds.minX + CGFloat(index) * (itemWidth + spacing)
                subview.place(
                    at: CGPoint(x: x, y: bounds.midY),
                    anchor: .leading,
                    proposal: ProposedViewSize(width: itemWidth, height: nil)
                )
            }
        } else {
            var y = bounds.minY
            for subview in subviews {
                let height = subview.sizeThatFits(ProposedViewSize(width: bounds.width, height: nil)).height
                subview.place(at: CGPoint(x: bounds.minX, y: y), proposal: ProposedViewSize(width: bounds.width, height: height))
                y += height + spacing
            }
        }
    }
}

