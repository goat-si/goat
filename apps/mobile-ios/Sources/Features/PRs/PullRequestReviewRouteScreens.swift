import SwiftUI

// MARK: - Shared Helpers (Completions, Position Mapping & Sheet Chrome)

@Observable
@MainActor
private final class PullRequestCompletionState {
    var activeToken: PullRequestMentionDetector.ActiveToken?; var items: [PullRequestFilterOptionItem] = []
    var isLoading = false; var errorMessage: String?; private var generation: UInt64 = 0

    func update(text: String, target: GoatPullRequestTarget, capabilities: PullRequestCapabilities?, client: PullRequestRoutingClient) {
        let allowMentions = capabilities?.mentions ?? true; let sigils = capabilities?.referenceSigils ?? ["#"]
        guard let token = PullRequestMentionDetector.detect(in: text, allowMentions: allowMentions, referenceSigils: sigils) else {
            clear(); return
        }
        activeToken = token; generation &+= 1; let gen = generation; isLoading = true; errorMessage = nil
        Task {
            do {
                let req = PullRequestFilterOptionsRequest(kind: token.sigil == "@" ? .authors : .references, environmentIds: [target.environmentId], projectId: target.projectId, query: token.query, sigil: token.sigil)
                let res = try await client.searchPullRequestFilterOptions(request: req)
                guard gen == self.generation else { return }
                self.items = res.items; self.isLoading = false
            } catch {
                guard gen == self.generation else { return }
                self.errorMessage = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: GoatL10n.sourceText("Could not load suggestions.")); self.isLoading = false
            }
        }
    }

    func apply(_ item: PullRequestFilterOptionItem, to text: String) -> String {
        guard let token = activeToken else { return text }
        clear()
        return PullRequestMentionDetector.apply(item: item, to: text, token: token)
    }

    /// An answer that is still on its way belongs to the text from before.
    func clear() { generation &+= 1; activeToken = nil; items = []; isLoading = false; errorMessage = nil }
}

private func reviewPosition(from params: GoatPullRequestInlineCommentParams) -> ReviewPosition {
    switch params.positionKind {
    case "added": return .added(newLine: params.newLine ?? params.oldLine ?? 1)
    case "deleted": return .deleted(oldLine: params.oldLine ?? params.newLine ?? 1)
    default:
        let side: ReviewDiffSide = params.side == "left" ? .left : .right
        return .context(oldLine: params.oldLine ?? params.newLine ?? 1, newLine: params.newLine ?? params.oldLine ?? 1, side: side)
    }
}

private func inlineParams(target: GoatPullRequestTarget, draft: PendingReviewComment) -> GoatPullRequestInlineCommentParams {
    let (kind, oldL, newL): (String, Int?, Int?) = switch draft.position {
    case .added(let n): ("added", nil, n)
    case .deleted(let o): ("deleted", o, nil)
    case .context(let o, let n, _): ("context", o, n)
    }
    return GoatPullRequestInlineCommentParams(
        target: target, draftId: draft.id, path: draft.path, oldPath: draft.oldPath,
        side: draft.position.side.rawValue, oldLine: oldL, newLine: newL,
        positionKind: kind, headSha: draft.headSHA, code: draft.code
    )
}

@MainActor
@ViewBuilder
private func formattedCommentBody(_ markdown: String, palette: GoatColorPalette) -> some View {
    ThreadMarkdownRendererView(
        markdown: markdown,
        isMutedProse: false,
        insideBorderedSurface: true
    )
    .frame(maxWidth: .infinity, alignment: .leading)
}

private struct PRCompletionTray: View {
    let state: PullRequestCompletionState
    let onSelect: (PullRequestFilterOptionItem) -> Void
    var body: some View {
        if let token = state.activeToken {
            PullRequestCompletionSuggestionsView(triggerPrefix: token.sigil, items: state.items, isLoading: state.isLoading, errorMessage: state.errorMessage, onSelect: onSelect)
        }
    }
}

private struct PRPendingCommentRow: View {
    @Environment(\.goatPalette) private var palette
    let item: PendingReviewComment; let isOutdated: Bool; let isDisabled: Bool; let onTap: () -> Void

    var body: some View {
        Button(action: onTap) {
            VStack(alignment: .leading, spacing: 4) {
                Text("\(item.path) \u{00B7} \(item.position.label)").font(GoatTokens.Typography.mono).foregroundStyle(palette.foregroundMuted.color).lineLimit(1).truncationMode(.middle)
                Text(item.body).font(GoatTokens.Typography.caption).foregroundStyle(palette.foreground.color).lineLimit(3).multilineTextAlignment(.leading)
                Text(isOutdated ? PRReviewRules.draftRowStaleFooter : PRReviewRules.draftRowCurrentFooter).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(GoatTokens.Layout.cardPadding)
            .background(palette.groupedCard.color).clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        }
        .buttonStyle(.plain).disabled(isDisabled)
    }
}

private struct PRMultilineEditorBox: View {
    @Environment(\.goatPalette) private var palette
    @Binding var text: String; let placeholder: String; let isDisabled: Bool

