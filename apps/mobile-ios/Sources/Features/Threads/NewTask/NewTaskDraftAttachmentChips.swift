import SwiftUI

/// Horizontal strip of draft attachment chips inside the composer capsule, showing fleet upload progress,
/// failed state with a Retry button (`accessibilityLabel("Retry upload")`), and a remove action.
struct NewTaskDraftAttachmentChips: View {
    @Environment(\.goatPalette) private var palette
    let attachments: [NewTaskDraftAttachment]
    let isLocked: Bool
    let onOpen: (String) -> Void
    let onRetry: (String) -> Void
    let onRemove: (String) -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(attachments) { attachment in
                    NewTaskDraftAttachmentChip(
                        attachment: attachment,
                        isLocked: isLocked,
                        onOpen: { onOpen(attachment.id) },
                        onRetry: { onRetry(attachment.id) },
                        onRemove: { onRemove(attachment.id) }
                    )
                }
            }
            .padding(.horizontal, ComposerCapsuleStyle.expandedEditorHorizontalPadding)
            .padding(.top, 10)
            .padding(.bottom, 2)
        }
        .mask {
            GoatTrailingFadeMask(width: 10)
        }
    }
}

private struct NewTaskDraftAttachmentChip: View {
    @Environment(\.goatPalette) private var palette
    let attachment: NewTaskDraftAttachment
    let isLocked: Bool
    let onOpen: () -> Void
    let onRetry: () -> Void
    let onRemove: () -> Void

    private var iconName: String {
        attachment.item.mimeType.hasPrefix("image/") ? "photo" : "doc"
    }

    var body: some View {
        let model = NewTaskDraftPresentation.attachmentChip(attachment)

        HStack(spacing: 4) {
            Button(action: onOpen) {
                HStack(spacing: 4) {
                    Image(systemName: iconName)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(model.isFailed ? palette.danger.color : palette.iconMuted.color)
                        .accessibilityHidden(true)

                    NewTaskMaxWidthLayout(maxWidth: 96) {
                        Text(attachment.item.fileName)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .disabled(isLocked)
            .accessibilityLabel(model.openAccessibilityLabel)

            if model.isUploading, let status = model.statusText {
                HStack(spacing: 3) {
                    ProgressView()
                        .controlSize(.mini)
                        .tint(palette.iconMuted.color)
                    Text(status)
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                .padding(.horizontal, 5)
                .padding(.vertical, 3)
                .background(Capsule(style: .continuous).fill(palette.groupedCard.color))
                .accessibilityElement(children: .combine)
                .accessibilityLabel(GoatL10n.sourceText("Uploading \(attachment.item.fileName), \(status)"))
            } else if model.isFailed {
                Button(action: onRetry) {
                    HStack(spacing: 3) {
                        Image(systemName: "arrow.clockwise")
                            .font(.system(size: 10, weight: .semibold))
                        Text(GoatL10n.sourceText("Retry"))
                            .font(GoatTokens.Typography.badge)
                    }
                    .foregroundStyle(palette.primaryForeground.color)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 4)
                    .background(Capsule(style: .continuous).fill(palette.danger.color))
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .disabled(isLocked)
                .accessibilityLabel(model.retryAccessibilityLabel ?? GoatL10n.sourceText("Retry upload"))
                .accessibilityHint(model.retryAccessibilityHint ?? "")
            }

            Button(action: onRemove) {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(minWidth: 28, minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .disabled(isLocked)
            .accessibilityLabel(model.removeAccessibilityLabel)
        }
        .padding(.leading, 8)
        .padding(.trailing, 2)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .background(palette.recessedTray.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(
                    model.isFailed ? palette.danger.color : palette.border.color.opacity(0.6),
                    lineWidth: model.isFailed ? 1.5 : GoatTokens.Layout.hairlineWidth
                )
        )
    }
}
