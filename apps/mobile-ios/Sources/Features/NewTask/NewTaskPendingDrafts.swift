import Foundation
import Observation

/// Lifecycle state of an Unsent row on the Threads tab (RN `pending-new-tasks-model.ts:95-138`,
/// `thread-list-v2-items.tsx:154-217, 275-287`).
public enum NewTaskPendingDraftState: Equatable, Sendable {
    /// Saved draft with user content (RN `PendingDraftTask`).
    case draft
    /// Queued creation waiting for its machine to reconnect (RN `PendingQueuedTask`).
    case queuedForReconnect(threadRef: GoatThreadRef, outboxEntryID: String)
    /// Creation or draft whose attachment upload failed (RN `UPLOAD_RETRY_EXHAUSTED_REASON`).
    case uploadFailed(threadRef: GoatThreadRef?, outboxEntryID: String?, message: String?)
    /// Native-only: `beginSubmission` persisted `pendingSubmission` before async `enqueueNewThread`, and
    /// `newThreadEnqueueStatus` has not confirmed it in the outbox. RN has no equivalent state because its outbox
    /// write commits locally before returning.
    case unresolvedSubmission
}

/// Live in-memory state of an open draft's view model (`NewTaskDraftViewModel.isSubmitting` and fleet upload failures).
public enum NewTaskPendingDraftLiveState: Equatable, Sendable {
    case idle
    case submitting
    case uploadFailed(String?)
}

/// Outbox and upload status resolved for a draft record when building Threads tab Unsent rows.
public enum NewTaskPendingSubmissionState: Equatable, Sendable {
    /// Creation is actively sending now (hidden per RN `isQueuedCreationSending`, `pending-new-tasks-model.ts:95-124`).
    case sendingNow
    /// Outbox confirmed the creation (`newThreadEnqueueStatus` returned `threadRef`).
    case outboxCommitted(
        threadRef: GoatThreadRef,
        outboxEntryID: String,
        environmentConnected: Bool,
        canOperate: Bool,
        outboxStatus: OutboxEntryStatus? = nil,
        waitReason: OutboxMessageWaitReason? = nil
    )
    /// Attachment upload failed on the draft or outbox entry.
    case uploadFailed(threadRef: GoatThreadRef? = nil, outboxEntryID: String? = nil, message: String? = nil)
    /// Outbox has no record of the submission (`newThreadEnqueueStatus` returned nil).
    case unresolved
}

/// One unsent New thread draft or pending creation on the Threads tab (RN `PendingNewTask`,
/// `state/pending-new-tasks-model.ts:15-43`).
public struct NewTaskPendingDraft: Identifiable, Equatable, Sendable {
    public var id: String {
        switch state {
        case .queuedForReconnect(_, let entryID): return "pending-task:\(entryID)"
        case .uploadFailed(_, let entryID?, _): return "pending-task:\(entryID)"
        case .draft, .uploadFailed(_, nil, _), .unresolvedSubmission: return "draft-task:\(draftId)"
        }
    }
    public let draftId: String
    public let environmentId: String
    public let projectId: String
    public let title: String
    public let branch: String?
    public let updatedAt: Date
    public let workspaceMode: NewTaskWorkspaceMode
    public var state: NewTaskPendingDraftState

    /// The draft's first message was handed to the outbox or is not a plain draft.
    public var isSending: Bool { state != .draft }

    /// True when the row represents an outbox-backed pending creation rather than a local draft.
    public var isPendingCreation: Bool {
        switch state {
        case .queuedForReconnect, .uploadFailed(_, .some, _): return true
        case .draft, .uploadFailed(_, .none, _), .unresolvedSubmission: return false
        }
    }

    /// The row's tag (RN `thread-list-v2-items.tsx:205, 215`).
    /// `"Not sent"` is kept only for native-only unresolved submissions that `newThreadEnqueueStatus` never confirmed
    /// in the outbox (RN commits its outbox synchronously before returning, so it has no equivalent state).
    public var statusLabel: String {
        switch state {
        case .draft: return "Draft"
        case .queuedForReconnect: return "Sends on reconnect"
        case .uploadFailed: return "Upload failed"
        case .unresolvedSubmission: return "Not sent"
        }
    }

    /// RN offers Discard on drafts (including a draft whose fleet upload failed). A pending creation uses Delete,
    /// and an unresolved submission has no removal from the list so its saved ids/attachments are never lost.
    public var canDiscard: Bool {
        switch state {
        case .draft, .uploadFailed(_, .none, _): return true
        case .queuedForReconnect, .uploadFailed(_, .some, _), .unresolvedSubmission: return false
        }
    }

