import Foundation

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
    private var providerInstancesByEnvAndModel: [String: [String: Set<String>]] = [:]
    private var fleetPeersByTransport: [String: [String: LiveFleetPeerRecord]] = [:]
    private var fleetSummarySeqByTransport: [String: UInt64] = [:]
    private var hasFleetSummaryByTransport: Set<String> = []
    private var fleetHomeNodeIDByTransport: [String: String] = [:]
    private var localNodeIDsByTransport: [String: Set<String>] = [:]
    private var poolOwnerByEnv: [String: LivePoolOwnerRecord] = [:]
    private var botChatTabsSupportedByEnv: [String: Bool] = [:]
    private var remoteSettingsSupportedByEnv: [String: Bool] = [:]
    private var composerConfigBaselineByScopedThread: [String: LiveThreadEngineConfig] = [:]

    func clearEnvironment(_ environmentID: String) {
        let scopedPrefix = "\(environmentID)::"
        lock.withLock {
            projectsByEnv.removeValue(forKey: environmentID)
            modelsByEnv.removeValue(forKey: environmentID)
            providerInstanceByEnvAndModel.removeValue(forKey: environmentID)
            providerInstancesByEnvAndModel.removeValue(forKey: environmentID)
            fleetPeersByTransport.removeValue(forKey: environmentID)
            fleetSummarySeqByTransport.removeValue(forKey: environmentID)
            hasFleetSummaryByTransport.remove(environmentID)
            fleetHomeNodeIDByTransport.removeValue(forKey: environmentID)
            localNodeIDsByTransport.removeValue(forKey: environmentID)
            poolOwnerByEnv.removeValue(forKey: environmentID)
            botChatTabsSupportedByEnv.removeValue(forKey: environmentID)
            remoteSettingsSupportedByEnv.removeValue(forKey: environmentID)
            composerConfigBaselineByScopedThread = composerConfigBaselineByScopedThread.filter { !$0.key.hasPrefix(scopedPrefix) }
            // Prune cached fleet peer projects for nodes that are no longer known on any remaining transport.
            let remainingPeerNodes = Set(fleetPeersByTransport.values.flatMap(\.keys))
            for cachedNode in openedFleetProjectsOrder where !remainingPeerNodes.contains(cachedNode) {
                openedFleetProjectsByNodeID.removeValue(forKey: cachedNode)
            }
            openedFleetProjectsOrder.removeAll { !remainingPeerNodes.contains($0) }
        }
    }

    @discardableResult
    func updateBotChatTabsSupport(from root: [String: Any], environmentID: String) -> Bool {
        if let supported = root["botChatTabs"] as? Bool {
            return lock.withLock {
                let changed = botChatTabsSupportedByEnv[environmentID] != supported
                botChatTabsSupportedByEnv[environmentID] = supported
                return changed
            }
        }
        let helloObj = root["hello"] as? [String: Any]
        if let caps = (helloObj?["capabilities"] as? [String]) ?? (root["capabilities"] as? [String]),
           caps.contains("bot_chat_tabs") {
            return lock.withLock {
                let changed = botChatTabsSupportedByEnv[environmentID] != true
                botChatTabsSupportedByEnv[environmentID] = true
                return changed
            }
        }
        return false
    }

    func botChatTabsSupported(for environmentID: String) -> Bool {
        lock.withLock { botChatTabsSupportedByEnv[environmentID] ?? false }
    }

    @discardableResult
    func updateRemoteSettingsSupport(from root: [String: Any], environmentID: String) -> Bool {
        let supported = (root["remoteSettings"] as? Bool) ?? false
        return lock.withLock {
            let changed = remoteSettingsSupportedByEnv[environmentID] != supported
            remoteSettingsSupportedByEnv[environmentID] = supported
            return changed
        }
    }

    func remoteSettingsCapability(for environmentID: String) -> Bool? {
        lock.withLock { remoteSettingsSupportedByEnv[environmentID] }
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

    @discardableResult
    func updatePoolOwner(from root: [String: Any], environmentID: String) -> Bool {
        guard let ownerObj = root["poolOwner"] as? [String: Any],
              (ownerObj["phase"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "ready",
              let ownerNodeID = Self.nonEmpty(ownerObj["nodeId"]) else {
            return lock.withLock { poolOwnerByEnv.removeValue(forKey: environmentID) != nil }
        }
        if ownerObj["v"] != nil, Self.intValue(ownerObj["v"]) != 1 {
            return lock.withLock { poolOwnerByEnv.removeValue(forKey: environmentID) != nil }
        }
        // Per `crates/goat2-contracts/src/bot.rs:697`, `host_status.poolMain` is omitted on the Pool Owner itself.
        // When present, verify `poolMain.nodeId == poolOwner.nodeId`; when omitted, still record the ready owner.
        let mainObj = root["poolMain"] as? [String: Any]
        let mainNodeID = Self.nonEmpty(mainObj?["nodeId"])
        if let mainNodeID, mainNodeID != ownerNodeID {
            return lock.withLock { poolOwnerByEnv.removeValue(forKey: environmentID) != nil }
        }
        let record = LivePoolOwnerRecord(
            nodeID: ownerNodeID,
            mainBotID: Self.nonEmpty(mainObj?["botId"]),
            generation: LiveGoatCoreClientProjections.uint64Value(ownerObj["generation"]) ?? 0,
            rosterRevision: LiveGoatCoreClientProjections.uint64Value(ownerObj["rosterRevision"]) ?? 0,
            remoteBotRevision: LiveGoatCoreClientProjections.uint64Value(root["remoteBotRevision"]) ?? 0
        )
        return lock.withLock {
            let changed = poolOwnerByEnv[environmentID] != record
            poolOwnerByEnv[environmentID] = record
            return changed
        }
    }

    func poolOwner(for environmentID: String) -> LivePoolOwnerRecord? {
        lock.withLock { poolOwnerByEnv[environmentID] }
    }

    func clearPoolOwner(for environmentID: String) {
        lock.withLock { _ = poolOwnerByEnv.removeValue(forKey: environmentID) }
    }

    @discardableResult
    func updateProjects(from root: [String: Any], environmentID: String) -> Bool {
        guard let rawProjects = root["projects"] as? [[String: Any]] else { return false }
        var details: [LiveProjectDetail] = []
        details.reserveCapacity(rawProjects.count)
        for obj in rawProjects {
            guard let id = Self.nonEmpty(obj["id"]) else { continue }
            let workspaceRoot = Self.nonEmpty(obj["workspaceRoot"]) ?? Self.nonEmpty(obj["root"]) ?? ""
            let rawTitle = Self.nonEmpty(obj["title"]) ?? Self.nonEmpty(obj["name"])
            let fallbackName = workspaceRoot.isEmpty
                ? id
                : (ThreadProjectLabel.folderLabel(workspaceRoot, nil) ?? URL(fileURLWithPath: workspaceRoot).lastPathComponent)
            let title = rawTitle.map { ThreadProjectLabel.folderLabel(workspaceRoot, $0) ?? $0 } ?? fallbackName
            let repoObj = obj["repositoryIdentity"] as? [String: Any]
            let repoIdentity = Self.nonEmpty((repoObj?["origin"] as? [String: Any])?["canonicalKey"])
                ?? Self.nonEmpty(repoObj?["canonicalKey"])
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
        return lock.withLock {
            let changed = projectsByEnv[environmentID] != details
            projectsByEnv[environmentID] = details
            return changed
        }
    }

    func upsertProject(_ detail: LiveProjectDetail) {
        lock.withLock {
            var list = projectsByEnv.removeValue(forKey: detail.environmentID) ?? []
            defer { projectsByEnv[detail.environmentID] = list }
            if let idx = list.firstIndex(where: { $0.id == detail.id }) {
                list[idx] = detail
            } else {
                list.append(detail)
            }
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

    @discardableResult
    func updateProviders(from root: [String: Any], environmentID: String) -> Bool {
        guard let providers = root["providers"] as? [[String: Any]] else { return false }
        let targetEnv = Self.nonEmpty((root["machine"] as? [String: Any])?["nodeId"]) ?? environmentID
        var models: [ComposerModelOption] = []
        var traits: [String: ComposerModelTraits] = [:]
        var instanceMap: [String: String] = [:]
        var instancesByModel: [String: Set<String>] = [:]
        var seenProviderAndSlug = Set<String>()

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

                if !instanceID.isEmpty {
                    if instanceMap[slug] == nil {
                        instanceMap[slug] = instanceID
                    }
                    instancesByModel[slug, default: []].insert(instanceID)
                }
                let dedupKey = "\(instanceID.isEmpty ? providerLabel : instanceID)\u{0000}\(slug)"
                if seenProviderAndSlug.insert(dedupKey).inserted {
                    let option = ComposerModelOption(
                        id: slug,
                        displayName: displayName,
                        providerLabel: providerLabel,
                        providerInstanceID: instanceID.isEmpty ? nil : instanceID,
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
                    )
                    models.append(option)
                    let efforts: [ReasoningEffortLevel] = supportsReasoning ? ReasoningEffortLevel.allCases : []
                    let modelTraits = ComposerModelTraits(
                        effortLevels: efforts,
                        defaultEffort: supportsReasoning ? .high : nil,
                        isDefault: isDefault
                    )
                    traits[option.selectionKey] = modelTraits
                    if traits[slug] == nil {
                        traits[slug] = modelTraits
                    }
                }
            }
        }
        let nextEnvModels = NewTaskEnvironmentModels(models: models, traits: traits)
        return lock.withLock {
            let changed = modelsByEnv[targetEnv] != nextEnvModels
                || providerInstanceByEnvAndModel[targetEnv] != instanceMap
                || providerInstancesByEnvAndModel[targetEnv] != instancesByModel
            modelsByEnv[targetEnv] = nextEnvModels
            providerInstanceByEnvAndModel[targetEnv] = instanceMap
            providerInstancesByEnvAndModel[targetEnv] = instancesByModel
            return changed
        }
    }

    @discardableResult
    func updateFleet(from root: [String: Any], transportEnvironmentID: String) -> Bool {
        let snapshot = (root["snapshot"] as? [String: Any]) ?? root
        guard let machines = snapshot["machines"] as? [[String: Any]] else { return false }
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
        return lock.withLock {
            if let detectedLocalNodeID {
                _ = localNodeIDsByTransport[transportEnvironmentID, default: []].insert(detectedLocalNodeID)
            }
            // Once `fleet_summary` + `fleet_delta` have answered for this transport, keep the
            // monotonic compact feed authoritative so independent `subscribe_fleet` frames never
            // clobber delta state or seq ordering.
            guard !hasFleetSummaryByTransport.contains(transportEnvironmentID) else { return false }
            let changed = fleetHomeNodeIDByTransport[transportEnvironmentID] != homeNodeID
                || fleetPeersByTransport[transportEnvironmentID] != discovered
            if let homeNodeID {
                fleetHomeNodeIDByTransport[transportEnvironmentID] = homeNodeID
            } else {
                fleetHomeNodeIDByTransport.removeValue(forKey: transportEnvironmentID)
            }
            fleetPeersByTransport[transportEnvironmentID] = discovered
            return changed
        }
    }

    @discardableResult
    func updateFleetSummary(from root: [String: Any], transportEnvironmentID: String) -> Bool {
        guard let machines = root["machines"] as? [[String: Any]] else { return false }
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
        return lock.withLock {
            let changed = fleetHomeNodeIDByTransport[transportEnvironmentID] != homeNodeID
                || fleetPeersByTransport[transportEnvironmentID] != discovered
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
            return changed
        }
    }

    @discardableResult
    func updateFleetDelta(from root: [String: Any], transportEnvironmentID: String) -> Bool {
        let seq = LiveGoatCoreClientProjections.uint64Value(root["seq"]) ?? 0
        let hasHomeKey = root.keys.contains("homeNodeId")
        let explicitHome = Self.nonEmpty(root["homeNodeId"])
        let removed = (root["removed"] as? [String]) ?? []
        let updated = (root["updated"] as? [[String: Any]]) ?? []
        return lock.withLock {
            if seq > 0, let lastSeq = fleetSummarySeqByTransport[transportEnvironmentID], seq <= lastSeq {
                return false
            }
            hasFleetSummaryByTransport.insert(transportEnvironmentID)
            if seq > 0 {
                fleetSummarySeqByTransport[transportEnvironmentID] = seq
            }
            var changed = false
            if hasHomeKey {
                let prevHome = fleetHomeNodeIDByTransport[transportEnvironmentID]
                if prevHome != explicitHome { changed = true }
                if let explicitHome {
                    fleetHomeNodeIDByTransport[transportEnvironmentID] = explicitHome
                } else {
                    fleetHomeNodeIDByTransport.removeValue(forKey: transportEnvironmentID)
                }
            }
            let activeHome = fleetHomeNodeIDByTransport[transportEnvironmentID]
            var peers = fleetPeersByTransport.removeValue(forKey: transportEnvironmentID) ?? [:]
            defer { fleetPeersByTransport[transportEnvironmentID] = peers }
            // Spec/RN order: apply `updated` before `removed`.
            for entry in updated {
                guard let machineObj = entry["machine"] as? [String: Any],
                      let nodeID = Self.nonEmpty(machineObj["nodeId"]) else { continue }
                if (entry["hidden"] as? Bool) == true {
                    if peers.removeValue(forKey: nodeID) != nil { changed = true }
                    continue
                }
                if let record = Self.parseCompactFleetMachine(
                    entry,
                    transportEnvironmentID: transportEnvironmentID,
                    homeNodeID: activeHome
                ) {
                    if peers[nodeID] != record { changed = true }
                    peers[nodeID] = record
                }
            }
            for nodeID in removed {
                let trimmed = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty, peers.removeValue(forKey: trimmed) != nil {
                    changed = true
                }
            }
            if hasHomeKey {
                for (nodeID, record) in peers {
                    let shouldBeHub = (activeHome == nodeID)
                    if record.isHub != shouldBeHub {
                        peers[nodeID] = record.withIsHub(shouldBeHub)
                        changed = true
                    }
                }
            }
            return changed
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

    func providerInstanceID(
        forModelID modelID: String,
        preferredInstanceID: String? = nil,
        environmentID: String
    ) -> String? {
        lock.withLock {
            if let preferred = preferredInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines),
               !preferred.isEmpty {
                if let instances = providerInstancesByEnvAndModel[environmentID]?[modelID],
                   instances.contains(preferred) {
                    return preferred
                }
                return preferred
            }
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

    static func intValue(_ raw: Any?) -> Int? {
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

    static func nonEmpty(_ raw: Any?) -> String? {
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
