import Foundation

extension LiveGoatCoreClient {
    private static let shellSnapshotIOQueue = DispatchQueue(
        label: "si.goat.native.live-client.shell-snapshot-io",
        qos: .userInitiated
    )

    /// Off-MainActor helper reading cached per-machine offline waiting/running counts from Rust
    /// `shell_summary` (with 5s TTL + generation guard) so MainActor callers never block on 21+ SQLite FFI reads.
    func fetchOfflineShellSummaryAsync() async -> [String: NativeShellMachineCountRecord] {
        let now = Date()
        let (cached, startGen) = lock.withLock { (cachedOfflineShellSummary, offlineShellSummaryGeneration) }
        if let cached,
           now.timeIntervalSince(cached.fetchedAt) < Self.offlineShellSummaryTTLSeconds {
            return cached.byMachine
        }
        let bridgeRef = bridge
        let fetched: [String: NativeShellMachineCountRecord] = await withCheckedContinuation { continuation in
            Self.shellSnapshotIOQueue.async {
                let machines = bridgeRef.shellSummary()?.machines ?? []
                let map = Dictionary(
                    machines.map { ($0.machineID, $0) },
                    uniquingKeysWith: { first, _ in first }
                )
                continuation.resume(returning: map)
            }
        }
        lock.withLock {
            perfShellSummaryQueryCount &+= 1
            if offlineShellSummaryGeneration == startGen {
                cachedOfflineShellSummary = (fetchedAt: now, byMachine: fetched)
            }
        }
        return fetched
    }

    /// Off-MainActor helper querying cached SQLite shell cards without blocking MainActor.
    func queryShellCardsAsync(environmentID: String? = nil, limit: UInt32 = 200) async -> [NativeShellCardRecord] {
        let bridgeRef = bridge
        return await withCheckedContinuation { continuation in
            Self.shellSnapshotIOQueue.async {
                do {
                    let cards = try bridgeRef.queryShellCards(environmentID: environmentID, limit: limit)
                    continuation.resume(returning: cards)
                } catch {
                    GoatCoreLog.warning("queryShellCardsAsync failed env=\(environmentID ?? "all"): \(error)")
                    continuation.resume(returning: [])
                }
            }
        }
    }

    /// Non-blocking async workspace snapshot builder that prefetches SQLite shell cards and offline
    /// `shellSummary()` off-MainActor before projecting the snapshot.
    func buildWorkspaceSnapshotAsync(
        shellCards: [NativeShellCardRecord]? = nil
    ) async -> WorkspaceSnapshot {
        let resolvedShellCards: [NativeShellCardRecord]?
        if let shellCards {
            resolvedShellCards = shellCards
        } else if frames.liveThreads().isEmpty {
            lock.withLock { perfShellCardsQueryCount &+= 1 }
            resolvedShellCards = await queryShellCardsAsync(environmentID: nil, limit: 200)
        } else {
            resolvedShellCards = nil
        }
        let (connectedEnvs, anyPairedOffline) = lock.withLock { () -> (Set<String>, Bool) in
            var connected = Set<String>()
            var offlineFound = false
            for envID in machineOrder {
                guard pairedMachines[envID] != nil else { continue }
                let status = connectionStatusByEnv[envID] ?? .offline
                if status == .online && socketIDByEnv[envID] != nil {
                    connected.insert(envID)
                } else {
                    offlineFound = true
                }
            }
            return (connected, offlineFound)
        }
        let anyFleetOffline = frames.catalog.liveFleetPeers(connectedTransports: connectedEnvs).contains { peer in
            guard !peer.isHidden else { return false }
            let transportOnline = connectedEnvs.contains(peer.transportEnvironmentID)
            return !(transportOnline && peer.isEnabled && peer.isOnline)
        }
        let prefetchedSummary: [String: NativeShellMachineCountRecord]? = (anyPairedOffline || anyFleetOffline)
            ? await fetchOfflineShellSummaryAsync()
            : [:]
        return buildWorkspaceSnapshot(
            shellCards: resolvedShellCards,
            allowSyncShellCardsFFI: false,
            allowSyncShellSummaryFFI: false,
            prefetchedOfflineShellSummary: prefetchedSummary
        )
    }

