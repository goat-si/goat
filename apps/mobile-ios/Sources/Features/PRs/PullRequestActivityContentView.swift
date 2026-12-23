import SwiftUI

/// Non-scrolling Activity tab body for `PullRequestDetailView`.
/// Kept free of `ScrollView` so `ImageRenderer` snapshot tests can render it directly.
public struct PullRequestActivityContentView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    public let viewModel: PullRequestDetailViewModel

    @State private var expandedCommentIDs: Set<String> = []
    @State private var reviewToDismiss: PullRequestActivityComment?

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }

    public init(viewModel: PullRequestDetailViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        let filtered = viewModel.filteredActivity
        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            PullRequestActivityFilters(
                selectedKind: Binding(
                    get: { viewModel.activityKind },
                    set: { viewModel.activityKind = $0 }
                ),
                visibility: viewModel.activityVisibility,
                hiddenCount: filtered.hiddenCount,
                newestFirst: viewModel.newestFirst,
                onToggleBots: { viewModel.toggleBotComments() },
                onToggleResolved: { viewModel.toggleResolvedActivity() },
                onToggleSort: { viewModel.newestFirst.toggle() }
            )

            if filtered.rows.isEmpty {
                VStack(spacing: 8) {
                    Image(systemName: "line.3.horizontal.decrease.circle")
                        .font(.system(size: 24, weight: .regular))
                        .foregroundStyle(palette.iconMuted.color)
                    Text(ForgeText.noActivityMatches.string(locale))
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.center)
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 32)
                .goatCardStyle(palette)
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(filtered.rows.enumerated()), id: \.element.id) { index, row in
                        let isLast = index == filtered.rows.count - 1
                        timelineRow(row, isLast: isLast)
                    }
                }
            }

            if viewModel.activity?.truncated == true {
                HStack(spacing: 8) {
                    Image(systemName: "info.circle")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                    Text(ForgeText.moreActivity.string(locale))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .goatCardStyle(palette)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .sheet(item: $reviewToDismiss) { review in
            PullRequestDismissReviewSheet(review: review, viewModel: viewModel, locale: locale)
                .environment(\.goatPalette, palette)
        }
    }

    // MARK: - Timeline Rail Rows

    @ViewBuilder
    private func timelineRow(_ row: PullRequestTimelineRow, isLast: Bool) -> some View {
        switch row {
        case .comment(let comment):
            railContainer(
                symbol: commentIcon(for: comment),
                tint: commentIconTint(for: comment),
                isLast: isLast
            ) {
                commentCard(comment)
            }
        case .discussion(let discussion):
            railContainer(
                symbol: "bubble.left.and.bubble.right",
                tint: discussion.thread.isResolved ? palette.iconMuted.color : palette.focus.color,
                isLast: isLast
            ) {
                discussionCard(discussion)
            }
        case .commit(let commit):
            railContainer(
                symbol: "circle.inset.filled",
                tint: palette.iconMuted.color,
                isLast: isLast
            ) {
                commitRow(commit)
            }
        }
    }

    private func railContainer<Content: View>(
        symbol: String,
        tint: Color,
        isLast: Bool,
        @ViewBuilder content: () -> Content
    ) -> some View {
        HStack(alignment: .top, spacing: 10) {
            VStack(spacing: 0) {
                ZStack {
                    Circle()
                        .fill(palette.card.color)
                        .frame(width: 26, height: 26)
                        .overlay(
                            Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                    Image(systemName: symbol)
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(tint)
                }
                if !isLast {
                    Rectangle()
                        .fill(palette.border.color)
                        .frame(width: 1)
                        .frame(maxHeight: .infinity)
                        .padding(.top, 2)
                }
            }
            .frame(width: 26)

            content()
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.bottom, isLast ? 0 : 12)
        }
    }

    // MARK: - Comment & Review Row

    private func commentCard(_ comment: PullRequestActivityComment) -> some View {
        let isLong = comment.body.count > 360 || comment.body.components(separatedBy: "\n").count > 6
        let isExpanded = expandedCommentIDs.contains(comment.id)
        let canReact = viewModel.detail?.capabilities.canReact == true && viewModel.isConnected

        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                PullRequestAvatarView(
                    login: comment.author?.login,
                    avatarUrl: comment.author?.avatarUrl,
                    size: 20
                )
                HStack(spacing: 0) {
                    Text(comment.author?.login ?? ForgeText.unknownAuthor.string(locale))
                        .font(GoatTokens.Typography.caption)
                        .fontWeight(.semibold)
                        .foregroundStyle(palette.foreground.color)
                    Text(commentVerb(for: comment))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .lineLimit(1)
                Spacer(minLength: 4)
                Text(PullRequestTimeFormatting.relativeLabel(fromMs: comment.createdAtMs))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                if viewModel.canDismiss(comment) {
                    Button(ForgeText.dismissConfirm.string(locale)) {
                        viewModel.clearFeedback()
                        reviewToDismiss = comment
                    }
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.focus.color)
                    .buttonStyle(.plain)
                    .disabled(viewModel.isPerformingAction)
                    .accessibilityLabel(ForgeText.dismissReview.string(locale))
                }
                if comment.canEdit && comment.kind != .reviewSummary {
                    Button(GoatL10n.string(.actionEdit, locale: locale)) {
                        navigator?.navigate(
                            .pullRequestEdit(
                                GoatPullRequestEditParams(
                                    target: viewModel.target,
                                    field: .comment,
                                    commentId: comment.id,
                                    commentKind: comment.kind.rawValue,
                                    commentBody: comment.body,
                                    commentAuthor: comment.author?.login,
                                    commentCanEdit: comment.canEdit
                                )
                            )
                        )
                    }
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.focus.color)
                    .buttonStyle(.plain)
                }
            }

            if let path = comment.path, !path.isEmpty {
                Text(path)
                    .font(GoatTokens.Typography.mono)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }

            let trimmed = comment.body.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty {
                let displayedMarkdown: String = {
                    guard isLong && !isExpanded else { return trimmed }
                    let previewLines = trimmed.components(separatedBy: "\n").prefix(6).joined(separator: "\n")
                    return previewLines.count > 360 ? String(previewLines.prefix(360)) + "…" : previewLines
                }()
                ThreadMarkdownRendererView(
                    markdown: displayedMarkdown,
                    isMutedProse: false,
                    insideBorderedSurface: true
                )
                .frame(maxWidth: .infinity, alignment: .leading)

                if isLong {
                    Button(isExpanded ? ForgeText.showLess.string(locale) : ForgeText.showMore.string(locale)) {
                        if isExpanded {
                            expandedCommentIDs.remove(comment.id)
                        } else {
                            expandedCommentIDs.insert(comment.id)
                        }
                    }
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.focus.color)
                    .buttonStyle(.plain)
                }
            }

            if !comment.reactions.isEmpty || canReact {
                PullRequestReactionsBarView(
                    reactions: comment.reactions,
                    canReact: canReact
                ) { kind, reacted in
                    Task {
                        await viewModel.toggleReaction(
                            subjectID: comment.id,
                            content: kind,
                            reacted: reacted
                        )
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    // MARK: - Discussion Row

    private func discussionCard(_ discussion: PullRequestActivityThread) -> some View {
        let starterLogin = discussion.starter?.login
            ?? discussion.thread.comments.first?.authorLogin
            ?? ForgeText.someone.string(locale)
        let location = ReviewDiscussionRules.locationLabel(discussion.thread) ?? ForgeText.tabOverview.string(locale)
        let statusLine = ReviewDiscussionRules.statusLabel(discussion.thread)
        let countLabel = ReviewDiscussionRules.commentCountLabel(
            discussion.thread.commentCount ?? discussion.thread.comments.count
        )
        let firstBody = discussion.thread.comments.first?.body.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""

        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                PullRequestAvatarView(
                    login: starterLogin,
                    avatarUrl: discussion.starter?.avatarUrl,
                    size: 20
                )
                Text(ForgeText.startedDiscussion.format(locale, starterLogin))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                Spacer(minLength: 4)
                Text(PullRequestTimeFormatting.relativeLabel(fromMs: discussion.createdAtMs))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }

            Button {
                navigator?.navigate(
                    .pullRequestDiscussion(
                        GoatPullRequestDiscussionParams(
                            target: viewModel.target,
                            discussionId: discussion.id
                        )
                    )
                )
            } label: {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        Text(location)
                            .font(GoatTokens.Typography.mono)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        Spacer(minLength: 4)
                        Image(systemName: "chevron.right")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                    }
                    if !firstBody.isEmpty {
                        Text(firstBody)
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                    }
                    Text("\(statusLine) · \(countLabel)")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(GoatTokens.Layout.cardPadding)
                .frame(maxWidth: .infinity, alignment: .leading)
                .goatCardStyle(palette)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
    }

    // MARK: - Commit Row

    private func commitRow(_ commit: PullRequestActivityCommit) -> some View {
        let shortOid = String(commit.oid.prefix(7))
        return Button {
            navigator?.navigate(
                .pullRequestFile(
                    GoatPullRequestFileParams(
                        target: viewModel.target,
                        commit: commit.oid,
                        path: ""
                    )
                )
            )
        } label: {
            HStack(spacing: 8) {
                PullRequestAvatarView(
                    login: commit.author?.login,
                    avatarUrl: commit.author?.avatarUrl,
                    size: 20
                )
                VStack(alignment: .leading, spacing: 2) {
                    Text(commit.messageHeadline)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                    HStack(spacing: 6) {
                        if let login = commit.author?.login, !login.isEmpty {
                            Text(login)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        Text(PullRequestTimeFormatting.relativeLabel(fromMs: commit.committedAtMs))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                    }
                }
                Spacer(minLength: 4)
                Text(shortOid)
                    .font(GoatTokens.Typography.mono)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    // MARK: - Helpers

    private func commentVerb(for comment: PullRequestActivityComment) -> String {
        switch comment.reviewState?.uppercased() {
        case "APPROVED": return " \(ForgeText.didApprove.string(locale))"
        case "CHANGES_REQUESTED": return " \(ForgeText.didRequestChanges.string(locale))"
        case "DISMISSED": return " \(ForgeText.didDismiss.string(locale))"
        default: return " \(ForgeText.didComment.string(locale))"
        }
    }

    private func commentIcon(for comment: PullRequestActivityComment) -> String {
        switch comment.reviewState?.uppercased() {
        case "APPROVED": return "checkmark.circle.fill"
        case "CHANGES_REQUESTED": return "exclamationmark.circle.fill"
        case "DISMISSED": return "minus.circle"
        default: return "text.bubble"
        }
    }

    private func commentIconTint(for comment: PullRequestActivityComment) -> Color {
        switch comment.reviewState?.uppercased() {
        case "APPROVED": return palette.statusOnline.color
        case "CHANGES_REQUESTED": return palette.danger.color
        default: return palette.iconMuted.color
        }
    }
}

// MARK: - Activity Filters Bar

public struct PullRequestActivityFilters: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale

    @Binding public var selectedKind: PullRequestActivityKindFilter
    public let visibility: PullRequestActivityVisibility
    public let hiddenCount: Int
    public let newestFirst: Bool
    public let onToggleBots: () -> Void
    public let onToggleResolved: () -> Void
    public let onToggleSort: () -> Void

    public init(
        selectedKind: Binding<PullRequestActivityKindFilter>,
        visibility: PullRequestActivityVisibility,
        hiddenCount: Int,
        newestFirst: Bool,
        onToggleBots: @escaping () -> Void,
        onToggleResolved: @escaping () -> Void,
        onToggleSort: @escaping () -> Void
    ) {
        self._selectedKind = selectedKind
        self.visibility = visibility
        self.hiddenCount = hiddenCount
        self.newestFirst = newestFirst
        self.onToggleBots = onToggleBots
        self.onToggleResolved = onToggleResolved
        self.onToggleSort = onToggleSort
    }

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }

    public var body: some View {
        HStack(spacing: 8) {
            Menu {
                ForEach(PullRequestActivityKindFilter.allCases) { option in
                    Button {
                        selectedKind = option
                    } label: {
                        Label(
                            option.label,
                            systemImage: option == selectedKind ? "checkmark" : "circle"
                        )
                    }
                }
            } label: {
                filterPillLabel(title: selectedKind.label, trailingSymbol: "chevron.down")
            }

            Menu {
                Text(ForgeText.showInActivity.string(locale))
                Button(action: onToggleBots) {
                    Label(ForgeText.botComments.string(locale), systemImage: visibility.bots ? "checkmark" : "circle")
                }
                Button(action: onToggleResolved) {
                    Label(
                        ForgeText.resolvedOrDismissed.string(locale),
                        systemImage: visibility.resolved ? "checkmark" : "circle"
                    )
                }
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: "line.3.horizontal.decrease")
                        .font(.system(size: 12, weight: .semibold))
                    Text(hiddenCount > 0 ? ForgeText.hiddenCount.format(locale, "\(hiddenCount)") : ForgeText.showInActivity.string(locale))
                        .font(GoatTokens.Typography.pill)
                        .lineLimit(1)
                        .goatTabularDigits()
                }
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 12)
                .frame(minHeight: 36)
                .background(palette.groupedCard.color)
                .clipShape(Capsule())
                .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
            }

            Spacer(minLength: 4)

            Button(action: onToggleSort) {
                HStack(spacing: 4) {
                    Image(systemName: "arrow.up.arrow.down")
                        .font(.system(size: 12, weight: .medium))
                    Text(newestFirst ? ForgeText.newest.string(locale) : ForgeText.oldest.string(locale))
                        .font(GoatTokens.Typography.pill)
                }
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 12)
                .frame(minHeight: 36)
                .background(palette.groupedCard.color)
                .clipShape(Capsule())
                .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
            }
            .buttonStyle(.plain)
        }
    }

    private func filterPillLabel(title: String, trailingSymbol: String) -> some View {
        HStack(spacing: 5) {
            Text(title)
                .font(GoatTokens.Typography.pill)
                .lineLimit(1)
            Image(systemName: trailingSymbol)
                .font(.system(size: 12, weight: .semibold))
        }
        .foregroundStyle(palette.foreground.color)
        .padding(.horizontal, 12)
        .frame(minHeight: 36)
        .background(palette.groupedCard.color)
        .clipShape(Capsule())
        .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
    }
}