    /// RN offers Delete on queued and upload-failed pending creations (`usePendingTaskListActions.ts:63-99`).
    public var canDelete: Bool {
        switch state {
        case .queuedForReconnect, .uploadFailed(_, .some, _): return true
        case .draft, .uploadFailed(_, .none, _), .unresolvedSubmission: return false
        }
    }

    /// Whether swipe/context-menu removal is offered on this row.
    public var canRemove: Bool { canDiscard || canDelete }

    /// RN shows Retry when upload failed (`thread-list-v2-items.tsx:275-287`).
    public var canRetryUpload: Bool {
        if case .uploadFailed = state { return true }
        return false
    }

    public var destructiveActionLabel: String? {
        if canDiscard { return "Discard" }
        if canDelete { return "Delete" }
        return nil
    }

    public var destructiveAlertTitle: String? {
        if canDiscard { return "Discard draft?" }
        if canDelete { return "Delete pending task?" }
        return nil
    }

    public var destructiveAlertMessage: String? {
        if canDiscard { return "“\(title)” will be removed." }
        if canDelete { return "“\(title)” has not been sent yet and will be removed from the outbox." }
        return nil
    }

    public var outboxEntryID: String? {
        switch state {
        case .queuedForReconnect(_, let entryID): return entryID
        case .uploadFailed(_, let entryID, _): return entryID
        case .draft, .unresolvedSubmission: return nil
        }
    }

    public var threadRef: GoatThreadRef? {
        switch state {
        case .queuedForReconnect(let ref, _): return ref
        case .uploadFailed(let ref, _, _): return ref
        case .draft, .unresolvedSubmission: return nil
        }
    }

    /// RN `scopedProjectKey`: the key the Threads project filter uses (`ThreadSummary.projectKey`).
    public var projectKey: String { "\(environmentId):\(projectId)" }

    public init(
        draftId: String,
        environmentId: String,
        projectId: String,
        title: String,
        branch: String?,
        updatedAt: Date,
        workspaceMode: NewTaskWorkspaceMode = .local,
        isSending: Bool = false,
        state: NewTaskPendingDraftState? = nil
    ) {
        self.draftId = draftId
        self.environmentId = environmentId
        self.projectId = projectId
        self.title = title
        self.branch = branch
        self.updatedAt = updatedAt
        self.workspaceMode = workspaceMode
        self.state = state ?? (isSending ? .unresolvedSubmission : .draft)
    }
}

/// RN `buildPendingNewTasks` and its list filter (`pending-new-tasks-model.ts:114-164`, `useThreadListV2.ts:350-367`).
public enum NewTaskPendingDrafts {
    /// Matches `LiveGoatCoreClient.newThreadOutboxEntryID` (`LiveGoatCoreClient+NewTask.swift:429-431`).
    public static func outboxEntryID(forMessageId messageId: String) -> String {
        "new-thread-\(messageId)"
    }

    /// Maps a draft record and its resolved outbox/upload state to an Unsent row state, or nil when RN hides it
    /// (`isQueuedCreationSending`, `pending-new-tasks-model.ts:95-124`).
    public static func resolveState(
        for record: NewTaskDraftRecord,
        submissionState: NewTaskPendingSubmissionState?
    ) -> NewTaskPendingDraftState? {
        switch submissionState {
        case .sendingNow:
            return nil
        case .outboxCommitted(let threadRef, let outboxEntryID, let connected, let canOperate, let outboxStatus, let waitReason):
            if waitReason == .uploadRetryExhausted {
                let message: String? = if case .failed(let detail) = outboxStatus { detail } else { nil }
                return .uploadFailed(threadRef: threadRef, outboxEntryID: outboxEntryID, message: message)
            }
            if case .failed(let detail) = outboxStatus {
                return .uploadFailed(threadRef: threadRef, outboxEntryID: outboxEntryID, message: detail)
            }
            if outboxStatus == .sending {
                return nil
            }
            if connected && canOperate && outboxStatus != .queued {
                return nil
            }
            return .queuedForReconnect(threadRef: threadRef, outboxEntryID: outboxEntryID)
        case .uploadFailed(let threadRef, let outboxEntryID, let message):
            return .uploadFailed(threadRef: threadRef, outboxEntryID: outboxEntryID, message: message)
        case .unresolved, nil:
            return record.pendingSubmission != nil ? .unresolvedSubmission : .draft
        }
    }

