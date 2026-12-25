import Foundation

/// Tells the Rust supervisor what happens on each connection and asks it what to do. `LiveLinkMonitor` answers for a core that
/// cannot yet. Nothing here may be called while `lock` is held.
extension LiveGoatCoreClient {
    static func epochMs() -> UInt64 { UInt64(max(0, Date().timeIntervalSince1970 * 1000.0)) }

    var linkBridge: (any NativeLinkHealthBridge)? { bridge as? any NativeLinkHealthBridge }

    // MARK: - Steps

    func reportLink(_ observation: NativeLinkObservation, environmentID: String, socketID: String) {
        guard !socketID.isEmpty else { return }
        let nowMs = Self.epochMs()
        let endedSync = connectionRecovery.link.note(observation, environmentID: environmentID, socketID: socketID, nowMs: nowMs)
        guard let core = linkBridge, core.hasCoreLinkHealth else { return }
        // What the closed socket still had to bring does not come any more, and its own end is not heard.
        if endedSync { core.setHostSyncing(environmentID: environmentID, syncing: false, nowMs: nowMs) }
        // The core measures the time itself when it gets none. Until the next answer with a time it takes the probe for open, which is
        // never called slow.
        if case .answered(rttMs: nil) = observation { return }
        var step = observation
        // A machine that removed this phone is not one that is being reconnected.
        if case .closed(closeCode: LiveLinkMonitor.unlistedCode, _) = observation { step = .stopped }
        core.reportLinkObservation(environmentID: environmentID, socketID: socketID, observation: step, nowMs: nowMs)
        scheduleLinkDeadlineIfNeeded()
    }

    /// This client gave a socket up. The machine itself is let go only when no other socket to it is open or on its way.
    func reportGivenUp(environmentID: String, socketID: String) {
        let hasAnother = lock.withLock { socketIDByEnv[environmentID] != nil || pendingSocketIDByEnv[environmentID] != nil }
        reportLink(hasAnother ? .closed(closeCode: 1006, retryAtMs: nil) : .stopped, environmentID: environmentID, socketID: socketID)
    }

    func linkHealth(environmentID: String) -> NativeLinkHealth {
        let nowMs = Self.epochMs()
        let own = connectionRecovery.link.health(environmentID: environmentID, nowMs: nowMs, isBackgrounded: isEffectivelyBackgrounded())
        return linkBridge?.linkHealth(environmentID: environmentID, nowMs: nowMs) ?? own
    }

