import Foundation

/// The socket a machine is reached on now. A subscription lives only as long as the socket it was sent on.
protocol ThreadListSocketClient: Sendable {
    func liveSocketID(environmentID: String) -> String?
}

extension LiveGoatCoreClient: ThreadListSocketClient {
    func liveSocketID(environmentID: String) -> String? { lock.withLock { socketIDByEnv[environmentID] } }
}

extension CutoverGatedGoatCoreClient: ThreadListSocketClient {
    func liveSocketID(environmentID: String) -> String? {
        (readyForwardingTarget as? any ThreadListSocketClient)?.liveSocketID(environmentID: environmentID)
    }
}

extension DeferredLiveGoatCoreClient: ThreadListSocketClient {
    func liveSocketID(environmentID: String) -> String? {
        (resolveForPenPairing() as? any ThreadListSocketClient)?.liveSocketID(environmentID: environmentID)
    }
}