    var body: some View {
        ZStack(alignment: .topLeading) {
            if text.isEmpty {
                Text(placeholder).font(GoatTokens.Typography.body).foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 8).padding(.vertical, 8).allowsHitTesting(false)
            }
            TextEditor(text: $text)
                .font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget * 3).scrollContentBackground(.hidden).disabled(isDisabled)
        }
        .padding(4).background(palette.groupedCard.color).clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
    }
}

private struct PRSheetTitleHeader: View {
    @Environment(\.goatPalette) private var palette
    let title: String; let subtitle: String
    var onCancel: (() -> Void)?
    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(GoatTokens.Typography.headerTitle).foregroundStyle(palette.foreground.color)
                Text(subtitle).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let onCancel {
                Button(GoatL10n.string(.actionCancel, locale: GoatL10n.activeLocale), action: onCancel)
                    .font(GoatTokens.Typography.pill).foregroundStyle(palette.foreground.color).goatMinTouchTarget()
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding).padding(.vertical, GoatTokens.Layout.sectionSpacing)
    }
}

private struct PRReviewSheetModifier: ViewModifier {
    @Environment(\.goatPalette) private var palette
    let isDisabled: Bool
    func body(content: Content) -> some View {
        content
            .background(palette.sheet.color.ignoresSafeArea())
            .presentationBackground(palette.sheet.color)
            #if os(iOS)
            .presentationDetents([.fraction(0.75), .large])
            .presentationDragIndicator(.visible)
            #endif
            .interactiveDismissDisabled(isDisabled)
    }
}

// MARK: - 1. Submit Review / Add Comment Sheet (`PullRequestReview`)

/// Non-ScrollView review/comment sheet content for `ImageRenderer` headless snapshots.
public struct PullRequestReviewSheetContentView: View {
    @Environment(\.goatPalette) private var palette
    public let mode: GoatPullRequestReviewParams.Mode; public let number: Int; public let repository: String
    public let headSha: String?; public let offeredVerdicts: [ReviewVerdict]; public let selectedVerdict: ReviewVerdict?
    public let bodyText: String; public let summaryRequired: Bool; public let pendingComments: [PendingReviewComment]
    public let isStale: Bool; public let canInlineComment: Bool; public let changeRequestSingular: String
    public let errorMessage: String?; public let isBusy: Bool; public let canSubmit: Bool
    public let onSelectVerdict: (ReviewVerdict) -> Void; public let onTapPendingComment: (PendingReviewComment) -> Void
    public let onSubmit: () -> Void

    public init(
        mode: GoatPullRequestReviewParams.Mode, number: Int, repository: String, headSha: String? = nil,
        offeredVerdicts: [ReviewVerdict] = ReviewVerdict.allCases, selectedVerdict: ReviewVerdict? = .comment,
        bodyText: String = "", summaryRequired: Bool = false, pendingComments: [PendingReviewComment] = [],
        isStale: Bool = false, canInlineComment: Bool = true, changeRequestSingular: String = "pull request",
        errorMessage: String? = nil, isBusy: Bool = false, canSubmit: Bool = true,
        onSelectVerdict: @escaping (ReviewVerdict) -> Void = { _ in },
        onTapPendingComment: @escaping (PendingReviewComment) -> Void = { _ in }, onSubmit: @escaping () -> Void = {}
    ) {
        self.mode = mode; self.number = number; self.repository = repository; self.headSha = headSha
        self.offeredVerdicts = offeredVerdicts; self.selectedVerdict = selectedVerdict; self.bodyText = bodyText
        self.summaryRequired = summaryRequired; self.pendingComments = pendingComments; self.isStale = isStale
        self.canInlineComment = canInlineComment; self.changeRequestSingular = changeRequestSingular
        self.errorMessage = errorMessage; self.isBusy = isBusy; self.canSubmit = canSubmit
        self.onSelectVerdict = onSelectVerdict; self.onTapPendingComment = onTapPendingComment; self.onSubmit = onSubmit
    }

    private var isReviewing: Bool { mode == .review }

