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
}

/// Remote fleet peer discovered via `HostFrame::Fleet` (`subscribe_fleet`) through a paired host.
struct LiveFleetPeerRecord: Sendable, Equatable {
    let nodeID: String
    let label: String
    let transportEnvironmentID: String
    let isOnline: Bool
}

/// Thread-safe host catalog store for projects, provider models, and fleet peers received over
/// live `HostFrame::Projects`, `HostFrame::Providers`, and `HostFrame::Fleet` frames.
final class LiveHostCatalogStore: @unchecked Sendable {
    private let lock = NSLock()
    private var projectsByEnv: [String: [LiveProjectDetail]] = [:]
    private var modelsByEnv: [String: NewTaskEnvironmentModels] = [:]
    private var providerInstanceByEnvAndModel: [String: [String: String]] = [:]
    private var fleetPeersByNodeID: [String: LiveFleetPeerRecord] = [:]
    private var composerConfigBaselineByScopedThread: [String: LiveThreadEngineConfig] = [:]

    func clearEnvironment(_ environmentID: String) {
        let scopedPrefix = "\(environmentID)::"
        lock.withLock {
            projectsByEnv.removeValue(forKey: environmentID)
            modelsByEnv.removeValue(forKey: environmentID)
            providerInstanceByEnvAndModel.removeValue(forKey: environmentID)
            fleetPeersByNodeID = fleetPeersByNodeID.filter { $0.value.transportEnvironmentID != environmentID }
            composerConfigBaselineByScopedThread = composerConfigBaselineByScopedThread.filter { !$0.key.hasPrefix(scopedPrefix) }
        }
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
                submoduleMode: .inherit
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
        var discovered: [String: LiveFleetPeerRecord] = [:]
        for entry in machines {
            guard let statusObj = entry["status"] as? [String: Any],
                  let machineObj = statusObj["machine"] as? [String: Any],
                  let nodeID = Self.nonEmpty(machineObj["nodeId"]) else { continue }
            if (statusObj["hidden"] as? Bool) == true { continue }
            if let enabled = statusObj["enabled"] as? Bool, !enabled { continue }
            // Exclude local host entry (host omits both `penNodeId` and `status.link` for itself).
            let penNodeID = Self.nonEmpty(entry["penNodeId"])
            let hasLink = statusObj["link"] != nil
            guard penNodeID != nil || hasLink else { continue }
            let label = Self.nonEmpty(machineObj["name"]) ?? nodeID
            let stateStr = (statusObj["state"] as? String)?.lowercased()
            let online = (stateStr == "online")
            discovered[nodeID] = LiveFleetPeerRecord(
                nodeID: nodeID,
                label: label,
                transportEnvironmentID: transportEnvironmentID,
                isOnline: online
            )
        }
        lock.withLock {
            fleetPeersByNodeID = fleetPeersByNodeID.filter { $0.value.transportEnvironmentID != transportEnvironmentID }
            for (nodeID, peer) in discovered {
                fleetPeersByNodeID[nodeID] = peer
            }
        }
    }

    func liveProjects(environmentID: String? = nil) -> [LiveProjectDetail] {
        lock.withLock {
            if let environmentID {
                return projectsByEnv[environmentID] ?? []
            }
            return projectsByEnv.values.flatMap { $0 }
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

    func liveFleetPeers() -> [LiveFleetPeerRecord] {
        lock.withLock { Array(fleetPeersByNodeID.values).sorted { $0.label.localizedCaseInsensitiveCompare($1.label) == .orderedAscending } }
    }

    func fleetPeer(nodeID: String) -> LiveFleetPeerRecord? {
        lock.withLock { fleetPeersByNodeID[nodeID] }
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