    func fetchThreadSummary(
        environmentID: String,
        rawThreadID: String,
        fallbackPinned: Bool?,
        fallbackArchived: Bool?
    ) async throws -> ThreadSummary {
        let scoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        // Search deduped live threads across transports so relayed remote threads (stored under
        // hub transport envID rather than `remoteNodeID`) resolve their real card summary.
        if let live = frames.liveThreads().first(where: { $0.id == scoped }) {
            return live.copying(
                isPinned: fallbackPinned ?? live.isPinned,
                isArchived: fallbackArchived ?? live.isArchived
            )
        }
        let cards = (try? bridge.queryShellCards(environmentID: environmentID, limit: 200)) ?? []
        if let card = cards.first(where: { $0.threadID == rawThreadID }) {
            let base = LiveGoatCoreClientProjections.projectThreadSummary(from: card, machineNameLookup: machineDisplayName(for:))
            return ThreadSummary(
                id: base.id, title: base.title, projectName: base.projectName, machineName: base.machineName,
                previewText: base.previewText, runState: base.runState,
                unreadCount: base.unreadCount, isPinned: fallbackPinned ?? base.isPinned,
                isArchived: fallbackArchived ?? base.isArchived, isOwnedAgent: base.isOwnedAgent, machineID: base.machineID,
                status: base.status, projectID: base.projectID, projectTitle: base.projectTitle,
                projectWorkspaceRoot: base.projectWorkspaceRoot, updatedAt: base.updatedAt
            )
        }
        return ThreadSummary(
            id: scoped,
            title: rawThreadID, projectName: "", machineName: machineDisplayName(for: environmentID),
            previewText: "", runState: .idle, unreadCount: 0,
            isPinned: fallbackPinned ?? false, isArchived: fallbackArchived ?? false, isOwnedAgent: true, machineID: environmentID,
            status: .ready
        )
    }

