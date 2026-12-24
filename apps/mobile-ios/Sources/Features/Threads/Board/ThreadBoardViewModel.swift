import Foundation
import Observation

/// `@Observable` ViewModel for the multi-agent Thread Board surface.
///
/// Mirrors RN `useMobileBoard.ts`, `boardPresentation.ts`, and `boardSteerDraft.ts`:
/// - Monotonic generation tokens + structured cancellation prevent stale loads, delayed posts,
///   and delayed resolutions from crossing thread/board boundaries or erasing newer drafts.
/// - Per-recipient typed idempotency keys (`ThreadBoardPostAttemptKey`, including `replyToSeq`)
///   preserve the same `clientRequestId` across unchanged retries without colliding on edits.
/// - Maintains O(1) post indexes (`postIndexByID`, `postBySeq`, `filteredIndexByID`) and cached
///   derived projections with member/post windowing so 300-member / 1,000-post boards load and
///   process live updates without O(N^2) scans, repeated sorts, or eager layout bursts.
@Observable
@MainActor
public final class ThreadBoardViewModel {
    public static let defaultVisibleOutcomeLimit = 3
    public static let defaultVisibleMemberLimit = 8
    public static let memberPageSize = 32
    public static let defaultVisiblePostLimit = 50
    public static let postPageSize = 50
    public static let defaultComposerRecipientLimit = 24
    public static let composerRecipientPageSize = 24

    private let service: any ThreadBoardServiceProtocol
    private let idGenerator: @Sendable () -> String

    public private(set) var threadID: String
    public internal(set) var loadState: ThreadBoardLoadState = .idle

    public var selectedFilter: ThreadBoardFilter = .all {
        didSet {
            guard !isRebuildingProjections, selectedFilter != oldValue else { return }
            visiblePostLimit = Self.defaultVisiblePostLimit
            rebuildFilteredPostsProjection()
        }
    }

    public var selectedChannel: String = "all" {
        didSet {
            guard !isRebuildingProjections, selectedChannel != oldValue else { return }
            visiblePostLimit = Self.defaultVisiblePostLimit
            rebuildChannelAndFilterProjections()
        }
    }

    public var draft: ThreadBoardPostDraft = ThreadBoardPostDraft() {
        didSet {
            guard !isRebuildingProjections, draft.targetMemberID != oldValue.targetMemberID else { return }
            rebuildComposerRecipientsProjection()
        }
    }

    public private(set) var isPosting: Bool = false
    public private(set) var resolvingPostIDs: Set<String> = []
    public private(set) var actionErrorMessage: String?
    public private(set) var isClearingStaleAttention: Bool = false
    public var isStaleAttentionExpanded: Bool = false
    public private(set) var highlightedSeq: Int?
    public private(set) var jumpNonce: UInt64 = 0
    public private(set) var lastMarkedReadSeq: Int = 0
    /// Manage live work, when the board's service can reach the member threads.
    public let liveWork: ThreadBoardLiveWorkModel?
    private var hasPlanAccess = false

    public var isOutcomesExpanded: Bool = false {
        didSet {
            guard !isRebuildingProjections, isOutcomesExpanded != oldValue else { return }
            rebuildOutcomeProjection()
        }
    }

    public private(set) var visibleMemberLimit: Int = ThreadBoardViewModel.defaultVisibleMemberLimit
    public private(set) var visiblePostLimit: Int = ThreadBoardViewModel.defaultVisiblePostLimit
    public private(set) var composerRecipientLimit: Int = ThreadBoardViewModel.defaultComposerRecipientLimit

    // MARK: - Cached Derived Projections

