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
    public let projectTitle: String?
    public let cwd: String?
    public let messageId: String?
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
        case .draft: return GoatL10n.sourceText("Draft")
        case .queuedForReconnect: return GoatL10n.sourceText("Sends on reconnect")
        case .uploadFailed: return GoatL10n.sourceText("Upload failed")
        case .unresolvedSubmission: return GoatL10n.sourceText("Not sent")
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
        if canDiscard { return GoatL10n.sourceText("Discard") }
        if canDelete { return GoatL10n.sourceText("Delete") }
        return nil
    }

    public var destructiveAlertTitle: String? {
        if canDiscard { return GoatL10n.sourceText("Discard draft?") }
        if canDelete { return GoatL10n.sourceText("Delete pending task?") }
        return nil
    }

    public var destructiveAlertMessage: String? {
        if canDiscard { return GoatL10n.sourceText("“\(title)” will be removed.") }
        if canDelete { return GoatL10n.sourceText("“\(title)” has not been sent yet and will be removed from the outbox.") }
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
        projectTitle: String? = nil,
        cwd: String? = nil,
        messageId: String? = nil,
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
        self.projectTitle = projectTitle
        self.cwd = cwd
        self.messageId = messageId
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

    /// Maps an outbox pending creation and its environment gate to an Unsent row state, or nil when RN hides it
    /// (`isQueuedCreationSending`, `pending-new-tasks-model.ts:95-124`).
    public static func resolveState(
        for creation: NewTaskPendingCreation,
        environmentConnected: Bool,
        canOperate: Bool
    ) -> NewTaskPendingDraftState? {
        if creation.waitReason == .uploadRetryExhausted {
            let message: String? = if case .failed(let detail) = creation.status { detail } else { nil }
            return .uploadFailed(threadRef: creation.threadRef, outboxEntryID: creation.outboxEntryID, message: message)
        }
        if case .failed(let detail) = creation.status {
            return .uploadFailed(threadRef: creation.threadRef, outboxEntryID: creation.outboxEntryID, message: detail)
        }
        if creation.status == .sending {
            return nil
        }
        if environmentConnected && canOperate && creation.waitReason == nil {
            return nil
        }
        return .queuedForReconnect(threadRef: creation.threadRef, outboxEntryID: creation.outboxEntryID)
    }

    /// Drafts and pending creations with a project and something typed or attached.
    /// RN builds pending-creation rows directly from outbox entries independently of draft records,
    /// keeps drafts as their own rows, lists drafts before pending creations newest-first
    /// (`pending-new-tasks-model.ts:117-166`), and hides creations currently sending (`:95-127`).
    public static func rows(
        from records: [NewTaskDraftRecord],
        pendingCreations: [NewTaskPendingCreation] = [],
        environmentGate: (_ environmentId: String) -> (connected: Bool, canOperate: Bool) = { _ in (false, false) },
        submissionStates: [String: NewTaskPendingSubmissionState] = [:]
    ) -> [NewTaskPendingDraft] {
        let outboxMessageIDs = Set(pendingCreations.map(\.messageId))

        let pendingRows: [NewTaskPendingDraft] = pendingCreations.compactMap { creation in
            guard !creation.environmentId.isEmpty,
                  !creation.projectId.isEmpty,
                  !creation.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || creation.attachmentCount > 0
            else { return nil }
            let gate = environmentGate(creation.environmentId)
            guard let state = resolveState(
                for: creation,
                environmentConnected: gate.connected,
                canOperate: gate.canOperate
            ) else { return nil }
            return NewTaskPendingDraft(
                draftId: "",
                environmentId: creation.environmentId,
                projectId: creation.projectId,
                projectTitle: creation.projectTitle,
                cwd: creation.cwd,
                messageId: creation.messageId,
                title: PreviewGoatCoreClient.unsentThreadTitle(
                    text: creation.text,
                    attachmentCount: creation.attachmentCount
                ),
                branch: creation.branch,
                updatedAt: creation.createdAt,
                workspaceMode: .local,
                state: state
            )
        }

        let draftRows: [NewTaskPendingDraft] = records.compactMap { record in
            guard let environmentId = record.environmentId, !environmentId.isEmpty,
                  let projectId = record.projectId, !projectId.isEmpty,
                  hasUserContent(record)
            else { return nil }
            if let pending = record.pendingSubmission, outboxMessageIDs.contains(pending.messageId) {
                // Outbox entry already owns the queued creation; skip unchanged draft to prevent duplicates.
                // If the user edited the draft after submitting, keep the edited draft as its own row.
                guard !pending.isUnchanged(in: record) else { return nil }
                let editedState: NewTaskPendingDraftState?
                switch submissionStates[record.draftId] {
                case .sendingNow: editedState = nil
                case .uploadFailed(_, nil, let message): editedState = .uploadFailed(threadRef: nil, outboxEntryID: nil, message: message)
                default: editedState = .draft
                }
                guard let state = editedState else { return nil }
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
            guard let state = resolveState(for: record, submissionState: submissionStates[record.draftId]) else {
                return nil
            }
            return NewTaskPendingDraft(
                draftId: record.draftId,
                environmentId: environmentId,
                projectId: projectId,
                messageId: record.pendingSubmission?.messageId,
                title: PreviewGoatCoreClient.unsentThreadTitle(text: record.text, attachmentCount: record.attachments.count),
                branch: record.workspace.branch?.name,
                updatedAt: record.updatedAt,
                workspaceMode: record.workspace.mode,
                state: state
            )
        }

        return (draftRows + pendingRows).sorted { left, right in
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