    func buildWorkspaceSnapshot(
        shellCards: [NativeShellCardRecord]? = nil,
        allowSyncShellCardsFFI: Bool = true,
        allowSyncShellSummaryFFI: Bool = true,
        prefetchedOfflineShellSummary: [String: NativeShellMachineCountRecord]? = nil
    ) -> WorkspaceSnapshot {
        let hotShell = lock.withLock { cachedHotShellSnapshot }
        let liveThreads = frames.liveThreads()
        let caughtUpEnvs = frames.caughtUpCardEnvironments()
        let threads: [ThreadSummary]
        if !liveThreads.isEmpty {
            // Merge cached hot-shell cards per machine so when Host 1 connects first (1/21),
            // cached cards for Hosts 2..21 stay populated on screen AND in `hot-shell-v1.json`
            // until each host delivers its own live cards or `cards_caught_up`.
            let authoritativeEnvs = Set(liveThreads.map(\.machineID)).union(caughtUpEnvs)
            let liveIDs = Set(liveThreads.map(\.id))
            let cachedRemainder = hydratedHotShellThreads(from: hotShell, machineIDFilter: nil).filter {
                !authoritativeEnvs.contains($0.machineID) && !liveIDs.contains($0.id)
            }
            threads = liveThreads + cachedRemainder
        } else {
            let fallbackCards: [NativeShellCardRecord]
            if let provided = shellCards {
                fallbackCards = provided
            } else if allowSyncShellCardsFFI {
                lock.withLock { perfShellCardsQueryCount &+= 1 }
                fallbackCards = (try? bridge.queryShellCards(environmentID: nil, limit: 200)) ?? []
            } else {
                fallbackCards = []
            }
            let sqliteThreads = fallbackCards.map { card in
                LiveGoatCoreClientProjections.projectThreadSummary(from: card, machineNameLookup: machineDisplayName(for:))
            }
            let authoritativeEnvs = Set(sqliteThreads.map(\.machineID)).union(caughtUpEnvs)
            let sqliteIDs = Set(sqliteThreads.map(\.id))
            let cachedRemainder = hydratedHotShellThreads(from: hotShell, machineIDFilter: nil).filter {
                !authoritativeEnvs.contains($0.machineID) && !sqliteIDs.contains($0.id)
            }
            threads = sqliteThreads + cachedRemainder
        }
        // #6664: Inbox is fed strictly by authoritative live `HostFrame::Inbox` frames
        // (zero activity-feed fallback, so running/unread-done/snoozed activities never leak
        // into the Inbox tab or turn the online machine pill dot orange).
        let inbox: [InboxDecisionItem] = frames.liveInboxItems()
        let threadCountByMachine: [String: Int] = threads.reduce(into: [:]) { counts, thread in
            counts[thread.machineID, default: 0] += 1
        }
        let (pairedRecords, connectedEnvs, activeID, envOrder, rawBotsByEnv, remotePoolBots, anyPairedOffline) = lock.withLock {
            () -> ([(record: PersistedPairedMachineRecord, status: MachineConnectionStatus, isLive: Bool)], Set<String>, String?, [String], [String: String], [(hubNodeID: String, rawJSON: String)], Bool) in
            var connected = Set<String>()
            var records: [(PersistedPairedMachineRecord, MachineConnectionStatus, Bool)] = []
            records.reserveCapacity(machineOrder.count)
            var offlineFound = false
            for envID in machineOrder {
                guard let rec = pairedMachines[envID] else { continue }
                let status = connectionStatusByEnv[envID] ?? .offline
                let isLiveMachine = (status == .online && socketIDByEnv[envID] != nil)
                if isLiveMachine {
                    connected.insert(envID)
                } else {
                    offlineFound = true
                }
                records.append((rec, status, isLiveMachine))
            }
            let activeRemoteHubIDs: Set<String> = Set(
                machineOrder.compactMap { envID -> String? in
                    guard connected.contains(envID),
                          let owner = frames.catalog.poolOwner(for: envID) else { return nil }
                    let localNode = pairedMachines[envID]?.nodeID
                    guard owner.nodeID != envID, owner.nodeID != localNode else { return nil }
                    return owner.nodeID
                }
            )
            let remoteBots = cachedRemotePoolBotsByHub
                .filter { activeRemoteHubIDs.contains($0.key) }
                .sorted { $0.key < $1.key }
                .map { (hubNodeID: $0.key, rawJSON: $0.value.rawJSON) }
            return (records, connected, activeMachineID, machineOrder, cachedBotsRawJSONByEnv, remoteBots, offlineFound)
        }
        let rawFleetPeers = frames.catalog.liveFleetPeers(connectedTransports: connectedEnvs)
        let anyFleetOffline = rawFleetPeers.contains { peer in
            guard !peer.isHidden else { return false }
            let transportOnline = connectedEnvs.contains(peer.transportEnvironmentID)
            return !(transportOnline && peer.isEnabled && peer.isOnline)
        }
        // R7-06: cached per-machine waiting/running counts from Rust `shell_summary` apply strictly
        // to non-live machines (`useFleetMachines.ts:317-366`), so skip the FFI query when all machines
        // are online and cache with a 5s TTL (invalidated on socket state changes) so a single offline
        // host in a 20/21 fleet never triggers 22x SQLite reads on every workspace refresh.
        let cachedCountsByMachine: [String: NativeShellMachineCountRecord]
        if let prefetchedOfflineShellSummary {
            cachedCountsByMachine = prefetchedOfflineShellSummary
        } else if anyPairedOffline || anyFleetOffline {
            let now = Date()
            let (cached, startGen) = lock.withLock { (cachedOfflineShellSummary, offlineShellSummaryGeneration) }
            if let cached,
               now.timeIntervalSince(cached.fetchedAt) < Self.offlineShellSummaryTTLSeconds {
                cachedCountsByMachine = cached.byMachine
            } else if allowSyncShellSummaryFFI {
                lock.withLock { perfShellSummaryQueryCount &+= 1 }
                let fetched = Dictionary(
                    (bridge.shellSummary()?.machines ?? []).map { ($0.machineID, $0) },
                    uniquingKeysWith: { first, _ in first }
                )
                lock.withLock {
                    if offlineShellSummaryGeneration == startGen {
                        cachedOfflineShellSummary = (fetchedAt: now, byMachine: fetched)
                    }
                }
                cachedCountsByMachine = fetched
            } else {
                cachedCountsByMachine = cached?.byMachine ?? [:]
            }
        } else {
            cachedCountsByMachine = [:]
        }
        let hotShellMachinesByID: [String: NativeHotShellMachineSummary] = Dictionary(
            (hotShell?.machines ?? []).map { ($0.id, $0) },
            uniquingKeysWith: { first, _ in first }
        )
        var seenFleetNodeIDs = Set<String>()
        var pairedMachinesList: [MachineSummary] = []
        pairedMachinesList.reserveCapacity(pairedRecords.count)
        for entry in pairedRecords {
            let rec = entry.record
            seenFleetNodeIDs.insert(rec.environmentID)
            seenFleetNodeIDs.insert(rec.nodeID)
            let count = threadCountByMachine[rec.environmentID] ?? 0
            let cached = entry.isLive ? nil : (cachedCountsByMachine[rec.environmentID] ?? cachedCountsByMachine[rec.nodeID])
            let hotMachine = entry.isLive ? nil : (hotShellMachinesByID[rec.environmentID] ?? hotShellMachinesByID[rec.nodeID])
            let waitingCount = cached.map { Int($0.needsYouCards) } ?? hotMachine?.waiting
            let runningCount = cached.map { Int($0.runningCards) } ?? hotMachine?.running
            pairedMachinesList.append(
                rec.toMachineSummary(
                    status: entry.status,
                    activeThreadCount: count,
                    waitingCount: waitingCount,
                    runningCount: runningCount
                )
            )
        }
        var fleetMachines: [MachineSummary] = rawFleetPeers.compactMap { peer -> MachineSummary? in
            guard !peer.isHidden, seenFleetNodeIDs.insert(peer.nodeID).inserted else { return nil }
            let transportOnline = connectedEnvs.contains(peer.transportEnvironmentID)
            let peerStatus: MachineConnectionStatus = (transportOnline && peer.isEnabled && peer.isOnline) ? .online : .offline
            let threadCount = threadCountByMachine[peer.nodeID] ?? 0
            let cached = (peerStatus == .online) ? nil : cachedCountsByMachine[peer.nodeID]
            let hotMachine = (peerStatus == .online) ? nil : hotShellMachinesByID[peer.nodeID]
            let hubName = machineDisplayName(for: peer.transportEnvironmentID)
            let address = peer.hostAddress.isEmpty ? (peer.isHub ? "Hub" : "via \(hubName)") : peer.hostAddress
            return MachineSummary(
                id: peer.nodeID,
                name: peer.label,
                transportLabel: peer.routeKind.rawValue,
                status: peerStatus,
                activeThreadCount: max(threadCount, peer.activeThreadCount ?? 0),
                routeKind: peer.routeKind,
                hostAddress: address,
                waitingCount: peer.waitingCount ?? cached.map { Int($0.needsYouCards) } ?? hotMachine?.waiting,
                runningCount: peer.runningCount ?? cached.map { Int($0.runningCards) } ?? hotMachine?.running
            )
        }
        // Cold-start fleet hydration: before `subscribe_fleet` arrives from 0/21 connecting sockets,
        // hydrate cached fleet peers from the persisted hot-shell snapshot (up to 30 total machines).
        if rawFleetPeers.isEmpty, let cachedMachines = hotShell?.machines, !cachedMachines.isEmpty {
            let maxMachines = NativeHotShellSnapshot.maxMachines
            for cached in cachedMachines where (pairedMachinesList.count + fleetMachines.count) < maxMachines {
                guard seenFleetNodeIDs.insert(cached.id).inserted else { continue }
                let routeKind = ConnectionRouteKind(rawValue: cached.routeKind) ?? .penRelay
                fleetMachines.append(MachineSummary(
                    id: cached.id,
                    name: cached.name,
                    transportLabel: cached.routeKind,
                    status: connectedEnvs.isEmpty ? .connecting : .offline,
                    activeThreadCount: threadCountByMachine[cached.id] ?? 0,
                    routeKind: routeKind,
                    hostAddress: cached.hostAddress ?? "",
                    waitingCount: cached.waiting,
                    runningCount: cached.running
                ))
            }
        }
        let machines = pairedMachinesList + fleetMachines
        let activeMachine = activeID.flatMap { id in machines.first(where: { $0.id == id }) } ?? machines.first
        var bots = projectWorkspaceBots(
            envOrder: envOrder,
            rawBotsByEnv: rawBotsByEnv,
            remotePoolBots: remotePoolBots,
            inbox: inbox
        )
        // Cold-start bot hydration: for environments whose live bot frames / RPCs haven't arrived yet,
        // hydrate cached bot roster summaries from `NativeHotShellSnapshot` so BotsTab never blanks
        // while 0/21 sockets are still connecting. Once a connected host returns an authoritative
        // `bots_snapshot` OR `list_bots` response (even if empty `{"bots":[]}`), never resurrect cached bots.
        let hydratedCachedBots = mergeCachedHotShellBots(
            into: bots,
            cachedBots: hotShell?.bots,
            validMachineIDs: Set(machines.map(\.id)),
            connectedEnvs: connectedEnvs,
            rawBotsByEnv: rawBotsByEnv
        )
        bots.append(contentsOf: hydratedCachedBots.map { $0.toBotRosterItem() })
        let anyOnlineBotsPending: Bool = {
            guard bots.isEmpty, !connectedEnvs.isEmpty else { return false }
            if lock.withLock({ remotePoolBotsRefreshInFlight }) { return true }
            let primaryEnv: String? = activeID.flatMap { id in
                connectedEnvs.contains(id) ? id : rawFleetPeers.first(where: { $0.nodeID == id && connectedEnvs.contains($0.transportEnvironmentID) })?.transportEnvironmentID
            } ?? envOrder.first(where: { connectedEnvs.contains($0) })
            guard let primaryEnv else { return false }
            if !frames.botSettings.snapshot(for: primaryEnv).botsSnapshotReady && rawBotsByEnv[primaryEnv] == nil { return true }
            if let ownerNode = frames.catalog.poolOwner(for: primaryEnv)?.nodeID,
               let ownerEnv = frames.catalog.transportEnvironmentID(forLocalNodeID: ownerNode),
               ownerEnv != primaryEnv, connectedEnvs.contains(ownerEnv) {
                return !frames.botSettings.snapshot(for: ownerEnv).botsSnapshotReady && rawBotsByEnv[ownerEnv] == nil
            }
            return false
        }()
        let snapshot = WorkspaceSnapshot(
            accountInitials: "G2", activeMachine: activeMachine, machines: machines, bots: bots,
            threads: threads, inboxItems: inbox,
            librarySections: LiveGoatCoreClientProjections.defaultLibrarySections(threadCount: threads.count, machineCount: machines.count),
            isBotsSyncing: bots.isEmpty && anyOnlineBotsPending
        )
        // Persist compacted hot-shell snapshot (<=256 KiB / <=30 machines / <=50 cards + bots)
        // whenever live connected data is present (never overwrite good cache with empty cold-start data).
        if !connectedEnvs.isEmpty && (!liveThreads.isEmpty || !bots.isEmpty) {
            scheduleHotShellPersist(from: snapshot, connectedEnvs: connectedEnvs, rawBotsByEnv: rawBotsByEnv)
        }
        return snapshot
    }

