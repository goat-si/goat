import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The side chat opened last for each main thread, while the app runs. After a restart the cards decide.
final class LastSideChats: @unchecked Sendable {
    private struct Entry { var thread: ThreadSummary, hadCard: Bool }
    private let lock = NSLock()
    private var entries: [String: Entry] = [:]

    func opened(_ thread: ThreadSummary, of parent: String, hadCard: Bool) {
        lock.withLock { entries[parent] = Entry(thread: thread, hadCard: hadCard || (entries[parent].map { $0.hadCard && $0.thread.id == thread.id } ?? false)) }
    }

    func last(of parent: String) -> (thread: ThreadSummary, hadCard: Bool)? { lock.withLock { entries[parent].map { ($0.thread, $0.hadCard) } } }

    func forget(_ threadID: String) { lock.withLock { entries = entries.filter { $0.value.thread.id != threadID } } }
}

extension LiveGoatCoreClient {
    /// The side chat "Open side chat" goes back to, or nil when the thread has none. The rule is the core's `resume_side_chat`.
    public func resumableSideChat(threadID: String) -> ThreadSummary? {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: nil) else { return nil }
        let machine = target.logicalEnvironmentID
        let parent = HostScopedThreadID.format(environmentID: machine, threadID: target.wireThreadID)
        func raw(_ id: String) -> String {
            let own = HostScopedThreadID.rawThreadID(from: id)
            return Self.parseRemoteThreadPrefix(own)?.rawThreadID ?? own
        }
        var threads: [String: ThreadSummary] = [:]
        for thread in frames.liveThreads() where thread.sideChatOfThreadID.map(raw) == target.wireThreadID {
            let owner = frames.catalog.transportEnvironmentID(forLocalNodeID: thread.machineID) ?? thread.machineID
            if owner == machine { threads[raw(thread.id)] = thread }
        }
        let cards = threads.map { id, thread in
            FfiSideChatCard(
                id: id, machine: machine, sideChatOf: target.wireThreadID, isArchived: thread.isArchived,
                hasConversation: !thread.previewText.isEmpty || thread.runState != .idle || Self.wasAsked(thread),
                createdMs: thread.createdAt.map { Int64($0.timeIntervalSince1970 * 1000) }
            )
        }
        let last = lastSideChats.last(of: parent)
        guard let id = resumeSideChat(
            parentId: target.wireThreadID, machine: machine, cards: cards,
            last: last.map { FfiLastSideChat(id: raw($0.thread.id), hadCard: $0.hadCard) }
        ), let found = threads[id] ?? last?.thread else { return nil }
        lastSideChats.opened(found, of: parent, hadCard: threads[id] != nil)
        return found
    }

    private static func wasAsked(_ thread: ThreadSummary) -> Bool {
        guard let asked = thread.lastPromptAt else { return false }
        return thread.createdAt.map { asked > $0 } ?? true
    }
}

public extension GoatCoreClientProtocol {
    /// What "Open side chat" and a bare /side open: the side chat the thread has, else a new one.
    func openSideChat(threadID: String) async throws -> ThreadSummary {
        if let existing = resumableSideChat(threadID: threadID) { return existing }
        return try await startSideChat(threadID: threadID, prompt: "")
    }
}
