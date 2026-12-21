import Foundation
import Observation

/// `@Observable` ViewModel for the multi-agent Thread Board surface.
///
/// Mirrors RN `useMobileBoard.ts`, `boardPresentation.ts`, and `boardSteerDraft.ts`:
/// - Monotonic generation tokens + structured cancellation prevent stale loads, delayed posts,
///   and delayed resolutions from crossing thread/board boundaries or erasing newer drafts.
/// - Per-recipient typed idempotency keys (`ThreadBoardPostAttemptKey`, including `replyToSeq`)
///   preserve the same `clientRequestId` across unchanged retries without colliding on edits.
/// - Supports live subscription updates and read receipts (`markReadUpToHighWater`).
@Observable
@MainActor
public final class ThreadBoardViewModel {
    private let service: any ThreadBoardServiceProtocol
    private let idGenerator: @Sendable () -> String

    public private(set) var threadID: String
    public private(set) var loadState: ThreadBoardLoadState = .idle
    public var selectedFilter: ThreadBoardFilter = .all
    public var selectedChannel: String = "all"
    public var draft: ThreadBoardPostDraft = ThreadBoardPostDraft()
    public private(set) var isPosting: Bool = false
    public private(set) var resolvingPostIDs: Set<String> = []
    public private(set) var actionErrorMessage: String?
    public private(set) var highlightedSeq: Int?
    public private(set) var lastMarkedReadSeq: Int = 0
    public var isOutcomesExpanded: Bool = false

    private var loadGeneration: UInt64 = 0
    private var scopeGeneration: UInt64 = 0
    private var activeBoardID: String?
    private var activeLoadTask: Task<Void, Never>?
    private var liveUpdatesTask: Task<Void, Never>?
    private var lastLoadedSnapshot: ThreadBoardSnapshot?
    private var pendingAttemptsByRecipient: [String: (key: ThreadBoardPostAttemptKey, clientRequestID: String)] = [:]

    public init(
        threadID: String,
        service: any ThreadBoardServiceProtocol,
        idGenerator: @escaping @Sendable () -> String = { UUID().uuidString.lowercased() }
    ) {
        self.threadID = threadID
        self.service = service
        self.idGenerator = idGenerator
    }

    isolated deinit {
        activeLoadTask?.cancel()
        liveUpdatesTask?.cancel()
    }

    // MARK: - Derived Projections

    public var snapshot: ThreadBoardSnapshot? {
        if case .loaded(let snapshot) = loadState {
            return snapshot
        }
        return nil
    }

    public var activeMembers: [ThreadBoardMember] {
        (snapshot?.members ?? []).filter(\.isActive)
    }

    public var visibleOutcomes: [ThreadBoardOutcome] {
        let outcomes = snapshot?.outcomes ?? []
        return isOutcomesExpanded ? outcomes : Array(outcomes.prefix(3))
    }

    public var channelTabs: [String] {
        guard let snapshot else { return [] }
        let extra = snapshot.channels.filter { $0 != "main" }
        guard !extra.isEmpty else { return [] }
        return ["all", "main"] + extra
    }

    /// Unresolved urgent escalations, ordered newest-first so critical blockers stay prominent.
    public var urgentEscalations: [ThreadBoardPost] {
        (snapshot?.posts ?? [])
            .filter { !$0.isResolved && ($0.isUrgent || $0.kind == .urgent) }
            .sorted { $0.seq > $1.seq }
    }

    /// Actionable attention items (excluding stale departed/finished non-urgent asks).
    public var actionableAttentionCount: Int {
        (snapshot?.posts ?? [])
            .filter { $0.needsAttention && !$0.isStaleAttention }
            .count
    }

    /// Board posts matching the active channel and filter chip, ordered by ascending sequence.
    public var filteredPosts: [ThreadBoardPost] {
        let posts = channelFilteredPosts
        return posts
            .filter { matches($0, filter: selectedFilter) }
            .sorted { $0.seq < $1.seq }
    }

