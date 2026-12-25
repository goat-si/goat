// Live Activity timer scheduling, driver and publishing protocols, and the publish bridge.
// Port of origin/goat2:apps/mobile/src/features/agent-awareness/penLiveActivityBridge.ts
// and origin/goat2:apps/mobile/src/features/agent-awareness/liveActivityIntervals.ts.

import Foundation

public struct GoatScheduledTimer: Hashable, Sendable {
    public let id: Int

    public init(id: Int) {
        self.id = id
    }
}

@MainActor
public protocol GoatTimerScheduling: AnyObject {
    func schedule(after delay: TimeInterval, _ action: @escaping @MainActor () -> Void) -> GoatScheduledTimer
    func cancel(_ timer: GoatScheduledTimer)
}

@MainActor
public final class GoatMainTimerScheduler: GoatTimerScheduling {
    private var tasks: [Int: Task<Void, Never>] = [:]
    private var nextID = 0

    public init() {}

    public func schedule(after delay: TimeInterval, _ action: @escaping @MainActor () -> Void) -> GoatScheduledTimer {
        nextID += 1
        let id = nextID
        let nanoseconds = UInt64((max(0, delay) * 1_000_000_000).rounded(.towardZero))
        let task = Task { @MainActor in
            try? await Task.sleep(nanoseconds: nanoseconds)
            guard !Task.isCancelled, self.tasks[id] != nil else { return }
            self.tasks[id] = nil
            action()
        }
        tasks[id] = task
        return GoatScheduledTimer(id: id)
    }

    public func cancel(_ timer: GoatScheduledTimer) {
        tasks.removeValue(forKey: timer.id)?.cancel()
    }
}

@MainActor
public protocol LiveActivityDriving: AnyObject {
    var isSupported: Bool { get }
    func currentActivityIDs() -> [String]
    /// What a card shows, which may be from an earlier run of the app.
    func currentContent(_ id: String) -> AgentActivityContent?
    func dismissEnded() async
    func start(_ content: AgentActivityContent, staleDate: Date) -> String?
    func update(_ id: String, content: AgentActivityContent, staleDate: Date) async
    func end(_ id: String, policy: LiveActivityDismissalPolicy) async
}

extension LiveActivityDriving {
    public func currentContent(_ id: String) -> AgentActivityContent? { nil }
}

@MainActor
public protocol LiveActivityPublishing: AnyObject {
    func publish(_ content: AgentActivityContent) async
    func clear(_ policy: LiveActivityDismissalPolicy) async
    func flush() async
}

@MainActor
public final class GoatLiveActivityBridge: LiveActivityPublishing {
    private let driver: any LiveActivityDriving
    private let scheduler: any GoatTimerScheduling
    private let now: @MainActor () -> Date
    private let isEnabled: @MainActor () -> Bool
    private let isLowPowerMode: @MainActor () -> Bool
    private let staleAfter: TimeInterval
    private let baseCoalesce: TimeInterval
    private let lowPowerCoalesce: TimeInterval

    private var disposed = false
    private var generation = 0
    private var inFlightCount = 0
    private var lastFlushedAt: Date?
    private var lastFlushedSignature: String?
    private var lastFlushedUrgentKey: String?
    private var lastSubmittedUrgentKey: String?
    private var hasKnownActivity = false
    private var pendingSnapshot: AgentActivityContent?
    private var pendingTimer: GoatScheduledTimer?
    private var queueTail: Task<Void, Never> = Task {}

    public init(
        driver: any LiveActivityDriving,
        scheduler: any GoatTimerScheduling,
        now: @escaping @MainActor () -> Date,
        isEnabled: @escaping @MainActor () -> Bool = { true },
        isLowPowerMode: @escaping @MainActor () -> Bool,
        staleAfter: TimeInterval = LiveActivityTiming.defaultStaleAfter,
        progressCoalesce: TimeInterval = LiveActivityTiming.progressCoalesce,
        lowPowerCoalesce: TimeInterval = LiveActivityTiming.lowPowerCoalesce
    ) {
        self.driver = driver
        self.scheduler = scheduler
        self.now = now
        self.isEnabled = isEnabled
        self.isLowPowerMode = isLowPowerMode
        self.staleAfter = staleAfter
        self.baseCoalesce = max(LiveActivityTiming.progressCoalesce, progressCoalesce)
        self.lowPowerCoalesce = max(self.baseCoalesce, lowPowerCoalesce)
    }

