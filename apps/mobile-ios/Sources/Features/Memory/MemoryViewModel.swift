import Foundation
import Observation

/// Presentation ViewModel for the Memory v2 surface: `Shared` vs `Bot` bucket tabs,
/// scope/kind/query filtering, honest `incomplete` scan banner state, edit/delete mutation queue
/// with Undo Toast cancellation, and revision-checked queue flushing.
@Observable
@MainActor
public final class MemoryViewModel {
    private let client: any MemoryClientProtocol
    private let nowProvider: @Sendable () -> UInt64

    public private(set) var loadState: MemoryLoadState = .idle
    public private(set) var entries: [MemoryEntry] = []
    public var selectedBucketTab: MemoryBucketTab = .shared
    public var selectedBotId: String? = nil
    public var searchState: MemorySearchState = MemorySearchState(bucketFilter: .shared)
    public private(set) var pendingMutations: [PendingMemoryMutation] = []
    public private(set) var conflictedMutations: [PendingMemoryMutation] = []
    public var activeEditDraft: MemoryEditDraftState?
    public private(set) var undoToast: MemoryUndoToastState?
    public private(set) var actionErrorMessage: String?
    public private(set) var isFlushingQueue: Bool = false
    public private(set) var pendingDeleteConfirmation: MemoryDeleteConfirmationTarget?
    public private(set) var pendingFlushConfirmation: MemoryFlushConfirmationSummary?

    private var loadGeneration: UInt64 = 0
    private var inFlightMutationEntryIds: Set<String> = []

    public init(
        client: any MemoryClientProtocol,
        nowProvider: @escaping @Sendable () -> UInt64 = {
            UInt64(Date().timeIntervalSince1970 * 1000)
        }
    ) {
        self.client = client
        self.nowProvider = nowProvider
    }

    // MARK: - Derived Browser State

    /// Sorted distinct bot IDs present across all bot-scoped memory entries.
    public var knownBotIds: [String] {
        var bots = Set<String>()
        for entry in entries {
            if case .bot(let botId) = entry.bucket {
                bots.insert(botId)
            }
        }
        return bots.sorted()
    }

    /// Deterministically filtered entries matching active bucket (`Shared` vs `Bot`), scope, kind, and query.
    /// Ordered by `updatedAtMs` descending, then `entryId` ascending (mirrors Rust `MemoryStore::list_entries`).
    public var filteredEntries: [MemoryEntry] {
        let query = searchState.query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()

        let matched = entries.filter { entry in
            switch selectedBucketTab {
            case .shared:
                guard case .shared = entry.bucket else { return false }
            case .bot:
                guard case .bot(let botId) = entry.bucket else { return false }
                if let selectedBotId, botId != selectedBotId {
                    return false
                }
            }

            if searchState.scope != .all && entry.scope != searchState.scope {
                return false
            }
            if let kindFilter = searchState.kindFilter, entry.kind != kindFilter {
                return false
            }
            if query.isEmpty {
                return true
            }
            return entry.title.lowercased().contains(query)
                || entry.content.lowercased().contains(query)
                || entry.tags.contains(where: { $0.lowercased().contains(query) })
        }

        return matched.sorted { lhs, rhs in
            if lhs.updatedAtMs != rhs.updatedAtMs {
                return lhs.updatedAtMs > rhs.updatedAtMs
            }
            return lhs.entryId < rhs.entryId
        }
    }

    public var isIncompleteScan: Bool {
        searchState.incomplete
    }

    /// Honest warning copy whenever `searchState.incomplete == true`.
    public var incompleteScanMessage: String {
        if let reason = searchState.incompleteReason?.trimmingCharacters(in: .whitespacesAndNewlines),
           !reason.isEmpty
        {
            return "\(reason) Empty results do not prove absence."
        }
        return "Memory search scan did not finish across all stores. Empty results do not prove absence."
    }

    /// Honest empty state heading: NEVER claims "No memory exists" while `incomplete == true`.
    public var emptyStateTitle: String {
        if searchState.incomplete {
            return "Memory scan incomplete"
        }
        return hasActiveFilters ? "No matching memories" : "No memories in this bucket"
    }

    public var emptyStateSubtitle: String {
        if searchState.incomplete {
            return incompleteScanMessage
        }
        if hasActiveFilters {
            return "Adjust your search query, scope, or entry type filters."
        }
        return selectedBucketTab == .shared
            ? "Shared facts, rules, and preferences will appear here once recorded."
            : "Bot-scoped facts and episodes will appear here once recorded."
    }

