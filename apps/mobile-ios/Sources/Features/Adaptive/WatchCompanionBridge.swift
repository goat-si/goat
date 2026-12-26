// Watch session state, session driver, incoming reply, and companion bridge.
// Port of origin/goat2:apps/mobile/src/features/watch/watchCompanionBridge.ts
// and origin/goat2:apps/mobile/src/features/watch/watchSyncIntervals.ts.

import Foundation

public struct WatchIncomingReply: @unchecked Sendable {
    public var payload: [String: Any]
    /// Transport provenance set exclusively by iOS `WatchConnectivitySessionDriver` / `WatchApprovalReplyMailbox`.
    public var transport: WatchReplyTransport

    public var replyID: String? {
        guard let raw = payload["replyId"] as? String, !raw.isEmpty else { return nil }
        return raw
    }

    public init(payload: [String: Any], transport: WatchReplyTransport = .interactiveMessage) {
        self.payload = payload
        self.transport = transport
    }
}

// MARK: - Watch companion bridge

public struct WatchSessionState: Equatable, Sendable {
    public var supported: Bool
    public var paired: Bool
    public var watchAppInstalled: Bool
    public var reachable: Bool

    public init(supported: Bool, paired: Bool, watchAppInstalled: Bool, reachable: Bool = false) {
        self.supported = supported
        self.paired = paired
        self.watchAppInstalled = watchAppInstalled
        self.reachable = reachable
    }
}

@MainActor
public protocol WatchSessionDriving: AnyObject {
    var isSupported: Bool { get }
    func sessionState() async -> WatchSessionState
    func updateApplicationContext(_ json: String) async -> Bool
    func setApprovalReplyListener(_ listener: (@MainActor (WatchIncomingReply) -> Void)?)
    func acknowledgeApprovalReply(replyID: String, accepted: Bool, status: String) async
    func invalidate()
}

@MainActor
public final class GoatWatchCompanionBridge {
    private let driver: any WatchSessionDriving
    private let scheduler: any GoatTimerScheduling
    private let now: @MainActor () -> Date
    private let isLowPowerMode: @MainActor () -> Bool

    private var disposed = false
    private var lastPushedAt: Date?
    private var lastPushedJson: String?
    private var pendingSnapshot: WatchSnapshotInput?
    private var pendingTimer: GoatScheduledTimer?
    private var pushTasks: [Task<Void, Never>] = []
    private var replyTasks: [Task<Void, Never>] = []
    private var onOutcome: (@MainActor (WatchApprovalReplyOutcome) -> Void)?

    public init(
        driver: any WatchSessionDriving,
        scheduler: any GoatTimerScheduling,
        now: @escaping @MainActor () -> Date,
        isLowPowerMode: @escaping @MainActor () -> Bool
    ) {
        self.driver = driver
        self.scheduler = scheduler
        self.now = now
        self.isLowPowerMode = isLowPowerMode
    }

    public func syncSnapshot(_ snapshot: WatchSnapshotInput) async -> Bool {
        if disposed || !driver.isSupported {
            return false
        }
        let encoded = WatchApplicationContext.encode(snapshot)
        if encoded.json == lastPushedJson, pendingSnapshot == nil {
            return false
        }
        let hasUrgent = snapshot.pendingApprovalCount > 0 || snapshot.items.contains { Self.isUrgent($0.phase) }
        let minInterval = isLowPowerMode() ? WatchSyncIntervals.lowPower : WatchSyncIntervals.minimum
        if hasUrgent || lastPushedAt == nil || elapsed(since: lastPushedAt) >= minInterval {
            cancelPendingTimer()
            pendingSnapshot = nil
            return await pushNow(snapshot)
        }
        pendingSnapshot = snapshot
        if pendingTimer == nil, let lastPushedAt {
            let remaining = max(0.001, minInterval - max(0, now().timeIntervalSince(lastPushedAt)))
            pendingTimer = scheduler.schedule(after: remaining) { [weak self] in
                self?.firePendingPush()
            }
        }
        return false
    }

    public func waitForPendingPushes() async {
        let pending = pushTasks
        pushTasks.removeAll()
        for task in pending {
            await task.value
        }
    }

    public func startListening(
        handler: WatchApprovalReplyHandler,
        onOutcome: @escaping @MainActor (WatchApprovalReplyOutcome) -> Void
    ) {
        self.onOutcome = onOutcome
        driver.setApprovalReplyListener { [weak self] reply in
            self?.receive(reply, handler: handler)
        }
    }

    public func waitForPendingReplies() async {
        let pending = replyTasks
        replyTasks.removeAll()
        for task in pending {
            await task.value
        }
    }

    public func dispose() {
        disposed = true
        cancelPendingTimer()
        pendingSnapshot = nil
        onOutcome = nil
        driver.setApprovalReplyListener(nil)
    }

    private func receive(_ reply: WatchIncomingReply, handler: WatchApprovalReplyHandler) {
        let task = Task { @MainActor in
            guard !self.disposed else { return }
            let outcome = await handler.handleReply(reply)
            if let replyID = reply.replyID {
                await self.driver.acknowledgeApprovalReply(
                    replyID: replyID,
                    accepted: outcome.acknowledgesAccepted,
                    status: outcome.status
                )
            }
            guard !self.disposed else { return }
            self.onOutcome?(outcome)
        }
        replyTasks.append(task)
    }

    private func firePendingPush() {
        pendingTimer = nil
        let queued = pendingSnapshot
        pendingSnapshot = nil
        guard let queued, !disposed else { return }
        let task = Task { @MainActor in
            _ = await self.pushNow(queued)
        }
        pushTasks.append(task)
    }

    private func pushNow(_ snapshot: WatchSnapshotInput) async -> Bool {
        if disposed || !driver.isSupported {
            return false
        }
        let session = await driver.sessionState()
        guard session.supported, session.paired, session.watchAppInstalled else {
            return false
        }
        let encoded = WatchApplicationContext.encode(snapshot)
        if encoded.json == lastPushedJson {
            return false
        }
        let sent = await driver.updateApplicationContext(encoded.json)
        if sent {
            lastPushedAt = now()
            lastPushedJson = encoded.json
        }
        return sent
    }

    private func elapsed(since date: Date?) -> TimeInterval {
        guard let date else { return 0 }
        return max(0, now().timeIntervalSince(date))
    }

    private func cancelPendingTimer() {
        if let pendingTimer {
            scheduler.cancel(pendingTimer)
            self.pendingTimer = nil
        }
    }

    private static func isUrgent(_ phase: AgentActivityPhase) -> Bool {
        switch phase {
        case .waitingForApproval, .waitingForInput, .failed:
            return true
        case .starting, .running, .completed, .stale:
            return false
        }
    }
}