    public nonisolated static func requiresImmediateFlush(_ content: AgentActivityContent) -> Bool {
        if content.activeCount <= 0 {
            return true
        }
        return content.activities.contains { isImmediateFlushPhase($0.phase) }
    }

    public func publish(_ snapshot: AgentActivityContent) async {
        if disposed || !driver.isSupported || !isEnabled() {
            return
        }
        let signature = Self.signature(snapshot)
        if inFlightCount == 0, pendingSnapshot == nil, signature == lastFlushedSignature {
            return
        }
        let nextUrgentKey = Self.urgentTransitionKey(snapshot)
        let baselineUrgentKey = inFlightCount > 0 ? lastSubmittedUrgentKey : lastFlushedUrgentKey
        let hasNewUrgentTransition = Self.requiresImmediateFlush(snapshot) && nextUrgentKey != baselineUrgentKey
        let noCardYet = !hasKnownActivity && driver.currentActivityIDs().isEmpty
        if lastFlushedAt == nil || hasNewUrgentTransition || noCardYet {
            await commitNow(snapshot)
            return
        }
        guard let lastFlushedAt else { return }
        let elapsed = max(0, now().timeIntervalSince(lastFlushedAt))
        let window = isLowPowerMode() ? lowPowerCoalesce : baseCoalesce
        if elapsed >= window {
            await commitNow(snapshot)
            return
        }
        pendingSnapshot = snapshot
        if pendingTimer == nil {
            let remaining = max(0.001, window - elapsed)
            pendingTimer = scheduler.schedule(after: remaining) { [weak self] in
                self?.firePending()
            }
        }
    }

    public func clear(_ policy: LiveActivityDismissalPolicy = .immediate) async {
        cancelPendingTimer()
        pendingSnapshot = nil
        lastSubmittedUrgentKey = nil
        generation += 1
        let target = generation
        await enqueue { [self] in
            guard target == self.generation else { return }
            self.lastFlushedSignature = nil
            self.lastFlushedUrgentKey = nil
            self.lastSubmittedUrgentKey = nil
            self.lastFlushedAt = nil
            self.hasKnownActivity = false
            guard self.driver.isSupported else { return }
            let existing = self.driver.currentActivityIDs()
            for id in existing {
                await self.driver.end(id, policy: policy)
            }
            if target == self.generation {
                self.lastFlushedSignature = nil
                self.lastFlushedAt = nil
            }
        }.value
    }

    /// Keeps the card and takes its buttons away, when nothing newer is known.
    func markOutOfDate() async {
        cancelPendingTimer()
        pendingSnapshot = nil
        generation += 1
        let target = generation
        await enqueue { [self] in
            guard !self.disposed, target == self.generation, self.driver.isSupported, self.isEnabled() else { return }
            for id in self.driver.currentActivityIDs() {
                guard let shown = self.driver.currentContent(id) else { continue }
                await self.driver.update(id, content: shown.staleProjection(), staleDate: self.now())
            }
            self.lastFlushedSignature = nil
            self.lastFlushedUrgentKey = nil
            self.lastSubmittedUrgentKey = nil
        }.value
    }

    public func flush() async {
        cancelPendingTimer()
        let next = pendingSnapshot
        pendingSnapshot = nil
        if let next, !disposed {
            generation += 1
            await commitSnapshot(next, generation: generation).value
        } else {
            await queueTail.value
        }
    }

    public func dispose() {
        disposed = true
        generation += 1
        cancelPendingTimer()
        pendingSnapshot = nil
    }

    private func commitNow(_ snapshot: AgentActivityContent) async {
        cancelPendingTimer()
        pendingSnapshot = nil
        generation += 1
        await commitSnapshot(snapshot, generation: generation).value
    }

