import Foundation
import Observation

// Wave 12E-iOS view models. PRInlineReviewViewModel ports the RN PR diff, inline comment, discussion and submit
// review screens (origin/goat2 apps/mobile/src/features/pull-requests/{PullRequestRouteScreen,
// PullRequestInlineCommentScreen,PullRequestDiscussionScreen,PullRequestReviewSheet}.tsx). DecisionHistoryViewModel
// ports apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx.

public enum PRInlineReviewLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded
    case failed(String)
}

public struct ReviewSelectedLine: Sendable, Equatable, Hashable {
    public let path: String
    public let lineIndex: Int

    public init(path: String, lineIndex: Int) {
        self.path = path
        self.lineIndex = lineIndex
    }
}

/// The open inline comment editor (RN 'PullRequestInlineCommentScreen' params plus its body).
public struct ReviewInlineCommentComposer: Sendable, Equatable {
    public let commentID: String
    public let path: String
    public let oldPath: String?
    public let position: ReviewPosition
    public let headSHA: String
    public let code: String
    public let isEditing: Bool
    public var body: String

    public init(commentID: String, path: String, oldPath: String?, position: ReviewPosition, headSHA: String, code: String, isEditing: Bool, body: String) {
        self.commentID = commentID
        self.path = path
        self.oldPath = oldPath
        self.position = position
        self.headSHA = headSHA
        self.code = code
        self.isEditing = isEditing
        self.body = body
    }
}

@Observable
@MainActor
public final class PRInlineReviewViewModel {
    public let prID: String
    public let service: any PRInlineReviewService
    public private(set) var loadState: PRInlineReviewLoadState = .idle
    public private(set) var context: PRInlineReviewContext?
    public private(set) var selectedFilePath: String?
    public private(set) var selectedLine: ReviewSelectedLine?
    public private(set) var draft: PendingReviewDraft
    public private(set) var requestedVerdict: ReviewVerdict = .comment
    /// The outdated draft the next line comment moves (RN 'replacingDraftId', PullRequestRouteScreen.tsx:894-898).
    public private(set) var replacingDraftID: String?
    public private(set) var composer: ReviewInlineCommentComposer?
    public var isSubmitSheetPresented = false
    public private(set) var isSubmitting = false
    public private(set) var submitError: String?
    public private(set) var openDiscussionID: String?
    public var replyBody: String = ""
    public private(set) var isDiscussionBusy = false
    public private(set) var discussionError: String?
    public private(set) var discussionNotice: String?
    public private(set) var lastCopiedLine: String?
    /// A refresh that failed while a loaded diff stays on screen (RN keeps rows and shows the read error).
    public private(set) var refreshError: String?
    private let makeID: @Sendable () -> String
    private var loadGeneration: UInt64 = 0

    public init(
        prID: String,
        service: any PRInlineReviewService,
        draft: PendingReviewDraft = PendingReviewDraft(),
        makeID: @escaping @Sendable () -> String = { UUID().uuidString }
    ) {
        self.prID = prID
        self.service = service
        self.draft = draft
        self.makeID = makeID
    }

    // MARK: Derived state

    public var files: [DiffFileDetail] { context?.files ?? [] }

    public var selectedFile: DiffFileDetail? {
        guard let selectedFilePath else { return nil }
        return files.first { $0.summary.path == selectedFilePath }
    }

    /// Every hunk line of a file in order; hunk headers are not lines, so line indexes count these rows only.
    public func lines(for path: String) -> [DiffLineItem] {
        files.first { $0.summary.path == path }?.hunks.flatMap(\.lines) ?? []
    }

    public var headSHA: String? { context?.headSHA }
    public var permissions: PRReviewPermissions { context?.permissions ?? PRReviewPermissions(verdicts: [], canInlineComment: false, canReply: false, canResolve: false) }
    public var offeredVerdicts: [ReviewVerdict] { PRReviewRules.offeredVerdicts(permissions) }
    public var effectiveVerdict: ReviewVerdict? { PRReviewRules.effectiveVerdict(requested: requestedVerdict, permissions: permissions) }
    public var summaryRequired: Bool { PRReviewRules.summaryRequired(effectiveVerdict, permissions: permissions) }
    public var isStale: Bool { PRReviewRules.isStale(draft, headSHA: headSHA) }

