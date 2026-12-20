import Foundation

/// Live peer machine record projected from `HostFrame::Fleet` / `fleet_delta` for Hub Nodes and Terminal Launcher.
struct LiveHubFleetNodeRecord: Sendable, Equatable {
    let nodeID: String
    let name: String
    let isOnline: Bool
    let isHub: Bool
    let transportSummary: String?
    let routesSummary: String?
    let lastSeenText: String?
    let classBadges: [String]
    let facts: [String]
    let missingCLIs: [String]
    let childOptIn: Bool?
    let removable: Bool
}

/// Thread-safe broker delivering live `terminal_output` / `terminal_exited` frames to `subscribeTerminalOutput`.
final class LiveTerminalOutputBroker: @unchecked Sendable {
    private let lock = NSLock()
    private var continuationsBySession: [String: [UUID: AsyncThrowingStream<Data, any Error>.Continuation]] = [:]
    private var recentBufferBySession: [String: [Data]] = [:]

    func subscribe(sessionID: String) -> AsyncThrowingStream<Data, any Error> {
        let token = UUID()
        return AsyncThrowingStream(bufferingPolicy: .bufferingNewest(256)) { continuation in
            let buffered: [Data] = self.lock.withLock {
                var map = self.continuationsBySession[sessionID] ?? [:]
                map[token] = continuation
                self.continuationsBySession[sessionID] = map
                return self.recentBufferBySession[sessionID] ?? []
            }
            for chunk in buffered {
                continuation.yield(chunk)
            }
            continuation.onTermination = { [weak self] _ in
                self?.unsubscribe(sessionID: sessionID, token: token)
            }
        }
    }

    private func unsubscribe(sessionID: String, token: UUID) {
        lock.withLock {
            continuationsBySession[sessionID]?.removeValue(forKey: token)
            if continuationsBySession[sessionID]?.isEmpty == true {
                continuationsBySession.removeValue(forKey: sessionID)
            }
        }
    }

    func publishOutput(sessionID: String, data: Data, reset: Bool) {
        let targets: [AsyncThrowingStream<Data, any Error>.Continuation] = lock.withLock {
            if reset {
                recentBufferBySession[sessionID] = data.isEmpty ? [] : [data]
            } else if !data.isEmpty {
                var arr = recentBufferBySession[sessionID] ?? []
                arr.append(data)
                if arr.count > 64 { arr.removeFirst(arr.count - 64) }
                recentBufferBySession[sessionID] = arr
            }
            return Array((continuationsBySession[sessionID] ?? [:]).values)
        }
        guard !data.isEmpty else { return }
        for cont in targets {
            cont.yield(data)
        }
    }

    func finishSession(sessionID: String) {
        let targets: [AsyncThrowingStream<Data, any Error>.Continuation] = lock.withLock {
            let existing = continuationsBySession.removeValue(forKey: sessionID) ?? [:]
            recentBufferBySession.removeValue(forKey: sessionID)
            return Array(existing.values)
        }
        for cont in targets {
            cont.finish()
        }
    }

    func finishAll() {
        let targets: [AsyncThrowingStream<Data, any Error>.Continuation] = lock.withLock {
            let all = continuationsBySession.values.flatMap(\.values)
            continuationsBySession.removeAll()
            recentBufferBySession.removeAll()
            return Array(all)
        }
        for cont in targets {
            cont.finish()
        }
    }
}

/// Thread-safe broker delivering live `board_snapshot` / `board_event` / `board_changed` frames to `LiveThreadBoardService`.
final class LiveBoardEventBroker: @unchecked Sendable {
    private let lock = NSLock()
    private var snapshotByBoardID: [String: String] = [:]
    private var boardIDByThreadKey: [String: String] = [:]
    private var subscribersByBoardID: [String: [UUID: AsyncStream<String>.Continuation]] = [:]