    /// Returns an immediate synchronous cached workspace snapshot hydrated from in-memory hot-shell
    /// cache (plus paired machine records) for Frame 0 cold-launch rendering without blocking MainActor
    /// on synchronous SQLite `shellSummary()` FFI reads.
    func cachedHotShellWorkspaceSnapshot() -> WorkspaceSnapshot? {
        let (hasPaired, hotShell) = lock.withLock { (!machineOrder.isEmpty, cachedHotShellSnapshot) }
        guard hasPaired, let hotShell, (!hotShell.cards.isEmpty || !hotShell.bots.isEmpty) else {
            return nil
        }
        return buildWorkspaceSnapshot(shellCards: [], allowSyncShellSummaryFFI: false)
    }

    /// Off-MainActor async variant of `cachedHotShellWorkspaceSnapshot()` that warms `hotShellStore`
    /// on its background I/O queue before projecting the cached workspace snapshot.
    func cachedHotShellWorkspaceSnapshotAsync() async -> WorkspaceSnapshot? {
        let (hasPaired, existing) = lock.withLock { (!machineOrder.isEmpty, cachedHotShellSnapshot) }
        guard hasPaired else { return nil }
        let hotShell: NativeHotShellSnapshot?
        if let existing {
            hotShell = existing
        } else if let loaded = await hotShellStore.readAsync() {
            lock.withLock {
                if cachedHotShellSnapshot == nil {
                    cachedHotShellSnapshot = loaded
                }
            }
            hotShell = loaded
        } else {
            hotShell = nil
        }
        guard let hotShell, (!hotShell.cards.isEmpty || !hotShell.bots.isEmpty) else {
            return nil
        }
        return buildWorkspaceSnapshot(shellCards: [], allowSyncShellSummaryFFI: false)
    }

