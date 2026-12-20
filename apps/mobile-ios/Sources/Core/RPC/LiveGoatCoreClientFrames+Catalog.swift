import Foundation

/// Full host project record cached from `HostFrame::Projects` (`subscribe_projects`) for
/// `LiveGoatCoreClient` new-task context and `ProjectsManagerClient`.
struct LiveProjectDetail: Sendable, Equatable {
    let id: String
    let environmentID: String
    let title: String
    let workspaceRoot: String
    let repositoryIdentity: String?
    let isPinned: Bool
    let isArchived: Bool
    let isScratch: Bool
    let isGitRepository: Bool
    let defaultModelID: String?
    let threadEnvMode: ProjectThreadEnvMode
    let submoduleMode: ProjectWorktreeSubmoduleMode
    let hasCustomTitle: Bool
    let repositoryActionsEnabled: Bool?

    init(
        id: String,
        environmentID: String,
        title: String,
        workspaceRoot: String,
        repositoryIdentity: String?,
        isPinned: Bool,
        isArchived: Bool,
        isScratch: Bool,
        isGitRepository: Bool,
        defaultModelID: String?,
        threadEnvMode: ProjectThreadEnvMode,
        submoduleMode: ProjectWorktreeSubmoduleMode,
        hasCustomTitle: Bool = false,
        repositoryActionsEnabled: Bool? = nil
    ) {
        self.id = id
        self.environmentID = environmentID
        self.title = title
        self.workspaceRoot = workspaceRoot
        self.repositoryIdentity = repositoryIdentity
        self.isPinned = isPinned
        self.isArchived = isArchived
        self.isScratch = isScratch
        self.isGitRepository = isGitRepository
        self.defaultModelID = defaultModelID
        self.threadEnvMode = threadEnvMode
        self.submoduleMode = submoduleMode
        self.hasCustomTitle = hasCustomTitle
        self.repositoryActionsEnabled = repositoryActionsEnabled
    }
}

/// Remote fleet peer discovered via `HostFrame::Fleet` (`subscribe_fleet`), `HostFrame::FleetSummary`,
/// or `HostFrame::FleetDelta` (`subscribe_fleet_summary`) through a paired host.
struct LiveFleetPeerRecord: Sendable, Equatable {
    let nodeID: String
    let label: String
    let transportEnvironmentID: String
    let isOnline: Bool
    let state: String
    let isEnabled: Bool
    let isHidden: Bool
    let isHub: Bool
    let routeKind: ConnectionRouteKind
    let hostAddress: String
    let activeThreadCount: Int?
    let waitingCount: Int?
    let runningCount: Int?

    init(
        nodeID: String,
        label: String,
        transportEnvironmentID: String,
        isOnline: Bool,
        state: String? = nil,
        isEnabled: Bool = true,
        isHidden: Bool = false,
        isHub: Bool = false,
        routeKind: ConnectionRouteKind = .penRelay,
        hostAddress: String = "",
        activeThreadCount: Int? = nil,
        waitingCount: Int? = nil,
        runningCount: Int? = nil
    ) {
        self.nodeID = nodeID
        self.label = label
        self.transportEnvironmentID = transportEnvironmentID
        self.isOnline = isOnline
        self.state = state ?? (isOnline ? "online" : "offline")
        self.isEnabled = isEnabled
        self.isHidden = isHidden
        self.isHub = isHub
        self.routeKind = routeKind
        self.hostAddress = hostAddress
        self.activeThreadCount = activeThreadCount
        self.waitingCount = waitingCount
        self.runningCount = runningCount
    }

    func withIsHub(_ isHub: Bool) -> LiveFleetPeerRecord {
        LiveFleetPeerRecord(
            nodeID: nodeID,
            label: label,
            transportEnvironmentID: transportEnvironmentID,
            isOnline: isOnline,
            state: state,
            isEnabled: isEnabled,
            isHidden: isHidden,
            isHub: isHub,
            routeKind: routeKind,
            hostAddress: hostAddress,
            activeThreadCount: activeThreadCount,
            waitingCount: waitingCount,
            runningCount: runningCount
        )
    }
}

/// Remote Pool Hub ownership parsed from `HostFrame::HostStatus` (`poolOwner` + `poolMain` + `remoteBotRevision`,
/// `crates/goat2-host-ws/src/ws/phone_roster.rs:116-127`, `host_frame_status.rs:209,715`).
struct LivePoolOwnerRecord: Sendable, Equatable {
    let nodeID: String
    let mainBotID: String?
    let generation: UInt64
    let rosterRevision: UInt64
    let remoteBotRevision: UInt64

    var cacheRevisionKey: String {
        "\(generation):\(rosterRevision):\(remoteBotRevision)"
    }
}

