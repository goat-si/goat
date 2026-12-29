import SwiftUI

/// Form sheet (0.75 detent) for editing PR title, description, or comment (`GoatRoute.pullRequestEdit`).
public struct PullRequestEditView: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    public let params: GoatPullRequestEditParams
    public let coordinator: PullRequestCoordinatorStore

    @State private var detail: PullRequestDetailRecord?
    @State private var originalText: String?
    @State private var draftText: String = ""
    @State private var hasEdited = false
    @State private var isLoading = false
    @State private var isSaving = false
    @State private var asksToDiscard = false
    @State private var errorMessage: String?

    @State private var activeToken: PullRequestMentionDetector.ActiveToken?
    @State private var completionItems: [PullRequestFilterOptionItem] = []
    @State private var isLoadingCompletions = false
    @State private var completionError: String?

    public init(
        params: GoatPullRequestEditParams,
        coordinator: PullRequestCoordinatorStore,
        initialDetail: PullRequestDetailRecord? = nil
    ) {
        self.params = params
        self.coordinator = coordinator
        self._detail = State(initialValue: initialDetail)
        if params.field == .comment, let commentBody = params.commentBody {
            self._originalText = State(initialValue: commentBody)
            self._draftText = State(initialValue: commentBody)
        } else if let initialDetail {
            let initial = params.field == .title ? initialDetail.entry.title : initialDetail.body
            self._originalText = State(initialValue: initial)
            self._draftText = State(initialValue: initial)
        }
    }

    private var maxLength: Int { params.field == .title ? 1024 : 65_536 }

    private var headerTitle: String {
        switch params.field {
        case .title: return localized("Edit title")
        case .body: return localized("Edit description")
        case .comment: return localized("Edit comment")
        }
    }

    private var isAllowed: Bool {
        guard let detail else { return params.field == .comment ? params.commentCanEdit : false }
        guard detail.isConnected && detail.capabilities.canWrite && detail.entry.canWrite else { return false }
        if params.field == .comment { return params.commentCanEdit }
        return detail.capabilities.canEditChangeRequest
    }

    private var readOnlyReason: String? {
        guard let detail, !isAllowed else { return nil }
        if !detail.isConnected { return GoatL10n.sourceText("Reconnect to save changes.") }
        if !detail.capabilities.canWrite || !detail.entry.canWrite {
            return GoatL10n.sourceText("This device isn't allowed to change source control on this environment.")
        }
        if params.field == .comment { return GoatL10n.sourceText("You can't edit this comment.") }
        return switch detail.entry.changeRequestSingular {
        case "pull request": GoatL10n.sourceText("You can't edit this pull request.")
        case "merge request": GoatL10n.sourceText("You can't edit this merge request.")
        default: "You can't edit this \(detail.entry.changeRequestSingular)."
        }
    }

    private var isUnchanged: Bool { !hasEdited || draftText == originalText }

    private var isInvalid: Bool {
        params.field == .title && draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var canSave: Bool {
        isAllowed && !isUnchanged && !isInvalid && originalText != nil && !isSaving
    }

    public var body: some View {
        VStack(spacing: 0) {
            headerBar
            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)

            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let reason = readOnlyReason {
                        Text(reason)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    if let errorMessage {
                        Text(errorMessage)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                    }

                    if params.field != .title, let token = activeToken {
                        PullRequestCompletionSuggestionsView(
                            triggerPrefix: token.sigil,
                            items: completionItems,
                            isLoading: isLoadingCompletions,
                            errorMessage: completionError
                        ) { selected in
                            draftText = PullRequestMentionDetector.apply(item: selected, to: draftText, token: token)
                            hasEdited = true
                            activeToken = nil
                            completionItems = []
                        }
                        .disabled(isSaving)
                    }

                    editorArea
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }

            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
            GoatPrimaryButton(isSaving ? localized("Saving…") : localized("Save"), isFullWidth: true, isDisabled: !canSave) {
                Task { await save() }
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .presentationDetents([.fraction(0.75), .large])
        .goatKeepsUnsavedText(!isUnchanged, asksToDiscard: $asksToDiscard, onDiscard: closeSheet)
        .task(id: params.target.storageKey) { await loadDetailIfNeeded() }
        .task(id: completionLookupKey) { await loadCompletionsIfNeeded() }
    }

    private var headerBar: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(headerTitle)
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(PullRequestNumberFormatting.targetSubtitle(number: params.target.number, repository: params.target.repository))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            Spacer(minLength: 8)
            Button(localized("Cancel")) { if isUnchanged { closeSheet() } else { asksToDiscard = true } }
                .font(GoatTokens.Typography.pill)
                .foregroundStyle(palette.foreground.color)
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 12)
    }

    @ViewBuilder
    private var editorArea: some View {
        if isLoading && originalText == nil {
            HStack(spacing: 8) {
                ProgressView().tint(palette.primary.color)
                Text(localized("Loading…"))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .padding(.vertical, 20)
        } else if params.field == .title {
            TextField(
                localized("Title"),
                text: Binding(
                    get: { draftText },
                    set: { applyTextChange($0) }
                )
            )
            .font(GoatTokens.Typography.body)
            .foregroundStyle(palette.foreground.color)
            .textFieldStyle(.plain)
            .tint(palette.focus.color)
            .disabled(isSaving || originalText == nil)
            .padding(12)
            .goatCardStyle(palette)
        } else {
            ZStack(alignment: .topLeading) {
                if draftText.isEmpty {
                    Text(localized("Write in Markdown…"))
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 18)
                }
                TextEditor(
                    text: Binding(
                        get: { draftText },
                        set: { applyTextChange($0) }
                    )
                )
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .scrollContentBackground(.hidden)
                .tint(palette.focus.color)
                .disabled(isSaving || originalText == nil)
                .frame(minHeight: 220)
                .padding(8)
            }
            .goatCardStyle(palette)
        }
    }

    private var completionLookupKey: String {
        guard let token = activeToken else { return "" }
        return "\(token.sigil)|\(token.query)"
    }

    private func applyTextChange(_ next: String) {
        let clamped = next.count > maxLength ? String(next.prefix(maxLength)) : next
        draftText = clamped
        hasEdited = true
        if params.field != .title, let caps = detail?.capabilities {
            activeToken = PullRequestMentionDetector.detect(
                in: clamped,
                allowMentions: caps.mentions,
                referenceSigils: caps.referenceSigils
            )
            if activeToken == nil {
                completionItems = []
                completionError = nil
            }
        }
    }

    private func loadDetailIfNeeded() async {
        guard detail == nil else { return }
        isLoading = true
        defer { isLoading = false }
        do {
            let loaded = try await coordinator.client.loadPullRequestDetailV2(target: params.target)
            detail = loaded
            if originalText == nil {
                let value: String = {
                    switch params.field {
                    case .title: return loaded.entry.title
                    case .body: return loaded.body
                    case .comment: return params.commentBody ?? ""
                    }
                }()
                originalText = value
                if !hasEdited { draftText = value }
            }
        } catch {
            errorMessage = Self.formatError(error, fallback: GoatL10n.sourceText("Couldn't load pull request details."))
        }
    }

    private func loadCompletionsIfNeeded() async {
        guard params.field != .title, let token = activeToken else { return }
        isLoadingCompletions = true
        completionError = nil
        do {
            try await Task.sleep(for: .milliseconds(180))
            guard !Task.isCancelled else { return }
            let kind: GoatPullRequestFilterSearchParams.Kind = token.sigil == "@" ? .authors : .references
            let result = try await coordinator.client.searchPullRequestFilterOptions(
                request: PullRequestFilterOptionsRequest(
                    kind: kind,
                    environmentIds: [params.target.environmentId],
                    projectId: params.target.projectId,
                    query: token.query,
                    sigil: token.sigil
                )
            )
            guard !Task.isCancelled else { return }
            completionItems = result.items
        } catch is CancellationError {
            return
        } catch {
            completionError = Self.formatError(error, fallback: GoatL10n.sourceText("Couldn't load suggestions."))
        }
        isLoadingCompletions = false
    }

    private func save() async {
        guard canSave else { return }
        let sheet = navigator?.topSheet
        isSaving = true
        errorMessage = nil
        defer { isSaving = false }
        do {
            switch params.field {
            case .title:
                _ = try await coordinator.client.updatePullRequest(
                    target: params.target,
                    update: PullRequestFieldUpdate(title: draftText.trimmingCharacters(in: .whitespacesAndNewlines))
                )
            case .body:
                _ = try await coordinator.client.updatePullRequest(
                    target: params.target,
                    update: PullRequestFieldUpdate(body: draftText)
                )
            case .comment:
                guard let commentId = params.commentId else {
                    errorMessage = GoatL10n.sourceText("Missing comment identifier.")
                    return
                }
                let kind = params.commentKind.flatMap(PullRequestCommentKind.init(rawValue:)) ?? .issueComment
                try await coordinator.client.updatePullRequestComment(
                    target: params.target,
                    commentID: commentId,
                    kind: kind,
                    body: draftText
                )
            }
            coordinator.bumpRefresh(for: params.target)
            close(in: sheet)
        } catch {
            errorMessage = Self.formatError(error, fallback: GoatL10n.sourceText("The provider refused the change."))
        }
    }

    private func closeSheet() { close(in: navigator?.topSheet) }

    private func close(in sheet: GoatPresentedLayer.ID?) {
        if let navigator { navigator.close(.pullRequestEdit(params), in: sheet) } else { dismiss() }
    }

    private static func formatError(_ error: any Error, fallback: String) -> String {
        PullRequestErrorText.message(error, fallback: fallback)
    }
}

