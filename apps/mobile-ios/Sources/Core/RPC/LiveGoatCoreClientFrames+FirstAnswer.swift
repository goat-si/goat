import Foundation

/// A host with `zero_idle_bootstrap/1` answers without a cursor and without a reset. A thread that finished while the phone was
/// away is missing from that answer, and its held card would keep running for good.
extension LiveGoatCoreClientFrames {
    func scopedCardIDs(_ cards: [[String: Any]], environmentID: String) -> [String] {
        cards.compactMap { card in
            guard let id = LiveHostCatalogStore.nonEmpty(card["id"]) else { return nil }
            let nodeID = LiveHostCatalogStore.nonEmpty((card["machine"] as? [String: Any])?["nodeId"])
            let machineID = nodeID.map { catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0 } ?? environmentID
            return HostScopedThreadID.format(environmentID: machineID, threadID: id)
        }
    }

    /// The counts sit on the cards of the coordinators, so the lists built from the cards are out of date.
    func groupCountsChanged() { lock.withLock { invalidateLiveThreadsCacheLocked() } }

    /// Drops the held cards that the complete answer did not have, except a thread that is open. True when a card went.
    func dropUnansweredCards(environmentID: String) -> Bool {
        guard let answered = groupsAndJobs.endAnswer(environmentID: environmentID) else { return false }
        let held = lock.withLock { Array((cardsByEnv[environmentID] ?? [:]).keys) }
        let gone = held.filter { id in
            guard !answered.contains(id) else { return false }
            let machineID = HostScopedThreadID.environmentID(from: id) ?? environmentID
            return shouldNotifyCardThreadChanged?(machineID, HostScopedThreadID.rawThreadID(from: id)) != true
        }
        guard !gone.isEmpty else { return false }
        let survivors: [String: LiveThreadCardLifecycleRecord] = lock.withLock {
            var cards = cardsByEnv.removeValue(forKey: environmentID) ?? [:]
            for id in gone {
                cards[id] = nil
                lifecyclesByTransportAndScoped[environmentID]?[id] = nil
                if let raw = baselineRawCardJSONByEnv[environmentID]?.removeValue(forKey: id) {
                    baselineRawCardBytesByEnv[environmentID] = max(0, (baselineRawCardBytesByEnv[environmentID] ?? 0) - raw.utf8.count)
                }
            }
            cardsByEnv[environmentID] = cards
            return gone.reduce(into: [:]) { $0[$1] = winningLifecycleLocked(forScopedID: $1)?.record }
        }
        for id in gone {
            if let record = survivors[id] { threadList.recordLifecycle(record, forScopedID: id) } else { threadList.removeLifecycle(forScopedID: id) }
        }
        return true
    }
}
