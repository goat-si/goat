import SwiftUI

/// Native SwiftUI Forge Issue detail, comments, comment composer, edit, and close/reopen surface (`U-P1-1`).
public struct ForgeIssueDetailView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL

    @State private var viewModel: ForgeIssueDetailViewModel
    @State private var showCloseConfirmation = false
    @State private var showEditSheet = false
    @State private var editTitle = ""
    @State private var editBody = ""
    private let onMutated: (() -> Void)?

    public init(
        environmentID: String,
        cwd: String,
        issueRef: ForgeIssueRef,
        threadID: String? = nil,
        client: any ForgeIssuesClientProtocol,
        onMutated: (() -> Void)? = nil
    ) {
        self._viewModel = State(initialValue: ForgeIssueDetailViewModel(
            environmentID: environmentID,
            cwd: cwd,
            issueRef: issueRef,
            threadID: threadID,
            client: client
        ))
        self.onMutated = onMutated
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                if viewModel.isLoading && viewModel.detail == nil {
                    GoatLoadingSkeletonView(label: "#\(viewModel.issueRef.number)", rowCount: 4)
                } else if let error = viewModel.errorMessage, viewModel.detail == nil {
                    GoatErrorStateView(
                        title: "#\(viewModel.issueRef.number)",
                        message: error,
                        onRetry: { Task { await viewModel.loadAll() } }
                    )
                } else if let detail = viewModel.detail {
                    if let refreshError = viewModel.errorMessage {
                        HStack(spacing: 10) {
                            Text(refreshError)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.danger.color)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            GoatSecondaryButton(GoatL10n.string(.actionRetry, locale: effectiveLocale)) {
                                Task { await viewModel.loadAll() }
                            }
                        }
                        .padding(10)
                        .goatCardStyle(palette)
                    }
                    headerCard(detail)
                    descriptionCard(detail)
                    commentsSection
                    if let actionError = viewModel.actionErrorMessage {
                        Text(actionError)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                    }
                    if viewModel.capabilities?.comment == true {
                        commentComposer
                    }
                    stateActionBar(detail)
                }
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
            .padding(.bottom, 24)
        }
        .background(palette.screen.color.ignoresSafeArea())
        .refreshable { await viewModel.loadAll() }
        .navigationTitle(Text(verbatim: "#\(viewModel.issueRef.number)"))
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Menu {
                    if let detail = viewModel.detail, viewModel.capabilities?.update == true {
                        Button {
                            editTitle = detail.title
                            editBody = detail.body
                            showEditSheet = true
                        } label: {
                            Label(GoatL10n.string(.actionEdit, locale: effectiveLocale), systemImage: "pencil")
                        }
                    }
                    if let url = viewModel.detail?.safeHttpsURL {
                        Button { openURL(url) } label: {
                            Label(ForgeIssuesL10n.openExternal(locale: effectiveLocale), systemImage: "arrow.up.right")
                        }
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                        .font(.system(size: 17, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                }
            }
        }
        .confirmationDialog(
            ForgeIssuesL10n.closeIssue(locale: effectiveLocale),
            isPresented: $showCloseConfirmation,
            titleVisibility: .visible
        ) {
            Button(ForgeIssuesL10n.closeCompleted(locale: effectiveLocale)) {
                Task {
                    if await viewModel.setState(.closed, reason: .completed) { onMutated?() }
                }
            }
            Button(ForgeIssuesL10n.closeNotPlanned(locale: effectiveLocale), role: .destructive) {
                Task {
                    if await viewModel.setState(.closed, reason: .notPlanned) { onMutated?() }
                }
            }
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {}
        }
        .sheet(isPresented: $showEditSheet) {
            editIssueSheet
        }
        .task(id: viewModel.issueRef.storageKey) {
            await viewModel.loadAll()
        }
    }

    private func headerCard(_ detail: ForgeIssueDetail) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(detail.title)
                .font(GoatTokens.Typography.headerTitle)
                .foregroundStyle(palette.foreground.color)

            HStack(spacing: 8) {
                Text(ForgeIssuesL10n.stateLabel(detail.state, locale: effectiveLocale))
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(detail.state == .open ? palette.statusOnline.color : palette.prMerged.color)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule(style: .continuous))

                Text(verbatim: "\(detail.repository) #\(detail.number)")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()

                if let author = detail.author {
                    Text("@\(author.login)")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }

            if !detail.labels.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(detail.labels) { label in
                            ForgeIssueLabelPill(label: label)
                        }
                    }
                }
            }

            if !detail.assignees.isEmpty {
                Text(detail.assignees.map { "@\($0.login)" }.joined(separator: ", "))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private func descriptionCard(_ detail: ForgeIssueDetail) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(ForgeIssuesL10n.descriptionSection(locale: effectiveLocale))
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)

            if detail.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text(ForgeIssuesL10n.noDescription(locale: effectiveLocale))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                ThreadMarkdownRendererView(
                    markdown: detail.body,
                    isMutedProse: false,
                    insideBorderedSurface: true
                )
            }

            if detail.bodyTruncated {
                HStack(spacing: 8) {
                    Text(ForgeIssuesL10n.truncatedBodyNotice(locale: effectiveLocale))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    if let url = detail.safeHttpsURL {
                        Button(ForgeIssuesL10n.openExternal(locale: effectiveLocale)) { openURL(url) }
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.focus.color)
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private var commentsSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(ForgeIssuesL10n.commentsSection(locale: effectiveLocale))
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 4)
                if viewModel.isLoadingComments {
                    ProgressView().controlSize(.small)
                }
            }

            if viewModel.hasOlderComments, let oldest = viewModel.oldestLoadedCommentPage, oldest > 1 {
                GoatSecondaryButton(
                    ForgeIssuesL10n.olderComments(locale: effectiveLocale),
                    isFullWidth: true,
                    isDisabled: viewModel.isLoadingComments
                ) {
                    Task { await viewModel.loadComments(page: oldest - 1, direction: "older") }
                }
            }

            if viewModel.comments.isEmpty {
                Text(ForgeIssuesL10n.noComments(locale: effectiveLocale))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(viewModel.comments.enumerated()), id: \.element.id) { idx, comment in
                        if idx > 0 {
                            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
                        }
                        VStack(alignment: .leading, spacing: 6) {
                            Text("\(comment.author.map { "@\($0.login)" } ?? "—") · \(comment.createdAt)")
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                            ThreadMarkdownRendererView(
                                markdown: comment.body,
                                isMutedProse: false,
                                insideBorderedSurface: true
                            )
                            if comment.truncated {
                                HStack(spacing: 8) {
                                    Text(ForgeIssuesL10n.truncatedBodyNotice(locale: effectiveLocale))
                                        .font(GoatTokens.Typography.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                    if let url = comment.safeHttpsURL {
                                        Button(ForgeIssuesL10n.openExternal(locale: effectiveLocale)) { openURL(url) }
                                            .font(GoatTokens.Typography.caption)
                                            .foregroundStyle(palette.focus.color)
                                    }
                                }
                            }
                        }
                        .padding(GoatTokens.Layout.cardPadding)
                    }
                }
                .goatCardStyle(palette)
            }

            if viewModel.hasNewerComments, let newest = viewModel.newestLoadedCommentPage {
                GoatSecondaryButton(
                    ForgeIssuesL10n.newerComments(locale: effectiveLocale),
                    isFullWidth: true,
                    isDisabled: viewModel.isLoadingComments
                ) {
                    Task { await viewModel.loadComments(page: newest + 1, direction: "newer") }
                }
            }
        }
    }

    private var commentComposer: some View {
        VStack(alignment: .leading, spacing: 8) {
            TextEditor(text: $viewModel.draftComment)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .scrollContentBackground(.hidden)
                .frame(minHeight: 88)
                .padding(10)
                .goatCardStyle(palette)
                .accessibilityLabel(ForgeIssuesL10n.commentPlaceholder(locale: effectiveLocale))

            GoatPrimaryButton(
                ForgeIssuesL10n.postComment(locale: effectiveLocale),
                isFullWidth: true,
                isDisabled: viewModel.isSubmitting || viewModel.draftComment.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ) {
                Task {
                    if await viewModel.postComment() { onMutated?() }
                }
            }
        }
    }

    @ViewBuilder
    private func stateActionBar(_ detail: ForgeIssueDetail) -> some View {
        if let caps = viewModel.capabilities {
            if detail.state == .open && caps.close {
                GoatSecondaryButton(
                    ForgeIssuesL10n.closeIssue(locale: effectiveLocale),
                    isDestructive: true,
                    isFullWidth: true,
                    isDisabled: viewModel.isSubmitting
                ) {
                    showCloseConfirmation = true
                }
            } else if detail.state == .closed && caps.reopen {
                GoatPrimaryButton(
                    ForgeIssuesL10n.reopenIssue(locale: effectiveLocale),
                    isFullWidth: true,
                    isDisabled: viewModel.isSubmitting
                ) {
                    Task {
                        if await viewModel.setState(.open, reason: .reopened) { onMutated?() }
                    }
                }
            }
        }
    }

    private var editIssueSheet: some View {
        let isTruncated = viewModel.detail?.bodyTruncated == true
        let originalTitle = viewModel.detail?.title ?? ""
        let originalBody = viewModel.detail?.body ?? ""
        let titleChanged = editTitle != originalTitle
        let bodyChanged = !isTruncated && editBody != originalBody
        let canSave = !viewModel.isSubmitting
            && !editTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (titleChanged || bodyChanged)

        return NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                if let actionError = viewModel.actionErrorMessage {
                    Text(actionError)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                }

                TextField(ForgeIssuesL10n.createTitlePlaceholder(locale: effectiveLocale), text: $editTitle)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .padding(12)
                    .goatCardStyle(palette)

                if isTruncated {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(ForgeIssuesL10n.truncatedBodyNotice(locale: effectiveLocale))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                        if let url = viewModel.detail?.safeHttpsURL {
                            Button(ForgeIssuesL10n.openExternal(locale: effectiveLocale)) { openURL(url) }
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.focus.color)
                        }
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .goatCardStyle(palette)
                } else {
                    TextEditor(text: $editBody)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .scrollContentBackground(.hidden)
                        .frame(minHeight: 180)
                        .padding(10)
                        .goatCardStyle(palette)
                }

                Spacer(minLength: 0)
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(GoatL10n.string(.actionEdit, locale: effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionCancel, locale: effectiveLocale)) { showEditSheet = false }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(GoatL10n.string(.actionSave, locale: effectiveLocale)) {
                        Task {
                            let nextTitle: String? = titleChanged ? editTitle : nil
                            let nextBody: String? = bodyChanged ? editBody : nil
                            if await viewModel.update(title: nextTitle, body: nextBody) {
                                showEditSheet = false
                                onMutated?()
                            }
                        }
                    }
                    .disabled(!canSave)
                }
            }
        }
    }
}