    public var body: some View {
        let subtitle = isReviewing ? PRReviewRules.reviewSubtitle(number: number, headSHA: headSha, repository: repository) : PullRequestNumberFormatting.targetSubtitle(number: number, repository: repository)
        let cta = isBusy ? GoatL10n.sourceText("Submitting…") : (isReviewing ? PRReviewRules.submitTitle(verdict: selectedVerdict, isBusy: false) : GoatL10n.sourceText("Post comment"))
        let placeholder = isReviewing ? PRReviewRules.summaryPlaceholder(summaryRequired: summaryRequired) : GoatL10n.sourceText("Write a comment…")
        return VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            VStack(alignment: .leading, spacing: 2) {
                Text(isReviewing ? PRReviewRules.submitSheetTitle : GoatL10n.sourceText("Add comment")).font(GoatTokens.Typography.headerTitle).foregroundStyle(palette.foreground.color)
                Text(subtitle).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
            }
            if isReviewing && offeredVerdicts.count > 1 { HStack(spacing: 8) { ForEach(offeredVerdicts) { v in GoatFilterChip(v.title, isSelected: selectedVerdict == v) { onSelectVerdict(v) }.disabled(isBusy) } } }
            Text(isReviewing ? PRReviewRules.summaryHeading : GoatL10n.sourceTextInContext("noun", "Comment")).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
            Text(bodyText.isEmpty ? placeholder : bodyText).font(GoatTokens.Typography.body).foregroundStyle(bodyText.isEmpty ? palette.foregroundMuted.color : palette.foreground.color).frame(maxWidth: .infinity, minHeight: 96, alignment: .topLeading).padding(12).background(palette.groupedCard.color).clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
            if isReviewing && !pendingComments.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text(PRReviewRules.pendingCountLabel(pendingComments.count)).font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
                    ForEach(pendingComments) { item in PRPendingCommentRow(item: item, isOutdated: item.headSHA != headSha, isDisabled: isBusy) { onTapPendingComment(item) } }
                }
            }
            if isReviewing && isStale { Text(PRReviewRules.staleMessage).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color) }
            if isReviewing && !canInlineComment && !pendingComments.isEmpty { Text(PRReviewRules.lineCommentsBlockedMessage(changeRequestSingular: changeRequestSingular)).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color) }
            if let errorMessage, !errorMessage.isEmpty { Text(errorMessage).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color) }
            GoatPrimaryButton(cta, isFullWidth: true, isDisabled: !canSubmit || isBusy) { onSubmit() }
        }
        .padding(GoatTokens.Layout.screenHorizontalPadding).frame(maxWidth: .infinity, alignment: .leading).background(palette.sheet.color)
    }
}

/// Explicit load/error state holder for PR review & inline-comment route sheets so detail-fetch
/// failures surface actionable error UI instead of silently disabling controls (`P1-6`).
@Observable
@MainActor
internal final class PullRequestRouteDetailLoader {
    private(set) var detail: PullRequestDetailRecord?
    private(set) var isLoading = false
    private(set) var loadError: String?
    private var generation: UInt64 = 0

    func load(target: GoatPullRequestTarget, client: PullRequestRoutingClient) async {
        generation &+= 1
        let gen = generation
        isLoading = true
        loadError = nil
        defer {
            if gen == generation { isLoading = false }
        }
        do {
            let loaded = try await client.loadPullRequestDetailV2(target: target)
            guard !Task.isCancelled, gen == generation else { return }
            detail = loaded
            loadError = nil
        } catch is CancellationError {
            return
        } catch {
            guard gen == generation else { return }
            loadError = ReviewAndDecisionsFormatting.actionErrorMessage(
                error,
                fallback: GoatL10n.sourceText("Could not load pull request details.")
            )
        }
    }
}

public struct PullRequestReviewRouteScreenView: View {
    @Environment(\.goatPalette) private var palette; @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    public let params: GoatPullRequestReviewParams; public let coordinator: PullRequestCoordinatorStore

    @State private var detailLoader = PullRequestRouteDetailLoader()
    @State private var requestedVerdict: ReviewVerdict = .comment
    @State private var isSubmitting = false; @State private var errorMessage: String?
    @State private var completions = PullRequestCompletionState()

    public init(params: GoatPullRequestReviewParams, coordinator: PullRequestCoordinatorStore) { self.params = params; self.coordinator = coordinator }

