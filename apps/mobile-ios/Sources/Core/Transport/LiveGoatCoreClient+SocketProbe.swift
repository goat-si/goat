import Foundation

/// Asks sockets for a sign of life. Only the answer to the question itself counts: a frame that was already on its way when a
/// connection died can still arrive afterwards.
extension LiveGoatCoreClient {
    /// The longest a probe waits while only bytes move: an upload that leaves, or parts of a frame that is not whole yet.
    static let longestSilentProbeSeconds: TimeInterval = 30
    /// After the return to the app a socket has this long before another one is dialed beside it. A call that goes on is not disturbed.
    static let wakeReplacementDelaySeconds: TimeInterval = 1

    func probeConnectedSocketsOnReconnectQueue(
        reason: String, timeout explicitTimeout: TimeInterval? = nil, skipping: (_ environmentID: String, _ socketID: String) -> Bool = { _, _ in false }
    ) {
        guard !isEffectivelyBackgrounded() else { return }
        let connected: [(envID: String, socketID: String)] = lock.withLock {
            machineOrder.compactMap { envID in
                guard let sock = socketIDByEnv[envID], !revokedEnvIDs.contains(envID) else { return nil }
                return (envID, sock)
            }
        }.filter { !skipping($0.envID, $0.socketID) }
        let baseTimeout = explicitTimeout ?? roamingState.foregroundProbeTimeoutSeconds
        for (envID, socketID) in connected {
            probe(environmentID: envID, socketID: socketID, timeout: connectionRecovery.probeTimeout(baseTimeout, environmentID: envID))
        }
    }

    private func probe(environmentID envID: String, socketID: String, timeout: TimeInterval) {
        let subID = roamingState.nextProbeSubID(environmentID: envID)
        let probe = LiveReconnectRoamingState.ActiveProbe(
            subID: subID, socketID: socketID, startedNs: DispatchTime.now().uptimeNanoseconds, pingID: nil,
            timeoutItem: probeTimeoutItem(environmentID: envID, subID: subID, timeout: timeout),
            quietMark: quietMark(environmentID: envID, socketID: socketID)
        )
        if let prev = roamingState.installProbe(environmentID: envID, probe: probe) {
            cancelProbeEntries([prev])
            if prev.pingID == nil { endHostStatusFeed(socketID: prev.socketID, subID: prev.subID) }
        }
        reportLink(.probeSent, environmentID: envID, socketID: socketID)
        // The host grants pings a moment after the socket opened, so this is asked each time.
        if let core = linkBridge, core.isClientPingGranted(socketID: socketID), let ping = core.sendClientPing(socketID: socketID) {
            if roamingState.notePing(ping, environmentID: envID, subID: subID) {
                handleProbeAnswered(environmentID: envID, socketID: socketID, subID: subID, isPong: true)
            } else {
                reconnectQueue.asyncAfter(deadline: .now() + timeout, execute: probe.timeoutItem)
            }
            return
        }
        LiveSubscriptionHub.shared.register(client: self, environmentID: envID, subID: subID, acceptedFrameTypes: ["host_status"]) { [weak self] _, _, root, _ in
            guard root["subId"] as? String == subID else { return }
            self?.handleProbeAnswered(environmentID: envID, socketID: socketID, subID: subID, isPong: false)
        }
        do {
            try bridge.sendRawText(socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(["type": "subscribe_host_status", "subId": subID]))
            reconnectQueue.asyncAfter(deadline: .now() + timeout, execute: probe.timeoutItem)
        } catch {
            if let taken = roamingState.takeProbe(environmentID: envID, subID: subID) { cancelProbeEntries([taken]) }
            else { probe.timeoutItem.cancel(); _ = LiveSubscriptionHub.shared.unregister(subID: subID) }
            if teardownLiveSocketForReconnect(environmentID: envID, socketID: socketID, reason: "zombie-probe-send-failed") {
                redialAfterDeadSocket(reason: "zombie-probe-send-failed")
            }
        }
    }

    private func probeTimeoutItem(environmentID: String, subID: String, timeout: TimeInterval) -> DispatchWorkItem {
        DispatchWorkItem { [weak self] in self?.handleProbeTimeout(environmentID: environmentID, subID: subID, timeout: timeout) }
    }

    /// A `client_pong` repeats the number of its ping. An older one was on its way before the app was suspended, or before the network
    /// changed, and says nothing about the socket now.
    func handleClientPong(environmentID: String, socketID: String, rawJSON: String) {
        guard let id = LiveGoatCoreClientProjections.parseJSONObject(rawJSON)?["id"],
              let pong = String(describing: id).split(whereSeparator: { !$0.isNumber }).last.flatMap({ UInt32($0) }) else { return }
        roamingState.notePong(pong, socketID: socketID)
        guard let probe = roamingState.activeProbe(environmentID: environmentID), probe.socketID == socketID,
              let ping = probe.pingID, pong >= ping else { return }
        handleProbeAnswered(environmentID: environmentID, socketID: socketID, subID: probe.subID, isPong: true)
    }