    public var canSubmit: Bool {
        loadState == .loaded
            && PRReviewRules.canSubmit(draft: draft, verdict: effectiveVerdict, headSHA: headSHA, permissions: permissions)
    }

    /// RN 'canCommentOnDiff' (PullRequestRouteScreen.tsx:859-866): the permission and a loaded diff with a head.
    public var canCommentOnDiff: Bool {
        loadState == .loaded && permissions.canInlineComment && !(headSHA ?? "").isEmpty
    }

    public var lineCommentLabel: String {
        PRReviewRules.lineCommentLabel(isReplacingDraft: replacingDraftID != nil)
    }

    public var submitEntryTitle: String? {
        guard loadState == .loaded else { return nil }
        return PRReviewRules.submitEntryTitle(pendingCount: draft.comments.count, permissions: permissions)
    }

    public var openDiscussion: ReviewThread? {
        guard let openDiscussionID else { return nil }
        return context?.threads.first { $0.id == openDiscussionID }
    }

    public func annotations(for path: String) -> (fileLevel: [ReviewInlineAnnotation], byLineIndex: [Int: [ReviewInlineAnnotation]]) {
        guard let context else { return ([], [:]) }
        return ReviewAnnotationLayout.annotations(
            path: path,
            lines: lines(for: path),
            threads: context.threads,
            drafts: draft.comments,
            headSHA: context.headSHA
        )
    }

    // MARK: Loading and selection