    private var detail: PullRequestDetailRecord? { detailLoader.detail }
    private var isReviewing: Bool { params.mode == .review }
    private var draftState: PullRequestReviewDraftState { coordinator.draft(for: params.target) }
    private var permissions: PRReviewPermissions { detail?.capabilities.reviewPermissions ?? PRReviewPermissions(verdicts: [], canInlineComment: false, canReply: false, canResolve: false) }
    private var offeredVerdicts: [ReviewVerdict] { PRReviewRules.offeredVerdicts(permissions) }
    private var effectiveVerdict: ReviewVerdict? { PRReviewRules.effectiveVerdict(requested: requestedVerdict, permissions: permissions) }
    private var summaryRequired: Bool { PRReviewRules.summaryRequired(effectiveVerdict, permissions: permissions) }
    private var isStale: Bool { PRReviewRules.isStale(draftState.pendingReviewDraft, headSHA: detail?.entry.headSha) }
    private var bodyText: String { isReviewing ? draftState.summary : draftState.comment }
    private var canSubmit: Bool {
        guard detail != nil else { return false }
        if isReviewing { return PRReviewRules.canSubmit(draft: draftState.pendingReviewDraft, verdict: effectiveVerdict, headSHA: detail?.entry.headSha, permissions: permissions) }
        return (detail?.capabilities.comment ?? false) && !bodyText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var textBinding: Binding<String> {
        Binding(get: { bodyText }, set: { next in
            coordinator.updateDraft(for: params.target) { if isReviewing { $0.summary = next } else { $0.comment = next } }
            completions.update(text: next, target: params.target, capabilities: detail?.capabilities, client: coordinator.client)
        })
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            PRSheetTitleHeader(
                title: isReviewing ? PRReviewRules.submitSheetTitle : GoatL10n.sourceText("Add comment"),
                subtitle: isReviewing ? PRReviewRules.reviewSubtitle(number: params.target.number, headSHA: detail?.entry.headSha, repository: params.target.repository) : PullRequestNumberFormatting.targetSubtitle(number: params.target.number, repository: params.target.repository),
                onCancel: closeSheet
            )
            ScrollView {
                VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                    if isReviewing && offeredVerdicts.count > 1 {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 8) { ForEach(offeredVerdicts) { v in GoatFilterChip(v.title, isSelected: effectiveVerdict == v) { if !isSubmitting { requestedVerdict = v } }.disabled(isSubmitting) } }
                        }
                    }
                    Text(isReviewing ? PRReviewRules.summaryHeading : GoatL10n.sourceTextInContext("noun", "Comment")).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                    PRCompletionTray(state: completions) { textBinding.wrappedValue = completions.apply($0, to: bodyText) }.disabled(isSubmitting)
                    PRMultilineEditorBox(text: textBinding, placeholder: isReviewing ? PRReviewRules.summaryPlaceholder(summaryRequired: summaryRequired) : GoatL10n.sourceText("Write a comment…"), isDisabled: isSubmitting)
                    if isReviewing && !draftState.comments.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(PRReviewRules.pendingCountLabel(draftState.comments.count)).font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
                            ForEach(draftState.comments) { comment in
                                let isOutdated = comment.headSHA != detail?.entry.headSha
                                PRPendingCommentRow(item: comment, isOutdated: isOutdated, isDisabled: isSubmitting) { openPending(comment, isOutdated: isOutdated) }
                            }
                        }
                    }
                    if isReviewing && isStale { Text(PRReviewRules.staleMessage).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color) }
                    if isReviewing && !permissions.canInlineComment && !draftState.comments.isEmpty {
                        Text(PRReviewRules.lineCommentsBlockedMessage(changeRequestSingular: permissions.changeRequestSingular)).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color)
                    }
                    if detail == nil && detailLoader.isLoading {
                        HStack(spacing: 8) {
                            ProgressView().tint(palette.primary.color)
                            Text(GoatL10n.sourceText("Loading pull request details…"))
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    } else if let detailLoadError = detailLoader.loadError, detail == nil {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(detailLoadError)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.danger.color)
                            GoatSecondaryButton(ForgeText.guideTryAgain.string()) {
                                Task { await detailLoader.load(target: params.target, client: coordinator.client) }
                            }
                        }
                    }
                    if let errorMessage, !errorMessage.isEmpty { Text(errorMessage).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color) }
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding).padding(.bottom, 16)
            }
        }
        .safeAreaInset(edge: .bottom) {
            GoatPrimaryButton(isSubmitting ? GoatL10n.sourceText("Submitting…") : (isReviewing ? PRReviewRules.submitTitle(verdict: effectiveVerdict, isBusy: false) : GoatL10n.sourceText("Post comment")), isFullWidth: true, isDisabled: !canSubmit || isSubmitting) { Task { await submit() } }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding).padding(.vertical, GoatTokens.Layout.sectionSpacing).background(palette.sheet.color)
        }
        .modifier(PRReviewSheetModifier(isDisabled: isSubmitting))
        .task { await detailLoader.load(target: params.target, client: coordinator.client) }
    }

    private func openPending(_ comment: PendingReviewComment, isOutdated: Bool) {
        closeSheet()
        if isOutdated {
            coordinator.updateDraft(for: params.target) { $0.replacingDraftID = comment.id }
            navigator?.navigate(.pullRequestFile(GoatPullRequestFileParams(target: params.target, path: comment.path, replacingDraftId: comment.id)))
        } else { navigator?.navigate(.pullRequestInlineComment(inlineParams(target: params.target, draft: comment))) }
    }

    private func submit() async {
        guard !isSubmitting, canSubmit else { return }
        isSubmitting = true; errorMessage = nil; defer { isSubmitting = false }
        let snapshot = draftState; let sheet = navigator?.topSheet
        do {
            if isReviewing, let verdict = effectiveVerdict, let headSha = detail?.entry.headSha {
                let comments = snapshot.comments.map { PRReviewSubmissionComment(path: $0.path, oldPath: $0.oldPath, position: $0.position, body: $0.body) }
                try await coordinator.client.submitPullRequestReview(target: params.target, submission: PRReviewSubmission(verdict: verdict, body: snapshot.summary, comments: comments, expectedHeadSHA: headSha))
                coordinator.updateDraft(for: params.target) { $0.pendingReviewDraft = PendingReviewDraft.clearSubmitted(current: $0.pendingReviewDraft, submitted: snapshot.pendingReviewDraft) }
            } else {
                try await coordinator.client.postPullRequestComment(target: params.target, body: snapshot.comment)
                coordinator.updateDraft(for: params.target) { if $0.comment == snapshot.comment { $0.comment = "" } }
            }
            coordinator.bumpRefresh(for: params.target); close(in: sheet)
        } catch { errorMessage = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: PRReviewRules.submitFailureFallback) }
    }

    private func closeSheet() { close(in: navigator?.topSheet) }

    private func close(in sheet: GoatPresentedLayer.ID?) {
        if let navigator { navigator.close(.pullRequestReview(params), in: sheet) } else { dismiss() }
    }
}

