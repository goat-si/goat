import SwiftUI

/// Native iOS port of RN `ReviewCommentComposerSheet` (`apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx`).
public struct ThreadReviewCommentSheet: View {
    private static let previewMaxLines = 5
    private static let previewRowHeight: CGFloat = 24

    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    public let thread: GoatThreadRef
    public let client: any GoatCoreClientProtocol
    private let commentStore: ThreadReviewCommentSelectionStore
    private let preferences: SettingsPreferences

    @State private var commentText: String = ""
    @State private var isSubmitting: Bool = false
    @State private var errorMessage: String?

    public init(thread: GoatThreadRef, client: any GoatCoreClientProtocol) {
        self.thread = thread
        self.client = client
        self.commentStore = .shared
        self.preferences = .app
    }

    init(
        thread: GoatThreadRef,
        client: any GoatCoreClientProtocol,
        commentStore: ThreadReviewCommentSelectionStore = .shared,
        preferences: SettingsPreferences = .app
    ) {
        self.thread = thread
        self.client = client
        self.commentStore = commentStore
        self.preferences = preferences
    }

    private var target: ReviewCommentTarget? {
        commentStore.activeTarget
    }

    private var canSubmit: Bool {
        target != nil
            && !commentText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !isSubmitting
    }

    public var body: some View {
        VStack(spacing: 0) {
            headerBar
                .padding(.horizontal, 20)
                .padding(.top, 12)
                .padding(.bottom, 8)

            if let target {
                composerBody(for: target)
                bottomBar(for: target)
            } else {
                emptySelectionCard
                    .padding(.horizontal, 20)
                    .padding(.top, 8)
                Spacer()
            }
        }
        .background(palette.sheet.color.ignoresSafeArea())
    }

    // MARK: - Header

    private var headerBar: some View {
        HStack {
            Button(action: dismissSheet) {
                Image(systemName: "xmark")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 44, height: 44)
                    .background(Circle().fill(palette.groupedCard.color))
                    .contentShape(Circle())
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel("Close")

            Spacer()

            Text("Add Comment")
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(palette.foreground.color)

            Spacer()

            Color.clear
                .frame(width: 44, height: 44)
        }
    }

    // MARK: - Empty State

    private var emptySelectionCard: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("No selection")
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
            Text("Select a diff line or range first.")
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.vertical, 20)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    // MARK: - Composer Body

    private func composerBody(for target: ReviewCommentTarget) -> some View {
        let selectedLines = target.selectedLines
        let previewVisibleCount = max(1, min(selectedLines.count, Self.previewMaxLines))
        let previewHeight = CGFloat(previewVisibleCount) * Self.previewRowHeight + 8

        return VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                Text(ReviewCommentFormatter.selectionLabel(for: target).uppercased())
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.foregroundMuted.color)

                Text(target.filePath)
                    .font(.system(size: 12, weight: .regular, design: .monospaced))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)
                    .truncationMode(.middle)
            }
            .padding(.horizontal, 4)

            codePreviewCard(lines: selectedLines, height: previewHeight)

            VStack(alignment: .leading, spacing: 8) {
                Text("Comment")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)

                ZStack(alignment: .topLeading) {
                    if commentText.isEmpty {
                        Text("Leave a comment...")
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.iconMuted.color)
                            .padding(.horizontal, 16)
                            .padding(.vertical, 14)
                            .allowsHitTesting(false)
                    }

                    TextEditor(text: $commentText)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .scrollContentBackground(.hidden)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .frame(minHeight: 132, maxHeight: .infinity)
                        .tint(palette.focus.color)
                        .accessibilityLabel("Comment text")
                }
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 20, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )

                if let errorMessage, !errorMessage.isEmpty {
                    Text(errorMessage)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                        .padding(.horizontal, 4)
                }
            }
            .frame(maxHeight: .infinity)
        }
        .padding(.horizontal, 20)
        .padding(.top, 8)
        .padding(.bottom, 12)
    }

    private func codePreviewCard(lines: [ReviewRenderableLineRow], height: CGFloat) -> some View {
        let fontSize = max(GoatTypography.minimumPointSize, CGFloat(preferences.document.resolvedCodeFontSize))

        return ScrollView(.vertical, showsIndicators: lines.count > Self.previewMaxLines) {
            ScrollView(.horizontal, showsIndicators: false) {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(lines) { line in
                        HStack(spacing: 0) {
                            Rectangle()
                                .fill(changeBarColor(for: line.change))
                                .frame(width: 3, height: Self.previewRowHeight)

                            Text(line.unifiedLineNumber.map(String.init) ?? "")
                                .font(.system(size: 12, weight: .regular, design: .monospaced))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .goatTabularDigits()
                                .frame(width: 38, alignment: .trailing)
                                .padding(.trailing, 8)

                            Text(line.content.isEmpty ? " " : line.content)
                                .font(.system(size: fontSize, weight: .regular, design: .monospaced))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                                .fixedSize(horizontal: true, vertical: false)
                                .padding(.trailing, 12)
                        }
                        .frame(minWidth: 340, maxWidth: .infinity, minHeight: Self.previewRowHeight, alignment: .leading)
                        .background(rowSurfaceColor(for: line.change))
                    }
                }
                .padding(.vertical, 4)
            }
        }
        .frame(height: height)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    // MARK: - Bottom Bar

    private func bottomBar(for target: ReviewCommentTarget) -> some View {
        HStack {
            Spacer()
            GoatPrimaryButton(
                "Comment",
                systemImage: "arrow.up",
                isDisabled: !canSubmit
            ) {
                Task { await submit(target: target) }
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .background(palette.sheet.color)
        .overlay(alignment: .top) {
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }

    // MARK: - Actions

    private func submit(target: ReviewCommentTarget) async {
        let trimmed = commentText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !isSubmitting else { return }
        isSubmitting = true
        errorMessage = nil
        let formatted = ReviewCommentFormatter.formatCommentContext(target: target, comment: trimmed)
        do {
            try await client.appendReviewCommentDraft(thread: thread, formattedComment: formatted)
            isSubmitting = false
            dismissSheet()
        } catch is CancellationError {
            isSubmitting = false
        } catch {
            isSubmitting = false
            errorMessage = error.localizedDescription
        }
    }

    private func dismissSheet() {
        commentStore.clear()
        if let navigator, !navigator.presentations.isEmpty {
            navigator.goBack()
        } else {
            dismiss()
        }
    }

    private func changeBarColor(for change: ReviewChangeKind) -> Color {
        switch change {
        case .add: return palette.diffAddForeground.color
        case .delete: return palette.diffRemoveForeground.color
        case .context: return Color.clear
        }
    }

    private func rowSurfaceColor(for change: ReviewChangeKind) -> Color {
        switch change {
        case .add: return palette.diffAddSurface.color
        case .delete: return palette.diffRemoveSurface.color
        case .context: return palette.card.color
        }
    }
}