/// Thread-safe host catalog store for projects, provider models, fleet peers, and Pool Hub ownership
/// received over live `HostFrame::Projects`, `HostFrame::Providers`, `HostFrame::Fleet`,
/// `HostFrame::FleetSummary`, `HostFrame::FleetDelta`, and `HostFrame::HostStatus` frames.
final class LiveHostCatalogStore: @unchecked Sendable {
    private let lock = NSLock()
    private var projectsByEnv: [String: [LiveProjectDetail]] = [:]
    private var openedFleetProjectsByNodeID: [String: [LiveProjectDetail]] = [:]
    private var openedFleetProjectsOrder: [String] = []
    private static let maxOpenedFleetProjectNodes = 8
    private var modelsByEnv: [String: NewTaskEnvironmentModels] = [:]
    private var providerInstanceByEnvAndModel: [String: [String: String]] = [:]
    private var fleetPeersByTransport: [String: [String: LiveFleetPeerRecord]] = [:]
    private var fleetSummarySeqByTransport: [String: UInt64] = [:]
    private var hasFleetSummaryByTransport: Set<String> = []
    private var fleetHomeNodeIDByTransport: [String: String] = [:]
    private var localNodeIDsByTransport: [String: Set<String>] = [:]
    private var poolOwnerByEnv: [String: LivePoolOwnerRecord] = [:]
    private var botChatTabsSupportedByEnv: [String: Bool] = [:]
    private var composerConfigBaselineByScopedThread: [String: LiveThreadEngineConfig] = [:]

    func clearEnvironment(_ environmentID: String) {
        let scopedPrefix = "\(environmentID)::"
        lock.withLock {
            projectsByEnv.removeValue(forKey: environmentID)
            modelsByEnv.removeValue(forKey: environmentID)
            providerInstanceByEnvAndModel.removeValue(forKey: environmentID)
            fleetPeersByTransport.removeValue(forKey: environmentID)
            fleetSummarySeqByTransport.removeValue(forKey: environmentID)
            hasFleetSummaryByTransport.remove(environmentID)
            fleetHomeNodeIDByTransport.removeValue(forKey: environmentID)
            localNodeIDsByTransport.removeValue(forKey: environmentID)
            poolOwnerByEnv.removeValue(forKey: environmentID)
            botChatTabsSupportedByEnv.removeValue(forKey: environmentID)
            composerConfigBaselineByScopedThread = composerConfigBaselineByScopedThread.filter { !$0.key.hasPrefix(scopedPrefix) }
            // Prune cached fleet peer projects for nodes that are no longer known on any remaining transport.
            let remainingPeerNodes = Set(fleetPeersByTransport.values.flatMap(\.keys))
            for cachedNode in openedFleetProjectsOrder where !remainingPeerNodes.contains(cachedNode) {
                openedFleetProjectsByNodeID.removeValue(forKey: cachedNode)
            }
            openedFleetProjectsOrder.removeAll { !remainingPeerNodes.contains($0) }
        }
    }

    func updateBotChatTabsSupport(from root: [String: Any], environmentID: String) {
        if let supported = root["botChatTabs"] as? Bool {
            lock.withLock { botChatTabsSupportedByEnv[environmentID] = supported }
            return
        }
        let helloObj = root["hello"] as? [String: Any]
        if let caps = (helloObj?["capabilities"] as? [String]) ?? (root["capabilities"] as? [String]),
           caps.contains("bot_chat_tabs") {
            lock.withLock { botChatTabsSupportedByEnv[environmentID] = true }
        }
    }

    func botChatTabsSupported(for environmentID: String) -> Bool {
        lock.withLock { botChatTabsSupportedByEnv[environmentID] ?? false }
    }

    func recordLocalNodeID(_ nodeID: String, forTransport transportEnvironmentID: String) {
        let trimmed = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        lock.withLock {
            _ = localNodeIDsByTransport[transportEnvironmentID, default: []].insert(trimmed)
        }
    }

    func localNodeID(forTransport transportEnvironmentID: String) -> String? {
        lock.withLock { localNodeIDsByTransport[transportEnvironmentID]?.sorted().first }
    }

    /// Resolves a Pen 2 node ID reported on a cross-machine `launchedBy.environmentId` back to the
    /// paired host's transport `environmentID` when that node is a local paired host.
    func transportEnvironmentID(forLocalNodeID nodeID: String) -> String? {
        let trimmed = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        return lock.withLock {
            for (transportEnv, localNodes) in localNodeIDsByTransport where localNodes.contains(trimmed) {
                return transportEnv
            }
            return nil
        }
    }