    /// Active members prioritized by operational urgency (`needsYou`, `working`, then remaining active).
    public internal(set) var activeMembers: [ThreadBoardMember] = []
    /// Windowed subset of `activeMembers` rendered in the overview card.
    public internal(set) var visibleMembers: [ThreadBoardMember] = []
    /// Windowed subset of `activeMembers` rendered in the composer recipient strip (always includes active selection).
    public internal(set) var visibleComposerRecipients: [ThreadBoardMember] = []
    /// Outcomes currently visible in the overview card.
    public internal(set) var visibleOutcomes: [ThreadBoardOutcome] = []
    /// Channel filter tabs (`all`, `main`, plus extra channels when present).
    public internal(set) var channelTabs: [String] = []
    /// Unresolved urgent escalations, ordered newest-first so critical blockers stay prominent.
    public internal(set) var urgentEscalations: [ThreadBoardPost] = []
    /// Actionable attention items (excluding stale departed/finished non-urgent asks).
    public internal(set) var actionableAttentionCount: Int = 0
    /// Open items whose authors finished or left. Clear all resolves these.
    public internal(set) var staleAttention: [ThreadBoardPost] = []
    /// Board posts matching the active channel and filter chip, ordered by ascending sequence.
    public internal(set) var filteredPosts: [ThreadBoardPost] = []
    /// Latest paginated window of `filteredPosts` rendered inside the activity `LazyVStack`.
    public internal(set) var visiblePosts: [ThreadBoardPost] = []

    @ObservationIgnored var sortedPosts: [ThreadBoardPost] = []
    @ObservationIgnored var postIndexByID: [String: Int] = [:]
    @ObservationIgnored var postBySeq: [Int: ThreadBoardPost] = [:]
    @ObservationIgnored var filteredIndexByID: [String: Int] = [:]
    @ObservationIgnored var activeMemberByID: [String: ThreadBoardMember] = [:]
    @ObservationIgnored var cachedFilterCounts: [ThreadBoardFilter: Int] = [
        .all: 0, .urgent: 0, .unresolved: 0, .resolved: 0,
    ]
    @ObservationIgnored var isRebuildingProjections: Bool = false
    @ObservationIgnored var lastLoadedSnapshot: ThreadBoardSnapshot?

    @ObservationIgnored private var loadGeneration: UInt64 = 0
    @ObservationIgnored private var scopeGeneration: UInt64 = 0
    @ObservationIgnored private var activeBoardID: String?
    @ObservationIgnored private var activeLoadTask: Task<Void, Never>?
    @ObservationIgnored private var liveUpdatesTask: Task<Void, Never>?
    @ObservationIgnored private var pendingAttemptsByRecipient: [String: (key: ThreadBoardPostAttemptKey, clientRequestID: String)] = [:]

    public init(
        threadID: String,
        service: any ThreadBoardServiceProtocol,
        idGenerator: @escaping @Sendable () -> String = { UUID().uuidString.lowercased() }
    ) {
        self.threadID = threadID
        self.service = service
        self.idGenerator = idGenerator
        self.liveWork = (service as? any ThreadBoardLiveWorkControlling).map { ThreadBoardLiveWorkModel(service: $0) }
    }

    deinit {
        activeLoadTask?.cancel()
        liveUpdatesTask?.cancel()
    }

    // MARK: - Derived Convenience Properties

    public var snapshot: ThreadBoardSnapshot? {
        if case .loaded(let snapshot) = loadState {
            return snapshot
        }
        return nil
    }

    public var hiddenMemberCount: Int {
        max(0, activeMembers.count - visibleMembers.count)
    }

    public var hasMoreMembers: Bool {
        hiddenMemberCount > 0
    }

    public var isMembersExpanded: Bool {
        visibleMemberLimit > Self.defaultVisibleMemberLimit
            && activeMembers.count > Self.defaultVisibleMemberLimit
    }

    public var hiddenComposerRecipientCount: Int {
        max(0, activeMembers.count - visibleComposerRecipients.count)
    }

    public var hiddenEarlierPostCount: Int {
        max(0, filteredPosts.count - visiblePosts.count)
    }

    public var hasEarlierPosts: Bool {
        hiddenEarlierPostCount > 0
    }

    /// O(1) lookup of post count per filter chip for the active `selectedChannel`.
    public func count(for filter: ThreadBoardFilter) -> Int {
        cachedFilterCounts[filter] ?? 0
    }