    /// First load shows the loading state; a pull-to-refresh keeps the loaded diff on screen until the answer
    /// arrives (RN 'refreshing' over the native diff, PullRequestRouteScreen.tsx:1210-1214).
    public func load() async {
        loadGeneration &+= 1
        let generation = loadGeneration
        let isRefresh = context != nil && loadState == .loaded
        if !isRefresh { loadState = .loading }
        do {
            let next = try await service.loadReviewContext(prID: prID)
            guard generation == loadGeneration else { return }
            refreshError = nil
            context = next
            if selectedFilePath == nil || !next.files.contains(where: { $0.summary.path == selectedFilePath }) {
                selectedFilePath = next.files.first?.summary.path
                selectedLine = nil
            }
            loadState = .loaded
        } catch {
            guard generation == loadGeneration else { return }
            // RN 'PullRequestReadStatus' shows the error itself as the detail (PullRequestPresentation.tsx:26-31).
            let message = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: "")
            if isRefresh {
                refreshError = message
            } else {
                context = nil
                loadState = .failed(message)
            }
        }
    }

    public func selectFile(_ path: String) {
        guard files.contains(where: { $0.summary.path == path }) else { return }
        selectedFilePath = path
        selectedLine = nil
    }

    /// RN 'onPressLine' (PullRequestRouteScreen.tsx:1225-1230): a tap selects the row and comments on it.
    public func tapLine(path: String, lineIndex: Int) {
        guard select(path: path, lineIndex: lineIndex) else { return }
        commentOnSelectedLine()
    }

    /// A long press only selects the row; the line actions then offer the comment and the copy.
    public func longPressLine(path: String, lineIndex: Int) {
        _ = select(path: path, lineIndex: lineIndex)
    }

    private func select(path: String, lineIndex: Int) -> Bool {
        guard lines(for: path).indices.contains(lineIndex) else { return false }
        selectedFilePath = path
        selectedLine = ReviewSelectedLine(path: path, lineIndex: lineIndex)
        return true
    }

    /// RN 'commentOnLine' (PullRequestRouteScreen.tsx:899-917).
    public func commentOnSelectedLine() {
        guard canCommentOnDiff, let selectedLine, let context else { return }
        let fileLines = lines(for: selectedLine.path)
        guard fileLines.indices.contains(selectedLine.lineIndex) else { return }
        let row = fileLines[selectedLine.lineIndex]
        guard let position = ReviewPosition.from(line: row) else { return }
        let oldPath = files.first { $0.summary.path == selectedLine.path }?.summary.oldPath
        let replacing = replacingDraftID.flatMap { id in draft.comments.first { $0.id == id } }
        composer = ReviewInlineCommentComposer(
            commentID: replacing?.id ?? makeID(),
            path: selectedLine.path,
            oldPath: oldPath,
            position: position,
            headSHA: context.headSHA,
            code: row.content,
            isEditing: replacing != nil,
            body: replacing?.body ?? ""
        )
    }

    public func copySelectedLine() -> String? {
        guard let selectedLine else { return nil }
        let fileLines = lines(for: selectedLine.path)
        guard fileLines.indices.contains(selectedLine.lineIndex) else { return nil }
        lastCopiedLine = fileLines[selectedLine.lineIndex].content
        return lastCopiedLine
    }

    /// RN 'onToggleComment' (PullRequestRouteScreen.tsx:1255-1272): a draft opens its editor, a discussion opens.
    public func openAnnotation(_ annotation: ReviewInlineAnnotation) {
        switch annotation {
        case .draft(let pending):
            openEditor(for: pending)
        case .discussion(let thread):
            openDiscussion(id: thread.id)
        }
    }

    private func openEditor(for pending: PendingReviewComment) {
        guard let saved = draft.comments.first(where: { $0.id == pending.id }) else { return }
        composer = ReviewInlineCommentComposer(
            commentID: saved.id,
            path: saved.path,
            oldPath: saved.oldPath,
            position: saved.position,
            headSHA: saved.headSHA,
            code: saved.code,
            isEditing: true,
            body: saved.body
        )
    }

    // MARK: Inline comment editor

    public func updateComposerBody(_ body: String) {
        composer?.body = body
    }

    /// RN save guards (PullRequestInlineCommentScreen.tsx:56-66, 85-93).
    public var canSaveComment: Bool {
        guard let composer, loadState == .loaded, let headSHA else { return false }
        return !composer.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && composer.headSHA == headSHA
            && permissions.canInlineComment
    }

    /// Saves the draft in place of any comment with the same id (PullRequestInlineCommentScreen.tsx:67-81).
    public func saveComment() -> Bool {
        guard canSaveComment, let composer else { return false }
        let saved = PendingReviewComment(
            id: composer.commentID,
            path: composer.path,
            oldPath: composer.oldPath,
            position: composer.position,
            headSHA: composer.headSHA,
            code: composer.code,
            body: composer.body
        )
        if let index = draft.comments.firstIndex(where: { $0.id == saved.id }) {
            draft.comments[index] = saved
        } else {
            draft.comments.append(saved)
        }
        if replacingDraftID == saved.id { replacingDraftID = nil }
        self.composer = nil
        return true
    }

    /// RN 'Delete draft' after its confirmation (PullRequestInlineCommentScreen.tsx:150-172).
    public func deleteComposerDraft() {
        guard let composer, composer.isEditing else { return }
        draft.comments.removeAll { $0.id == composer.commentID }
        if replacingDraftID == composer.commentID { replacingDraftID = nil }
        self.composer = nil
    }

    public func cancelComposer() {
        composer = nil
    }

    // MARK: Submit review

    public func setSummary(_ summary: String) {
        guard !isSubmitting else { return }
        draft.summary = summary
    }

    /// RN verdict control ignores a change while submitting (PullRequestReviewSheet.tsx:172-178).
    public func selectVerdict(_ verdict: ReviewVerdict) {
        guard !isSubmitting else { return }
        requestedVerdict = verdict
    }

    public func presentSubmitSheet() {
        guard submitEntryTitle != nil else { return }
        submitError = nil
        isSubmitSheetPresented = true
    }

    /// RN pending row tap (PullRequestReviewSheet.tsx:216-237): an outdated draft goes back to the diff to pick
    /// its current line, a current one opens its editor.
    public func openPendingComment(id: String) {
        guard !isSubmitting, let pending = draft.comments.first(where: { $0.id == id }) else { return }
        if pending.headSHA != headSHA {
            isSubmitSheetPresented = false
            replacingDraftID = pending.id
            if files.contains(where: { $0.summary.path == pending.path }) {
                selectedFilePath = pending.path
            }
            selectedLine = nil
        } else {
            isSubmitSheetPresented = false
            openEditor(for: pending)
        }
    }

    /// RN 'useActionSubmission' + 'perform' (PullRequestReviewSheet.tsx:25-55, 118-144). One submission at a time:
    /// a second call while one is sending returns false without reaching the provider.
    public func submitReview() async -> Bool {
        guard !isSubmitting else { return false }
        isSubmitting = true
        submitError = nil
        defer { isSubmitting = false }
        guard canSubmit, let verdict = effectiveVerdict, let headSHA else {
            submitError = PRReviewRules.notSubmittableMessage
            return false
        }
        let submitted = draft
        let submission = PRReviewSubmission(
            verdict: verdict,
            body: submitted.summary,
            comments: submitted.comments.map {
                PRReviewSubmissionComment(path: $0.path, oldPath: $0.oldPath, position: $0.position, body: $0.body)
            },
            expectedHeadSHA: headSHA
        )
        do {
            try await service.submitReview(prID: prID, submission: submission)
        } catch {
            submitError = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: PRReviewRules.submitFailureFallback)
            return false
        }
        draft = PendingReviewDraft.clearSubmitted(current: draft, submitted: submitted)
        isSubmitSheetPresented = false
        // RN refreshes the detail and activity before leaving the sheet (PullRequestReviewSheet.tsx:36-39).
        await load()
        return true
    }

    // MARK: Discussion

    public func openDiscussion(id: String) {
        openDiscussionID = id
        replyBody = ""
        discussionError = nil
        discussionNotice = nil
    }

    public func closeDiscussion() {
        openDiscussionID = nil
        discussionError = nil
        discussionNotice = nil
    }

    /// RN 'post' (PullRequestDiscussionScreen.tsx:116-132): body cleared only when it is still the posted text.
    public func postReply() async -> Bool {
        guard !isDiscussionBusy, let thread = openDiscussion, permissions.canReply else { return false }
        let submitted = replyBody
        guard !submitted.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        beginDiscussionOperation()
        defer { isDiscussionBusy = false }
        // The answer belongs to this thread even if another discussion is open when it arrives.
        let threadID = thread.id
        do {
            let comment = try await service.replyToThread(prID: prID, threadID: threadID, body: submitted)
            updateThread(id: threadID) { $0.comments.append(comment) }
            if openDiscussionID == threadID {
                if replyBody == submitted { replyBody = "" }
                discussionNotice = ReviewDiscussionRules.replyPosted
            }
            return true
        } catch {
            if openDiscussionID == threadID {
                discussionError = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: ReviewDiscussionRules.actionFailureFallback)
            }
            return false
        }
    }

    /// RN 'toggleResolved' (PullRequestDiscussionScreen.tsx:133-142), sharing the reply's in-flight flag.
    public func toggleResolved() async -> Bool {
        guard !isDiscussionBusy, let thread = openDiscussion, permissions.canResolve else { return false }
        beginDiscussionOperation()
        defer { isDiscussionBusy = false }
        let threadID = thread.id
        do {
            let updated = try await service.setThreadResolved(prID: prID, threadID: threadID, resolved: !thread.isResolved)
            updateThread(id: threadID) { $0.isResolved = updated.isResolved }
            return true
        } catch {
            if openDiscussionID == threadID {
                discussionError = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: ReviewDiscussionRules.actionFailureFallback)
            }
            return false
        }
    }

    private func beginDiscussionOperation() {
        isDiscussionBusy = true
        discussionError = nil
        discussionNotice = nil
    }

    private func updateThread(id: String, _ change: (inout ReviewThread) -> Void) {
        guard var current = context, let index = current.threads.firstIndex(where: { $0.id == id }) else { return }
        change(&current.threads[index])
        context = current
    }
}