    func hydratedHotShellThreads(machineIDFilter: String?) -> [ThreadSummary] {
        let hotShell = lock.withLock { cachedHotShellSnapshot }
        return hydratedHotShellThreads(from: hotShell, machineIDFilter: machineIDFilter)
    }

    private func hydratedHotShellThreads(
        from hotShell: NativeHotShellSnapshot?,
        machineIDFilter: String?
    ) -> [ThreadSummary] {
        guard let cards = hotShell?.cards, !cards.isEmpty else { return [] }
        let knownMachines: Set<String> = lock.withLock {
            var ids = Set(pairedMachines.keys)
            for m in hotShell?.machines ?? [] { ids.insert(m.id) }
            return ids
        }
        return cards.compactMap { card -> ThreadSummary? in
            guard knownMachines.contains(card.environmentID) else { return nil }
            if let filter = machineIDFilter, !filter.isEmpty, card.environmentID != filter {
                return nil
            }
            let machineName = card.machineName ?? machineDisplayName(for: card.environmentID)
            return card.toThreadSummary(machineName: machineName)
        }
    }

    private func mergeCachedHotShellBots(
        into liveBots: [BotRosterItem],
        cachedBots: [NativeHotShellBotSummary]?,
        validMachineIDs: Set<String>,
        connectedEnvs: Set<String>,
        rawBotsByEnv: [String: String]
    ) -> [NativeHotShellBotSummary] {
        guard let cachedBots, !cachedBots.isEmpty else { return [] }
        let coveredMachines = Set(liveBots.map(\.machineID))
        var seenBotIDs = Set(liveBots.map(\.id))
        var retained: [NativeHotShellBotSummary] = []
        for cached in cachedBots {
            let envID = cached.environmentID
            guard validMachineIDs.contains(envID),
                  !coveredMachines.contains(envID),
                  seenBotIDs.insert(cached.id).inserted else { continue }
            if connectedEnvs.contains(envID) {
                let botSnap = frames.botSettings.snapshot(for: envID)
                if botSnap.botsSnapshotReady || rawBotsByEnv[envID] != nil { continue }
            }
            retained.append(cached)
        }
        return retained
    }