    func updatePoolOwner(from root: [String: Any], environmentID: String) {
        guard let ownerObj = root["poolOwner"] as? [String: Any],
              (Self.intValue(ownerObj["v"]) == 1),
              (ownerObj["phase"] as? String)?.lowercased() == "ready",
              let ownerNodeID = Self.nonEmpty(ownerObj["nodeId"]),
              let mainObj = root["poolMain"] as? [String: Any],
              let mainNodeID = Self.nonEmpty(mainObj["nodeId"]),
              mainNodeID == ownerNodeID else {
            lock.withLock { _ = poolOwnerByEnv.removeValue(forKey: environmentID) }
            return
        }
        let record = LivePoolOwnerRecord(
            nodeID: ownerNodeID,
            mainBotID: Self.nonEmpty(mainObj["botId"]),
            generation: LiveGoatCoreClientProjections.uint64Value(ownerObj["generation"]) ?? 0,
            rosterRevision: LiveGoatCoreClientProjections.uint64Value(ownerObj["rosterRevision"]) ?? 0,
            remoteBotRevision: LiveGoatCoreClientProjections.uint64Value(root["remoteBotRevision"]) ?? 0
        )
        lock.withLock {
            poolOwnerByEnv[environmentID] = record
        }
    }

    func poolOwner(for environmentID: String) -> LivePoolOwnerRecord? {
        lock.withLock { poolOwnerByEnv[environmentID] }
    }

    func clearPoolOwner(for environmentID: String) {
        lock.withLock { _ = poolOwnerByEnv.removeValue(forKey: environmentID) }
    }

    func updateProjects(from root: [String: Any], environmentID: String) {
        guard let rawProjects = root["projects"] as? [[String: Any]] else { return }
        var details: [LiveProjectDetail] = []
        details.reserveCapacity(rawProjects.count)
        for obj in rawProjects {
            guard let id = Self.nonEmpty(obj["id"]) else { continue }
            let workspaceRoot = Self.nonEmpty(obj["workspaceRoot"]) ?? Self.nonEmpty(obj["root"]) ?? ""
            let rawTitle = Self.nonEmpty(obj["title"]) ?? Self.nonEmpty(obj["name"])
            let fallbackName = workspaceRoot.isEmpty ? id : URL(fileURLWithPath: workspaceRoot).lastPathComponent
            let title = rawTitle ?? fallbackName
            let repoIdentity = Self.nonEmpty((obj["repositoryIdentity"] as? [String: Any])?["canonicalKey"])
                ?? Self.nonEmpty(obj["repositoryIdentity"])
            let defaultModelID = Self.nonEmpty((obj["defaultModelSelection"] as? [String: Any])?["model"])
            let isPinned = Self.nonEmpty(obj["pinnedAt"]) != nil
            let isArchived = Self.nonEmpty(obj["archivedAt"]) != nil
            let isScratch = (obj["isScratch"] as? Bool) ?? (id == newTaskNoProjectStartLocationID)
            let isGit = (obj["isGitRepository"] as? Bool) ?? !isScratch
            let envMode = Self.parseThreadEnvMode(obj["defaultThreadEnvMode"] as? String)
            let hasCustomTitle = (obj["hasCustomTitle"] as? Bool) ?? false
            let repositoryActionsEnabled = obj["repositoryActionsEnabled"] as? Bool
            details.append(LiveProjectDetail(
                id: id,
                environmentID: environmentID,
                title: title,
                workspaceRoot: workspaceRoot,
                repositoryIdentity: repoIdentity,
                isPinned: isPinned,
                isArchived: isArchived,
                isScratch: isScratch,
                isGitRepository: isGit,
                defaultModelID: defaultModelID,
                threadEnvMode: envMode,
                submoduleMode: .inherit,
                hasCustomTitle: hasCustomTitle,
                repositoryActionsEnabled: repositoryActionsEnabled
            ))
        }
        lock.withLock {
            projectsByEnv[environmentID] = details
        }
    }

    func upsertProject(_ detail: LiveProjectDetail) {
        lock.withLock {
            var list = projectsByEnv[detail.environmentID] ?? []
            if let idx = list.firstIndex(where: { $0.id == detail.id }) {
                list[idx] = detail
            } else {
                list.append(detail)
            }
            projectsByEnv[detail.environmentID] = list
        }
    }