    public func count(for filter: ThreadBoardFilter) -> Int {
        channelFilteredPosts.filter { matches($0, filter: filter) }.count
    }

    public var canSubmitDraft: Bool {
        guard let snapshot, !snapshot.isReadOnly, !isPosting else { return false }
        return !draft.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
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
                        self.loadState = previousSnapshot.map { .loaded($0) } ?? .idle
                    }
                    return
                }
                self.activeBoardID = loaded.boardID
                self.lastLoadedSnapshot = loaded
                self.loadState = .loaded(loaded)
                if self.selectedChannel != "all", !loaded.channels.contains(self.selectedChannel) {
                    self.selectedChannel = "all"
                }
                self.startLiveUpdates(for: loaded.boardID, scope: targetScope)
                guard !Task.isCancelled,
                      self.loadGeneration == generation,
                      self.scopeGeneration == targetScope
                else { return }
                await self.markReadUpToHighWater()
            } catch is CancellationError {
                guard let self else { return }
                if self.loadGeneration == generation && self.scopeGeneration == targetScope {
                    self.loadState = previousSnapshot.map { .loaded($0) } ?? .idle
                }
            } catch {
                guard let self else { return }
                guard !Task.isCancelled,
                      self.loadGeneration == generation,
                      self.scopeGeneration == targetScope,
                      self.threadID == targetThreadID
                else {
                    if self.loadGeneration == generation && self.scopeGeneration == targetScope {
                        self.loadState = previousSnapshot.map { .loaded($0) } ?? .idle
                    }
                    return
                }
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
                self.loadState = previousSnapshot.map { .loaded($0) } ?? .idle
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
                loadState = .loaded(last)
            } else {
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
        selectedFilter = .all
        selectedChannel = "all"
        draft = ThreadBoardPostDraft()
        isPosting = false
        resolvingPostIDs.removeAll()
        actionErrorMessage = nil
        highlightedSeq = nil
        lastMarkedReadSeq = 0
        pendingAttemptsByRecipient.removeAll()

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
            lastLoadedSnapshot = replacement
            loadState = .loaded(replacement)
        case .readReceipt(let seq):
            lastMarkedReadSeq = max(lastMarkedReadSeq, seq)
        }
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
            upsertPost(resolved)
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

    /// Jumps to a specific sequence number, revealing hidden channels or filters so the row is visible.
    public func jumpToPost(seq: Int) {
        if let post = snapshot?.posts.first(where: { $0.seq == seq }) {
            if selectedChannel != "all", post.channel != selectedChannel {
                selectedChannel = "all"
            }
            if !matches(post, filter: selectedFilter) {
                selectedFilter = .all
            }
        }
        highlightedSeq = seq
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

    // MARK: - Helpers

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

    private var channelFilteredPosts: [ThreadBoardPost] {
        let posts = snapshot?.posts ?? []
        guard selectedChannel != "all" else { return posts }
        return posts.filter { $0.channel == selectedChannel }
    }

    private func matches(_ post: ThreadBoardPost, filter: ThreadBoardFilter) -> Bool {
        switch filter {
        case .all:
            return true
        case .urgent:
            return post.isUrgent || post.kind == .urgent
        case .unresolved:
            return post.needsAttention && !post.isStaleAttention
        case .resolved:
            return post.isResolved
        }
    }

    private func upsertPost(_ post: ThreadBoardPost) {
        guard let current = snapshot ?? lastLoadedSnapshot, current.threadID == threadID else { return }
        var posts = current.posts
        if let index = posts.firstIndex(where: { $0.id == post.id }) {
            posts[index] = post
        } else {
            posts.append(post)
        }
        let updated = current.with(posts: posts, highWaterSeq: max(current.highWaterSeq, post.seq))
        lastLoadedSnapshot = updated
        if case .loaded = loadState {
            loadState = .loaded(updated)
        }
    }
}