    private func scheduleHotShellPersist(
        from snapshot: WorkspaceSnapshot,
        connectedEnvs: Set<String> = [],
        rawBotsByEnv: [String: String] = [:]
    ) {
        var candidate = NativeHotShellSnapshot.build(from: snapshot)
        let shouldWrite: Bool = lock.withLock {
            // Preserve previously cached bots for connected hosts that are still streaming cards before
            // `bot_changed` / `cards_caught_up` arrive (`cards_answer.rs:202`) so early `card_changed`
            // bursts never wipe persisted hot-shell bots to `[]`.
            let preserved = mergeCachedHotShellBots(
                into: snapshot.bots,
                cachedBots: cachedHotShellSnapshot?.bots,
                validMachineIDs: Set(snapshot.machines.map(\.id)),
                connectedEnvs: connectedEnvs,
                rawBotsByEnv: rawBotsByEnv
            )
            if !preserved.isEmpty {
                candidate = NativeHotShellSnapshot(
                    schemaVersion: candidate.schemaVersion,
                    savedAtMs: candidate.savedAtMs,
                    activeMachineID: candidate.activeMachineID,
                    machines: candidate.machines,
                    cards: candidate.cards,
                    bots: candidate.bots + preserved,
                    inboxCounts: candidate.inboxCounts
                )
            }
            let signature = "\(candidate.activeMachineID ?? "")|\(candidate.machines.count)|\(candidate.cards.count)|\(candidate.cards.first?.threadID ?? "")|\(candidate.cards.first?.updatedAtMs ?? 0)|\(candidate.bots.count)|\(candidate.inboxCounts.needsYou)"
            cachedHotShellSnapshot = candidate
            guard signature != hotShellLastPersistKey else { return false }
            hotShellLastPersistKey = signature
            return true
        }
        guard shouldWrite else { return }
        hotShellStore.writeAsync(candidate)
    }

    private func projectWorkspaceBots(
        envOrder: [String],
        rawBotsByEnv: [String: String],
        remotePoolBots: [(hubNodeID: String, rawJSON: String)],
        inbox: [InboxDecisionItem]
    ) -> [BotRosterItem] {
        // Single-pass O(N) cached lookup maps instead of O(M×N) per-machine thread scans & JSON re-parsing.
        let threadIndex = frames.liveThreadsIndexForBots()
        let nodeIDByEnv: [String: String] = lock.withLock {
            var map: [String: String] = [:]
            for envID in envOrder {
                if let nodeID = pairedMachines[envID]?.nodeID {
                    map[envID] = nodeID
                }
            }
            return map
        }
        var result: [BotRosterItem] = []
        var seenKeys = Set<String>()
        var coveredEnvs = Set<String>()
        var mainBotKeys = Set<String>()
        for envID in envOrder {
            let botSnap = frames.botSettings.snapshot(for: envID)
            let parsedProfiles: [ParsedBotProfile]
            if !botSnap.botsByID.isEmpty {
                parsedProfiles = frames.parsedBotProfiles(environmentID: envID, botsByID: botSnap.botsByID)
            } else if !botSnap.botsSnapshotReady, let rawJSON = rawBotsByEnv[envID] {
                parsedProfiles = frames.parsedBotBundle(bundleKey: "env:\(envID)", rawJSON: rawJSON)
            } else {
                parsedProfiles = []
            }
            guard !parsedProfiles.isEmpty else { continue }
            for profile in parsedProfiles where profile.isMain {
                mainBotKeys.insert("\(envID)::\(profile.id)")
            }
            let threadsByRaw = threadIndex.byMachineAndRaw[envID] ?? [:]
            let metadataByRaw = threadIndex.metadataByEnvAndRaw[envID] ?? [:]
            let envBots = LiveGoatCoreClientProjections.projectBots(
                parsed: parsedProfiles,
                environmentID: envID,
                threadsByRawID: threadsByRaw,
                metadataByRawID: metadataByRaw,
                inboxItems: inbox
            )
            if !envBots.isEmpty {
                coveredEnvs.insert(envID)
                if let nodeID = nodeIDByEnv[envID] { coveredEnvs.insert(nodeID) }
            }
            for bot in envBots where seenKeys.insert("\(bot.machineID)::\(bot.id)").inserted {
                result.append(bot)
            }
        }
        for entry in remotePoolBots where !coveredEnvs.contains(entry.hubNodeID) {
            let parsedProfiles = frames.parsedBotBundle(bundleKey: "hub:\(entry.hubNodeID)", rawJSON: entry.rawJSON)
            guard !parsedProfiles.isEmpty else { continue }
            for profile in parsedProfiles where profile.isMain {
                mainBotKeys.insert("\(entry.hubNodeID)::\(profile.id)")
            }
            let hubThreads = threadIndex.byMachineAndRaw[entry.hubNodeID] ?? [:]
            let hubBots = LiveGoatCoreClientProjections.projectBots(
                parsed: parsedProfiles,
                environmentID: entry.hubNodeID,
                threadsByRawID: hubThreads,
                metadataByRawID: [:],
                inboxItems: inbox
            )
            for bot in hubBots where seenKeys.insert("\(bot.machineID)::\(bot.id)").inserted {
                result.append(bot)
            }
        }
        // Promote the main bot to index 0 across the combined multi-host roster so `BotsState`
        // (`BotRosterEntry.entries`) never misclassifies a member bot as `.main`.
        if let mainIdx = result.firstIndex(where: { mainBotKeys.contains("\($0.machineID)::\($0.id)") }), mainIdx > 0 {
            let mainBot = result.remove(at: mainIdx)
            result.insert(mainBot, at: 0)
        }
        return result
    }

