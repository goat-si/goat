import Foundation

/// Demo thread list state for `PreviewGoatCoreClient` (SwiftUI previews and the DEBUG preview demo launch),
/// so the preview shows the Working, Snoozed and Settled shelves and the full row menus.
/// Kept beside the client in a side table because an extension cannot add stored properties. An entry holds its
/// client weakly, so a new client at a freed client's address never inherits that client's state.
final class PreviewThreadListState: @unchecked Sendable {
    private struct Entry {
        weak var client: PreviewGoatCoreClient?
        let state: PreviewThreadListState
    }

    private static let registryLock = NSLock()
    nonisolated(unsafe) private static var registry: [ObjectIdentifier: Entry] = [:]

    static func state(for client: PreviewGoatCoreClient) -> PreviewThreadListState {
        state(forKey: ObjectIdentifier(client), client: client)
    }

    /// The lookup behind `state(for:)`, with the key apart so a test can present a client under a freed client's key.
    static func state(forKey key: ObjectIdentifier, client: PreviewGoatCoreClient) -> PreviewThreadListState {
        registryLock.withLock {
            if let entry = registry[key], entry.client === client { return entry.state }
            registry = registry.filter { $0.value.client != nil }
            let created = PreviewThreadListState()
            registry[key] = Entry(client: client, state: created)
            return created
        }
    }

    let lock = NSLock()
    var lifecycles: [String: ThreadListLifecycle] = [
        "thr-pen-route": ThreadListLifecycle(settled: true),
        "thr-page2-markdown": ThreadListLifecycle(snoozedUntil: Date().addingTimeInterval(3 * 3600)),
        "thr-page2-push": ThreadListLifecycle(isWorking: true, branch: "main", canMarkUnread: true),
    ]
    /// Every visit the preview host received, in order.
    var visits: [(threadID: String, visitedAt: Date?)] = []
}

extension PreviewGoatCoreClient: ThreadListActionsClient {
    private var listState: PreviewThreadListState { .state(for: self) }

    private static let demoCapabilities: ThreadListCapabilities = [.settlement, .snooze, .pinning, .autoSettleOptOut]

    public func loadThreadListLifecycle(threadIDs: [String]) async throws -> ThreadListLifecycleSnapshot {
        try checkForcedError()
        let machineIDs = lock.withLock { snapshot.machines.map(\.id) }
        let now = Date()
        let presets = [
            ThreadListSnoozePreset(id: "in-3-hours", label: "In 3 hours", whenLabel: Self.time(now.addingTimeInterval(3 * 3600)),
                                   until: now.addingTimeInterval(3 * 3600)),
            ThreadListSnoozePreset(id: "tomorrow", label: "Tomorrow", whenLabel: "9:00",
                                   until: Calendar.current.date(bySettingHour: 9, minute: 0, second: 0,
                                                                of: now.addingTimeInterval(86_400)) ?? now),
        ]
        return listState.lock.withLock {
            ThreadListLifecycleSnapshot(
                lifecycles: listState.lifecycles.filter { threadIDs.contains($0.key) },
                capabilities: Dictionary(uniqueKeysWithValues: machineIDs.map { ($0, Self.demoCapabilities) }),
                snoozePresets: Dictionary(uniqueKeysWithValues: machineIDs.map { ($0, presets) }),
                calls: [.settle, .unsettle, .snooze, .unsnooze, .rename, .delete, .markRead, .markUnread, .autoSettle],
                softDeleteReceipts: Dictionary(uniqueKeysWithValues: machineIDs.map { ($0, true) })
            )
        }
    }

    private static func time(_ date: Date) -> String {
        date.formatted(date: .omitted, time: .shortened)
    }

    private func update(_ threadID: String, _ change: (inout ThreadListLifecycle) -> Void) throws {
        try checkForcedError()
        listState.lock.withLock {
            var life = listState.lifecycles[threadID] ?? ThreadListLifecycle()
            change(&life)
            listState.lifecycles[threadID] = life
        }
    }

    public func settleThread(threadID: String) async throws { try update(threadID) { $0.settled = true } }
    public func unsettleThread(threadID: String) async throws { try update(threadID) { $0.settled = false } }
    public func snoozeThread(threadID: String, until: Date) async throws { try update(threadID) { $0.snoozedUntil = until } }
    public func unsnoozeThread(threadID: String) async throws { try update(threadID) { $0.snoozedUntil = nil } }
    public func markThreadUnread(threadID: String) async throws { try update(threadID) { $0.canMarkUnread = false } }
    /// The preview host's visit: nothing unseen and no wake (RN `threadEnvironment.visit`).
    public func markThreadRead(threadID: String, visitedAt: Date?) async throws {
        try update(threadID) { $0.isWoke = false }
        listState.lock.withLock { listState.visits.append((threadID, visitedAt)) }
        lock.withLock {
            snapshot = snapshot.replacingThreads(snapshot.threads.map { $0.id == threadID ? $0.withNothingUnseen : $0 })
            page2Threads = page2Threads.map { $0.id == threadID ? $0.withNothingUnseen : $0 }
        }
    }
    public func setThreadAutoSettle(threadID: String, enabled: Bool) async throws {
        try update(threadID) { $0.autoSettleDisabled = !enabled }
    }

    public func renameThread(threadID: String, title: String) async throws {
        try checkForcedError()
        lock.withLock {
            let renamed = snapshot.threads.map { $0.id == threadID ? $0.renamed(title) : $0 }
            snapshot = snapshot.replacingThreads(renamed)
        }
    }

    public func deleteThread(threadID: String) async throws {
        try checkForcedError()
        lock.withLock { snapshot = snapshot.replacingThreads(snapshot.threads.filter { $0.id != threadID }) }
    }

    public func moveThread(threadID: String, direction: ThreadListMoveDirection) async throws {
        throw GoatCoreError.rpcFailure(message: "The preview host cannot arrange threads.")
    }

    public func turnThreadIntoProject(threadID: String) async throws {
        throw GoatCoreError.rpcFailure(message: "The preview host cannot turn threads into projects.")
    }

    public func regenerateThreadTitle(threadID: String) async throws {
        throw GoatCoreError.rpcFailure(message: "The preview host cannot regenerate titles.")
    }
}

extension WorkspaceSnapshot {
    func replacingThreads(_ threads: [ThreadSummary]) -> WorkspaceSnapshot {
        WorkspaceSnapshot(accountInitials: accountInitials, activeMachine: activeMachine, machines: machines, bots: bots,
                          threads: threads, inboxItems: inboxItems, librarySections: librarySections,
                          hasMoreThreads: hasMoreThreads, nextThreadsCursor: nextThreadsCursor)
    }
}

private extension ThreadSummary {
    /// The same thread with nothing unseen; every other field kept.
    var withNothingUnseen: ThreadSummary {
        ThreadSummary(id: id, title: title, projectName: projectName, machineName: machineName, previewText: previewText,
                      runState: runState, unreadCount: 0, isPinned: isPinned, isArchived: isArchived,
                      isOwnedAgent: isOwnedAgent, machineID: machineID, status: status, projectID: projectID,
                      projectTitle: projectTitle, projectWorkspaceRoot: projectWorkspaceRoot, updatedAt: updatedAt,
                      providerID: providerID)
    }
}