    public var hasActiveFilters: Bool {
        !searchState.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || searchState.scope != .all
            || searchState.kindFilter != nil
            || (selectedBucketTab == .bot && selectedBotId != nil)
    }

    public var pendingQueueCount: Int {
        pendingMutations.count
    }

    public func pendingMutation(for entryId: String) -> PendingMemoryMutation? {
        pendingMutations.last(where: { $0.entryId == entryId })
            ?? conflictedMutations.last(where: { $0.entryId == entryId })
    }

    // MARK: - Loading & Filtering

    public func load() async {
        guard !Task.isCancelled else { return }
        loadGeneration &+= 1
        let expectedGen = loadGeneration
        let previousLoadState = loadState
        loadState = .loading
        actionErrorMessage = nil
        do {
            let snapshot = try await client.loadSnapshot()
            guard !Task.isCancelled, expectedGen == loadGeneration else {
                if expectedGen == loadGeneration {
                    loadState = previousLoadState
                }
                return
            }
            applySnapshot(snapshot)
            loadState = .loaded
        } catch is CancellationError {
            if expectedGen == loadGeneration {
                loadState = previousLoadState
            }
            return
        } catch let error as MemoryDomainError {
            guard !Task.isCancelled, expectedGen == loadGeneration else {
                if expectedGen == loadGeneration {
                    loadState = previousLoadState
                }
                return
            }
            if case .offline = error {
                loadState = .offline(error.localizedDescription)
            } else {
                loadState = .failed(error.localizedDescription)
            }
        } catch {
            guard !Task.isCancelled, expectedGen == loadGeneration else {
                if expectedGen == loadGeneration {
                    loadState = previousLoadState
                }
                return
            }
            loadState = .failed(error.localizedDescription)
        }
    }

    public func selectBucketTab(_ tab: MemoryBucketTab) {
        selectedBucketTab = tab
        switch tab {
        case .shared:
            searchState.bucketFilter = .shared
        case .bot:
            if let selectedBotId, knownBotIds.contains(selectedBotId) {
                searchState.bucketFilter = .bot(botId: selectedBotId)
            } else {
                self.selectedBotId = nil
                searchState.bucketFilter = nil
            }
        }
    }

    public func selectBot(_ botId: String?) {
        selectedBucketTab = .bot
        if let botId {
            let trimmed = botId.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else {
                actionErrorMessage = MemoryDomainError.invalidBotId.localizedDescription
                return
            }
            selectedBotId = trimmed
            searchState.bucketFilter = .bot(botId: trimmed)
        } else {
            selectedBotId = nil
            searchState.bucketFilter = nil
        }
    }

    public func setScope(_ scope: MemoryScope) {
        searchState.scope = scope
    }

    public func setKindFilter(_ kind: MemoryEntryKind?) {
        searchState.kindFilter = kind
    }

    public func setQuery(_ query: String) {
        searchState.query = query
    }

    public func clearFilters() {
        searchState.query = ""
        searchState.scope = .all
        searchState.kindFilter = nil
        if selectedBucketTab == .bot {
            selectedBotId = nil
            searchState.bucketFilter = nil
        }
    }

    public func dismissError() {
        actionErrorMessage = nil
    }

    // MARK: - Edit & Delete Queue + Undo Toast

    public func beginEdit(for entry: MemoryEntry) {
        if entry.readOnly {
            actionErrorMessage = MemoryDomainError.readOnlyEntry(entryId: entry.entryId).localizedDescription
            return
        }
        actionErrorMessage = nil
        activeEditDraft = MemoryEditDraftState(
            entryId: entry.entryId,
            expectedRevision: entry.revision,
            bucket: entry.bucket,
            scope: entry.scope,
            title: entry.title,
            content: entry.content,
            tagsText: entry.tags.joined(separator: ", ")
        )
    }

    public func cancelEditDraft() {
        activeEditDraft = nil
    }

    @discardableResult
    public func submitActiveEdit() async -> Bool {
        guard var draft = activeEditDraft, !draft.isSubmitting else { return false }
        draft.isSubmitting = true
        draft.validationError = nil
        activeEditDraft = draft

        let parsedTags = draft.tagsText
            .split(whereSeparator: { $0 == "," || $0.isWhitespace })
            .map { String($0) }

        let queued = await queueEdit(
            entryId: draft.entryId,
            expectedRevision: draft.expectedRevision,
            title: draft.title,
            content: draft.content,
            tags: parsedTags
        )
        if queued != nil {
            activeEditDraft = nil
            return true
        } else {
            activeEditDraft?.isSubmitting = false
            activeEditDraft?.validationError = actionErrorMessage
            return false
        }
    }

