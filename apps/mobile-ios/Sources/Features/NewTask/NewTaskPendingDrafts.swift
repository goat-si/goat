import Foundation
import Observation

/// One unsent New thread draft on the Threads tab (RN `PendingDraftTask`, `state/pending-new-tasks-model.ts:31-43`).
public struct NewTaskPendingDraft: Identifiable, Equatable, Sendable {
    public var id: String { "draft-task:\(draftId)" }
    public let draftId: String
    public let environmentId: String
    public let projectId: String
    public let title: String
    public let branch: String?
    public let updatedAt: Date
    /// The draft's first message was handed to the outbox and that has not been confirmed.
    public var isSending: Bool = false
    /// The row's tag.
    /// Nothing resends a first message the outbox never confirmed, so it promises no delivery: the person opens it and
    /// sends again (with the same ids).
    public var statusLabel: String { isSending ? "Not sent" : "Draft" }
    /// RN offers Discard on drafts only. A sending draft's saved attachments may still belong to the outbox, so it is
    /// reopened (its next send reuses the same ids) and never discarded from the list.
    public var canDiscard: Bool { !isSending }

    /// RN `scopedProjectKey`: the key the Threads project filter uses (`ThreadSummary.projectKey`).
    public var projectKey: String { "\(environmentId):\(projectId)" }
}

/// RN `buildPendingNewTasks` and its list filter (`pending-new-tasks-model.ts:125-170`, `useThreadListV2.ts:350-367`).
public enum NewTaskPendingDrafts {
    /// Drafts with a project and something typed or attached, newest first. A draft whose first message went to the
    /// outbox without an answer (a failed or lost enqueue) stays listed as sending, as RN lists unsent creations
    /// (`pending-new-tasks-model.ts:120-137`); a confirmed send removes the draft from the store.
    public static func rows(from records: [NewTaskDraftRecord]) -> [NewTaskPendingDraft] {
        records.compactMap { record -> NewTaskPendingDraft? in
            guard let environmentId = record.environmentId, !environmentId.isEmpty,
                  let projectId = record.projectId, !projectId.isEmpty,
                  hasUserContent(record) else { return nil }
            return NewTaskPendingDraft(
                draftId: record.draftId,
                environmentId: environmentId,
                projectId: projectId,
                title: PreviewGoatCoreClient.unsentThreadTitle(text: record.text, attachmentCount: record.attachments.count),
                branch: record.workspace.branch?.name,
                updatedAt: record.updatedAt,
                isSending: record.pendingSubmission != nil
            )
        }
        .sorted { ($0.updatedAt, $1.id) > ($1.updatedAt, $0.id) }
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

    /// RN `openPendingTask` (`usePendingTaskListActions.ts:21-38`): the draft route with its draft id.
    public static func route(for draft: NewTaskPendingDraft) -> GoatRoute {
        .thread(.draft(GoatThreadDraft(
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
    @ObservationIgnored private let store: NewTaskDraftStore
    @ObservationIgnored private let projectTitleLookup: @MainActor (String, String) -> String?
    @ObservationIgnored private let openRoute: @MainActor (GoatRoute) -> Void
    @ObservationIgnored private var observer: (any NSObjectProtocol)?
    /// Closes what still shows a discarded draft (its screen, its view model, the active draft). Set by the registration.
    @ObservationIgnored public var onDiscarded: @MainActor (String) -> Void = { _ in }

    public init(
        store: NewTaskDraftStore,
        projectTitle: @escaping @MainActor (_ environmentId: String, _ projectId: String) -> String? = { _, _ in nil },
        open: @escaping @MainActor (GoatRoute) -> Void
    ) {
        self.store = store
        self.projectTitleLookup = projectTitle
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
        let next = NewTaskPendingDrafts.rows(from: store.records)
        if next != drafts { drafts = next }
    }

    /// The project's name from the new-task snapshot; nil while it has not loaded.
    public func projectTitle(for draft: NewTaskPendingDraft) -> String? {
        projectTitleLookup(draft.environmentId, draft.projectId)
    }

    public func open(_ draft: NewTaskPendingDraft) {
        openRoute(NewTaskPendingDrafts.route(for: draft))
    }

    /// RN Discard (`usePendingTaskListActions.ts:42-60`): the draft and its saved attachments are removed.
    public func discard(_ draft: NewTaskPendingDraft) {
        guard draft.canDiscard, store.record(draft.draftId)?.pendingSubmission == nil else { return }
        store.remove(draft.draftId)
        onDiscarded(draft.draftId)
        reload()
    }
}
