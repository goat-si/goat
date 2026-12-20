import Foundation

/// What the demo host remembers about background work: the threads whose work was stopped, and the open
/// subscriptions that hear about it.
final class PreviewBackgroundWorkBacking: @unchecked Sendable {
    private let lock = NSLock()
    private var stoppedThreadIDs: Set<String> = []
    private var listeners: [String: [UUID: AsyncThrowingStream<ThreadBackgroundWork, any Error>.Continuation]] = [:]

    func isStopped(_ threadID: String) -> Bool { lock.withLock { stoppedThreadIDs.contains(threadID) } }

    func add(_ continuation: AsyncThrowingStream<ThreadBackgroundWork, any Error>.Continuation, for threadID: String) -> UUID {
        let id = UUID()
        lock.withLock { listeners[threadID, default: [:]][id] = continuation }
        return id
    }

    func remove(_ id: UUID, for threadID: String) {
        _ = lock.withLock { listeners[threadID]?.removeValue(forKey: id) }
    }

    /// Marks the thread's work stopped and tells every open subscription, as the host's next update would.
    func stop(_ threadID: String, update: ThreadBackgroundWork) {
        let open = lock.withLock { () -> [AsyncThrowingStream<ThreadBackgroundWork, any Error>.Continuation] in
            stoppedThreadIDs.insert(threadID)
            return Array((listeners[threadID] ?? [:]).values)
        }
        for continuation in open { continuation.yield(update) }
    }
}

extension PreviewGoatCoreClient {
    /// One demo thread has background work (a subagent, a command and a PR watch); every other thread has none, so the
    /// demo shows the background status in one place. The thread has no pending approval or question, which would take
    /// the status's place, and no other thread on its machine for the subagent to open. The subscription stays open
    /// and reports a Stop the way the host does, with an update that no longer lists the stopped work.
    public func subscribeThreadBackgroundWork(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadBackgroundWork, any Error> {
        AsyncThrowingStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            if let forcedError { continuation.finish(throwing: forcedError); return }
            let id = backgroundWork.add(continuation, for: threadID)
            continuation.onTermination = { [backgroundWork] _ in backgroundWork.remove(id, for: threadID) }
            continuation.yield(previewBackgroundWork(threadID: threadID))
        }
    }

    static let backgroundWorkDemoThreadID = "thr-ci-nightly"

    private func previewBackgroundWork(threadID: String) -> ThreadBackgroundWork {
        let listed = threadID == Self.backgroundWorkDemoThreadID && !backgroundWork.isStopped(threadID)
        let items: [ThreadBackgroundWork.Item] = listed ? [
            .init(taskID: "agent", kind: .subagent, label: "Inspect sources", description: "Inspect sources",
                  childThreadID: nil, waiting: true),
            .init(taskID: "command", kind: .command, label: "git status", description: "git status", childThreadID: nil, waiting: false),
            .init(taskID: "pull-request-watch:github.com/goat-si/pen#6540", kind: .monitor, label: "PR #6540 checks",
                  description: "PR #6540 checks", childThreadID: nil, waiting: true),
        ] : []
        return .init(items: items, parentBusy: false, canOperateThread: true)
    }

    /// Stops the thread only on the machine that named it; a thread of another machine fails like the host would.
    /// In the demo launch the call takes a moment, as a host round trip does, so "Stopping..." can be seen; the
    /// cleared work then arrives as a subscription update.
    public func interruptThreadTurn(environmentID: String, threadID: String) async throws {
        _ = try await loadThreadDetail(threadID: threadID, machineID: environmentID.isEmpty ? nil : environmentID)
        _ = try await stopThreadRun(threadID: threadID)
        try await previewDemoPause(.seconds(1.5))
        backgroundWork.stop(threadID, update: .init(items: [], parentBusy: false, canOperateThread: true))
        // The host interrupts the turn's agents with it, so an open Agents list stops showing them as working.
        agentChildren.publish(previewAgentRoster(environmentID: environmentID, threadID: threadID), for: threadID)
    }

    /// A pause only in the demo launch; tests and previews run without the launch argument and return at once.
    func previewDemoPause(_ duration: Duration, arguments: [String] = ProcessInfo.processInfo.arguments) async throws {
        #if DEBUG
        if arguments.contains("-goat-preview-demo") { // GoatPreviewDemoLaunch.argument; Protocols stays free of App types
            try await Task.sleep(for: duration)
        }
        #endif
    }
}