    // MARK: - Destructive Confirmation Gates

    public func requestDeleteConfirmation(for entry: MemoryEntry) {
        if entry.readOnly {
            actionErrorMessage = MemoryDomainError.readOnlyEntry(entryId: entry.entryId).localizedDescription
            return
        }
        actionErrorMessage = nil
        pendingDeleteConfirmation = MemoryDeleteConfirmationTarget(
            entryId: entry.entryId,
            title: entry.title,
            expectedRevision: entry.revision,
            bucket: entry.bucket,
            scope: entry.scope
        )
    }

    public func cancelDeleteConfirmation() {
        pendingDeleteConfirmation = nil
    }

    @discardableResult
    public func confirmPendingDelete(reason: String? = nil) async -> PendingMemoryMutation? {
        guard let target = pendingDeleteConfirmation else { return nil }
        return await confirmDelete(target: target, reason: reason)
    }

    /// Executes a confirmed delete bound to a synchronously captured target and verifies the entry's revision matches.
    @discardableResult
    public func confirmDelete(
        target: MemoryDeleteConfirmationTarget,
        reason: String? = nil
    ) async -> PendingMemoryMutation? {
        if pendingDeleteConfirmation?.entryId == target.entryId {
            pendingDeleteConfirmation = nil
        }
        guard let currentEntry = entries.first(where: { $0.entryId == target.entryId }) else {
            actionErrorMessage = MemoryDomainError.notFound(entryId: target.entryId).localizedDescription
            return nil
        }
        guard currentEntry.revision == target.expectedRevision else {
            actionErrorMessage = MemoryDomainError.revisionMismatch(
                entryId: target.entryId,
                expectedRevision: target.expectedRevision,
                actualRevision: currentEntry.revision
            ).localizedDescription
            return nil
        }
        return await queueDelete(for: currentEntry, reason: reason)
    }

    public func requestFlushConfirmation() {
        guard !pendingMutations.isEmpty, !isFlushingQueue else { return }
        let snapshotQueue = deduplicatedPendingMutations(pendingMutations)
        var editCount = 0
        var deleteCount = 0
        var approvedItems: [ApprovedMemoryFlushItem] = []
        for mutation in snapshotQueue {
            let isDelete: Bool
            switch mutation.kind {
            case .edit:
                editCount += 1
                isDelete = false
            case .delete:
                deleteCount += 1
                isDelete = true
            }
            approvedItems.append(
                ApprovedMemoryFlushItem(
                    mutationId: mutation.mutationId,
                    entryId: mutation.entryId,
                    expectedRevision: mutation.expectedRevision,
                    isDelete: isDelete
                )
            )
        }
        pendingFlushConfirmation = MemoryFlushConfirmationSummary(
            editCount: editCount,
            deleteCount: deleteCount,
            approvedItems: approvedItems
        )
    }

    public func cancelFlushConfirmation() {
        pendingFlushConfirmation = nil
    }

    @discardableResult
    public func confirmFlushPendingMutations() async -> Int {
        guard let summary = pendingFlushConfirmation else { return 0 }
        return await confirmFlush(summary: summary)
    }

    /// Executes a confirmed flush strictly against the exact immutable mutation IDs, revisions, and kinds approved.
    /// Rejects without committing if the pending queue mutated after the confirmation prompt was opened.
    @discardableResult
    public func confirmFlush(summary: MemoryFlushConfirmationSummary) async -> Int {
        pendingFlushConfirmation = nil
        let currentItems = deduplicatedPendingMutations(pendingMutations).map { mutation in
            let isDelete: Bool
            if case .delete = mutation.kind { isDelete = true } else { isDelete = false }
            return ApprovedMemoryFlushItem(
                mutationId: mutation.mutationId,
                entryId: mutation.entryId,
                expectedRevision: mutation.expectedRevision,
                isDelete: isDelete
            )
        }
        guard !summary.approvedItems.isEmpty, currentItems == summary.approvedItems else {
            actionErrorMessage = "Pending memory queue changed before confirmation. Review and confirm again."
            return 0
        }
        return await flushPendingMutations()
    }

