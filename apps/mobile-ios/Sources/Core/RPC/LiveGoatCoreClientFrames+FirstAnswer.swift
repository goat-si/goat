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

    /// The connection is gone. The last counts stay, and those of a linked copy go before them.
    func groupsWentAway(environmentID: String) {
        groupsAndJobs.disconnect(environmentID: environmentID, catalog: catalog)
        mainListFills.stop(environmentID: environmentID)
        groupCountsChanged()
        // Nothing more comes from there, so the list does not wait for it.
        onMainListDue?(environmentID, false)
    }

    /// Drops the held cards that the answer did not have, except a thread that is open. True when a card went. The first
    /// `cards_caught_up` completes the host itself. A linked machine is complete when a cursor names it, which a slow one is later.
    func dropUnansweredCards(_ caughtUp: [String: Any], environmentID: String) -> Bool {
        let remotes = (caughtUp["cursor"] as? [String: Any])?["remotes"] as? [[String: Any]] ?? []
        let named = remotes.compactMap { LiveHostCatalogStore.nonEmpty($0["nodeId"]) }
        let machines = Set([environmentID] + named + named.compactMap { catalog.transportEnvironmentID(forLocalNodeID: $0) })
        guard let (answered, complete) = groupsAndJobs.completeAnswer(
            environmentID: environmentID, machines: machines, subID: caughtUp["subId"] as? String
        ) else { return false }
        defer { groupsAndJobs.onAnswerComplete?(environmentID, answered, complete) }
        let held = lock.withLock { Array((cardsByEnv[environmentID] ?? [:]).keys) }
        let keepsMainRows = mainListFills.planner != nil && fleetPages.supportsZeroIdle(for: environmentID)
        let gone = held.filter { id in
            guard !answered.contains(id) else { return false }
            // Page reads follow, and say whether a quiet row of the main list is still there.
            if keepsMainRows, let thread = lock.withLock({ cardsByEnv[environmentID]?[id]?.summary }), isQuietMainRow(thread) { return false }
            let machineID = HostScopedThreadID.environmentID(from: id) ?? environmentID
            guard complete.contains(machineID) else { return false }
            return shouldNotifyCardThreadChanged?(machineID, HostScopedThreadID.rawThreadID(from: id)) != true
        }
        guard !gone.isEmpty else { return false }
        removeHeldCards(gone, environmentID: environmentID)
        return true
    }

    func removeHeldCards(_ gone: [String], environmentID: String) {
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
    }
}
