import SwiftUI

// Submit-review sheet. Copy is PRReviewRules (PullRequestReviewSheet.tsx).

struct PRInlineSubmitSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: PRInlineReviewViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            GoatSheetHeader(
                title: PRReviewRules.submitSheetTitle,
                subtitle: viewModel.context.map { PRReviewRules.reviewSubtitle(number: $0.number, headSHA: $0.headSHA, repository: $0.repository) },
                onClose: { dismiss() }
            )
            .disabled(viewModel.isSubmitting)
            ScrollView {
                VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                    if viewModel.offeredVerdicts.count > 1 {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 8) {
                                ForEach(viewModel.offeredVerdicts) { verdict in
                                    GoatFilterChip(
                                        verdict.title,
                                        isSelected: viewModel.effectiveVerdict == verdict
                                    ) {
                                        viewModel.selectVerdict(verdict)
                                    }
                                    .disabled(viewModel.isSubmitting)
                                    .opacity(viewModel.isSubmitting ? 0.45 : 1)
                                }
                            }
                        }
                    }

                    Text(PRReviewRules.summaryHeading)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)

                    summaryField
                        .accessibilityLabel(PRReviewRules.summaryHeading)

                    if !viewModel.draft.comments.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(PRReviewRules.pendingCountLabel(viewModel.draft.comments.count))
                                .font(GoatTokens.Typography.sectionTitle)
                                .foregroundStyle(palette.foreground.color)
                            ForEach(viewModel.draft.comments) { comment in
                                pendingRow(comment)
                            }
                        }
                    }

                    if viewModel.isStale {
                        Text(PRReviewRules.staleMessage)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if !viewModel.permissions.canInlineComment, !viewModel.draft.comments.isEmpty {
                        Text(PRReviewRules.lineCommentsBlockedMessage(changeRequestSingular: viewModel.permissions.changeRequestSingular))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if let error = viewModel.submitError {
                        Text(error)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.bottom, GoatTokens.Layout.sectionSpacing)
            }
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .safeAreaInset(edge: .bottom) {
            GoatPrimaryButton(
                PRReviewRules.submitTitle(verdict: viewModel.effectiveVerdict, isBusy: viewModel.isSubmitting),
                isFullWidth: true,
                isDisabled: !viewModel.canSubmit || viewModel.isSubmitting
            ) {
                Task { _ = await viewModel.submitReview() }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, GoatTokens.Layout.sectionSpacing)
            .background(palette.sheet.color)
        }
        .presentationBackground(palette.sheet.color)
        #if os(iOS)
        .presentationDetents([.fraction(0.75), .large])
        .presentationDragIndicator(.visible)
        #endif
        .interactiveDismissDisabled(viewModel.isSubmitting)
    }

    private var summary: Binding<String> {
        Binding(
            get: { viewModel.draft.summary },
            set: { viewModel.setSummary($0) }
        )
    }

    private var summaryField: some View {
        ZStack(alignment: .topLeading) {
            if viewModel.draft.summary.isEmpty {
                Text(PRReviewRules.summaryPlaceholder(summaryRequired: viewModel.summaryRequired))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 8)
                    .allowsHitTesting(false)
            }
            TextEditor(text: summary)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget * 3)
                .scrollContentBackground(.hidden)
                .disabled(viewModel.isSubmitting)
        }
        .padding(4)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
    }

    private func pendingRow(_ comment: PendingReviewComment) -> some View {
        Button {
            viewModel.openPendingComment(id: comment.id)
        } label: {
            VStack(alignment: .leading, spacing: 4) {
                // RN pending row is `path · position` (PullRequestReviewSheet.tsx:239).
                Text("\(comment.path) \u{00B7} \(comment.position.label)")
                    .font(GoatTokens.Typography.mono)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(comment.body)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(3)
                    .multilineTextAlignment(.leading)
                Text(footer(comment))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .padding(GoatTokens.Layout.cardPadding)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        }
        .buttonStyle(.plain)
        .disabled(viewModel.isSubmitting)
    }

    private func footer(_ comment: PendingReviewComment) -> String {
        guard let headSHA = viewModel.headSHA, comment.headSHA == headSHA else {
            return PRReviewRules.draftRowStaleFooter
        }
        return PRReviewRules.draftRowCurrentFooter
    }
}
