import Foundation

extension LiveGoatCoreClient {
    /// Makes the thread's connection work again before a refresh the person asked for. A machine that restarted can leave a
    /// socket that looks open and never answers, and the retry wait may still be long. Returns whether the machine answers.
    @discardableResult
    func recoverThreadConnection(
        threadID: String, machineID: String?, probeTimeout: Duration = .seconds(4), dialTimeout: Duration = .seconds(10)
    ) async -> Bool {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return false }
        let environmentID = target.transportEnvironmentID
        if let socketID = liveSocketID(environmentID) {
            let params = buildReadPageParamsJSON(target: target, before: UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger), limit: 1)
            let probeStartedNs = DispatchTime.now().uptimeNanoseconds
            let answered = await ThreadRefreshRace.finishes(within: probeTimeout) { [weak self] in
                _ = try? await self?.performCanonicalRPC(environmentID: environmentID, method: "read_page", paramsJSON: params)
            }
            if answered, liveSocketID(environmentID) != nil { return true }
            // Still delivering, only slower than the probe: a new dial would throw away what is on its way.
            if liveSocketID(environmentID) == socketID,
               connectionRecovery.heard(environmentID: environmentID, socketID: socketID, sinceNs: probeStartedNs) { return true }
            // Requests on the dead socket never finish by themselves.
            if liveSocketID(environmentID) == socketID {
                frames.rpcSession.onSocketClosed(environmentID: environmentID, socketID: socketID, closeCode: 1006)
                failPendingRPCs(for: environmentID, error: GoatCoreError.environmentOffline(environmentID: environmentID))
            }
        }
        resetPenPathsForRoaming(reason: "thread-refresh")
        // Closes the old socket, clears the retry wait and dials. The new socket subscribes the focused thread again.
        guard (try? await reconnectMachine(id: environmentID)) != nil else { return false }
        let deadline = ContinuousClock.now + dialTimeout
        while ContinuousClock.now < deadline, !Task.isCancelled {
            if liveSocketID(environmentID) != nil { return true }
            // The dial can finish between the two questions, so an ended dial counts as failed only without a socket.
            guard isDialing(environmentID) else { return liveSocketID(environmentID) != nil }
            try? await Task.sleep(for: .milliseconds(100))
        }
        return liveSocketID(environmentID) != nil
    }

    private func liveSocketID(_ environmentID: String) -> String? { lock.withLock { socketIDByEnv[environmentID] } }

    /// A dial is open or the next one is scheduled.
    private func isDialing(_ environmentID: String) -> Bool {
        guard dialBlockedUntilMs(environmentID: environmentID) == nil else { return false }
        return lock.withLock { pendingSocketIDByEnv[environmentID] != nil || reconnectWorkItemByEnv[environmentID] != nil }
    }
}

enum ThreadRefreshRace {
    private final class Once: @unchecked Sendable {
        private let lock = NSLock()
        private var continuation: CheckedContinuation<Bool, Never>?
        init(_ continuation: CheckedContinuation<Bool, Never>) { self.continuation = continuation }
        func resume(_ value: Bool) {
            let waiting = lock.withLock { () -> CheckedContinuation<Bool, Never>? in
                defer { continuation = nil }
                return continuation
            }
            waiting?.resume(returning: value)
        }
    }

    /// Whether the work ends in time. Work that hangs is left behind, because a stuck request does not react to a cancel.
    static func finishes(within timeout: Duration, _ work: @escaping @Sendable () async -> Void) async -> Bool {
        await withCheckedContinuation { continuation in
            let once = Once(continuation)
            Task { await work(); once.resume(true) }
            Task { try? await Task.sleep(for: timeout); once.resume(false) }
        }
    }
}
