import Foundation

/// Thread-safe host catalog store for projects, provider models, fleet peers, Pool Hub ownership,
/// and R-19A/B `host_status` remote command gates & subscription capabilities.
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
    /// Computers of the last launch that no hub has listed in this one. Nil until the saved list was read.
    private var awaitedNodeIDs: Set<String>?
    private var poolOwnerByEnv: [String: LivePoolOwnerRecord] = [:]
    private var botChatTabsSupportedByEnv: [String: Bool] = [:]
    private var composerConfigBaselineByScopedThread: [String: LiveThreadEngineConfig] = [:]
    private var remoteGateFlagsByEnv: [String: MobileWireRemoteCommandGateFlags] = [:]
    private var authoritativeGateStatusEnvs: Set<String> = []
    private var cloudAgentsEnvs: Set<String> = []
    private var remoteSubCapsByEnv: [String: MobileWireRemoteSubscriptionCapabilities] = [:]
    private var providerAccountsByEnv: [String: [ProviderCatalogAccount]] = [:]
    private var accountSettingsByEnv: [String: ProviderAccountSettings] = [:]
    let accents: ProviderAccentStore
    let providerSlashStore = LiveProviderSlashCommandsStore()

    init(accents: ProviderAccentStore = .shared) { self.accents = accents }

    private static let remoteGateWireKeys: [String] = [
        "remotePanels", "remoteSettings", "remoteStorage", "remoteProviderSetup", "remoteProviderFlows",
        "remoteMcpEdit", "remoteSourceControl", "remoteComputerUse", "remoteDevices", "remoteSecrets",
        "remoteMemory", "remoteFleetRouting", "remoteBots", "remoteSkillsMcp",
    ]

    func clearEnvironment(_ environmentID: String) {
        let scopedPrefix = "\(environmentID)::"
        providerSlashStore.clearEnvironment(environmentID)
        ThreadPromptSuggestionStore.shared.clear(environmentID: environmentID)
        lock.withLock {
            awaitedNodeIDs?.remove(environmentID)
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
            remoteGateFlagsByEnv.removeValue(forKey: environmentID)
            authoritativeGateStatusEnvs.remove(environmentID)
            cloudAgentsEnvs.remove(environmentID)
            remoteSubCapsByEnv.removeValue(forKey: environmentID)
            providerAccountsByEnv.removeValue(forKey: environmentID)
            accountSettingsByEnv.removeValue(forKey: environmentID)
            composerConfigBaselineByScopedThread = composerConfigBaselineByScopedThread.filter { !$0.key.hasPrefix(scopedPrefix) }
            let remaining = Set(fleetPeersByTransport.values.flatMap(\.keys))
            for node in openedFleetProjectsOrder where !remaining.contains(node) { openedFleetProjectsByNodeID.removeValue(forKey: node) }
            openedFleetProjectsOrder.removeAll { !remaining.contains($0) }
        }
    }

    /// Takes the saved computers once in a launch. A list saved later in it can already lack some.
    func awaitSavedMachines(_ ids: [String]) {
        lock.withLock { if awaitedNodeIDs == nil { awaitedNodeIDs = Set(ids) } }
    }

    var isAwaitingSavedMachines: Bool { lock.withLock { awaitedNodeIDs?.isEmpty == false } }

    /// The saved computers that a hub among `transports` can still list, because one of them has not sent its list yet.
    func awaitedMachines(transports: [String]) -> Set<String> {
        lock.withLock { transports.contains { fleetPeersByTransport[$0] == nil } ? awaitedNodeIDs ?? [] : [] }
    }

    @discardableResult
    func updateBotChatTabsSupport(from root: [String: Any], environmentID: String) -> Bool {
        SecretIntakeCapability.shared.record(root, environmentID: environmentID)
        RemoteVaultHosts.shared.record(root, environmentID: environmentID)
        if let supported = root["botChatTabs"] as? Bool {
            return lock.withLock {
                let changed = botChatTabsSupportedByEnv[environmentID] != supported
                botChatTabsSupportedByEnv[environmentID] = supported
                return changed
            }
        }
        let helloObj = root["hello"] as? [String: Any]
        if let caps = (helloObj?["capabilities"] as? [String]) ?? (root["capabilities"] as? [String]), caps.contains("bot_chat_tabs") {
            return lock.withLock {
                let changed = botChatTabsSupportedByEnv[environmentID] != true
                botChatTabsSupportedByEnv[environmentID] = true
                return changed
            }
        }
        return false
    }

    func botChatTabsSupported(for environmentID: String) -> Bool { lock.withLock { botChatTabsSupportedByEnv[environmentID] ?? false } }

    func recordLocalNodeID(_ nodeID: String, forTransport transportEnvironmentID: String) {
        let trimmed = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        lock.withLock { _ = localNodeIDsByTransport[transportEnvironmentID, default: []].insert(trimmed) }
    }

    func localNodeID(forTransport transportEnvironmentID: String) -> String? {
        lock.withLock { localNodeIDsByTransport[transportEnvironmentID]?.sorted().first }
    }

    func transportEnvironmentID(forLocalNodeID nodeID: String) -> String? {
        let trimmed = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        return lock.withLock {
            localNodeIDsByTransport.first(where: { $0.value.contains(trimmed) })?.key
        }
    }

    // MARK: - R-19A/B HostStatus Remote Command Gates & Peer Subscription Planning

    func updateRemoteCapabilitiesFromHostStatus(_ root: [String: Any], environmentID: String) {
        var hostStatusObj = root
        if (hostStatusObj["type"] as? String) == nil { hostStatusObj["type"] = "host_status" }
        let json = LiveGoatCoreClientProjections.encodeJSON(hostStatusObj)
        let parsedGates = try? MobileWireRoutingBridge.parseRemoteGateFlags(fromHostStatusJSON: json)
        let parsedSubCaps = try? MobileWireRoutingBridge.parseRemoteSubscriptionCapabilities(fromHostStatusJSON: json)
        // A full wire `HostFrame::HostStatus` carries required `pressure`/`disk`/`admission` fields
        // (even on the oldest GOAT 2 hosts that omit all `remote*` booleans). Also honor any explicit
        // `false` boolean on a `remote*` gate key. Partial synthetic stubs (e.g. `poolOwner`-only)
        // stay unlatched until a full `host_status` arrives.
        let isFullHostStatus = root["pressure"] != nil && root["disk"] != nil && root["admission"] != nil
        let hasExplicitFalseGate = Self.remoteGateWireKeys.contains { MobileWireRoutingBridge.exactJSONBool(root[$0]) == false }
        let isAuthoritative = isFullHostStatus || hasExplicitFalseGate
        let runsCloudAgents = CloudAgentsRules.core.isAvailable(json)
        let hasCloudAgentsNews: Bool = lock.withLock {
            let ran = cloudAgentsEnvs.contains(environmentID)
            if isAuthoritative || runsCloudAgents {
                if runsCloudAgents { cloudAgentsEnvs.insert(environmentID) } else { cloudAgentsEnvs.remove(environmentID) }
            }
            if let parsedGates { remoteGateFlagsByEnv[environmentID] = parsedGates }
            if isAuthoritative { authoritativeGateStatusEnvs.insert(environmentID) }
            if let parsedSubCaps { remoteSubCapsByEnv[environmentID] = parsedSubCaps }
            return ran != cloudAgentsEnvs.contains(environmentID)
        }
        if hasCloudAgentsNews {
            DispatchQueue.main.async { NotificationCenter.default.post(name: .goatCloudAgentsDidChange, object: environmentID) }
        }
    }

    func remoteCommandGateFlags(for environmentID: String) -> MobileWireRemoteCommandGateFlags? {
        lock.withLock { remoteGateFlagsByEnv[environmentID] }
    }

    /// This machine starts cloud agents with its own accounts (`host_status.cloudAgents`).
    func runsCloudAgents(environmentID: String) -> Bool {
        lock.withLock { cloudAgentsEnvs.contains(environmentID) }
    }

    /// Returns the unmodified fail-closed R-19A gate flags parsed from `host_status` whenever an
    /// authoritative `host_status` has arrived (omitted `remote*` keys remain `false`, refusing
    /// older hosts before sending).
    func effectiveRemoteCommandGateFlags(for environmentID: String) -> MobileWireRemoteCommandGateFlags? {
        lock.withLock {
            guard authoritativeGateStatusEnvs.contains(environmentID) else { return nil }
            return remoteGateFlagsByEnv[environmentID]
        }
    }

    func remoteSubscriptionCapabilities(for environmentID: String) -> MobileWireRemoteSubscriptionCapabilities {
        lock.withLock { remoteSubCapsByEnv[environmentID] ?? MobileWireRemoteSubscriptionCapabilities() }
    }

    func planRemotePeerSubscriptions(
        transportEnvironmentID: String,
        requestedTopics: [MobileWireRemoteSubscriptionTopic],
        activeSubscriptions: [MobileWireActiveRemoteSubscription] = [],
        transportMode: MobileWireRemoteSubscriptionTransportMode = .pairedPhoneOneHop
    ) throws -> MobileWireRemoteSubscriptionPlan {
        let (peers, caps): ([MobileWireRemoteFleetPeer], MobileWireRemoteSubscriptionCapabilities) = lock.withLock {
            let list = (fleetPeersByTransport[transportEnvironmentID]?.values ?? Dictionary<String, LiveFleetPeerRecord>().values).map { p in
                let reach: MobileWireRemotePeerReachability = p.isOnline ? .reachable : (p.state == "unreachable" ? .unreachable : .offline)
                return MobileWireRemoteFleetPeer(nodeID: p.nodeID, displayName: p.label, enabled: p.isEnabled, reachability: reach, isHub: p.isHub)
            }
            return (list, remoteSubCapsByEnv[transportEnvironmentID] ?? MobileWireRemoteSubscriptionCapabilities())
        }
        return try MobileWireRoutingBridge.planPeerSubscriptions(
            transportEnvironmentID: transportEnvironmentID, peers: peers, capabilities: caps,
            requestedTopics: requestedTopics, activeSubscriptions: activeSubscriptions, transportMode: transportMode
        )
    }

    func planModelSwitch(
        targetModelID: String, preferredInstanceID: String? = nil, environmentID: String,
        requestedOptionsJSON: String? = nil, optionDescriptorsJSON: String? = nil
    ) throws -> MobileWireModelSwitchPlan {
        let resolvedInstance = providerInstanceID(forModelID: targetModelID, preferredInstanceID: preferredInstanceID, environmentID: environmentID)
        return try MobileWireRoutingBridge.planModelSwitch(
            targetModelID: targetModelID, targetProviderInstanceID: resolvedInstance,
            priorProviderInstanceID: preferredInstanceID, requestedOptionsJSON: requestedOptionsJSON,
            optionDescriptorsJSON: optionDescriptorsJSON
        )
    }

    @discardableResult
    func updatePoolOwner(from root: [String: Any], environmentID: String) -> Bool {
        // Parse R-19A/B remote gates & subscription capabilities from every `host_status` frame
        // without altering `updatePoolOwner`'s pool-owner-changed return semantics.
        updateRemoteCapabilitiesFromHostStatus(root, environmentID: environmentID)
        guard let ownerObj = root["poolOwner"] as? [String: Any],
              (ownerObj["phase"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "ready",
              let ownerNodeID = Self.nonEmpty(ownerObj["nodeId"]) else {
            return lock.withLock { poolOwnerByEnv.removeValue(forKey: environmentID) != nil }
        }
        if ownerObj["v"] != nil, Self.intValue(ownerObj["v"]) != 1 {
            return lock.withLock { poolOwnerByEnv.removeValue(forKey: environmentID) != nil }
        }
        let mainObj = root["poolMain"] as? [String: Any]
        if let mainNodeID = Self.nonEmpty(mainObj?["nodeId"]), mainNodeID != ownerNodeID {
            return lock.withLock { poolOwnerByEnv.removeValue(forKey: environmentID) != nil }
        }
        // These two are sent as text because they use the whole UInt64 range.
        func counter(_ value: Any?) -> UInt64 {
            (value as? String).flatMap { UInt64($0) } ?? LiveGoatCoreClientProjections.uint64Value(value) ?? 0
        }
        let record = LivePoolOwnerRecord(
            nodeID: ownerNodeID, mainBotID: Self.nonEmpty(mainObj?["botId"]),
            generation: counter(ownerObj["generation"]),
            rosterRevision: counter(ownerObj["rosterRevision"]),
            remoteBotRevision: LiveGoatCoreClientProjections.uint64Value(root["remoteBotRevision"]) ?? 0
        )
        return lock.withLock {
            let changed = poolOwnerByEnv[environmentID] != record
            poolOwnerByEnv[environmentID] = record
            return changed
        }
    }

    func poolOwner(for environmentID: String) -> LivePoolOwnerRecord? { lock.withLock { poolOwnerByEnv[environmentID] } }
    func clearPoolOwner(for environmentID: String) { lock.withLock { _ = poolOwnerByEnv.removeValue(forKey: environmentID) } }

    @discardableResult
    func updateProjects(from root: [String: Any], environmentID: String) -> Bool {
        guard let rawProjects = root["projects"] as? [[String: Any]] else { return false }
        let details: [LiveProjectDetail] = rawProjects.compactMap { obj in
            guard let id = Self.nonEmpty(obj["id"]) else { return nil }
            let wsRoot = Self.nonEmpty(obj["workspaceRoot"]) ?? Self.nonEmpty(obj["root"]) ?? ""
            let rawTitle = Self.nonEmpty(obj["title"]) ?? Self.nonEmpty(obj["name"])
            let fallback = wsRoot.isEmpty ? id : (ThreadProjectLabel.folderLabel(wsRoot, nil) ?? URL(fileURLWithPath: wsRoot).lastPathComponent)
            let title = rawTitle.map { ThreadProjectLabel.folderLabel(wsRoot, $0) ?? $0 } ?? fallback
            let repoObj = obj["repositoryIdentity"] as? [String: Any]
            let repoID = Self.nonEmpty((repoObj?["origin"] as? [String: Any])?["canonicalKey"])
                ?? Self.nonEmpty(repoObj?["canonicalKey"]) ?? Self.nonEmpty(obj["repositoryIdentity"])
            let isScratch = (obj["isScratch"] as? Bool) ?? (id == newTaskNoProjectStartLocationID)
            var detail = LiveProjectDetail(
                id: id, environmentID: environmentID, title: title, workspaceRoot: wsRoot, repositoryIdentity: repoID,
                isPinned: Self.nonEmpty(obj["pinnedAt"]) != nil, isArchived: Self.nonEmpty(obj["archivedAt"]) != nil,
                isScratch: isScratch, isGitRepository: (obj["isGitRepository"] as? Bool) ?? !isScratch,
                defaultModelID: Self.nonEmpty((obj["defaultModelSelection"] as? [String: Any])?["model"]),
                threadEnvMode: Self.parseThreadEnvMode(obj["defaultThreadEnvMode"] as? String),
                submoduleMode: .inherit, hasCustomTitle: (obj["hasCustomTitle"] as? Bool) ?? false,
                repositoryActionsEnabled: obj["repositoryActionsEnabled"] as? Bool
            )
            detail.sectionCard = ProjectSectionCard(project: obj)
            return detail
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
            if let idx = list.firstIndex(where: { $0.id == detail.id }) { list[idx] = detail } else { list.append(detail) }
        }
    }

    func updateProjectOverviewFields(
        environmentID: String, projectID: String, title: String? = nil,
        pinned: Bool? = nil, archived: Bool? = nil, repositoryActionsEnabled: Bool? = nil
    ) {
        lock.withLock {
            guard var list = projectsByEnv[environmentID], let idx = list.firstIndex(where: { $0.id == projectID }) else { return }
            let ex = list[idx]
            list[idx] = LiveProjectDetail(
                id: ex.id, environmentID: ex.environmentID, title: title ?? ex.title, workspaceRoot: ex.workspaceRoot,
                repositoryIdentity: ex.repositoryIdentity, isPinned: pinned ?? ex.isPinned, isArchived: archived ?? ex.isArchived,
                isScratch: ex.isScratch, isGitRepository: ex.isGitRepository, defaultModelID: ex.defaultModelID,
                threadEnvMode: ex.threadEnvMode, submoduleMode: ex.submoduleMode,
                hasCustomTitle: title != nil ? true : ex.hasCustomTitle,
                repositoryActionsEnabled: repositoryActionsEnabled ?? ex.repositoryActionsEnabled
            )
            list[idx].sectionCard = ex.sectionCard
            if let title {
                list[idx].sectionCard?.title = title
                list[idx].sectionCard?.hasCustomTitle = true
            }
            projectsByEnv[environmentID] = list
        }
    }

    func removeProject(environmentID: String, projectID: String) {
        lock.withLock { projectsByEnv[environmentID]?.removeAll { $0.id == projectID } }
    }

    @discardableResult
    func updateProviders(from root: [String: Any], environmentID: String) -> Bool {
        guard let listed = root["providers"] as? [[String: Any]] else { return false }
        // Providers that can run come first, so a new task and a model id two providers share never start on one that cannot.
        let entries = listed.map { (entry: $0, availability: ComposerProviderAvailability(entry: $0)) }
        let providers = entries.filter { $0.availability == .ready } + entries.filter { $0.availability != .ready }
        let targetEnv = Self.nonEmpty((root["machine"] as? [String: Any])?["nodeId"]) ?? environmentID
        var models: [ComposerModelOption] = [], traits: [String: ComposerModelTraits] = [:]
        var instanceMap: [String: String] = [:], instancesByModel: [String: Set<String>] = [:], seen = Set<String>()

        for (provider, availability) in providers {
            if let enabled = provider["enabled"] as? Bool, !enabled { continue }
            let instanceID = Self.nonEmpty(provider["instanceId"]) ?? Self.nonEmpty(provider["driver"]) ?? ""
            let driver = Self.nonEmpty(provider["driver"]) ?? instanceID
            // The same name Settings and the PC show: "Claude" for an unnamed built-in account, "Codex 2" for an unnamed `codex-2`.
            let label = SettingsProviderAccountsSelection.displayName(
                driver: driver, instanceID: instanceID, displayName: Self.nonEmpty(provider["displayName"]),
                accountName: Self.nonEmpty(provider["accountName"]), modelRoute: nil
            )
            let accountLabel = ProviderAccountIdentity.accountLabel(entry: provider)
            let showsToggle = (provider["showInteractionModeToggle"] as? Bool) ?? false
            let rawModels = ((provider["probe"] as? [String: Any])?["models"] as? [[String: Any]]) ?? (provider["models"] as? [[String: Any]]) ?? []
            let providerSources = ComposerProviderSourceResolver.parse((provider["probe"] as? [String: Any])?["providerSources"])
            let supportedModes = Self.parseRuntimeModes(provider["capabilityManifest"] as? [String: Any])

            for rawModel in rawModels {
                guard let slug = Self.nonEmpty(rawModel["slug"]) ?? Self.nonEmpty(rawModel["id"]) else { continue }
                let descriptors = LiveThreadEngineConfig.parseOptionDescriptors(fromModel: rawModel)
                let modelCaps = ComposerModelCapabilitiesResolver.summarize(rawModel: rawModel)
                let supportsReasoning = modelCaps.hasReasoning
                let isDefault = availability == .ready && (rawModel["isDefault"] as? Bool) ?? false
                if !instanceID.isEmpty {
                    if instanceMap[slug] == nil { instanceMap[slug] = instanceID }
                    instancesByModel[slug, default: []].insert(instanceID)
                }
                guard seen.insert("\(instanceID.isEmpty ? label : instanceID)\u{0000}\(slug)").inserted else { continue }
                let option = ComposerModelOption(
                    id: slug, displayName: Self.nonEmpty(rawModel["name"]) ?? Self.nonEmpty(rawModel["displayName"]) ?? slug,
                    providerLabel: label, providerInstanceID: instanceID.isEmpty ? nil : instanceID,
                    supportsReasoningEffort: supportsReasoning, optionDescriptors: descriptors,
                    supportedRuntimeModes: supportedModes, showsInteractionModeToggle: showsToggle, isDefault: isDefault,
                    subtitle: availability.note(provider: label, locale: GoatL10n.activeLocale) ?? Self.nonEmpty(rawModel["subProvider"]) ?? Self.nonEmpty(rawModel["subtitle"]) ?? Self.nonEmpty(rawModel["subProviderLabel"]),
                    subProvider: Self.nonEmpty(rawModel["subProvider"]),
                    providerSources: providerSources,
                    isLegacy: (rawModel["isLegacy"] as? Bool) ?? false, isHidden: (rawModel["isHidden"] as? Bool) ?? false,
                    canHide: (rawModel["canHide"] as? Bool) ?? true, isUnavailable: availability != .ready || (rawModel["isUnavailable"] as? Bool) ?? false,
                    capabilities: modelCaps,
                    providerDriver: driver.isEmpty ? nil : driver, providerAccountLabel: accountLabel
                )
                models.append(option)
                let derived = ComposerModelCapabilitiesResolver.effortLevels(
                    from: modelCaps, supportsReasoningFallback: supportsReasoning
                )
                let mTraits = ComposerModelTraits(
                    effortLevels: derived.levels, defaultEffort: derived.defaultEffort, isDefault: isDefault
                )
                traits[option.selectionKey] = mTraits
                if traits[slug] == nil { traits[slug] = mTraits }
            }
        }
        let slashChanged = providerSlashStore.updateProviders(from: root, environmentID: environmentID)
        let accounts = ProviderCatalogAccount.list(from: listed)
        return lock.withLock {
            providerAccountsByEnv[targetEnv] = accounts
            let nextModels = NewTaskEnvironmentModels(models: presentedModels(models, environmentID: targetEnv), traits: traits)
            let changed = modelsByEnv[targetEnv] != nextModels
                || providerInstanceByEnvAndModel[targetEnv] != instanceMap
                || providerInstancesByEnvAndModel[targetEnv] != instancesByModel
            modelsByEnv[targetEnv] = nextModels
            providerInstanceByEnvAndModel[targetEnv] = instanceMap
            providerInstancesByEnvAndModel[targetEnv] = instancesByModel
            return changed || slashChanged
        }
    }

    /// Adds colour, place and pause to the models. Call with `lock` held.
    private func presentedModels(_ models: [ComposerModelOption], environmentID: String) -> [ComposerModelOption] {
        let accounts = providerAccountsByEnv[environmentID] ?? []
        // A machine paired with the phone keeps one set of colours, also when a hub names it by its node id.
        let owner = localNodeIDsByTransport.first { $0.value.contains(environmentID) }?.key ?? environmentID
        return ProviderCatalogPresentation.apply(
            to: models, accounts: accounts, settings: accountSettingsByEnv[environmentID] ?? ProviderAccountSettings(),
            accents: accents.accents(environmentID: owner, accounts: accounts.map {
                .init(instanceID: $0.instanceID, driver: $0.driver, hostAccent: $0.hostAccent)
            })
        )
    }

    /// Shows a changed colour, order or pause without a new providers frame.
    @discardableResult
    func refreshProviderPresentation() -> Bool {
        lock.withLock {
            var changed = false
            for (environmentID, current) in modelsByEnv {
                let next = NewTaskEnvironmentModels(models: presentedModels(current.models, environmentID: environmentID), traits: current.traits)
                guard next != current else { continue }
                modelsByEnv[environmentID] = next
                changed = true
            }
            return changed
        }
    }

    /// Reads the account order and pauses of a settings frame, for the machine it names.
    @discardableResult
    func updateAccountSettings(from root: [String: Any], environmentID: String) -> Bool {
        guard let settings = root["settings"] as? [String: Any] else { return false }
        let targetEnv = Self.nonEmpty((root["machine"] as? [String: Any])?["nodeId"]) ?? environmentID
        let next = ProviderAccountSettings(settings: settings)
        let isNew = lock.withLock {
            let isNew = (accountSettingsByEnv[targetEnv] ?? ProviderAccountSettings()) != next
            accountSettingsByEnv[targetEnv] = next
            return isNew
        }
        return isNew && refreshProviderPresentation()
    }

    @discardableResult
    func updateFleet(from root: [String: Any], transportEnvironmentID: String) -> Bool {
        let snapshot = (root["snapshot"] as? [String: Any]) ?? root
        guard let machines = snapshot["machines"] as? [[String: Any]] else { return false }
        let homeNodeID = Self.nonEmpty((snapshot["home"] as? [String: Any])?["nodeId"])
            ?? Self.nonEmpty((snapshot["controlPlane"] as? [String: Any])?["homeNodeId"]) ?? Self.nonEmpty(root["homeNodeId"])
        var discovered: [String: LiveFleetPeerRecord] = [:], detectedLocalNodeID: String?
        for entry in machines {
            guard let statusObj = entry["status"] as? [String: Any],
                  let machineObj = statusObj["machine"] as? [String: Any],
                  let nodeID = Self.nonEmpty(machineObj["nodeId"]) else { continue }
            if Self.nonEmpty(entry["penNodeId"]) == nil && (statusObj["link"] == nil || statusObj["link"] is NSNull) {
                detectedLocalNodeID = nodeID; continue
            }
            if (statusObj["hidden"] as? Bool) == true { continue }
            let enabled = (statusObj["enabled"] as? Bool) ?? true
            let stateStr = (statusObj["state"] as? String)?.lowercased() ?? "offline"
            let workObj = entry["work"] as? [String: Any], countersObj = workObj?["counters"] as? [String: Any]
            let admissionObj = (entry["sample"] as? [String: Any])?["admission"] as? [String: Any]
            let running = Self.intValue(countersObj?["running"]) ?? Self.intValue(workObj?["running"]) ?? Self.intValue(admissionObj?["running"])
            let waiting = Self.intValue(countersObj?["attention"]) ?? Self.intValue(workObj?["attention"]) ?? Self.intValue(admissionObj?["waiting"])
            let total = Self.intValue(countersObj?["total"]) ?? ((running != nil || waiting != nil) ? ((running ?? 0) + (waiting ?? 0)) : nil)
            discovered[nodeID] = LiveFleetPeerRecord(
                nodeID: nodeID, label: Self.nonEmpty(machineObj["name"]) ?? nodeID, transportEnvironmentID: transportEnvironmentID,
                isOnline: (stateStr == "online") && enabled, state: stateStr, isEnabled: enabled, isHidden: false,
                isHub: (homeNodeID == nodeID), routeKind: Self.parseRouteKind(directRoute: statusObj["directRoute"] as? String, path: statusObj["path"] as? String),
                hostAddress: "", activeThreadCount: total, waitingCount: waiting, runningCount: running
            )
        }
        return lock.withLock {
            if let detectedLocalNodeID { _ = localNodeIDsByTransport[transportEnvironmentID, default: []].insert(detectedLocalNodeID) }
            guard !hasFleetSummaryByTransport.contains(transportEnvironmentID) else { return false }
            awaitedNodeIDs?.subtract(discovered.keys)
            let changed = fleetHomeNodeIDByTransport[transportEnvironmentID] != homeNodeID || fleetPeersByTransport[transportEnvironmentID] != discovered
            fleetHomeNodeIDByTransport[transportEnvironmentID] = homeNodeID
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
            if let record = Self.parseCompactFleetMachine(entry, transportEnvironmentID: transportEnvironmentID, homeNodeID: homeNodeID) {
                discovered[record.nodeID] = record
            }
        }
        return lock.withLock {
            let changed = fleetHomeNodeIDByTransport[transportEnvironmentID] != homeNodeID || fleetPeersByTransport[transportEnvironmentID] != discovered
            hasFleetSummaryByTransport.insert(transportEnvironmentID)
            fleetSummarySeqByTransport[transportEnvironmentID] = seq > 0 ? seq : nil
            awaitedNodeIDs?.subtract(discovered.keys)
            fleetHomeNodeIDByTransport[transportEnvironmentID] = homeNodeID
            fleetPeersByTransport[transportEnvironmentID] = discovered
            return changed
        }
    }

    @discardableResult
    func updateFleetDelta(from root: [String: Any], transportEnvironmentID: String) -> Bool {
        let seq = LiveGoatCoreClientProjections.uint64Value(root["seq"]) ?? 0
        let hasHomeKey = root.keys.contains("homeNodeId"), explicitHome = Self.nonEmpty(root["homeNodeId"])
        let removed = (root["removed"] as? [String]) ?? [], updated = (root["updated"] as? [[String: Any]]) ?? []
        return lock.withLock {
            if seq > 0, let lastSeq = fleetSummarySeqByTransport[transportEnvironmentID], seq <= lastSeq { return false }
            hasFleetSummaryByTransport.insert(transportEnvironmentID)
            if seq > 0 { fleetSummarySeqByTransport[transportEnvironmentID] = seq }
            var changed = false
            if hasHomeKey {
                if fleetHomeNodeIDByTransport[transportEnvironmentID] != explicitHome { changed = true }
                fleetHomeNodeIDByTransport[transportEnvironmentID] = explicitHome
            }
            let activeHome = fleetHomeNodeIDByTransport[transportEnvironmentID]
            var peers = fleetPeersByTransport.removeValue(forKey: transportEnvironmentID) ?? [:]
            defer {
                fleetPeersByTransport[transportEnvironmentID] = peers
                awaitedNodeIDs?.subtract(peers.keys)
            }
            for entry in updated {
                guard let nodeID = Self.nonEmpty((entry["machine"] as? [String: Any])?["nodeId"]) else { continue }
                if (entry["hidden"] as? Bool) == true { if peers.removeValue(forKey: nodeID) != nil { changed = true }; continue }
                if let rec = Self.parseCompactFleetMachine(entry, transportEnvironmentID: transportEnvironmentID, homeNodeID: activeHome) {
                    if peers[nodeID] != rec { changed = true }
                    peers[nodeID] = rec
                }
            }
            for nodeID in removed {
                let t = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
                if !t.isEmpty, peers.removeValue(forKey: t) != nil { changed = true }
            }
            if hasHomeKey {
                for (nodeID, rec) in peers where rec.isHub != (activeHome == nodeID) {
                    peers[nodeID] = rec.withIsHub(activeHome == nodeID); changed = true
                }
            }
            return changed
        }
    }

    func recordOpenedFleetProjects(_ details: [LiveProjectDetail], forNodeID nodeID: String) {
        let trimmed = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        lock.withLock {
            openedFleetProjectsByNodeID[trimmed] = details
            openedFleetProjectsOrder.removeAll { $0 == trimmed }
            openedFleetProjectsOrder.append(trimmed)
            while openedFleetProjectsOrder.count > Self.maxOpenedFleetProjectNodes {
                openedFleetProjectsByNodeID.removeValue(forKey: openedFleetProjectsOrder.removeFirst())
            }
        }
    }

    /// The machine sent its project list, which can be empty.
    func hasProjectList(environmentID: String) -> Bool { lock.withLock { projectsByEnv[environmentID] != nil } }

    func liveProjects(environmentID: String? = nil) -> [LiveProjectDetail] {
        lock.withLock {
            if let env = environmentID { return projectsByEnv[env] ?? openedFleetProjectsByNodeID[env] ?? [] }
            var out = projectsByEnv.values.flatMap { $0 }
            let paired = Set(projectsByEnv.keys)
            for node in openedFleetProjectsOrder where !paired.contains(node) {
                if let cached = openedFleetProjectsByNodeID[node] { out.append(contentsOf: cached) }
            }
            return out
        }
    }

    func liveModelsByEnvironment() -> [String: NewTaskEnvironmentModels] { lock.withLock { modelsByEnv } }

    func providerInstanceID(forModelID modelID: String, preferredInstanceID: String? = nil, environmentID: String) -> String? {
        lock.withLock {
            if let preferred = preferredInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines), !preferred.isEmpty {
                if let instances = providerInstancesByEnvAndModel[environmentID]?[modelID], !instances.isEmpty {
                    if instances.contains(preferred) { return preferred }
                } else { return preferred }
            }
            return providerInstanceByEnvAndModel[environmentID]?[modelID] ?? providerInstanceByEnvAndModel[environmentID]?.values.first
        }
    }

    func liveFleetPeers(connectedTransports: Set<String>? = nil) -> [LiveFleetPeerRecord] {
        lock.withLock {
            var merged: [String: LiveFleetPeerRecord] = [:]
            for env in fleetPeersByTransport.keys.sorted() {
                guard let peers = fleetPeersByTransport[env] else { continue }
                let locals = localNodeIDsByTransport[env] ?? []
                for node in peers.keys.sorted() {
                    guard let peer = peers[node], node != env, !locals.contains(node), !peer.isHidden else { continue }
                    if let existing = merged[node] {
                        if Self.shouldPreferFleetPeer(peer, over: existing, connectedTransports: connectedTransports) { merged[node] = peer }
                    } else { merged[node] = peer }
                }
            }
            return merged.values.sorted { lhs, rhs in
                if lhs.isHub != rhs.isHub { return lhs.isHub }
                let cmp = lhs.label.localizedCaseInsensitiveCompare(rhs.label)
                return cmp != .orderedSame ? (cmp == .orderedAscending) : (lhs.nodeID < rhs.nodeID)
            }
        }
    }

    /// The linked machines that a host reaches now.
    /// Whether a linked machine can still have threads: a host lists it, or one that is connected has not sent its list yet.
    func mayList(_ nodeID: String, waitingFor hosts: Set<String>, isOffline: Bool) -> Bool {
        lock.withLock {
            isOffline || hosts.contains { fleetPeersByTransport[$0] == nil }
                || fleetPeersByTransport.values.contains { $0[nodeID].map { !$0.isHidden } == true }
        }
    }

    func reachableNodeIDs(behind transportEnvironmentID: String) -> [String] {
        lock.withLock {
            let locals = localNodeIDsByTransport[transportEnvironmentID] ?? []
            return (fleetPeersByTransport[transportEnvironmentID] ?? [:]).values.filter {
                $0.isOnline && $0.isEnabled && !$0.isHidden && $0.nodeID != transportEnvironmentID && !locals.contains($0.nodeID)
            }.map(\.nodeID)
        }
    }

    func fleetPeer(nodeID: String, connectedTransports: Set<String>? = nil) -> LiveFleetPeerRecord? {
        lock.withLock {
            var best: LiveFleetPeerRecord?
            for env in fleetPeersByTransport.keys.sorted() {
                guard let peers = fleetPeersByTransport[env], nodeID != env,
                      !(localNodeIDsByTransport[env]?.contains(nodeID) ?? false),
                      let peer = peers[nodeID], !peer.isHidden else { continue }
                if let current = best {
                    if Self.shouldPreferFleetPeer(peer, over: current, connectedTransports: connectedTransports) { best = peer }
                } else { best = peer }
            }
            return best
        }
    }

    private static func shouldPreferFleetPeer(_ cand: LiveFleetPeerRecord, over curr: LiveFleetPeerRecord, connectedTransports: Set<String>?) -> Bool {
        if let connected = connectedTransports {
            let c1 = connected.contains(cand.transportEnvironmentID), c2 = connected.contains(curr.transportEnvironmentID)
            if c1 != c2 { return c1 }
        }
        if cand.isOnline != curr.isOnline { return cand.isOnline }
        return curr.waitingCount == nil && cand.waitingCount != nil
    }

    func dependentFleetPeerLabels(forTransport transportEnvironmentID: String, excludingNodeIDs: Set<String> = []) -> [String] {
        lock.withLock {
            guard let peers = fleetPeersByTransport[transportEnvironmentID] else { return [] }
            let locals = localNodeIDsByTransport[transportEnvironmentID] ?? []
            let elsewhere = Set(fleetPeersByTransport.filter { $0.key != transportEnvironmentID }.values.flatMap(\.keys))
            return peers.values.filter {
                !$0.isHidden && $0.nodeID != transportEnvironmentID && !locals.contains($0.nodeID)
                    && !excludingNodeIDs.contains($0.nodeID) && !elsewhere.contains($0.nodeID)
            }.map(\.label).sorted { $0.localizedCaseInsensitiveCompare($1) == .orderedAscending }
        }
    }

    func fleetHomeNodeID(forTransport transportEnvironmentID: String) -> String? {
        lock.withLock { fleetHomeNodeIDByTransport[transportEnvironmentID] }
    }

    private static func parseCompactFleetMachine(_ entry: [String: Any], transportEnvironmentID: String, homeNodeID: String?) -> LiveFleetPeerRecord? {
        guard let machineObj = entry["machine"] as? [String: Any], let nodeID = Self.nonEmpty(machineObj["nodeId"]),
              (entry["hidden"] as? Bool) != true else { return nil }
        let enabled = (entry["enabled"] as? Bool) ?? true
        let stateStr = (entry["state"] as? String)?.lowercased() ?? "offline"
        let countersObj = entry["counters"] as? [String: Any]
        let running = Self.intValue(countersObj?["running"]) ?? Self.intValue(entry["running"])
        let waiting = Self.intValue(countersObj?["attention"]) ?? Self.intValue(entry["waiting"])
        let threads = Self.intValue(countersObj?["total"]) ?? Self.intValue(entry["threads"]) ?? ((running != nil || waiting != nil) ? ((running ?? 0) + (waiting ?? 0)) : nil)
        return LiveFleetPeerRecord(
            nodeID: nodeID, label: Self.nonEmpty(machineObj["name"]) ?? nodeID, transportEnvironmentID: transportEnvironmentID,
            isOnline: (stateStr == "online") && enabled, state: stateStr, isEnabled: enabled, isHidden: false,
            isHub: (homeNodeID == nodeID), routeKind: Self.parseRouteKind(directRoute: nil, path: entry["path"] as? String),
            hostAddress: "", activeThreadCount: threads, waitingCount: waiting, runningCount: running
        )
    }

    private static func parseRouteKind(directRoute: String?, path: String?) -> ConnectionRouteKind {
        switch directRoute?.lowercased() {
        case "tailscale": return .tailscaleDirect
        case "lan": return .directLAN
        default: return path?.lowercased() == "direct" ? .directLAN : .penRelay
        }
    }

    static func intValue(_ raw: Any?) -> Int? {
        if let num = raw as? NSNumber, CFGetTypeID(num) != CFBooleanGetTypeID() { return num.intValue }
        return raw as? Int
    }

    func composerConfigBaseline(forScopedThread scoped: String) -> LiveThreadEngineConfig? {
        lock.withLock { composerConfigBaselineByScopedThread[scoped] }
    }

    func setComposerConfigBaseline(_ engine: LiveThreadEngineConfig?, forScopedThread scoped: String) {
        lock.withLock { composerConfigBaselineByScopedThread[scoped] = engine }
    }

    static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let t = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return t.isEmpty ? nil : t
    }

    private static func parseThreadEnvMode(_ raw: String?) -> ProjectThreadEnvMode {
        switch raw?.lowercased() { case "local": .local; case "worktree": .worktree; default: .inherit }
    }

    private static func parseRuntimeModes(_ capabilities: [String: Any]?) -> [ComposerRuntimeMode] {
        ((capabilities?["supportedRuntimeModes"] as? [String]) ?? []).compactMap(ComposerRuntimeMode.init(rawValue:))
    }
}
