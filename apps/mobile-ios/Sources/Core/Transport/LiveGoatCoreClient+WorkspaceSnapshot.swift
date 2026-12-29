import Foundation

extension LiveGoatCoreClient {
    private static let shellSnapshotIOQueue = DispatchQueue(label: "si.goat.native.live-client.shell-snapshot-io", qos: .userInitiated)

    /// Off-MainActor helper reading cached per-machine offline waiting/running counts from Rust
    /// `shell_summary` (with 5s TTL + generation guard).
    func fetchOfflineShellSummaryAsync() async -> [String: NativeShellMachineCountRecord] {
        let now = Date()
        let (cached, startGen) = lock.withLock { (cachedOfflineShellSummary, offlineShellSummaryGeneration) }
        if let cached, now.timeIntervalSince(cached.fetchedAt) < Self.offlineShellSummaryTTLSeconds { return cached.byMachine }
        let bridgeRef = bridge
        let fetched: [String: NativeShellMachineCountRecord] = await withCheckedContinuation { cont in
            Self.shellSnapshotIOQueue.async {
                let machines = bridgeRef.shellSummary()?.machines ?? []
                cont.resume(returning: Dictionary(machines.map { ($0.machineID, $0) }, uniquingKeysWith: { first, _ in first }))
            }
        }
        lock.withLock {
            perfShellSummaryQueryCount &+= 1
            if offlineShellSummaryGeneration == startGen { cachedOfflineShellSummary = (now, fetched) }
        }
        return fetched
    }

    func queryShellCardsAsync(environmentID: String? = nil, limit: UInt32 = 200) async -> [NativeShellCardRecord] {
        let bridgeRef = bridge
        return await withCheckedContinuation { cont in
            Self.shellSnapshotIOQueue.async {
                do { cont.resume(returning: try bridgeRef.queryShellCards(environmentID: environmentID, limit: limit)) }
                catch { GoatCoreLog.warning("queryShellCardsAsync failed env=\(environmentID ?? "all"): \(error)"); cont.resume(returning: []) }
            }
        }
    }

    func computeWorkspaceSnapshotAsync(shellCards: [NativeShellCardRecord]? = nil) async -> WorkspaceSnapshot {
        let resolvedCards: [NativeShellCardRecord]?
        if let shellCards {
            resolvedCards = shellCards
        } else if frames.liveThreads().isEmpty {
            lock.withLock { perfShellCardsQueryCount &+= 1 }
            resolvedCards = await queryShellCardsAsync(environmentID: nil, limit: 200)
        } else {
            resolvedCards = nil
        }
        let (connectedEnvs, anyPairedOffline) = lock.withLock { () -> (Set<String>, Bool) in
            var connected = Set<String>(), offline = false
            for envID in machineOrder where pairedMachines[envID] != nil {
                if (connectionStatusByEnv[envID] ?? .offline) == .online && socketIDByEnv[envID] != nil { connected.insert(envID) } else { offline = true }
            }
            return (connected, offline)
        }
        let anyFleetOffline = frames.catalog.liveFleetPeers(connectedTransports: connectedEnvs).contains {
            !$0.isHidden && !(connectedEnvs.contains($0.transportEnvironmentID) && $0.isEnabled && $0.isOnline)
        }
        let prefetched: [String: NativeShellMachineCountRecord] = (anyPairedOffline || anyFleetOffline) ? await fetchOfflineShellSummaryAsync() : [:]
        return buildWorkspaceSnapshot(
            shellCards: resolvedCards, allowSyncShellCardsFFI: false, allowSyncShellSummaryFFI: false, prefetchedOfflineShellSummary: prefetched
        )
    }

    func buildWorkspaceSnapshot(
        shellCards: [NativeShellCardRecord]? = nil, allowSyncShellCardsFFI: Bool = true,
        allowSyncShellSummaryFFI: Bool = true, prefetchedOfflineShellSummary: [String: NativeShellMachineCountRecord]? = nil
    ) -> WorkspaceSnapshot {
        autoreleasepool {
            buildWorkspaceSnapshotBody(
                shellCards: shellCards, allowSyncShellCardsFFI: allowSyncShellCardsFFI,
                allowSyncShellSummaryFFI: allowSyncShellSummaryFFI, prefetchedOfflineShellSummary: prefetchedOfflineShellSummary
            )
        }
    }