// MARK: - 2. Inline Comment Route Screen (`PullRequestInlineComment`)

public struct PullRequestInlineCommentRouteScreenView: View {
    @Environment(\.goatPalette) private var palette; @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    public let params: GoatPullRequestInlineCommentParams; public let coordinator: PullRequestCoordinatorStore

    @State private var detailLoader = PullRequestRouteDetailLoader()
    @State private var bodyText: String
    @State private var confirmDelete = false; @State private var asksToDiscard = false; @State private var completions = PullRequestCompletionState()

    public init(params: GoatPullRequestInlineCommentParams, coordinator: PullRequestCoordinatorStore) {
        self.params = params; self.coordinator = coordinator
        let existing = params.draftId.flatMap { id in coordinator.draft(for: params.target).comments.first(where: { $0.id == id }) }
        _bodyText = State(initialValue: existing?.body ?? "")
    }

    private var detail: PullRequestDetailRecord? { detailLoader.detail }

    private var position: ReviewPosition { reviewPosition(from: params) }
    private var isEditing: Bool { params.draftId.map { id in coordinator.draft(for: params.target).comments.contains(where: { $0.id == id }) } ?? false }
    private var isStale: Bool { guard let latest = detail?.entry.headSha, !latest.isEmpty else { return false }; return latest != params.headSha }
    private var hasUnsavedText: Bool {
        let saved = coordinator.draft(for: params.target).comments.first { $0.id == params.draftId }?.body
        return saved.map { $0 != bodyText } ?? !bodyText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    private var canSave: Bool { !bodyText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !isStale && (detail?.capabilities.reviewPermissions.canInlineComment ?? true) }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            PRSheetTitleHeader(
                title: PRReviewRules.inlineCommentTitle(isEditing: isEditing),
                subtitle: PRReviewRules.inlineCommentSubtitle(number: params.target.number, position: position),
                onCancel: { if hasUnsavedText { asksToDiscard = true } else { closeSheet() } }
            )
            ScrollView {
                VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(params.path).font(GoatTokens.Typography.mono).foregroundStyle(palette.foregroundMuted.color)
                        Text(params.code).font(GoatTokens.Typography.mono).foregroundStyle(palette.foreground.color).frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .padding(GoatTokens.Layout.cardPadding).frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.groupedCard.color).clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))

                    PRCompletionTray(state: completions) { bodyText = completions.apply($0, to: bodyText) }
                    PRMultilineEditorBox(text: $bodyText, placeholder: PRReviewRules.inlineCommentPlaceholder, isDisabled: false)
                        .onChange(of: bodyText) { _, next in completions.update(text: next, target: params.target, capabilities: detail?.capabilities, client: coordinator.client) }
                    Text(PRReviewRules.inlineCommentPrivacyNote).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                    if let detailLoadError = detailLoader.loadError, detail == nil {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(detailLoadError)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.danger.color)
                            GoatSecondaryButton(ForgeText.guideTryAgain.string()) {
                                Task { await detailLoader.load(target: params.target, client: coordinator.client) }
                            }
                        }
                    }
                    if isStale { Text(PRReviewRules.inlineCommentStaleMessage).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color) }
                    if isEditing { GoatSecondaryButton(PRReviewRules.deleteDraftTitle, isDestructive: true) { confirmDelete = true } }
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding).padding(.bottom, 16)
            }
        }
        .safeAreaInset(edge: .bottom) {
            GoatPrimaryButton(PRReviewRules.saveTitle(isBusy: false), isFullWidth: true, isDisabled: !canSave) { saveDraft() }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding).padding(.vertical, GoatTokens.Layout.sectionSpacing).background(palette.sheet.color)
        }
        .modifier(PRReviewSheetModifier(isDisabled: false))
        .goatKeepsUnsavedText(hasUnsavedText, asksToDiscard: $asksToDiscard, onDiscard: closeSheet)
        .confirmationDialog(PRReviewRules.deleteDraftConfirmTitle, isPresented: $confirmDelete, titleVisibility: .visible) {
            Button(PRReviewRules.deleteDraftConfirmAction, role: .destructive) { deleteDraft() }
            Button(PRReviewRules.cancelTitle, role: .cancel) {}
        } message: { Text(PRReviewRules.deleteDraftConfirmMessage) }
        .task { await detailLoader.load(target: params.target, client: coordinator.client) }
    }

    private func saveDraft() {
        guard canSave else { return }
        let id = params.draftId ?? UUID().uuidString
        let saved = PendingReviewComment(id: id, path: params.path, oldPath: params.oldPath, position: position, headSHA: params.headSha, code: params.code, body: bodyText)
        coordinator.updateDraft(for: params.target) { draft in
            if let idx = draft.comments.firstIndex(where: { $0.id == id }) { draft.comments[idx] = saved } else { draft.comments.append(saved) }
            if draft.replacingDraftID == id { draft.replacingDraftID = nil }
        }
        closeSheet()
    }

    private func deleteDraft() {
        guard let id = params.draftId else { return }
        coordinator.updateDraft(for: params.target) { $0.comments.removeAll { $0.id == id }; if $0.replacingDraftID == id { $0.replacingDraftID = nil } }
        closeSheet()
    }

    private func closeSheet() { if let navigator, !navigator.presentations.isEmpty { navigator.dismissPresentation() } else { dismiss() } }
}

