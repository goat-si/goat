import Foundation

/// Thread-safe broker delivering live `terminal_output` / `terminal_exited` / `terminal_resized` /
/// `terminal_status` / `terminal_resume` frames scoped strictly by `subId` (with legacy fallback
/// when `subId` is absent), preserving empty `reset: true` clears and cursor positions across WS drops.
final class LiveTerminalOutputBroker: @unchecked Sendable {
    private enum Sink {
        case data(AsyncThrowingStream<Data, any Error>.Continuation)
        case event(AsyncThrowingStream<LiveTerminalStreamEvent, any Error>.Continuation)
    }

    private struct SubscriptionRecord {
        let subID: String
        let environmentID: String
        let remoteNodeID: String?
        let rawTerminalID: String
        let sink: Sink
        let onCancel: @Sendable () -> Void

        var compositeKey: String {
            LiveTerminalSessionID.compositeKey(
                environmentID: environmentID,
                remoteNodeID: remoteNodeID,
                rawTerminalID: rawTerminalID
            )
        }
    }

    private let lock = NSLock()
    private var subscriptionsBySubID: [String: SubscriptionRecord] = [:]
    private var cursorByCompositeKey: [String: TerminalCursor] = [:]

    func subscribe(
        environmentID: String,
        sessionID: String
    ) -> AsyncThrowingStream<Data, any Error> {
        let subID = "legacy-sub-\(UUID().uuidString)"
        return subscribeData(
            subID: subID,
            environmentID: environmentID,
            remoteNodeID: nil,
            rawTerminalID: sessionID,
            onCancel: {}
        )
    }

    func subscribeData(
        subID: String,
        environmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String,
        onCancel: @escaping @Sendable () -> Void
    ) -> AsyncThrowingStream<Data, any Error> {
        AsyncThrowingStream(bufferingPolicy: .bufferingNewest(256)) { continuation in
            let record = SubscriptionRecord(
                subID: subID,
                environmentID: environmentID,
                remoteNodeID: remoteNodeID,
                rawTerminalID: rawTerminalID,
                sink: .data(continuation),
                onCancel: onCancel
            )
            self.lock.withLock {
                self.subscriptionsBySubID[subID] = record
            }
            continuation.onTermination = { [weak self] _ in
                self?.unsubscribe(subID: subID)
            }
        }
    }

    func subscribeEvents(
        subID: String,
        environmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String,
        onCancel: @escaping @Sendable () -> Void
    ) -> AsyncThrowingStream<LiveTerminalStreamEvent, any Error> {
        AsyncThrowingStream(bufferingPolicy: .bufferingNewest(256)) { continuation in
            let record = SubscriptionRecord(
                subID: subID,
                environmentID: environmentID,
                remoteNodeID: remoteNodeID,
                rawTerminalID: rawTerminalID,
                sink: .event(continuation),
                onCancel: onCancel
            )
            self.lock.withLock {
                self.subscriptionsBySubID[subID] = record
            }
            continuation.onTermination = { [weak self] _ in
                self?.unsubscribe(subID: subID)
            }
        }
    }

    private func unsubscribe(subID: String) {
        let removed: SubscriptionRecord? = lock.withLock {
            subscriptionsBySubID.removeValue(forKey: subID)
        }
        removed?.onCancel()
    }

    func remoteNodeID(forSubID subID: String?) -> String? {
        guard let subID, !subID.isEmpty else { return nil }
        return lock.withLock { subscriptionsBySubID[subID]?.remoteNodeID }
    }

    func recordCursor(
        environmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String,
        cursor: TerminalCursor
    ) {
        let key = LiveTerminalSessionID.compositeKey(
            environmentID: environmentID,
            remoteNodeID: remoteNodeID,
            rawTerminalID: rawTerminalID
        )
        lock.withLock {
            cursorByCompositeKey[key] = cursor
        }
    }

    func savedCursor(
        environmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String
    ) -> TerminalCursor? {
        let key = LiveTerminalSessionID.compositeKey(
            environmentID: environmentID,
            remoteNodeID: remoteNodeID,
            rawTerminalID: rawTerminalID
        )
        return lock.withLock { cursorByCompositeKey[key] }
    }

    func forgetCursor(
        environmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String
    ) {
        let key = LiveTerminalSessionID.compositeKey(
            environmentID: environmentID,
            remoteNodeID: remoteNodeID,
            rawTerminalID: rawTerminalID
        )
        lock.withLock {
            _ = cursorByCompositeKey.removeValue(forKey: key)
        }
    }

    func publishOutput(
        subID: String? = nil,
        environmentID: String,
        sessionID: String,
        data: Data,
        reset: Bool,
        gap: Bool = false,
        cursor: TerminalCursor? = nil
    ) {
        let shouldReset = reset || (gap && !data.isEmpty)
        guard shouldReset || !data.isEmpty else { return }
        let targets: [SubscriptionRecord] = lock.withLock {
            let matched = matchingLocked(subID: subID, environmentID: environmentID, rawTerminalID: sessionID)
            if let cursor {
                if matched.isEmpty {
                    let key = LiveTerminalSessionID.compositeKey(
                        environmentID: environmentID,
                        remoteNodeID: nil,
                        rawTerminalID: sessionID
                    )
                    cursorByCompositeKey[key] = cursor
                } else {
                    for sub in matched {
                        cursorByCompositeKey[sub.compositeKey] = cursor
                    }
                }
            }
            return matched
        }
        for target in targets {
            switch target.sink {
            case .data(let cont):
                if shouldReset {
                    // Empty reset (`terminal_clear`) yields a 0-byte reset marker; reset+replay yields
                    // the 0-byte reset marker followed by the replay bytes so nothing is ever dropped.
                    cont.yield(Data())
                    if !data.isEmpty {
                        cont.yield(data)
                    }
                } else {
                    cont.yield(data)
                }
            case .event(let cont):
                cont.yield(.output(data: data, reset: shouldReset))
            }
        }
    }

