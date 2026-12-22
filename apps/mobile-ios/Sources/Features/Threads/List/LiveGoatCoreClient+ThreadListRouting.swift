import Foundation

/// The computer that keeps a thread's groups, and the thread's machine as that computer names it.
struct ThreadGroupRoute: Sendable, Equatable {
    let environmentID: String
    /// Nil for the computer's own threads. A machine the phone is also paired with has two names: this node ID, and the
    /// phone's own environment ID, which no other client knows.
    let nodeID: String?
}

/// How the phone reaches a machine and a thread now.
protocol ThreadListRoutingClient: Sendable {
    /// A subscription lives only as long as the socket it was sent on. Nil for a machine without one, like a relayed peer.
    func liveSocketID(environmentID: String) -> String?
    func groupRoute(threadID: String) -> ThreadGroupRoute?
}

extension LiveGoatCoreClient: ThreadListRoutingClient {
    func liveSocketID(environmentID: String) -> String? { lock.withLock { socketIDByEnv[environmentID] } }

    func groupRoute(threadID: String) -> ThreadGroupRoute? {
        frames.threadList.lifecycleRecord(forScopedID: threadID).map {
            ThreadGroupRoute(environmentID: $0.transportEnvironmentID, nodeID: $0.remoteMachineNodeID)
        }
    }
}

extension CutoverGatedGoatCoreClient: ThreadListRoutingClient {
    private var routing: (any ThreadListRoutingClient)? { readyForwardingTarget as? any ThreadListRoutingClient }
    func liveSocketID(environmentID: String) -> String? { routing?.liveSocketID(environmentID: environmentID) }
    func groupRoute(threadID: String) -> ThreadGroupRoute? { routing?.groupRoute(threadID: threadID) }
}

extension DeferredLiveGoatCoreClient: ThreadListRoutingClient {
    private var routing: (any ThreadListRoutingClient)? { resolveForPenPairing() as? any ThreadListRoutingClient }
    func liveSocketID(environmentID: String) -> String? { routing?.liveSocketID(environmentID: environmentID) }
    func groupRoute(threadID: String) -> ThreadGroupRoute? { routing?.groupRoute(threadID: threadID) }
}