    func updateProjectOverviewFields(
        environmentID: String,
        projectID: String,
        title: String? = nil,
        pinned: Bool? = nil,
        archived: Bool? = nil,
        repositoryActionsEnabled: Bool? = nil
    ) {
        lock.withLock {
            guard var list = projectsByEnv[environmentID],
                  let idx = list.firstIndex(where: { $0.id == projectID }) else { return }
            let existing = list[idx]
            list[idx] = LiveProjectDetail(
                id: existing.id,
                environmentID: existing.environmentID,
                title: title ?? existing.title,
                workspaceRoot: existing.workspaceRoot,
                repositoryIdentity: existing.repositoryIdentity,
                isPinned: pinned ?? existing.isPinned,
                isArchived: archived ?? existing.isArchived,
                isScratch: existing.isScratch,
                isGitRepository: existing.isGitRepository,
                defaultModelID: existing.defaultModelID,
                threadEnvMode: existing.threadEnvMode,
                submoduleMode: existing.submoduleMode,
                hasCustomTitle: title != nil ? true : existing.hasCustomTitle,
                repositoryActionsEnabled: repositoryActionsEnabled ?? existing.repositoryActionsEnabled
            )
            projectsByEnv[environmentID] = list
        }
    }

    func removeProject(environmentID: String, projectID: String) {
        lock.withLock {
            projectsByEnv[environmentID]?.removeAll { $0.id == projectID }
        }
    }

    func updateProviders(from root: [String: Any], environmentID: String) {
        guard let providers = root["providers"] as? [[String: Any]] else { return }
        let targetEnv = Self.nonEmpty((root["machine"] as? [String: Any])?["nodeId"]) ?? environmentID
        var models: [ComposerModelOption] = []
        var traits: [String: ComposerModelTraits] = [:]
        var instanceMap: [String: String] = [:]

        for provider in providers {
            if let enabled = provider["enabled"] as? Bool, !enabled { continue }
            let instanceID = Self.nonEmpty(provider["instanceId"]) ?? Self.nonEmpty(provider["driver"]) ?? ""
            let driver = Self.nonEmpty(provider["driver"]) ?? instanceID
            let providerLabel = Self.nonEmpty(provider["displayName"]) ?? driver.capitalized
            let showsToggle = (provider["showInteractionModeToggle"] as? Bool) ?? false
            let probe = provider["probe"] as? [String: Any]
            let rawModels = (probe?["models"] as? [[String: Any]]) ?? (provider["models"] as? [[String: Any]]) ?? []
            let supportedModes = Self.parseRuntimeModes(provider["capabilityManifest"] as? [String: Any])

            for rawModel in rawModels {
                guard let slug = Self.nonEmpty(rawModel["slug"]) ?? Self.nonEmpty(rawModel["id"]) else { continue }
                let displayName = Self.nonEmpty(rawModel["name"]) ?? Self.nonEmpty(rawModel["displayName"]) ?? slug
                let caps = rawModel["capabilities"] as? [String: Any]
                let optionDescriptors = LiveThreadEngineConfig.parseOptionDescriptors(from: caps)
                let supportsReasoning = (caps?["supportsReasoning"] as? Bool)
                    ?? (rawModel["supportsReasoningEffort"] as? Bool)
                    ?? optionDescriptors.contains(where: ComposerProviderOptions.isReasoning)
                let isDefault = (rawModel["isDefault"] as? Bool) ?? false
                let subtitle = Self.nonEmpty(rawModel["subProvider"])
                    ?? Self.nonEmpty(rawModel["subtitle"])
                    ?? Self.nonEmpty(rawModel["subProviderLabel"])
                let isLegacy = (rawModel["isLegacy"] as? Bool) ?? false
                let isHidden = (rawModel["isHidden"] as? Bool) ?? false
                let canHide = (rawModel["canHide"] as? Bool) ?? true
                let isUnavailable = (rawModel["isUnavailable"] as? Bool) ?? false

                if !instanceID.isEmpty, instanceMap[slug] == nil {
                    instanceMap[slug] = instanceID
                }
                if !models.contains(where: { $0.id == slug }) {
                    models.append(ComposerModelOption(
                        id: slug,
                        displayName: displayName,
                        providerLabel: providerLabel,
                        supportsReasoningEffort: supportsReasoning,
                        optionDescriptors: optionDescriptors,
                        supportedRuntimeModes: supportedModes,
                        showsInteractionModeToggle: showsToggle,
                        isDefault: isDefault,
                        subtitle: subtitle,
                        isLegacy: isLegacy,
                        isHidden: isHidden,
                        canHide: canHide,
                        isUnavailable: isUnavailable
                    ))
                    let efforts: [ReasoningEffortLevel] = supportsReasoning ? ReasoningEffortLevel.allCases : []
                    traits[slug] = ComposerModelTraits(
                        effortLevels: efforts,
                        defaultEffort: supportsReasoning ? .high : nil,
                        isDefault: isDefault
                    )
                }
            }
        }
        lock.withLock {
            modelsByEnv[targetEnv] = NewTaskEnvironmentModels(models: models, traits: traits)
            providerInstanceByEnvAndModel[targetEnv] = instanceMap
        }
    }

