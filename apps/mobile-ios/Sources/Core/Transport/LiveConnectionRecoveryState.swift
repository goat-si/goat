import Foundation

/// What a client remembers to recover a connection whose host stopped, restarted or went silent: when each socket was
/// last heard from, why it closed, which relayed thread views wait for a retry, and who waits for a manual refresh.
///
/// Lock order: `LiveGoatCoreClient.lock` -> this lock. Nothing here calls back into the client while holding it.
final class LiveConnectionRecoveryState: @unchecked Sendable {
    struct CloseRecord { let socketID: String, code: UInt16, refusalReason: String? }
    struct Intervals {
        /// How long a foreground socket may stay silent before it is probed.
        var heartbeat: TimeInterval = LiveFastRecovery.heartbeat
        var heartbeatProbeTimeout: TimeInterval = LiveFastRecovery.probeTimeout
        /// When a read on screen gets no answer (`LiveGoatCoreClient+FastRecovery.swift`).
        var stallDelay: TimeInterval = LiveFastRecovery.stallDelay
        var slowProbeTimeout: TimeInterval = LiveFastRecovery.probeTimeout
        var slowProbeSpacing: TimeInterval = LiveFastRecovery.slowProbeSpacing
        /// A dial younger than this survives a manual refresh, so repeated pulls cannot keep cancelling it.
        var freshDialGrace: TimeInterval = 3
        /// The longest a manual refresh holds its spinner.
        var settleDeadline: TimeInterval = 8
        /// Sooner than RN REMOTE_THREAD_RETRY_POLICY (packages/goat2-client/src/remoteThreadRecovery.ts), which doubles 1 s to 30 s.
        var threadRetryBase: TimeInterval = LiveFastRecovery.threadRetryBase
        var threadRetryMax: TimeInterval = LiveFastRecovery.threadRetryMax
        var dataCapFloor: TimeInterval = 60
    }

    private struct Heard { let socketID: String, atNs: UInt64 }
    private struct ThreadRetry { let nodeID: String; var attempt: Int; var token: UUID; var timer: DispatchWorkItem? }
    private static let maxLiveThreadSubs = 128

    private let lock = NSLock()
    private var hooksInstalled = false
    private var intervals = Intervals()
    private var revocationClearer: (@Sendable (String) -> Void)?
    private var heardByEnv: [String: Heard] = [:]
    private var closeByEnv: [String: CloseRecord] = [:]
    private var heartbeatItem: DispatchWorkItem?
    private var heartbeatGeneration: UInt64 = 0
    private var slowProbeAtNsByEnv: [String: UInt64] = [:]
    /// Sockets closed in a row because a probe got no answer, and when the last one was.
    private var probeClosuresByEnv: [String: (count: Int, atNs: UInt64)] = [:]
    private var settleWaiters: [UUID: CheckedContinuation<Void, Never>] = [:]
    private var onlinePeersByEnv: [String: Set<String>] = [:]
    /// environment -> subscription id -> key ("threadId", or "nodeId::threadId" for a relayed one) of threads that caught up.
    private var liveThreadSubsByEnv: [String: [String: String]] = [:]
    /// environment -> thread key -> its pending retry.
    private var threadRetriesByEnv: [String: [String: ThreadRetry]] = [:]
    /// environment -> thread key -> its machine: feeds the host refused in a way that asking again does not change.
    private var refusedThreadsByEnv: [String: [String: String]] = [:]
    /// Until when the relay's data cap holds a machine, and whether a person asked for it meanwhile.
    private var dataCapByEnv: [String: (until: ContinuousClock.Instant, isAsked: Bool)] = [:]
    private var explicitDials: Set<String> = []
    private var actionProbes: [String: (socketID: String, waiter: CheckedContinuation<Bool, Never>)] = [:]

    func claimHookInstall() -> Bool { lock.withLock { defer { hooksInstalled = true }; return !hooksInstalled } }
    var currentIntervals: Intervals { lock.withLock { intervals } }
    func updateIntervals(_ body: (inout Intervals) -> Void) { lock.withLock { body(&intervals) } }
    var clearRevocationOverride: (@Sendable (String) -> Void)? { lock.withLock { revocationClearer } }
    func setClearRevocationOverride(_ clearer: @escaping @Sendable (String) -> Void) { lock.withLock { revocationClearer = clearer } }