    func publishLifecycle(
        subID: String? = nil,
        environmentID: String,
        sessionID: String,
        event: LiveTerminalLifecycleEvent
    ) {
        let targets: [SubscriptionRecord] = lock.withLock {
            matchingLocked(subID: subID, environmentID: environmentID, rawTerminalID: sessionID)
        }
        for target in targets {
            if case .event(let cont) = target.sink {
                cont.yield(.lifecycle(event))
            }
        }
    }

    /// Removes a subscription without clearing its saved resume cursor (used when a reconnect
    /// `sendRawText` fails so the subsequent retry still resumes from the last delivered position).
    func cancelSubscriptionWithoutClearingCursor(subID: String) {
        let removed: SubscriptionRecord? = lock.withLock {
            subscriptionsBySubID.removeValue(forKey: subID)
        }
        guard let removed else { return }
        switch removed.sink {
        case .data(let cont): cont.finish()
        case .event(let cont): cont.finish()
        }
    }

    /// Surfaces a subscription-scoped `HostFrame::Error` (e.g. when `core_disconnected` permanently
    /// gives up) to the matching terminal subscriber and closes that subscription.
    func failSubscription(subID: String, environmentID: String, message: String) {
        let removed: SubscriptionRecord? = lock.withLock {
            guard let existing = subscriptionsBySubID[subID],
                  existing.environmentID == environmentID else {
                return nil
            }
            subscriptionsBySubID.removeValue(forKey: subID)
            cursorByCompositeKey.removeValue(forKey: existing.compositeKey)
            return existing
        }
        guard let removed else { return }
        let error = GoatCoreError.rpcFailure(message: message)
        switch removed.sink {
        case .data(let cont): cont.finish(throwing: error)
        case .event(let cont): cont.finish(throwing: error)
        }
    }

    func finishSession(subID: String? = nil, environmentID: String, sessionID: String) {
        let targets: [SubscriptionRecord] = lock.withLock {
            let matched = matchingLocked(subID: subID, environmentID: environmentID, rawTerminalID: sessionID)
            for sub in matched {
                subscriptionsBySubID.removeValue(forKey: sub.subID)
                cursorByCompositeKey.removeValue(forKey: sub.compositeKey)
            }
            // Only clear the local (`remoteNodeID: nil`) fallback cursor when `subID` is absent
            // so a remote peer's `t1` exit never clobbers a local machine's `t1` resume cursor.
            if subID == nil {
                let fallbackKey = LiveTerminalSessionID.compositeKey(
                    environmentID: environmentID,
                    remoteNodeID: nil,
                    rawTerminalID: sessionID
                )
                cursorByCompositeKey.removeValue(forKey: fallbackKey)
            }
            return matched
        }
        for target in targets {
            switch target.sink {
            case .data(let cont): cont.finish()
            case .event(let cont): cont.finish()
            }
        }
    }

    /// Socket dropped: fail active subscribers with a recoverable disconnect error while keeping
    /// saved cursors so `TerminalOutputSubscription` can resubscribe with `after: cursor` on reconnect.
    func clearEnvironment(_ environmentID: String) {
        let targets: [SubscriptionRecord] = lock.withLock {
            var removed: [SubscriptionRecord] = []
            for key in Array(subscriptionsBySubID.keys) {
                if subscriptionsBySubID[key]?.environmentID == environmentID,
                   let rec = subscriptionsBySubID.removeValue(forKey: key) {
                    removed.append(rec)
                }
            }
            return removed
        }
        for target in targets {
            switch target.sink {
            case .data(let cont):
                cont.finish()
            case .event(let cont):
                cont.yield(.lifecycle(.transportDisconnected))
                cont.finish(throwing: LiveTerminalStreamDisconnectError.transportDisconnected)
            }
        }
    }

    func finishAll() {
        let targets: [SubscriptionRecord] = lock.withLock {
            let all = Array(subscriptionsBySubID.values)
            subscriptionsBySubID.removeAll()
            cursorByCompositeKey.removeAll()
            return all
        }
        for target in targets {
            switch target.sink {
            case .data(let cont): cont.finish()
            case .event(let cont): cont.finish()
            }
        }
    }

    private func matchingLocked(
        subID: String?,
        environmentID: String,
        rawTerminalID: String
    ) -> [SubscriptionRecord] {
        if let subID, !subID.isEmpty {
            guard let exact = subscriptionsBySubID[subID],
                  exact.environmentID == environmentID else {
                return []
            }
            return [exact]
        }
        return subscriptionsBySubID.values.filter {
            $0.environmentID == environmentID && $0.rawTerminalID == rawTerminalID
        }
    }
}