    /// Drafts and pending creations with a project and something typed or attached.
    /// RN lists drafts before pending creations, newest first within each group (`pending-new-tasks-model.ts:157-162`),
    /// and hides creations currently sending (`pending-new-tasks-model.ts:120-124`).
    public static func rows(
        from records: [NewTaskDraftRecord],
        submissionStates: [String: NewTaskPendingSubmissionState] = [:]
    ) -> [NewTaskPendingDraft] {
        records.compactMap { record -> NewTaskPendingDraft? in
            guard let environmentId = record.environmentId, !environmentId.isEmpty,
                  let projectId = record.projectId, !projectId.isEmpty,
                  hasUserContent(record),
                  let state = resolveState(for: record, submissionState: submissionStates[record.draftId])
            else { return nil }
            return NewTaskPendingDraft(
                draftId: record.draftId,
                environmentId: environmentId,
                projectId: projectId,
                title: PreviewGoatCoreClient.unsentThreadTitle(text: record.text, attachmentCount: record.attachments.count),
                branch: record.workspace.branch?.name,
                updatedAt: record.updatedAt,
                workspaceMode: record.workspace.mode,
                state: state
            )
        }
        .sorted { left, right in
            let leftIsDraft = left.canDiscard
            let rightIsDraft = right.canDiscard
            if leftIsDraft != rightIsDraft { return leftIsDraft }
            if left.updatedAt != right.updatedAt { return left.updatedAt > right.updatedAt }
            return left.id < right.id
        }
    }

    /// RN `resolvePendingDraftBranch` (`pending-new-tasks-model.ts:69-85`, `new-task-context-presentation.ts:125-185`):
    /// derives the branch a draft starts on when none was stored yet.
    public static func resolveFallbackBranch(
        mode: NewTaskWorkspaceMode,
        isGitRepository: Bool,
        isScratch: Bool,
        branches: [NewTaskBranchRef]
    ) -> String? {
        guard isGitRepository, !isScratch else { return nil }
        switch mode {
        case .worktree:
            return branches.first(where: { $0.isDefault })?.name
                ?? branches.first(where: { !$0.isRemote && $0.current })?.name
        case .local:
            return branches.first(where: { !$0.isRemote && $0.current })?.name
                ?? branches.first(where: { !$0.isRemote && $0.isDefault })?.name
        }
    }

    /// The branch displayed on an Unsent row: stored branch first, else fallback branch for drafts only
    /// (`use-pending-draft-branch.ts:25-33`).
    public static func resolvedBranch(for draft: NewTaskPendingDraft, fallbackBranch: String?) -> String? {
        if let stored = draft.branch?.trimmingCharacters(in: .whitespacesAndNewlines), !stored.isEmpty {
            return stored
        }
        guard !draft.isPendingCreation else { return nil }
        if let fallback = fallbackBranch?.trimmingCharacters(in: .whitespacesAndNewlines), !fallback.isEmpty {
            return fallback
        }
        return nil
    }

    /// RN `composerDraftHasUserContent`.
    public static func hasUserContent(_ record: NewTaskDraftRecord) -> Bool {
        !record.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !record.attachments.isEmpty
    }

    /// The machine, project and search filters the Threads list applies to its rows.
    public static func filtered(
        _ drafts: [NewTaskPendingDraft],
        machineID: String?,
        projectKey: String?,
        searchQuery: String
    ) -> [NewTaskPendingDraft] {
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return drafts.filter { draft in
            (machineID == nil || draft.environmentId == machineID)
                && (projectKey == nil || draft.projectKey == projectKey)
                && (query.isEmpty || draft.title.lowercased().contains(query))
        }
    }

    /// RN `openPendingTask` (`usePendingTaskListActions.ts:21-38`): pending creations open their thread; drafts and
    /// unresolved submissions open the draft route with its draft id.
    public static func route(for draft: NewTaskPendingDraft) -> GoatRoute {
        if let ref = draft.threadRef {
            return .thread(.existing(ref))
        }
        return .thread(.draft(GoatThreadDraft(
            environmentId: draft.environmentId,
            projectId: draft.projectId,
            defaultMachine: false,
            extras: ["draftId": draft.draftId]
        )))
    }
}

/// The Threads tab's Unsent rows, read from the New thread draft store and updated whenever a draft is saved.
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
        projectLookup(draft.environmentId, draft.projectId)?.title ?? projectTitleLookup(draft.environmentId, draft.projectId)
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