    // MARK: Liveness

    func noteInbound(environmentID: String, socketID: String) {
        let now = DispatchTime.now().uptimeNanoseconds
        lock.withLock { heardByEnv[environmentID] = Heard(socketID: socketID, atNs: now) }
    }

    func heard(environmentID: String, socketID: String, sinceNs: UInt64) -> Bool {
        lock.withLock { heardByEnv[environmentID].map { $0.socketID == socketID && $0.atNs >= sinceNs } ?? false }
    }

    func armHeartbeat(_ schedule: (_ generation: UInt64, _ delay: TimeInterval) -> DispatchWorkItem) {
        lock.withLock {
            guard heartbeatItem == nil else { return }
            heartbeatGeneration &+= 1
            heartbeatItem = schedule(heartbeatGeneration, intervals.heartbeat)
        }
    }

    func consumeHeartbeat(generation: UInt64) -> Bool {
        lock.withLock {
            guard heartbeatGeneration == generation, heartbeatItem != nil else { return false }
            heartbeatItem = nil; return true
        }
    }

    func disarmHeartbeat() {
        lock.withLock { () -> DispatchWorkItem? in
            defer { heartbeatItem = nil; heartbeatGeneration &+= 1 }
            return heartbeatItem
        }?.cancel()
    }

    var hasHeartbeat: Bool { lock.withLock { heartbeatItem != nil } }

    /// How long a probe waits. An answer queues behind a page that is still arriving, and only whole frames are heard, so on a slow
    /// link a working socket can look dead. After a closure the next probe waits twice as long. A page that arrives does not change
    /// that: a small one gets through where the large one behind it does not.
    func probeTimeout(_ base: TimeInterval, environmentID: String, nowNs: UInt64 = DispatchTime.now().uptimeNanoseconds) -> TimeInterval {
        let closures = probeClosures(environmentID: environmentID, nowNs: nowNs)
        guard closures > 0 else { return base }
        return min(max(base, LiveFastRecovery.longestProbe), base * pow(2, Double(min(closures, 10))))
    }

    /// The sockets of this machine that probes closed in a row, each within the memory of the one before.
    func probeClosures(environmentID: String, nowNs: UInt64 = DispatchTime.now().uptimeNanoseconds) -> Int {
        lock.withLock { probeClosuresLocked(environmentID, nowNs) }
    }

    private func probeClosuresLocked(_ environmentID: String, _ nowNs: UInt64) -> Int {
        guard let last = probeClosuresByEnv[environmentID],
              nowNs &- last.atNs < UInt64(LiveFastRecovery.probeClosureMemory * 1_000_000_000) else { return 0 }
        return last.count
    }

    func noteProbeClosure(environmentID: String, nowNs: UInt64 = DispatchTime.now().uptimeNanoseconds) {
        lock.withLock { probeClosuresByEnv[environmentID] = (probeClosuresLocked(environmentID, nowNs) + 1, nowNs) }
    }

    /// The app comes back to another connection, maybe on another network.
    func forgetProbeClosures() { lock.withLock { probeClosuresByEnv = [:] } }

    /// True when no slow read had this machine's socket asked within the spacing.
    func claimSlowProbe(environmentID: String) -> Bool {
        let now = DispatchTime.now().uptimeNanoseconds
        return lock.withLock {
            if let last = slowProbeAtNsByEnv[environmentID], now &- last < UInt64(intervals.slowProbeSpacing * 1_000_000_000) { return false }
            slowProbeAtNsByEnv[environmentID] = now
            return true
        }
    }

    // MARK: Why a socket closed

    func recordClose(environmentID: String, _ record: CloseRecord) {
        lock.withLock {
            // The state change and the listener report one close in either order; the one with a reason wins.
            if let known = closeByEnv[environmentID], known.socketID == record.socketID,
               known.refusalReason != nil, record.refusalReason == nil { return }
            closeByEnv[environmentID] = record
        }
    }

    func lastClose(environmentID: String) -> CloseRecord? { lock.withLock { closeByEnv[environmentID] } }

