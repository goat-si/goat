import Foundation
import Observation

/// The Threads tab's Unsent rows, projected from durable outbox pending creations and the New thread draft store.
/// Refreshes directly from outbox changes, workspace change notifications, draft store writes, and draft live-state
/// notifications rather than from filtered/visible row IDs.
@MainActor
@Observable
public final class NewTaskPendingDraftList {
    public private(set) var drafts: [NewTaskPendingDraft] = []
    public private(set) var fallbackBranchesByDraftID: [String: String] = [:]
    @ObservationIgnored private let store: NewTaskDraftStore
    @ObservationIgnored private let client: (any GoatCoreClientProtocol)?
    @ObservationIgnored private let projectTitleLookup: @MainActor (String, String) -> String?
    @ObservationIgnored private let projectLookup: @MainActor (String, String) -> NewTaskProjectOption?
    @ObservationIgnored private let environmentKindLookup: @MainActor (String) -> NewTaskEnvironmentOption.Kind?
    @ObservationIgnored private let environmentGateLookup: @MainActor (String) -> (connected: Bool, canOperate: Bool)
    @ObservationIgnored private let draftLiveStateLookup: @MainActor (String) -> NewTaskPendingDraftLiveState
    @ObservationIgnored private let retryDraftUploadHandler: @MainActor (String) -> Bool
    @ObservationIgnored private let openRoute: @MainActor (GoatRoute) -> Void
    @ObservationIgnored private var pendingCreations: [NewTaskPendingCreation] = []
    @ObservationIgnored private var submissionStates: [String: NewTaskPendingSubmissionState] = [:]
    @ObservationIgnored private var observers: [CacheNotificationToken] = []
    @ObservationIgnored private var refreshTask: Task<Void, Never>?
    @ObservationIgnored private var activeRefreshTask: Task<Void, Never>?
    @ObservationIgnored private var scheduledTaskToken: UInt64 = 0
    @ObservationIgnored private var refreshGeneration: UInt64 = 0
    @ObservationIgnored private var isRefreshing = false
    @ObservationIgnored private var needsFollowUpRefresh = false
    @ObservationIgnored private var hasConfirmedEmptyOutbox = false
    @ObservationIgnored private var lastRefreshCompletedAt: ContinuousClock.Instant?
    @ObservationIgnored private let refreshDebounceDuration: Duration
    @ObservationIgnored private let refreshMinInterval: Duration
    /// Closes what still shows a discarded draft (its screen, its view model, the active draft). Set by the registration.
    @ObservationIgnored public var onDiscarded: @MainActor (String) -> Void = { _ in }