    private func mergeHotShellRemainder(
        base: [ThreadSummary], hotShell: NativeHotShellSnapshot?, caughtUpEnvs: Set<String>
    ) -> [ThreadSummary] {
        let authoritativeEnvs = Set(base.map(\.machineID)).union(caughtUpEnvs)
        let seenIDs = Set(base.map(\.id))
        return base + hydratedHotShellThreads(from: hotShell, machineIDFilter: nil).filter {
            !authoritativeEnvs.contains($0.machineID) && !seenIDs.contains($0.id)
        }
    }

    private func resolveOfflineShellCounts(
        anyOffline: Bool, allowSyncFFI: Bool, prefetched: [String: NativeShellMachineCountRecord]?
    ) -> [String: NativeShellMachineCountRecord] {
        if let prefetched { return prefetched }
        guard anyOffline else { return [:] }
        let now = Date()
        let (cached, startGen) = lock.withLock { (cachedOfflineShellSummary, offlineShellSummaryGeneration) }
        if let cached, now.timeIntervalSince(cached.fetchedAt) < Self.offlineShellSummaryTTLSeconds { return cached.byMachine }
        guard allowSyncFFI else { return cached?.byMachine ?? [:] }
        lock.withLock { perfShellSummaryQueryCount &+= 1 }
        let fetched = Dictionary((bridge.shellSummary()?.machines ?? []).map { ($0.machineID, $0) }, uniquingKeysWith: { first, _ in first })
        lock.withLock { if offlineShellSummaryGeneration == startGen { cachedOfflineShellSummary = (now, fetched) } }
        return fetched
    }