    public var canSubmitDraft: Bool {
        guard let snapshot, !snapshot.isReadOnly, !isPosting else { return false }
        return !draft.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    // MARK: - Pagination & Disclosure Controls

    public func loadMoreMembers() {
        guard hasMoreMembers else { return }
        visibleMemberLimit = min(activeMembers.count, visibleMemberLimit + Self.memberPageSize)
        rebuildVisibleMembersProjection()
    }

    public func showAllMembers() {
        let target = max(Self.defaultVisibleMemberLimit, activeMembers.count)
        guard visibleMemberLimit != target else { return }
        visibleMemberLimit = target
        rebuildVisibleMembersProjection()
    }

    public func collapseMembers() {
        guard visibleMemberLimit != Self.defaultVisibleMemberLimit else { return }
        visibleMemberLimit = Self.defaultVisibleMemberLimit
        rebuildVisibleMembersProjection()
    }

    public func loadMoreComposerRecipients() {
        guard hiddenComposerRecipientCount > 0 else { return }
        composerRecipientLimit = min(activeMembers.count, composerRecipientLimit + Self.composerRecipientPageSize)
        rebuildComposerRecipientsProjection()
    }

    public func loadEarlierPosts() {
        guard hasEarlierPosts else { return }
        visiblePostLimit = min(filteredPosts.count, visiblePostLimit + Self.postPageSize)
        rebuildVisiblePostsSlice()
    }

    // MARK: - Loading & Stale-Load Cancellation

    /// Loads the board for `threadID`, cancelling any earlier in-flight load and discarding stale
    /// completions whose generation or thread identity no longer matches.
    public func load() async {
        guard !Task.isCancelled else { return }
        let targetThreadID = threadID
        let targetScope = scopeGeneration
        let previousSnapshot: ThreadBoardSnapshot? = {
            if let current = snapshot, current.threadID == targetThreadID {
                return current
            }
            if let last = lastLoadedSnapshot, last.threadID == targetThreadID {
                return last
            }
            return nil
        }()

        activeLoadTask?.cancel()
        loadGeneration &+= 1
        let generation = loadGeneration
        loadState = .loading
        actionErrorMessage = nil

        let task = Task { [weak self, service] in
            defer {
                if let self, self.loadGeneration == generation {
                    self.activeLoadTask = nil
                }
            }
            do {
                try Task.checkCancellation()
                let loaded = try await service.fetchBoard(threadID: targetThreadID)
                guard let self else { return }
                guard !Task.isCancelled,
                      self.loadGeneration == generation,
                      self.scopeGeneration == targetScope,
                      self.threadID == targetThreadID
                else {
                    if self.loadGeneration == generation && self.scopeGeneration == targetScope {
                        self.restorePreviousOrIdle(previousSnapshot)
                    }
                    return
                }
                self.activeBoardID = loaded.boardID
                self.commitFullSnapshot(loaded)
                self.startLiveUpdates(for: loaded.boardID, scope: targetScope)
                guard !Task.isCancelled,
                      self.loadGeneration == generation,
                      self.scopeGeneration == targetScope
                else { return }
                await self.markReadUpToHighWater()
            } catch is CancellationError {
                guard let self else { return }
                if self.loadGeneration == generation && self.scopeGeneration == targetScope {
                    self.restorePreviousOrIdle(previousSnapshot)
                }
            } catch {
                guard let self else { return }
                guard !Task.isCancelled,
                      self.loadGeneration == generation,
                      self.scopeGeneration == targetScope,
                      self.threadID == targetThreadID
                else {
                    if self.loadGeneration == generation && self.scopeGeneration == targetScope {
                        self.restorePreviousOrIdle(previousSnapshot)
                    }
                    return
                }
                self.clearProjections()
                self.loadState = .failed(error.localizedDescription)
            }
        }
        activeLoadTask = task
        await withTaskCancellationHandler {
            await task.value
        } onCancel: {
            task.cancel()
        }
        if Task.isCancelled && self.loadGeneration == generation && self.scopeGeneration == targetScope {
            if case .loading = self.loadState {
                self.restorePreviousOrIdle(previousSnapshot)
            }
        }
    }

    /// Cancels any active load cleanly and restores the previous loaded snapshot for the current
    /// thread or `.idle`.
    public func cancelPendingLoad() {
        loadGeneration &+= 1
        activeLoadTask?.cancel()
        activeLoadTask = nil
        if case .loading = loadState {
            if let last = lastLoadedSnapshot, last.threadID == threadID {
                commitFullSnapshot(last)
            } else {
                clearProjections()
                loadState = .idle
            }
        }
    }

    /// Stops any live subscription stream cleanly.
    public func stopLiveUpdates() {
        liveUpdatesTask?.cancel()
        liveUpdatesTask = nil
    }

    /// Switches to a different thread's board, invalidating in-flight loads and mutations from
    /// the prior thread so delayed completions cannot cross board boundaries or erase drafts.
    public func switchThread(to newThreadID: String) async {
        scopeGeneration &+= 1
        loadGeneration &+= 1
        activeLoadTask?.cancel()
        activeLoadTask = nil
        stopLiveUpdates()

        threadID = newThreadID
        activeBoardID = nil
        lastLoadedSnapshot = nil
        loadState = .idle
        clearProjections()
        isRebuildingProjections = true
        selectedFilter = .all
        selectedChannel = "all"
        draft = ThreadBoardPostDraft()
        isOutcomesExpanded = false
        isRebuildingProjections = false
        isPosting = false
        resolvingPostIDs.removeAll()
        actionErrorMessage = nil
        highlightedSeq = nil
        jumpNonce = 0
        lastMarkedReadSeq = 0
        visibleMemberLimit = Self.defaultVisibleMemberLimit
        visiblePostLimit = Self.defaultVisiblePostLimit
        composerRecipientLimit = Self.defaultComposerRecipientLimit
        pendingAttemptsByRecipient.removeAll()
        hasPlanAccess = false
        liveWork?.reset()

        await load()
    }

    /// Marks the current board's `highWaterSeq` as read on the service.
    public func markReadUpToHighWater() async {
        guard let currentSnapshot = snapshot else { return }
        let seq = currentSnapshot.highWaterSeq
        guard seq > lastMarkedReadSeq else { return }
        let targetScope = scopeGeneration
        let targetBoardID = currentSnapshot.boardID
        do {
            try await service.markRead(boardID: targetBoardID, seq: seq)
            guard scopeGeneration == targetScope, snapshot?.boardID == targetBoardID else { return }
            lastMarkedReadSeq = max(lastMarkedReadSeq, seq)
        } catch {
            // Read-receipt persistence is best-effort and does not block reading the board.
        }
    }

    /// Applies a live update if it belongs to the active board scope.
    public func applyLiveUpdate(_ update: ThreadBoardLiveUpdate) {
        switch update {
        case .postUpserted(let post):
            upsertPost(post)
        case .snapshotReplaced(let replacement):
            guard replacement.threadID == threadID else { return }
            let replacement = keepingOutcomeProgress(replacement)
            if snapshot == replacement {
                return
            }
            commitFullSnapshot(replacement)
        case .readReceipt(let seq):
            lastMarkedReadSeq = max(lastMarkedReadSeq, seq)
        }
    }

    // MARK: - Plan

    /// A plan update from the host lists outcomes without progress. Keep what the board already showed for each.
    /// Progress without a post comes from a working member, so it ends once no member works.
    private func keepingOutcomeProgress(_ next: ThreadBoardSnapshot) -> ThreadBoardSnapshot {
        guard let current = snapshot, current.boardID == next.boardID else { return next }
        let known = Dictionary(current.outcomes.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let someoneWorks = next.members.contains { $0.isActive && $0.status == .working }
        return next.with(outcomes: next.outcomes.map { item in
            guard item.status == .waiting, item.latestSeq == nil, let old = known[item.id],
                  old.latestSeq != nil || someoneWorks else { return item }
            return ThreadBoardOutcome(id: item.id, text: item.text, status: old.status, channel: item.channel, latestSeq: old.latestSeq)
        })
    }

    public var canEditPlan: Bool {
        guard hasPlanAccess, let snapshot else { return false }
        return !snapshot.isReadOnly
    }

    /// RN shows plan editing only to a phone that may operate threads (MobileBoardOverview.tsx:36,101).
    public func refreshPlanAccess() async {
        guard let plans = service as? any ThreadBoardPlanEditing, let boardID = snapshot?.boardID else { return }
        let allowed = await plans.canEditPlan(boardID: boardID)
        guard snapshot?.boardID == boardID else { return }
        hasPlanAccess = allowed
    }

    public func makePlanEditor() -> ThreadBoardPlanEditorModel? {
        guard canEditPlan, let boardID = snapshot?.boardID, let plans = service as? any ThreadBoardPlanEditing else { return nil }
        let scope = scopeGeneration
        return ThreadBoardPlanEditorModel(boardID: boardID, service: plans) { [weak self] saved in
            guard let self, self.scopeGeneration == scope else { return }
            self.applySavedPlan(saved)
        }
    }

    /// Shows a saved plan at once. Progress belongs to the board's events, so each outcome keeps its own.
    func applySavedPlan(_ plan: ThreadBoardPlanDocument) {
        guard let current = snapshot, current.boardID == plan.boardID else { return }
        let outcomes = plan.outcomes.compactMap { item -> ThreadBoardOutcome? in
            let text = item.text.trimmingCharacters(in: .whitespacesAndNewlines)
            return text.isEmpty ? nil : ThreadBoardOutcome(id: item.id, text: text, channel: item.channel)
        }
        commitFullSnapshot(keepingOutcomeProgress(current.with(goal: .some(plan.goal), outcomes: outcomes)))
    }

    // MARK: - Mutations (Post & Resolve)

    /// Posts the current draft to the board, scoping completion strictly to the originating board
    /// and preserving any newer text typed while the request was in flight.
    @discardableResult
    public func submitDraft() async -> Bool {
        guard let currentSnapshot = snapshot else { return false }
        guard !currentSnapshot.isReadOnly else {
            actionErrorMessage = ThreadBoardError.readOnly.localizedDescription
            return false
        }
        let rawBodySnapshot = draft.body
        let trimmedBody = rawBodySnapshot.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedBody.isEmpty, !isPosting else { return false }

        var payloadDraft = draft
        payloadDraft.body = trimmedBody
        if selectedChannel != "all" {
            payloadDraft.channel = selectedChannel
        }

        let targetBoardID = currentSnapshot.boardID
        let targetThreadID = currentSnapshot.threadID
        let targetScope = scopeGeneration
        let recipientBucket = payloadDraft.targetMemberID ?? "*"
        let attemptKey = ThreadBoardPostAttemptKey(boardID: targetBoardID, draft: payloadDraft)

        let attempt: (key: ThreadBoardPostAttemptKey, clientRequestID: String)
        if let existing = pendingAttemptsByRecipient[recipientBucket], existing.key == attemptKey {
            attempt = existing
        } else {
            attempt = (key: attemptKey, clientRequestID: idGenerator())
            pendingAttemptsByRecipient[recipientBucket] = attempt
        }

        isPosting = true
        actionErrorMessage = nil
        defer {
            if scopeGeneration == targetScope {
                isPosting = false
            }
        }

        do {
            let posted = try await service.postMessage(
                boardID: targetBoardID,
                draft: payloadDraft,
                clientRequestID: attempt.clientRequestID
            )
            guard scopeGeneration == targetScope,
                  threadID == targetThreadID,
                  activeBoardID == targetBoardID
            else {
                return false
            }
            if pendingAttemptsByRecipient[recipientBucket]?.clientRequestID == attempt.clientRequestID {
                pendingAttemptsByRecipient.removeValue(forKey: recipientBucket)
            }
            upsertPost(posted)
            // Only clear the draft if the user did not edit it while the post was in flight.
            if draft.body == rawBodySnapshot {
                draft = ThreadBoardPostDraft(
                    body: "",
                    kind: .instruction,
                    targetMemberID: draft.targetMemberID,
                    channel: selectedChannel == "all" ? "main" : selectedChannel,
                    isUrgent: false
                )
            }
            return true
        } catch {
            guard scopeGeneration == targetScope,
                  threadID == targetThreadID,
                  activeBoardID == targetBoardID
            else {
                return false
            }
            actionErrorMessage = error.localizedDescription
            return false
        }
    }

    /// Resolves a single board post (urgent escalation or ask) and updates the snapshot only if
    /// the originating board scope is still active.
    @discardableResult
    public func resolvePost(id postID: String) async -> Bool {
        guard let currentSnapshot = snapshot else { return false }
        guard !currentSnapshot.isReadOnly, currentSnapshot.canResolve else {
            actionErrorMessage = ThreadBoardError.forbidden.localizedDescription
            return false
        }
        guard !resolvingPostIDs.contains(postID) else { return false }

        let targetBoardID = currentSnapshot.boardID
        let targetThreadID = currentSnapshot.threadID
        let targetScope = scopeGeneration

        resolvingPostIDs.insert(postID)
        actionErrorMessage = nil
        defer {
            if scopeGeneration == targetScope {
                resolvingPostIDs.remove(postID)
            }
        }

        do {
            let resolved = try await service.resolvePost(
                boardID: targetBoardID,
                postID: postID
            )
            guard scopeGeneration == targetScope,
                  threadID == targetThreadID,
                  activeBoardID == targetBoardID
            else {
                return false
            }
            // The service answers with a bare receipt when it does not hold the post, so the shown one is marked.
            let shown = postIndexByID[postID].map { sortedPosts[$0] }
            upsertPost(resolved.seq == 0 ? shown?.resolving() ?? resolved : resolved)
            return true
        } catch {
            guard scopeGeneration == targetScope,
                  threadID == targetThreadID,
                  activeBoardID == targetBoardID
            else {
                return false
            }
            actionErrorMessage = error.localizedDescription
            return false
        }
    }

    /// Resolves all currently open urgent escalations one by one, stopping immediately on the
    /// first refusal or if the active board scope changes.
    @discardableResult
    public func resolveAllUrgent() async -> Int {
        guard let currentSnapshot = snapshot else { return 0 }
        let targetScope = scopeGeneration
        let targetBoardID = currentSnapshot.boardID
        let targets = urgentEscalations

        var resolvedCount = 0
        for item in targets {
            guard !Task.isCancelled, scopeGeneration == targetScope, activeBoardID == targetBoardID else {
                break
            }
            let ok = await resolvePost(id: item.id)
            if !ok { break }
            resolvedCount += 1
        }
        return resolvedCount
    }

    /// Resolves every open item whose authors finished or left, and stops at the first refusal or board change. Each one
    /// is judged again right before, because its author may have come back meanwhile.
    @discardableResult
    public func clearStaleAttention() async -> Int {
        guard let currentSnapshot = snapshot, !isClearingStaleAttention else { return 0 }
        let targetScope = scopeGeneration
        isClearingStaleAttention = true
        defer { isClearingStaleAttention = false }
        var cleared = 0
        for id in staleAttention.map(\.id) {
            guard !Task.isCancelled, scopeGeneration == targetScope, activeBoardID == currentSnapshot.boardID else { break }
            guard let index = postIndexByID[id], sortedPosts[index].isStaleAttention else { continue }
            guard await resolvePost(id: id) else { break }
            cleared += 1
        }
        return cleared
    }

    /// Jumps to a specific sequence number, revealing hidden channels, filters, or earlier
    /// paginated posts so the target row is guaranteed to exist in `visiblePosts`.
    public func jumpToPost(seq: Int) {
        if let post = postBySeq[seq] {
            if selectedChannel != "all", post.channel != selectedChannel {
                selectedChannel = "all"
            }
            if !matches(post, filter: selectedFilter) {
                selectedFilter = .all
            }
            if let index = lowerBoundIndex(in: filteredPosts, forSeq: seq),
               index < filteredPosts.count,
               filteredPosts[index].seq == seq {
                let requiredLimit = filteredPosts.count - index
                if requiredLimit > visiblePostLimit {
                    visiblePostLimit = requiredLimit
                    rebuildVisiblePostsSlice()
                }
            }
        }
        highlightedSeq = seq
        jumpNonce &+= 1
    }

    public func clearHighlight() {
        highlightedSeq = nil
    }

    public func clearFilters() {
        selectedFilter = .all
        selectedChannel = "all"
    }

    public func clearActionError() {
        actionErrorMessage = nil
    }

    // MARK: - Live Subscription Helper

    private func startLiveUpdates(for boardID: String, scope: UInt64) {
        stopLiveUpdates()
        liveUpdatesTask = Task { [weak self, service] in
            guard !Task.isCancelled else { return }
            let stream = await service.subscribeUpdates(boardID: boardID)
            guard !Task.isCancelled else { return }
            for await update in stream {
                guard !Task.isCancelled, let self else { return }
                guard self.scopeGeneration == scope, self.snapshot?.boardID == boardID else { return }
                self.applyLiveUpdate(update)
            }
        }
    }
}