// MARK: - Decision history

public struct DecisionHistorySectionState: Sendable, Equatable {
    public var page: DecisionHistoryPage?
    public var errorMessage: String?
    public var isPending: Bool

    public init(page: DecisionHistoryPage? = nil, errorMessage: String? = nil, isPending: Bool = false) {
        self.page = page
        self.errorMessage = errorMessage
        self.isPending = isPending
    }
}

public enum DecisionHistoryScreenState: Sendable, Equatable {
    case loadingTargets
    case unpaired
    case disconnected
    case environments([DecisionHistoryEnvironment])
}

@Observable
@MainActor
public final class DecisionHistoryViewModel {
    private struct CacheKey: Hashable {
        let environmentID: String
        let includeClosed: Bool
    }

    private static let maxConcurrentHostLoads = 4
    private static let cacheTTLSeconds: TimeInterval = 30.0

    public let service: any DecisionHistoryService
    public private(set) var targets: DecisionHistoryTargets?
    public private(set) var includeClosed = false
    public private(set) var sections: [String: DecisionHistorySectionState] = [:]
    @ObservationIgnored private var generations: [String: UInt64] = [:]
    @ObservationIgnored private var pageCache: [CacheKey: (fetchedAt: Date, page: DecisionHistoryPage)] = [:]