    private func firePending() {
        pendingTimer = nil
        let queued = pendingSnapshot
        pendingSnapshot = nil
        guard let queued, !disposed else { return }
        generation += 1
        _ = commitSnapshot(queued, generation: generation)
    }

    private func cancelPendingTimer() {
        if let pendingTimer {
            scheduler.cancel(pendingTimer)
            self.pendingTimer = nil
        }
    }

    @discardableResult
    private func commitSnapshot(_ snapshot: AgentActivityContent, generation target: Int) -> Task<Void, Never> {
        lastSubmittedUrgentKey = Self.urgentTransitionKey(snapshot)
        return enqueue { [self] in
            guard !self.disposed, target == self.generation, self.driver.isSupported, self.isEnabled() else { return }
            let signature = Self.signature(snapshot)
            if signature == self.lastFlushedSignature {
                return
            }
            await self.driver.dismissEnded()
            let existing = self.driver.currentActivityIDs()
            let primary = existing.first
            if existing.count > 1 {
                for duplicate in existing.dropFirst() {
                    await self.driver.end(duplicate, policy: .immediate)
                }
            }
            guard !self.disposed, target == self.generation else { return }
            let staleDate = self.now().addingTimeInterval(self.staleAfter)
            guard let primary else {
                self.hasKnownActivity = false
                if snapshot.activeCount <= 0, snapshot.activities.isEmpty {
                    return
                }
                if self.driver.start(snapshot, staleDate: staleDate) != nil, !self.disposed {
                    self.hasKnownActivity = true
                    self.lastFlushedAt = self.now()
                    self.lastFlushedSignature = signature
                    self.lastFlushedUrgentKey = Self.urgentTransitionKey(snapshot)
                }
                return
            }
            self.hasKnownActivity = true
            await self.driver.update(primary, content: snapshot, staleDate: staleDate)
            if !self.disposed {
                self.lastFlushedAt = self.now()
                self.lastFlushedSignature = signature
                self.lastFlushedUrgentKey = Self.urgentTransitionKey(snapshot)
            }
        }
    }

    private func enqueue(_ work: @escaping @MainActor () async -> Void) -> Task<Void, Never> {
        inFlightCount += 1
        let previous = queueTail
        let task = Task { @MainActor in
            _ = await previous.value
            defer { self.inFlightCount -= 1 }
            await work()
        }
        queueTail = task
        return task
    }

    private nonisolated static func isImmediateFlushPhase(_ phase: AgentActivityPhase) -> Bool {
        switch phase {
        case .waitingForApproval, .waitingForInput, .failed, .completed:
            return true
        case .starting, .running, .stale:
            return false
        }
    }

    private nonisolated static func urgentTransitionKey(_ snapshot: AgentActivityContent) -> String {
        var parts = [snapshot.activeCount <= 0 ? "zero" : "active"]
        for row in snapshot.activities where isImmediateFlushPhase(row.phase) {
            parts.append("\(row.environmentID)\u{0}\(row.threadID)\u{0}\(row.phase.rawValue)\u{0}\(row.status)\u{0}\(actionKey(row))")
        }
        return parts.joined(separator: "\n")
    }

    private nonisolated static func actionKey(_ row: AgentActivityRow) -> String {
        [row.approval?.itemID, row.approval?.text, row.runID].map { $0 ?? "" }.joined(separator: "\u{2}")
    }

    private nonisolated static func signature(_ snapshot: AgentActivityContent) -> String {
        var parts = [snapshot.title, snapshot.subtitle, String(snapshot.activeCount)]
        for row in snapshot.activities {
            parts.append(
                [
                    row.environmentID,
                    row.threadID,
                    row.projectTitle,
                    row.threadTitle,
                    row.modelTitle,
                    row.phase.rawValue,
                    row.status,
                    row.deepLink,
                    actionKey(row),
                ].joined(separator: "\u{1}")
            )
        }
        return parts.joined(separator: "\n")
    }
}