    func updateFleet(from root: [String: Any], transportEnvironmentID: String) {
        let snapshot = (root["snapshot"] as? [String: Any]) ?? root
        guard let machines = snapshot["machines"] as? [[String: Any]] else { return }
        let homeNodeID = Self.nonEmpty((snapshot["home"] as? [String: Any])?["nodeId"])
            ?? Self.nonEmpty((snapshot["controlPlane"] as? [String: Any])?["homeNodeId"])
            ?? Self.nonEmpty(root["homeNodeId"])
        var discovered: [String: LiveFleetPeerRecord] = [:]
        var detectedLocalNodeID: String?
        for entry in machines {
            guard let statusObj = entry["status"] as? [String: Any],
                  let machineObj = statusObj["machine"] as? [String: Any],
                  let nodeID = Self.nonEmpty(machineObj["nodeId"]) else { continue }
            // Exclude local host entry (host omits both `penNodeId` and `status.link` for itself).
            let penNodeID = Self.nonEmpty(entry["penNodeId"])
            let hasLink = statusObj["link"] != nil && !(statusObj["link"] is NSNull)
            if penNodeID == nil && !hasLink {
                detectedLocalNodeID = nodeID
                continue
            }
            if (statusObj["hidden"] as? Bool) == true { continue }
            let enabled = (statusObj["enabled"] as? Bool) ?? true
            let label = Self.nonEmpty(machineObj["name"]) ?? nodeID
            let stateStr = (statusObj["state"] as? String)?.lowercased() ?? "offline"
            let online = (stateStr == "online") && enabled
            let routeKind = Self.parseRouteKind(
                directRoute: statusObj["directRoute"] as? String,
                path: statusObj["path"] as? String
            )
            let workObj = entry["work"] as? [String: Any]
            let countersObj = workObj?["counters"] as? [String: Any]
            let admissionObj = (entry["sample"] as? [String: Any])?["admission"] as? [String: Any]
            let running = Self.intValue(countersObj?["running"])
                ?? Self.intValue(workObj?["running"])
                ?? Self.intValue(admissionObj?["running"])
            let waiting = Self.intValue(countersObj?["attention"])
                ?? Self.intValue(workObj?["attention"])
                ?? Self.intValue(admissionObj?["waiting"])
            let totalThreads = Self.intValue(countersObj?["total"])
                ?? ((running != nil || waiting != nil) ? ((running ?? 0) + (waiting ?? 0)) : nil)
            discovered[nodeID] = LiveFleetPeerRecord(
                nodeID: nodeID,
                label: label,
                transportEnvironmentID: transportEnvironmentID,
                isOnline: online,
                state: stateStr,
                isEnabled: enabled,
                isHidden: false,
                isHub: (homeNodeID == nodeID),
                routeKind: routeKind,
                hostAddress: "",
                activeThreadCount: totalThreads,
                waitingCount: waiting,
                runningCount: running
            )
        }
        lock.withLock {
            if let detectedLocalNodeID {
                _ = localNodeIDsByTransport[transportEnvironmentID, default: []].insert(detectedLocalNodeID)
            }
            // Once `fleet_summary` + `fleet_delta` have answered for this transport, keep the
            // monotonic compact feed authoritative so independent `subscribe_fleet` frames never
            // clobber delta state or seq ordering.
            guard !hasFleetSummaryByTransport.contains(transportEnvironmentID) else { return }
            if let homeNodeID {
                fleetHomeNodeIDByTransport[transportEnvironmentID] = homeNodeID
            } else {
                fleetHomeNodeIDByTransport.removeValue(forKey: transportEnvironmentID)
            }
            fleetPeersByTransport[transportEnvironmentID] = discovered
        }
    }

    func updateFleetSummary(from root: [String: Any], transportEnvironmentID: String) {
        guard let machines = root["machines"] as? [[String: Any]] else { return }
        let seq = LiveGoatCoreClientProjections.uint64Value(root["seq"]) ?? 0
        let homeNodeID = Self.nonEmpty(root["homeNodeId"])
        var discovered: [String: LiveFleetPeerRecord] = [:]
        for entry in machines {
            guard let record = Self.parseCompactFleetMachine(
                entry,
                transportEnvironmentID: transportEnvironmentID,
                homeNodeID: homeNodeID
            ) else { continue }
            discovered[record.nodeID] = record
        }
        lock.withLock {
            hasFleetSummaryByTransport.insert(transportEnvironmentID)
            if seq > 0 {
                fleetSummarySeqByTransport[transportEnvironmentID] = seq
            } else {
                fleetSummarySeqByTransport.removeValue(forKey: transportEnvironmentID)
            }
            if let homeNodeID {
                fleetHomeNodeIDByTransport[transportEnvironmentID] = homeNodeID
            } else {
                fleetHomeNodeIDByTransport.removeValue(forKey: transportEnvironmentID)
            }
            fleetPeersByTransport[transportEnvironmentID] = discovered
        }
    }

