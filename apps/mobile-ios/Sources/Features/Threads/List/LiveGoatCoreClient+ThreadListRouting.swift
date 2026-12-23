import Foundation

/// The computer that keeps a thread's groups, and the thread's machine as that computer names it.
struct ThreadGroupRoute: Sendable, Equatable {
    let environmentID: String
    /// Nil for the computer's own threads. A machine the phone is also paired with has two names: this node ID, and the
    /// phone's own environment ID, which no other client knows.
    let nodeID: String?
    /// The machine's node ID in every case, for a group another computer keeps.
    let machineNodeID: String?
}

/// How the phone reaches a machine and a thread now.
protocol ThreadListRoutingClient: Sendable {
    /// A subscription lives only as long as the socket it was sent on. Nil for a machine without one, like a relayed peer.
    func liveSocketID(environmentID: String) -> String?
    func groupRoute(threadID: String) -> ThreadGroupRoute?
    /// What the list reads from host answers; nil before the live client is up.
    var listFacts: LiveThreadListFacts? { get }
    func contextUsage(threadID: String) -> ThreadCardUsage?
    func hasActiveRun(threadID: String) -> Bool
}

extension LiveGoatCoreClient: ThreadListRoutingClient {
    func liveSocketID(environmentID: String) -> String? { lock.withLock { socketIDByEnv[environmentID] } }
    var listFacts: LiveThreadListFacts? { frames.threadList.facts }
    func contextUsage(threadID: String) -> ThreadCardUsage? {
        frames.threadList.lifecycleRecord(forScopedID: threadID)?.contextUsage
    }
    func hasActiveRun(threadID: String) -> Bool {
        frames.threadList.lifecycleRecord(forScopedID: threadID)?.hasActiveRun ?? false
    }

    func groupRoute(threadID: String) -> ThreadGroupRoute? {
        frames.threadList.lifecycleRecord(forScopedID: threadID).map { record in
            let environmentID = record.transportEnvironmentID
            return ThreadGroupRoute(
                environmentID: environmentID, nodeID: record.remoteMachineNodeID,
                machineNodeID: record.remoteMachineNodeID ?? lock.withLock { pairedMachines[environmentID]?.nodeID }
            )
        }
    }
}

extension CutoverGatedGoatCoreClient: ThreadListRoutingClient {
    private var routing: (any ThreadListRoutingClient)? { readyForwardingTarget as? any ThreadListRoutingClient }
    func hasActiveRun(threadID: String) -> Bool { routing?.hasActiveRun(threadID: threadID) ?? false }
    func liveSocketID(environmentID: String) -> String? { routing?.liveSocketID(environmentID: environmentID) }
    func groupRoute(threadID: String) -> ThreadGroupRoute? { routing?.groupRoute(threadID: threadID) }
    var listFacts: LiveThreadListFacts? { routing?.listFacts }
    func contextUsage(threadID: String) -> ThreadCardUsage? { routing?.contextUsage(threadID: threadID) }
}

extension DeferredLiveGoatCoreClient: ThreadListRoutingClient {
    /// Drawing a row must not start the live client.
    private var routing: (any ThreadListRoutingClient)? { resolvedClientIfReady() as? any ThreadListRoutingClient }
    func hasActiveRun(threadID: String) -> Bool { routing?.hasActiveRun(threadID: threadID) ?? false }
    func liveSocketID(environmentID: String) -> String? { routing?.liveSocketID(environmentID: environmentID) }
    func groupRoute(threadID: String) -> ThreadGroupRoute? { routing?.groupRoute(threadID: threadID) }
    var listFacts: LiveThreadListFacts? { routing?.listFacts }
    func contextUsage(threadID: String) -> ThreadCardUsage? { routing?.contextUsage(threadID: threadID) }
}