/// Non-ScrollView edit sheet content for `ImageRenderer` headless snapshots.
public struct PullRequestEditContentView: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    public let field: GoatPullRequestEditParams.Field
    public let number: Int
    public let repository: String
    public let draftText: String
    public let canSave: Bool

    public init(
        field: GoatPullRequestEditParams.Field,
        number: Int,
        repository: String,
        draftText: String,
        canSave: Bool = true
    ) {
        self.field = field
        self.number = number
        self.repository = repository
        self.draftText = draftText
        self.canSave = canSave
    }

    private var headerTitle: String {
        switch field {
        case .title: return localized("Edit title")
        case .body: return localized("Edit description")
        case .comment: return localized("Edit comment")
        }
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(headerTitle).font(GoatTokens.Typography.headerTitle).foregroundStyle(palette.foreground.color)
                    Text(PullRequestNumberFormatting.targetSubtitle(number: number, repository: repository)).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                }
                Spacer(minLength: 8)
                Text(localized("Cancel")).font(GoatTokens.Typography.pill).foregroundStyle(palette.foreground.color)
            }
            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
            Text(draftText.isEmpty ? (field == .title ? localized("Title") : localized("Write in Markdown…")) : draftText)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(draftText.isEmpty ? palette.foregroundMuted.color : palette.foreground.color)
                .frame(maxWidth: .infinity, minHeight: field == .title ? 44 : 180, alignment: .topLeading)
                .padding(12)
                .goatCardStyle(palette)
            GoatPrimaryButton(localized("Save"), isFullWidth: true, isDisabled: !canSave) {}
        }
        .padding(GoatTokens.Layout.screenHorizontalPadding).frame(maxWidth: .infinity, alignment: .leading).background(palette.sheet.color)
    }
}