    func recordFrame(environmentID: String, frameType: String, root: [String: Any]) {
        let encoded = LiveGoatCoreClientProjections.encodeJSON(root)
        let boardID = (root["boardId"] as? String)
            ?? ((root["board"] as? [String: Any])?["boardId"] as? String)
            ?? ""
        let ownerThreadID = (root["threadId"] as? String)
            ?? ((root["board"] as? [String: Any])?["ownerThreadId"] as? String)
            ?? ((root["board"] as? [String: Any])?["threadId"] as? String)
        guard !boardID.isEmpty else { return }
        let targets: [AsyncStream<String>.Continuation] = lock.withLock {
            if frameType == "board_snapshot" || root["board"] != nil {
                snapshotByBoardID[boardID] = encoded
            }
            if let ownerThreadID, !ownerThreadID.isEmpty {
                boardIDByThreadKey["\(environmentID)::\(ownerThreadID)"] = boardID
            }
            return Array((subscribersByBoardID[boardID] ?? [:]).values)
        }
        for cont in targets {
            cont.yield(encoded)
        }
    }

    func cachedBoardID(environmentID: String, rawThreadID: String) -> String? {
        lock.withLock { boardIDByThreadKey["\(environmentID)::\(rawThreadID)"] }
    }

    func cachedSnapshotJSON(boardID: String) -> String? {
        lock.withLock { snapshotByBoardID[boardID] }
    }

    func subscribe(boardID: String) -> AsyncStream<String> {
        let token = UUID()
        return AsyncStream(bufferingPolicy: .bufferingNewest(64)) { continuation in
            let initial: String? = self.lock.withLock {
                var map = self.subscribersByBoardID[boardID] ?? [:]
                map[token] = continuation
                self.subscribersByBoardID[boardID] = map
                return self.snapshotByBoardID[boardID]
            }
            if let initial {
                continuation.yield(initial)
            }
            continuation.onTermination = { [weak self] _ in
                self?.unsubscribe(boardID: boardID, token: token)
            }
        }
    }

    private func unsubscribe(boardID: String, token: UUID) {
        lock.withLock {
            subscribersByBoardID[boardID]?.removeValue(forKey: token)
            if subscribersByBoardID[boardID]?.isEmpty == true {
                subscribersByBoardID.removeValue(forKey: boardID)
            }
        }
    }
}

/// Thread-safe broker delivering live `git_action_progress` frames during `git_run_action`.
final class LiveGitProgressBroker: @unchecked Sendable {
    private let lock = NSLock()
    private var handlersByThreadKey: [String: [UUID: @Sendable (ThreadGitActionProgressEvent) -> Void]] = [:]

    func register(
        environmentID: String,
        rawThreadID: String,
        handler: @escaping @Sendable (ThreadGitActionProgressEvent) -> Void
    ) -> UUID {
        let token = UUID()
        let key = "\(environmentID)::\(rawThreadID)"
        lock.withLock {
            var map = handlersByThreadKey[key] ?? [:]
            map[token] = handler
            handlersByThreadKey[key] = map
        }
        return token
    }

    func unregister(environmentID: String, rawThreadID: String, token: UUID) {
        let key = "\(environmentID)::\(rawThreadID)"
        lock.withLock {
            handlersByThreadKey[key]?.removeValue(forKey: token)
            if handlersByThreadKey[key]?.isEmpty == true {
                handlersByThreadKey.removeValue(forKey: key)
            }
        }
    }

    func publish(environmentID: String, root: [String: Any]) {
        let rawThreadID = (root["threadId"] as? String) ?? ""
        let key = "\(environmentID)::\(rawThreadID)"
        let handlers: [@Sendable (ThreadGitActionProgressEvent) -> Void] = lock.withLock {
            if !rawThreadID.isEmpty, let matched = handlersByThreadKey[key] {
                return Array(matched.values)
            }
            return handlersByThreadKey
                .filter { $0.key.hasPrefix("\(environmentID)::") }
                .values
                .flatMap(\.values)
        }
        guard !handlers.isEmpty else { return }
        let kind = ((root["kind"] as? String) ?? (root["event"] as? String) ?? "").lowercased()
        let event: ThreadGitActionProgressEvent?
        switch kind {
        case "phase_started", "phase":
            let label = (root["label"] as? String) ?? (root["phase"] as? String) ?? "Working…"
            event = .phaseStarted(label: label)
        case "hook_started":
            let name = (root["hookName"] as? String) ?? (root["hook"] as? String) ?? "hook"
            event = .hookStarted(hookName: name)
        case "hook_output":
            let text = (root["text"] as? String) ?? (root["chunk"] as? String) ?? ""
            event = text.isEmpty ? nil : .hookOutput(text: text)
        case "hook_finished":
            event = .hookFinished
        default:
            event = nil
        }
        if let event {
            for handler in handlers { handler(event) }
        }
    }
}