    private func buildWorkspaceSnapshotBody(
        shellCards: [NativeShellCardRecord]?, allowSyncShellCardsFFI: Bool,
        allowSyncShellSummaryFFI: Bool, prefetchedOfflineShellSummary: [String: NativeShellMachineCountRecord]?
    ) -> WorkspaceSnapshot {
        let hotShell = lock.withLock { cachedHotShellSnapshot }
        let liveThreads = frames.liveThreads(), caughtUpEnvs = frames.caughtUpCardEnvironments()
        let baseThreads: [ThreadSummary]
        if !liveThreads.isEmpty {
            baseThreads = liveThreads
        } else {
            let cards: [NativeShellCardRecord]
            if let provided = shellCards { cards = provided }
            else if allowSyncShellCardsFFI {
                lock.withLock { perfShellCardsQueryCount &+= 1 }
                cards = (try? bridge.queryShellCards(environmentID: nil, limit: 200)) ?? []
            } else { cards = [] }
            baseThreads = savedThreads(cards)
        }
        let threads = mergeHotShellRemainder(base: baseThreads, hotShell: hotShell, caughtUpEnvs: caughtUpEnvs)
        let inbox = frames.liveInboxItems()
        let threadCountByMachine = threads.reduce(into: [String: Int]()) { $0[$1.machineID, default: 0] += 1 }

        let (pairedRecords, connectedEnvs, activeID, envOrder, rawBotsByEnv, remotePoolBots, anyPairedOffline) = lock.withLock {
            () -> ([(record: PersistedPairedMachineRecord, status: MachineConnectionStatus, isLive: Bool)], Set<String>, String?, [String], [String: String], [(hubNodeID: String, rawJSON: String)], Bool) in
            var connected = Set<String>(), records: [(PersistedPairedMachineRecord, MachineConnectionStatus, Bool)] = [], offline = false
            records.reserveCapacity(machineOrder.count)
            for envID in machineOrder {
                guard let rec = pairedMachines[envID] else { continue }
                let status = connectionStatusByEnv[envID] ?? .offline
                let isLive = (status == .online && socketIDByEnv[envID] != nil)
                if isLive { connected.insert(envID) } else { offline = true }
                records.append((rec, status, isLive))
            }
            let activeRemoteHubIDs = Set(machineOrder.compactMap { envID -> String? in
                guard connected.contains(envID), let owner = frames.catalog.poolOwner(for: envID),
                      owner.nodeID != envID, owner.nodeID != pairedMachines[envID]?.nodeID else { return nil }
                return owner.nodeID
            })
            let remoteBots = cachedRemotePoolBotsByHub.filter { activeRemoteHubIDs.contains($0.key) }
                .sorted { $0.key < $1.key }.map { (hubNodeID: $0.key, rawJSON: $0.value.rawJSON) }
            return (records, connected, activeMachineID, machineOrder, cachedBotsRawJSONByEnv, remoteBots, offline)
        }

        // Read before the computers. A list that arrives in between then leaves a computer in both, and never in neither.
        let awaited = awaitedMachineIDs()
        let rawFleetPeers = frames.catalog.liveFleetPeers(connectedTransports: connectedEnvs)
        let anyFleetOffline = rawFleetPeers.contains { !$0.isHidden && !(connectedEnvs.contains($0.transportEnvironmentID) && $0.isEnabled && $0.isOnline) }
        let cachedCountsByMachine = resolveOfflineShellCounts(anyOffline: anyPairedOffline || anyFleetOffline, allowSyncFFI: allowSyncShellSummaryFFI, prefetched: prefetchedOfflineShellSummary)
        let hotMachinesByID = Dictionary((hotShell?.machines ?? []).map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let fleetPeerByNodeID = Dictionary(rawFleetPeers.filter { !$0.isHidden }.map { ($0.nodeID, $0) }, uniquingKeysWith: { _, latest in latest })

        var seenFleetNodeIDs = Set<String>()
        var pairedMachinesList: [MachineSummary] = []
        pairedMachinesList.reserveCapacity(pairedRecords.count)
        for entry in pairedRecords {
            let rec = entry.record
            seenFleetNodeIDs.insert(rec.environmentID); seenFleetNodeIDs.insert(rec.nodeID)
            let count = threadCountByMachine[rec.environmentID] ?? threadCountByMachine[rec.nodeID] ?? 0
            let relayed = entry.isLive ? nil : (fleetPeerByNodeID[rec.environmentID] ?? fleetPeerByNodeID[rec.nodeID])
            let viaHub = relayed.map { connectedEnvs.contains($0.transportEnvironmentID) && $0.isEnabled && $0.isOnline } ?? false
            let live = entry.isLive || viaHub
            let cached = live ? nil : (cachedCountsByMachine[rec.environmentID] ?? cachedCountsByMachine[rec.nodeID])
            let hot = live ? nil : (hotMachinesByID[rec.environmentID] ?? hotMachinesByID[rec.nodeID])
            pairedMachinesList.append(rec.toMachineSummary(
                status: viaHub ? .online : entry.status,
                activeThreadCount: max(count, viaHub ? (relayed?.activeThreadCount ?? 0) : 0),
                waitingCount: (viaHub ? relayed?.waitingCount : nil) ?? cached.map { Int($0.needsYouCards) } ?? hot?.waiting,
                runningCount: (viaHub ? relayed?.runningCount : nil) ?? cached.map { Int($0.runningCards) } ?? hot?.running
            ))
        }
        var fleetMachines: [MachineSummary] = rawFleetPeers.compactMap { peer in
            guard !peer.isHidden, seenFleetNodeIDs.insert(peer.nodeID).inserted else { return nil }
            let online = connectedEnvs.contains(peer.transportEnvironmentID) && peer.isEnabled && peer.isOnline
            let cached = online ? nil : cachedCountsByMachine[peer.nodeID], hot = online ? nil : hotMachinesByID[peer.nodeID]
            let address = peer.hostAddress.isEmpty ? (peer.isHub ? "Hub" : "via \(machineDisplayName(for: peer.transportEnvironmentID))") : peer.hostAddress
            return MachineSummary(
                id: peer.nodeID, name: peer.label, transportLabel: peer.routeKind.rawValue, status: online ? .online : .offline,
                activeThreadCount: max(threadCountByMachine[peer.nodeID] ?? 0, peer.activeThreadCount ?? 0),
                routeKind: peer.routeKind, hostAddress: address,
                waitingCount: peer.waitingCount ?? cached.map { Int($0.needsYouCards) } ?? hot?.waiting,
                runningCount: peer.runningCount ?? cached.map { Int($0.runningCards) } ?? hot?.running,
                isDirectPaired: false
            )
        }
        if rawFleetPeers.isEmpty, let cachedMachines = hotShell?.machines {
            for cached in cachedMachines where (pairedMachinesList.count + fleetMachines.count) < NativeHotShellSnapshot.maxMachines {
                guard seenFleetNodeIDs.insert(cached.id).inserted else { continue }
                fleetMachines.append(MachineSummary(
                    id: cached.id, name: cached.name, transportLabel: cached.routeKind,
                    status: connectedEnvs.isEmpty ? .connecting : .offline, activeThreadCount: threadCountByMachine[cached.id] ?? 0,
                    routeKind: ConnectionRouteKind(rawValue: cached.routeKind) ?? .penRelay,
                    hostAddress: cached.hostAddress ?? "", waitingCount: cached.waiting, runningCount: cached.running,
                    isDirectPaired: false
                ))
            }
        }
        let machines = pairedMachinesList + fleetMachines
        let activeMachine = activeID.flatMap { id in machines.first(where: { $0.id == id }) } ?? machines.first
        var bots = projectWorkspaceBots(envOrder: envOrder, rawBotsByEnv: rawBotsByEnv, remotePoolBots: remotePoolBots, inbox: inbox)
        let nodeIDByEnv = Dictionary(pairedRecords.map { ($0.record.environmentID, $0.record.nodeID) }, uniquingKeysWith: { first, _ in first })
        bots.append(contentsOf: mergeCachedHotShellBots(
            into: bots, cachedBots: hotShell?.bots, validMachineIDs: Set(machines.map(\.id)),
            connectedEnvs: connectedEnvs, rawBotsByEnv: rawBotsByEnv, nodeIDByEnv: nodeIDByEnv
        ).map { $0.toBotRosterItem() }.withReach(of: machines))

        let anyOnlineBotsPending: Bool = {
            guard bots.isEmpty, !connectedEnvs.isEmpty else { return false }
            if lock.withLock({ remotePoolBotsRefreshInFlight }) { return true }
            let primaryEnv = activeID.flatMap { id in
                connectedEnvs.contains(id) ? id : rawFleetPeers.first(where: { $0.nodeID == id && connectedEnvs.contains($0.transportEnvironmentID) })?.transportEnvironmentID
            } ?? envOrder.first(where: { connectedEnvs.contains($0) })
            guard let primaryEnv else { return false }
            if isRemotePoolHubSyncPending(connectedEnvs: connectedEnvs, primaryEnv: primaryEnv) { return true }
            if !frames.botSettings.snapshot(for: primaryEnv).botsSnapshotReady && rawBotsByEnv[primaryEnv] == nil { return true }
            if let ownerNode = frames.catalog.poolOwner(for: primaryEnv)?.nodeID,
               let ownerEnv = frames.catalog.transportEnvironmentID(forLocalNodeID: ownerNode),
               ownerEnv != primaryEnv, connectedEnvs.contains(ownerEnv) {
                return !frames.botSettings.snapshot(for: ownerEnv).botsSnapshotReady && rawBotsByEnv[ownerEnv] == nil
            }
            return false
        }()
        let snapshot = WorkspaceSnapshot(
            accountInitials: "G2", activeMachine: activeMachine, machines: machines, bots: bots, threads: threads, inboxItems: inbox,
            librarySections: LiveGoatCoreClientProjections.defaultLibrarySections(threadCount: threads.count, machineCount: machines.count),
            isBotsSyncing: bots.isEmpty && anyOnlineBotsPending,
            awaitedMachineIDs: awaited.subtracting(machines.map(\.id))
        )
        if !connectedEnvs.isEmpty && (!liveThreads.isEmpty || !bots.isEmpty) {
            scheduleHotShellPersist(from: snapshot, connectedEnvs: connectedEnvs, rawBotsByEnv: rawBotsByEnv)
        }
        return snapshot
    }

    /// Saved computers that a hub may still list. A hub that refused this phone or is turned off lists nothing any more.
    private func awaitedMachineIDs() -> Set<String> {
        guard frames.catalog.isAwaitingSavedMachines else { return [] }
        let overrides = machineStore.currentOverrides()
        let hubs = lock.withLock { machineOrder.filter { pairedMachines[$0] != nil && !revokedEnvIDs.contains($0) && !overrides.isDisabled($0) } }
        return frames.catalog.awaitedMachines(transports: hubs)
    }

    func cachedHotShellWorkspaceSnapshot() -> WorkspaceSnapshot? {
        let (hasPaired, hotShell) = lock.withLock { (!machineOrder.isEmpty, cachedHotShellSnapshot) }
        guard hasPaired, let hotShell, (!hotShell.cards.isEmpty || !hotShell.bots.isEmpty) else { return nil }
        return buildWorkspaceSnapshot(shellCards: [], allowSyncShellSummaryFFI: false)
    }

    func cachedHotShellWorkspaceSnapshotAsync() async -> WorkspaceSnapshot? {
        let (hasPaired, existing) = lock.withLock { (!machineOrder.isEmpty, cachedHotShellSnapshot) }
        guard hasPaired else { return nil }
        let hotShell: NativeHotShellSnapshot?
        if let existing { hotShell = existing }
        else if let loaded = await hotShellStore.readAsync() {
            let isFromLastLaunch = lock.withLock {
                if cachedHotShellSnapshot == nil { cachedHotShellSnapshot = loaded }
                return hotShellLastPersistKey.isEmpty
            }
            if isFromLastLaunch { frames.catalog.awaitSavedMachines(loaded.machines.map(\.id)) }
            hotShell = loaded
        } else { hotShell = nil }
        guard let hotShell, (!hotShell.cards.isEmpty || !hotShell.bots.isEmpty) else { return nil }
        return buildWorkspaceSnapshot(shellCards: [], allowSyncShellSummaryFFI: false)
    }

    func hydratedHotShellThreads(machineIDFilter: String?) -> [ThreadSummary] {
        hydratedHotShellThreads(from: lock.withLock { cachedHotShellSnapshot }, machineIDFilter: machineIDFilter)
    }

    private func hydratedHotShellThreads(from hotShell: NativeHotShellSnapshot?, machineIDFilter: String?) -> [ThreadSummary] {
        guard let cards = hotShell?.cards, !cards.isEmpty else { return [] }
        let knownMachines: Set<String> = lock.withLock {
            var ids = Set(pairedMachines.keys)
            for m in hotShell?.machines ?? [] { ids.insert(m.id) }
            return ids
        }
        return cards.compactMap { card in
            guard knownMachines.contains(card.environmentID),
                  (machineIDFilter == nil || machineIDFilter!.isEmpty || card.environmentID == machineIDFilter) else { return nil }
            return card.toThreadSummary(machineName: card.machineName ?? machineDisplayName(for: card.environmentID))
        }
    }

    private func mergeCachedHotShellBots(
        into liveBots: [BotRosterItem], cachedBots: [NativeHotShellBotSummary]?, validMachineIDs: Set<String>,
        connectedEnvs: Set<String>, rawBotsByEnv: [String: String], nodeIDByEnv: [String: String]
    ) -> [NativeHotShellBotSummary] {
        guard let cachedBots, !cachedBots.isEmpty else { return [] }
        let coveredMachines = Set(liveBots.map(\.machineID))
        var seenBotIDs = Set(liveBots.map(\.id))
        return cachedBots.filter { cached in
            let envID = cached.environmentID
            guard validMachineIDs.contains(envID), !coveredMachines.contains(envID), seenBotIDs.insert(cached.id).inserted else { return false }
            if connectedEnvs.contains(envID) {
                let snap = frames.botSettings.snapshot(for: envID)
                if isRemotePoolSecondary(environmentID: envID, localNodeID: nodeIDByEnv[envID], botSnap: snap) { return false }
                if snap.botsSnapshotReady || rawBotsByEnv[envID] != nil { return false }
            }
            return true
        }
    }

    private func scheduleHotShellPersist(from snapshot: WorkspaceSnapshot, connectedEnvs: Set<String> = [], rawBotsByEnv: [String: String] = [:]) {
        let now = Date(), dataRev = frames.workspaceDataRevision
        let (shouldSkipEarly, preBuildKey): (Bool, String) = lock.withLock {
            let key = "\(snapshot.activeMachine?.id ?? "")|\(snapshot.machines.count)|\(snapshot.threads.count)|\(snapshot.bots.count)|\(snapshot.needsYouCount)|\(dataRev)|\(workspaceStateGeneration)"
            if key == hotShellLastPreBuildKey && cachedHotShellSnapshot != nil { return (true, key) }
            if now.timeIntervalSince(hotShellLastPersistAt) < 2.0, let existing = cachedHotShellSnapshot,
               existing.activeMachineID == snapshot.activeMachine?.id, existing.bots.count == snapshot.bots.count,
               existing.machines.count == min(snapshot.machines.count, NativeHotShellSnapshot.maxMachines),
               existing.inboxCounts.needsYou == snapshot.needsYouCount { return (true, key) }
            return (false, key)
        }
        guard !shouldSkipEarly else { return }
        // The threads of a computer that is still being read are not all here. The ones saved before stay until they are.
        let filling = machinesNotAnswered(), shown = Set(snapshot.threads.map(\.id))
        if !filling.isEmpty, lock.withLock({ cachedHotShellSnapshot == nil }), var before = hotShellStore.readSync() {
            // Low memory took it out of memory only.
            lock.withLock {
                before.cards.removeAll { goneFromSavedScreen.contains($0.id) }
                if cachedHotShellSnapshot == nil { cachedHotShellSnapshot = before }
            }
        }
        let saved = filling.isEmpty ? [] : hydratedHotShellThreads(machineIDFilter: nil).filter { filling.contains($0.machineID) && !shown.contains($0.id) }
        var candidate = NativeHotShellSnapshot.build(from: snapshot, keeping: saved)
        let shouldWrite: Bool = lock.withLock {
            let preserved = mergeCachedHotShellBots(
                into: snapshot.bots, cachedBots: cachedHotShellSnapshot?.bots, validMachineIDs: Set(snapshot.machines.map(\.id)),
                connectedEnvs: connectedEnvs, rawBotsByEnv: rawBotsByEnv, nodeIDByEnv: pairedMachines.mapValues(\.nodeID)
            )
            if !preserved.isEmpty {
                candidate = NativeHotShellSnapshot(
                    schemaVersion: candidate.schemaVersion, savedAtMs: candidate.savedAtMs, activeMachineID: candidate.activeMachineID,
                    machines: candidate.machines, cards: candidate.cards, bots: candidate.bots + preserved, inboxCounts: candidate.inboxCounts
                )
            }
            let botTimes = candidate.bots.map { "\($0.id)@\($0.lastActivityAtMs ?? 0)" }.joined(separator: ",")
            let sig = "\(candidate.activeMachineID ?? "")|\(candidate.machines.count)|\(candidate.cards.count)|\(candidate.cards.first?.threadID ?? "")|\(candidate.cards.first?.updatedAtMs ?? 0)|\(botTimes)|\(candidate.inboxCounts.needsYou)"
            goneFromSavedScreen = []
            cachedHotShellSnapshot = candidate; hotShellLastPersistAt = now; hotShellLastPreBuildKey = preBuildKey
            guard sig != hotShellLastPersistKey else { return false }
            hotShellLastPersistKey = sig
            return true
        }
        if shouldWrite { hotShellStore.writeAsync(candidate) }
    }

    private func projectWorkspaceBots(
        envOrder: [String], rawBotsByEnv: [String: String], remotePoolBots: [(hubNodeID: String, rawJSON: String)], inbox: [InboxDecisionItem]
    ) -> [BotRosterItem] {
        let nodeIDByEnv: [String: String] = lock.withLock {
            Dictionary(envOrder.compactMap { env in pairedMachines[env].map { (env, $0.nodeID) } }, uniquingKeysWith: { _, latest in latest })
        }
        var parsedByEnv: [(envID: String, profiles: [ParsedBotProfile])] = []
        var neededRawIDsByEnv: [String: Set<String>] = [:], covered = Set<String>()
        for envID in envOrder {
            let snap = frames.botSettings.snapshot(for: envID)
            if isRemotePoolSecondary(environmentID: envID, localNodeID: nodeIDByEnv[envID], botSnap: snap) { continue }
            let profiles: [ParsedBotProfile] = !snap.botsByID.isEmpty
                ? frames.parsedBotProfiles(environmentID: envID, botsByID: snap.botsByID)
                : (!snap.botsSnapshotReady ? rawBotsByEnv[envID].map { frames.parsedBotBundle(bundleKey: "env:\(envID)", rawJSON: $0) } ?? [] : [])
            guard !profiles.isEmpty else { continue }
            parsedByEnv.append((envID, profiles)); covered.insert(envID)
            if let node = nodeIDByEnv[envID] { covered.insert(node) }
            for p in profiles { neededRawIDsByEnv[envID, default: []].formUnion(p.openRawThreadIDs) }
        }
        var parsedByRemoteHub: [(hubNodeID: String, profiles: [ParsedBotProfile])] = []
        for entry in remotePoolBots where !covered.contains(entry.hubNodeID) {
            let profiles = frames.parsedBotBundle(bundleKey: "hub:\(entry.hubNodeID)", rawJSON: entry.rawJSON)
            guard !profiles.isEmpty else { continue }
            parsedByRemoteHub.append((entry.hubNodeID, profiles))
            for p in profiles { neededRawIDsByEnv[entry.hubNodeID, default: []].formUnion(p.openRawThreadIDs) }
        }
        guard !parsedByEnv.isEmpty || !parsedByRemoteHub.isEmpty else { return [] }
        for ask in inbox where !ask.routedToParent && !ask.machineID.isEmpty {
            let raw = HostScopedThreadID.rawThreadID(from: ask.threadID)
            if !raw.isEmpty { neededRawIDsByEnv[ask.machineID, default: []].insert(raw) }
        }
        let threadIndex = frames.liveThreadsAndMetadataForBots(rawIDsByEnv: neededRawIDsByEnv)
        var result: [BotRosterItem] = [], seenKeys = Set<String>(), mainBotKeys = Set<String>()
        func appendProjected(_ envID: String, _ profiles: [ParsedBotProfile], includeMeta: Bool) {
            for p in profiles where p.isMain { mainBotKeys.insert("\(envID)::\(p.id)") }
            let projected = LiveGoatCoreClientProjections.projectBots(
                parsed: profiles, environmentID: envID, threadsByRawID: threadIndex.byMachineAndRaw[envID] ?? [:],
                metadataByRawID: includeMeta ? (threadIndex.metadataByEnvAndRaw[envID] ?? [:]) : [:],
                facesByRawID: (threadIndex.metadataByEnvAndRaw[envID] ?? [:]).compactMapValues(\.face),
                workersByRawID: threadIndex.workersByEnvAndRaw[envID] ?? [:], inboxItems: inbox
            )
            for bot in projected where seenKeys.insert("\(bot.machineID)::\(bot.id)").inserted { result.append(bot) }
        }
        for e in parsedByEnv { appendProjected(e.envID, e.profiles, includeMeta: true) }
        for e in parsedByRemoteHub { appendProjected(e.hubNodeID, e.profiles, includeMeta: false) }
        if let mainIdx = result.firstIndex(where: { mainBotKeys.contains("\($0.machineID)::\($0.id)") }), mainIdx > 0 {
            result.insert(result.remove(at: mainIdx), at: 0)
        }
        return result
    }

    func machineDisplayName(for environmentID: String) -> String {
        frames.hostLabel(for: environmentID) ?? lock.withLock { pairedMachines[environmentID]?.displayName }
            ?? frames.catalog.fleetPeer(nodeID: environmentID)?.label ?? environmentID
    }

    func persistMachinesSnapshot() {
        retryMachineHydrationIfNeeded()
        machineStore.savePairedMachines(lock.withLock { machineOrder.compactMap { pairedMachines[$0] } })
    }

    func toggleReviewedDiffFileState(key: String) -> Bool {
        lock.withLock { reviewedDiffKeys.contains(key) ? { reviewedDiffKeys.remove(key); return false }() : { reviewedDiffKeys.insert(key); return true }() }
    }

    func rememberTerminalSessions(_ sessions: [TerminalSessionItem]) {
        lock.withLock {
            for s in sessions { cachedTerminals[s.sessionID] = s }
            if cachedTerminals.count > Self.maxCachedTerminals {
                for key in cachedTerminals.keys.prefix(cachedTerminals.count - Self.maxCachedTerminals) { cachedTerminals.removeValue(forKey: key) }
            }
        }
    }

    func reconcileTerminalSessions(environmentID: String, rawThreadID: String, sessions: [TerminalSessionItem]) {
        lock.withLock {
            let incoming = Set(sessions.map(\.sessionID))
            for (id, ex) in cachedTerminals where ex.environmentID == environmentID && HostScopedThreadID.rawThreadID(from: ex.threadID) == rawThreadID && !incoming.contains(id) {
                cachedTerminals.removeValue(forKey: id)
            }
            for s in sessions { cachedTerminals[s.sessionID] = s }
        }
    }

    func updateCachedTerminalStatus(environmentID: String, sessionID: String, status: TerminalStatus, exitCode: Int?) {
        lock.withLock {
            guard let ex = cachedTerminals[sessionID] else { return }
            cachedTerminals[sessionID] = TerminalSessionItem(
                sessionID: ex.sessionID, environmentID: ex.environmentID.isEmpty ? environmentID : ex.environmentID,
                threadID: ex.threadID, cwd: ex.cwd, status: status,
                exitCode: (status == .running || status == .starting) ? nil : (exitCode ?? ex.exitCode),
                dimensions: ex.dimensions, metadata: ex.metadata, reconnectGeneration: ex.reconnectGeneration,
                cursor: ex.cursor, outputLines: ex.outputLines
            )
        }
    }

    func clearCachedTerminals(environmentID: String) { lock.withLock { cachedTerminals = cachedTerminals.filter { $0.value.environmentID != environmentID } } }
    func connectedEnvironmentIDs() -> [String] { lock.withLock { machineOrder.filter { socketIDByEnv[$0] != nil } } }
    func cachedTerminalSession(id: String) -> TerminalSessionItem? { lock.withLock { cachedTerminals[id] } }
    func removeCachedTerminalSession(id: String) { lock.withLock { _ = cachedTerminals.removeValue(forKey: id) } }
    func allCachedTerminalSessions() -> [TerminalSessionItem] { lock.withLock { Array(cachedTerminals.values) } }

    func rememberPullRequests(_ items: [PrSummaryItem]) {
        lock.withLock {
            for item in items { cachedPullRequests[item.prID] = item }
            if cachedPullRequests.count > Self.maxCachedPullRequests {
                for key in cachedPullRequests.keys.prefix(cachedPullRequests.count - Self.maxCachedPullRequests) { cachedPullRequests.removeValue(forKey: key) }
            }
        }
    }

    func cachedPullRequest(id: String) -> PrSummaryItem? { lock.withLock { cachedPullRequests[id] } }
    func cachedReviewComments(forPath path: String) -> [PrReviewCommentItem] { lock.withLock { cachedReviewCommentsList.filter { $0.path == path } } }
    func firstKnownPullRequestRef() -> [String: Any]? { lock.withLock { cachedPullRequests.values.first.map { ["host": "github.com", "repository": $0.repo, "number": $0.number] } } }

    func pullRequestWireRef(for prID: String) -> [String: Any] {
        if let pr = cachedPullRequest(id: prID) { return ["host": "github.com", "repository": pr.repo, "number": pr.number] }
        let parts = prID.split(separator: "#", maxSplits: 1)
        return ["host": "github.com", "repository": parts.count == 2 ? String(parts[0]) : prID, "number": parts.count == 2 ? (UInt64(parts[1]) ?? 0) : 0]
    }
}
