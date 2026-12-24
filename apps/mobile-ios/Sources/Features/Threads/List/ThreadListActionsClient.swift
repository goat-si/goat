import Foundation

/// The thread list calls the Threads tab needs that `GoatCoreClientProtocol` does not have yet.
/// RN call sites: `useThreadListActions.ts` (settle, unsettle, snooze, unsnooze, delete, rename, mark unread,
/// auto-settle, move), `thread-list-v2-items.tsx:574-600` (mark read on remote rows) and the row menu
/// (turn into project, regenerate title). A client reports which calls it serves in
/// `ThreadListLifecycleSnapshot.calls`; the tab never offers an action whose call is missing.
public protocol ThreadListActionsClient: Sendable {
    func loadThreadListLifecycle(threadIDs: [String]) async throws -> ThreadListLifecycleSnapshot
    func settleThread(threadID: String) async throws
    func unsettleThread(threadID: String) async throws
    func snoozeThread(threadID: String, until: Date) async throws
    func unsnoozeThread(threadID: String) async throws
    func renameThread(threadID: String, title: String) async throws
    func deleteThread(threadID: String) async throws
    func markThreadUnread(threadID: String) async throws
    /// RN `threadEnvironment.visit`; `visitedAt` nil visits now.
    func markThreadRead(threadID: String, visitedAt: Date?) async throws
    /// Marks many threads read; the threads that failed, with their errors.
    func markThreadsRead(threadIDs: [String], visitedAt: Date?) async -> [String: any Error]
    func moveThread(threadID: String, direction: ThreadListMoveDirection) async throws
    func setThreadAutoSettle(threadID: String, enabled: Bool) async throws
    func turnThreadIntoProject(threadID: String) async throws
    func regenerateThreadTitle(threadID: String) async throws
}

extension ThreadListActionsClient {
    public func markThreadsRead(threadIDs: [String], visitedAt: Date?) async -> [String: any Error] {
        await markThreadsReadOneByOne(threadIDs: threadIDs, visitedAt: visitedAt)
    }

    /// One call per thread. A full outbound queue stops the rest: more calls would only fill it again.
    func markThreadsReadOneByOne(threadIDs: [String], visitedAt: Date?) async -> [String: any Error] {
        var failures: [String: any Error] = [:]
        var queueFull: (any Error)?
        for id in threadIDs {
            if let queueFull {
                failures[id] = queueFull
                continue
            }
            do {
                try await markThreadRead(threadID: id, visitedAt: visitedAt)
            } catch {
                failures[id] = error
                if GoatCoreError.isTransportBackpressure(error) { queueFull = error }
            }
        }
        return failures
    }
}

public enum ThreadListClientResolver {
    /// The thread list client behind `client`, or nil when it serves none of these calls.
    public static func resolve(_ client: any GoatCoreClientProtocol) -> (any ThreadListActionsClient)? {
        client as? any ThreadListActionsClient
    }
}

/// The cutover gate wraps every client; it forwards these calls through `CutoverGatedGoatCoreClient.gated`
/// so the gate still runs first. A wrapped client without the protocol reports an empty snapshot.
extension CutoverGatedGoatCoreClient: ThreadListActionsClient {
    private func forward(
        _ operation: String,
        _ body: @escaping @Sendable (any ThreadListActionsClient) async throws -> Void
    ) async throws {
        try await gated(operation) { underlying in
            guard let client = underlying as? any ThreadListActionsClient else {
                throw GoatCoreError.rpcFailure(message: "This machine cannot \(operation) yet.")
            }
            try await body(client)
        }
    }

    public func loadThreadListLifecycle(threadIDs: [String]) async throws -> ThreadListLifecycleSnapshot {
        try await gated("loading the thread list") { underlying in
            guard let client = underlying as? any ThreadListActionsClient else { return .empty }
            return try await client.loadThreadListLifecycle(threadIDs: threadIDs)
        }
    }

    public func settleThread(threadID: String) async throws {
        try await forward("settle threads") { try await $0.settleThread(threadID: threadID) }
    }

    public func unsettleThread(threadID: String) async throws {
        try await forward("un-settle threads") { try await $0.unsettleThread(threadID: threadID) }
    }

    public func snoozeThread(threadID: String, until: Date) async throws {
        try await forward("snooze threads") { try await $0.snoozeThread(threadID: threadID, until: until) }
    }

    public func unsnoozeThread(threadID: String) async throws {
        try await forward("wake threads") { try await $0.unsnoozeThread(threadID: threadID) }
    }

    public func renameThread(threadID: String, title: String) async throws {
        try await forward("rename threads") { try await $0.renameThread(threadID: threadID, title: title) }
    }

    public func deleteThread(threadID: String) async throws {
        try await forward("delete threads") { try await $0.deleteThread(threadID: threadID) }
    }

    public func markThreadUnread(threadID: String) async throws {
        try await forward("mark threads unread") { try await $0.markThreadUnread(threadID: threadID) }
    }

    public func markThreadRead(threadID: String, visitedAt: Date?) async throws {
        try await forward("mark threads read") { try await $0.markThreadRead(threadID: threadID, visitedAt: visitedAt) }
    }

    public func markThreadsRead(threadIDs: [String], visitedAt: Date?) async -> [String: any Error] {
        do {
            return try await gated("mark threads read") { underlying in
                guard let client = underlying as? any ThreadListActionsClient else {
                    throw GoatCoreError.rpcFailure(message: "This machine cannot mark threads read yet.")
                }
                return await client.markThreadsRead(threadIDs: threadIDs, visitedAt: visitedAt)
            }
        } catch {
            return Dictionary(threadIDs.map { ($0, error) }, uniquingKeysWith: { first, _ in first })
        }
    }

    public func moveThread(threadID: String, direction: ThreadListMoveDirection) async throws {
        try await forward("arrange threads") { try await $0.moveThread(threadID: threadID, direction: direction) }
    }

    public func setThreadAutoSettle(threadID: String, enabled: Bool) async throws {
        try await forward("change auto-settle") {
            try await $0.setThreadAutoSettle(threadID: threadID, enabled: enabled)
        }
    }

    public func turnThreadIntoProject(threadID: String) async throws {
        try await forward("turn threads into projects") { try await $0.turnThreadIntoProject(threadID: threadID) }
    }

    public func regenerateThreadTitle(threadID: String) async throws {
        try await forward("regenerate titles") { try await $0.regenerateThreadTitle(threadID: threadID) }
    }
}
