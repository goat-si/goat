import SwiftUI

// Inline comment editor (form sheet) and pushed discussion screen.
// Copy is PRReviewRules / ReviewDiscussionRules.
// Delete confirmation actions: PullRequest inline comment uses Delete (destructive) and Cancel.

struct PRInlineCommentEditorSheet: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: PRInlineReviewViewModel
    @State private var confirmDelete = false

    var body: some View {
        Group {
            if let composer = viewModel.composer {
                editor(composer)
            }
        }
        .presentationBackground(palette.sheet.color)
        #if os(iOS)
        .presentationDetents([.fraction(0.75), .large])
        .presentationDragIndicator(.visible)
        #endif
        .confirmationDialog(
            PRReviewRules.deleteDraftConfirmTitle,
            isPresented: $confirmDelete,
            titleVisibility: .visible
        ) {
            Button(PRReviewRules.deleteDraftConfirmAction, role: .destructive) {
                viewModel.deleteComposerDraft()
            }
            Button(PRReviewRules.cancelTitle, role: .cancel) {}
        } message: {
            Text(PRReviewRules.deleteDraftConfirmMessage)
        }
    }

    private func editor(_ composer: ReviewInlineCommentComposer) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 2) {
                Text(PRReviewRules.inlineCommentTitle(isEditing: composer.isEditing))
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(subtitle(composer))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.top, GoatTokens.Layout.cardPadding)
            .padding(.bottom, GoatTokens.Layout.sectionSpacing)

            ScrollView {
                VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(composer.path)
                            .font(GoatTokens.Typography.mono)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Text(composer.code)
                            .font(GoatTokens.Typography.mono)
                            .foregroundStyle(palette.foreground.color)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .padding(GoatTokens.Layout.cardPadding)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))

                    editorField
                        .accessibilityLabel(PRReviewRules.inlineCommentTitle(isEditing: composer.isEditing))

                    Text(PRReviewRules.inlineCommentPrivacyNote)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)

                    if composerIsStale(composer) {
                        Text(PRReviewRules.inlineCommentStaleMessage)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }

                    if composer.isEditing {
                        GoatSecondaryButton(PRReviewRules.deleteDraftTitle, isDestructive: true) {
                            confirmDelete = true
                        }
                    }
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.bottom, GoatTokens.Layout.sectionSpacing)
            }
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .safeAreaInset(edge: .bottom) {
            GoatPrimaryButton(
                PRReviewRules.saveTitle(isBusy: false),
                isFullWidth: true,
                isDisabled: !viewModel.canSaveComment
            ) {
                _ = viewModel.saveComment()
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, GoatTokens.Layout.sectionSpacing)
            .background(palette.sheet.color)
        }
    }

    private var editorField: some View {
        ZStack(alignment: .topLeading) {
            if viewModel.composer?.body.isEmpty != false {
                Text(PRReviewRules.inlineCommentPlaceholder)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 8)
                    .allowsHitTesting(false)
            }
            TextEditor(text: composerBody)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget * 3)
                .scrollContentBackground(.hidden)
        }
        .padding(4)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
    }

    private var composerBody: Binding<String> {
        Binding(
            get: { viewModel.composer?.body ?? "" },
            set: { viewModel.updateComposerBody($0) }
        )
    }

    private func subtitle(_ composer: ReviewInlineCommentComposer) -> String {
        if let context = viewModel.context {
            return PRReviewRules.inlineCommentSubtitle(number: context.number, position: composer.position)
        }
        return composer.position.label
    }

    private func composerIsStale(_ composer: ReviewInlineCommentComposer) -> Bool {
        guard let headSHA = viewModel.headSHA else { return true }
        return composer.headSHA != headSHA
    }

}