    @discardableResult
    public func queueEdit(
        entryId: String,
        expectedRevision: String,
        title: String,
        content: String,
        tags: [String]
    ) async -> PendingMemoryMutation? {
        guard !inFlightMutationEntryIds.contains(entryId) else { return nil }
        inFlightMutationEntryIds.insert(entryId)
        defer { inFlightMutationEntryIds.remove(entryId) }

        actionErrorMessage = nil
        let priorQueuedIds = pendingMutations
            .filter { $0.entryId == entryId && $0.status == .queued }
            .map(\.mutationId)
        do {
            // Validate & enqueue replacement FIRST so a failed edit never destroys existing valid queued work.
            let mutation = try await client.queueEdit(
                entryId: entryId,
                expectedRevision: expectedRevision,
                title: title,
                content: content,
                tags: tags,
                nowMs: nowProvider()
            )
            guard !Task.isCancelled else { return nil }
            try await cancelSupersededMutations(priorIds: priorQueuedIds, keeping: mutation.mutationId)
            upsertPendingMutation(mutation)
            pendingFlushConfirmation = nil
            let displayName = title.trimmingCharacters(in: .whitespacesAndNewlines)
            undoToast = MemoryUndoToastState(
                mutationId: mutation.mutationId,
                entryId: entryId,
                message: "Edit queued for \"\(displayName.isEmpty ? entryId : displayName)\"",
                isDelete: false
            )
            return mutation
        } catch is CancellationError {
            return nil
        } catch let error as MemoryDomainError {
            if case .offline = error {
                loadState = .offline(error.localizedDescription)
            }
            actionErrorMessage = error.localizedDescription
            return nil
        } catch {
            actionErrorMessage = error.localizedDescription
            return nil
        }
    }

    @discardableResult
    public func queueDelete(
        for entry: MemoryEntry,
        reason: String? = nil
    ) async -> PendingMemoryMutation? {
        guard !inFlightMutationEntryIds.contains(entry.entryId) else { return nil }
        inFlightMutationEntryIds.insert(entry.entryId)
        defer { inFlightMutationEntryIds.remove(entry.entryId) }

        actionErrorMessage = nil
        let priorQueuedIds = pendingMutations
            .filter { $0.entryId == entry.entryId && $0.status == .queued }
            .map(\.mutationId)
        do {
            // Validate & enqueue replacement FIRST so a failed delete never destroys existing valid queued work.
            let mutation = try await client.queueDelete(
                entryId: entry.entryId,
                expectedRevision: entry.revision,
                reason: reason,
                nowMs: nowProvider()
            )
            guard !Task.isCancelled else { return nil }
            try await cancelSupersededMutations(priorIds: priorQueuedIds, keeping: mutation.mutationId)
            upsertPendingMutation(mutation)
            pendingFlushConfirmation = nil
            undoToast = MemoryUndoToastState(
                mutationId: mutation.mutationId,
                entryId: entry.entryId,
                message: "Delete queued for \"\(entry.title)\"",
                isDelete: true
            )
            return mutation
        } catch is CancellationError {
            return nil
        } catch let error as MemoryDomainError {
            if case .offline = error {
                loadState = .offline(error.localizedDescription)
            }
            actionErrorMessage = error.localizedDescription
            return nil
        } catch {
            actionErrorMessage = error.localizedDescription
            return nil
        }
    }

    /// Cancels the most recently queued mutation surfaced by the floating Undo Toast.
    @discardableResult
    public func undoLastMutation() async -> Bool {
        guard let toast = undoToast else { return false }
        return await cancelMutation(mutationId: toast.mutationId)
    }

    @discardableResult
    public func cancelMutation(mutationId: String) async -> Bool {
        actionErrorMessage = nil
        do {
            try await client.cancelMutation(mutationId: mutationId)
            guard !Task.isCancelled else { return false }
            pendingMutations.removeAll { $0.mutationId == mutationId }
            conflictedMutations.removeAll { $0.mutationId == mutationId }
            if undoToast?.mutationId == mutationId {
                undoToast = nil
            }
            return true
        } catch is CancellationError {
            return false
        } catch let error as MemoryDomainError {
            actionErrorMessage = error.localizedDescription
            return false
        } catch {
            actionErrorMessage = error.localizedDescription
            return false
        }
    }

    public func dismissUndoToast() {
        undoToast = nil
    }

    public func dismissConflictedMutation(mutationId: String) {
        conflictedMutations.removeAll { $0.mutationId == mutationId }
    }

