import Foundation

/// How soon the app finds out that a connection is gone while it is open. A phone network can drop a connection without telling
/// either end, so only silence says it. Nothing here runs in the background.
enum LiveFastRecovery {
    /// A socket that was silent this long is asked for a sign of life, and has `probeTimeout` to answer.
    static let heartbeat: TimeInterval = 8
    static let probeTimeout: TimeInterval = 3
    /// With no socket at all: how often the app looks for a dial that hangs, and how long a dial may take.
    static let watchdogInterval: TimeInterval = 5
    static let pendingDialTimeout: TimeInterval = 8
    /// A relayed thread whose feed failed is subscribed again after this long, doubling up to the maximum.
    static let threadRetryBase: TimeInterval = 0.5
    static let threadRetryMax: TimeInterval = 8
    /// A read without an answer for this long has its socket asked, at most once per `slowProbeSpacing` and machine.
    static let stallDelay: TimeInterval = 3.5
    static let slowProbeSpacing: TimeInterval = 5
    /// A probe that follows closed ones waits up to this long. Closures older than the memory do not count.
    static let longestProbe: TimeInterval = 30
    static let probeClosureMemory: TimeInterval = 120
    /// Lines in one request for older messages.
    static let largestPage = 500
}

extension LiveGoatCoreClient {
    /// The most lines to ask this machine for at once. After a probe closed a socket the page may have been too large for the link, so
    /// for a while it is asked for in small pieces that leave room for other answers.
    func largestPage(environmentID: String) -> Int {
        connectionRecovery.probeClosures(environmentID: environmentID) > 0 ? ThreadHistoryPageMerger.defaultPageLimit : LiveFastRecovery.largestPage
    }

    /// Something on screen waits longer than a working connection needs. Asks that machine's socket for a sign of life. A socket
    /// that stays silent is replaced, which also fails the requests that hang on it, so their callers can ask again.
    func probeIfSlow(environmentID: String) {
        reconnectQueue.async { [weak self] in self?.probeSlowSocketOnReconnectQueue(environmentID: environmentID) }
    }

    /// The same for the machine that a thread is read through.
    public func probeIfSlow(threadID: String, machineID: String?) {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return }
        probeIfSlow(environmentID: target.transportEnvironmentID)
    }

    private func probeSlowSocketOnReconnectQueue(environmentID: String) {
        guard !isEffectivelyBackgrounded(), let socketID = lock.withLock({ socketIDByEnv[environmentID] }),
              // A probe that is already on its way decides sooner.
              !isProbing(environmentID: environmentID, socketID: socketID),
              connectionRecovery.claimSlowProbe(environmentID: environmentID) else { return }
        GoatCoreLog.info("Asking a slow socket for a sign of life env=\(environmentID)")
        probeConnectedSocketsOnReconnectQueue(reason: "slow", timeout: connectionRecovery.currentIntervals.slowProbeTimeout) { other, _ in
            other != environmentID
        }
    }

    /// Runs beside a read. The caller cancels it once the read ended.
    func watchForStall(environmentID: String) -> Task<Void, Never> {
        let delay = connectionRecovery.currentIntervals.stallDelay
        return Task { [weak self] in
            try? await Task.sleep(for: .seconds(delay))
            if !Task.isCancelled { self?.probeIfSlow(environmentID: environmentID) }
        }
    }

    /// A socket gave no sign of life and is closed. The path it used is not trusted for the next dial either.
    func redialAfterDeadSocket(reason: String) {
        notifyWorkspaceChanged()
        resetPenPathsForRoaming(reason: reason)
        retryOfflineMachinesOnReconnectQueue(reason: reason)
    }
}
