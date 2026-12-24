import SwiftUI

/// Buttons of the same width beside each other, or one below the other when the longest label does not fit its share.
struct EqualWidthButtonRow: Layout {
    var spacing: CGFloat = 8

    private func isRow(_ subviews: Subviews, in width: CGFloat) -> Bool { rowWidth(subviews) <= width }

    private func gaps(_ subviews: Subviews) -> CGFloat { spacing * CGFloat(max(0, subviews.count - 1)) }

    /// Wide enough for the longest label in every button.
    private func rowWidth(_ subviews: Subviews) -> CGFloat {
        let widest = subviews.map { $0.sizeThatFits(.unspecified).width }.max() ?? 0
        return widest * CGFloat(subviews.count) + gaps(subviews)
    }

    private func share(_ subviews: Subviews, of width: CGFloat) -> CGFloat {
        isRow(subviews, in: width) ? (width - gaps(subviews)) / CGFloat(max(1, subviews.count)) : width
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let proposed = proposal.width ?? .infinity
        let width = proposed.isFinite ? proposed : rowWidth(subviews)
        let share = share(subviews, of: width)
        let heights = subviews.map { $0.sizeThatFits(ProposedViewSize(width: share, height: nil)).height }
        return CGSize(width: width, height: isRow(subviews, in: width) ? heights.max() ?? 0 : heights.reduce(0, +) + gaps(subviews))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let isRow = isRow(subviews, in: bounds.width), share = share(subviews, of: bounds.width)
        var origin = bounds.origin
        for subview in subviews {
            let height = isRow ? bounds.height : subview.sizeThatFits(ProposedViewSize(width: share, height: nil)).height
            subview.place(at: origin, proposal: ProposedViewSize(width: share, height: height))
            if isRow { origin.x += share + spacing } else { origin.y += height + spacing }
        }
    }
}

/// A button of `EqualWidthButtonRow`.
struct ThreadStatusFilledButton: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    var isDanger = false
    let action: @MainActor () async -> Void

    var body: some View {
        Button { Task { await action() } } label: {
            Text(title)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(isDanger ? palette.danger.color : palette.foreground.color)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
    }
}