    func updateFleetDelta(from root: [String: Any], transportEnvironmentID: String) {
        let seq = LiveGoatCoreClientProjections.uint64Value(root["seq"]) ?? 0
        let hasHomeKey = root.keys.contains("homeNodeId")
        let explicitHome = Self.nonEmpty(root["homeNodeId"])
        let removed = (root["removed"] as? [String]) ?? []
        let updated = (root["updated"] as? [[String: Any]]) ?? []
        lock.withLock {
            if seq > 0, let lastSeq = fleetSummarySeqByTransport[transportEnvironmentID], seq <= lastSeq {
                return
            }
            hasFleetSummaryByTransport.insert(transportEnvironmentID)
            if seq > 0 {
                fleetSummarySeqByTransport[transportEnvironmentID] = seq
            }
            if hasHomeKey {
                if let explicitHome {
                    fleetHomeNodeIDByTransport[transportEnvironmentID] = explicitHome
                } else {
                    fleetHomeNodeIDByTransport.removeValue(forKey: transportEnvironmentID)
                }
            }
            let activeHome = fleetHomeNodeIDByTransport[transportEnvironmentID]
            var peers = fleetPeersByTransport[transportEnvironmentID] ?? [:]
            // Spec/RN order: apply `updated` before `removed`.
            for entry in updated {
                guard let machineObj = entry["machine"] as? [String: Any],
                      let nodeID = Self.nonEmpty(machineObj["nodeId"]) else { continue }
                if (entry["hidden"] as? Bool) == true {
                    peers.removeValue(forKey: nodeID)
                    continue
                }
                if let record = Self.parseCompactFleetMachine(
                    entry,
                    transportEnvironmentID: transportEnvironmentID,
                    homeNodeID: activeHome
                ) {
                    peers[nodeID] = record
                }
            }
            for nodeID in removed {
                let trimmed = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty {
                    peers.removeValue(forKey: trimmed)
                }
            }
            if hasHomeKey {
                for (nodeID, record) in peers {
                    let shouldBeHub = (activeHome == nodeID)
                    if record.isHub != shouldBeHub {
                        peers[nodeID] = record.withIsHub(shouldBeHub)
                    }
                }
            }
            fleetPeersByTransport[transportEnvironmentID] = peers
        }
    }

    /// Records projects returned by `get_machine_new_thread_options` for an opened fleet peer,
    /// keeping an LRU cache of at most 8 machines (RN `new-task-fleet-machines.ts:34-46`).
    func recordOpenedFleetProjects(_ details: [LiveProjectDetail], forNodeID nodeID: String) {
        let trimmed = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        lock.withLock {
            openedFleetProjectsByNodeID[trimmed] = details
            openedFleetProjectsOrder.removeAll { $0 == trimmed }
            openedFleetProjectsOrder.append(trimmed)
            while openedFleetProjectsOrder.count > Self.maxOpenedFleetProjectNodes {
                let evicted = openedFleetProjectsOrder.removeFirst()
                openedFleetProjectsByNodeID.removeValue(forKey: evicted)
            }
        }
    }

    func liveProjects(environmentID: String? = nil) -> [LiveProjectDetail] {
        lock.withLock {
            if let environmentID {
                if let direct = projectsByEnv[environmentID] {
                    return direct
                }
                return openedFleetProjectsByNodeID[environmentID] ?? []
            }
            var out: [LiveProjectDetail] = projectsByEnv.values.flatMap { $0 }
            let pairedEnvs = Set(projectsByEnv.keys)
            for nodeID in openedFleetProjectsOrder where !pairedEnvs.contains(nodeID) {
                if let cached = openedFleetProjectsByNodeID[nodeID] {
                    out.append(contentsOf: cached)
                }
            }
            return out
        }
    }

    func liveModelsByEnvironment() -> [String: NewTaskEnvironmentModels] {
        lock.withLock { modelsByEnv }
    }

    func providerInstanceID(forModelID modelID: String, environmentID: String) -> String? {
        lock.withLock {
            if let direct = providerInstanceByEnvAndModel[environmentID]?[modelID] {
                return direct
            }
            return providerInstanceByEnvAndModel[environmentID]?.values.first
        }
    }