// MARK: - 3. Discussion Content & Route Screen (`PullRequestDiscussion`)

/// Non-ScrollView discussion content for `ImageRenderer` headless snapshots.
public struct PullRequestDiscussionContentView: View {
    @Environment(\.goatPalette) private var palette
    public let thread: ReviewThread?; public let comments: [ReviewThreadComment]
    public let metadataByID: [String: PullRequestThreadCommentMeta]; public let canReact: Bool
    public let hasMoreReplies: Bool; public let isBusy: Bool; public let errorMessage: String?; public let noticeMessage: String?
    public let onViewFileDiff: (String) -> Void; public let onToggleReaction: (String, PullRequestReactionKind, Bool) -> Void
    public let onEditComment: (ReviewThreadComment) -> Void; public let onLoadMoreReplies: () -> Void

    public init(
        thread: ReviewThread?, comments: [ReviewThreadComment] = [],
        metadataByID: [String: PullRequestThreadCommentMeta] = [:], canReact: Bool = true,
        hasMoreReplies: Bool = false, isBusy: Bool = false, errorMessage: String? = nil, noticeMessage: String? = nil,
        onViewFileDiff: @escaping (String) -> Void = { _ in },
        onToggleReaction: @escaping (String, PullRequestReactionKind, Bool) -> Void = { _, _, _ in },
        onEditComment: @escaping (ReviewThreadComment) -> Void = { _ in }, onLoadMoreReplies: @escaping () -> Void = {}
    ) {
        self.thread = thread; self.comments = comments; self.metadataByID = metadataByID; self.canReact = canReact
        self.hasMoreReplies = hasMoreReplies; self.isBusy = isBusy; self.errorMessage = errorMessage; self.noticeMessage = noticeMessage
        self.onViewFileDiff = onViewFileDiff; self.onToggleReaction = onToggleReaction; self.onEditComment = onEditComment; self.onLoadMoreReplies = onLoadMoreReplies
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            if let thread {
                VStack(alignment: .leading, spacing: 8) {
                    if let location = ReviewDiscussionRules.locationLabel(thread) { Text(location).font(GoatTokens.Typography.mono).foregroundStyle(palette.foregroundMuted.color) }
                    Text(ReviewDiscussionRules.statusLabel(thread)).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                    if let path = thread.path, !path.isEmpty { GoatSecondaryButton(ForgeText.viewFileDiff.string(), systemImage: "doc.text") { onViewFileDiff(path) } }
                }
                .padding(.bottom, 4)

                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(comments.enumerated()), id: \.element.id) { index, comment in
                        if index > 0 { Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth) }
                        commentRow(comment)
                    }
                }
                if hasMoreReplies {
                    GoatSecondaryButton((isBusy ? ForgeText.loadingShort : .loadMoreReplies).string(), isFullWidth: true, isDisabled: isBusy) { onLoadMoreReplies() }
                }
            } else {
                Text(ReviewDiscussionRules.unavailable).font(GoatTokens.Typography.body).foregroundStyle(palette.foregroundMuted.color)
            }
            if let errorMessage, !errorMessage.isEmpty { Text(errorMessage).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color) }
            if let noticeMessage, !noticeMessage.isEmpty { Text(noticeMessage).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color) }
        }
        .padding(GoatTokens.Layout.screenHorizontalPadding).frame(maxWidth: .infinity, alignment: .leading)
    }

    private func commentRow(_ comment: ReviewThreadComment) -> some View {
        let meta = metadataByID[comment.id]
        let author = (comment.authorLogin?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? ReviewDiscussionRules.unknownAuthor
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                PullRequestAvatarView(login: author, avatarUrl: meta?.avatarUrl, size: 28)
                Text(author).font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color).frame(maxWidth: .infinity, alignment: .leading)
                Text(PullRequestTimeFormatting.relativeLabel(fromMs: comment.createdAtMs)).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
            }
            formattedCommentBody(comment.body, palette: palette)
            HStack(spacing: 8) {
                PullRequestReactionsBarView(reactions: meta?.reactions ?? [], canReact: canReact) { onToggleReaction(comment.id, $0, $1) }
                Spacer(minLength: 4)
                if meta?.canEdit == true {
                    Button(GoatL10n.string(.actionEdit, locale: GoatL10n.activeLocale)) { onEditComment(comment) }
                        .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).buttonStyle(.plain).goatMinTouchTarget()
                }
            }
        }
        .padding(.vertical, 10)
    }
}