    func pruneStaleRemotePoolBots() {
        lock.withLock {
            let activeHubs: Set<String> = Set(
                machineOrder.compactMap { envID -> String? in
                    guard socketIDByEnv[envID] != nil,
                          let owner = frames.catalog.poolOwner(for: envID) else { return nil }
                    let localNode = pairedMachines[envID]?.nodeID
                    guard owner.nodeID != envID, owner.nodeID != localNode else { return nil }
                    return owner.nodeID
                }
            )
            cachedRemotePoolBotsByHub = cachedRemotePoolBotsByHub.filter { activeHubs.contains($0.key) }
        }
    }

    func hasRemotePoolHubBotsToFetch() -> Bool {
        lock.withLock {
            let connected = Set(socketIDByEnv.keys)
            var directOnlineNodes = Set<String>()
            for envID in machineOrder where connected.contains(envID) {
                directOnlineNodes.insert(envID)
                if let node = pairedMachines[envID]?.nodeID { directOnlineNodes.insert(node) }
            }
            for envID in machineOrder where connected.contains(envID) {
                guard let owner = frames.catalog.poolOwner(for: envID) else { continue }
                let localNode = pairedMachines[envID]?.nodeID
                let revKey = owner.cacheRevisionKey
                if owner.nodeID != envID, owner.nodeID != localNode,
                   !directOnlineNodes.contains(owner.nodeID),
                   cachedRemotePoolBotsByHub[owner.nodeID]?.revisionKey != revKey {
                    return true
                }
            }
            return false
        }
    }

    @discardableResult
    func fetchRemotePoolHubBotsIfNeeded() async -> Bool {
        pruneStaleRemotePoolBots()
        let candidates: [(transportEnvID: String, hubNodeID: String, hubLabel: String, revisionKey: String)] = lock.withLock {
            let connected = Set(socketIDByEnv.keys)
            var directOnlineNodes = Set<String>()
            for envID in machineOrder where connected.contains(envID) {
                directOnlineNodes.insert(envID)
                if let node = pairedMachines[envID]?.nodeID { directOnlineNodes.insert(node) }
            }
            var out: [(String, String, String, String)] = []
            var seenHubs = Set<String>()
            for envID in machineOrder where connected.contains(envID) {
                guard let owner = frames.catalog.poolOwner(for: envID) else { continue }
                let localNode = pairedMachines[envID]?.nodeID
                let revKey = owner.cacheRevisionKey
                guard owner.nodeID != envID, owner.nodeID != localNode,
                      !directOnlineNodes.contains(owner.nodeID),
                      cachedRemotePoolBotsByHub[owner.nodeID]?.revisionKey != revKey,
                      seenHubs.insert(owner.nodeID).inserted else { continue }
                let label = frames.catalog.fleetPeer(nodeID: owner.nodeID, connectedTransports: connected)?.label ?? owner.nodeID
                out.append((envID, owner.nodeID, label, revKey))
            }
            return out
        }
        var anyUpdated = false
        for candidate in candidates {
            let machineRef = (try? resolveWireMachineRef(targetEnvID: candidate.hubNodeID))
                ?? RemoteMachineWireTarget(nodeID: candidate.hubNodeID, name: candidate.hubLabel)
            let params = LiveGoatCoreClientProjections.encodeJSON(["machine": machineRef.wireObject])
            if let raw = try? await performCanonicalRPC(
                environmentID: candidate.transportEnvID,
                method: "list_bots",
                paramsJSON: params,
                clientRequestID: UUID().uuidString,
                timeoutMs: 3_000
            ) {
                let updated = lock.withLock { () -> Bool in
                    // Only commit if the transport is still online and names the same owner + revision.
                    guard socketIDByEnv[candidate.transportEnvID] != nil,
                          let currentOwner = frames.catalog.poolOwner(for: candidate.transportEnvID),
                          currentOwner.nodeID == candidate.hubNodeID,
                          currentOwner.cacheRevisionKey == candidate.revisionKey else { return false }
                    cachedRemotePoolBotsByHub[candidate.hubNodeID] = (revisionKey: candidate.revisionKey, rawJSON: raw)
                    return true
                }
                if updated { anyUpdated = true }
            }
        }
        return anyUpdated
    }