    // MARK: The relay's data cap

    func noteDataCap(environmentID: String) {
        lock.withLock { dataCapByEnv[environmentID] = (.now + .seconds(intervals.dataCapFloor), false) }
    }

    func dataCapRemaining(environmentID: String) -> TimeInterval? {
        lock.withLock { dataCapByEnv[environmentID].flatMap { $0.until > .now ? ($0.until - .now) / .seconds(1) : nil } }
    }

    /// The newest request replaces the one for another machine.
    func noteAskedDuringDataCap(environmentID: String) {
        lock.withLock { for known in dataCapByEnv.keys { dataCapByEnv[known]?.isAsked = known == environmentID } }
    }

    /// Ends a wait that is over. Whether a person asked during it counts for as long again. Nil when there was no wait.
    func takeEndedDataCap(environmentID: String) -> Bool? {
        lock.withLock {
            dataCapByEnv.removeValue(forKey: environmentID).map { $0.isAsked && $0.until + .seconds(intervals.dataCapFloor) > .now }
        }
    }

    /// Two actions that wake together must not both dial. The claim lasts until the dial is registered as pending.
    func claimExplicitDial(environmentID: String) -> Bool { lock.withLock { explicitDials.insert(environmentID).inserted } }
    func endExplicitDial(environmentID: String) { lock.withLock { _ = explicitDials.remove(environmentID) } }
    func isDialingExplicitly(environmentID: String) -> Bool { lock.withLock { explicitDials.contains(environmentID) } }

    func addActionProbe(subID: String, socketID: String, waiter: CheckedContinuation<Bool, Never>) {
        lock.withLock { actionProbes[subID] = (socketID, waiter) }
    }

    func endActionProbe(subID: String, socketID: String, answered: Bool) {
        lock.withLock { () -> CheckedContinuation<Bool, Never>? in
            guard actionProbes[subID]?.socketID == socketID else { return nil }
            return actionProbes.removeValue(forKey: subID)?.waiter
        }?.resume(returning: answered)
    }

    func endActionProbes(ofClosedSocket socketID: String) {
        let waiting = lock.withLock { actionProbes.filter { $0.value.socketID == socketID }.map(\.key) }
        waiting.forEach { endActionProbe(subID: $0, socketID: socketID, answered: false) }
    }

    // MARK: Manual refresh

    func addSettleWaiter(_ id: UUID, _ continuation: CheckedContinuation<Void, Never>) { lock.withLock { settleWaiters[id] = continuation } }
    var hasSettleWaiters: Bool { lock.withLock { !settleWaiters.isEmpty } }
    func resumeSettleWaiter(_ id: UUID) { lock.withLock { settleWaiters.removeValue(forKey: id) }?.resume() }
    func resumeSettleWaiters() {
        let all = lock.withLock { () -> [CheckedContinuation<Void, Never>] in defer { settleWaiters.removeAll() }; return Array(settleWaiters.values) }
        all.forEach { $0.resume() }
    }

    // MARK: Relayed machines and their threads

    /// The machines that came online since the last call. The first call for a transport only records its machines.
    func peersBackOnline(environmentID: String, online: Set<String>) -> Set<String> {
        lock.withLock {
            defer { onlinePeersByEnv[environmentID] = online }
            return onlinePeersByEnv[environmentID].map { online.subtracting($0) } ?? []
        }
    }

    /// The thread caught up: its subscription is live and its retry schedule ends.
    func noteThreadLive(environmentID: String, key: String, subID: String?) {
        let timer = lock.withLock { () -> DispatchWorkItem? in
            if let subID {
                var subs = liveThreadSubsByEnv[environmentID] ?? [:]
                if subs.count >= Self.maxLiveThreadSubs { subs.removeAll() }
                subs = subs.filter { $0.value != key }
                subs[subID] = key
                liveThreadSubsByEnv[environmentID] = subs
            }
            return threadRetriesByEnv[environmentID]?.removeValue(forKey: key)?.timer
        }
        timer?.cancel()
    }

    /// Takes the thread a failed subscription belonged to; nil when it never caught up.
    func takeLiveThread(environmentID: String, subID: String) -> String? {
        lock.withLock { liveThreadSubsByEnv[environmentID]?.removeValue(forKey: subID) }
    }