    /// Whether the thread's connection may be called slow.
    public func showsSlowNotice(threadID: String, machineID: String?) -> Bool {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return false }
        return linkHealth(environmentID: target.transportEnvironmentID).showSlowNotice
    }

    // MARK: - Dials that have to wait

    /// The moment before which no dial to this machine may leave, whoever asks for it.
    func dialBlockedUntilMs(environmentID: String) -> UInt64? {
        let nowMs = Self.epochMs()
        let own = connectionRecovery.link.dialBlockedUntilMs(environmentID: environmentID, nowMs: nowMs)
        guard let core = linkBridge?.linkHealth(environmentID: environmentID, nowMs: nowMs)?.dialBlockedUntilMs, core > nowMs else { return own }
        return max(core, own ?? 0)
    }

    /// Dials once the wait is over. A machine that removed this phone is not dialed again on its own.
    func dialAfterBlock(environmentID: String, untilMs: UInt64) {
        let nowMs = Self.epochMs()
        let item: (work: DispatchWorkItem, delay: TimeInterval)? = lock.withLock {
            reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: environmentID)
            if socketIDByEnv[environmentID] == nil, !revokedEnvIDs.contains(environmentID) { connectionStatusByEnv[environmentID] = .offline }
            workspaceStateGeneration &+= 1
            guard untilMs != .max, socketIDByEnv[environmentID] == nil, pairedMachines[environmentID] != nil else { return nil }
            let token = UUID(), attempt = reconnectAttemptByEnv[environmentID] ?? 1
            let work = DispatchWorkItem { [weak self] in self?.attemptScheduledReconnect(environmentID: environmentID, token: token, attempt: attempt) }
            reconnectTokenByEnv[environmentID] = token
            reconnectWorkItemByEnv[environmentID] = work
            return (work, Double(untilMs > nowMs ? untilMs - nowMs : 0) / 1_000)
        }
        GoatCoreLog.info("Dial has to wait env=\(environmentID) seconds=\(item.map { String(Int($0.delay)) } ?? "until asked")")
        guard let item else { return }
        // In the background nothing waits; the return to the app dials again and comes back here if it is still too soon.
        guard !isEffectivelyBackgrounded() else {
            lock.withLock { reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel(); reconnectTokenByEnv.removeValue(forKey: environmentID) }
            return
        }
        reconnectQueue.asyncAfter(deadline: .now() + item.delay, execute: item.work)
    }

    // MARK: - Catching up

    /// The host brings the phone up to date. That is work, not a slow connection.
    func beginHostSync(environmentID: String, token: String) {
        if connectionRecovery.link.beginSync(environmentID: environmentID, token: token, nowMs: Self.epochMs()) {
            linkBridge?.setHostSyncing(environmentID: environmentID, syncing: true, nowMs: Self.epochMs())
        }
        // A replay can end without the frame that says so.
        reconnectQueue.asyncAfter(deadline: .now() + 20) { [weak self] in self?.endHostSync(environmentID: environmentID, token: token) }
    }

    func endHostSync(environmentID: String, token: String) {
        guard connectionRecovery.link.endSync(environmentID: environmentID, token: token) else { return }
        linkBridge?.setHostSyncing(environmentID: environmentID, syncing: false, nowMs: Self.epochMs())
    }

    func syncingWithHost<T>(environmentID: String, _ work: () async throws -> T) async rethrows -> T {
        let token = UUID().uuidString
        beginHostSync(environmentID: environmentID, token: token)
        defer { endHostSync(environmentID: environmentID, token: token) }
        return try await work()
    }

    // MARK: - Uploads

    /// While bytes leave, answers wait behind them, and a second connection would take part of the link.
    func isUploading(environmentID: String, socketID: String) -> Bool {
        connectionRecovery.link.isUploading(environmentID: environmentID) || linkBridge?.socketLinkHealth(socketID: socketID)?.uplinkBusy == true
    }

    /// As `LiveLinkMonitor.quietMark`, and nil while Pen still has bytes to send on this socket.
    func quietMark(environmentID: String, socketID: String) -> UInt64? {
        isUploading(environmentID: environmentID, socketID: socketID) ? nil : connectionRecovery.link.quietMark(environmentID: environmentID)
    }

    // MARK: - The supervisor's clock

    /// The governor decides on what it knows, so it first hears how long each socket is without a byte and whether an upload runs.
    /// Then the sockets it wants to hear from are asked. Runs on `reconnectQueue`.
    func tickSupervisor(nowMs: UInt64) {
        if let core = linkBridge, core.hasCoreLinkHealth {
            for (environmentID, socketID) in lock.withLock({ socketIDByEnv }) {
                guard let pen = core.socketLinkHealth(socketID: socketID) else { continue }
                core.onInboundProgress(
                    environmentID: environmentID, socketID: socketID, idleMs: pen.idleMs,
                    uplinkBusy: pen.uplinkBusy || connectionRecovery.link.isUploading(environmentID: environmentID), nowMs: nowMs
                )
            }
        }
        bridge.syncSupervisorTick(nowMs: nowMs)
        guard let core = linkBridge, core.hasCoreLinkHealth else { return }
        let due = core.takeDueProbes()
        guard !due.isEmpty else { return }
        // Also a socket that is being asked: what the governor asks for now is not answered by the pong of an earlier ping.
        probeConnectedSocketsOnReconnectQueue(reason: "keepalive") { environmentID, socketID in
            !due.contains { $0.environmentID == environmentID && $0.socketID == socketID }
        }
    }

    /// Runs the governor at the moment it names, and never in the background.
    func scheduleLinkDeadlineIfNeeded(atLeast minimum: TimeInterval = 0.05) {
        let timer = connectionRecovery.linkDeadline, nowMs = Self.epochMs()
        guard let core = linkBridge, core.hasCoreLinkHealth, !isEffectivelyBackgrounded(), let deadline = core.nextDeadlineMs(nowMs: nowMs) else {
            return timer.cancel()
        }
        let delay = min(3_600, max(minimum, Double(deadline > nowMs ? deadline - nowMs : 0) / 1_000))
        timer.arm(on: reconnectQueue, after: delay) { [weak self] in self?.runLinkDeadline() }
    }

    private func runLinkDeadline() {
        guard !isEffectivelyBackgrounded() else { return }
        tickSupervisor(nowMs: Self.epochMs())
        // A deadline that stays in the past must not keep the phone awake.
        scheduleLinkDeadlineIfNeeded(atLeast: 0.25)
    }

    func noteLinkForeground(isWake: Bool) {
        guard let core = linkBridge else { return }
        let nowMs = Self.epochMs()
        core.setForegroundKeepaliveEnabled(true, nowMs: nowMs)
        if isWake { core.onForegroundWake(nowMs: nowMs) }
        scheduleLinkDeadlineIfNeeded()
    }

    func noteLinkBackground() {
        connectionRecovery.linkDeadline.cancel()
        linkBridge?.setForegroundKeepaliveEnabled(false, nowMs: Self.epochMs())
    }
}
