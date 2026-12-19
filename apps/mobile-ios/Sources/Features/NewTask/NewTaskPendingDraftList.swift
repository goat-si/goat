import Foundation
import Observation

/// The Threads tab's Unsent rows, read from the durable new-thread outbox and the New thread draft store.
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
    @ObservationIgnored private var submissionStates: [String: NewTaskPendingSubmissionState] = [:]
    @ObservationIgnored private var observer: (any NSObjectProtocol)?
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
        self.openRoute = open
        reload()
        observer = NotificationCenter.default.addObserver(
            forName: NewTaskDraftStore.errorDidChangeNotification, object: store, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.reload() }
        }
    }

    isolated deinit {
        if let observer { NotificationCenter.default.removeObserver(observer) }
    }

    public func reload() {
        let next = NewTaskPendingDrafts.rows(from: store.records, submissionStates: submissionStates)
        if next != drafts { drafts = next }
    }

    /// Sets an explicit submission/outbox state for a draft and updates the listed rows.
    public func setSubmissionState(_ state: NewTaskPendingSubmissionState?, forDraftId draftId: String) {
        submissionStates[draftId] = state
        reload()
    }

    /// Queries `newThreadEnqueueStatus`, environment connection/operate gate and draft live state for pending records.
    public func refreshSubmissionStates() async {
        let records = store.records
        var next: [String: NewTaskPendingSubmissionState] = [:]
        for record in records {
            switch draftLiveStateLookup(record.draftId) {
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
            if let existing = submissionStates[record.draftId],
               case .outboxCommitted(_, _, _, _, let status, let reason) = existing,
               reason == .uploadRetryExhausted || status != nil {
                next[record.draftId] = existing
                continue
            }
            if let client, let committed = try? await client.newThreadEnqueueStatus(messageId: pending.messageId) {
                let envId = record.environmentId ?? committed.environmentId
                let gate = environmentGateLookup(envId)
                next[record.draftId] = .outboxCommitted(
                    threadRef: committed,
                    outboxEntryID: NewTaskPendingDrafts.outboxEntryID(forMessageId: pending.messageId),
                    environmentConnected: gate.connected,
                    canOperate: gate.canOperate
                )
            } else {
                next[record.draftId] = .unresolved
            }
        }
        submissionStates = next
        reload()
    }

    /// The project's name from the new-task snapshot; nil while it has not loaded.
    public func projectTitle(for draft: NewTaskPendingDraft) -> String? {
        projectLookup(draft.environmentId, draft.projectId)?.title
            ?? projectTitleLookup(draft.environmentId, draft.projectId)
            ?? draft.projectTitle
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
        let activeIDs = Set(drafts.map(\.draftId))
        next = next.filter { activeIDs.contains($0.key) }
        for draft in drafts {
            if draft.isPendingCreation || !(draft.branch ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                next.removeValue(forKey: draft.draftId)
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
        guard draft.canDiscard, store.record(draft.draftId)?.pendingSubmission == nil else { return }
        store.remove(draft.draftId)
        submissionStates.removeValue(forKey: draft.draftId)
        onDiscarded(draft.draftId)
        reload()
    }

    /// RN Delete (`usePendingTaskListActions.ts:63-99`): removes a queued pending task from the outbox via
    /// `cancelOutboxMessage`. Never fakes success when no client is attached or the outbox call throws.
    @discardableResult
    public func deletePendingTask(_ draft: NewTaskPendingDraft) async -> String? {
        guard draft.canDelete, let entryID = draft.outboxEntryID, let client else {
            return "The pending task could not be removed."
        }
        do {
            try await client.cancelOutboxMessage(entryID: entryID)
        } catch {
            let trimmed = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? "The pending task could not be removed." : trimmed
        }
        if store.record(draft.draftId) != nil {
            store.remove(draft.draftId)
        }
        submissionStates.removeValue(forKey: draft.draftId)
        onDiscarded(draft.draftId)
        reload()
        return nil
    }

    /// RN Retry (`thread-list-v2-items.tsx:275-287`): retries an upload-failed outbox entry via `retryOutboxMessage`,
    /// or retries failed fleet draft uploads via the draft view model's `retry(attachmentId:)`.
    @discardableResult
    public func retryUpload(_ draft: NewTaskPendingDraft) async -> String? {
        guard draft.canRetryUpload else { return "Upload could not be retried." }
        if let entryID = draft.outboxEntryID {
            guard let client else { return "Upload could not be retried." }
            do {
                _ = try await client.retryOutboxMessage(entryID: entryID)
                submissionStates.removeValue(forKey: draft.draftId)
                await refreshSubmissionStates()
                return nil
            } catch {
                let trimmed = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
                return trimmed.isEmpty ? "Upload could not be retried." : trimmed
            }
        }
        guard retryDraftUploadHandler(draft.draftId) else {
            return "Upload could not be retried."
        }
        submissionStates.removeValue(forKey: draft.draftId)
        reload()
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
