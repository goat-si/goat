import SwiftUI

/// Side Chat header controls with explicit variable-width compact budgeting so `✓ 끝내기` never triggers
/// iOS 26 Liquid Glass toolbar overflow (`ThreadHeaderCompactBudget`):
/// - At comfortable phone widths (`>= 375pt`) and non-accessibility Dynamic Type, renders `✓ 끝내기` (`76pt`).
/// - On narrow phones (`< 375pt`) or Accessibility Dynamic Type, folds cleanly to icon-only `✓` (`34pt`)
///   with full accessibility label (`"사이드 채팅 끝내기 및 보관"` / `"Finish and archive side chat"`).
enum ThreadSideChatHeaderBudget {
    static let labeledFinishWidth: CGFloat = 76
    static let compactFinishWidth: CGFloat = ThreadHeaderCompactBudget.slotWidth
    static let labeledThresholdWidth: CGFloat = 375

    static func showsLabeledFinish(usableWidth: CGFloat, isAccessibilitySize: Bool) -> Bool {
        !isAccessibilitySize && usableWidth >= labeledThresholdWidth
    }

    static func finishSlotWidth(usableWidth: CGFloat, isAccessibilitySize: Bool) -> CGFloat {
        showsLabeledFinish(usableWidth: usableWidth, isAccessibilitySize: isAccessibilitySize)
            ? labeledFinishWidth
            : compactFinishWidth
    }

    /// Cluster width for a Side Chat trailing bar (`[⋯, ✓ 끝내기]` or `[✓ 끝내기]`).
    static func trailingClusterWidth(
        hasFinish: Bool,
        hasOverflowMenu: Bool,
        usableWidth: CGFloat,
        isAccessibilitySize: Bool
    ) -> CGFloat {
        var widths: [CGFloat] = []
        if hasOverflowMenu { widths.append(ThreadHeaderCompactBudget.slotWidth) }
        if hasFinish { widths.append(finishSlotWidth(usableWidth: usableWidth, isAccessibilitySize: isAccessibilitySize)) }
        guard !widths.isEmpty else { return 0 }
        let slotsTotal = widths.reduce(0, +)
        let gaps = CGFloat(max(0, widths.count - 1)) * ThreadHeaderCompactBudget.slotSpacing
        return slotsTotal + gaps + 2 * (ThreadHeaderCompactBudget.clusterPadding + ThreadHeaderCompactBudget.glassInset)
    }

    /// Available title width in a Side Chat header, keeping the `44pt` leading `chevron.down` button and
    /// variable-width trailing cluster strictly inside the bar's usable width.
    static func titleWidth(
        usableWidth: CGFloat,
        hasFinish: Bool,
        hasOverflowMenu: Bool,
        isAccessibilitySize: Bool
    ) -> CGFloat {
        let margins = ThreadHeaderCompactBudget.outerMargins(usableWidth: usableWidth)
        let room = usableWidth - ThreadHeaderCompactBudget.backButton - margins - ThreadHeaderCompactBudget.groupGaps - ThreadHeaderCompactBudget.slack
        let cluster = trailingClusterWidth(
            hasFinish: hasFinish,
            hasOverflowMenu: hasOverflowMenu,
            usableWidth: usableWidth,
            isAccessibilitySize: isAccessibilitySize
        )
        return min(ThreadHeaderCompactBudget.maxTitleWidth, max(36, room - cluster))
    }
}

/// Leading collapse button (`v`) for a Side Chat view: returns to the parent thread while preserving drafts.
struct ThreadSideChatCollapseButton: View {
    let tint: Color
    let label: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: "chevron.down")
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(tint)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityIdentifier("side-chat-collapse-back")
    }
}

/// Direct `✓ 끝내기` button for the Side Chat header (archives & returns to parent thread).
struct ThreadSideChatFinishButton: View {
    let showLabel: Bool
    let tint: Color
    let label: String
    let accessibilityLabelText: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 4) {
                Image(systemName: "checkmark")
                    .font(.system(size: 13.5, weight: .semibold))
                if showLabel {
                    Text(label)
                        .font(.system(size: 13, weight: .semibold))
                        .lineLimit(1)
                        .fixedSize()
                }
            }
            .foregroundStyle(tint)
            .padding(.horizontal, showLabel ? 8 : 0)
            .frame(
                width: showLabel ? ThreadSideChatHeaderBudget.labeledFinishWidth : ThreadSideChatHeaderBudget.compactFinishWidth,
                height: GoatTokens.Layout.minTouchTarget
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilityLabelText)
        .accessibilityIdentifier("side-chat-finish-archive")
    }
}