public struct PullRequestDiscussionRouteScreenView: View {
    @Environment(\.goatPalette) private var palette; @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    public let params: GoatPullRequestDiscussionParams; public let coordinator: PullRequestCoordinatorStore

    @State private var detail: PullRequestDetailRecord?; @State private var threadRecord: PullRequestActivityThread?
    @State private var extraComments: [ReviewThreadComment] = []; @State private var extraMeta: [String: PullRequestThreadCommentMeta] = [:]
    @State private var nextCursor: String?; @State private var replyBody = ""
    @State private var isLoading = false; @State private var isBusy = false
    @State private var errorMessage: String?; @State private var noticeMessage: String?
    @State private var completions = PullRequestCompletionState()

    public init(params: GoatPullRequestDiscussionParams, coordinator: PullRequestCoordinatorStore) { self.params = params; self.coordinator = coordinator }

    private var permissions: PRReviewPermissions { detail?.capabilities.reviewPermissions ?? PRReviewPermissions(verdicts: [], canInlineComment: false, canReply: false, canResolve: false) }
    private var mergedComments: [ReviewThreadComment] {
        var byID: [String: ReviewThreadComment] = [:]
        for c in extraComments + (threadRecord?.thread.comments ?? []) { byID[c.id] = c }
        return byID.values.sorted { $0.createdAtMs == $1.createdAtMs ? $0.id < $1.id : $0.createdAtMs < $1.createdAtMs }
    }
    private var mergedMeta: [String: PullRequestThreadCommentMeta] { (threadRecord?.commentMetadataByID ?? [:]).merging(extraMeta) { _, rhs in rhs } }

    public var body: some View {
        ScrollView {
            if isLoading && threadRecord == nil {
                ProgressView().tint(palette.primary.color).padding(32).frame(maxWidth: .infinity)
            } else {
                PullRequestDiscussionContentView(
                    thread: threadRecord?.thread, comments: mergedComments, metadataByID: mergedMeta,
                    canReact: detail?.capabilities.canReact ?? false, hasMoreReplies: nextCursor != nil,
                    isBusy: isBusy, errorMessage: errorMessage, noticeMessage: noticeMessage,
                    onViewFileDiff: { navigator?.navigate(.pullRequestFile(GoatPullRequestFileParams(target: params.target, path: $0))) },
                    onToggleReaction: { id, kind, reacted in Task { await toggleReaction(commentID: id, kind: kind, reacted: reacted) } },
                    onEditComment: { comment in
                        navigator?.navigate(.pullRequestEdit(GoatPullRequestEditParams(
                            target: params.target, field: .comment, commentId: comment.id,
                            commentKind: PullRequestCommentKind.reviewComment.rawValue,
                            commentBody: comment.body, commentAuthor: comment.authorLogin, commentCanEdit: true
                        )))
                    },
                    onLoadMoreReplies: { Task { await loadMoreReplies() } }
                )
            }
        }
        .background(palette.screen.color.ignoresSafeArea())
        .safeAreaInset(edge: .bottom) { if permissions.canReply && threadRecord != nil { replyBar } }
        .navigationTitle(ReviewDiscussionRules.title)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .modifier(PRNavigationSubtitle(text: "#\(params.target.number)"))
        .toolbar {
            if permissions.canResolve, let thread = threadRecord?.thread {
                ToolbarItem(placement: .primaryAction) {
                    Button(ReviewDiscussionRules.resolveLabel(isResolved: thread.isResolved)) { Task { await toggleResolved() } }
                        .disabled(isBusy).foregroundStyle(palette.foreground.color)
                }
            }
        }
        .task { await loadDiscussion() }
        .onChange(of: coordinator.refreshNonce(for: params.target)) { _, _ in Task { await loadDiscussion() } }
    }

