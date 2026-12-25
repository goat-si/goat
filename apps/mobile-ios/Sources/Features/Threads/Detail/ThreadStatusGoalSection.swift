import SwiftUI

/// The goal in `ThreadStatusSheet`. The objective can be pages long, so what the goal used and its buttons come before it.
struct ThreadStatusGoalSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let goal: ThreadProviderGoalSnapshot
    let viewModel: ThreadDetailViewModel
    let controls: ThreadGoalControls
    /// Why one of the buttons did not work.
    let error: String?
    /// Pause or Resume was pressed. Clear asks first (`ThreadGoalControls`).
    let onPress: () -> Void

    private var copy: ThreadStatusCopy { ThreadStatusCopy(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(copy.state(of: goal, isWorking: viewModel.isStreamingActive)).font(.subheadline.weight(.semibold)).foregroundStyle(palette.foreground.color)
            usage
            if controls.isAvailable { buttons }
            if let error { Text(error).font(.footnote).foregroundStyle(palette.danger.color) }
            Text(goal.objective)
                .font(.subheadline)
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 4)
            if let check = goal.lastCheck, !check.isEmpty {
                Text("\(copy.lastCheck): \(check)").font(.footnote).foregroundStyle(palette.foregroundMuted.color)
            }
        }
    }

    /// "Tokens 433k / 1M  Time 36m" in one line, or one below the other when large text leaves no room.
    @ViewBuilder
    private var usage: some View {
        let values = copy.usage(of: goal)
        let rows = ForEach(values, id: \.label) { row in
            HStack(spacing: 4) {
                Text(row.label).foregroundStyle(palette.foregroundMuted.color)
                Text(row.value).monospacedDigit().foregroundStyle(palette.foreground.color)
            }
            .font(.footnote)
            .accessibilityElement(children: .combine)
        }
        if !values.isEmpty {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 16) { rows }.lineLimit(1)
                VStack(alignment: .leading, spacing: 4) { rows }
            }
        }
    }

    private var buttons: some View {
        EqualWidthButtonRow {
            if controls.canPause { ThreadStatusFilledButton(title: copy.pause) { await perform(.pauseGoal) } }
            if controls.canResume { ThreadStatusFilledButton(title: copy.resume) { await perform(.resumeGoal) } }
            ThreadStatusFilledButton(title: copy.clear, isDanger: true) { controls.askToClear() }
        }
        .disabled(viewModel.turnControl.busyAction != nil)
        .opacity(viewModel.turnControl.busyAction == nil ? 1 : 0.5)
        .padding(.vertical, 4)
    }

    private func perform(_ action: ThreadTurnAction) async {
        onPress()
        await viewModel.perform(action)
    }
}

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