    public init(service: any DecisionHistoryService) {
        self.service = service
    }

    /// RN top-level branches (SettingsDecisionInboxRouteScreen.tsx:80-118).
    public var screenState: DecisionHistoryScreenState {
        guard let targets else { return .loadingTargets }
        if targets.environments.isEmpty {
            return targets.hasPairedMachines ? .disconnected : .unpaired
        }
        return .environments(targets.environments)
    }

    public func section(for environmentID: String) -> DecisionHistorySectionState {
        guard var section = sections[environmentID] else { return DecisionHistorySectionState(isPending: true) }
        if section.errorMessage == DecisionHistoryRules.storedLoadError { section.errorMessage = DecisionHistoryRules.loadErrorFallback }
        return section
    }

    public func load() async {
        let next = await service.loadTargets()
        targets = next
        await loadAll(environments: next.environments, forceRefresh: false)
    }

    /// RN 'Refresh' refetches the same query and keeps its last data until the answer arrives.
    public func refresh(environmentID: String) async {
        guard targets?.environments.contains(where: { $0.id == environmentID }) == true else { return }
        await fetch(environmentID: environmentID, includeClosed: includeClosed, forceRefresh: true)
    }

    /// RN toggle (SettingsDecisionInboxRouteScreen.tsx:107-110). Reuses fresh cached pages when
    /// toggling back within TTL, avoiding redundant 21-host storms.
    public func toggleIncludeClosed() async {
        includeClosed.toggle()
        let environments = targets?.environments ?? []
        let now = Date()
        for environment in environments {
            let key = CacheKey(environmentID: environment.id, includeClosed: includeClosed)
            if let hit = pageCache[key], now.timeIntervalSince(hit.fetchedAt) < Self.cacheTTLSeconds {
                sections[environment.id] = DecisionHistorySectionState(page: hit.page, errorMessage: nil, isPending: false)
            } else {
                sections[environment.id] = DecisionHistorySectionState(isPending: true)
            }
        }
        await loadAll(environments: environments, forceRefresh: false)
    }

    private func loadAll(environments: [DecisionHistoryEnvironment], forceRefresh: Bool) async {
        let includeClosed = includeClosed
        guard !environments.isEmpty else { return }
        await withTaskGroup(of: Void.self) { group in
            var nextIdx = 0
            func enqueue() {
                guard nextIdx < environments.count else { return }
                let environment = environments[nextIdx]
                nextIdx += 1
                group.addTask { await self.fetch(environmentID: environment.id, includeClosed: includeClosed, forceRefresh: forceRefresh) }
            }
            for _ in 0..<min(Self.maxConcurrentHostLoads, environments.count) { enqueue() }
            for await _ in group {
                enqueue()
            }
        }
    }

    private func fetch(environmentID: String, includeClosed: Bool, forceRefresh: Bool) async {
        let key = CacheKey(environmentID: environmentID, includeClosed: includeClosed)
        if !forceRefresh,
           let hit = pageCache[key],
           Date().timeIntervalSince(hit.fetchedAt) < Self.cacheTTLSeconds {
            generations[environmentID] = (generations[environmentID] ?? 0) &+ 1
            sections[environmentID] = DecisionHistorySectionState(page: hit.page, errorMessage: nil, isPending: false)
            return
        }
        let generation = (generations[environmentID] ?? 0) &+ 1
        generations[environmentID] = generation
        var state = sections[environmentID] ?? DecisionHistorySectionState()
        state.isPending = true
        sections[environmentID] = state
        do {
            let page = try await service.loadDecisions(
                environmentID: environmentID,
                includeClosed: includeClosed,
                limit: DecisionHistoryRules.pageLimit
            )
            guard generations[environmentID] == generation else { return }
            pageCache[key] = (fetchedAt: Date(), page: page)
            sections[environmentID] = DecisionHistorySectionState(page: page, errorMessage: nil, isPending: false)
        } catch {
            guard generations[environmentID] == generation else { return }
            var failed = sections[environmentID] ?? DecisionHistorySectionState()
            failed.errorMessage = ReviewAndDecisionsFormatting.settingsErrorMessage(
                raw: PullRequestErrorText.shown((error as? any LocalizedError)?.errorDescription ?? "", of: error),
                fallback: DecisionHistoryRules.storedLoadError
            )
            failed.isPending = false
            sections[environmentID] = failed
        }
    }
}