    func isThreadLive(environmentID: String, key: String) -> Bool {
        lock.withLock { liveThreadSubsByEnv[environmentID]?.values.contains(key) ?? false }
    }

    /// The feed is gone: evicted, or about to be opened anew. Nothing known about the old one applies to the next.
    func forgetThread(environmentID: String, key: String) {
        lock.withLock { () -> DispatchWorkItem? in
            liveThreadSubsByEnv[environmentID] = liveThreadSubsByEnv[environmentID]?.filter { $0.value != key }
            refusedThreadsByEnv[environmentID]?.removeValue(forKey: key)
            return threadRetriesByEnv[environmentID]?.removeValue(forKey: key)?.timer
        }?.cancel()
    }

    func noteThreadRefused(environmentID: String, key: String, nodeID: String) {
        lock.withLock { refusedThreadsByEnv[environmentID, default: [:]][key] = nodeID }
    }

    /// True while a retry is scheduled or the host refused the feed. Only a renewal asks before that.
    func holdsThread(environmentID: String, key: String) -> Bool {
        lock.withLock { threadRetriesByEnv[environmentID]?[key]?.timer != nil || refusedThreadsByEnv[environmentID]?[key] != nil }
    }

    func scheduleThreadRetry(
        environmentID: String, key: String, nodeID: String, schedule: (_ token: UUID, _ delay: TimeInterval) -> DispatchWorkItem
    ) {
        let replaced = lock.withLock { () -> DispatchWorkItem? in
            let previous = threadRetriesByEnv[environmentID]?[key]
            let attempt = previous?.attempt ?? 0, token = UUID()
            let delay = min(intervals.threadRetryMax, intervals.threadRetryBase * pow(2, Double(min(attempt, 10))))
            threadRetriesByEnv[environmentID, default: [:]][key] = ThreadRetry(
                nodeID: nodeID, attempt: attempt + 1, token: token, timer: schedule(token, delay)
            )
            return previous?.timer
        }
        replaced?.cancel()
    }

    func consumeThreadRetry(environmentID: String, key: String, token: UUID) -> Bool {
        lock.withLock {
            guard threadRetriesByEnv[environmentID]?[key]?.token == token,
                  threadRetriesByEnv[environmentID]?[key]?.timer != nil else { return false }
            threadRetriesByEnv[environmentID]?[key]?.timer = nil
            return true
        }
    }

    /// Takes the waiting retries and the refused feeds of one machine, or of all with nil, so the caller can run them now.
    func takeWaitingThreadRetries(nodeID: String?) -> [(environmentID: String, key: String)] {
        var timers: [DispatchWorkItem] = []
        let due = lock.withLock { () -> [(environmentID: String, key: String)] in
            var found: [(environmentID: String, key: String)] = []
            for (env, retries) in threadRetriesByEnv {
                for (key, retry) in retries where nodeID == nil || retry.nodeID == nodeID {
                    guard let timer = retry.timer else { continue }
                    timers.append(timer); found.append((env, key))
                    threadRetriesByEnv[env]?[key]?.timer = nil
                }
            }
            for (env, refused) in refusedThreadsByEnv {
                for (key, refusedBy) in refused where nodeID == nil || refusedBy == nodeID {
                    found.append((env, key))
                    refusedThreadsByEnv[env]?.removeValue(forKey: key)
                }
            }
            return found
        }
        timers.forEach { $0.cancel() }
        return due
    }

    /// A new socket subscribes every open thread again, so nothing from the old one applies.
    func forgetThreads(environmentID: String) {
        let timers = lock.withLock { () -> [DispatchWorkItem] in
            liveThreadSubsByEnv.removeValue(forKey: environmentID)
            refusedThreadsByEnv.removeValue(forKey: environmentID)
            return threadRetriesByEnv.removeValue(forKey: environmentID)?.values.compactMap(\.timer) ?? []
        }
        timers.forEach { $0.cancel() }
    }

    func cancelEverything() {
        disarmHeartbeat()
        _ = takeWaitingThreadRetries(nodeID: nil)
        resumeSettleWaiters()
    }
}