    private var replyBar: some View {
        VStack(alignment: .leading, spacing: 8) {
            PRCompletionTray(state: completions) { replyBody = completions.apply($0, to: replyBody) }.disabled(isBusy)
            HStack(alignment: .bottom, spacing: 8) {
                TextField(ReviewDiscussionRules.replyPlaceholder, text: $replyBody, axis: .vertical)
                    .lineLimit(1...5).font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color)
                    .textFieldStyle(.plain).disabled(isBusy)
                    .padding(.horizontal, 12).padding(.vertical, 10).frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.groupedCard.color).clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                    .onChange(of: replyBody) { _, next in completions.update(text: next, target: params.target, capabilities: detail?.capabilities, client: coordinator.client) }
                GoatPrimaryButton(ReviewDiscussionRules.replyTitle(isBusy: isBusy), isDisabled: isBusy || replyBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) {
                    Task { await postReply() }
                }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding).padding(.vertical, GoatTokens.Layout.sectionSpacing).background(palette.screen.color)
    }

    private func loadDiscussion() async {
        isLoading = true; errorMessage = nil; defer { isLoading = false }
        async let detailTask = coordinator.client.loadPullRequestDetailV2(target: params.target)
        async let activityTask = coordinator.client.loadPullRequestActivity(target: params.target)
        var detailError: (any Error)?
        do {
            detail = try await detailTask
        } catch is CancellationError {
            return
        } catch {
            detailError = error
        }
        do {
            let activity = try await activityTask
            threadRecord = activity.discussions.first { $0.id == params.discussionId }
            nextCursor = threadRecord?.nextCommentsCursor; extraComments = []; extraMeta = [:]
            if let detailError {
                errorMessage = ReviewAndDecisionsFormatting.actionErrorMessage(detailError, fallback: ReviewDiscussionRules.actionFailureFallback)
            }
        } catch is CancellationError {
            return
        } catch { errorMessage = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: ReviewDiscussionRules.actionFailureFallback) }
    }

    private func postReply() async {
        guard !isBusy, let thread = threadRecord?.thread else { return }
        let submitted = replyBody; guard !submitted.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        isBusy = true; errorMessage = nil; noticeMessage = nil; defer { isBusy = false }
        do {
            extraComments.append(try await coordinator.client.replyToPullRequestThread(target: params.target, threadID: thread.id, body: submitted))
            if replyBody == submitted { replyBody = ""; completions.clear() }
            noticeMessage = ReviewDiscussionRules.replyPosted; coordinator.bumpRefresh(for: params.target)
        } catch { errorMessage = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: ReviewDiscussionRules.actionFailureFallback) }
    }

    private func toggleResolved() async {
        guard !isBusy, let record = threadRecord else { return }
        isBusy = true; errorMessage = nil; noticeMessage = nil; defer { isBusy = false }
        do {
            let updated = try await coordinator.client.setPullRequestThreadResolution(target: params.target, threadID: record.id, resolved: !record.thread.isResolved)
            let merged = Self.mergeResolvedThread(existing: record.thread, updated: updated)
            threadRecord = PullRequestActivityThread(id: record.id, thread: merged, starter: record.starter, createdAtMs: record.createdAtMs, nextCommentsCursor: nextCursor, commentMetadataByID: record.commentMetadataByID)
            coordinator.bumpRefresh(for: params.target)
        } catch { errorMessage = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: ReviewDiscussionRules.actionFailureFallback) }
    }

    /// Merges a thread-resolution mutation response into the currently displayed `ReviewThread`
    /// so sparse/empty host responses never wipe open comments or file location (`P1-21`).
    static func mergeResolvedThread(existing: ReviewThread, updated: ReviewThread) -> ReviewThread {
        let preservedComments = updated.comments.isEmpty && !existing.comments.isEmpty ? existing.comments : updated.comments
        let preservedCount = max(updated.commentCount ?? 0, max(existing.commentCount ?? 0, preservedComments.count))
        return ReviewThread(
            id: updated.id.isEmpty ? existing.id : updated.id,
            path: updated.path ?? existing.path,
            line: updated.line ?? existing.line,
            side: updated.path != nil ? updated.side : existing.side,
            isResolved: updated.isResolved,
            isOutdated: updated.isOutdated || existing.isOutdated,
            comments: preservedComments,
            commentCount: preservedCount
        )
    }

    private func loadMoreReplies() async {
        guard !isBusy, let record = threadRecord, let cursor = nextCursor else { return }
        isBusy = true; errorMessage = nil; defer { isBusy = false }
        do {
            let page = try await coordinator.client.loadPullRequestThreadComments(target: params.target, threadID: record.id, cursor: cursor)
            extraComments.append(contentsOf: page.comments); extraMeta.merge(page.metadataByID) { _, rhs in rhs }; nextCursor = page.nextCursor
        } catch { errorMessage = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: ReviewDiscussionRules.actionFailureFallback) }
    }

    private func toggleReaction(commentID: String, kind: PullRequestReactionKind, reacted: Bool) async {
        do { try await coordinator.client.setPullRequestReaction(target: params.target, subjectID: commentID, content: kind, reacted: reacted); await loadDiscussion() }
        catch { errorMessage = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: ReviewDiscussionRules.actionFailureFallback) }
    }
}