    private func handleProbeAnswered(environmentID: String, socketID: String, subID: String, isPong: Bool) {
        guard let taken = roamingState.takeProbe(environmentID: environmentID, subID: subID) else { return }
        cancelProbeEntries([taken])
        defer { signalRecoveryProgress() }
        guard lock.withLock({ socketIDByEnv[environmentID] == socketID }) else { return }
        let rttMs = (DispatchTime.now().uptimeNanoseconds &- taken.startedNs) / 1_000_000
        let wasQuiet = taken.quietMark != nil && taken.quietMark == quietMark(environmentID: environmentID, socketID: socketID)
        reportLink(.answered(rttMs: wasQuiet ? rttMs : nil), environmentID: environmentID, socketID: socketID)
        // The answer to this very question: the pong of its ping, or the host_status with its number.
        linkBridge?.onKeepalivePong(environmentID: environmentID, socketID: socketID, nowMs: Self.epochMs())
        reconnectQueue.async { [weak self] in self?.cancelNeedlessReplacement(environmentID: environmentID) }
        if !isPong { endHostStatusFeed(socketID: socketID, subID: subID) }
    }

    private func endHostStatusFeed(socketID: String, subID: String) {
        try? bridge.sendRawText(socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(["type": "unsubscribe", "subId": subID]))
    }

    private func handleProbeTimeout(environmentID: String, subID: String, timeout: TimeInterval) {
        guard let probe = roamingState.activeProbe(environmentID: environmentID), probe.subID == subID else { return }
        // Something still moves, so the answer may only be late. The question stays open.
        if !isEffectivelyBackgrounded(), stillMoves(environmentID: environmentID, probe: probe, within: timeout) {
            let next = probeTimeoutItem(environmentID: environmentID, subID: subID, timeout: timeout)
            guard roamingState.extendProbe(environmentID: environmentID, subID: subID, timeoutItem: next) else { return }
            reconnectQueue.asyncAfter(deadline: .now() + timeout, execute: next)
            return
        }
        guard let taken = roamingState.takeProbe(environmentID: environmentID, subID: subID) else { return }
        defer { signalRecoveryProgress() }
        cancelProbeEntries([taken])
        guard !isEffectivelyBackgrounded() else { return }
        if lock.withLock({ socketIDByEnv[environmentID] == taken.socketID && pendingSocketIDByEnv[environmentID] != nil }) {
            // The replacement takes over when it is connected. Until then this socket keeps what hangs on it.
            roamingState.condemn(environmentID: environmentID, socketID: taken.socketID)
            return
        }
        replaceDeadSocket(environmentID: environmentID, socketID: taken.socketID)
    }

    private func stillMoves(environmentID: String, probe: LiveReconnectRoamingState.ActiveProbe, within window: TimeInterval) -> Bool {
        let nowNs = DispatchTime.now().uptimeNanoseconds, windowNs = UInt64(window * 1_000_000_000)
        // Whole frames of the host. A keepalive of the relay is not one.
        if connectionRecovery.heard(environmentID: environmentID, socketID: probe.socketID, sinceNs: max(probe.startedNs, nowNs &- windowNs)) { return true }
        // Bytes alone can also be the relay's, so they buy only so much time.
        guard Double(nowNs &- probe.startedNs) / 1_000_000_000 < Self.longestSilentProbeSeconds else { return false }
        if isUploading(environmentID: environmentID, socketID: probe.socketID) { return true }
        return linkBridge?.socketLinkHealth(socketID: probe.socketID).map { Double($0.idleMs) < window * 1_000 } ?? false
    }

    func replaceDeadSocket(environmentID: String, socketID: String) {
        guard teardownLiveSocketForReconnect(environmentID: environmentID, socketID: socketID, reason: "zombie-probe-timeout") else { return }
        connectionRecovery.noteProbeClosure(environmentID: environmentID)
        redialAfterDeadSocket(reason: "zombie-probe-timeout")
    }

    func endProbe(environmentID: String) {
        guard let probe = roamingState.activeProbe(environmentID: environmentID),
              let taken = roamingState.takeProbe(environmentID: environmentID, subID: probe.subID) else { return }
        cancelProbeEntries([taken])
    }

    func cancelProbeEntries(_ probes: [LiveReconnectRoamingState.ActiveProbe]) {
        for probe in probes { probe.timeoutItem.cancel(); _ = LiveSubscriptionHub.shared.unregister(subID: probe.subID) }
    }

    /// Dials beside every socket that has not answered since the return to the app.
    func dialReplacementsAfterWake() {
        reconnectQueue.asyncAfter(deadline: .now() + Self.wakeReplacementDelaySeconds) { [weak self] in
            guard let self, !self.isEffectivelyBackgrounded() else { return }
            let nowNs = DispatchTime.now().uptimeNanoseconds, waited = UInt64(Self.wakeReplacementDelaySeconds * 900_000_000)
            for (environmentID, socketID) in self.lock.withLock({ self.socketIDByEnv }) {
                guard let probe = self.roamingState.activeProbe(environmentID: environmentID), probe.socketID == socketID,
                      nowNs &- probe.startedNs >= waited else { continue }
                self.dialReplacement(environmentID: environmentID, beside: socketID, reason: .wake)
            }
        }
    }
}