    public init(
        store: NewTaskDraftStore,
        client: (any GoatCoreClientProtocol)? = nil,
        projectTitle: @escaping @MainActor (_ environmentId: String, _ projectId: String) -> String? = { _, _ in nil },
        project: @escaping @MainActor (_ environmentId: String, _ projectId: String) -> NewTaskProjectOption? = { _, _ in nil },
        environmentKind: @escaping @MainActor (_ environmentId: String) -> NewTaskEnvironmentOption.Kind? = { _ in nil },
        environmentGate: @escaping @MainActor (_ environmentId: String) -> (connected: Bool, canOperate: Bool) = { _ in (false, false) },
        draftLiveState: @escaping @MainActor (_ draftId: String) -> NewTaskPendingDraftLiveState = { _ in .idle },
        retryDraftUpload: @escaping @MainActor (_ draftId: String) -> Bool = { _ in false },
        refreshDebounceDuration: Duration = .milliseconds(120),
        refreshMinInterval: Duration = .milliseconds(400),
        open: @escaping @MainActor (GoatRoute) -> Void
    ) {
        self.store = store
        self.client = client
        self.projectTitleLookup = projectTitle
        self.projectLookup = project
        self.environmentKindLookup = environmentKind
        self.environmentGateLookup = environmentGate
        self.draftLiveStateLookup = draftLiveState
        self.retryDraftUploadHandler = retryDraftUpload
        self.refreshDebounceDuration = refreshDebounceDuration
        self.refreshMinInterval = refreshMinInterval
        self.openRoute = open
        syncLiveDraftStatesAndReload()

        let center = NotificationCenter.default
        observers.append(CacheNotificationToken(center.addObserver(
            forName: NewTaskDraftStore.errorDidChangeNotification, object: store, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.syncLiveDraftStatesAndReload()
                if self?.store.records.contains(where: { $0.pendingSubmission != nil }) == true {
                    self?.hasConfirmedEmptyOutbox = false
                    self?.scheduleRefresh()
                }
            }
        }))
        observers.append(CacheNotificationToken(center.addObserver(
            forName: .goatPendingOutboxDidChange, object: nil, queue: .main
        ) { [weak self] notification in
            let hasNewThreadChanges = notification.userInfo?[PendingOutboxNotificationKey.hasNewThreadChanges] as? Bool
            MainActor.assumeIsolated {
                guard let self else { return }
                if hasNewThreadChanges == false && self.canShortCircuitEmptyOutbox {
                    return
                }
                self.hasConfirmedEmptyOutbox = false
                self.scheduleRefresh()
            }
        }))
        observers.append(CacheNotificationToken(center.addObserver(
            forName: .goatLiveWorkspaceDidChange, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                if self.canShortCircuitEmptyOutbox {
                    if !self.store.records.isEmpty {
                        self.reload()
                    }
                    return
                }
                self.scheduleRefresh()
            }
        }))
        observers.append(CacheNotificationToken(center.addObserver(
            forName: NewTaskDraftViewModel.liveStateDidChangeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.syncLiveDraftStatesAndReload() }
        }))
    }

    /// Plain: an isolated deinit aborts on iOS 26.0 when the last owner lets go outside a task. The tokens end their own observers.
    deinit {
        refreshTask?.cancel()
        activeRefreshTask?.cancel()
    }

    private var canShortCircuitEmptyOutbox: Bool {
        let hasLegacyPending = store.records.contains(where: { $0.pendingSubmission != nil })
        guard !hasLegacyPending, pendingCreations.isEmpty, pendingCreationsError == nil else {
            return false
        }
        guard let client, client.servesPendingNewThreadCreations else {
            return true
        }
        return hasConfirmedEmptyOutbox
    }

    private func scheduleRefresh() {
        if isRefreshing {
            needsFollowUpRefresh = true
            return
        }
        // Starvation-free trailing coalesce: if a debounced/throttled refresh is already armed,
        // keep it scheduled rather than cancelling and restarting on every workspace tick.
        if refreshTask != nil {
            return
        }
        let now = ContinuousClock.now
        let debounceTarget = now.advanced(by: refreshDebounceDuration)
        let throttleTarget = lastRefreshCompletedAt?.advanced(by: refreshMinInterval) ?? now
        let targetInstant = debounceTarget > throttleTarget ? debounceTarget : throttleTarget
        let delay = now.duration(to: targetInstant)

        scheduledTaskToken &+= 1
        let token = scheduledTaskToken
        refreshTask = Task { @MainActor [weak self] in
            if delay > .zero {
                do {
                    try await Task.sleep(for: delay)
                } catch {
                    if let self, self.scheduledTaskToken == token {
                        self.refreshTask = nil
                    }
                    return
                }
            }
            guard let self else { return }
            if self.scheduledTaskToken == token {
                self.refreshTask = nil
            }
            guard !Task.isCancelled, self.scheduledTaskToken == token else { return }
            await self.refreshSubmissionStates()
        }
    }

    public func reload() {
        let next = NewTaskPendingDrafts.rows(
            from: store.records,
            pendingCreations: pendingCreations,
            environmentGate: environmentGateLookup,
            submissionStates: submissionStates
        )
        if next != drafts { drafts = next }
    }

    /// Synchronously applies live in-memory draft states (`isSubmitting` and fleet upload failures) and reloads rows.
    private func syncLiveDraftStatesAndReload() {
        var next = submissionStates
        let validDraftIDs = Set(store.records.map(\.draftId))
        next = next.filter { validDraftIDs.contains($0.key) }
        for record in store.records {
            switch draftLiveStateLookup(record.draftId) {
            case .submitting:
                next[record.draftId] = .sendingNow
            case .uploadFailed(let message):
                next[record.draftId] = .uploadFailed(threadRef: nil, outboxEntryID: nil, message: message)
            case .idle:
                if case .sendingNow? = next[record.draftId] {
                    next.removeValue(forKey: record.draftId)
                } else if case .uploadFailed(nil, nil, _)? = next[record.draftId] {
                    next.removeValue(forKey: record.draftId)
                }
            }
        }
        submissionStates = next
        reload()
    }

    /// Sets an explicit submission/outbox state for a draft and updates the listed rows.
    public func setSubmissionState(_ state: NewTaskPendingSubmissionState?, forDraftId draftId: String) {
        submissionStates[draftId] = state
        reload()
    }

    /// The pending-creations listing failed on a client that serves it; Unsent shows it with a retry.
    public internal(set) var pendingCreationsError: String?

    public func retryPendingCreations() async {
        await refreshSubmissionStates()
    }

    /// Reads durable pending new-thread creations from `client.pendingNewThreadCreations()`, resolves draft live state
    /// (`isSubmitting`, fleet upload failure), and reconciles any legacy/unattached pending submission records.
    public func refreshSubmissionStates() async {
        guard !Task.isCancelled else { return }
        scheduledTaskToken &+= 1
        refreshTask?.cancel()
        refreshTask = nil
        activeRefreshTask?.cancel()
        refreshGeneration &+= 1
        let generation = refreshGeneration
        isRefreshing = true
        needsFollowUpRefresh = false

        let task = Task { @MainActor [weak self] in
            guard let self else { return }
            defer {
                if self.refreshGeneration == generation {
                    self.isRefreshing = false
                    self.activeRefreshTask = nil
                    self.lastRefreshCompletedAt = ContinuousClock.now
                    // Always honor queued outbox/workspace follow-ups even if the triggering view
                    // caller's `.task` was cancelled (`deinit` cancels `refreshTask`).
                    if self.needsFollowUpRefresh {
                        self.needsFollowUpRefresh = false
                        self.scheduleRefresh()
                    }
                }
            }
            guard !Task.isCancelled, self.refreshGeneration == generation else { return }

            var usesOutboxListing = false
            // A client that does not serve the listing keeps Unsent as before it existed (drafts only, no note); one that
            // serves it and fails shows the failure with a retry and keeps the rows it last listed.
            if let client = self.client, client.servesPendingNewThreadCreations {
                usesOutboxListing = true
                do {
                    let listed = try await client.pendingNewThreadCreations()
                    guard !Task.isCancelled, self.refreshGeneration == generation else { return }
                    self.pendingCreations = listed
                    self.pendingCreationsError = nil
                    self.hasConfirmedEmptyOutbox = listed.isEmpty
                } catch is CancellationError {
                    return
                } catch {
                    guard !Task.isCancelled, self.refreshGeneration == generation else { return }
                    self.pendingCreationsError = error.localizedDescription
                    self.hasConfirmedEmptyOutbox = false
                }
            } else {
                self.pendingCreations = []
                self.pendingCreationsError = nil
                // Never confirm outbox empty before the client actually serves outbox listings
                // (e.g. cold-start `CutoverGatedGoatCoreClient` / `DeferredLiveGoatCoreClient`).
                self.hasConfirmedEmptyOutbox = false
            }

            guard !Task.isCancelled, self.refreshGeneration == generation else { return }
            let outboxMessageIDs = Set(self.pendingCreations.map(\.messageId))
            let records = self.store.records
            var next: [String: NewTaskPendingSubmissionState] = [:]
            for record in records {
                guard !Task.isCancelled, self.refreshGeneration == generation else { return }
                switch self.draftLiveStateLookup(record.draftId) {
                case .submitting:
                    next[record.draftId] = .sendingNow
                    continue
                case .uploadFailed(let message):
                    next[record.draftId] = .uploadFailed(threadRef: nil, outboxEntryID: nil, message: message)
                    continue
                case .idle:
                    break
                }
                guard let pending = record.pendingSubmission else { continue }
                if outboxMessageIDs.contains(pending.messageId) {
                    continue
                }
                if let existing = self.submissionStates[record.draftId],
                   case .outboxCommitted(_, _, _, _, let status, let reason) = existing,
                   reason == .uploadRetryExhausted || status != nil {
                    next[record.draftId] = existing
                    continue
                }
                if let client = self.client {
                    do {
                        if let committed = try await client.newThreadEnqueueStatus(messageId: pending.messageId) {
                            guard !Task.isCancelled, self.refreshGeneration == generation else { return }
                            if usesOutboxListing {
                                // Outbox listing succeeded and does not contain this message: it was already delivered.
                                next[record.draftId] = .sendingNow
                            } else {
                                let envId = record.environmentId ?? committed.environmentId
                                let gate = self.environmentGateLookup(envId)
                                next[record.draftId] = .outboxCommitted(
                                    threadRef: committed,
                                    outboxEntryID: NewTaskPendingDrafts.outboxEntryID(forMessageId: pending.messageId),
                                    environmentConnected: gate.connected,
                                    canOperate: gate.canOperate
                                )
                            }
                        } else {
                            next[record.draftId] = .unresolved
                        }
                    } catch is CancellationError {
                        return
                    } catch {
                        next[record.draftId] = .unresolved
                    }
                } else {
                    next[record.draftId] = .unresolved
                }
            }
            guard !Task.isCancelled, self.refreshGeneration == generation else { return }
            self.submissionStates = next
            self.reload()
        }
        activeRefreshTask = task
        await withTaskCancellationHandler {
            await task.value
        } onCancel: {
            task.cancel()
        }
    }

    /// The project's name from the new-task snapshot or the queued creation metadata; nil while unknown.
    public func projectTitle(for draft: NewTaskPendingDraft) -> String? {
        let title = projectLookup(draft.environmentId, draft.projectId)?.title
            ?? projectTitleLookup(draft.environmentId, draft.projectId)
            ?? draft.projectTitle
        return title.map(newTaskShownProjectTitle)
    }

    public func hasProject(for draft: NewTaskPendingDraft) -> Bool {
        projectLookup(draft.environmentId, draft.projectId) != nil || !(projectTitle(for: draft) ?? "").isEmpty
    }

    public func environmentKind(for draft: NewTaskPendingDraft) -> NewTaskEnvironmentOption.Kind? {
        environmentKindLookup(draft.environmentId)
    }

    public func resolvedBranch(for draft: NewTaskPendingDraft) -> String? {
        NewTaskPendingDrafts.resolvedBranch(for: draft, fallbackBranch: fallbackBranchesByDraftID[draft.draftId])
    }

    /// Loads refs for drafts with no stored branch so their default/current branch displays without writing back to
    /// `NewTaskDraftStore` (RN `usePendingDraftBranch`, `use-pending-draft-branch.ts:10-34`).
    public func loadMissingBranches() async {
        guard let client else { return }
        var cachedRefs: [String: [NewTaskBranchRef]] = [:]
        var next = fallbackBranchesByDraftID
        let activeIDs = Set(drafts.filter { !$0.isPendingCreation && !$0.draftId.isEmpty }.map(\.draftId))
        next = next.filter { activeIDs.contains($0.key) }
        for draft in drafts {
            if draft.isPendingCreation
                || draft.draftId.isEmpty
                || !(draft.branch ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                if !draft.draftId.isEmpty { next.removeValue(forKey: draft.draftId) }
                continue
            }
            guard let project = projectLookup(draft.environmentId, draft.projectId),
                  project.isGitRepository, !project.isScratch,
                  !project.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            else {
                next.removeValue(forKey: draft.draftId)
                continue
            }
            let refKind: NewTaskRefKind = draft.workspaceMode == .worktree ? .all : .local
            let cacheKey = "\(project.environmentId)|\(project.workspaceRoot)|\(refKind.rawValue)"
            let refs: [NewTaskBranchRef]
            if let existing = cachedRefs[cacheKey] {
                refs = existing
            } else if let page = try? await client.loadNewTaskBranches(
                environmentId: project.environmentId,
                cwd: project.workspaceRoot,
                query: "",
                refKind: refKind,
                cursor: nil,
                refresh: false
            ) {
                cachedRefs[cacheKey] = page.refs
                refs = page.refs
            } else {
                continue
            }
            if let branch = NewTaskPendingDrafts.resolveFallbackBranch(
                mode: draft.workspaceMode,
                isGitRepository: project.isGitRepository,
                isScratch: project.isScratch,
                branches: refs
            ) {
                next[draft.draftId] = branch
            } else {
                next.removeValue(forKey: draft.draftId)
            }
        }
        if next != fallbackBranchesByDraftID {
            fallbackBranchesByDraftID = next
        }
    }

    public func open(_ draft: NewTaskPendingDraft) {
        openRoute(NewTaskPendingDrafts.route(for: draft))
    }

    /// RN Discard (`usePendingTaskListActions.ts:42-60`): the draft and its saved attachments are removed.
    public func discard(_ draft: NewTaskPendingDraft) {
        guard draft.canDiscard, !draft.draftId.isEmpty, store.record(draft.draftId)?.pendingSubmission == nil else { return }
        store.remove(draft.draftId)
        submissionStates.removeValue(forKey: draft.draftId)
        onDiscarded(draft.draftId)
        reload()
    }

    /// RN Delete (`usePendingTaskListActions.ts:63-99`): removes a queued pending task from the outbox via
    /// `cancelOutboxMessage`. Never fakes success when no client is attached or the outbox call throws; if a send
    /// won the race, refreshes the list so the stale row clears and returns the error for the alert.
    @discardableResult
    public func deletePendingTask(_ draft: NewTaskPendingDraft) async -> String? {
        guard draft.canDelete, let entryID = draft.outboxEntryID, let client else {
            return GoatL10n.sourceText("The pending task could not be removed.")
        }
        do {
            try await client.cancelOutboxMessage(entryID: entryID)
        } catch {
            await refreshSubmissionStates()
            let trimmed = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? GoatL10n.sourceText("The pending task could not be removed.") : trimmed
        }
        pendingCreations.removeAll { $0.outboxEntryID == entryID }
        if !draft.draftId.isEmpty, store.record(draft.draftId) != nil {
            store.remove(draft.draftId)
            submissionStates.removeValue(forKey: draft.draftId)
            onDiscarded(draft.draftId)
        } else if let msgId = draft.messageId,
                  let record = store.records.first(where: { $0.pendingSubmission?.messageId == msgId }),
                  record.pendingSubmission?.isUnchanged(in: record) == true {
            store.remove(record.draftId)
            submissionStates.removeValue(forKey: record.draftId)
            onDiscarded(record.draftId)
        }
        await refreshSubmissionStates()
        return nil
    }

    /// RN Retry (`thread-list-v2-items.tsx:275-287`): retries an upload-failed outbox entry via `retryOutboxMessage`,
    /// or retries failed fleet draft uploads via the draft view model's `retry(attachmentId:)`.
    @discardableResult
    public func retryUpload(_ draft: NewTaskPendingDraft) async -> String? {
        guard draft.canRetryUpload else { return GoatL10n.sourceText("Upload could not be retried.") }
        if let entryID = draft.outboxEntryID {
            guard let client else { return GoatL10n.sourceText("Upload could not be retried.") }
            do {
                _ = try await client.retryOutboxMessage(entryID: entryID)
                if !draft.draftId.isEmpty {
                    submissionStates.removeValue(forKey: draft.draftId)
                }
                await refreshSubmissionStates()
                return nil
            } catch {
                await refreshSubmissionStates()
                let trimmed = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
                return trimmed.isEmpty ? GoatL10n.sourceText("Upload could not be retried.") : trimmed
            }
        }
        guard !draft.draftId.isEmpty, retryDraftUploadHandler(draft.draftId) else {
            return GoatL10n.sourceText("Upload could not be retried.")
        }
        syncLiveDraftStatesAndReload()
        return nil
    }

    /// Dispatches Discard (draft) or Delete (pending creation).
    @discardableResult
    public func remove(_ draft: NewTaskPendingDraft) async -> String? {
        if draft.canDiscard {
            discard(draft)
            return nil
        }
        return await deletePendingTask(draft)
    }
}
