import Foundation

/// Names the subscription a feed was opened under, so an error that arrives before the feed's first frame finds its thread.
protocol NativeTopicSubscriptionIDBridge: AnyObject, Sendable {
    /// `paramsJSON` is the exact text the feed was opened with.
    func subscriptionID(environmentID: String, topic: String, paramsJSON: String?) -> String?
}

extension LiveGoatCoreClient {
    /// Opens the live feed of a thread anew. The host sends the text written so far and the running items only when a
    /// subscription starts, and the transport drops both while the thread is not on screen, so a screen that comes back needs
    /// this after it claimed the surface. The cursor keeps the replay to the lines that are missing.
    public func renewThreadSubscription(threadID: String, machineID: String?) {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID),
              let socketID = lock.withLock({ socketIDByEnv[target.transportEnvironmentID] }) else { return }
        let environmentID = target.transportEnvironmentID, key = target.subscriptionKey
        publishFocusedThreadSurface(always: true)
        followReplays()
        let opens = threadOpens
        opens.subscriptionOrder.lock()
        defer { opens.subscriptionOrder.unlock() }
        let cursor = opens.cursor(environmentID: environmentID, key: key)
        let isSubscribed = lock.withLock { subscribedThreadsByEnv[environmentID]?.contains(key) == true }
        // The person opened the thread, so an earlier refusal is asked about once more, here or by the page read.
        connectionRecovery.forgetThread(environmentID: environmentID, key: key)
        // A thread that was never followed is subscribed by its page read, so the replay does not share the socket with the page.
        guard isSubscribed || cursor != nil else { return }
        if isSubscribed { endThreadFeed(environmentID: environmentID, key: key, socketID: socketID) }
        ensureThreadSubscribed(
            environmentID: environmentID, rawThreadID: target.wireThreadID, remoteMachineWire: target.remoteMachineWire,
            afterFirstPage: true, cursor: cursor
        )
    }

    /// Tells the host to stop a feed and forgets it, so that the thread can subscribe again. `sentParamsJSON` is used when the
    /// client did not note what it sent.
    func endThreadFeed(environmentID: String, key: String, socketID: String, topic: String = "subscribe_thread", sentParamsJSON: String? = nil) {
        guard lock.withLock({ () -> Bool in
            guard socketIDByEnv[environmentID] == socketID else { return false }
            subscribedThreadsByEnv[environmentID]?.remove(key)
            return true
        }) else { return }
        guard let sent = forgetThreadFeed(environmentID: environmentID, key: key) ?? sentParamsJSON else { return }
        do {
            try (bridge as? any NativeTopicUnsubscribeBridge)?.unsubscribeTopic(
                socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: sent
            )
        } catch {
            GoatCoreLog.warning("unsubscribe failed env=\(environmentID) thread=\(key): \(error)")
        }
    }

    /// Drops what is known about an open feed and returns the parameters it was opened with. The cursor stays.
    @discardableResult
    func forgetThreadFeed(environmentID: String, key: String) -> String? {
        threadOpens.endReplay(environmentID: environmentID, key: key)
        threadStreams.forget(environmentID: environmentID, key: key)
        return threadOpens.takeFeed(environmentID: environmentID, key: key)
    }

    /// Right after a feed was opened on `socketID`.
    func noteThreadFeed(environmentID: String, key: String, socketID: String, sentParamsJSON: String) {
        threadOpens.noteFeed(environmentID: environmentID, key: key, sentParamsJSON: sentParamsJSON)
        guard let subID = (bridge as? any NativeTopicSubscriptionIDBridge)?.subscriptionID(
            environmentID: environmentID, topic: "subscribe_thread", paramsJSON: sentParamsJSON
        ) else { return threadStreams.forget(environmentID: environmentID, key: key) }
        threadStreams.note(subID, environmentID: environmentID, key: key, socketID: socketID, isFromBridge: true)
    }

    /// Keeps the position of a feed from its frames.
    func followCursor(_ event: NormalizedHostFrameEvent) {
        guard let threadID = event.threadID else { return }
        let environmentID = event.environmentID
        let nodeID = event.machineNodeID.flatMap { $0 == environmentID ? nil : $0 }
        let key = Self.threadSubscriptionKey(rawThreadID: threadID, remoteNodeID: nodeID)
        switch event.kind {
        case .threadCaughtUp:
            threadOpens.setCursor(ThreadFeedCursor(caughtUpFrame: event.rawJSON), environmentID: environmentID, key: key)
        case .threadReset:
            threadOpens.setCursor(nil, environmentID: environmentID, key: key)
        case .threadEvent, .threadEventBatch:
            if let seq = event.sequence { threadOpens.advanceCursor(to: seq, environmentID: environmentID, key: key) }
        default:
            break
        }
    }
}
