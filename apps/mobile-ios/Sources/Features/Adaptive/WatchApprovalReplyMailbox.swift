// Pending Watch approval replies.
// Port of origin/goat2:apps/mobile/modules/goat-watch-bridge/ios/GoatWatchBridgeModule.swift
// (buffered transferUserInfo, sendMessage reply handlers, destroy answers).
// Kept off the iOS-only WatchConnectivity driver so macOS tests can run it.

import Foundation

@MainActor
public final class WatchApprovalReplyMailbox {
    public nonisolated static let maxBufferedUserInfoReplies = 32
    public nonisolated static let approvalReplyTimeout: TimeInterval = 12

    private static let destroyedAnswer: [String: Any] = [
        "accepted": false,
        "status": "module_destroyed",
        "retryable": true,
    ]
    private static let noListenerAnswer: [String: Any] = [
        "accepted": false,
        "status": "no_listener",
        "retryable": true,
    ]

    nonisolated private let replies = WatchPendingReplyStore()
    private var listener: (@MainActor (WatchIncomingReply) -> Void)?
    private var buffered: [[String: Any]] = []

    public init() {}

    deinit {
        replies.destroy()
    }

    public var bufferedCount: Int { buffered.count }

    public func receiveUserInfo(_ payload: [String: Any]) {
        guard !replies.isDestroyed else { return }
        if let listener {
            listener(WatchIncomingReply(payload: payload, transport: .backgroundUserInfo))
            return
        }
        if buffered.count >= Self.maxBufferedUserInfoReplies {
            buffered.removeFirst()
        }
        buffered.append(payload)
    }

    public func setListener(_ listener: (@MainActor (WatchIncomingReply) -> Void)?) {
        guard !replies.isDestroyed else {
            self.listener = nil
            return
        }
        self.listener = listener
        guard let listener else { return }
        let queued = buffered
        buffered.removeAll()
        for payload in queued {
            listener(WatchIncomingReply(payload: payload, transport: .backgroundUserInfo))
        }
    }

    public func receiveInteractive(
        _ payload: [String: Any],
        reply: @escaping @Sendable ([String: Any]) -> Void,
        makeTimeout: @escaping (@escaping @Sendable () -> Void) -> DispatchWorkItem = { body in
            DispatchWorkItem { body() }
        },
        arm: @escaping (DispatchWorkItem) -> Void = { item in
            DispatchQueue.main.asyncAfter(
                deadline: .now() + WatchApprovalReplyMailbox.approvalReplyTimeout,
                execute: item
            )
        }
    ) {
        if replies.isDestroyed {
            reply(Self.destroyedAnswer)
            return
        }
        guard listener != nil else {
            reply(Self.noListenerAnswer)
            return
        }
        let replyID = UUID().uuidString
        let timeout = makeTimeout { [replies] in
            replies.fireTimeout(replyID)
        }
        guard replies.track(replyID, handler: reply, timeout: timeout) else {
            timeout.cancel()
            reply(Self.destroyedAnswer)
            return
        }
        arm(timeout)
        var enriched = payload
        enriched["replyId"] = replyID
        listener?(WatchIncomingReply(payload: enriched, transport: .interactiveMessage))
    }

    @discardableResult
    public func acknowledge(replyID: String, accepted: Bool, status: String) -> Bool {
        replies.acknowledge(replyID: replyID, accepted: accepted, status: status)
    }

    public func invalidate() {
        listener = nil
        buffered.removeAll()
        replies.destroy()
    }
}

private final class WatchPendingReplyStore: @unchecked Sendable {
    private let lock = NSLock()
    private var destroyed = false
    private var handlers: [String: @Sendable ([String: Any]) -> Void] = [:]
    private var timeouts: [String: DispatchWorkItem] = [:]

    var isDestroyed: Bool {
        lock.lock()
        defer { lock.unlock() }
        return destroyed
    }

    func track(
        _ replyID: String,
        handler: @escaping @Sendable ([String: Any]) -> Void,
        timeout: DispatchWorkItem
    ) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if destroyed { return false }
        handlers[replyID] = handler
        timeouts[replyID] = timeout
        return true
    }

    func fireTimeout(_ replyID: String) {
        lock.lock()
        timeouts[replyID] = nil
        let handler = handlers.removeValue(forKey: replyID)
        lock.unlock()
        handler?(["accepted": false, "status": "timeout", "retryable": true])
    }

    func acknowledge(replyID: String, accepted: Bool, status: String) -> Bool {
        lock.lock()
        let timeout = timeouts.removeValue(forKey: replyID)
        let handler = handlers.removeValue(forKey: replyID)
        lock.unlock()
        timeout?.cancel()
        guard let handler else { return false }
        handler([
            "accepted": accepted,
            "status": status,
            "retryable": !accepted && status == "failed",
        ])
        return true
    }

    func destroy() {
        lock.lock()
        if destroyed {
            lock.unlock()
            return
        }
        destroyed = true
        let pendingTimeouts = timeouts
        let pendingHandlers = handlers
        timeouts.removeAll()
        handlers.removeAll()
        lock.unlock()
        for item in pendingTimeouts.values {
            item.cancel()
        }
        let answer: [String: Any] = ["accepted": false, "status": "module_destroyed", "retryable": true]
        for handler in pendingHandlers.values {
            handler(answer)
        }
    }
}