    func machineDisplayName(for environmentID: String) -> String {
        frames.hostLabel(for: environmentID) ?? lock.withLock { pairedMachines[environmentID]?.displayName } ?? environmentID
    }

    func persistMachinesSnapshot() {
        let snapshot = lock.withLock { machineOrder.compactMap { pairedMachines[$0] } }
        machineStore.savePairedMachines(snapshot)
    }

    func toggleReviewedDiffFileState(key: String) -> Bool {
        lock.withLock {
            if reviewedDiffKeys.contains(key) { reviewedDiffKeys.remove(key); return false }
            reviewedDiffKeys.insert(key); return true
        }
    }

    func rememberTerminalSessions(_ sessions: [TerminalSessionItem]) {
        lock.withLock {
            for s in sessions { cachedTerminals[s.sessionID] = s }
            if cachedTerminals.count > Self.maxCachedTerminals {
                let excess = cachedTerminals.count - Self.maxCachedTerminals
                for key in cachedTerminals.keys.prefix(excess) {
                    cachedTerminals.removeValue(forKey: key)
                }
            }
        }
    }

    func reconcileTerminalSessions(environmentID: String, rawThreadID: String, sessions: [TerminalSessionItem]) {
        lock.withLock {
            let incomingIDs = Set(sessions.map(\.sessionID))
            for (id, existing) in cachedTerminals
                where existing.environmentID == environmentID
                    && HostScopedThreadID.rawThreadID(from: existing.threadID) == rawThreadID
                    && !incomingIDs.contains(id) {
                cachedTerminals.removeValue(forKey: id)
            }
            for s in sessions {
                cachedTerminals[s.sessionID] = s
            }
        }
    }

    func updateCachedTerminalStatus(
        environmentID: String,
        sessionID: String,
        status: TerminalStatus,
        exitCode: Int?
    ) {
        lock.withLock {
            guard let existing = cachedTerminals[sessionID] else { return }
            let resolvedExitCode: Int? = (status == .running || status == .starting)
                ? nil
                : (exitCode ?? existing.exitCode)
            cachedTerminals[sessionID] = TerminalSessionItem(
                sessionID: existing.sessionID,
                environmentID: existing.environmentID.isEmpty ? environmentID : existing.environmentID,
                threadID: existing.threadID,
                cwd: existing.cwd,
                status: status,
                exitCode: resolvedExitCode,
                dimensions: existing.dimensions,
                metadata: existing.metadata,
                reconnectGeneration: existing.reconnectGeneration,
                cursor: existing.cursor,
                outputLines: existing.outputLines
            )
        }
    }

    func clearCachedTerminals(environmentID: String) {
        lock.withLock {
            cachedTerminals = cachedTerminals.filter { $0.value.environmentID != environmentID }
        }
    }

    func connectedEnvironmentIDs() -> [String] {
        lock.withLock {
            machineOrder.filter { socketIDByEnv[$0] != nil }
        }
    }

    func cachedTerminalSession(id: String) -> TerminalSessionItem? {
        lock.withLock { cachedTerminals[id] }
    }

    func removeCachedTerminalSession(id: String) {
        lock.withLock { _ = cachedTerminals.removeValue(forKey: id) }
    }

    func allCachedTerminalSessions() -> [TerminalSessionItem] {
        lock.withLock { Array(cachedTerminals.values) }
    }

    func rememberPullRequests(_ items: [PrSummaryItem]) {
        lock.withLock {
            for item in items { cachedPullRequests[item.prID] = item }
            if cachedPullRequests.count > Self.maxCachedPullRequests {
                let excess = cachedPullRequests.count - Self.maxCachedPullRequests
                for key in cachedPullRequests.keys.prefix(excess) {
                    cachedPullRequests.removeValue(forKey: key)
                }
            }
        }
    }

    func cachedPullRequest(id: String) -> PrSummaryItem? {
        lock.withLock { cachedPullRequests[id] }
    }

    func cachedReviewComments(forPath path: String) -> [PrReviewCommentItem] {
        lock.withLock { cachedReviewCommentsList.filter { $0.path == path } }
    }

    func firstKnownPullRequestRef() -> [String: Any]? {
        lock.withLock {
            guard let pr = cachedPullRequests.values.first else { return nil }
            return ["host": "github.com", "repository": pr.repo, "number": pr.number]
        }
    }

    func pullRequestWireRef(for prID: String) -> [String: Any] {
        if let pr = cachedPullRequest(id: prID) {
            return ["host": "github.com", "repository": pr.repo, "number": pr.number]
        }
        let parts = prID.split(separator: "#", maxSplits: 1)
        let repo = parts.count == 2 ? String(parts[0]) : prID
        let number = parts.count == 2 ? (UInt64(parts[1]) ?? 0) : 0
        return ["host": "github.com", "repository": repo, "number": number]
    }
}