    func liveFleetPeers(connectedTransports: Set<String>? = nil) -> [LiveFleetPeerRecord] {
        lock.withLock {
            var merged: [String: LiveFleetPeerRecord] = [:]
            for transportEnv in fleetPeersByTransport.keys.sorted() {
                guard let peers = fleetPeersByTransport[transportEnv] else { continue }
                let localNodeIDs = localNodeIDsByTransport[transportEnv] ?? []
                for nodeID in peers.keys.sorted() {
                    guard let peer = peers[nodeID],
                          nodeID != transportEnv,
                          !localNodeIDs.contains(nodeID),
                          !peer.isHidden else { continue }
                    if let existing = merged[nodeID] {
                        if Self.shouldPreferFleetPeer(peer, over: existing, connectedTransports: connectedTransports) {
                            merged[nodeID] = peer
                        }
                    } else {
                        merged[nodeID] = peer
                    }
                }
            }
            return Array(merged.values).sorted { lhs, rhs in
                if lhs.isHub != rhs.isHub { return lhs.isHub }
                let cmp = lhs.label.localizedCaseInsensitiveCompare(rhs.label)
                if cmp != .orderedSame { return cmp == .orderedAscending }
                return lhs.nodeID < rhs.nodeID
            }
        }
    }

    func fleetPeer(nodeID: String, connectedTransports: Set<String>? = nil) -> LiveFleetPeerRecord? {
        lock.withLock {
            var best: LiveFleetPeerRecord?
            for transportEnv in fleetPeersByTransport.keys.sorted() {
                guard let peers = fleetPeersByTransport[transportEnv] else { continue }
                let localNodeIDs = localNodeIDsByTransport[transportEnv] ?? []
                guard nodeID != transportEnv, !localNodeIDs.contains(nodeID), let peer = peers[nodeID], !peer.isHidden else { continue }
                if let current = best {
                    if Self.shouldPreferFleetPeer(peer, over: current, connectedTransports: connectedTransports) {
                        best = peer
                    }
                } else {
                    best = peer
                }
            }
            return best
        }
    }

    private static func shouldPreferFleetPeer(
        _ candidate: LiveFleetPeerRecord,
        over current: LiveFleetPeerRecord,
        connectedTransports: Set<String>?
    ) -> Bool {
        if let connectedTransports {
            let candConnected = connectedTransports.contains(candidate.transportEnvironmentID)
            let currConnected = connectedTransports.contains(current.transportEnvironmentID)
            if candConnected != currConnected { return candConnected }
        }
        if candidate.isOnline != current.isOnline { return candidate.isOnline }
        if current.waitingCount == nil && candidate.waitingCount != nil { return true }
        return false
    }

    func dependentFleetPeerLabels(
        forTransport transportEnvironmentID: String,
        excludingNodeIDs: Set<String> = []
    ) -> [String] {
        lock.withLock {
            guard let peers = fleetPeersByTransport[transportEnvironmentID] else { return [] }
            let localNodeIDs = localNodeIDsByTransport[transportEnvironmentID] ?? []
            let reachableElsewhere: Set<String> = Set(
                fleetPeersByTransport
                    .filter { $0.key != transportEnvironmentID }
                    .values
                    .flatMap(\.keys)
            )
            return peers.values
                .filter { peer in
                    !peer.isHidden
                        && peer.nodeID != transportEnvironmentID
                        && !localNodeIDs.contains(peer.nodeID)
                        && !excludingNodeIDs.contains(peer.nodeID)
                        && !reachableElsewhere.contains(peer.nodeID)
                }
                .map(\.label)
                .sorted { $0.localizedCaseInsensitiveCompare($1) == .orderedAscending }
        }
    }

    func fleetHomeNodeID(forTransport transportEnvironmentID: String) -> String? {
        lock.withLock { fleetHomeNodeIDByTransport[transportEnvironmentID] }
    }

    private static func parseCompactFleetMachine(
        _ entry: [String: Any],
        transportEnvironmentID: String,
        homeNodeID: String?
    ) -> LiveFleetPeerRecord? {
        guard let machineObj = entry["machine"] as? [String: Any],
              let nodeID = Self.nonEmpty(machineObj["nodeId"]) else { return nil }
        if (entry["hidden"] as? Bool) == true { return nil }
        let enabled = (entry["enabled"] as? Bool) ?? true
        let label = Self.nonEmpty(machineObj["name"]) ?? nodeID
        let stateStr = (entry["state"] as? String)?.lowercased() ?? "offline"
        let online = (stateStr == "online") && enabled
        let routeKind = Self.parseRouteKind(directRoute: nil, path: entry["path"] as? String)
        let countersObj = entry["counters"] as? [String: Any]
        let running = Self.intValue(countersObj?["running"]) ?? Self.intValue(entry["running"])
        let waiting = Self.intValue(countersObj?["attention"]) ?? Self.intValue(entry["waiting"])
        let threads = Self.intValue(countersObj?["total"])
            ?? Self.intValue(entry["threads"])
            ?? ((running != nil || waiting != nil) ? ((running ?? 0) + (waiting ?? 0)) : nil)
        return LiveFleetPeerRecord(
            nodeID: nodeID,
            label: label,
            transportEnvironmentID: transportEnvironmentID,
            isOnline: online,
            state: stateStr,
            isEnabled: enabled,
            isHidden: false,
            isHub: (homeNodeID == nodeID),
            routeKind: routeKind,
            hostAddress: "",
            activeThreadCount: threads,
            waitingCount: waiting,
            runningCount: running
        )
    }