/// Pushed discussion (RN PullRequestDiscussion, DETAIL_HEADER_OPTIONS). The host stack owns the push.
struct PRInlineDiscussionScreen: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: PRInlineReviewViewModel

    var body: some View {
        ScrollView {
                VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                    if let thread = viewModel.openDiscussion {
                        threadBody(thread)
                    } else {
                        Text(ReviewDiscussionRules.unavailable)
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    if let error = viewModel.discussionError {
                        Text(error)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if let notice = viewModel.discussionNotice {
                        Text(notice)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.bottom, GoatTokens.Layout.sectionSpacing)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .background(palette.screen.color.ignoresSafeArea())
        .safeAreaInset(edge: .bottom) {
            if canReply {
                replyBar
            }
        }
        .navigationTitle(ReviewDiscussionRules.title)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .modifier(DiscussionNavigationSubtitle(text: numberSubtitle))
        .toolbar {
            if viewModel.permissions.canResolve, let thread = viewModel.openDiscussion {
                ToolbarItem(placement: .primaryAction) {
                    Button(ReviewDiscussionRules.resolveLabel(isResolved: thread.isResolved)) {
                        Task { _ = await viewModel.toggleResolved() }
                    }
                    .disabled(viewModel.isDiscussionBusy)
                    .foregroundStyle(palette.foreground.color)
                }
            }
        }
    }

    private var canReply: Bool {
        viewModel.permissions.canReply && viewModel.openDiscussion != nil
    }

    /// RN header subtitle is the pull-request number (PullRequestDiscussionScreen.tsx:184).
    private var numberSubtitle: String? {
        viewModel.context.map { "#\($0.number)" }
    }

    private var nowMs: UInt64 {
        let milliseconds = Date().timeIntervalSince1970 * 1000
        guard milliseconds > 0 else { return 0 }
        return UInt64(milliseconds)
    }

    private func threadBody(_ thread: ReviewThread) -> some View {
        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            if let location = ReviewDiscussionRules.locationLabel(thread) {
                Text(location)
                    .font(GoatTokens.Typography.mono)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            Text(ReviewDiscussionRules.statusLabel(thread))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(thread.orderedComments.enumerated()), id: \.element.id) { index, comment in
                    if index > 0 {
                        Rectangle()
                            .fill(palette.hairlineColor)
                            .frame(height: GoatTokens.Layout.hairlineWidth)
                    }
                    commentRow(comment)
                }
            }
        }
    }

    private func commentRow(_ comment: ReviewThreadComment) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(authorName(comment.authorLogin))
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Text(ReviewAndDecisionsFormatting.relativeTime(fromMs: comment.createdAtMs, nowMs: nowMs))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            Text(comment.body)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func authorName(_ login: String?) -> String {
        let trimmed = login?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? ReviewDiscussionRules.unknownAuthor : trimmed
    }

    private var replyBar: some View {
        HStack(alignment: .bottom, spacing: 8) {
            TextField(ReviewDiscussionRules.replyPlaceholder, text: $viewModel.replyBody, axis: .vertical)
                .lineLimit(1...5)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
                .disabled(viewModel.isDiscussionBusy)
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                .accessibilityLabel(ReviewDiscussionRules.replyPlaceholder)
            GoatPrimaryButton(
                ReviewDiscussionRules.replyTitle(isBusy: viewModel.isDiscussionBusy),
                isDisabled: viewModel.isDiscussionBusy || replyIsBlank
            ) {
                Task { _ = await viewModel.postReply() }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, GoatTokens.Layout.sectionSpacing)
        .background(palette.screen.color)
    }

    private var replyIsBlank: Bool {
        viewModel.replyBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
}

/// Nav-bar subtitle on iOS 26 and macOS 26. Older systems keep the same number caption under the bar.
private struct DiscussionNavigationSubtitle: ViewModifier {
    let text: String?
    @Environment(\.goatPalette) private var palette

    @ViewBuilder
    func body(content: Content) -> some View {
        if let text, !text.isEmpty {
            subtitled(content, text)
        } else {
            content
        }
    }

    @ViewBuilder
    private func subtitled(_ content: Content, _ text: String) -> some View {
        if #available(iOS 26.0, macOS 26.0, *) {
            content.navigationSubtitle(text)
        } else {
            content.safeAreaInset(edge: .top, spacing: 0) {
                Text(text)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.vertical, 4)
                    .background(palette.screen.color)
            }
        }
    }
}