    /// Flushes all pending queued mutations in FIFO order, reporting committed count and surfacing conflicts.
    @discardableResult
    public func flushPendingMutations() async -> Int {
        guard !isFlushingQueue else { return 0 }
        isFlushingQueue = true
        defer { isFlushingQueue = false }

        let toFlush = deduplicatedPendingMutations(pendingMutations)
        var committedCount = 0

        for mutation in toFlush {
            if Task.isCancelled {
                return committedCount
            }
            do {
                let snapshot = try await client.commitMutation(
                    mutationId: mutation.mutationId,
                    nowMs: nowProvider()
                )
                guard !Task.isCancelled else { return committedCount }
                applySnapshot(snapshot)
                if undoToast?.mutationId == mutation.mutationId {
                    undoToast = nil
                }
                committedCount += 1
            } catch is CancellationError {
                return committedCount
            } catch let error as MemoryDomainError {
                switch error {
                case .revisionMismatch(_, _, let actualRevision):
                    var conflicted = mutation
                    conflicted.status = .conflict(actualRevision: actualRevision)
                    pendingMutations.removeAll { $0.mutationId == mutation.mutationId }
                    conflictedMutations.removeAll { $0.mutationId == mutation.mutationId }
                    conflictedMutations.append(conflicted)
                    if undoToast?.mutationId == mutation.mutationId {
                        undoToast = nil
                    }
                    actionErrorMessage = error.localizedDescription
                    do {
                        let refreshed = try await client.loadSnapshot()
                        if !Task.isCancelled {
                            applySnapshot(refreshed)
                        }
                    } catch is CancellationError {
                        return committedCount
                    } catch {
                        // Keep conflict state visible even if refresh fails.
                    }
                case .offline:
                    loadState = .offline(error.localizedDescription)
                    actionErrorMessage = error.localizedDescription
                    return committedCount
                default:
                    pendingMutations.removeAll { $0.mutationId == mutation.mutationId }
                    actionErrorMessage = error.localizedDescription
                    do {
                        let refreshed = try await client.loadSnapshot()
                        if !Task.isCancelled {
                            applySnapshot(refreshed)
                        }
                    } catch is CancellationError {
                        return committedCount
                    } catch {
                        // Ignore refresh error after surfacing primary error.
                    }
                }
            } catch {
                actionErrorMessage = error.localizedDescription
            }
        }
        return committedCount
    }

    private func cancelSupersededMutations(priorIds: [String], keeping replacementId: String) async throws {
        for priorId in priorIds where priorId != replacementId {
            do {
                try await client.cancelMutation(mutationId: priorId)
            } catch is CancellationError {
                throw CancellationError()
            } catch MemoryDomainError.mutationNotFound, MemoryDomainError.invalidMutationTransition {
                // Already superseded/cancelled atomically by the client store.
            } catch {
                actionErrorMessage = error.localizedDescription
            }
            pendingMutations.removeAll { $0.mutationId == priorId }
            if undoToast?.mutationId == priorId {
                undoToast = nil
            }
        }
    }

    private func upsertPendingMutation(_ mutation: PendingMemoryMutation) {
        pendingMutations.removeAll { $0.entryId == mutation.entryId || $0.mutationId == mutation.mutationId }
        conflictedMutations.removeAll { $0.entryId == mutation.entryId }
        pendingMutations.append(mutation)
    }

    private func deduplicatedPendingMutations(_ mutations: [PendingMemoryMutation]) -> [PendingMemoryMutation] {
        var latestByEntry: [String: PendingMemoryMutation] = [:]
        for mutation in mutations {
            latestByEntry[mutation.entryId] = mutation
        }
        return latestByEntry.values.sorted { lhs, rhs in
            if lhs.queuedAtMs != rhs.queuedAtMs {
                return lhs.queuedAtMs < rhs.queuedAtMs
            }
            return lhs.mutationId < rhs.mutationId
        }
    }

    private func applySnapshot(_ snapshot: MemorySnapshot) {
        entries = snapshot.entries
        pendingMutations = deduplicatedPendingMutations(snapshot.pendingMutations)
        searchState.incomplete = snapshot.incomplete
        searchState.incompleteReason = snapshot.incompleteReason
        if let pending = pendingDeleteConfirmation,
           !snapshot.entries.contains(where: { $0.entryId == pending.entryId && $0.revision == pending.expectedRevision })
        {
            pendingDeleteConfirmation = nil
        }
        if pendingMutations.isEmpty {
            pendingFlushConfirmation = nil
        }
    }
}