    private static func parseRouteKind(directRoute: String?, path: String?) -> ConnectionRouteKind {
        switch directRoute?.lowercased() {
        case "tailscale": return .tailscaleDirect
        case "lan": return .directLAN
        default: break
        }
        switch path?.lowercased() {
        case "direct": return .directLAN
        default: return .penRelay
        }
    }

    private static func intValue(_ raw: Any?) -> Int? {
        if let num = raw as? NSNumber, CFGetTypeID(num) != CFBooleanGetTypeID() {
            return num.intValue
        }
        return raw as? Int
    }

    func composerConfigBaseline(forScopedThread scoped: String) -> LiveThreadEngineConfig? {
        lock.withLock { composerConfigBaselineByScopedThread[scoped] }
    }

    func setComposerConfigBaseline(_ engine: LiveThreadEngineConfig?, forScopedThread scoped: String) {
        lock.withLock {
            if let engine {
                composerConfigBaselineByScopedThread[scoped] = engine
            } else {
                composerConfigBaselineByScopedThread.removeValue(forKey: scoped)
            }
        }
    }

    private static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func parseThreadEnvMode(_ raw: String?) -> ProjectThreadEnvMode {
        switch raw?.lowercased() {
        case "local": return .local
        case "worktree": return .worktree
        default: return .inherit
        }
    }

    private static func parseRuntimeModes(_ capabilities: [String: Any]?) -> [ComposerRuntimeMode] {
        guard let rawModes = capabilities?["supportedRuntimeModes"] as? [String] else { return [] }
        return rawModes.compactMap { ComposerRuntimeMode(rawValue: $0) }
    }
}

/// Decodes parent-child / launch-group wire fields from a `ThreadCard` JSON payload
/// (`crates/goat2-contracts/src/card.rs`: `parent`, `launchedBy`, `organizedParentThreadId`, `children`).
struct LiveThreadCardFoldMetadata: Sendable, Equatable {
    let parentThreadID: String?
    let launchOrigin: ThreadLaunchOrigin?
    let organizedParent: ThreadOrganizedParentOverride
    let childCounts: ThreadChildCounts

    static func parse(
        from obj: [String: Any],
        catalog: LiveHostCatalogStore
    ) -> LiveThreadCardFoldMetadata {
        let parentObj = obj["parent"] as? [String: Any]
        let parentThreadID = nonEmpty(parentObj?["threadId"])

        let launchOrigin: ThreadLaunchOrigin?
        if let launchedByObj = obj["launchedBy"] as? [String: Any],
           let threadID = nonEmpty(launchedByObj["threadId"]) {
            let kind = nonEmpty(launchedByObj["kind"]) ?? "launch"
            let rawEnvID = nonEmpty(launchedByObj["environmentId"])
            let resolvedEnvID = rawEnvID.map { catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0 }
            let via = nonEmpty(launchedByObj["via"])
            let workKind = nonEmpty(launchedByObj["workKind"])
            launchOrigin = ThreadLaunchOrigin(
                kind: kind,
                threadID: threadID,
                environmentID: resolvedEnvID,
                via: via,
                workKind: workKind
            )
        } else {
            launchOrigin = nil
        }

        let organizedParent: ThreadOrganizedParentOverride
        if obj.keys.contains("organizedParentThreadId") {
            if let raw = nonEmpty(obj["organizedParentThreadId"]) {
                organizedParent = .parent(raw)
            } else {
                organizedParent = .detached
            }
        } else {
            organizedParent = .unspecified
        }

        let childCounts: ThreadChildCounts
        if let childrenObj = obj["children"] as? [String: Any] {
            childCounts = ThreadChildCounts(
                running: intValue(childrenObj["running"]) ?? 0,
                total: intValue(childrenObj["total"]) ?? 0,
                needsYou: intValue(childrenObj["needsYou"]) ?? 0,
                failed: intValue(childrenObj["failed"]) ?? 0,
                done: intValue(childrenObj["done"]) ?? 0
            )
        } else {
            childCounts = .zero
        }

        return LiveThreadCardFoldMetadata(
            parentThreadID: parentThreadID,
            launchOrigin: launchOrigin,
            organizedParent: organizedParent,
            childCounts: childCounts
        )
    }

    private static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func intValue(_ raw: Any?) -> Int? {
        if let num = raw as? NSNumber, CFGetTypeID(num) != CFBooleanGetTypeID() {
            return num.intValue
        }
        return raw as? Int
    }
}
