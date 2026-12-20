import SwiftUI
import UniformTypeIdentifiers

/// Layout mode of the RN-exact floating composer capsule (`MOBILE_COMPOSER`):
/// starts as a single compact 1-row pill (`48pt`) and expands smoothly to a 2-row capsule
/// with full-width editor above a quiet bottom control rail when multiline, wrapped, or attachments exist.
public enum ComposerCapsuleLayoutMode: Sendable, Equatable {
    case compactOneRow
    case expandedTwoRow

    public static func resolve(
        isMultilineDraft: Bool,
        hasStagedAttachments: Bool,
        hasWrappedCompactLine: Bool = false
    ) -> ComposerCapsuleLayoutMode {
        (isMultilineDraft || hasStagedAttachments || hasWrappedCompactLine) ? .expandedTwoRow : .compactOneRow
    }

    /// Hysteresis helper for measured compact-line wrapping (prevents expand->widen->collapse loops
    /// when wide CJK/Dynamic-Type lines fit on 1 line after widening into the 2-row editor).
    public static func updatedWrapLatch(
        currentLatch: Int?,
        draftLength: Int,
        measuredEditorHeight: CGFloat,
        wasExpanded: Bool,
        threshold: CGFloat = ComposerCapsuleStyle.multilineWrapHeightThreshold
    ) -> Int? {
        guard draftLength > 0 else { return nil }
        if !wasExpanded && measuredEditorHeight > threshold {
            return min(currentLatch ?? draftLength, draftLength)
        }
        if let latch = currentLatch, draftLength < latch {
            return nil
        }
        return currentLatch
    }
}

/// Single-identity SwiftUI `Layout` repositioning the 4 composer subviews (`[attach, editor, model, action]`)
/// between 1-row compact and 2-row expanded geometry without remounting `TextField` or losing IME/focus state.
struct ComposerCapsuleLayout: Layout {
    let isExpanded: Bool
    let hasStagedAttachments: Bool

    func sizeThatFits(
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) -> CGSize {
        guard subviews.count == 4 else { return .zero }
        let width = proposal.width ?? 366
        let attach = subviews[0]
        let editor = subviews[1]
        let model = subviews[2]
        let action = subviews[3]
        let rowHeight = ComposerCapsuleStyle.compactRowHeight

        if !isExpanded {
            let attachSize = attach.sizeThatFits(ProposedViewSize(width: rowHeight, height: rowHeight))
            let actionSize = action.sizeThatFits(ProposedViewSize(width: rowHeight, height: rowHeight))
            let maxModelWidth = max(0, width - attachSize.width - actionSize.width - 80)
            let modelSize = model.sizeThatFits(ProposedViewSize(width: maxModelWidth, height: rowHeight))
            let editorWidth = max(
                0,
                width - attachSize.width - actionSize.width - modelSize.width - 10
            )
            let editorSize = editor.sizeThatFits(ProposedViewSize(width: editorWidth, height: nil))
            return CGSize(width: width, height: max(rowHeight, editorSize.height))
        }

        let topPad: CGFloat = hasStagedAttachments ? 6 : 10
        let editorGap: CGFloat = 4
        let editorWidth = max(0, width - ComposerCapsuleStyle.expandedEditorHorizontalPadding * 2)
        let editorSize = editor.sizeThatFits(ProposedViewSize(width: editorWidth, height: nil))
        let totalHeight = topPad + max(36, editorSize.height) + editorGap + rowHeight
        return CGSize(width: width, height: totalHeight)
    }

    func placeSubviews(
        in bounds: CGRect,
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) {
        guard subviews.count == 4 else { return }
        let attach = subviews[0]
        let editor = subviews[1]
        let model = subviews[2]
        let action = subviews[3]
        let rowHeight = ComposerCapsuleStyle.compactRowHeight

        let attachSize = attach.sizeThatFits(ProposedViewSize(width: rowHeight, height: rowHeight))
        let actionSize = action.sizeThatFits(ProposedViewSize(width: rowHeight, height: rowHeight))

        if !isExpanded {
            let railMidY = bounds.maxY - rowHeight / 2
            let actionX = bounds.maxX - actionSize.width - 2
            let maxModelWidth = max(0, actionX - bounds.minX - attachSize.width - 60)
            let modelSize = model.sizeThatFits(ProposedViewSize(width: maxModelWidth, height: rowHeight))
            let modelX = actionX - modelSize.width - 2
            let editorX = bounds.minX + attachSize.width + 2
            let editorWidth = max(0, modelX - editorX - 4)
            let editorSize = editor.sizeThatFits(ProposedViewSize(width: editorWidth, height: nil))

            attach.place(
                at: CGPoint(x: bounds.minX, y: railMidY),
                anchor: .leading,
                proposal: ProposedViewSize(attachSize)
            )
            editor.place(
                at: CGPoint(x: editorX, y: bounds.midY),
                anchor: .leading,
                proposal: ProposedViewSize(width: editorWidth, height: editorSize.height)
            )
            model.place(
                at: CGPoint(x: modelX, y: railMidY),
                anchor: .leading,
                proposal: ProposedViewSize(width: modelSize.width, height: min(rowHeight, modelSize.height))
            )
            action.place(
                at: CGPoint(x: actionX, y: railMidY),
                anchor: .leading,
                proposal: ProposedViewSize(actionSize)
            )
        } else {
            let topPad: CGFloat = hasStagedAttachments ? 6 : 10
            let editorX = bounds.minX + ComposerCapsuleStyle.expandedEditorHorizontalPadding
            let editorWidth = max(0, bounds.width - ComposerCapsuleStyle.expandedEditorHorizontalPadding * 2)
            let editorSize = editor.sizeThatFits(ProposedViewSize(width: editorWidth, height: nil))
            let editorHeight = max(36, editorSize.height)

            editor.place(
                at: CGPoint(x: editorX, y: bounds.minY + topPad),
                anchor: .topLeading,
                proposal: ProposedViewSize(width: editorWidth, height: editorHeight)
            )

            let railMidY = bounds.maxY - rowHeight / 2
            let actionX = bounds.maxX - actionSize.width - 2
            let modelX = bounds.minX + attachSize.width
            let maxModelWidth = max(0, actionX - modelX - 8)
            let modelSize = model.sizeThatFits(ProposedViewSize(width: maxModelWidth, height: rowHeight))

            attach.place(
                at: CGPoint(x: bounds.minX, y: railMidY),
                anchor: .leading,
                proposal: ProposedViewSize(attachSize)
            )
            model.place(
                at: CGPoint(x: modelX, y: railMidY),
                anchor: .leading,
                proposal: ProposedViewSize(width: min(maxModelWidth, modelSize.width), height: min(rowHeight, modelSize.height))
            )
            action.place(
                at: CGPoint(x: actionX, y: railMidY),
                anchor: .leading,
                proposal: ProposedViewSize(actionSize)
            )
        }
    }
}
