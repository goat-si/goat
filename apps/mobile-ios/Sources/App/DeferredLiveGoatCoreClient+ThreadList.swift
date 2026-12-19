import Foundation

/// Forwards `ThreadListActionsClient` through `DeferredLiveGoatCoreClient` so
/// `CutoverGatedGoatCoreClient` -> `DeferredLiveGoatCoreClient` -> `LiveGoatCoreClient`
/// serves live `#6718` thread-list lifecycle and mutation calls post-cutover.
extension DeferredLiveGoatCoreClient: ThreadListActionsClient {
    func loadThreadListLifecycle(threadIDs: [String]) async throws -> ThreadListLifecycleSnapshot {
        guard let list = resolveForPenPairing() as? any ThreadListActionsClient else { return .empty }
        return try await list.loadThreadListLifecycle(threadIDs: threadIDs)
    }

    func settleThread(threadID: String) async throws {
        guard let list = resolveForPenPairing() as? any ThreadListActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "settleThread")
        }
        try await list.settleThread(threadID: threadID)
    }

    func unsettleThread(threadID: String) async throws {
        guard let list = resolveForPenPairing() as? any ThreadListActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "unsettleThread")
        }
        try await list.unsettleThread(threadID: threadID)
    }

    func snoozeThread(threadID: String, until: Date) async throws {
        guard let list = resolveForPenPairing() as? any ThreadListActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "snoozeThread")
        }
        try await list.snoozeThread(threadID: threadID, until: until)
    }

    func unsnoozeThread(threadID: String) async throws {
        guard let list = resolveForPenPairing() as? any ThreadListActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "unsnoozeThread")
        }
        try await list.unsnoozeThread(threadID: threadID)
    }

    func renameThread(threadID: String, title: String) async throws {
        guard let list = resolveForPenPairing() as? any ThreadListActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "renameThread")
        }
        try await list.renameThread(threadID: threadID, title: title)
    }

    func deleteThread(threadID: String) async throws {
        guard let list = resolveForPenPairing() as? any ThreadListActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "deleteThread")
        }
        try await list.deleteThread(threadID: threadID)
    }

    func markThreadUnread(threadID: String) async throws {
        guard let list = resolveForPenPairing() as? any ThreadListActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "markThreadUnread")
        }
        try await list.markThreadUnread(threadID: threadID)
    }

    func markThreadRead(threadID: String, visitedAt: Date?) async throws {
        guard let list = resolveForPenPairing() as? any ThreadListActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "markThreadRead")
        }
        try await list.markThreadRead(threadID: threadID, visitedAt: visitedAt)
    }

    func moveThread(threadID: String, direction: ThreadListMoveDirection) async throws {
        guard let list = resolveForPenPairing() as? any ThreadListActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "moveThread")
        }
        try await list.moveThread(threadID: threadID, direction: direction)
    }

    func setThreadAutoSettle(threadID: String, enabled: Bool) async throws {
        guard let list = resolveForPenPairing() as? any ThreadListActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "setThreadAutoSettle")
        }
        try await list.setThreadAutoSettle(threadID: threadID, enabled: enabled)
    }

    func turnThreadIntoProject(threadID: String) async throws {
        guard let list = resolveForPenPairing() as? any ThreadListActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "turnThreadIntoProject")
        }
        try await list.turnThreadIntoProject(threadID: threadID)
    }

    func regenerateThreadTitle(threadID: String) async throws {
        guard let list = resolveForPenPairing() as? any ThreadListActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "regenerateThreadTitle")
        }
        try await list.regenerateThreadTitle(threadID: threadID)
    }
}
